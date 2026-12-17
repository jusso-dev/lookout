//! AI analysis queue, results and the daily call budget.
//!
//! A change is queued by setting `ai_status = 'pending'` (when it is created
//! on a watch with `ai_enabled`, or by a re-run request). The AI runner
//! claims pending rows with `SKIP LOCKED` and a lease, and only the claim
//! that is current may write the result, so a re-run during an analysis
//! wins. Nothing here touches severity, signals or deliveries.

use chrono::NaiveDate;
use sqlx::types::Json;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use crate::ai::Classification;
use crate::signals::Signal;
use crate::storage::{DEFAULT_MAX_DECOMPRESSED_BYTES, decode_diff_limited};

/// What the runner needs to analyse one change.
#[derive(Debug, Clone)]
pub struct Pending {
    pub id: Uuid,
    pub claim: Uuid,
    pub watch_url: String,
    pub diff: String,
    pub signals: Json<Vec<Signal>>,
    pub severity: String,
}

#[derive(Debug, FromRow)]
struct RawPending {
    id: Uuid,
    claim: Uuid,
    watch_url: String,
    diff_encoding: String,
    diff: Option<String>,
    diff_compressed: Option<Vec<u8>>,
    signals: Json<Vec<Signal>>,
    severity: String,
}

/// Claim up to `batch` pending changes for `lease_secs`, oldest first, on
/// watches that still have AI on.
pub async fn claim_pending(
    pool: &PgPool,
    batch: i64,
    lease_secs: f64,
) -> sqlx::Result<Vec<Pending>> {
    let raw: Vec<RawPending> = sqlx::query_as(
        "WITH claimed AS ( \
             UPDATE changes c SET \
                 ai_next_attempt_at = now() + make_interval(secs => $2), \
                 ai_claim = gen_random_uuid() \
             WHERE c.id IN ( \
                 SELECT c2.id FROM changes c2 JOIN watches w ON w.id = c2.watch_id \
                 WHERE c2.ai_status = 'pending' AND c2.ai_next_attempt_at <= now() \
                   AND w.ai_enabled \
                 ORDER BY c2.ai_next_attempt_at, c2.created_at \
                 LIMIT $1 \
                 FOR UPDATE OF c2 SKIP LOCKED) \
             RETURNING c.id, c.ai_claim, c.watch_id, c.diff_encoding, c.diff, \
                 c.diff_compressed, c.signals, c.severity, c.created_at) \
         SELECT claimed.id, claimed.ai_claim AS claim, w.url AS watch_url, \
             claimed.diff_encoding, claimed.diff, claimed.diff_compressed, \
             claimed.signals, claimed.severity \
         FROM claimed JOIN watches w ON w.id = claimed.watch_id \
         ORDER BY claimed.created_at, claimed.id",
    )
    .bind(batch)
    .bind(lease_secs)
    .fetch_all(pool)
    .await?;

    raw.into_iter()
        .map(|r| {
            let diff = decode_diff_limited(
                &r.diff_encoding,
                r.diff,
                r.diff_compressed,
                DEFAULT_MAX_DECOMPRESSED_BYTES,
            )
            .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
            Ok(Pending {
                id: r.id,
                claim: r.claim,
                watch_url: r.watch_url,
                diff,
                signals: r.signals,
                severity: r.severity,
            })
        })
        .collect()
}

/// Drop queued work for watches whose AI toggle was turned off since, or
/// all queued work when AI is off for the instance.
pub async fn cancel_pending(pool: &PgPool, instance_enabled: bool) -> sqlx::Result<u64> {
    let result = sqlx::query(
        "UPDATE changes c SET ai_status = NULL, ai_next_attempt_at = NULL, ai_claim = NULL \
         FROM watches w \
         WHERE w.id = c.watch_id AND c.ai_status = 'pending' \
           AND NOT ($1 AND w.ai_enabled)",
    )
    .bind(instance_enabled)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// The outcome of one analysis.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome<'a> {
    /// At least one of summary and classification came back. A failed half
    /// is `None` and its error is kept in `error`.
    Done {
        summary: Option<&'a str>,
        classification: Option<&'a Classification>,
        model: &'a str,
        latency_ms: i32,
        tokens_in: Option<i32>,
        tokens_out: Option<i32>,
        error: Option<String>,
    },
    Failed {
        error: String,
    },
    BudgetExhausted,
}

