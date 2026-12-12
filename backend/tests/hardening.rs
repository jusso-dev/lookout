//! API hardening: rate limits, body limits, panics, malformed input, the
//! new watch fields and baseline endpoints, and the metrics endpoint.

mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::get;
use http_body_util::BodyExt;
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router, router_with_limits};
use lookout::config::{AnalysisConfig, ApiLimits, FetchConfig, Secret, default_user_agent};
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

fn state(pool: PgPool) -> AppState {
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
    AppState {
        pool,
        max_page_size: 200,
        previewer: Previewer::new(fetcher, AnalysisConfig::default()),
        alerting: support::alerting(SsrfPolicy::default()),
        ai: Default::default(),
        data: Default::default(),
        auth: support::open_auth(),
    }
}

fn dead_pool() -> PgPool {
    PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(200))
        .connect_lazy("postgres://nobody:nothing@127.0.0.1:1/none")
        .unwrap()
}

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    text: String,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }
}

async fn raw(app: &Router, req: Request<Body>) -> Resp {
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        headers,
        text: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn json_req(method: &str, uri: &str, body: impl Into<Body>) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(body.into())
        .unwrap()
}

#[tokio::test]
async fn rate_limit_answers_429_with_retry_after() {
    let limits = ApiLimits {
        rate_limit_per_min: 3,
        ..ApiLimits::default()
    };
    let app = router_with_limits(state(dead_pool()), Vec::new(), &limits);
    let get = || Request::get("/api/v1/rules").body(Body::empty()).unwrap();
    for _ in 0..3 {
        assert_eq!(raw(&app, get()).await.status, StatusCode::OK);
    }
    let r = raw(&app, get()).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(r.json()["code"], "rate_limited");
    assert_eq!(r.json()["status"], 429);
    assert_eq!(
        r.json()["request_id"].as_str(),
        r.headers["x-request-id"].to_str().ok()
    );
    let retry: u64 = r.headers[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=20).contains(&retry), "{retry}");
    assert!(r.headers.contains_key("x-request-id"));
    // Health checks are never limited.
    let health = Request::get("/healthz").body(Body::empty()).unwrap();
    assert_eq!(raw(&app, health).await.status, StatusCode::OK);
}

#[tokio::test]
async fn oversized_bodies_get_413() {
    let limits = ApiLimits {
        max_request_bytes: 2048,
        ..ApiLimits::default()
    };
    let app = router_with_limits(state(dead_pool()), Vec::new(), &limits);
    let big = json!({ "name": "x".repeat(4096) }).to_string();
    let r = raw(&app, json_req("POST", "/api/v1/watches", big)).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", r.text);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(r.json()["code"], "payload_too_large");
}

