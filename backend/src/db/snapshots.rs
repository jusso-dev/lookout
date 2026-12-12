//! Snapshot rows: one per fetch that produced a baseline, a change or an error.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use super::WorkspaceId;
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
    pub etag: Option<&'a str>,
    pub last_modified: Option<&'a str>,
}

pub async fn insert(db: impl PgExecutor<'_>, s: &NewSnapshot<'_>) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, status_code, final_url, \
             content_type, content_hash, body, truncated, error, duration_ms, etag, last_modified) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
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
    .bind(s.etag)
    .bind(s.last_modified)
    .execute(db)
    .await?;
    Ok(id)
}

/// A successful snapshot with its body: what a new fetch is compared with.
#[derive(Debug, Clone, FromRow)]
pub struct Baseline {
    pub id: Uuid,
    pub fetched_at: DateTime<Utc>,
    pub content_hash: String,
    pub body: String,
    pub content_type: Option<String>,
    pub status_code: Option<i32>,
    pub final_url: Option<String>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

const BASELINE_COLUMNS: &str = "id, fetched_at, content_hash, body, content_type, status_code, \
    final_url, etag, last_modified";

/// The most recent successful snapshot: the one the next fetch is compared
/// against.
pub async fn latest_good(
    db: impl PgExecutor<'_>,
    watch_id: Uuid,
) -> sqlx::Result<Option<Baseline>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {BASELINE_COLUMNS} FROM snapshots \
         WHERE watch_id = $1 AND error IS NULL \
         ORDER BY fetched_at DESC, id DESC LIMIT 1"
    )))
    .bind(watch_id)
    .fetch_optional(db)
    .await
}

/// A successful snapshot by id (the trusted baseline).
pub async fn good(db: impl PgExecutor<'_>, id: Uuid) -> sqlx::Result<Option<Baseline>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {BASELINE_COLUMNS} FROM snapshots WHERE id = $1 AND error IS NULL"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Status and final URL of the latest snapshot, failed or not.
pub async fn latest_meta(
    db: impl PgExecutor<'_>,
    watch_id: Uuid,
) -> sqlx::Result<Option<(Option<i32>, Option<String>, bool)>> {
    sqlx::query_as(
        "SELECT status_code, final_url, error IS NULL FROM snapshots WHERE watch_id = $1 \
         ORDER BY fetched_at DESC, id DESC LIMIT 1",
    )
    .bind(watch_id)
    .fetch_optional(db)
    .await
}

/// Keep the newest validators on the snapshot an unchanged fetch matched.
pub async fn update_validators(
    db: impl PgExecutor<'_>,
    id: Uuid,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE snapshots SET etag = $2, last_modified = $3 WHERE id = $1")
        .bind(id)
        .bind(etag)
        .bind(last_modified)
        .execute(db)
        .await?;
    Ok(())
}

/// A watch's snapshots, newest first. Empty for a watch outside `ws`.
pub async fn list(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    watch_id: Uuid,
    errors_only: bool,
    cursor: Option<Cursor>,
    limit: u32,
) -> sqlx::Result<Page<Snapshot>> {
    let rows: Vec<Snapshot> = sqlx::query_as(
        "SELECT id, watch_id, fetched_at, status_code, final_url, content_type, \
             content_hash, truncated, error, duration_ms \
         FROM snapshots \
         WHERE watch_id = (SELECT id FROM watches WHERE id = $1 AND workspace_id = $6) \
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
    .bind(ws)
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
pub async fn body(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Option<String>>> {
    sqlx::query_scalar(
        "SELECT s.body FROM snapshots s JOIN watches w ON w.id = s.watch_id \
         WHERE s.id = $1 AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await
}
