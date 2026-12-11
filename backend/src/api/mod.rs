//! HTTP API: health endpoints plus everything under `/api/v1`.

pub mod changes;
pub mod channels;
pub mod error;
pub mod extract;
pub mod preview;
pub mod request_id;
pub mod rules;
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
    /// Watch options, retention and import limits.
    pub data: crate::config::DataConfig,
}

pub fn router(state: AppState, cors_origins: Vec<axum::http::HeaderValue>) -> Router {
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
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed);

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
        .allow_headers([header::CONTENT_TYPE, request_id::X_REQUEST_ID.clone()])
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

async fn method_not_allowed() -> ApiError {
    ApiError::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed for this route",
    )
}
