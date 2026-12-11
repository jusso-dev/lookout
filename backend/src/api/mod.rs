//! HTTP API: health endpoints plus everything under `/api/v1`.

pub mod access;
pub mod auth;
pub mod changes;
pub mod channels;
pub mod error;
pub mod extract;
pub mod preview;
pub mod request_id;
pub mod rules;
pub mod watches;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use crate::alert::Alerting;
use serde_json::json;
use sqlx::PgPool;
use tower_http::cors::{AllowOrigin, CorsLayer};

use error::ApiError;

/// JSON bodies are small; this caps memory per request.
const MAX_REQUEST_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub max_page_size: u32,
    pub previewer: preview::Previewer,
    pub alerting: Alerting,
    pub auth: crate::auth::AuthConfig,
}

pub fn router(state: AppState, cors_origins: Vec<axum::http::HeaderValue>) -> Router {
    let v1 = Router::new()
        .route("/watches", get(watches::list).post(watches::create))
        .route(
            "/watches/{id}",
            get(watches::get)
                .patch(watches::update)
                .delete(watches::delete),
        )
        .route("/watches/{id}/check", post(watches::check_now))
        .route("/watches/{id}/snapshots", get(watches::snapshots))
        .route("/watches/{id}/changes", get(watches::changes))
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
        .route("/changes/{id}", get(changes::get))
        .route(
            "/changes/{id}/review",
            post(changes::review).delete(changes::unreview),
        )
        .route("/rules", get(rules::list))
        .route("/filters/preview", post(preview::preview))
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed);
    // Every route above and in `auth::protected` needs a session or token
    // and an entry in `access::POLICY`; only `auth::public` is open.
    let v1 = v1
        .merge(auth::protected())
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            access::require,
        ))
        .merge(auth::public());

    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .nest("/api/v1", v1)
        .fallback(not_found)
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .layer(cors(cors_origins))
        .layer(axum::middleware::from_fn(request_id::middleware))
        .with_state(state)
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
            request_id::X_REQUEST_ID.clone(),
            access::X_CSRF_TOKEN.clone(),
        ])
        .expose_headers([request_id::X_REQUEST_ID.clone(), header::LOCATION])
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
