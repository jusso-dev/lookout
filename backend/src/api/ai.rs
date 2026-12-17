//! `/api/v1/ai/status`, `POST /api/v1/changes/{id}/analyse` and
//! `POST /api/v1/watches/{id}/selector-suggestions`.
//!
//! Change analysis (`analyse`) marks the change pending for the worker loop.
//! Selector suggestions (`selector-suggestions`) are interactive (like filter
//! previews): the API builds a trimmed, redacted DOM outline from the stored
//! snapshots, takes one call from the shared daily budget, calls the provider
//! under a bounded concurrency semaphore and deadline, and validates every
//! suggested CSS selector against the real HTML document before returning it.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use chrono::{Days, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;
use super::extract::{Json, Path};
use crate::ai::mock::MockAnalyser;
use crate::ai::redact::Redacted;
use crate::ai::selectors::{ValidatedSuggestion, dom_outline_from_docs, validate_suggestions};
use crate::ai::{
    self, AiError, ChangeAnalyser, NoopAnalyser, PROMPT_VERSION, SelectorOutlineInput, Status,
};
use crate::config::{AiConfig, AiProvider, Config};
use crate::db::changes::{self, ChangeDetail};
use crate::db::snapshots::{self, BodyLookupError, SnapshotBody};
use crate::db::{WorkspaceId, ai as db_ai};
use crate::html::{self, HtmlLimits};
use crate::metrics::METRICS;
use crate::storage::BodyReadError;

/// Concurrent selector-suggestion requests allowed per API process.
const MAX_CONCURRENT_SUGGESTIONS: usize = 4;

/// What AI settings and runtime dependencies the API holds. Never logs or
/// exposes the API key or base URL.
#[derive(Clone)]
pub struct AiInfo {
    pub provider: AiProvider,
    pub model: Option<String>,
    pub daily_call_budget: u32,
    pub max_input_chars: usize,
    pub timeout: Duration,
    pub html_limits: HtmlLimits,
    analyser: Arc<dyn ChangeAnalyser>,
    permits: Arc<Semaphore>,
}

impl std::fmt::Debug for AiInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiInfo")
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("daily_call_budget", &self.daily_call_budget)
            .finish_non_exhaustive()
    }
}

impl Default for AiInfo {
    fn default() -> Self {
        Self::from_config(&AiConfig::default())
    }
}

impl AiInfo {
    pub fn from_config(config: &AiConfig) -> Self {
        let analyser: Arc<dyn ChangeAnalyser> = match config.provider {
            AiProvider::Mock => Arc::new(MockAnalyser::default()),
            _ => Arc::new(NoopAnalyser),
        };
        Self {
            provider: config.provider,
            model: config.enabled().then(|| config.model.clone()),
            daily_call_budget: config.daily_call_budget,
            max_input_chars: config.max_input_chars,
            timeout: config.timeout,
            html_limits: HtmlLimits::default(),
            analyser,
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_SUGGESTIONS)),
        }
    }

    pub fn from_full_config(config: &Config) -> Result<Self, String> {
        let analyser = ai::from_config(&config.ai, &config.fetch.user_agent)?;
        Ok(Self {
            provider: config.ai.provider,
            model: config.ai.enabled().then(|| config.ai.model.clone()),
            daily_call_budget: config.ai.daily_call_budget,
            max_input_chars: config.ai.max_input_chars,
            timeout: config.ai.timeout,
            html_limits: config.analysis.html,
            analyser,
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_SUGGESTIONS)),
        })
    }

    /// Replace the provider (used by tests to inject a scripted mock).
    pub fn with_analyser(mut self, analyser: Arc<dyn ChangeAnalyser>) -> Self {
        self.analyser = analyser;
        self
    }

    fn enabled(&self) -> bool {
        self.provider != AiProvider::None
    }
}

