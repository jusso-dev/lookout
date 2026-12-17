//! Change rows: list, detail and review state.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::types::Json;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{ChangeCursor, ChangeSort, Page, SortOrder};
use crate::signals::Signal;
use crate::storage::{
    BodyStorage, DEFAULT_MAX_DECOMPRESSED_BYTES, PreparedDiff, decode_diff_limited,
};

/// List item. Never includes the diff or snapshot bodies.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ChangeSummary {
    pub id: Uuid,
    pub watch_id: Uuid,
    pub watch_name: String,
    pub watch_url: String,
    pub created_at: DateTime<Utc>,
    pub severity: String,
    pub signal_count: i32,
    pub added_lines: i32,
    pub removed_lines: i32,
    pub reviewed_at: Option<DateTime<Utc>>,
    pub ai_status: Option<String>,
    pub ai_verdict: Option<String>,
    pub visual_change_pct: Option<f32>,
}

/// Full change, including the diff. Still no snapshot bodies.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ChangeDetail {
    pub id: Uuid,
    pub watch_id: Uuid,
    pub watch_name: String,
    pub watch_url: String,
    pub created_at: DateTime<Utc>,
    pub from_snapshot_id: Uuid,
    pub to_snapshot_id: Uuid,
    pub from_fetched_at: DateTime<Utc>,
    pub to_fetched_at: DateTime<Utc>,
    pub diff: String,
    pub added_lines: i32,
    pub removed_lines: i32,
    pub signals: Json<Vec<Signal>>,
    pub severity: String,
    /// Visual comparison fields (Epic 8).
    pub visual_change_pct: Option<f32>,
    pub has_visual_diff: bool,
    pub from_has_screenshot: bool,
    pub to_has_screenshot: bool,
    pub to_render_mode: String,
    pub to_render_fallback_reason: Option<String>,
    pub watch_render_mode: String,
    /// Advisory AI fields (Epic 5); all null when AI is off for the watch.
    /// `ai_status`: `pending`, `done`, `failed` or `budget_exhausted`.
    pub ai_status: Option<String>,
    pub ai_summary: Option<String>,
    /// `likely_defacement`, `benign_churn` or `uncertain`.
    pub ai_verdict: Option<String>,
    pub ai_confidence: Option<f32>,
    pub ai_reasons: Option<Json<Vec<String>>>,
    pub ai_model: Option<String>,
    pub ai_prompt_version: Option<String>,
    pub ai_latency_ms: Option<i32>,
    pub ai_tokens_in: Option<i32>,
    pub ai_tokens_out: Option<i32>,
    pub ai_error: Option<String>,
    pub ai_analysed_at: Option<DateTime<Utc>>,
    pub reviewed_at: Option<DateTime<Utc>>,
    /// Older change on the same watch.
    pub prev_id: Option<Uuid>,
    /// Newer change on the same watch.
    pub next_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct NewChange<'a> {
    pub watch_id: Uuid,
    pub from_snapshot_id: Uuid,
    pub to_snapshot_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub diff: &'a str,
    pub added_lines: i32,
    pub removed_lines: i32,
    pub signals: &'a [Signal],
    pub severity: &'a str,
    /// Queue AI analysis if the watch has it on. Never affects severity.
    pub queue_ai: bool,
    pub visual_diff_ref: Option<&'a str>,
    pub visual_diff_bytes: i32,
    pub visual_change_pct: Option<f32>,
}

pub async fn insert(db: impl PgExecutor<'_>, c: &NewChange<'_>) -> sqlx::Result<Uuid> {
    insert_prepared(db, c, &PreparedDiff::plain(c.diff.to_owned())).await
}

/// Insert a change row, compressing the diff when enabled in `storage`.
pub async fn insert_with_storage(
    db: impl PgExecutor<'_>,
    c: &NewChange<'_>,
    storage: &BodyStorage,
) -> sqlx::Result<Uuid> {
    let prepared = storage.prepare_diff(c.diff);
    insert_prepared(db, c, &prepared).await
}

