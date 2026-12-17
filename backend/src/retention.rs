//! Retention policy and pruning (Epic 14).
//!
//! The global policy is `LOOKOUT_RETENTION_*`, overridden field by field by
//! the `retention` settings key (set through the API). A watch may override
//! `days` and `snapshots`. Zero means "no limit" for every field.
//!
//! Pruning runs in the worker every `LOOKOUT_PRUNE_INTERVAL_SECS`, and on
//! demand through the API, in batches of `LOOKOUT_PRUNE_BATCH` rows, each
//! batch its own short statement so checks are never blocked for long.
//!
//! Protection rules for successful snapshots:
//! - the latest successful snapshot of a watch (the version the next check
//!   compares against) and its trusted baseline are never pruned;
//! - a snapshot referenced by a remaining change is never pruned;
//! - a change is only pruned once it is reviewed and its newer snapshot is
//!   outside the policy, so unreviewed changes keep their evidence, and
//!   not while one of its alert deliveries is unfinished or inside the
//!   delivery window;
//! - an error snapshot is kept while a change refers to it.
//!
//! Failed fetches, finished alert deliveries and audit entries have their
//! own age limits.

use std::time::Instant;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgPool, Row};

use crate::db::{audit, settings};
use crate::storage::{self, ObjectStore};

pub const SETTINGS_KEY: &str = "retention";
const LAST_RUN_KEY: &str = "prune.last_run";

/// A resolved policy. Zero means "no limit".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// Keep successful snapshots and reviewed changes this many days.
    pub days: u32,
    /// Keep at most this many successful snapshots per watch.
    pub snapshots: u32,
    pub errors_days: u32,
    pub deliveries_days: u32,
    pub audit_days: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            days: 90,
            snapshots: 200,
            errors_days: 30,
            deliveries_days: 90,
            audit_days: 365,
        }
    }
}

/// Global overrides stored in settings; `None` falls back to the env value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Overrides {
    pub days: Option<u32>,
    pub snapshots: Option<u32>,
    pub errors_days: Option<u32>,
    pub deliveries_days: Option<u32>,
    pub audit_days: Option<u32>,
}

pub const MAX_DAYS: u32 = 36_500;
pub const MAX_SNAPSHOTS: u32 = 1_000_000;

impl Overrides {
    pub fn validate(value: &Value) -> Result<Self, String> {
        if !value.is_object() {
            return Err("must be an object".into());
        }
        let o: Self = serde_json::from_value(value.clone())
            .map_err(|e| format!("must be an object of non-negative whole numbers or null: {e}"))?;
        for (name, v, max) in [
            ("days", o.days, MAX_DAYS),
            ("snapshots", o.snapshots, MAX_SNAPSHOTS),
            ("errors_days", o.errors_days, MAX_DAYS),
            ("deliveries_days", o.deliveries_days, MAX_DAYS),
            ("audit_days", o.audit_days, MAX_DAYS),
        ] {
            if v.is_some_and(|v| v > max) {
                return Err(format!("{name} must be at most {max}"));
            }
        }
        Ok(o)
    }

    pub fn apply(&self, base: Policy) -> Policy {
        Policy {
            days: self.days.unwrap_or(base.days),
            snapshots: self.snapshots.unwrap_or(base.snapshots),
            errors_days: self.errors_days.unwrap_or(base.errors_days),
            deliveries_days: self.deliveries_days.unwrap_or(base.deliveries_days),
            audit_days: self.audit_days.unwrap_or(base.audit_days),
        }
    }
}

/// The global policy: env defaults with stored overrides applied.
pub async fn global(pool: &PgPool, defaults: Policy) -> sqlx::Result<(Policy, Overrides)> {
    let overrides: Overrides = settings::get(pool, SETTINGS_KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    Ok((overrides.apply(defaults), overrides))
}

/// One resolved value and where it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Resolved {
    pub value: u32,
    /// `watch`, `settings` or `default` (the environment).
    pub source: &'static str,
}

