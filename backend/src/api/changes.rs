//! `/api/v1/changes`: the cross-watch queue, change detail and review state.

use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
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
use crate::transfer::changes_export::{self, ExportFilter, ExportFormat};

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
    changes::get_with_limit(
        &state.pool,
        ws,
        id,
        state.data.storage.max_decompressed_bytes,
    )
    .await?
    .map(Json)
    .ok_or_else(|| ApiError::not_found("change"))
}

/// `GET /api/v1/changes/{id}/visual-diff`: the highlighted PNG diff image for a
/// change (#98, #99), scoped to the caller's workspace.
pub async fn visual_diff(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let key = match changes::visual_diff_ref(&state.pool, ws, id).await? {
        None => return Err(ApiError::not_found("change")),
        Some(None) => return Err(ApiError::not_found("visual diff")),
        Some(Some(k)) => k,
    };
    super::snapshots::serve_png(&state, &key, "visual diff").await
}

#[derive(Deserialize)]
pub struct ExportParams {
    /// `csv` (default) or `json`.
    pub format: Option<String>,
    pub watch_id: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub severity: Option<String>,
    pub reviewed: Option<String>,
    /// Include unified diffs (`true` by default).
    pub include_diff: Option<String>,
}

/// `GET /api/v1/changes/export`: stream filtered change history as CSV or JSON (#178).
pub async fn export(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<ExportParams>,
) -> Result<Response, ApiError> {
    let format = ExportFormat::parse(params.format.as_deref())
        .map_err(|m| ApiError::bad_request("invalid_query", m))?;
    let watch_id = optional_uuid("watch_id", params.watch_id.as_deref())?;
    let since = optional_datetime("since", params.since.as_deref())?;
    let until = optional_datetime("until", params.until.as_deref())?;
    if let (Some(s), Some(u)) = (since, until)
        && s > u
    {
        return Err(ApiError::bad_request(
            "invalid_query",
            "since must be on or before until",
        ));
    }
    let reviewed = optional_bool("reviewed", params.reviewed.as_deref())?;
    let severity = match params.severity.as_deref() {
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
    let include_diff =
        optional_bool("include_diff", params.include_diff.as_deref())?.unwrap_or(true);
    let filter = ExportFilter {
        watch_id,
        since,
        until,
        severity,
        reviewed,
        include_diff,
        max_decompressed_bytes: Some(state.data.storage.max_decompressed_bytes),
    };
    let filename = format!(
        "lookout-changes-{}.{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        format.extension()
    );
    let body = match format {
        ExportFormat::Csv => {
            Body::from_stream(changes_export::stream_csv(state.pool.clone(), ws, filter))
        }
        ExportFormat::Json => {
            Body::from_stream(changes_export::stream_json(state.pool.clone(), ws, filter))
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, format.content_type().to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        body,
    )
        .into_response())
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