async fn insert_prepared(
    db: impl PgExecutor<'_>,
    c: &NewChange<'_>,
    prepared: &PreparedDiff,
) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, created_at, \
             diff, diff_encoding, diff_compressed, added_lines, removed_lines, signals, \
             severity, ai_status, ai_next_attempt_at, \
             visual_diff_ref, visual_diff_bytes, visual_change_pct) \
         SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, \
             CASE WHEN $13 AND w.ai_enabled THEN 'pending' END, \
             CASE WHEN $13 AND w.ai_enabled THEN now() END, \
             $14, $15, $16 \
         FROM watches w WHERE w.id = $2",
    )
    .bind(id)
    .bind(c.watch_id)
    .bind(c.from_snapshot_id)
    .bind(c.to_snapshot_id)
    .bind(c.created_at)
    .bind(prepared.plain.as_deref())
    .bind(prepared.encoding.as_str())
    .bind(prepared.compressed.as_deref())
    .bind(c.added_lines)
    .bind(c.removed_lines)
    .bind(Json(c.signals))
    .bind(c.severity)
    .bind(c.queue_ai)
    .bind(c.visual_diff_ref)
    .bind(c.visual_diff_bytes)
    .bind(c.visual_change_pct)
    .execute(db)
    .await?;
    Ok(id)
}

#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub watch_id: Option<Uuid>,
    pub reviewed: Option<bool>,
    pub severity: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

fn severity_rank(s: &str) -> i32 {
    match s {
        "none" => 1,
        "low" => 2,
        "medium" => 3,
        "high" => 4,
        "critical" => 5,
        _ => 1,
    }
}