/// The policy that applies to one watch, with an explanation.
#[derive(Debug, Clone, Serialize)]
pub struct Effective {
    pub days: Resolved,
    pub snapshots: Resolved,
    pub errors_days: Resolved,
    pub summary: String,
}

pub fn effective(
    defaults: Policy,
    overrides: Overrides,
    watch_days: Option<i32>,
    watch_snapshots: Option<i32>,
) -> Effective {
    let pick = |watch: Option<i32>, setting: Option<u32>, default: u32| match (watch, setting) {
        (Some(v), _) => Resolved {
            value: v.max(0) as u32,
            source: "watch",
        },
        (None, Some(v)) => Resolved {
            value: v,
            source: "settings",
        },
        (None, None) => Resolved {
            value: default,
            source: "default",
        },
    };
    let days = pick(watch_days, overrides.days, defaults.days);
    let snapshots = pick(watch_snapshots, overrides.snapshots, defaults.snapshots);
    let errors_days = pick(None, overrides.errors_days, defaults.errors_days);
    let limit = |n: u32, unit: &str| match n {
        0 => format!("no {unit} limit"),
        n => format!("{n} {unit}"),
    };
    let summary = format!(
        "Keeps successful snapshots for {} and at most {}; failed checks for {}. \
         The latest snapshot and snapshots behind unreviewed changes are always kept.",
        limit(days.value, "days"),
        limit(snapshots.value, "snapshots"),
        limit(errors_days.value, "days"),
    );
    Effective {
        days,
        snapshots,
        errors_days,
        summary,
    }
}

/// Rows removed (or that would be removed) by one prune run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub dry_run: bool,
    pub changes: i64,
    pub snapshots: i64,
    pub error_snapshots: i64,
    pub deliveries: i64,
    pub audit_entries: i64,
    /// Snapshot bodies, error messages and diffs freed.
    pub bytes: i64,
    pub started_at: Option<DateTime<Utc>>,
    pub duration_ms: i64,
}

/// Good snapshots outside the policy, never the latest of a watch.
/// `$1` days and `$2` snapshots are the global policy.
const EXPIRED: &str = "\
    expired AS ( \
        SELECT r.id FROM ( \
            SELECT s.id, s.watch_id, s.fetched_at, \
                row_number() OVER (PARTITION BY s.watch_id \
                                   ORDER BY s.fetched_at DESC, s.id DESC) AS rn \
            FROM snapshots s WHERE s.error IS NULL) r \
        JOIN watches w ON w.id = r.watch_id \
        CROSS JOIN LATERAL (SELECT COALESCE(w.retention_days, $1) AS days, \
                                   COALESCE(w.retention_snapshots, $2) AS keep) p \
        WHERE r.rn > 1 AND w.baseline_snapshot_id IS DISTINCT FROM r.id \
          AND ((p.keep > 0 AND r.rn > p.keep) \
               OR (p.days > 0 AND r.fetched_at < now() - make_interval(days => p.days))))";

/// A delivery's effective status: a `digested` one is finished when the
/// digest it was folded into is (its head's status), and unfinished while
/// that head is pending or retrying. One whose head is gone counts as done.
pub const DELIVERY_STATE: &str = "\
    CASE WHEN d.status = 'digested' \
         THEN COALESCE((SELECT h.status FROM alert_deliveries h WHERE h.id = d.digest_id), 'sent') \
         ELSE d.status END";

/// Reviewed changes into an expired snapshot, or into a failed check older
/// than the error window (`$5` days), unless an alert delivery still has to
/// be kept: one not yet finished, or one younger than the delivery window
/// (`$4` days, 0 keeps them forever).
const PRUNABLE_CHANGES: &str = "\
    prunable_changes AS ( \
        SELECT c.id FROM changes c \
        WHERE c.reviewed_at IS NOT NULL \
          AND (c.to_snapshot_id IN (SELECT id FROM expired) \
               OR ($5 > 0 AND c.to_snapshot_id IN (SELECT s.id FROM snapshots s \
                   WHERE s.error IS NOT NULL \
                     AND s.fetched_at < now() - make_interval(days => $5)))) \
          AND NOT EXISTS (SELECT 1 FROM alert_deliveries d WHERE d.change_id = c.id \
              AND ((DELIVERY_STATE) NOT IN ('sent', 'dead') OR $4 = 0 \
                   OR d.created_at >= now() - make_interval(days => $4))))";

