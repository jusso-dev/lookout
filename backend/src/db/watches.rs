//! Watch rows: CRUD and the worker's claim/finish queries.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::types::Json;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::signals::Overrides;

/// Columns returned to API clients (never `lease_until` or `owner_id`).
macro_rules! columns {
    () => {
        "w.id, w.name, w.url, w.interval_secs, w.enabled, \
    w.include_selectors, w.exclude_selectors, w.ignore_selectors, w.severity_overrides, \
    w.baseline_snapshot_id, w.script_allowlist, w.ignore_robots, w.alert_min_severity, w.ai_enabled, \
    w.last_checked_at, w.next_check_at, w.last_changed_at, \
    w.consecutive_failures, w.last_error, w.created_at, w.updated_at, \
    (SELECT count(*) FROM changes c WHERE c.watch_id = w.id AND c.reviewed_at IS NULL) \
        AS unreviewed_count"
    };
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Watch {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub interval_secs: i32,
    pub enabled: bool,
    pub include_selectors: Vec<String>,
    pub exclude_selectors: Vec<String>,
    pub ignore_selectors: Vec<String>,
    pub severity_overrides: Json<Overrides>,
    /// Trusted snapshot every change is also compared against.
    pub baseline_snapshot_id: Option<Uuid>,
    pub script_allowlist: Vec<String>,
    pub ignore_robots: bool,
    /// Overrides each mapped channel's `min_severity` when set.
    pub alert_min_severity: Option<String>,
    pub ai_enabled: bool,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub next_check_at: DateTime<Utc>,
    pub last_changed_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub unreviewed_count: i64,
}

/// Validated fields for a new watch.
#[derive(Debug, Clone)]
pub struct NewWatch {
    pub name: String,
    pub url: String,
    pub interval_secs: i32,
    pub enabled: bool,
    pub include_selectors: Vec<String>,
    pub exclude_selectors: Vec<String>,
    pub ignore_selectors: Vec<String>,
    pub severity_overrides: Overrides,
    pub script_allowlist: Vec<String>,
    pub ignore_robots: bool,
    pub alert_min_severity: Option<String>,
    pub ai_enabled: bool,
}

/// Validated partial update; `None` leaves a field as it is.
#[derive(Debug, Clone, Default)]
pub struct WatchPatch {
    pub name: Option<String>,
    pub url: Option<String>,
    pub interval_secs: Option<i32>,
    pub enabled: Option<bool>,
    pub include_selectors: Option<Vec<String>>,
    pub exclude_selectors: Option<Vec<String>>,
    pub ignore_selectors: Option<Vec<String>>,
    pub severity_overrides: Option<Overrides>,
    pub script_allowlist: Option<Vec<String>>,
    pub ignore_robots: Option<bool>,
    /// `Some(None)` clears the override.
    pub alert_min_severity: Option<Option<String>>,
    pub ai_enabled: Option<bool>,
}

pub async fn create(pool: &PgPool, new: &NewWatch) -> sqlx::Result<Watch> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO watches (id, name, url, interval_secs, enabled, \
             include_selectors, exclude_selectors, ignore_selectors, severity_overrides, \
             script_allowlist, ignore_robots, alert_min_severity, ai_enabled) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(id)
    .bind(&new.name)
    .bind(&new.url)
    .bind(new.interval_secs)
    .bind(new.enabled)
    .bind(&new.include_selectors)
    .bind(&new.exclude_selectors)
    .bind(&new.ignore_selectors)
    .bind(Json(&new.severity_overrides))
    .bind(&new.script_allowlist)
    .bind(new.ignore_robots)
    .bind(&new.alert_min_severity)
    .bind(new.ai_enabled)
    .execute(pool)
    .await?;
    get(pool, id).await?.ok_or(sqlx::Error::RowNotFound)
}

pub async fn get(db: impl PgExecutor<'_>, id: Uuid) -> sqlx::Result<Option<Watch>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM watches w WHERE w.id = $1"
    ))
    .bind(id)
    .fetch_optional(db)
    .await
}