/// List changes with filtering, sorting and keyset pagination.
pub async fn list(
    pool: &PgPool,
    ws: WorkspaceId,
    filter: ListFilter,
    sort: ChangeSort,
    order: SortOrder,
    cursor: Option<ChangeCursor>,
    limit: u32,
) -> sqlx::Result<Page<ChangeSummary, ChangeCursor>> {
    const SELECT: &str = "SELECT c.id, c.watch_id, w.name AS watch_name, w.url AS watch_url, \
        c.created_at, c.severity, jsonb_array_length(c.signals) AS signal_count, \
        c.added_lines, c.removed_lines, c.reviewed_at, c.ai_status, c.ai_verdict, \
        c.visual_change_pct \
        FROM changes c JOIN watches w ON w.id = c.watch_id \
        WHERE w.workspace_id = $1 \
          AND ($2::uuid IS NULL OR c.watch_id = $2) \
          AND ($3::bool IS NULL OR (c.reviewed_at IS NOT NULL) = $3) \
          AND ($4::text IS NULL OR c.severity = $4) \
          AND ($5::timestamptz IS NULL OR c.created_at >= $5) \
          AND ($6::timestamptz IS NULL OR c.created_at <= $6)";

    const RANK: &str = "array_position(ARRAY['none','low','medium','high','critical'], c.severity)";
    let fetch_limit = i64::from(limit) + 1;

    let rows: Vec<ChangeSummary> = match (sort, order) {
        (ChangeSort::CreatedAt, SortOrder::Desc) => {
            let (at, id) = match cursor {
                Some(ChangeCursor::CreatedAt { at, id, .. }) => (Some(at), Some(id)),
                _ => (None, None),
            };
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{SELECT} AND ($7::timestamptz IS NULL OR (c.created_at, c.id) < ($7, $8)) \
                 ORDER BY c.created_at DESC, c.id DESC LIMIT $9"
            )))
            .bind(ws)
            .bind(filter.watch_id)
            .bind(filter.reviewed)
            .bind(&filter.severity)
            .bind(filter.since)
            .bind(filter.until)
            .bind(at)
            .bind(id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        (ChangeSort::CreatedAt, SortOrder::Asc) => {
            let (at, id) = match cursor {
                Some(ChangeCursor::CreatedAt { at, id, .. }) => (Some(at), Some(id)),
                _ => (None, None),
            };
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{SELECT} AND ($7::timestamptz IS NULL OR (c.created_at, c.id) > ($7, $8)) \
                 ORDER BY c.created_at ASC, c.id ASC LIMIT $9"
            )))
            .bind(ws)
            .bind(filter.watch_id)
            .bind(filter.reviewed)
            .bind(&filter.severity)
            .bind(filter.since)
            .bind(filter.until)
            .bind(at)
            .bind(id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        (ChangeSort::Severity, SortOrder::Desc) => {
            let (rank, at, id) = match cursor {
                Some(ChangeCursor::Severity { rank, at, id, .. }) => {
                    (Some(rank), Some(at), Some(id))
                }
                _ => (None, None, None),
            };
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{SELECT} AND ($7::int4 IS NULL OR ({RANK}, c.created_at, c.id) < ($7, $8, $9)) \
                 ORDER BY {RANK} DESC, c.created_at DESC, c.id DESC LIMIT $10"
            )))
            .bind(ws)
            .bind(filter.watch_id)
            .bind(filter.reviewed)
            .bind(&filter.severity)
            .bind(filter.since)
            .bind(filter.until)
            .bind(rank)
            .bind(at)
            .bind(id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
        (ChangeSort::Severity, SortOrder::Asc) => {
            let (rank, at, id) = match cursor {
                Some(ChangeCursor::Severity { rank, at, id, .. }) => {
                    (Some(rank), Some(at), Some(id))
                }
                _ => (None, None, None),
            };
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "{SELECT} AND ($7::int4 IS NULL OR ({RANK}, c.created_at, c.id) > ($7, $8, $9)) \
                 ORDER BY {RANK} ASC, c.created_at ASC, c.id ASC LIMIT $10"
            )))
            .bind(ws)
            .bind(filter.watch_id)
            .bind(filter.reviewed)
            .bind(&filter.severity)
            .bind(filter.since)
            .bind(filter.until)
            .bind(rank)
            .bind(at)
            .bind(id)
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
    };

    Ok(Page::from_rows(rows, limit, |c| match sort {
        ChangeSort::CreatedAt => ChangeCursor::CreatedAt {
            order,
            at: c.created_at,
            id: c.id,
        },
        ChangeSort::Severity => ChangeCursor::Severity {
            order,
            rank: severity_rank(&c.severity),
            at: c.created_at,
            id: c.id,
        },
    }))
}

#[derive(Debug, FromRow)]
struct RawChangeDetail {
    id: Uuid,
    watch_id: Uuid,
    watch_name: String,
    watch_url: String,
    created_at: DateTime<Utc>,
    from_snapshot_id: Uuid,
    to_snapshot_id: Uuid,
    from_fetched_at: DateTime<Utc>,
    to_fetched_at: DateTime<Utc>,
    diff_encoding: String,
    diff: Option<String>,
    diff_compressed: Option<Vec<u8>>,
    added_lines: i32,
    removed_lines: i32,
    signals: Json<Vec<Signal>>,
    severity: String,
    visual_change_pct: Option<f32>,
    has_visual_diff: bool,
    from_has_screenshot: bool,
    to_has_screenshot: bool,
    to_render_mode: String,
    to_render_fallback_reason: Option<String>,
    watch_render_mode: String,
    ai_status: Option<String>,
    ai_summary: Option<String>,
    ai_verdict: Option<String>,
    ai_confidence: Option<f32>,
    ai_reasons: Option<Json<Vec<String>>>,
    ai_model: Option<String>,
    ai_prompt_version: Option<String>,
    ai_latency_ms: Option<i32>,
    ai_tokens_in: Option<i32>,
    ai_tokens_out: Option<i32>,
    ai_error: Option<String>,
    ai_analysed_at: Option<DateTime<Utc>>,
    reviewed_at: Option<DateTime<Utc>>,
    prev_id: Option<Uuid>,
    next_id: Option<Uuid>,
}

