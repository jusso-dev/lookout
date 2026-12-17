//! Snapshot rows: one per fetch that produced a baseline, a change or an error.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgExecutor};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{Cursor, Page};
use crate::storage::{BodyReadError, BodyStorage, PreparedBody, StoredBody};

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
    /// `http` or `browser` — the mode actually used for this check.
    pub render_mode: String,
    /// Whether a PNG screenshot is stored for this snapshot.
    pub has_screenshot: bool,
    /// Why a browser-mode watch fell back to plain HTTP, if degraded (#102).
    pub render_fallback_reason: Option<String>,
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
    /// `http` or `browser` (empty defaults to `http`).
    pub render_mode: Option<&'a str>,
    pub screenshot_ref: Option<&'a str>,
    pub screenshot_bytes: i32,
    pub render_fallback_reason: Option<&'a str>,
}

/// Insert a snapshot row with plain inline body (used by tests and callers
/// without compression/offload).
pub async fn insert(db: impl PgExecutor<'_>, s: &NewSnapshot<'_>) -> sqlx::Result<Uuid> {
    let prepared = s
        .content
        .map(|(_, body)| PreparedBody::plain(body.to_owned()));
    insert_prepared(db, s, prepared.as_ref()).await
}

/// Insert a snapshot row with a pre-encoded / possibly offloaded [`PreparedBody`].
pub async fn insert_prepared(
    db: impl PgExecutor<'_>,
    s: &NewSnapshot<'_>,
    prepared: Option<&PreparedBody>,
) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    let (encoding, body, compressed, body_ref, body_ref_bytes) = match prepared {
        Some(p) => (
            p.encoding.as_str(),
            p.plain.as_deref(),
            p.compressed.as_deref(),
            p.object_ref.as_deref(),
            p.object_ref_bytes,
        ),
        None => ("plain", None, None, None, 0),
    };
    let render_mode = s.render_mode.filter(|m| !m.is_empty()).unwrap_or("http");
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, status_code, final_url, \
             content_type, content_hash, body, body_encoding, body_compressed, \
             body_ref, body_ref_bytes, truncated, error, duration_ms, etag, last_modified, \
             render_mode, screenshot_ref, screenshot_bytes, render_fallback_reason) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
             $18, $19, $20, $21)",
    )
    .bind(id)
    .bind(s.watch_id)
    .bind(s.fetched_at)
    .bind(s.status_code)
    .bind(s.final_url)
    .bind(s.content_type)
    .bind(s.content.map(|(hash, _)| hash))
    .bind(body)
    .bind(encoding)
    .bind(compressed)
    .bind(body_ref)
    .bind(body_ref_bytes)
    .bind(s.truncated)
    .bind(s.error)
    .bind(s.duration_ms)
    .bind(s.etag)
    .bind(s.last_modified)
    .bind(render_mode)
    .bind(s.screenshot_ref)
    .bind(s.screenshot_bytes)
    .bind(s.render_fallback_reason)
    .execute(db)
    .await?;
    Ok(id)
}

/// A successful snapshot with its body: what a new fetch is compared with.
#[derive(Debug, Clone)]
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
    pub render_mode: String,
    pub screenshot_ref: Option<String>,
}

#[derive(Debug, FromRow)]
struct RawBaseline {
    id: Uuid,
    fetched_at: DateTime<Utc>,
    content_hash: String,
    body_encoding: String,
    body: Option<String>,
    body_compressed: Option<Vec<u8>>,
    body_ref: Option<String>,
    content_type: Option<String>,
    status_code: Option<i32>,
    final_url: Option<String>,
    etag: Option<String>,
    last_modified: Option<String>,
    render_mode: String,
    screenshot_ref: Option<String>,
}

const BASELINE_COLUMNS: &str = "id, fetched_at, content_hash, body_encoding, body, \
    body_compressed, body_ref, content_type, status_code, final_url, etag, last_modified, \
    render_mode, screenshot_ref";

async fn decode_baseline(row: RawBaseline, storage: &BodyStorage) -> Baseline {
    let body = match storage
        .resolve_body(
            row.id,
            StoredBody {
                encoding: row.body_encoding,
                plain: row.body,
                compressed: row.body_compressed,
                object_ref: row.body_ref,
            },
        )
        .await
    {
        Ok(Some(text)) => text,
        Ok(None) => String::new(),
        Err(e) => {
            tracing::warn!(
                snapshot_id = %row.id,
                error = %e,
                "could not load baseline snapshot body; falling back to empty body"
            );
            String::new()
        }
    };
    Baseline {
        id: row.id,
        fetched_at: row.fetched_at,
        content_hash: row.content_hash,
        body,
        content_type: row.content_type,
        status_code: row.status_code,
        final_url: row.final_url,
        etag: row.etag,
        last_modified: row.last_modified,
        render_mode: row.render_mode,
        screenshot_ref: row.screenshot_ref,
    }
}

/// The most recent successful snapshot using default inline storage settings.
pub async fn latest_good(
    db: impl PgExecutor<'_>,
    watch_id: Uuid,
) -> sqlx::Result<Option<Baseline>> {
    latest_good_with_storage(db, watch_id, &BodyStorage::default()).await
}

