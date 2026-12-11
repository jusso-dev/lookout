//! Snapshot rows: one per fetch that produced a baseline, a change or an error.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use super::cursor::{Cursor, Page};

/// Snapshot metadata. The body is never part of API responses.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Snapshot {
    pub id: Uuid,
    pub watch_id: Uuid,
    pub fetched_at: DateTime<Utc>,
    pub status_code: Option<i32>,
    pub final_url: Option<String>,
    pub content_type: Option<String>,
    pub content_hash: Option<String>,
    pub truncated: bool,
    pub error: Option<String>,
    pub duration_ms: i32,
}

#[derive(Debug, Clone, Default)]
pub struct NewSnapshot<'a> {
    pub watch_id: Uuid,
    pub fetched_at: DateTime<Utc>,
    pub status_code: Option<i32>,
    pub final_url: Option<&'a str>,
    pub content_type: Option<&'a str>,
    /// `Some((hash, normalised body))` on success, `None` on error.
    pub content: Option<(&'a str, &'a str)>,
    pub truncated: bool,
    pub error: Option<&'a str>,
    pub duration_ms: i32,
}

pub async fn insert(db: impl PgExecutor<'_>, s: &NewSnapshot<'_>) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, status_code, final_url, \
             content_type, content_hash, body, truncated, error, duration_ms) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(id)
    .bind(s.watch_id)
    .bind(s.fetched_at)
    .bind(s.status_code)
    .bind(s.final_url)
    .bind(s.content_type)
    .bind(s.content.map(|(hash, _)| hash))
    .bind(s.content.map(|(_, body)| body))
    .bind(s.truncated)
    .bind(s.error)
    .bind(s.duration_ms)
    .execute(db)
    .await?;
    Ok(id)
}

/// The most recent successful snapshot: the baseline the next fetch is
/// compared against.
#[derive(Debug, Clone, FromRow)]
pub struct Baseline {
    pub id: Uuid,
    pub fetched_at: DateTime<Utc>,
    pub content_hash: String,
    pub body: String,
    pub content_type: Option<String>,
}

pub async fn latest_good(
    db: impl PgExecutor<'_>,
    watch_id: Uuid,
) -> sqlx::Result<Option<Baseline>> {
    sqlx::query_as(
        "SELECT id, fetched_at, content_hash, body, content_type FROM snapshots \
         WHERE watch_id = $1 AND error IS NULL \
         ORDER BY fetched_at DESC, id DESC LIMIT 1",
    )
    .bind(watch_id)
    .fetch_optional(db)
    .await
}

pub async fn list(
    db: impl PgExecutor<'_>,
    watch_id: Uuid,
    errors_only: bool,
    cursor: Option<Cursor>,
    limit: u32,
) -> sqlx::Result<Page<Snapshot>> {
    let rows: Vec<Snapshot> = sqlx::query_as(
        "SELECT id, watch_id, fetched_at, status_code, final_url, content_type, \
             content_hash, truncated, error, duration_ms \
         FROM snapshots \
         WHERE watch_id = $1 \
           AND (NOT $2 OR error IS NOT NULL) \
           AND ($3::timestamptz IS NULL OR (fetched_at, id) < ($3, $4)) \
         ORDER BY fetched_at DESC, id DESC \
         LIMIT $5",
    )
    .bind(watch_id)
    .bind(errors_only)
    .bind(cursor.map(|c| c.at))
    .bind(cursor.map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(db)
    .await?;
    Ok(Page::from_rows(rows, limit, |s| Cursor {
        at: s.fetched_at,
        id: s.id,
    }))
}

/// The stored (normalised) body of one snapshot. `Ok(None)` when the
/// snapshot does not exist; `Ok(Some(None))` when it has no body (a failed
/// fetch).
pub async fn body(db: impl PgExecutor<'_>, id: Uuid) -> sqlx::Result<Option<Option<String>>> {
    sqlx::query_scalar("SELECT body FROM snapshots WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await
}