/// Expired snapshots no change still needs. In a dry run, changes that
/// would be pruned do not protect their snapshots.
const PRUNABLE_SNAPSHOTS: &str = "\
    prunable_snapshots AS ( \
        SELECT e.id FROM expired e \
        WHERE NOT EXISTS (SELECT 1 FROM changes c \
            WHERE (c.from_snapshot_id = e.id OR c.to_snapshot_id = e.id) \
              AND NOT ($3 AND c.id IN (SELECT id FROM prunable_changes))))";

/// Run one prune pass with the current global policy (no object-store cleanup).
pub async fn prune(
    pool: &PgPool,
    defaults: Policy,
    batch: u32,
    dry_run: bool,
    actor: audit::Actor,
) -> sqlx::Result<Report> {
    prune_with_store(pool, defaults, batch, dry_run, actor, None).await
}

/// Run one prune pass with the current global policy, also removing any
/// offloaded object keys for deleted snapshots and retrying queued deletes.
pub async fn prune_with_store(
    pool: &PgPool,
    defaults: Policy,
    batch: u32,
    dry_run: bool,
    actor: audit::Actor,
    object_store: Option<&dyn ObjectStore>,
) -> sqlx::Result<Report> {
    prune_with_stores(pool, defaults, batch, dry_run, actor, object_store, None).await
}

