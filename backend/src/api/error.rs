//! RFC 9457 `application/problem+json` API error responses (#119).
//!
//! Every non-2xx API response carries `Content-Type: application/problem+json`
//! and a [`ProblemDetails`] JSON object with `type`, `title`, `status`,
//! `detail`, `request_id`, `code`, and optional `details`.
//!
//! Internal errors are logged and replaced with a generic message, so SQL,
//! connection strings and stack traces never reach clients.

use std::collections::BTreeMap;

use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::ToSchema;

pub const PROBLEM_JSON: &str = "application/problem+json";
pub const PROBLEM_BASE_URL: &str = "https://lookout.dev/problems/";

/// Response extension marker set when `request_id` was embedded directly.
#[derive(Clone, Copy)]
pub(crate) struct HasRequestId;

/// Catalogue entry for a problem type, shared by runtime titles and OpenAPI.
#[derive(Debug, Clone, Copy)]
pub struct ProblemType {
    pub code: &'static str,
    pub status: u16,
    pub title: &'static str,
    pub description: &'static str,
}

/// Every stable error `code` returned by the API, documented in OpenAPI and ADR 0001.
pub const PROBLEM_TYPES: &[ProblemType] = &[
    ProblemType {
        code: "validation_failed",
        status: 400,
        title: "Validation failed",
        description: "One or more request fields failed validation; see `details.fields`.",
    },
    ProblemType {
        code: "invalid_json",
        status: 400,
        title: "Invalid JSON",
        description: "The request body is not valid JSON or contains unexpected fields/types.",
    },
    ProblemType {
        code: "invalid_query",
        status: 400,
        title: "Invalid query parameter",
        description: "One or more query string parameters are invalid or mutually exclusive.",
    },
    ProblemType {
        code: "invalid_cursor",
        status: 400,
        title: "Invalid pagination cursor",
        description: "The pagination cursor is malformed, tampered with, or does not match the current sort order.",
    },
    ProblemType {
        code: "invalid_id",
        status: 400,
        title: "Invalid identifier",
        description: "A path identifier is not a valid UUID.",
    },
    ProblemType {
        code: "invalid_body",
        status: 400,
        title: "Invalid request body",
        description: "The raw request body could not be read.",
    },
    ProblemType {
        code: "invalid_header",
        status: 400,
        title: "Invalid request header",
        description: "A request header (such as Last-Event-ID) has an invalid value.",
    },
    ProblemType {
        code: "invalid_idempotency_key",
        status: 400,
        title: "Invalid Idempotency-Key",
        description: "The Idempotency-Key header must be 1 to 255 printable ASCII characters.",
    },
    ProblemType {
        code: "auth_disabled",
        status: 400,
        title: "Authentication disabled",
        description: "Account and sign-in operations are unavailable while LOOKOUT_AUTH_MODE=none.",
    },
    ProblemType {
        code: "auth_mode_oidc",
        status: 400,
        title: "Password sign-in disabled",
        description: "Password sign-in and setup are disabled while LOOKOUT_AUTH_MODE=oidc; sign in with OIDC.",
    },
    ProblemType {
        code: "oidc_disabled",
        status: 400,
        title: "OIDC sign-in disabled",
        description: "OIDC sign-in is not configured on this instance.",
    },
    ProblemType {
        code: "invalid_reset_token",
        status: 400,
        title: "Invalid or expired reset token",
        description: "The password reset link is invalid, has already been used, or has expired.",
    },
    ProblemType {
        code: "not_a_session",
        status: 400,
        title: "Session required",
        description: "This endpoint only applies to browser sessions, not API tokens.",
    },
    ProblemType {
        code: "unauthenticated",
        status: 401,
        title: "Authentication required",
        description: "No valid session cookie or Bearer API token was provided.",
    },
    ProblemType {
        code: "invalid_credentials",
        status: 401,
        title: "Invalid credentials",
        description: "The supplied email or password is incorrect.",
    },
    ProblemType {
        code: "forbidden",
        status: 403,
        title: "Forbidden",
        description: "The authenticated caller does not have the role required for this action.",
    },
    ProblemType {
        code: "csrf_failed",
        status: 403,
        title: "CSRF verification failed",
        description: "The X-CSRF-Token header is missing or does not match the active session.",
    },
    ProblemType {
        code: "session_required",
        status: 403,
        title: "Browser session required",
        description: "Credential and membership changes require an interactive session rather than an API token.",
    },
    ProblemType {
        code: "no_workspace",
        status: 403,
        title: "No workspace membership",
        description: "The user account does not belong to any workspace.",
    },
    ProblemType {
        code: "not_found",
        status: 404,
        title: "Not found",
        description: "The requested route or resource does not exist in this workspace.",
    },
    ProblemType {
        code: "method_not_allowed",
        status: 405,
        title: "Method not allowed",
        description: "The HTTP method is not supported for this route.",
    },
    ProblemType {
        code: "tag_exists",
        status: 409,
        title: "Tag already exists",
        description: "A tag with the same name (case-insensitive) already exists in this workspace.",
    },
    ProblemType {
        code: "setup_complete",
        status: 409,
        title: "Setup already completed",
        description: "Initial owner setup has already been completed.",
    },
    ProblemType {
        code: "password_changed",
        status: 409,
        title: "Password changed",
        description: "The account password changed concurrently; sign in again.",
    },
    ProblemType {
        code: "already_member",
        status: 409,
        title: "Already a member",
        description: "That user is already a member of this workspace.",
    },
    ProblemType {
        code: "last_owner",
        status: 409,
        title: "Last workspace owner",
        description: "A workspace must keep at least one owner.",
    },
    ProblemType {
        code: "ai_disabled",
        status: 409,
        title: "AI analysis disabled",
        description: "AI analysis is not configured on this instance.",
    },
    ProblemType {
        code: "ai_disabled_for_watch",
        status: 409,
        title: "AI analysis disabled for watch",
        description: "Enable ai_enabled on the watch before requesting AI analysis.",
    },
    ProblemType {
        code: "no_changes",
        status: 409,
        title: "No changes available",
        description: "The watch has no recorded changes to inspect for selector suggestions.",
    },
    ProblemType {
        code: "idempotency_conflict",
        status: 409,
        title: "Idempotency key conflict",
        description: "This Idempotency-Key was already used with a different request payload or path, or an identical request is still in progress.",
    },
    ProblemType {
        code: "precondition_failed",
        status: 412,
        title: "Precondition failed",
        description: "The If-Match ETag does not match the current resource version.",
    },
    ProblemType {
        code: "payload_too_large",
        status: 413,
        title: "Payload too large",
        description: "The request body exceeds the configured size limit.",
    },
    ProblemType {
        code: "unsupported_media_type",
        status: 415,
        title: "Unsupported media type",
        description: "Expected a JSON request body with Content-Type: application/json.",
    },
    ProblemType {
        code: "invalid_import",
        status: 422,
        title: "Invalid import file",
        description: "The uploaded export, archive or bulk list could not be parsed or failed safety checks.",
    },
    ProblemType {
        code: "unprocessable_page",
        status: 422,
        title: "Unprocessable page",
        description: "The fetched page could not be filtered within configured HTML limits.",
    },
    ProblemType {
        code: "rate_limited",
        status: 429,
        title: "Rate limit exceeded",
        description: "Too many API requests; honour the Retry-After header.",
    },
    ProblemType {
        code: "too_many_attempts",
        status: 429,
        title: "Too many login attempts",
        description: "Sign-in is temporarily locked after repeated failures.",
    },
    ProblemType {
        code: "too_many_previews",
        status: 429,
        title: "Too many concurrent previews",
        description: "The server's concurrent filter preview limit has been reached.",
    },
    ProblemType {
        code: "ai_budget_exhausted",
        status: 429,
        title: "AI daily budget exhausted",
        description: "The instance daily AI call budget has been reached; it resets at 00:00 UTC.",
    },
    ProblemType {
        code: "too_many_streams",
        status: 429,
        title: "Too many concurrent event streams",
        description: "The caller has reached the maximum number of concurrent SSE connections.",
    },
    ProblemType {
        code: "internal_error",
        status: 500,
        title: "Internal server error",
        description: "An unexpected server error occurred; check logs using request_id.",
    },
    ProblemType {
        code: "fetch_failed",
        status: 502,
        title: "Upstream fetch failed",
        description: "The target URL could not be fetched for preview.",
    },
    ProblemType {
        code: "ai_failed",
        status: 502,
        title: "AI provider failed",
        description: "The configured AI provider returned an error or timed out.",
    },
    ProblemType {
        code: "secret_key_missing",
        status: 503,
        title: "Secret key not configured",
        description: "LOOKOUT_SECRET_KEY must be configured to store or use encrypted secrets.",
    },
    ProblemType {
        code: "storage_unavailable",
        status: 503,
        title: "Object storage unavailable",
        description: "The configured object storage backend could not be reached to read an offloaded body.",
    },
    ProblemType {
        code: "smtp_not_configured",
        status: 503,
        title: "SMTP not configured",
        description: "Email password reset requires LOOKOUT_SMTP_URL and LOOKOUT_SMTP_FROM; use `lookout admin reset-password` instead.",
    },
];

