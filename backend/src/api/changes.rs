//! `/api/v1/changes`: the cross-watch queue, change detail and review state.

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AppState;
use super::access::Access;
use super::error::ApiError;
use super::extract::{
    Json, Path, Query, optional_bool, optional_datetime, optional_uuid, page_size,
    parse_change_cursor,
};
use crate::db::WorkspaceId;
use crate::db::changes::{self, ChangeDetail, ChangeSummary, ListFilter};
use crate::db::cursor::{ChangeSort, SortOrder};
use crate::signals::Severity;

#[derive(Serialize)]
pub struct ChangeList {
    pub items: Vec<ChangeSummary>,
    pub next_cursor: Option<String>,
}

// No `#[serde(flatten)]` here: it breaks numeric fields in query strings.
#[derive(Deserialize)]
pub struct ListParams {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub reviewed: Option<String>,
    pub watch_id: Option<String>,
    pub severity: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    /// `created_at` (default) or `severity`.
    pub sort: Option<String>,
    /// `desc` (default) or `asc`.
    pub order: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<ListParams>,
) -> Result<Json<ChangeList>, ApiError> {
    let watch_id = optional_uuid("watch_id", params.watch_id.as_deref())?;
    list_filtered(
        &state,
        ws,
        params,
        ListFilter {
            watch_id,
            ..ListFilter::default()
        },
    )
    .await
    .map(Json)
}

/// Shared by `/changes` and `/watches/{id}/changes`.
pub async fn list_filtered(
    state: &AppState,
    ws: WorkspaceId,
    params: ListParams,
    mut filter: ListFilter,
) -> Result<ChangeList, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let sort = ChangeSort::parse(params.sort.as_deref())
        .map_err(|m| ApiError::bad_request("invalid_query", m))?;
    let order = SortOrder::parse(params.order.as_deref())
        .map_err(|m| ApiError::bad_request("invalid_query", m))?;
    let cursor = parse_change_cursor(params.cursor.as_deref(), sort, order)?;
    filter.reviewed = optional_bool("reviewed", params.reviewed.as_deref())?;
    filter.severity = match params.severity.as_deref() {
        None | Some("") => None,
        Some(raw) => Some(
            Severity::parse(raw)
                .map(|s| s.as_str().to_owned())
                .ok_or_else(|| {
                    ApiError::bad_request(
                        "invalid_query",
                        "severity must be one of none, low, medium, high, critical",
                    )
                })?,
        ),
    };
    filter.since = optional_datetime("since", params.since.as_deref())?;
    filter.until = optional_datetime("until", params.until.as_deref())?;
    let page = changes::list(&state.pool, ws, filter, sort, order, cursor, limit).await?;
    Ok(ChangeList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    })
}

pub async fn get(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<ChangeDetail>, ApiError> {
    changes::get(&state.pool, ws, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("change"))
}

/// Mark reviewed. Repeating it is fine and keeps the first `reviewed_at`.
pub async fn review(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
) -> Result<Json<ChangeDetail>, ApiError> {
    let ws = access.workspace;
    if !changes::mark_reviewed(&state.pool, ws, id, access.user_id).await? {
        return Err(ApiError::not_found("change"));
    }
    get(State(state), ws, Path(id)).await
}

/// Clear reviewed state. Repeating it is fine.
pub async fn unreview(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if changes::clear_reviewed(&state.pool, ws, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("change"))
    }
}

/// 404 unless the change is in the workspace.
pub async fn ensure_exists(state: &AppState, ws: WorkspaceId, id: Uuid) -> Result<(), ApiError> {
    if changes::exists(&state.pool, ws, id).await? {
        Ok(())
    } else {
        Err(ApiError::not_found("change"))
    }
}