/// Run one prune pass with both body and screenshot object stores (#98, #171).
pub async fn prune_with_stores(
    pool: &PgPool,
    defaults: Policy,
    batch: u32,
    dry_run: bool,
    actor: audit::Actor,
    object_store: Option<&dyn ObjectStore>,
    screenshot_store: Option<&dyn ObjectStore>,
) -> sqlx::Result<Report> {
    let started = Instant::now();
    let started_at = Utc::now();
    let (policy, _) = global(pool, defaults).await?;
    let days = policy.days as i32;
    let keep = policy.snapshots as i32;
    let deliveries_days = policy.deliveries_days as i32;
    let batch = i64::from(batch.max(1));
    let mut report = Report {
        dry_run,
        started_at: Some(started_at),
        ..Report::default()
    };

    let ctes = format!(
        "WITH {EXPIRED}, {}, {PRUNABLE_SNAPSHOTS}",
        PRUNABLE_CHANGES.replace("DELIVERY_STATE", DELIVERY_STATE)
    );
    let errors_days = policy.errors_days as i32;
    if dry_run {
        let (changes, snapshots, cascaded, bytes): (i64, i64, i64, i64) =
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{ctes} SELECT \
                     (SELECT count(*) FROM prunable_changes), \
                     (SELECT count(*) FROM prunable_snapshots), \
                     (SELECT count(*) FROM alert_deliveries \
                        WHERE change_id IN (SELECT id FROM prunable_changes)), \
                     (SELECT COALESCE(sum(size_bytes), 0) FROM changes \
                        WHERE id IN (SELECT id FROM prunable_changes))::bigint \
                   + (SELECT COALESCE(sum(size_bytes), 0) FROM snapshots \
                        WHERE id IN (SELECT id FROM prunable_snapshots))::bigint"
            )))
            .bind(days)
            .bind(keep)
            .bind(true)
            .bind(deliveries_days)
            .bind(errors_days)
            .fetch_one(pool)
            .await?;
        report.changes = changes;
        report.snapshots = snapshots;
        report.deliveries = cascaded;
        report.bytes = bytes;
    } else {
        let (n, b, deleted_change_refs) = drain_changes(
            pool,
            batch,
            |limit| {
                format!(
                    "{ctes}, gone AS (SELECT id FROM prunable_changes LIMIT {limit}), \
                     cascaded AS (SELECT count(*) AS n FROM alert_deliveries \
                        WHERE change_id IN (SELECT id FROM gone)), \
                     d AS (DELETE FROM changes WHERE reviewed_at IS NOT NULL \
                        AND id IN (SELECT id FROM gone) RETURNING size_bytes, visual_diff_ref) \
                 SELECT count(*), COALESCE(sum(size_bytes), 0)::bigint, \
                     (SELECT n FROM cascaded), \
                     COALESCE(array_agg(visual_diff_ref) FILTER (WHERE visual_diff_ref IS NOT NULL), ARRAY[]::text[]) \
                 FROM d"
                )
            },
            (days, keep, deliveries_days, errors_days),
        )
        .await?;
        report.changes = n.0;
        report.deliveries = n.1;
        report.bytes += b;
        let (n, b, mut deleted_refs) = drain_snapshots(
            pool,
            batch,
            |limit| {
                format!(
                    "{ctes}, d AS (DELETE FROM snapshots WHERE id IN \
                    (SELECT id FROM prunable_snapshots LIMIT {limit}) \
                    RETURNING size_bytes, body_ref, screenshot_ref) \
                 SELECT count(*), COALESCE(sum(size_bytes), 0)::bigint, \
                    COALESCE(array_agg(body_ref) FILTER (WHERE body_ref IS NOT NULL), ARRAY[]::text[]) \
                    || COALESCE(array_agg(screenshot_ref) FILTER (WHERE screenshot_ref IS NOT NULL), ARRAY[]::text[]) \
                 FROM d"
                )
            },
            (days, keep, deliveries_days, errors_days),
        )
        .await?;
        report.snapshots = n;
        report.bytes += b;
        deleted_refs.extend(deleted_change_refs);
        if !deleted_refs.is_empty() {
            storage::delete_objects_routed(pool, object_store, screenshot_store, &deleted_refs)
                .await;
        }
        let _ = storage::drain_pending_deletes_routed(pool, object_store, screenshot_store, batch)
            .await;
    }

    // Failed fetches are never a baseline. A status change (2xx to an error)
    // points at its error snapshot; that snapshot is kept while the change
    // is. A real run has already removed prunable changes above; a dry run
    // treats them as gone, so both count the same snapshots.
    let unreferenced = "s.error IS NOT NULL AND NOT EXISTS (SELECT 1 FROM changes c \
         WHERE (c.to_snapshot_id = s.id OR c.from_snapshot_id = s.id) \
           AND c.id NOT IN (SELECT id FROM prunable_changes))";
    let (n, b) = if dry_run && policy.errors_days > 0 {
        sqlx::query_as::<_, (i64, i64)>(sqlx::AssertSqlSafe(format!(
            "{ctes} SELECT count(*), COALESCE(sum(s.size_bytes), 0)::bigint FROM snapshots s \
             WHERE {unreferenced} AND s.fetched_at < now() - make_interval(days => $5)"
        )))
        .bind(days)
        .bind(keep)
        .bind(true)
        .bind(deliveries_days)
        .bind(errors_days)
        .fetch_one(pool)
        .await?
    } else {
        by_age(
            pool,
            dry_run,
            batch,
            policy.errors_days,
            "error_snapshots",
            "snapshots s",
            "s.error IS NOT NULL AND NOT EXISTS (SELECT 1 FROM changes c \
                 WHERE c.to_snapshot_id = s.id OR c.from_snapshot_id = s.id) \
             AND s.fetched_at",
            "size_bytes",
        )
        .await?
    };
    report.error_snapshots = n;
    report.bytes += b;
    // Finished deliveries past their window, a `digested` one once its
    // digest head is finished.
    let finished = format!("({DELIVERY_STATE}) IN ('sent', 'dead') AND d.created_at");
    report.deliveries += if dry_run && policy.deliveries_days > 0 {
        // Those the change pass above already counted go with their change;
        // count each delivery once.
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
            "{ctes} SELECT count(*) FROM alert_deliveries d \
             WHERE {finished} < now() - make_interval(days => $4) \
               AND d.change_id NOT IN (SELECT id FROM prunable_changes)"
        )))
        .bind(days)
        .bind(keep)
        .bind(true)
        .bind(deliveries_days)
        .bind(errors_days)
        .fetch_one(pool)
        .await?
    } else {
        by_age(
            pool,
            dry_run,
            batch,
            policy.deliveries_days,
            "deliveries",
            "alert_deliveries d",
            &finished,
            "0",
        )
        .await?
        .0
    };
    report.audit_entries = by_age(
        pool,
        dry_run,
        batch,
        policy.audit_days,
        "audit_entries",
        "audit_entries",
        "created_at",
        "0",
    )
    .await?
    .0;
    let elapsed = started.elapsed();
    report.duration_ms = elapsed.as_millis() as i64;

    tracing::info!(
        dry_run,
        changes = report.changes,
        snapshots = report.snapshots,
        error_snapshots = report.error_snapshots,
        deliveries = report.deliveries,
        audit_entries = report.audit_entries,
        bytes_freed = report.bytes,
        duration_ms = report.duration_ms,
        days = policy.days,
        keep_snapshots = policy.snapshots,
        "prune finished"
    );
    if !dry_run {
        let expired_keys = crate::db::idempotency::prune_expired(pool).await?;
        if expired_keys > 0 {
            tracing::debug!(expired_keys, "pruned expired idempotency keys");
        }
        let details = serde_json::to_value(&report).expect("serialisable");
        settings::put(pool, LAST_RUN_KEY, &details).await?;
        let removed = report.changes
            + report.snapshots
            + report.error_snapshots
            + report.deliveries
            + report.audit_entries;
        if removed > 0 {
            audit::record(pool, actor, "retention.pruned", "instance", None, &details).await?;
        }
        crate::metrics::METRICS.record_prune_success(elapsed.as_secs_f64(), Utc::now().timestamp());
    }
    Ok(report)
}