/// Clears the claim; only the current claim may write.
macro_rules! release {
    () => {
        " ai_next_attempt_at = NULL, ai_claim = NULL WHERE id = $1 AND ai_claim = $2"
    };
}

/// Store an outcome if `claim` is still current. Returns false when the
/// row was re-queued or deleted in the meantime.
pub async fn record(
    pool: &PgPool,
    id: Uuid,
    claim: Uuid,
    outcome: &Outcome<'_>,
) -> sqlx::Result<bool> {
    let query = match outcome {
        Outcome::Done {
            summary,
            classification,
            model,
            latency_ms,
            tokens_in,
            tokens_out,
            error,
        } => sqlx::query(concat!(
            "UPDATE changes SET ai_status = 'done', ai_summary = $3, ai_verdict = $4, \
                 ai_confidence = $5, ai_reasons = $6, ai_model = $7, \
                 ai_prompt_version = $8, ai_latency_ms = $9, ai_tokens_in = $10, \
                 ai_tokens_out = $11, ai_error = $12, ai_analysed_at = now(),",
            release!()
        ))
        .bind(id)
        .bind(claim)
        .bind(*summary)
        .bind(classification.map(|c| c.verdict.as_str()))
        .bind(classification.map(|c| c.confidence))
        .bind(classification.map(|c| Json(c.reasons.clone())))
        .bind(*model)
        .bind(crate::ai::PROMPT_VERSION)
        .bind(*latency_ms)
        .bind(*tokens_in)
        .bind(*tokens_out)
        .bind(error),
        Outcome::Failed { error } => sqlx::query(concat!(
            "UPDATE changes SET ai_status = 'failed', ai_error = $3,",
            release!()
        ))
        .bind(id)
        .bind(claim)
        .bind(error),
        Outcome::BudgetExhausted => sqlx::query(concat!(
            "UPDATE changes SET ai_status = 'budget_exhausted', \
                 ai_error = 'daily AI call budget reached',",
            release!()
        ))
        .bind(id)
        .bind(claim),
    };
    Ok(query.execute(pool).await?.rows_affected() > 0)
}

/// Queue a change for (re-)analysis now. Clears earlier results, so the
/// re-run replaces them. Returns false if the change does not exist.
pub async fn request(db: impl PgExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE changes SET ai_status = 'pending', ai_next_attempt_at = now(), ai_claim = NULL, \
             ai_summary = NULL, ai_verdict = NULL, ai_confidence = NULL, ai_reasons = NULL, \
             ai_model = NULL, ai_prompt_version = NULL, ai_latency_ms = NULL, \
             ai_tokens_in = NULL, ai_tokens_out = NULL, ai_error = NULL, ai_analysed_at = NULL \
         WHERE id = $1",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Whether `claim` still owns the change and its watch still has AI on.
/// Checked before each provider call, so turning AI off for a watch (or a
/// re-run taking over the claim) stops data being sent mid-batch.
pub async fn claim_current(pool: &PgPool, id: Uuid, claim: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM changes c JOIN watches w ON w.id = c.watch_id \
             WHERE c.id = $1 AND c.ai_claim = $2 AND c.ai_status = 'pending' AND w.ai_enabled)",
    )
    .bind(id)
    .bind(claim)
    .fetch_one(pool)
    .await
}