pub async fn status(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    let info = &state.ai;
    let today = Utc::now().date_naive();
    let (calls, tokens) = db_ai::usage(&state.pool, today).await?;
    let budget = i64::from(info.daily_call_budget);
    Ok(Json(Status {
        enabled: info.enabled(),
        provider: info.provider.as_str(),
        model: info.model.clone(),
        prompt_version: PROMPT_VERSION,
        daily_call_budget: info.daily_call_budget,
        calls_today: calls,
        tokens_today: tokens,
        budget_remaining: (budget - calls).max(0),
        budget_exhausted: info.enabled() && calls >= budget,
        resets_at: (today + Days::new(1))
            .and_hms_opt(0, 0, 0)
            .expect("midnight")
            .and_utc(),
    }))
}

/// Queue a fresh analysis that replaces the stored one. 202 with the change
/// (now `ai_status: "pending"`).
pub async fn analyse(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<ChangeDetail>), ApiError> {
    // Not found first, so another workspace's change looks like any
    // missing one whatever the AI settings are.
    let watch_enabled = db_ai::watch_enabled_for_change(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("change"))?;
    if !state.ai.enabled() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ai_disabled",
            "AI analysis is not configured on this instance (LOOKOUT_AI_PROVIDER)",
        ));
    }
    if !watch_enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ai_disabled_for_watch",
            "turn on ai_enabled for this watch first",
        ));
    }
    // Read back inside the transaction, so the response shows the pending
    // state even if a worker finishes the analysis straight after commit.
    let mut tx = state.pool.begin().await?;
    if !db_ai::request(&mut *tx, id).await? {
        return Err(ApiError::not_found("change"));
    }
    let change = changes::get(&mut *tx, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("change"))?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(change)))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectorSuggestionsBody {
    /// Specific change to inspect; defaults to the watch's most recent change.
    pub change_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct SelectorSuggestionsResponse {
    pub change_id: Uuid,
    pub suggestions: Vec<ValidatedSuggestion>,
    /// Number of raw model suggestions dropped by validation (invalid, empty
    /// match, too broad, or already ignored).
    pub dropped: usize,
    pub model: String,
    pub prompt_version: &'static str,
}

/// Suggest narrow CSS ignore selectors for noisy regions of a watch's latest
/// (or specified) HTML change, validated against the real snapshot document.
pub async fn selector_suggestions(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(watch_id): Path<Uuid>,
    Json(body): Json<SelectorSuggestionsBody>,
) -> Result<Json<SelectorSuggestionsResponse>, ApiError> {
    let watch = db_ai::watch_selector_meta(&state.pool, ws, watch_id)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;

    if !state.ai.enabled() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ai_disabled",
            "AI analysis is not configured on this instance (LOOKOUT_AI_PROVIDER)",
        ));
    }
    if !watch.ai_enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "ai_disabled_for_watch",
            "turn on ai_enabled for this watch first",
        ));
    }

    let source = db_ai::selector_change_source(&state.pool, ws, watch_id, body.change_id).await?;
    let source = match (source, body.change_id) {
        (Some(s), _) => s,
        (None, Some(_)) => return Err(ApiError::not_found("change")),
        (None, None) => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "no_changes",
                "this watch has no recorded changes yet",
            ));
        }
    };

    let storage = state.data.storage.body_storage();
    let after_body = match source.to_snapshot_id {
        Some(snap_id) => {
            match snapshots::body_with_storage(&state.pool, ws, snap_id, &storage).await {
                Ok(SnapshotBody::Text(text)) => text,
                Ok(SnapshotBody::NotFound | SnapshotBody::NoBody | SnapshotBody::MissingObject) => {
                    return Err(ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "unprocessable_page",
                        "the snapshot body for this change is not available",
                    ));
                }
                Err(BodyLookupError::Db(e)) => return Err(ApiError::from(e)),
                Err(BodyLookupError::Read(BodyReadError::ObjectStore(e))) => {
                    tracing::warn!(snapshot_id = %snap_id, error = %e, "object store unavailable while reading snapshot body");
                    return Err(ApiError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "storage_unavailable",
                        "object storage is temporarily unavailable; try again shortly",
                    ));
                }
                Err(BodyLookupError::Read(BodyReadError::Compression(e))) => {
                    tracing::error!(snapshot_id = %snap_id, error = %e, "failed to decompress snapshot body");
                    return Err(ApiError::internal());
                }
            }
        }
        None => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_page",
                "the snapshot body for this change is not available",
            ));
        }
    };
    let before_body = match source.from_snapshot_id {
        Some(snap_id) => {
            match snapshots::body_with_storage(&state.pool, ws, snap_id, &storage).await {
                Ok(SnapshotBody::Text(text)) => Some(text),
                _ => None,
            }
        }
        None => None,
    };

    if watch.extract_mode != "html"
        || !html::is_html(source.after_content_type.as_deref(), &after_body)
    {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_page",
            "ignore selector suggestions only apply to HTML watches",
        ));
    }

    let limits = state.ai.html_limits;
    // Parse and build the outline inside a sync block so `!Send` `scraper::Html`
    // values are dropped before any `.await`.
    let redacted = {
        let after_doc = html::parse(&after_body, &limits).map_err(|e| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_page",
                format!("could not parse stored HTML: {e}"),
            )
        })?;
        let before_doc = before_body
            .as_deref()
            .filter(|b| html::is_html(None, b))
            .and_then(|b| html::parse(b, &limits).ok());

        let outline = dom_outline_from_docs(
            before_doc.as_ref(),
            &after_doc,
            &source.diff,
            state.ai.max_input_chars,
        );
        Redacted::for_selector_suggestions(
            &SelectorOutlineInput {
                url: &watch.url,
                existing_ignore_selectors: &watch.ignore_selectors,
                dom_outline: &outline.outline,
                outline_truncated: outline.truncated,
            },
            state.ai.max_input_chars,
        )
    };

    let _permit = state.ai.permits.try_acquire().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "too many selector suggestion requests are running; try again shortly",
        )
    })?;

    let day = Utc::now().date_naive();
    if !db_ai::take_call(&state.pool, day, state.ai.daily_call_budget).await? {
        METRICS.ai_budget_exhausted.inc();
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "ai_budget_exhausted",
            "daily AI call budget reached; resets at 00:00 UTC",
        ));
    }

    let deadline = state.ai.timeout * 2 + Duration::from_secs(10);
    let result = tokio::time::timeout(
        deadline,
        state.ai.analyser.suggest_ignore_selectors(&redacted),
    )
    .await
    .unwrap_or(Err(AiError::Timeout));

    let (outcome, tokens_in, tokens_out, latency_ms) = match &result {
        Ok(a) => (
            "ok",
            a.tokens_in,
            a.tokens_out,
            Some(a.latency.as_millis() as u64),
        ),
        Err(_) => ("error", None, None, None),
    };
    METRICS
        .ai_calls
        .get_or_create(&[("operation", "suggest_selectors"), ("outcome", outcome)])
        .inc();
    for (direction, n) in [("in", tokens_in), ("out", tokens_out)] {
        METRICS
            .ai_tokens
            .get_or_create(&[("direction", direction)])
            .inc_by(u64::from(n.unwrap_or(0)));
    }
    let tokens = i64::from(tokens_in.unwrap_or(0)) + i64::from(tokens_out.unwrap_or(0));
    if tokens > 0 {
        db_ai::add_tokens(&state.pool, day, tokens).await?;
    }
    tracing::info!(
        provider = state.ai.analyser.name(),
        model = state.ai.analyser.model(),
        prompt_version = PROMPT_VERSION,
        operation = "suggest_selectors",
        outcome,
        tokens_in,
        tokens_out,
        latency_ms,
        error = result.as_ref().err().map(tracing::field::display),
        "AI call finished"
    );

    let analysed = result.map_err(|e| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "ai_failed",
            format!("AI provider failed: {e}"),
        )
    })?;

    let report = {
        let after_doc = html::parse(&after_body, &limits).map_err(|e| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_page",
                format!("could not parse stored HTML: {e}"),
            )
        })?;
        validate_suggestions(&after_doc, analysed.value, &watch.ignore_selectors)
    };

    Ok(Json(SelectorSuggestionsResponse {
        change_id: source.change_id,
        suggestions: report.suggestions,
        dropped: report.dropped,
        model: state.ai.analyser.model().to_owned(),
        prompt_version: PROMPT_VERSION,
    }))
}