/// Malformed and hostile JSON never produces a 5xx, a stack trace, SQL or a
/// file path.
#[tokio::test]
async fn malformed_json_is_a_clean_4xx() {
    let db = test_db!();
    let app = router(state(db.pool.clone()), Vec::new());
    let deep = format!("{}{}", "[".repeat(5000), "]".repeat(5000));
    let bodies: Vec<String> = vec![
        String::new(),
        "{".into(),
        "null".into(),
        "[]".into(),
        "\"string\"".into(),
        "{\"url\": }".into(),
        "{\"url\": \"\\ud800\"}".into(),
        "{\"interval_secs\": 1e400}".into(),
        "{\"interval_secs\": 99999999999999999999}".into(),
        "\u{0}\u{1}\u{2}".into(),
        "{\"a\":1,\"a\":2}".into(),
        deep,
    ];
    let routes = [
        ("POST", "/api/v1/watches"),
        (
            "PATCH",
            "/api/v1/watches/00000000-0000-0000-0000-000000000000",
        ),
        (
            "PUT",
            "/api/v1/watches/00000000-0000-0000-0000-000000000000/baseline",
        ),
        ("POST", "/api/v1/channels"),
        (
            "PUT",
            "/api/v1/watches/00000000-0000-0000-0000-000000000000/channels",
        ),
        ("POST", "/api/v1/filters/preview"),
    ];
    for (method, uri) in routes {
        for body in &bodies {
            let r = raw(&app, json_req(method, uri, body.clone())).await;
            assert!(
                r.status.is_client_error(),
                "{method} {uri} {body:.40?}: {} {}",
                r.status,
                r.text
            );
            let lower = r.text.to_ascii_lowercase();
            for leak in ["panicked", "src/", ".rs:", "select ", "sqlx", "backtrace"] {
                assert!(
                    !lower.contains(leak),
                    "{method} {uri}: {leak} in {}",
                    r.text
                );
            }
            assert_eq!(
                r.headers[header::CONTENT_TYPE],
                "application/problem+json",
                "{}",
                r.text
            );
            assert!(r.json()["code"].is_string(), "{}", r.text);
            assert_eq!(
                r.json()["request_id"].as_str(),
                r.headers["x-request-id"].to_str().ok()
            );
        }
    }
    // Wrong content type.
    let r = raw(
        &app,
        Request::post("/api/v1/watches")
            .header(header::CONTENT_TYPE, "text/plain")
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // Bad ids.
    let r = raw(
        &app,
        Request::get("/api/v1/watches/../../etc")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(r.status.is_client_error());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn panics_become_a_generic_500_with_a_request_id() {
    // A panicking handler behind the API's own panic hook and request ids.
    let app = Router::new()
        .route(
            "/boom",
            get(|| async { panic!("secret detail /src/x.rs SELECT 1") }),
        )
        .layer(tower_http::catch_panic::CatchPanicLayer::custom(
            lookout::api::on_panic,
        ))
        .layer(axum::middleware::from_fn(
            lookout::api::request_id::middleware,
        ));
    let handle = tokio::runtime::Handle::current();
    let (logs, r) = tokio::task::block_in_place(|| {
        lookout::logging::capture(|| {
            handle.block_on(raw(
                &app,
                Request::get("/boom")
                    .header("x-request-id", "panic-1")
                    .body(Body::empty())
                    .unwrap(),
            ))
        })
    });
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(r.json()["code"], "internal_error");
    assert_eq!(
        r.json()["type"],
        "https://lookout.dev/problems/internal_error"
    );
    assert_eq!(r.json()["status"], 500);
    assert_eq!(r.json()["request_id"], "panic-1");
    assert!(!r.text.contains("secret detail"), "{}", r.text);
    assert_eq!(r.headers["x-request-id"], "panic-1");
    let line = logs
        .lines()
        .find(|l| l.contains("handler panicked"))
        .unwrap_or_else(|| panic!("panic logged: {logs}"));
    assert!(line.contains("\"request_id\":\"panic-1\""), "{line}");
}

#[tokio::test]
async fn watch_fields_and_baseline_endpoints() {
    let db = test_db!();
    let app = router(state(db.pool.clone()), Vec::new());
    let r = raw(
        &app,
        json_req(
            "POST",
            "/api/v1/watches",
            json!({
                "url": "https://example.com/",
                "interval_secs": 300,
                "script_allowlist": ["CDN.example.net"],
                "ignore_robots": true,
                "alert_min_severity": "high"
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let w = r.json();
    assert_eq!(w["script_allowlist"], json!(["cdn.example.net"]));
    assert_eq!(w["ignore_robots"], true);
    assert_eq!(w["alert_min_severity"], "high");
    assert_eq!(w["baseline_snapshot_id"], Value::Null);
    let id = w["id"].as_str().unwrap().to_owned();

    // null clears the per-watch threshold; bad values are per-field errors.
    let r = raw(
        &app,
        json_req(
            "PATCH",
            &format!("/api/v1/watches/{id}"),
            json!({ "alert_min_severity": null }).to_string(),
        ),
    )
    .await;
    assert_eq!(r.json()["alert_min_severity"], Value::Null, "{}", r.text);
    let r = raw(
        &app,
        json_req(
            "PATCH",
            &format!("/api/v1/watches/{id}"),
            json!({ "script_allowlist": ["https://x/"], "alert_min_severity": "urgent" })
                .to_string(),
        ),
    )
    .await;
    let fields = &r.json()["details"]["fields"];
    assert!(fields["script_allowlist"].is_string() && fields["alert_min_severity"].is_string());

    // Baseline: only a successful snapshot of this watch.
    let snapshot = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2::uuid, 'h', 'b')",
    )
    .bind(snapshot)
    .bind(&id)
    .execute(&db.pool)
    .await
    .unwrap();
    let put = |body: Value| {
        json_req(
            "PUT",
            &format!("/api/v1/watches/{id}/baseline"),
            body.to_string(),
        )
    };
    let r = raw(&app, put(json!({ "snapshot_id": uuid::Uuid::new_v4() }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json()["details"]["fields"]["snapshot_id"].is_string());
    let r = raw(&app, put(json!({ "snapshot_id": snapshot }))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json()["baseline_snapshot_id"], snapshot.to_string());
    let r = raw(
        &app,
        Request::delete(format!("/api/v1/watches/{id}/baseline"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.json()["baseline_snapshot_id"], Value::Null);
    let missing = "/api/v1/watches/00000000-0000-0000-0000-000000000000/baseline";
    let r = raw(
        &app,
        json_req(
            "PUT",
            missing,
            json!({ "snapshot_id": snapshot }).to_string(),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn metrics_endpoint_is_token_protected_and_has_no_urls() {
    lookout::metrics::METRICS.check("unchanged", 0.1);
    let app = lookout::metrics::router(Some(Secret::new("metrics-token-123")), dead_pool());
    let get = |auth: Option<&str>| {
        let mut r = Request::get("/metrics");
        if let Some(a) = auth {
            r = r.header(header::AUTHORIZATION, a);
        }
        r.body(Body::empty()).unwrap()
    };
    assert_eq!(raw(&app, get(None)).await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        raw(&app, get(Some("Bearer wrong"))).await.status,
        StatusCode::UNAUTHORIZED
    );
    let r = raw(&app, get(Some("Bearer metrics-token-123"))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/openmetrics-text")
    );
    // Parse the exposition: every sample line is `name{labels} value`.
    for line in r
        .text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let (series, value) = line.rsplit_once(' ').unwrap();
        assert!(value.parse::<f64>().is_ok(), "{line}");
        assert!(series.starts_with("lookout_"), "{line}");
        assert!(
            !series.contains("http://") && !series.contains("https://"),
            "{line}"
        );
    }
    assert!(
        r.text
            .contains("lookout_checks_total{outcome=\"unchanged\"}")
    );
    assert!(r.text.contains("lookout_db_pool_in_use"));
    // The API router does not serve metrics.
    let api = router(state(dead_pool()), Vec::new());
    assert_eq!(raw(&api, get(None)).await.status, StatusCode::NOT_FOUND);
}
