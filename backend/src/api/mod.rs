//! HTTP API: health endpoints plus everything under `/api/v1`.

pub mod access;
pub mod ai;
pub mod audit;
pub mod auth;
pub mod changes;
pub mod channels;
pub mod docs;
pub mod error;
pub mod etag;
pub mod events;
pub mod extract;
pub mod idempotency;
pub mod limit;
pub mod oidc;
pub mod openapi;
pub mod preview;
pub mod request_id;
pub mod rules;
pub mod snapshots;
pub mod storage;
pub mod tags;
pub mod transfer;
pub mod watches;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};

use crate::alert::Alerting;
use crate::config::ApiLimits;
use crate::metrics::METRICS;
use serde_json::json;
use sqlx::PgPool;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::cors::{AllowOrigin, CorsLayer};

use error::ApiError;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub max_page_size: u32,
    pub previewer: preview::Previewer,
    pub alerting: Alerting,
    pub ai: ai::AiInfo,
    /// Watch options, retention and import limits.
    pub data: crate::config::DataConfig,
    pub auth: crate::auth::AuthConfig,
}

/// The router with default request limits.
pub fn router(state: AppState, cors_origins: Vec<axum::http::HeaderValue>) -> Router {
    router_with_limits(state, cors_origins, &ApiLimits::default())
}

pub fn router_with_limits(
    state: AppState,
    cors_origins: Vec<axum::http::HeaderValue>,
    limits: &ApiLimits,
) -> Router {
    // One byte over the limit so the handler can say what the limit is.
    let import_limit = state.data.max_import_bytes + 1;
    let v1 = Router::new()
        .route("/watches", get(watches::list).post(watches::create))
        .route(
            "/watches/{id}",
            get(watches::get)
                .patch(watches::update)
                .delete(watches::delete),
        )
        .route("/watches/{id}/check", post(watches::check_now))
        .route(
            "/watches/{id}/baseline",
            put(watches::set_baseline).delete(watches::clear_baseline),
        )
        .route("/watches/{id}/snapshots", get(watches::snapshots))
        .route("/watches/{id}/changes", get(watches::changes))
        .route(
            "/watches/{id}/selector-suggestions",
            post(ai::selector_suggestions),
        )
        .route(
            "/watches/{id}/channels",
            get(channels::watch_channels).put(channels::set_watch_channels),
        )
        .route("/channels", get(channels::list).post(channels::create))
        .route(
            "/channels/{id}",
            get(channels::get)
                .patch(channels::update)
                .delete(channels::delete),
        )
        .route("/channels/{id}/test", post(channels::test))
        .route("/changes/{id}/deliveries", get(channels::change_deliveries))
        .route("/changes", get(changes::list))
        .route("/changes/export", get(changes::export))
        .route("/changes/{id}", get(changes::get))
        .route("/changes/{id}/visual-diff", get(changes::visual_diff))
        .route(
            "/changes/{id}/review",
            post(changes::review).delete(changes::unreview),
        )
        .route("/changes/{id}/analyse", post(ai::analyse))
        .route("/ai/status", get(ai::status))
        .route("/rules", get(rules::list))
        .route("/snapshots/{id}/body", get(snapshots::body))
        .route("/snapshots/{id}/screenshot", get(snapshots::screenshot))
        .route("/filters/preview", post(preview::preview))
        .route("/schedules/preview", post(watches::schedule_preview))
        .route("/tags", get(tags::list).post(tags::create))
        .route(
            "/tags/{id}",
            axum::routing::patch(tags::update).delete(tags::delete),
        )
        .route("/watches/{id}/tags", put(watches::set_tags))
        .route("/watches/{id}/retention", get(storage::watch_retention))
        .route("/watches/{id}/storage", get(storage::watch))
        .route("/storage", get(storage::summary))
        .route(
            "/settings/retention",
            get(storage::get_retention).put(storage::put_retention),
        )
        .route("/admin/prune", post(storage::prune))
        .route("/export", get(transfer::export))
        .route(
            "/watches/bulk",
            post(transfer::bulk).layer(DefaultBodyLimit::max(transfer::BULK_BODY_BYTES)),
        )
        .route(
            "/import",
            post(transfer::import_lookout).layer(DefaultBodyLimit::max(import_limit)),
        )
        .route(
            "/import/changedetection",
            post(transfer::import_changedetection).layer(DefaultBodyLimit::max(import_limit)),
        )
        .route("/import/jobs", get(transfer::jobs))
        .route("/import/jobs/{id}", get(transfer::job))
        .route("/events", get(events::stream))
        .route("/audit", get(audit::list))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed);
    // Every route above and in `auth::protected` needs a session or token
    // and an entry in `access::POLICY`; only `auth::public` (and, when
    // enabled, `/openapi.json`) is open. The rate limit covers all of `/api/v1`.
    let event_hub = events::EventHub::new(
        state.pool.clone(),
        limits.sse_max_connections_per_token,
        limits.sse_heartbeat,
        limits.sse_poll_interval,
    );
    let mut v1 = v1
        .merge(auth::protected())
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            idempotency::middleware,
        ))
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            access::require,
        ))
        .layer(axum::Extension(event_hub))
        .merge(auth::public());
    if limits.docs_enabled {
        v1 = v1.route("/openapi.json", get(openapi::spec_json));
    }
    let v1 = v1.layer(axum::middleware::from_fn_with_state(
        limit::RateLimiter::new(limits.rate_limit_per_min, limits.trusted_proxies.clone()),
        limit::middleware,
    ));
    let v1 = match state.auth.oidc.clone() {
        Some(cfg) => match crate::oidc::OidcClient::new(cfg) {
            Ok(client) => v1.layer(axum::Extension(client)),
            Err(e) => {
                tracing::error!(error = %e, "failed to initialise OIDC HTTP client");
                v1
            }
        },
        None => v1,
    };

    // Outermost last: request id wraps everything (so panics and 429s carry
    // one), then the panic catcher, then CORS, then the body limit.
    let mut app = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .nest("/api/v1", v1);
    if limits.docs_enabled {
        app = app.merge(docs::router());
    }
    app.fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(DefaultBodyLimit::max(limits.max_request_bytes))
        .layer(cors(cors_origins))
        .layer(CatchPanicLayer::custom(on_panic))
        .layer(axum::middleware::from_fn(count_responses))
        .layer(axum::middleware::from_fn(request_id::middleware))
        .with_state(state)
}