pub async fn get(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<ChangeDetail>> {
    get_with_limit(db, ws, id, DEFAULT_MAX_DECOMPRESSED_BYTES).await
}

pub async fn get_with_limit(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
    max_decompressed_bytes: usize,
) -> sqlx::Result<Option<ChangeDetail>> {
    let raw: Option<RawChangeDetail> = sqlx::query_as(
        "SELECT c.id, c.watch_id, w.name AS watch_name, w.url AS watch_url, c.created_at, \
             c.from_snapshot_id, c.to_snapshot_id, \
             fs.fetched_at AS from_fetched_at, ts.fetched_at AS to_fetched_at, \
             c.diff_encoding, c.diff, c.diff_compressed, \
             c.added_lines, c.removed_lines, c.signals, c.severity, \
             c.visual_change_pct, \
             c.visual_diff_ref IS NOT NULL AS has_visual_diff, \
             fs.screenshot_ref IS NOT NULL AS from_has_screenshot, \
             ts.screenshot_ref IS NOT NULL AS to_has_screenshot, \
             ts.render_mode AS to_render_mode, \
             ts.render_fallback_reason AS to_render_fallback_reason, \
             w.render_mode AS watch_render_mode, \
             c.ai_status, c.ai_summary, c.ai_verdict, c.ai_confidence, c.ai_reasons, \
             c.ai_model, c.ai_prompt_version, c.ai_latency_ms, c.ai_tokens_in, \
             c.ai_tokens_out, c.ai_error, c.ai_analysed_at, c.reviewed_at, \
             (SELECT p.id FROM changes p \
                WHERE p.watch_id = c.watch_id AND (p.created_at, p.id) < (c.created_at, c.id) \
                ORDER BY p.created_at DESC, p.id DESC LIMIT 1) AS prev_id, \
             (SELECT n.id FROM changes n \
                WHERE n.watch_id = c.watch_id AND (n.created_at, n.id) > (c.created_at, c.id) \
                ORDER BY n.created_at, n.id LIMIT 1) AS next_id \
         FROM changes c \
         JOIN watches w ON w.id = c.watch_id \
         JOIN snapshots fs ON fs.id = c.from_snapshot_id \
         JOIN snapshots ts ON ts.id = c.to_snapshot_id \
         WHERE c.id = $1 AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await?;

    let Some(r) = raw else {
        return Ok(None);
    };
    let diff = decode_diff_limited(
        &r.diff_encoding,
        r.diff,
        r.diff_compressed,
        max_decompressed_bytes,
    )
    .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;

    Ok(Some(ChangeDetail {
        id: r.id,
        watch_id: r.watch_id,
        watch_name: r.watch_name,
        watch_url: r.watch_url,
        created_at: r.created_at,
        from_snapshot_id: r.from_snapshot_id,
        to_snapshot_id: r.to_snapshot_id,
        from_fetched_at: r.from_fetched_at,
        to_fetched_at: r.to_fetched_at,
        diff,
        added_lines: r.added_lines,
        removed_lines: r.removed_lines,
        signals: r.signals,
        severity: r.severity,
        visual_change_pct: r.visual_change_pct,
        has_visual_diff: r.has_visual_diff,
        from_has_screenshot: r.from_has_screenshot,
        to_has_screenshot: r.to_has_screenshot,
        to_render_mode: r.to_render_mode,
        to_render_fallback_reason: r.to_render_fallback_reason,
        watch_render_mode: r.watch_render_mode,
        ai_status: r.ai_status,
        ai_summary: r.ai_summary,
        ai_verdict: r.ai_verdict,
        ai_confidence: r.ai_confidence,
        ai_reasons: r.ai_reasons,
        ai_model: r.ai_model,
        ai_prompt_version: r.ai_prompt_version,
        ai_latency_ms: r.ai_latency_ms,
        ai_tokens_in: r.ai_tokens_in,
        ai_tokens_out: r.ai_tokens_out,
        ai_error: r.ai_error,
        ai_analysed_at: r.ai_analysed_at,
        reviewed_at: r.reviewed_at,
        prev_id: r.prev_id,
        next_id: r.next_id,
    }))
}

/// Mark reviewed by `user` (none when auth is off). Idempotent: an
/// already-reviewed change keeps its original `reviewed_at` and reviewer.
/// Returns false if the change does not exist in the workspace.
pub async fn mark_reviewed(
    pool: &PgPool,
    ws: WorkspaceId,
    id: Uuid,
    user: Option<Uuid>,
) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE changes c SET reviewed_by = CASE WHEN c.reviewed_at IS NULL \
                 THEN $3 ELSE c.reviewed_by END, \
             reviewed_at = COALESCE(c.reviewed_at, now()) \
         FROM watches w WHERE c.id = $1 AND w.id = c.watch_id AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .bind(user)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Clear review state. Idempotent. Returns false if the change does not exist.
pub async fn clear_reviewed(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE changes c SET reviewed_at = NULL, reviewed_by = NULL \
         FROM watches w WHERE c.id = $1 AND w.id = c.watch_id AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Whether the change exists in the workspace.
pub async fn exists(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM changes c JOIN watches w ON w.id = c.watch_id \
         WHERE c.id = $1 AND w.workspace_id = $2)",
    )
    .bind(id)
    .bind(ws)
    .fetch_one(pool)
    .await
}

/// A change event row with its monotonic SSE sequence id (#125).
#[derive(Debug, Clone, FromRow)]
pub struct ChangeEventRow {
    pub seq: i64,
    #[sqlx(flatten)]
    pub summary: ChangeSummary,
}

/// Current maximum change sequence number across the database (0 when empty).
pub async fn latest_seq(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM changes")
        .fetch_one(pool)
        .await
}

/// Fetch new changes strictly after `after_seq` for one workspace, in
/// ascending sequence order, optionally filtered by `watch_id` and `severity`.
pub async fn list_after_seq(
    pool: &PgPool,
    ws: WorkspaceId,
    after_seq: i64,
    watch_id: Option<Uuid>,
    severity: Option<&str>,
    limit: i64,
) -> sqlx::Result<Vec<ChangeEventRow>> {
    sqlx::query_as(
        "SELECT c.seq, c.id, c.watch_id, w.name AS watch_name, w.url AS watch_url, \
             c.created_at, c.severity, jsonb_array_length(c.signals) AS signal_count, \
             c.added_lines, c.removed_lines, c.reviewed_at, c.ai_status, c.ai_verdict, \
             c.visual_change_pct \
         FROM changes c JOIN watches w ON w.id = c.watch_id \
         WHERE w.workspace_id = $1 \
           AND c.seq > $2 \
           AND ($3::uuid IS NULL OR c.watch_id = $3) \
           AND ($4::text IS NULL OR c.severity = $4) \
         ORDER BY c.seq ASC \
         LIMIT $5",
    )
    .bind(ws)
    .bind(after_seq)
    .bind(watch_id)
    .bind(severity)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// Look up the visual diff object key for a change in `ws`.
/// Returns `Ok(None)` if the change does not exist in `ws`,
/// `Ok(Some(None))` if it exists without a visual diff image, or `Ok(Some(Some(key)))`.
pub async fn visual_diff_ref(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Option<String>>> {
    let row: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT c.visual_diff_ref \
         FROM changes c JOIN watches w ON w.id = c.watch_id \
         WHERE c.id = $1 AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(r,)| r))
}
