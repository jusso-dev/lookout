//! The alert outbox: one row per (change, channel).

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{Page, TimestampTextCursor};
use crate::signals::Signal;
use crate::storage::{DEFAULT_MAX_DECOMPRESSED_BYTES, decode_diff_limited};

/// SQL expression ranking a severity column, for `min_severity` filtering.
macro_rules! rank {
    ($col:literal) => {
        concat!(
            "array_position(ARRAY['none','low','medium','high','critical'], ",
            $col,
            ")"
        )
    };
}

/// Queue deliveries for the change (if any) that `snapshot_id` produced, one
/// per mapped, enabled channel whose threshold the change meets. The
/// threshold is the watch's `alert_min_severity` when set, else the
/// channel's `min_severity`. Call it in the transaction that records the
/// change, so alerts commit with it.
pub async fn enqueue_for_snapshot(db: impl PgExecutor<'_>, snapshot_id: Uuid) -> sqlx::Result<u64> {
    let result = sqlx::query(concat!(
        "INSERT INTO alert_deliveries (id, change_id, channel_id) \
         SELECT gen_random_uuid(), c.id, ch.id \
         FROM changes c \
         JOIN watches w ON w.id = c.watch_id \
         JOIN watch_channels wc ON wc.watch_id = c.watch_id \
         JOIN alert_channels ch ON ch.id = wc.channel_id AND ch.workspace_id = w.workspace_id \
         WHERE c.to_snapshot_id = $1 AND ch.enabled \
           AND ",
        rank!("c.severity"),
        " >= ",
        rank!("COALESCE(w.alert_min_severity, ch.min_severity)"),
        " ON CONFLICT (change_id, channel_id) DO NOTHING"
    ))
    .bind(snapshot_id)
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}

/// A claimed delivery with everything needed to build and send the event.
#[derive(Debug, Clone)]
pub struct Claimed {
    pub id: Uuid,
    /// Including the one about to be made.
    pub attempts: i32,
    pub change_id: Uuid,
    pub watch_id: Uuid,
    pub watch_name: String,
    pub watch_url: String,
    pub detected_at: DateTime<Utc>,
    pub severity: String,
    pub diff: String,
    pub signals: Json<Vec<Signal>>,
    pub ai_summary: Option<String>,
    pub ai_verdict: Option<String>,
    pub channel_id: Uuid,
    pub channel_kind: String,
    pub channel_enabled: bool,
    pub channel_config: Json<Value>,
    pub secret_ciphertext: Option<Vec<u8>>,
}

#[derive(Debug, FromRow)]
struct RawClaimed {
    id: Uuid,
    attempts: i32,
    change_id: Uuid,
    watch_id: Uuid,
    watch_name: String,
    watch_url: String,
    detected_at: DateTime<Utc>,
    severity: String,
    diff_encoding: String,
    diff: Option<String>,
    diff_compressed: Option<Vec<u8>>,
    signals: Json<Vec<Signal>>,
    ai_summary: Option<String>,
    ai_verdict: Option<String>,
    channel_id: Uuid,
    channel_kind: String,
    channel_enabled: bool,
    channel_config: Json<Value>,
    secret_ciphertext: Option<Vec<u8>>,
}

/// Advisory lock key serialising the throttle and claim steps across
/// workers (`'look'` as an integer).
const CLAIM_LOCK: i64 = 0x6c6f_6f6b;

