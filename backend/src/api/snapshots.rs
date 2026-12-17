//! `GET /api/v1/snapshots/{id}/body`: the stored text of a snapshot.
//!
//! The body came from an untrusted (possibly defaced) page. It is only ever
//! served as `text/plain` with `nosniff`, plus a CSP that sandboxes the
//! response and blocks every fetch, so opening the URL directly can never
//! run the page's scripts in this origin.

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;
use super::extract::Path;
use crate::db::WorkspaceId;
use crate::db::snapshots::{self, BodyLookupError, SnapshotBody};
use crate::storage::BodyReadError;

pub const BODY_CSP: &str = "default-src 'none'; sandbox";

pub async fn body(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let storage = state.data.storage.body_storage();
    let body = match snapshots::body_with_storage(&state.pool, ws, id, &storage).await {
        Ok(SnapshotBody::Text(text)) => text,
        Ok(SnapshotBody::NotFound) => return Err(ApiError::not_found("snapshot")),
        Ok(SnapshotBody::NoBody) => return Err(ApiError::not_found("snapshot body")),
        Ok(SnapshotBody::MissingObject) => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                "snapshot body is no longer available in object storage",
            ));
        }
        Err(BodyLookupError::Db(e)) => return Err(ApiError::from(e)),
        Err(BodyLookupError::Read(BodyReadError::ObjectStore(e))) => {
            tracing::warn!(snapshot_id = %id, error = %e, "object store unavailable while reading snapshot body");
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "storage_unavailable",
                "object storage is temporarily unavailable; try again shortly",
            ));
        }
        Err(BodyLookupError::Read(BodyReadError::Compression(e))) => {
            tracing::error!(snapshot_id = %id, error = %e, "failed to decompress snapshot body");
            return Err(ApiError::internal());
        }
    };
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(BODY_CSP),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        body,
    )
        .into_response())
}

/// `GET /api/v1/snapshots/{id}/screenshot`: the captured PNG screenshot for a
/// browser-rendered snapshot (#98), scoped to the caller's workspace.
pub async fn screenshot(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let key = match snapshots::screenshot_ref(&state.pool, ws, id).await? {
        None => return Err(ApiError::not_found("snapshot")),
        Some(None) => return Err(ApiError::not_found("screenshot")),
        Some(Some(k)) => k,
    };
    serve_png(&state, &key, "screenshot").await
}

/// Shared PNG responder for snapshot screenshots and change visual diffs.
pub(crate) async fn serve_png(
    state: &AppState,
    key: &str,
    label: &str,
) -> Result<Response, ApiError> {
    let store = state
        .data
        .visual
        .screenshot_store(&state.data.storage)
        .map_err(|e| {
            tracing::warn!(error = %e, key, "screenshot store configuration error");
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "storage_unavailable",
                "screenshot storage is temporarily unavailable; try again shortly",
            )
        })?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("{label} is not available because no screenshot storage is configured"),
            )
        })?;
    let bytes = match store.get_png(key).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("{label} is no longer available in object storage"),
            ));
        }
        Err(e) => {
            tracing::warn!(error = %e, key, "failed to read {label} from object storage");
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "storage_unavailable",
                "object storage is temporarily unavailable; try again shortly",
            ));
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("image/png")),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::CONTENT_SECURITY_POLICY,
                HeaderValue::from_static(BODY_CSP),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        ],
        bytes,
    )
        .into_response())
}
