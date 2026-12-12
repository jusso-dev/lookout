//! `GET /api/v1/snapshots/{id}/body`: the stored text of a snapshot.
//!
//! The body came from an untrusted (possibly defaced) page. It is only ever
//! served as `text/plain` with `nosniff`, plus a CSP that sandboxes the
//! response and blocks every fetch, so opening the URL directly can never
//! run the page's scripts in this origin.

use axum::extract::State;
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;
use super::extract::Path;
use crate::db::{WorkspaceId, snapshots};

pub const BODY_CSP: &str = "default-src 'none'; sandbox";

pub async fn body(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let body = snapshots::body(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("snapshot"))?
        .ok_or_else(|| ApiError::not_found("snapshot body"))?;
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