pub async fn list(pool: &PgPool, limit: i64, offset: i64) -> sqlx::Result<(Vec<Watch>, i64)> {
    let items = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM watches w ORDER BY w.created_at DESC, w.id DESC LIMIT $1 OFFSET $2"
    ))
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let total = sqlx::query_scalar("SELECT count(*) FROM watches")
        .fetch_one(pool)
        .await?;
    Ok((items, total))
}

/// Apply a patch. A new interval reschedules from the last check (or now),
/// so shortening it takes effect without waiting out the old one.
pub async fn update(pool: &PgPool, id: Uuid, patch: &WatchPatch) -> sqlx::Result<Option<Watch>> {
    let updated = sqlx::query(
        "UPDATE watches SET \
             name = COALESCE($2, name), \
             url = COALESCE($3, url), \
             enabled = COALESCE($5, enabled), \
             include_selectors = COALESCE($6, include_selectors), \
             exclude_selectors = COALESCE($7, exclude_selectors), \
             ignore_selectors = COALESCE($8, ignore_selectors), \
             severity_overrides = COALESCE($9, severity_overrides), \
             script_allowlist = COALESCE($10, script_allowlist), \
             ignore_robots = COALESCE($11, ignore_robots), \
             alert_min_severity = CASE WHEN $12 THEN $13 ELSE alert_min_severity END, \
             ai_enabled = COALESCE($14, ai_enabled), \
             next_check_at = CASE \
                 WHEN $4::int IS NOT NULL AND $4::int <> interval_secs \
                 THEN COALESCE(last_checked_at, now()) + make_interval(secs => $4::int) \
                 ELSE next_check_at END, \
             interval_secs = COALESCE($4, interval_secs), \
             updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&patch.name)
    .bind(&patch.url)
    .bind(patch.interval_secs)
    .bind(patch.enabled)
    .bind(&patch.include_selectors)
    .bind(&patch.exclude_selectors)
    .bind(&patch.ignore_selectors)
    .bind(patch.severity_overrides.as_ref().map(Json))
    .bind(&patch.script_allowlist)
    .bind(patch.ignore_robots)
    .bind(patch.alert_min_severity.is_some())
    .bind(patch.alert_min_severity.clone().flatten())
    .bind(patch.ai_enabled)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(None);
    }
    get(pool, id).await
}

