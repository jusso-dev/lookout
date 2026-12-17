//! `Idempotency-Key` replay middleware for create endpoints (#124).
//!
//! Covers `POST /watches`, `POST /channels`, `POST /tags` and
//! `POST /workspaces`. Keys are scoped to the authenticated caller (API token
//! id, browser session id, or open-auth workspace) and expire after 24 hours.
//!
//! `POST /tokens` is intentionally excluded so one-time plaintext API token
//! secrets are never stored in Postgres.

use std::collections::BTreeMap;

use aws_lc_rs::digest;
use axum::body::{Body, Bytes};
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sqlx::PgPool;
use uuid::Uuid;

use super::AppState;
use super::access::{Access, Via};
use super::error::ApiError;
use crate::db::idempotency::{self, ClaimOutcome};

pub static IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");
pub static IDEMPOTENCY_REPLAYED: HeaderName = HeaderName::from_static("idempotency-replayed");

pub const MAX_KEY_LEN: usize = 255;

/// Protected create routes that honour `Idempotency-Key`.
const IDEMPOTENT_ROUTES: &[&str] = &["/watches", "/channels", "/tags", "/workspaces"];

/// Headers persisted alongside the JSON body and replayed on duplicate creates.
const REPLAYED_HEADERS: &[HeaderName] = &[header::LOCATION, header::ETAG];

fn is_idempotent_create(method: &Method, route: &str) -> bool {
    if *method != Method::POST {
        return false;
    }
    let rel = route.strip_prefix("/api/v1").unwrap_or(route);
    IDEMPOTENT_ROUTES.contains(&rel)
}

/// Validate an `Idempotency-Key` header value: 1..=255 printable ASCII chars.
pub fn parse_key(raw: &HeaderValue) -> Result<String, ApiError> {
    let text = raw
        .to_str()
        .map_err(|_| {
            ApiError::bad_request(
                "invalid_idempotency_key",
                "Idempotency-Key must be valid ASCII",
            )
        })?
        .trim();
    if text.is_empty()
        || text.len() > MAX_KEY_LEN
        || !text.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Err(ApiError::bad_request(
            "invalid_idempotency_key",
            format!("Idempotency-Key must be 1 to {MAX_KEY_LEN} printable ASCII characters"),
        ));
    }
    Ok(text.to_owned())
}

fn caller_scope(access: &Access) -> (String, Option<Uuid>) {
    match access.via {
        Via::Token(id) => (format!("token:{id}"), Some(id)),
        Via::Session(id) => (format!("session:{id}"), None),
        Via::Open => (format!("open:{}", access.workspace.0), None),
    }
}

fn hash_request(method: &Method, path: &str, body: &[u8]) -> Vec<u8> {
    let mut ctx = digest::Context::new(&digest::SHA256);
    ctx.update(method.as_str().as_bytes());
    ctx.update(b"\n");
    ctx.update(path.as_bytes());
    ctx.update(b"\n");
    ctx.update(body);
    ctx.finish().as_ref().to_vec()
}

/// Ensures an unclaimed/incomplete row is removed if the request future is
/// cancelled or exits early before completion.
struct ClaimGuard {
    pool: PgPool,
    scope_key: String,
    key: String,
    armed: bool,
}

