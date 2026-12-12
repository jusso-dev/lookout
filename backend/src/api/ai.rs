//! `/api/v1/ai/status` and `POST /api/v1/changes/{id}/analyse`.
//!
//! The API never calls a provider itself: a re-run marks the change pending
//! and the worker's AI loop does the work, so requests stay fast and the
//! daily budget is enforced in one place.

use axum::extract::State;
use axum::http::StatusCode;
use chrono::{Days, Utc};
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;
use super::extract::{Json, Path};
use crate::ai::{PROMPT_VERSION, Status};
use crate::config::{AiConfig, AiProvider};
use crate::db::changes::{self, ChangeDetail};
use crate::db::{WorkspaceId, ai};

/// What AI settings the API reports. Never holds the key or base URL.
#[derive(Debug, Clone, Default)]
pub struct AiInfo {
    pub provider: AiProvider,
    pub model: Option<String>,
    pub daily_call_budget: u32,
}

impl AiInfo {
    pub fn from_config(config: &AiConfig) -> Self {
        Self {
            provider: config.provider,
            model: config.enabled().then(|| config.model.clone()),
            daily_call_budget: config.daily_call_budget,
        }
    }

    fn enabled(&self) -> bool {
        self.provider != AiProvider::None
    }
}

pub async fn status(State(state): State<AppState>) -> Result<Json<Status>, ApiError> {
    let info = &state.ai;
    let today = Utc::now().date_naive();
    let (calls, tokens) = ai::usage(&state.pool, today).await?;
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
    let watch_enabled = ai::watch_enabled_for_change(&state.pool, ws, id)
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
    if !ai::request(&mut *tx, id).await? {
        return Err(ApiError::not_found("change"));
    }
    let change = changes::get(&mut *tx, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("change"))?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(change)))
}