/// The most recent successful snapshot, transparently decompressing and
/// resolving any offloaded object body.
pub async fn latest_good_with_storage(
    db: impl PgExecutor<'_>,
    watch_id: Uuid,
    storage: &BodyStorage,
) -> sqlx::Result<Option<Baseline>> {
    let raw: Option<RawBaseline> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {BASELINE_COLUMNS} FROM snapshots \
         WHERE watch_id = $1 AND error IS NULL \
         ORDER BY fetched_at DESC, id DESC LIMIT 1"
    )))
    .bind(watch_id)
    .fetch_optional(db)
    .await?;
    match raw {
        Some(row) => Ok(Some(decode_baseline(row, storage).await)),
        None => Ok(None),
    }
}

/// A successful snapshot by id (the trusted baseline).
pub async fn good(db: impl PgExecutor<'_>, id: Uuid) -> sqlx::Result<Option<Baseline>> {
    good_with_storage(db, id, &BodyStorage::default()).await
}

/// A successful snapshot by id, resolved through `storage`.
pub async fn good_with_storage(
    db: impl PgExecutor<'_>,
    id: Uuid,
    storage: &BodyStorage,
) -> sqlx::Result<Option<Baseline>> {
    let raw: Option<RawBaseline> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {BASELINE_COLUMNS} FROM snapshots WHERE id = $1 AND error IS NULL"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?;
    match raw {
        Some(row) => Ok(Some(decode_baseline(row, storage).await)),
        None => Ok(None),
    }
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

/// Attach a baseline screenshot to a snapshot that previously had none (for
/// example when an existing HTTP watch is switched to browser render mode and
/// the first browser check finds unchanged HTML).
pub async fn attach_screenshot(
    db: impl PgExecutor<'_>,
    id: Uuid,
    screenshot_ref: &str,
    screenshot_bytes: i32,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE snapshots \
         SET render_mode = 'browser', screenshot_ref = $2, screenshot_bytes = $3 \
         WHERE id = $1 AND screenshot_ref IS NULL",
    )
    .bind(id)
    .bind(screenshot_ref)
    .bind(screenshot_bytes)
    .execute(db)
    .await?;
    Ok(())
}

/// Look up the screenshot object key for a snapshot in `ws`.
/// Returns `Ok(None)` if the snapshot does not exist in `ws`,
/// `Ok(Some(None))` if it exists without a screenshot, or `Ok(Some(Some(key)))`.
pub async fn screenshot_ref(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Option<String>>> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT s.screenshot_ref \
         FROM snapshots s JOIN watches w ON w.id = s.watch_id \
         WHERE s.id = $1 AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(r,)| r))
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
             content_hash, truncated, error, duration_ms, \
             render_mode, screenshot_ref IS NOT NULL AS has_screenshot, render_fallback_reason \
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

#[derive(Debug, FromRow)]
struct RawBodyRow {
    content_hash: Option<String>,
    body_encoding: String,
    body: Option<String>,
    body_compressed: Option<Vec<u8>>,
    body_ref: Option<String>,
}

/// Outcome of loading a snapshot body for the HTTP API.
#[derive(Debug, PartialEq, Eq)]
pub enum SnapshotBody {
    /// Snapshot does not exist in this workspace.
    NotFound,
    /// Snapshot exists but has no body (failed fetch).
    NoBody,
    /// Snapshot body was offloaded to object storage, but the object is absent.
    MissingObject,
    /// Decoded normalised text.
    Text(String),
}

#[derive(Debug, thiserror::Error)]
pub enum BodyLookupError {
    #[error("{0}")]
    Db(#[from] sqlx::Error),
    #[error("{0}")]
    Read(#[from] BodyReadError),
}

/// Load a snapshot body transparently through `storage` (decompressing zstd
/// and resolving any offloaded object key).
pub async fn body_with_storage(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
    storage: &BodyStorage,
) -> Result<SnapshotBody, BodyLookupError> {
    let row: Option<RawBodyRow> = sqlx::query_as(
        "SELECT s.content_hash, s.body_encoding, s.body, s.body_compressed, s.body_ref \
         FROM snapshots s JOIN watches w ON w.id = s.watch_id \
         WHERE s.id = $1 AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await?;

    let Some(row) = row else {
        return Ok(SnapshotBody::NotFound);
    };
    if row.content_hash.is_none() {
        return Ok(SnapshotBody::NoBody);
    }
    let has_ref = row.body_ref.is_some();
    let resolved = storage
        .resolve_body(
            id,
            StoredBody {
                encoding: row.body_encoding,
                plain: row.body,
                compressed: row.body_compressed,
                object_ref: row.body_ref,
            },
        )
        .await?;
    match resolved {
        Some(text) => Ok(SnapshotBody::Text(text)),
        None if has_ref => Ok(SnapshotBody::MissingObject),
        None => Ok(SnapshotBody::NoBody),
    }
}

/// The stored (normalised) body of one snapshot using default inline settings.
/// `Ok(None)` when the snapshot does not exist; `Ok(Some(None))` when it has
/// no body (a failed fetch or missing offloaded object).
pub async fn body(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Option<String>>> {
    match body_with_storage(db, ws, id, &BodyStorage::default()).await {
        Ok(SnapshotBody::NotFound) => Ok(None),
        Ok(SnapshotBody::NoBody | SnapshotBody::MissingObject) => Ok(Some(None)),
        Ok(SnapshotBody::Text(text)) => Ok(Some(Some(text))),
        Err(BodyLookupError::Db(e)) => Err(e),
        Err(BodyLookupError::Read(e)) => Err(sqlx::Error::Decode(Box::new(e))),
    }
}