pub fn title_for(code: &str, status: StatusCode) -> &'static str {
    PROBLEM_TYPES
        .iter()
        .find(|p| p.code == code)
        .map(|p| p.title)
        .or_else(|| status.canonical_reason())
        .unwrap_or("Error")
}

/// RFC 9457 Problem Details object (`application/problem+json`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ProblemDetails {
    /// URI identifying the problem type (`https://lookout.dev/problems/<code>`).
    #[serde(rename = "type")]
    #[schema(example = "https://lookout.dev/problems/validation_failed")]
    pub r#type: String,
    /// Short, human-readable summary of the problem type.
    #[schema(example = "Validation failed")]
    pub title: String,
    /// HTTP status code for this occurrence of the problem.
    #[schema(example = 400)]
    pub status: u16,
    /// Human-readable explanation specific to this occurrence.
    #[schema(example = "1 field is invalid")]
    pub detail: String,
    /// Echo of the `X-Request-Id` header for correlating server logs.
    #[schema(example = "550e8400-e29b-41d4-a716-446655440000")]
    pub request_id: String,
    /// Stable `snake_case` error code clients may branch on.
    #[schema(example = "validation_failed")]
    pub code: String,
    /// Optional structured error details (for example `{"fields": {...}}` on `validation_failed`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
        }
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("{what} not found"),
        )
    }

    pub fn bad_request(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    /// 400 with per-field messages in `details.fields`.
    pub fn validation(fields: FieldErrors) -> Self {
        let message = match fields.0.len() {
            1 => "1 field is invalid".to_owned(),
            n => format!("{n} fields are invalid"),
        };
        Self {
            details: Some(json!({ "fields": fields.0 })),
            ..Self::new(StatusCode::BAD_REQUEST, "validation_failed", message)
        }
    }

    pub fn unauthenticated() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "sign in or send a valid API token",
        )
    }

    pub fn forbidden() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "your role does not allow this",
        )
    }

    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "something went wrong; check the server logs for this request id",
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let current_id = super::request_id::current();
        let problem = ProblemDetails {
            r#type: format!("{PROBLEM_BASE_URL}{}", self.code),
            title: title_for(self.code, self.status).to_owned(),
            status: self.status.as_u16(),
            detail: self.message,
            request_id: current_id.clone().unwrap_or_default(),
            code: self.code.to_owned(),
            details: self.details,
        };
        let body = serde_json::to_vec(&problem).expect("ProblemDetails is serialisable");
        let mut response = (
            self.status,
            [(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON))],
            body,
        )
            .into_response();
        if current_id.is_some() {
            response.extensions_mut().insert(HasRequestId);
        }
        response
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        tracing::error!(error = %err, "database error");
        Self::internal()
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        let message = rejection.body_text();
        match rejection.status() {
            StatusCode::UNSUPPORTED_MEDIA_TYPE => Self::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                message,
            ),
            StatusCode::PAYLOAD_TOO_LARGE => {
                Self::new(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", message)
            }
            // Syntax and shape errors (including unknown fields) are all 400.
            _ => Self::bad_request("invalid_json", message),
        }
    }
}