/// Claim up to `batch` due deliveries and count the attempt.
///
/// First, throttling (`throttle_secs` > 0): suppressed deliveries whose
/// window has ended are released, the newest per (watch, channel) as a
/// digest and the rest marked `digested` under it; then new non-critical
/// deliveries that fall inside an open window are `suppressed` until it
/// ends. A window opens when a delivery for that watch and channel is let
/// through (`queued_at`). These steps and the claim run under one advisory
/// lock, so two workers cannot both let a delivery through for one window.
///
/// The claim pushes `next_attempt_at` out by `lease_secs`, so if the worker
/// dies before recording a result the row becomes due again (at-least-once
/// delivery; receivers dedupe on `delivery_id`).
pub async fn claim_due(
    pool: &PgPool,
    batch: i64,
    lease_secs: i64,
    throttle_secs: i64,
) -> sqlx::Result<Vec<Claimed>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(CLAIM_LOCK)
        .execute(&mut *tx)
        .await?;
    // Release ended windows: newest suppressed change becomes the digest.
    sqlx::query(
        "WITH due AS ( \
             SELECT d.id, first_value(d.id) OVER ( \
                 PARTITION BY d.channel_id, c.watch_id \
                 ORDER BY c.created_at DESC, d.id DESC) AS head \
             FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
             WHERE d.status = 'suppressed' AND d.next_attempt_at <= now()) \
         UPDATE alert_deliveries d SET \
             status = CASE WHEN d.id = due.head THEN 'pending' ELSE 'digested' END, \
             digest_id = CASE WHEN d.id = due.head THEN NULL ELSE due.head END, \
             queued_at = CASE WHEN d.id = due.head THEN now() END, \
             next_attempt_at = now() \
         FROM due WHERE d.id = due.id",
    )
    .execute(&mut *tx)
    .await?;
    if throttle_secs > 0 {
        sqlx::query(
            "WITH fresh AS ( \
                 SELECT d.id, d.channel_id, c.watch_id, d.created_at \
                 FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
                 WHERE d.status = 'pending' AND d.queued_at IS NULL \
                   AND d.next_attempt_at <= now() AND c.severity <> 'critical'), \
             windows AS ( \
                 SELECT f.id, \
                     (SELECT max(o.queued_at) FROM alert_deliveries o \
                      JOIN changes oc ON oc.id = o.change_id \
                      WHERE o.channel_id = f.channel_id AND oc.watch_id = f.watch_id \
                        AND o.queued_at > now() - make_interval(secs => $1)) AS opened, \
                     EXISTS (SELECT 1 FROM alert_deliveries o \
                      JOIN changes oc ON oc.id = o.change_id \
                      WHERE o.channel_id = f.channel_id AND oc.watch_id = f.watch_id \
                        AND o.status = 'pending' AND o.queued_at IS NULL \
                        AND (o.created_at, o.id) < (f.created_at, f.id)) AS behind \
                 FROM fresh f) \
             UPDATE alert_deliveries d SET status = 'suppressed', \
                 next_attempt_at = COALESCE(w.opened, now()) + make_interval(secs => $1) \
             FROM windows w \
             WHERE d.id = w.id AND (w.opened IS NOT NULL OR w.behind)",
        )
        .bind(throttle_secs as f64)
        .execute(&mut *tx)
        .await?;
    }
    let raw: Vec<RawClaimed> = sqlx::query_as(
        "WITH claimed AS ( \
             UPDATE alert_deliveries d \
             SET attempts = d.attempts + 1, \
                 queued_at = COALESCE(d.queued_at, now()), \
                 next_attempt_at = now() + make_interval(secs => $2) \
             WHERE d.id IN ( \
                 SELECT id FROM alert_deliveries \
                 WHERE status IN ('pending', 'failed') AND next_attempt_at <= now() \
                 ORDER BY next_attempt_at, created_at \
                 LIMIT $1 \
                 FOR UPDATE SKIP LOCKED) \
             RETURNING d.id, d.attempts, d.change_id, d.channel_id, d.created_at) \
         SELECT cl.id, cl.attempts, c.id AS change_id, c.watch_id, \
             w.name AS watch_name, w.url AS watch_url, c.created_at AS detected_at, \
             c.severity, c.diff_encoding, c.diff, c.diff_compressed, c.signals, \
             NULL::text AS ai_summary, NULL::text AS ai_verdict, \
             ch.id AS channel_id, ch.kind AS channel_kind, ch.enabled AS channel_enabled, \
             ch.config AS channel_config, ch.secret_ciphertext \
         FROM claimed cl \
         JOIN changes c ON c.id = cl.change_id \
         JOIN watches w ON w.id = c.watch_id \
         JOIN alert_channels ch ON ch.id = cl.channel_id \
         ORDER BY cl.created_at",
    )
    .bind(batch)
    .bind(lease_secs as f64)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    raw.into_iter()
        .map(|r| {
            let diff = decode_diff_limited(
                &r.diff_encoding,
                r.diff,
                r.diff_compressed,
                DEFAULT_MAX_DECOMPRESSED_BYTES,
            )
            .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
            Ok(Claimed {
                id: r.id,
                attempts: r.attempts,
                change_id: r.change_id,
                watch_id: r.watch_id,
                watch_name: r.watch_name,
                watch_url: r.watch_url,
                detected_at: r.detected_at,
                severity: r.severity,
                diff,
                signals: r.signals,
                ai_summary: r.ai_summary,
                ai_verdict: r.ai_verdict,
                channel_id: r.channel_id,
                channel_kind: r.channel_kind,
                channel_enabled: r.channel_enabled,
                channel_config: r.channel_config,
                secret_ciphertext: r.secret_ciphertext,
            })
        })
        .collect()
}