/// The last completed (non-dry) prune, if any.
pub async fn last_run(pool: &PgPool) -> sqlx::Result<Option<Report>> {
    Ok(settings::get(pool, LAST_RUN_KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok()))
}

/// Batched change deletion that collects cascaded delivery counts and
/// `visual_diff_ref` keys so diff images are removed from object storage (#98).
async fn drain_changes(
    pool: &PgPool,
    batch: i64,
    sql: impl Fn(i64) -> String,
    (days, keep, deliveries_days, errors_days): (i32, i32, i32, i32),
) -> sqlx::Result<((i64, i64), i64, Vec<String>)> {
    let (mut rows, mut extra, mut bytes) = (0, 0, 0);
    let mut refs = Vec::new();
    loop {
        let row = sqlx::query(sqlx::AssertSqlSafe(sql(batch)))
            .bind(days)
            .bind(keep)
            .bind(false)
            .bind(deliveries_days)
            .bind(errors_days)
            .fetch_one(pool)
            .await?;
        let n: i64 = row.try_get(0)?;
        let b: i64 = row.try_get(1)?;
        let cascaded: i64 = row.try_get::<Option<i64>, _>(2)?.unwrap_or(0);
        let batch_refs: Vec<String> = row.try_get(3)?;
        crate::metrics::METRICS.record_prune_batch("changes", n, b);
        crate::metrics::METRICS.record_prune_batch("deliveries", cascaded, 0);
        rows += n;
        bytes += b;
        extra += cascaded;
        refs.extend(batch_refs);
        if n < batch {
            return Ok(((rows, extra), bytes, refs));
        }
    }
}