/// Whether AI is on for the change's watch, or `None` if no such change.
/// `None` when the change is not in the workspace.
pub async fn watch_enabled_for_change(
    pool: &PgPool,
    ws: super::WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<bool>> {
    sqlx::query_scalar(
        "SELECT w.ai_enabled FROM changes c JOIN watches w ON w.id = c.watch_id \
         WHERE c.id = $1 AND w.workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(pool)
    .await
}

/// Take one call from today's (UTC) budget. Returns false, taking nothing,
/// when `limit` calls were already made today. Atomic across workers.
pub async fn take_call(pool: &PgPool, day: NaiveDate, limit: u32) -> sqlx::Result<bool> {
    if limit == 0 {
        return Ok(false);
    }
    let taken: Option<i32> = sqlx::query_scalar(
        "INSERT INTO ai_usage (day, calls) VALUES ($1, 1) \
         ON CONFLICT (day) DO UPDATE SET calls = ai_usage.calls + 1 \
             WHERE ai_usage.calls < $2 \
         RETURNING calls",
    )
    .bind(day)
    .bind(i32::try_from(limit).unwrap_or(i32::MAX))
    .fetch_optional(pool)
    .await?;
    Ok(taken.is_some())
}

pub async fn add_tokens(pool: &PgPool, day: NaiveDate, tokens: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE ai_usage SET tokens = tokens + $2 WHERE day = $1")
        .bind(day)
        .bind(tokens)
        .execute(pool)
        .await?;
    Ok(())
}

/// Calls and tokens used on `day`.
pub async fn usage(pool: &PgPool, day: NaiveDate) -> sqlx::Result<(i64, i64)> {
    let row: Option<(i32, i64)> =
        sqlx::query_as("SELECT calls, tokens FROM ai_usage WHERE day = $1")
            .bind(day)
            .fetch_optional(pool)
            .await?;
    Ok(row.map_or((0, 0), |(calls, tokens)| (i64::from(calls), tokens)))
}

/// Watch metadata needed for selector suggestions.
#[derive(Debug, Clone, FromRow)]
pub struct WatchSelectorMeta {
    pub url: String,
    pub ai_enabled: bool,
    pub ignore_selectors: Vec<String>,
    pub extract_mode: String,
}

/// Change metadata and snapshot ids for one change, used to build a trimmed
/// DOM outline and validate suggested CSS selectors against the real HTML
/// document (bodies are loaded via `snapshots::body_with_storage`).
#[derive(Debug, Clone)]
pub struct SelectorChangeSource {
    pub change_id: Uuid,
    pub diff: String,
    pub from_snapshot_id: Option<Uuid>,
    pub to_snapshot_id: Option<Uuid>,
    pub after_content_type: Option<String>,
}

#[derive(Debug, FromRow)]
struct RawSelectorChangeSource {
    change_id: Uuid,
    diff_encoding: String,
    diff: Option<String>,
    diff_compressed: Option<Vec<u8>>,
    from_snapshot_id: Option<Uuid>,
    to_snapshot_id: Option<Uuid>,
    after_content_type: Option<String>,
}

pub async fn watch_selector_meta(
    pool: &PgPool,
    ws: super::WorkspaceId,
    watch_id: Uuid,
) -> sqlx::Result<Option<WatchSelectorMeta>> {
    sqlx::query_as(
        "SELECT url, ai_enabled, ignore_selectors, extract_mode FROM watches \
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(watch_id)
    .bind(ws)
    .fetch_optional(pool)
    .await
}

/// Load a specific change (or the latest change when `change_id` is `None`)
/// for `watch_id`, decoding compressed diffs transparently.
pub async fn selector_change_source(
    pool: &PgPool,
    ws: super::WorkspaceId,
    watch_id: Uuid,
    change_id: Option<Uuid>,
) -> sqlx::Result<Option<SelectorChangeSource>> {
    let raw: Option<RawSelectorChangeSource> = sqlx::query_as(
        "SELECT c.id AS change_id, c.diff_encoding, c.diff, c.diff_compressed, \
                c.from_snapshot_id, c.to_snapshot_id, \
                s_to.content_type AS after_content_type \
         FROM changes c \
         JOIN watches w ON w.id = c.watch_id \
         LEFT JOIN snapshots s_to ON s_to.id = c.to_snapshot_id \
         WHERE c.watch_id = $1 AND w.workspace_id = $2 \
           AND ($3::uuid IS NULL OR c.id = $3) \
         ORDER BY c.created_at DESC, c.id DESC \
         LIMIT 1",
    )
    .bind(watch_id)
    .bind(ws)
    .bind(change_id)
    .fetch_optional(pool)
    .await?;

    raw.map(|r| {
        let diff = decode_diff_limited(
            &r.diff_encoding,
            r.diff,
            r.diff_compressed,
            DEFAULT_MAX_DECOMPRESSED_BYTES,
        )
        .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
        Ok(SelectorChangeSource {
            change_id: r.change_id,
            diff,
            from_snapshot_id: r.from_snapshot_id,
            to_snapshot_id: r.to_snapshot_id,
            after_content_type: r.after_content_type,
        })
    })
    .transpose()
}