/// Delete a watch; snapshots and changes go with it (ON DELETE CASCADE).
pub async fn delete(pool: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM watches WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Set the trusted baseline to one of the watch's successful snapshots.
/// `Ok(None)` if the watch does not exist; `Err(())` if the snapshot is not
/// a successful snapshot of this watch.
pub async fn set_baseline(
    pool: &PgPool,
    id: Uuid,
    snapshot_id: Uuid,
) -> sqlx::Result<Option<Result<Watch, ()>>> {
    let mut tx = pool.begin().await?;
    if get(&mut *tx, id).await?.is_none() {
        return Ok(None);
    }
    let updated = sqlx::query(
        "UPDATE watches SET baseline_snapshot_id = $2, updated_at = now() \
         WHERE id = $1 AND EXISTS (SELECT 1 FROM snapshots s \
             WHERE s.id = $2 AND s.watch_id = $1 AND s.error IS NULL)",
    )
    .bind(id)
    .bind(snapshot_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(Some(Err(())));
    }
    let watch = get(&mut *tx, id).await?.ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(Some(Ok(watch)))
}

/// Clear the trusted baseline. `None` if the watch does not exist.
pub async fn clear_baseline(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Watch>> {
    let updated = sqlx::query(
        "UPDATE watches SET baseline_snapshot_id = NULL, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(None);
    }
    get(pool, id).await
}

/// Make a watch due now. Returns false if it does not exist.
pub async fn check_now(pool: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query("UPDATE watches SET next_check_at = now() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// What a worker needs to run one check.
#[derive(Debug, Clone, FromRow)]
pub struct Claimed {
    pub id: Uuid,
    pub url: String,
    pub interval_secs: i32,
    pub consecutive_failures: i32,
    pub include_selectors: Vec<String>,
    pub exclude_selectors: Vec<String>,
    pub ignore_selectors: Vec<String>,
    pub severity_overrides: Json<Overrides>,
    pub baseline_snapshot_id: Option<Uuid>,
    pub script_allowlist: Vec<String>,
    pub ignore_robots: bool,
    /// Last edit to the watch. Validators are only sent once a check has
    /// finished since then, so a filter change is never answered with
    /// "not modified".
    pub updated_at: DateTime<Utc>,
    pub last_checked_at: Option<DateTime<Utc>>,
    /// Database time when the claim was made; the check's start time.
    pub claimed_at: DateTime<Utc>,
    /// Seconds between becoming due and being claimed.
    pub lag_secs: f64,
}

/// Claim up to `batch` due watches for `lease_secs`.
///
/// `SKIP LOCKED` lets concurrent workers claim disjoint sets. A claim only
/// sets `lease_until`; the watch stays due, so if the worker dies it is
/// claimed again as soon as the lease has passed. [`finish`] moves
/// `next_check_at` on.
pub async fn claim_due(pool: &PgPool, batch: i64, lease_secs: i64) -> sqlx::Result<Vec<Claimed>> {
    sqlx::query_as(
        "WITH claimed AS ( \
             UPDATE watches w SET lease_until = now() + make_interval(secs => $2) \
             WHERE w.id IN ( \
                 SELECT id FROM watches \
                 WHERE enabled \
                   AND next_check_at <= now() \
                   AND (lease_until IS NULL OR lease_until <= now()) \
                 ORDER BY next_check_at \
                 LIMIT $1 \
                 FOR UPDATE SKIP LOCKED) \
             RETURNING w.id, w.url, w.interval_secs, w.consecutive_failures, w.next_check_at, \
                 w.include_selectors, w.exclude_selectors, w.ignore_selectors, \
                 w.severity_overrides, w.baseline_snapshot_id, w.script_allowlist, \
                 w.ignore_robots, w.updated_at, w.last_checked_at) \
         SELECT id, url, interval_secs, consecutive_failures, include_selectors, \
             exclude_selectors, ignore_selectors, severity_overrides, baseline_snapshot_id, \
             script_allowlist, ignore_robots, updated_at, last_checked_at, now() AS claimed_at, \
             GREATEST(EXTRACT(EPOCH FROM now() - next_check_at), 0)::float8 AS lag_secs \
         FROM claimed ORDER BY next_check_at",
    )
    .bind(batch)
    .bind(lease_secs as f64)
    .fetch_all(pool)
    .await
}

/// Give back claims that will not finish (a worker shutting down), so the
/// watches run again straight away instead of after the lease.
pub async fn release(pool: &PgPool, ids: &[Uuid]) -> sqlx::Result<u64> {
    let result = sqlx::query("UPDATE watches SET lease_until = NULL WHERE id = ANY($1)")
        .bind(ids)
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// How a check ended, for updating the watch row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish<'a> {
    Unchanged,
    Baseline,
    Changed,
    Failed(&'a str),
}

/// Record the end of a check and release the lease. The next check is
/// scheduled from `started_at`, not from now, so slow fetches do not make
/// the schedule drift. The current interval is used, so an interval edited
/// mid-check applies straight away.
pub async fn finish(
    db: impl PgExecutor<'_>,
    id: Uuid,
    started_at: DateTime<Utc>,
    checked_at: DateTime<Utc>,
    outcome: Finish<'_>,
) -> sqlx::Result<()> {
    let (failed, error, changed) = match outcome {
        Finish::Failed(e) => (true, Some(e), false),
        Finish::Changed => (false, None, true),
        Finish::Unchanged | Finish::Baseline => (false, None, false),
    };
    sqlx::query(
        "UPDATE watches SET \
             last_checked_at = $2, \
             next_check_at = $6 + make_interval(secs => interval_secs), \
             lease_until = NULL, \
             consecutive_failures = CASE WHEN $3 THEN consecutive_failures + 1 ELSE 0 END, \
             last_error = $4, \
             last_changed_at = CASE WHEN $5 THEN $2 ELSE last_changed_at END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(checked_at)
    .bind(failed)
    .bind(error)
    .bind(changed)
    .bind(started_at)
    .execute(db)
    .await?;
    Ok(())
}
