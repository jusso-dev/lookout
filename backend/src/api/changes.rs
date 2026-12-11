//! `/api/v1/changes`: the cross-watch queue, change detail and review state.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;
use super::extract::{Json, Path, Query, optional_bool, page_size, parse_cursor};
use crate::db::changes::{self, ChangeDetail, ChangeSummary, ListFilter};

#[derive(Serialize)]
pub struct ChangeList {
    items: Vec<ChangeSummary>,
    next_cursor: Option<String>,
}

// No `#[serde(flatten)]` here: it breaks numeric fields in query strings.
#[derive(Deserialize)]
pub struct ListParams {
    cursor: Option<String>,
    limit: Option<u32>,
    reviewed: Option<String>,
    watch_id: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    Query(params): Query<ListParams>,
) -> Result<Json<ChangeList>, ApiError> {
    let watch_id = match params.watch_id.as_deref() {
        None | Some("") => None,
        Some(raw) => Some(
            Uuid::parse_str(raw)
                .map_err(|_| ApiError::bad_request("invalid_query", "watch_id must be a UUID"))?,
        ),
    };
    list_filtered(
        &state,
        params,
        ListFilter {
            watch_id,
            reviewed: None,
        },
    )
    .await
    .map(Json)
}

/// Shared by `/changes` and `/watches/{id}/changes`.
pub async fn list_filtered(
    state: &AppState,
    params: ListParams,
    mut filter: ListFilter,
) -> Result<ChangeList, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    filter.reviewed = optional_bool("reviewed", params.reviewed.as_deref())?;
    let page = changes::list(&state.pool, filter, cursor, limit).await?;
    Ok(ChangeList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    })
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ChangeDetail>, ApiError> {
    changes::get(&state.pool, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("change"))
}

/// Mark reviewed. Repeating it is fine and keeps the first `reviewed_at`.
pub async fn review(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<ChangeDetail>, ApiError> {
    if !changes::mark_reviewed(&state.pool, id).await? {
        return Err(ApiError::not_found("change"));
    }
    get(State(state), Path(id)).await
}

/// Clear reviewed state. Repeating it is fine.
pub async fn unreview(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if changes::clear_reviewed(&state.pool, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("change"))
    }
}
