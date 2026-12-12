//! Extractors whose rejections use the API error body.

use axum::extract::FromRequest;
use axum::extract::FromRequestParts;
use axum::response::IntoResponse;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use uuid::Uuid;

use super::error::ApiError;
use crate::db::cursor::{
    ChangeCursor, ChangeSort, Cursor, SortOrder, TextCursor, TimestampTextCursor, WatchCursor,
    WatchSort,
};

#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub struct Json<T>(pub T);

impl<T: serde::Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> axum::response::Response {
        axum::Json(self.0).into_response()
    }
}

/// A raw request body whose rejections use the API error body.
pub struct RawBody(pub axum::body::Bytes);

impl<S: Send + Sync> FromRequest<S> for RawBody {
    type Rejection = ApiError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, ApiError> {
        axum::body::Bytes::from_request(req, state)
            .await
            .map(Self)
            .map_err(ApiError::from)
    }
}

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(ApiError))]
pub struct Query<T>(pub T);

#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub struct Path<T>(pub T);

pub const DEFAULT_PAGE_SIZE: u32 = 50;

/// Standard cursor pagination query parameters (`?limit=&cursor=`).
#[derive(Debug, Default, Deserialize)]
pub struct CursorParams {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

/// Decode an optional `?cursor=`; empty means the first page.
pub fn parse_cursor(raw: Option<&str>) -> Result<Option<Cursor>, ApiError> {
    match raw {
        None | Some("") => Ok(None),
        Some(raw) => Cursor::decode(raw)
            .map(Some)
            .map_err(|e| ApiError::bad_request("invalid_cursor", e.to_string())),
    }
}

pub fn parse_text_cursor(raw: Option<&str>) -> Result<Option<TextCursor>, ApiError> {
    match raw {
        None | Some("") => Ok(None),
        Some(raw) => TextCursor::decode(raw)
            .map(Some)
            .map_err(|e| ApiError::bad_request("invalid_cursor", e.to_string())),
    }
}

pub fn parse_timestamp_text_cursor(
    raw: Option<&str>,
) -> Result<Option<TimestampTextCursor>, ApiError> {
    match raw {
        None | Some("") => Ok(None),
        Some(raw) => TimestampTextCursor::decode(raw)
            .map(Some)
            .map_err(|e| ApiError::bad_request("invalid_cursor", e.to_string())),
    }
}

pub fn parse_watch_cursor(
    raw: Option<&str>,
    sort: WatchSort,
    order: SortOrder,
) -> Result<Option<WatchCursor>, ApiError> {
    match raw {
        None | Some("") => Ok(None),
        Some(raw) => WatchCursor::decode(raw, sort, order)
            .map(Some)
            .map_err(|e| ApiError::bad_request("invalid_cursor", e.to_string())),
    }
}

pub fn parse_change_cursor(
    raw: Option<&str>,
    sort: ChangeSort,
    order: SortOrder,
) -> Result<Option<ChangeCursor>, ApiError> {
    match raw {
        None | Some("") => Ok(None),
        Some(raw) => ChangeCursor::decode(raw, sort, order)
            .map(Some)
            .map_err(|e| ApiError::bad_request("invalid_cursor", e.to_string())),
    }
}

/// Clamp a requested page size to `1..=max`.
pub fn page_size(limit: Option<u32>, max: u32) -> Result<u32, ApiError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE.min(max)),
        Some(0) => Err(ApiError::bad_request(
            "invalid_query",
            "limit must be at least 1",
        )),
        Some(n) if n > max => Err(ApiError::bad_request(
            "invalid_query",
            format!("limit must be at most {max}"),
        )),
        Some(n) => Ok(n),
    }
}

/// Parse an optional boolean query value where an empty string means "any".
pub fn optional_bool(name: &str, value: Option<&str>) -> Result<Option<bool>, ApiError> {
    match value {
        None | Some("") => Ok(None),
        Some("true") => Ok(Some(true)),
        Some("false") => Ok(Some(false)),
        Some(_) => Err(ApiError::bad_request(
            "invalid_query",
            format!("{name} must be true or false"),
        )),
    }
}

/// Parse an optional UUID query value where an empty string means "any".
pub fn optional_uuid(name: &str, value: Option<&str>) -> Result<Option<Uuid>, ApiError> {
    match value {
        None | Some("") => Ok(None),
        Some(raw) => Uuid::parse_str(raw)
            .map(Some)
            .map_err(|_| ApiError::bad_request("invalid_query", format!("{name} must be a UUID"))),
    }
}

/// Parse an optional RFC 3339 timestamp query value where empty means "none".
pub fn optional_datetime(
    name: &str,
    value: Option<&str>,
) -> Result<Option<DateTime<Utc>>, ApiError> {
    match value {
        None | Some("") => Ok(None),
        Some(raw) => DateTime::parse_from_rfc3339(raw)
            .map(|dt| Some(dt.with_timezone(&Utc)))
            .map_err(|_| {
                ApiError::bad_request(
                    "invalid_query",
                    format!("{name} must be an RFC 3339 timestamp"),
                )
            }),
    }
}