impl ClaimGuard {
    fn new(pool: PgPool, scope_key: String, key: String) -> Self {
        Self {
            pool,
            scope_key,
            key,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ClaimGuard {
    fn drop(&mut self) {
        if self.armed {
            let pool = self.pool.clone();
            let scope_key = self.scope_key.clone();
            let key = self.key.clone();
            tokio::spawn(async move {
                let _ = idempotency::release(&pool, &scope_key, &key).await;
            });
        }
    }
}

pub async fn middleware(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let Some(raw_key) = request.headers().get(&IDEMPOTENCY_KEY).cloned() else {
        return Ok(next.run(request).await);
    };
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    if !is_idempotent_create(request.method(), &route) {
        return Ok(next.run(request).await);
    }

    let key = parse_key(&raw_key)?;
    let access = request
        .extensions()
        .get::<Access>()
        .cloned()
        .ok_or_else(ApiError::unauthenticated)?;
    let (scope_key, token_id) = caller_scope(&access);

    let (parts, body) = request.into_parts();
    let bytes: Bytes = axum::body::to_bytes(body, usize::MAX).await.map_err(|e| {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            e.to_string(),
        )
    })?;
    let request_hash = hash_request(&parts.method, parts.uri.path(), &bytes);

    match idempotency::claim(
        &state.pool,
        &scope_key,
        &key,
        token_id,
        access.workspace,
        &request_hash,
    )
    .await?
    {
        ClaimOutcome::Acquired => {}
        ClaimOutcome::Conflict => {
            return Err(ApiError::conflict(
                "idempotency_conflict",
                "this Idempotency-Key was already used with a different request",
            ));
        }
        ClaimOutcome::InProgress => {
            return Err(ApiError::conflict(
                "idempotency_conflict",
                "a request with this Idempotency-Key is already in progress",
            ));
        }
        ClaimOutcome::Replayed(stored) => {
            let status = StatusCode::from_u16(stored.status_code).unwrap_or(StatusCode::OK);
            let payload = serde_json::to_vec(&stored.response).map_err(|_| ApiError::internal())?;
            let mut response = (
                status,
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )],
                payload,
            )
                .into_response();
            for (name, val) in stored.headers {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(&val),
                ) {
                    response.headers_mut().insert(hn, hv);
                }
            }
            response.headers_mut().insert(
                IDEMPOTENCY_REPLAYED.clone(),
                HeaderValue::from_static("true"),
            );
            return Ok(response);
        }
    }

    let mut guard = ClaimGuard::new(state.pool.clone(), scope_key.clone(), key.clone());
    let rebuilt = Request::from_parts(parts, Body::from(bytes));
    let response = next.run(rebuilt).await;

    if response.status().is_success() {
        let status = response.status();
        let (res_parts, res_body) = response.into_parts();
        let res_bytes = axum::body::to_bytes(res_body, usize::MAX)
            .await
            .map_err(|_| ApiError::internal())?;
        if let Ok(json_value) = serde_json::from_slice::<serde_json::Value>(&res_bytes) {
            let mut saved_headers = BTreeMap::new();
            for name in REPLAYED_HEADERS {
                if let Some(val) = res_parts.headers.get(name).and_then(|v| v.to_str().ok()) {
                    saved_headers.insert(name.as_str().to_owned(), val.to_owned());
                }
            }
            if let Err(err) = idempotency::complete(
                &state.pool,
                &scope_key,
                &key,
                status.as_u16(),
                &saved_headers,
                &json_value,
            )
            .await
            {
                tracing::error!(error = %err, "failed to save idempotency response");
                let _ = idempotency::release(&state.pool, &scope_key, &key).await;
            }
        } else {
            let _ = idempotency::release(&state.pool, &scope_key, &key).await;
        }
        guard.disarm();
        Ok(Response::from_parts(res_parts, Body::from(res_bytes)))
    } else {
        let _ = idempotency::release(&state.pool, &scope_key, &key).await;
        guard.disarm();
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_validation() {
        assert_eq!(
            parse_key(&HeaderValue::from_static("  req-123  ")).unwrap(),
            "req-123"
        );
        assert!(parse_key(&HeaderValue::from_static("")).is_err());
        assert!(parse_key(&HeaderValue::from_static("   ")).is_err());
        let too_long = "a".repeat(MAX_KEY_LEN + 1);
        assert!(parse_key(&HeaderValue::from_str(&too_long).unwrap()).is_err());
        let exact = "a".repeat(MAX_KEY_LEN);
        assert_eq!(
            parse_key(&HeaderValue::from_str(&exact).unwrap())
                .unwrap()
                .len(),
            MAX_KEY_LEN
        );
    }

    #[test]
    fn request_hash_differs_on_path_or_body() {
        let a = hash_request(
            &Method::POST,
            "/api/v1/watches",
            br#"{"url":"https://a.example"}"#,
        );
        let b = hash_request(
            &Method::POST,
            "/api/v1/watches",
            br#"{"url":"https://b.example"}"#,
        );
        let c = hash_request(
            &Method::POST,
            "/api/v1/channels",
            br#"{"url":"https://a.example"}"#,
        );
        assert_ne!(a, b);
        assert_ne!(a, c);
    }
}
