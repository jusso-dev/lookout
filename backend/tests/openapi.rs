//! Keeps `docs/openapi.json` honest (#121) and verifies the interactive docs
//! endpoints at `/api/docs` (#122).
//!
//! Regenerate the spec with:
//! `LOOKOUT_UPDATE_OPENAPI=1 cargo test --locked --test openapi`

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lookout::api::access::POLICY;
use lookout::api::error::{PROBLEM_BASE_URL, PROBLEM_JSON, PROBLEM_TYPES};
use lookout::api::openapi::render_json;
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router_with_limits};
use lookout::config::{AnalysisConfig, ApiLimits, FetchConfig, default_user_agent};
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("backend/ has a parent")
        .to_path_buf()
}

fn app_with_docs(docs_enabled: bool) -> Router {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy("postgres://nobody:nothing@127.0.0.1:1/none")
        .unwrap();
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy::default(),
    )
    .unwrap();
    let state = AppState {
        pool,
        max_page_size: 200,
        previewer: Previewer::new(fetcher, AnalysisConfig::default()),
        alerting: support::alerting(SsrfPolicy::default()),
        ai: Default::default(),
        data: Default::default(),
        auth: support::open_auth(),
    };
    let limits = ApiLimits {
        docs_enabled,
        ..ApiLimits::default()
    };
    router_with_limits(state, Vec::new(), &limits)
}

async fn send(app: &Router, req: Request<Body>) -> (StatusCode, axum::http::HeaderMap, String) {
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

#[test]
fn docs_openapi_json_is_current() {
    let path = repo_root().join("docs/openapi.json");
    let expected = render_json();
    if std::env::var_os("LOOKOUT_UPDATE_OPENAPI").is_some() {
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    let actual = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        actual == expected,
        "docs/openapi.json is out of date; run \
         `LOOKOUT_UPDATE_OPENAPI=1 cargo test --locked --test openapi` in backend/ \
         (or `make openapi`)"
    );
}

#[test]
fn openapi_spec_is_valid_3_1_and_covers_all_public_routes() {
    let raw = render_json();
    let doc: Value = serde_json::from_str(&raw).expect("valid JSON");

    // OpenAPI 3.1
    let version = doc["openapi"].as_str().expect("openapi version");
    assert!(version.starts_with("3.1."), "got {version}");

    let paths = doc["paths"].as_object().expect("paths object");

    // No internal-only routes may appear in the spec.
    for path in paths.keys() {
        assert!(
            path.starts_with("/api/v1/"),
            "unexpected non-v1 route in OpenAPI spec: {path}"
        );
        assert!(
            !path.contains("/metrics") && !path.contains("healthz") && !path.contains("readyz"),
            "internal route leaked into OpenAPI spec: {path}"
        );
    }

    // Every protected route in access::POLICY must be documented.
    for (method, route, _) in POLICY {
        let full_path = format!("/api/v1{route}");
        let item = paths
            .get(&full_path)
            .unwrap_or_else(|| panic!("missing path in OpenAPI spec: {method} {full_path}"));
        let method_key = method.to_ascii_lowercase();
        assert!(
            item.get(&method_key).is_some(),
            "missing operation in OpenAPI spec: {method} {full_path}"
        );
    }

    // Public auth and spec routes must be documented too.
    for (method, path) in [
        ("get", "/api/v1/auth/session"),
        ("post", "/api/v1/auth/setup"),
        ("post", "/api/v1/auth/login"),
        ("post", "/api/v1/auth/password-reset/request"),
        ("post", "/api/v1/auth/password-reset/confirm"),
        ("get", "/api/v1/auth/oidc/start"),
        ("get", "/api/v1/auth/oidc/callback"),
        ("get", "/api/v1/openapi.json"),
    ] {
        assert!(
            paths.get(path).and_then(|item| item.get(method)).is_some(),
            "missing public route in OpenAPI spec: {method} {path}"
        );
    }

    // Security schemes must be present.
    let schemes = doc["components"]["securitySchemes"]
        .as_object()
        .expect("securitySchemes");
    for name in ["bearer_auth", "session_cookie", "csrf_token"] {
        assert!(schemes.contains_key(name), "missing security scheme {name}");
    }

    // ProblemDetails schema and every problem type code must be documented.
    let schemas = doc["components"]["schemas"].as_object().expect("schemas");
    assert!(schemas.contains_key("ProblemDetails"));
    let description = doc["info"]["description"].as_str().expect("description");
    assert!(
        description.contains("api-stability.md"),
        "OpenAPI description must link to docs/api-stability.md (#128)"
    );
    for problem in PROBLEM_TYPES {
        let uri = format!("{PROBLEM_BASE_URL}{}", problem.code);
        assert!(
            description.contains(&uri),
            "OpenAPI description missing problem type {uri}"
        );
    }
}

#[tokio::test]
async fn interactive_docs_and_openapi_endpoints_serve_offline_assets() {
    let app = app_with_docs(true);

    // GET /api/docs and /api/docs/
    for path in ["/api/docs", "/api/docs/"] {
        let (status, headers, body) =
            send(&app, Request::get(path).body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        let ct = headers[header::CONTENT_TYPE].to_str().unwrap();
        assert!(ct.starts_with("text/html"), "{ct}");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        // Strictly offline & CSP-safe: no external URLs, no inline scripts/styles.
        assert!(
            !body.contains("http://") && !body.contains("https://"),
            "external URL found in {path}"
        );
        assert!(
            !body.contains("<style") && !body.contains("style=\""),
            "inline style found in {path}"
        );
        assert!(body.contains("href=\"/api/docs/style.css\""));
        assert!(body.contains("src=\"/api/docs/app.js\""));
    }

    // Same-origin JS and CSS assets
    let (status, headers, css) = send(
        &app,
        Request::get("/api/docs/style.css")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/css")
    );
    assert!(!css.contains("http://") && !css.contains("https://"));

    let (status, headers, js) = send(
        &app,
        Request::get("/api/docs/app.js")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/javascript")
    );
    assert!(js.contains("/api/v1/openapi.json"));
    assert!(!js.contains("http://") && !js.contains("https://"));

    // GET /api/v1/openapi.json
    let (status, headers, spec_text) = send(
        &app,
        Request::get("/api/v1/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let doc: Value = serde_json::from_str(&spec_text).unwrap();
    assert!(doc["openapi"].as_str().unwrap().starts_with("3.1."));
}

#[tokio::test]
async fn disabling_api_docs_returns_404_problem_json() {
    let app = app_with_docs(false);
    for path in [
        "/api/docs",
        "/api/docs/",
        "/api/docs/app.js",
        "/api/docs/style.css",
        "/api/v1/openapi.json",
    ] {
        let (status, headers, body) = send(
            &app,
            Request::get(path)
                .header("x-request-id", "docs-off-1")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(headers[header::CONTENT_TYPE], PROBLEM_JSON);
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["code"], "not_found");
        assert_eq!(json["status"], 404);
        assert_eq!(json["request_id"], "docs-off-1");
        assert_eq!(json["type"], "https://lookout.dev/problems/not_found");
    }
}
