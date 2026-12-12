//! `X-Request-Id`: accepted from the client when sane, otherwise generated,
//! echoed on every response, attached to every log line for the request, and
//! included in every `application/problem+json` error body.

use std::time::Instant;

use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{HeaderName, HeaderValue, header};
use axum::middleware::Next;
use axum::response::Response;
use tracing::Instrument;
use uuid::Uuid;

pub static X_REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

tokio::task_local! {
    static CURRENT: String;
}

/// The active request's `X-Request-Id`, when running inside [`middleware`].
pub fn current() -> Option<String> {
    CURRENT.try_with(Clone::clone).ok()
}

/// Request ids from clients are kept only if short and plain, so they cannot
/// inject anything odd into logs.
fn accept(value: &HeaderValue) -> Option<String> {
    let s = value.to_str().ok()?;
    let ok = !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    ok.then(|| s.to_owned())
}

pub async fn middleware(request: Request, next: Next) -> Response {
    let id = request
        .headers()
        .get(&X_REQUEST_ID)
        .and_then(accept)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    // Route templates, not raw paths, so ids in URLs stay out of the span name.
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "unmatched".to_owned());
    let span = tracing::info_span!(
        "request",
        request_id = %id,
        method = %request.method(),
        route,
    );
    let started = Instant::now();
    let mut response = CURRENT
        .scope(id.clone(), next.run(request).instrument(span.clone()))
        .await;
    response = ensure_problem_request_id(response, &id).await;
    span.in_scope(|| {
        tracing::info!(
            status = response.status().as_u16(),
            duration_ms = started.elapsed().as_millis() as u64,
            "request finished"
        );
    });
    response.headers_mut().insert(
        X_REQUEST_ID.clone(),
        HeaderValue::from_str(&id).expect("validated or generated id is a valid header"),
    );
    response
}

/// Fallback injector: if an `application/problem+json` response was built
/// outside `CURRENT`, rewrite its body to carry `request_id`.
async fn ensure_problem_request_id(response: Response, id: &str) -> Response {
    if response
        .extensions()
        .get::<super::error::HasRequestId>()
        .is_some()
    {
        return response;
    }
    let is_problem = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with(super::error::PROBLEM_JSON));
    if !is_problem {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
        return Response::from_parts(parts, Body::empty());
    };
    if let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(obj) = value.as_object_mut()
    {
        obj.insert(
            "request_id".to_owned(),
            serde_json::Value::String(id.to_owned()),
        );
        if let Ok(encoded) = serde_json::to_vec(&value) {
            parts.headers.remove(header::CONTENT_LENGTH);
            return Response::from_parts(parts, Body::from(encoded));
        }
    }
    Response::from_parts(parts, Body::from(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_plain_ids() {
        let ok = |s: &str| accept(&HeaderValue::from_str(s).unwrap());
        assert_eq!(ok("abc-123_X.y"), Some("abc-123_X.y".into()));
        assert_eq!(ok(""), None);
        assert_eq!(ok("has space"), None);
        assert_eq!(ok("quote\"inject"), None);
        assert_eq!(ok(&"a".repeat(129)), None);
    }
}