/// Raw bodies: over the route's limit is the JSON `payload_too_large`.
impl From<axum::extract::rejection::BytesRejection> for ApiError {
    fn from(rejection: axum::extract::rejection::BytesRejection) -> Self {
        match rejection.status() {
            StatusCode::PAYLOAD_TOO_LARGE => Self::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "the upload is larger than LOOKOUT_MAX_IMPORT_BYTES",
            ),
            status => Self::new(status, "invalid_body", rejection.body_text()),
        }
    }
}

impl From<QueryRejection> for ApiError {
    fn from(rejection: QueryRejection) -> Self {
        Self::bad_request("invalid_query", rejection.body_text())
    }
}

impl From<PathRejection> for ApiError {
    fn from(_: PathRejection) -> Self {
        Self::bad_request("invalid_id", "id must be a UUID")
    }
}

/// Collects validation messages per field.
#[derive(Debug, Default)]
pub struct FieldErrors(BTreeMap<&'static str, String>);

impl FieldErrors {
    pub fn add(&mut self, field: &'static str, message: impl Into<String>) {
        self.0.entry(field).or_insert_with(|| message.into());
    }

    /// Record the error from `result` (if any) and pass the value through.
    pub fn check<T>(&mut self, field: &'static str, result: Result<T, String>) -> Option<T> {
        result.map_err(|m| self.add(field, m)).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// `field: message` lines, for import reports.
    pub fn messages(&self) -> Vec<String> {
        self.0.iter().map(|(f, m)| format!("{f}: {m}")).collect()
    }

    pub fn into_result(self) -> Result<(), ApiError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ApiError::validation(self))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    async fn body(err: ApiError) -> (StatusCode, String, Value) {
        let response = err.into_response();
        let status = response.status();
        let ct = response
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, ct, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn validation_error_shape() {
        let mut fields = FieldErrors::default();
        fields.add("url", "must be http or https");
        fields.add("url", "second message is ignored");
        fields.add("interval_secs", "must be at least 60");
        let (status, ct, json) = body(fields.into_result().unwrap_err()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(ct, PROBLEM_JSON);
        assert_eq!(
            json["type"],
            "https://lookout.dev/problems/validation_failed"
        );
        assert_eq!(json["title"], "Validation failed");
        assert_eq!(json["status"], 400);
        assert_eq!(json["code"], "validation_failed");
        assert_eq!(json["detail"], "2 fields are invalid");
        assert_eq!(json["details"]["fields"]["url"], "must be http or https");
    }

    #[tokio::test]
    async fn database_errors_are_not_leaked() {
        let err: ApiError = sqlx::Error::Protocol("password=hunter2 SELECT secret".into()).into();
        let (status, ct, json) = body(err).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(ct, PROBLEM_JSON);
        assert_eq!(json["type"], "https://lookout.dev/problems/internal_error");
        assert_eq!(json["title"], "Internal server error");
        assert_eq!(json["status"], 500);
        assert_eq!(json["code"], "internal_error");
        let text = json.to_string();
        assert!(
            !text.contains("hunter2") && !text.contains("SELECT"),
            "{text}"
        );
        assert!(json.get("details").is_none());
    }
}
