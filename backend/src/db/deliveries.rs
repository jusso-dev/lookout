//! The alert outbox: one row per (change, channel).

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use crate::signals::Signal;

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
/// per mapped, enabled channel whose `min_severity` the change meets. Call it
/// in the transaction that records the change, so alerts commit with it.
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
        rank!("ch.min_severity"),
        " ON CONFLICT (change_id, channel_id) DO NOTHING"
    ))
    .bind(snapshot_id)
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}

/// A claimed delivery with everything needed to build and send the event.
#[derive(Debug, Clone, FromRow)]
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

/// Claim up to `batch` due deliveries and count the attempt.
///
/// `SKIP LOCKED` gives concurrent workers disjoint rows. The claim pushes
/// `next_attempt_at` out by `lease_secs`, so if the worker dies before
/// recording a result the row becomes due again (at-least-once delivery;
/// receivers dedupe on `delivery_id`).
pub async fn claim_due(pool: &PgPool, batch: i64, lease_secs: i64) -> sqlx::Result<Vec<Claimed>> {
    sqlx::query_as(
        "WITH claimed AS ( \
             UPDATE alert_deliveries d \
             SET attempts = d.attempts + 1, \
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
             c.severity, c.diff, c.signals, c.ai_summary, c.ai_verdict, \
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
    .fetch_all(pool)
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
    pub status: String,
    pub attempts: i32,
    /// When the next attempt is due; null once sent or dead.
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub last_status_code: Option<i32>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub sent_at: Option<DateTime<Utc>>,
}

/// Deliveries for a change, oldest first.
pub async fn for_change(
    pool: &PgPool,
    ws: WorkspaceId,
    change_id: Uuid,
) -> sqlx::Result<Vec<Delivery>> {
    sqlx::query_as(
        "SELECT d.id, d.change_id, d.channel_id, ch.name AS channel_name, \
             ch.kind AS channel_kind, d.status, d.attempts, \
             CASE WHEN d.status IN ('pending', 'failed') THEN d.next_attempt_at END \
                 AS next_attempt_at, \
             d.last_status_code, d.last_error, d.created_at, d.sent_at \
         FROM alert_deliveries d JOIN alert_channels ch ON ch.id = d.channel_id \
         WHERE d.change_id = $1 AND ch.workspace_id = $2 \
         ORDER BY d.created_at, ch.name, d.id",
    )
    .bind(change_id)
    .bind(ws)
    .fetch_all(pool)
    .await
}