/// Batched snapshot deletion that also collects offloaded `body_ref` and
/// `screenshot_ref` keys returned from every deleted batch so object storage
/// can be cleaned up.
async fn drain_snapshots(
    pool: &PgPool,
    batch: i64,
    sql: impl Fn(i64) -> String,
    (days, keep, deliveries_days, errors_days): (i32, i32, i32, i32),
) -> sqlx::Result<(i64, i64, Vec<String>)> {
    let (mut rows, mut bytes) = (0, 0);
    let mut refs = Vec::new();
    loop {
        let (n, b, batch_refs): (i64, i64, Vec<String>) =
            sqlx::query_as(sqlx::AssertSqlSafe(sql(batch)))
                .bind(days)
                .bind(keep)
                .bind(false)
                .bind(deliveries_days)
                .bind(errors_days)
                .fetch_one(pool)
                .await?;
        crate::metrics::METRICS.record_prune_batch("snapshots", n, b);
        rows += n;
        bytes += b;
        refs.extend(batch_refs);
        if n < batch {
            return Ok((rows, bytes, refs));
        }
    }
}

/// Count or delete rows of `table` where `column < now() - days`.
/// `predicate` ends with the timestamp column; `size` is a size expression.
#[allow(clippy::too_many_arguments)]
async fn by_age(
    pool: &PgPool,
    dry_run: bool,
    batch: i64,
    days: u32,
    kind: &'static str,
    table: &str,
    predicate: &str,
    size: &str,
) -> sqlx::Result<(i64, i64)> {
    if days == 0 {
        return Ok((0, 0));
    }
    let condition = format!("{predicate} < now() - make_interval(days => $1)");
    if dry_run {
        return sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT count(*), COALESCE(sum({size}), 0)::bigint FROM {table} WHERE {condition}"
        )))
        .bind(days as i32)
        .fetch_one(pool)
        .await;
    }
    // `table` may carry an alias (`alert_deliveries d`) for the predicate.
    let name = table.split_whitespace().next().unwrap_or(table);
    let (mut rows, mut bytes) = (0, 0);
    loop {
        let (n, b): (i64, i64) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "WITH gone AS (DELETE FROM {name} WHERE id IN \
                (SELECT id FROM {table} WHERE {condition} LIMIT {batch} FOR UPDATE SKIP LOCKED) \
                RETURNING {size} AS size) \
             SELECT count(*), COALESCE(sum(size), 0)::bigint FROM gone"
        )))
        .bind(days as i32)
        .fetch_one(pool)
        .await?;
        crate::metrics::METRICS.record_prune_batch(kind, n, b);
        rows += n;
        bytes += b;
        if n < batch {
            return Ok((rows, bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolution_order_is_watch_then_settings_then_default() {
        let defaults = Policy::default();
        let overrides = Overrides {
            days: Some(30),
            ..Overrides::default()
        };
        let e = effective(defaults, overrides, None, Some(10));
        assert_eq!(
            e.days,
            Resolved {
                value: 30,
                source: "settings"
            }
        );
        assert_eq!(
            e.snapshots,
            Resolved {
                value: 10,
                source: "watch"
            }
        );
        assert_eq!(e.errors_days.source, "default");
        assert!(e.summary.contains("30 days") && e.summary.contains("10 snapshots"));
        let forever = effective(defaults, Overrides::default(), Some(0), Some(0));
        assert!(
            forever.summary.contains("no days limit"),
            "{}",
            forever.summary
        );
    }

    #[test]
    fn overrides_validation() {
        let o = Overrides::validate(&json!({"days": 7, "snapshots": null})).unwrap();
        assert_eq!(o.days, Some(7));
        assert_eq!(o.apply(Policy::default()).snapshots, 200);
        for bad in [
            json!({"days": -1}),
            json!({"days": 40000}),
            json!({"weeks": 1}),
            json!({"days": "7"}),
            json!([]),
        ] {
            assert!(Overrides::validate(&bad).is_err(), "{bad}");
        }
    }
}