/// A panicking handler becomes a generic 500; the panic message is logged
/// (inside the request span, so with its request id) and never sent.
pub fn on_panic(panic: Box<dyn std::any::Any + Send + 'static>) -> Response {
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("non-string panic payload");
    tracing::error!(panic = message, "handler panicked");
    ApiError::internal().into_response()
}

async fn count_responses(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let response = next.run(request).await;
    let class = match response.status().as_u16() {
        200..300 => "2xx",
        300..400 => "3xx",
        400..500 => "4xx",
        _ => "5xx",
    };
    METRICS
        .http_requests
        .get_or_create(&[("class", class)])
        .inc();
    response
}

/// Only the configured UI origins get CORS headers. With none configured the
/// API is same-origin only (the UI is served through the same host).
fn cors(origins: Vec<axum::http::HeaderValue>) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::IF_MATCH,
            idempotency::IDEMPOTENCY_KEY.clone(),
            events::LAST_EVENT_ID.clone(),
            request_id::X_REQUEST_ID.clone(),
            access::X_CSRF_TOKEN.clone(),
        ])
        .expose_headers([
            request_id::X_REQUEST_ID.clone(),
            header::LOCATION,
            header::ETAG,
            idempotency::IDEMPOTENCY_REPLAYED.clone(),
            header::RETRY_AFTER,
        ])
        .max_age(std::time::Duration::from_secs(600))
}

/// Liveness: the process is up. Never touches the database.
async fn healthz() -> Response {
    axum::Json(json!({ "status": "ok", "version": env!("CARGO_PKG_VERSION") })).into_response()
}

/// Readiness: 200 only when Postgres answers `SELECT 1`.
async fn readyz(State(state): State<AppState>) -> Response {
    if crate::db::ping(&state.pool).await {
        axum::Json(json!({ "status": "ready" })).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({ "status": "unavailable", "reason": "database unreachable" })),
        )
            .into_response()
    }
}

async fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such route")
}

pub(crate) async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed for this route",
    )
}