/// Changes rolled into the digest `head`: `(change_id, detected_at, severity)`,
/// oldest first.
pub async fn digest_items(
    pool: &PgPool,
    head: Uuid,
) -> sqlx::Result<Vec<(Uuid, DateTime<Utc>, String)>> {
    sqlx::query_as(
        "SELECT c.id, c.created_at, c.severity FROM alert_deliveries d \
         JOIN changes c ON c.id = d.change_id \
         WHERE d.digest_id = $1 ORDER BY c.created_at, c.id",
    )
    .bind(head)
    .fetch_all(pool)
    .await
}

/// Deliveries waiting to be sent, for the outbox gauge.
pub async fn depth(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM alert_deliveries WHERE status IN ('pending', 'failed', 'suppressed')",
    )
    .fetch_one(pool)
    .await
}

/// The result of one attempt.
#[derive(Debug, Clone)]
pub enum Outcome<'a> {
    Sent {
        status: u16,
    },
    /// Try again after `after`.
    Retry {
        status: Option<u16>,
        error: &'a str,
        after: std::time::Duration,
    },
    /// Give up.
    Dead {
        status: Option<u16>,
        error: &'a str,
    },
}

pub async fn record(pool: &PgPool, id: Uuid, outcome: &Outcome<'_>) -> sqlx::Result<()> {
    let (status, code, error, retry_after) = match outcome {
        Outcome::Sent { status } => ("sent", Some(*status), None, None),
        Outcome::Retry {
            status,
            error,
            after,
        } => ("failed", *status, Some(*error), Some(after.as_secs_f64())),
        Outcome::Dead { status, error } => ("dead", *status, Some(*error), None),
    };
    sqlx::query(
        "UPDATE alert_deliveries SET \
             status = $2, \
             last_status_code = $3, \
             last_error = $4, \
             next_attempt_at = COALESCE(now() + make_interval(secs => $5), next_attempt_at), \
             sent_at = CASE WHEN $2 = 'sent' THEN now() ELSE sent_at END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(code.map(i32::from))
    .bind(error)
    .bind(retry_after)
    .execute(pool)
    .await?;
    Ok(())
}

/// A delivery as shown by the API. Never includes the payload.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Delivery {
    pub id: Uuid,
    pub change_id: Uuid,
    pub channel_id: Uuid,
    pub channel_name: String,
    pub channel_kind: String,
    /// `pending`, `sent`, `failed`, `dead`, `suppressed` (held by
    /// throttling) or `digested` (sent as part of `digest_id`).
    pub status: String,
    pub attempts: i32,
    /// When the next attempt (or the digest, if suppressed) is due; null
    /// once sent, dead or digested.
    pub next_attempt_at: Option<DateTime<Utc>>,
    /// The delivery this one was rolled into, when `digested`.
    pub digest_id: Option<Uuid>,
    pub last_status_code: Option<i32>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
}

/// Deliveries for a change, oldest first, keyset paginated on `(created_at, channel_name, id)`.
pub async fn for_change(
    pool: &PgPool,
    ws: WorkspaceId,
    change_id: Uuid,
    cursor: Option<TimestampTextCursor>,
    limit: u32,
) -> sqlx::Result<Page<Delivery, TimestampTextCursor>> {
    let rows: Vec<Delivery> = sqlx::query_as(
        "SELECT d.id, d.change_id, d.channel_id, ch.name AS channel_name, \
             ch.kind AS channel_kind, d.status, d.attempts, \
             CASE WHEN d.status IN ('pending', 'failed', 'suppressed') THEN d.next_attempt_at END \
                 AS next_attempt_at, d.digest_id, \
             d.last_status_code, d.last_error, d.created_at, d.sent_at \
         FROM alert_deliveries d JOIN alert_channels ch ON ch.id = d.channel_id \
         WHERE d.change_id = $1 AND ch.workspace_id = $2 \
           AND ($3::timestamptz IS NULL OR (d.created_at, ch.name, d.id) > ($3, $4, $5)) \
         ORDER BY d.created_at, ch.name, d.id \
         LIMIT $6",
    )
    .bind(change_id)
    .bind(ws)
    .bind(cursor.as_ref().map(|c| c.at))
    .bind(cursor.as_ref().map(|c| c.text.as_str()))
    .bind(cursor.as_ref().map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await?;
    Ok(Page::from_rows(rows, limit, |d| TimestampTextCursor {
        at: d.created_at,
        text: d.channel_name.clone(),
        id: d.id,
    }))
}
