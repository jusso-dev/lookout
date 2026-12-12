//! HTTP API tests through the real router (no network listener).

mod support;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use std::time::Duration;

use lookout::api::preview::Previewer;
use lookout::api::{AppState, router};
use lookout::config::{AnalysisConfig, FetchConfig, default_user_agent};
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    json: Value,
}

fn state(pool: PgPool) -> AppState {
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy {
            allow: vec!["127.0.0.1/32".parse().unwrap()],
            allow_private: false,
        },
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

fn app(pool: PgPool) -> Router {
    router(state(pool), vec!["https://ui.example.com".parse().unwrap()])
}

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Resp {
    let mut req = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into()))
    };
    Resp {
        status,
        headers,
        json,
    }
}

async fn create(app: &Router, body: Value) -> Value {
    let r = send(app, "POST", "/api/v1/watches", Some(body)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.json
}

/// A pool pointing nowhere, for endpoints that must not need the database.
fn dead_pool() -> PgPool {
    PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://nobody:nothing@127.0.0.1:1/none")
        .unwrap()
}

#[tokio::test]
async fn healthz_needs_no_database() {
    let app = app(dead_pool());
    let r = send(&app, "GET", "/healthz", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["status"], "ok");
    assert_eq!(r.json["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn readyz_is_503_without_database() {
    let app = app(dead_pool());
    let r = send(&app, "GET", "/readyz", None).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.json["status"], "unavailable");
    assert!(
        !r.json.to_string().contains("nothing"),
        "no credentials in body"
    );
}

#[tokio::test]
async fn readyz_is_200_with_database() {
    let db = test_db!();
    let r = send(&app(db.pool.clone()), "GET", "/readyz", None).await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn request_id_is_generated_or_echoed() {
    let app = app(dead_pool());
    let r = send(&app, "GET", "/healthz", None).await;
    let generated = r.headers["x-request-id"].to_str().unwrap();
    assert!(Uuid::parse_str(generated).is_ok(), "{generated}");

    let req = Request::get("/healthz")
        .header("x-request-id", "client-abc_123")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.headers()["x-request-id"], "client-abc_123");

    let req = Request::get("/api/v1/nope")
        .header("x-request-id", "bad id with spaces")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_ne!(response.headers()["x-request-id"], "bad id with spaces");
}

#[tokio::test]
async fn cors_allows_only_configured_origin() {
    let app = app(dead_pool());
    let preflight = |origin: &'static str| {
        Request::builder()
            .method("OPTIONS")
            .uri("/api/v1/watches")
            .header("origin", origin)
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "content-type")
            .body(Body::empty())
            .unwrap()
    };
    let ok = app
        .clone()
        .oneshot(preflight("https://ui.example.com"))
        .await
        .unwrap();
    assert_eq!(
        ok.headers()["access-control-allow-origin"],
        "https://ui.example.com"
    );

    let evil = app
        .clone()
        .oneshot(preflight("https://evil.example"))
        .await
        .unwrap();
    assert!(evil.headers().get("access-control-allow-origin").is_none());

    // With no origin configured, no CORS headers at all.
    let none = router(state(dead_pool()), Vec::new());
    let r = none
        .oneshot(preflight("https://ui.example.com"))
        .await
        .unwrap();
    assert!(r.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn unknown_routes_use_error_body() {
    let app = app(dead_pool());
    let r = send(&app, "GET", "/api/v1/nothing-here", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json["error"]["code"], "not_found");
    let r = send(&app, "PUT", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(r.json["error"]["code"], "method_not_allowed");
}

#[tokio::test]
async fn watch_crud_round_trip() {
    let db = test_db!();
    let app = app(db.pool.clone());

    let created = create(
        &app,
        json!({
            "url": "https://example.com",
            "interval_secs": 300,
            "ignore_selectors": [".clock"],
        }),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["name"], "example.com", "name defaults to host");
    assert_eq!(created["url"], "https://example.com/");
    assert_eq!(created["interval_secs"], 300);
    assert_eq!(created["enabled"], true);
    assert_eq!(created["ignore_selectors"], json!([".clock"]));
    assert_eq!(created["include_selectors"], json!([]));
    assert_eq!(created["consecutive_failures"], 0);
    assert_eq!(created["unreviewed_count"], 0);
    assert!(created["last_checked_at"].is_null());
    assert!(created.get("lease_until").is_none());
    assert!(
        created["created_at"].as_str().unwrap().ends_with('Z'),
        "RFC 3339 UTC"
    );

    let got = send(&app, "GET", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(got.status, StatusCode::OK);
    assert_eq!(got.json["id"], id.as_str());

    let patched = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({ "name": "Home", "enabled": false, "exclude_selectors": ["#ads"] })),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.json);
    assert_eq!(patched.json["name"], "Home");
    assert_eq!(patched.json["enabled"], false);
    assert_eq!(patched.json["exclude_selectors"], json!(["#ads"]));
    assert_eq!(patched.json["interval_secs"], 300, "untouched");
    assert_eq!(
        patched.json["next_check_at"], created["next_check_at"],
        "interval unchanged"
    );

    let del = send(&app, "DELETE", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    let gone = send(&app, "GET", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(gone.json["error"]["code"], "not_found");
    let again = send(&app, "DELETE", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn patching_interval_recomputes_next_check() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "url": "https://example.com", "interval_secs": 86400 }),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    sqlx::query(
        "UPDATE watches SET last_checked_at = now() - interval '10 minutes', \
         next_check_at = now() + interval '23 hours' WHERE id = $1::uuid",
    )
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({ "interval_secs": 60 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let next: chrono::DateTime<chrono::Utc> =
        r.json["next_check_at"].as_str().unwrap().parse().unwrap();
    assert!(
        next <= chrono::Utc::now(),
        "now due: last check + 60s is in the past"
    );
}

#[tokio::test]
async fn create_validation_errors_are_per_field() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let cases = [
        (
            json!({ "url": "ftp://example.com", "interval_secs": 60 }),
            "url",
            "must be http or https",
        ),
        (
            json!({ "url": "javascript:alert(1)", "interval_secs": 60 }),
            "url",
            "must be http or https",
        ),
        (
            json!({ "url": format!("https://e.com/{}", "a".repeat(2050)), "interval_secs": 60 }),
            "url",
            "at most 2048",
        ),
        (json!({ "interval_secs": 60 }), "url", "is required"),
        (
            json!({ "url": "https://e.com", "interval_secs": 59 }),
            "interval_secs",
            "at least 60",
        ),
        (
            json!({ "url": "https://e.com" }),
            "interval_secs",
            "is required",
        ),
        (
            json!({ "url": "https://e.com", "interval_secs": "60" }),
            "interval_secs",
            "whole number",
        ),
        (
            json!({ "url": "https://e.com", "interval_secs": 60, "ignore_selectors": "x" }),
            "ignore_selectors",
            "array",
        ),
        (
            json!({ "url": "https://e.com", "interval_secs": 60, "name": "" }),
            "name",
            "must not be empty",
        ),
    ];
    for (body, field, message) in cases {
        let r = send(&app, "POST", "/api/v1/watches", Some(body.clone())).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(r.json["error"]["code"], "validation_failed");
        let got = r.json["error"]["details"]["fields"][field]
            .as_str()
            .unwrap_or_default();
        assert!(got.contains(message), "{body}: {field} -> {}", r.json);
    }

    // Several bad fields at once are all reported.
    let r = send(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({ "url": "nope", "interval_secs": 1 })),
    )
    .await;
    let fields = r.json["error"]["details"]["fields"].as_object().unwrap();
    assert!(fields.contains_key("url") && fields.contains_key("interval_secs"));

    // Unknown fields and malformed JSON are rejected too.
    let r = send(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({ "url": "https://e.com", "interval_secs": 60, "bogus": 1 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["error"]["code"], "invalid_json");
    assert!(
        r.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("bogus")
    );

    let req = Request::post("/api/v1/watches")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM watches")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 0, "nothing was created");
}

#[tokio::test]
async fn patch_validation_and_not_found() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "url": "https://example.com", "interval_secs": 60 }),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({ "interval_secs": 10, "enabled": null })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json["error"]["details"]["fields"]["interval_secs"].is_string());
    assert!(r.json["error"]["details"]["fields"]["enabled"].is_string());

    let missing = Uuid::new_v4();
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{missing}"),
        Some(json!({ "name": "x" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    let r = send(&app, "GET", "/api/v1/watches/not-a-uuid", None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["error"]["code"], "invalid_id");
}

#[tokio::test]
async fn list_watches_with_limit_and_offset() {
    let db = test_db!();
    let app = app(db.pool.clone());
    for i in 0..5 {
        create(
            &app,
            json!({ "url": format!("https://{i}.example.com"), "interval_secs": 60 }),
        )
        .await;
    }
    let r = send(&app, "GET", "/api/v1/watches?limit=2&offset=1", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["total"], 5);
    assert_eq!(r.json["items"].as_array().unwrap().len(), 2);
    let all = send(&app, "GET", "/api/v1/watches", None).await;
    assert_eq!(all.json["items"].as_array().unwrap().len(), 5);
    // Newest first.
    assert_eq!(all.json["items"][0]["url"], "https://4.example.com/");

    for bad in ["limit=0", "limit=201", "limit=abc", "offset=-1"] {
        let r = send(&app, "GET", &format!("/api/v1/watches?{bad}"), None).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn check_now_makes_watch_due() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "url": "https://example.com", "interval_secs": 3600 }),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    sqlx::query("UPDATE watches SET next_check_at = now() + interval '1 hour' WHERE id = $1::uuid")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    let r = send(&app, "POST", &format!("/api/v1/watches/{id}/check"), None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    let claimed = lookout::db::watches::claim_due(&db.pool, 10, 300)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);

    let r = send(
        &app,
        "POST",
        &format!("/api/v1/watches/{}/check", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// Insert `n` changes for a watch with distinct, increasing timestamps.
async fn seed_changes(pool: &PgPool, watch: Uuid, n: usize) -> Vec<Uuid> {
    let mut ids = Vec::new();
    let mut prev = Uuid::new_v4();
    sqlx::query("INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, 'h0', 'SNAPSHOT-BODY')")
        .bind(prev)
        .bind(watch)
        .execute(pool)
        .await
        .unwrap();
    for i in 0..n {
        let snap = Uuid::new_v4();
        sqlx::query("INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, $3, 'SNAPSHOT-BODY')")
            .bind(snap)
            .bind(watch)
            .bind(format!("h{}", i + 1))
            .execute(pool)
            .await
            .unwrap();
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, created_at) \
             VALUES ($1, $2, $3, $4, $5, now() - make_interval(mins => $6))",
        )
        .bind(id)
        .bind(watch)
        .bind(prev)
        .bind(snap)
        .bind(format!("--- a\n+++ b\n@@ -1 +1 @@\n-{i}\n+{}\n", i + 1))
        .bind((n - i) as i32)
        .execute(pool)
        .await
        .unwrap();
        ids.push(id);
        prev = snap;
    }
    ids.reverse(); // newest first
    ids
}

async fn collect_pages(app: &Router, base: &str, limit: u32) -> (Vec<String>, usize) {
    let mut ids = Vec::new();
    let mut pages = 0;
    let mut cursor: Option<String> = None;
    loop {
        let sep = if base.contains('?') { '&' } else { '?' };
        let uri = match &cursor {
            Some(c) => format!("{base}{sep}limit={limit}&cursor={c}"),
            None => format!("{base}{sep}limit={limit}"),
        };
        let r = send(app, "GET", &uri, None).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.json);
        pages += 1;
        for item in r.json["items"].as_array().unwrap() {
            assert!(item.get("diff").is_none(), "list must not include diffs");
            ids.push(item["id"].as_str().unwrap().to_owned());
        }
        match r.json["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_owned()),
            None => break,
        }
    }
    (ids, pages)
}

#[tokio::test]
async fn changes_pagination_edges() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "url": "https://example.com", "interval_secs": 60 }),
    )
    .await;
    let watch: Uuid = w["id"].as_str().unwrap().parse().unwrap();

    // Empty.
    let r = send(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch}/changes"),
        None,
    )
    .await;
    assert_eq!(r.json, json!({ "items": [], "next_cursor": null }));

    let expected: Vec<String> = seed_changes(&db.pool, watch, 5)
        .await
        .iter()
        .map(Uuid::to_string)
        .collect();

    // Exact multiple of the page size: the last full page has no cursor.
    let (ids, pages) = collect_pages(&app, &format!("/api/v1/watches/{watch}/changes"), 5).await;
    assert_eq!((ids.clone(), pages), (expected.clone(), 1));

    // Uneven pages, cross-watch endpoint.
    let (ids, pages) = collect_pages(&app, "/api/v1/changes", 2).await;
    assert_eq!((ids, pages), (expected.clone(), 3));

    // Page size of one.
    let (ids, _) = collect_pages(&app, "/api/v1/changes", 1).await;
    assert_eq!(ids, expected);

    // Cursor past a deleted row still continues correctly.
    let first = send(&app, "GET", "/api/v1/changes?limit=2", None).await;
    let cursor = first.json["next_cursor"].as_str().unwrap().to_owned();
    sqlx::query("DELETE FROM changes WHERE id = $1::uuid")
        .bind(&expected[1])
        .execute(&db.pool)
        .await
        .unwrap();
    let next = send(
        &app,
        "GET",
        &format!("/api/v1/changes?limit=2&cursor={cursor}"),
        None,
    )
    .await;
    let ids: Vec<&str> = next.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [expected[2].as_str(), expected[3].as_str()]);

    // Tampered cursor.
    let r = send(&app, "GET", "/api/v1/changes?cursor=garbage", None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["error"]["code"], "invalid_cursor");

    // Unknown watch.
    let r = send(
        &app,
        "GET",
        &format!("/api/v1/watches/{}/changes", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn change_detail_has_diff_neighbours_and_no_bodies() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "name": "Shop", "url": "https://example.com", "interval_secs": 60 }),
    )
    .await;
    let watch: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    let ids = seed_changes(&db.pool, watch, 3).await; // newest first

    let r = send(&app, "GET", &format!("/api/v1/changes/{}", ids[1]), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.json["diff"].as_str().unwrap().starts_with("--- a"));
    assert_eq!(r.json["signals"], json!([]));
    assert_eq!(r.json["severity"], "none");
    assert_eq!(r.json["watch_name"], "Shop");
    assert_eq!(r.json["next_id"], ids[0].to_string());
    assert_eq!(r.json["prev_id"], ids[2].to_string());
    assert!(r.json["reviewed_at"].is_null());
    assert!(r.json["from_fetched_at"].is_string() && r.json["to_fetched_at"].is_string());
    assert!(!r.json.to_string().contains("SNAPSHOT-BODY"));

    let newest = send(&app, "GET", &format!("/api/v1/changes/{}", ids[0]), None).await;
    assert!(newest.json["next_id"].is_null());
    let oldest = send(&app, "GET", &format!("/api/v1/changes/{}", ids[2]), None).await;
    assert!(oldest.json["prev_id"].is_null());

    let r = send(
        &app,
        "GET",
        &format!("/api/v1/changes/{}", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn review_and_unreview_are_idempotent_and_filterable() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "url": "https://example.com", "interval_secs": 60 }),
    )
    .await;
    let watch: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    let ids = seed_changes(&db.pool, watch, 3).await;

    let first = send(
        &app,
        "POST",
        &format!("/api/v1/changes/{}/review", ids[0]),
        None,
    )
    .await;
    assert_eq!(first.status, StatusCode::OK);
    let reviewed_at = first.json["reviewed_at"].as_str().unwrap().to_owned();
    let second = send(
        &app,
        "POST",
        &format!("/api/v1/changes/{}/review", ids[0]),
        None,
    )
    .await;
    assert_eq!(second.status, StatusCode::OK);
    assert_eq!(
        second.json["reviewed_at"],
        reviewed_at.as_str(),
        "first review time kept"
    );

    let reviewed = send(&app, "GET", "/api/v1/changes?reviewed=true", None).await;
    assert_eq!(reviewed.json["items"].as_array().unwrap().len(), 1);
    let unreviewed = send(&app, "GET", "/api/v1/changes?reviewed=false", None).await;
    assert_eq!(unreviewed.json["items"].as_array().unwrap().len(), 2);
    let any = send(&app, "GET", "/api/v1/changes?reviewed=", None).await;
    assert_eq!(any.json["items"].as_array().unwrap().len(), 3);
    let bad = send(&app, "GET", "/api/v1/changes?reviewed=maybe", None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);

    let w = send(&app, "GET", &format!("/api/v1/watches/{watch}"), None).await;
    assert_eq!(w.json["unreviewed_count"], 2);

    for _ in 0..2 {
        let r = send(
            &app,
            "DELETE",
            &format!("/api/v1/changes/{}/review", ids[0]),
            None,
        )
        .await;
        assert_eq!(r.status, StatusCode::NO_CONTENT);
    }
    let detail = send(&app, "GET", &format!("/api/v1/changes/{}", ids[0]), None).await;
    assert!(detail.json["reviewed_at"].is_null());

    let missing = Uuid::new_v4();
    assert_eq!(
        send(
            &app,
            "POST",
            &format!("/api/v1/changes/{missing}/review"),
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &app,
            "DELETE",
            &format!("/api/v1/changes/{missing}/review"),
            None
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn snapshots_list_and_errors_filter() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({ "url": "https://example.com", "interval_secs": 60 }),
    )
    .await;
    let watch: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    sqlx::query("INSERT INTO snapshots (id, watch_id, content_hash, body, status_code, fetched_at) VALUES ($1, $2, 'h', 'SNAPSHOT-BODY', 200, now() - interval '1 minute')")
        .bind(Uuid::new_v4()).bind(watch).execute(&db.pool).await.unwrap();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, error, status_code) VALUES ($1, $2, 'HTTP 500', 500)",
    )
    .bind(Uuid::new_v4())
    .bind(watch)
    .execute(&db.pool)
    .await
    .unwrap();

    let all = send(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch}/snapshots"),
        None,
    )
    .await;
    assert_eq!(all.status, StatusCode::OK);
    let items = all.json["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["error"], "HTTP 500");
    assert_eq!(items[1]["content_hash"], "h");
    assert_eq!(items[1]["truncated"], false);
    assert!(!all.json.to_string().contains("SNAPSHOT-BODY"));

    let errors = send(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch}/snapshots?errors=true"),
        None,
    )
    .await;
    assert_eq!(errors.json["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn snapshot_body_is_plain_text_and_never_rendered() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let watch = create(
        &app,
        json!({ "url": "https://example.com/", "interval_secs": 60 }),
    )
    .await;
    let watch = Uuid::parse_str(watch["id"].as_str().unwrap()).unwrap();
    let hostile = "<script>alert(1)</script>\n<iframe src=\"https://evil.example/\"></iframe>\n<form action=\"https://evil.example/steal\"><input name=p></form>\n";
    let good = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, 'h', $3)",
    )
    .bind(good)
    .bind(watch)
    .bind(hostile)
    .execute(&db.pool)
    .await
    .unwrap();
    let failed = Uuid::new_v4();
    sqlx::query("INSERT INTO snapshots (id, watch_id, error) VALUES ($1, $2, 'HTTP 500')")
        .bind(failed)
        .bind(watch)
        .execute(&db.pool)
        .await
        .unwrap();

    let r = send(&app, "GET", &format!("/api/v1/snapshots/{good}/body"), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers[header::CONTENT_TYPE], "text/plain; charset=utf-8");
    assert_eq!(r.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let csp = r.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(
        csp.contains("default-src 'none'") && csp.contains("sandbox"),
        "{csp}"
    );
    assert_eq!(
        r.json,
        Value::String(hostile.into()),
        "body returned byte for byte"
    );

    let r = send(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{failed}/body"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json["error"]["code"], "not_found");
    let r = send(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{}/body", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, "GET", "/api/v1/snapshots/not-a-uuid/body", None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn request_logs_carry_request_id_and_no_secrets() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let handle = tokio::runtime::Handle::current();
    let body = json!({ "url": "https://example.com/?token=SECRET-QUERY", "interval_secs": 60 });
    let (logs, status) = tokio::task::block_in_place(|| {
        lookout::logging::capture(|| {
            handle.block_on(async {
                let req = Request::post("/api/v1/watches")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer SECRET-TOKEN")
                    .header("x-request-id", "trace-me-1")
                    .body(Body::from(body.to_string()))
                    .unwrap();
                app.clone().oneshot(req).await.unwrap().status()
            })
        })
    });
    assert_eq!(status, StatusCode::CREATED);
    assert!(logs.contains("\"request_id\":\"trace-me-1\""), "{logs}");
    assert!(logs.contains("\"route\":\"/api/v1/watches\""), "{logs}");
    for secret in ["SECRET-TOKEN", "SECRET-QUERY", "Bearer"] {
        assert!(!logs.contains(secret), "{secret} leaked: {logs}");
    }
}

#[tokio::test]
async fn invalid_selectors_and_overrides_are_rejected_on_save() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let r = send(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({
            "url": "https://example.com",
            "interval_secs": 60,
            "include_selectors": ["main", "div["],
            "exclude_selectors": ["a:has(b)"],
            "severity_overrides": { "no_such_rule": "high" },
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);
    let fields = &r.json["error"]["details"]["fields"];
    assert!(
        fields["include_selectors"]
            .as_str()
            .unwrap()
            .starts_with("\"div[\" is not a valid CSS selector"),
        "{fields}"
    );
    assert!(
        fields["exclude_selectors"]
            .as_str()
            .unwrap()
            .contains(":has()")
    );
    assert!(
        fields["severity_overrides"]
            .as_str()
            .unwrap()
            .contains("not a known rule id")
    );

    let created = create(
        &app,
        json!({
            "url": "https://example.com",
            "interval_secs": 60,
            "severity_overrides": { "title_changed": "none" },
        }),
    )
    .await;
    assert_eq!(
        created["severity_overrides"],
        json!({ "title_changed": "none" })
    );
    let id = created["id"].as_str().unwrap();
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({ "severity_overrides": { "new_iframe": "critical" } })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(
        r.json["severity_overrides"],
        json!({ "new_iframe": "critical" })
    );
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({ "ignore_selectors": ["..bad"] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.json["error"]["details"]["fields"]["ignore_selectors"].is_string(),
        "{}",
        r.json
    );
}

#[tokio::test]
async fn rules_are_listed_without_a_database() {
    let r = send(&app(dead_pool()), "GET", "/api/v1/rules", None).await;
    assert_eq!(r.status, StatusCode::OK);
    let ids: Vec<&str> = r.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"new_script_src") && ids.contains(&"defacement_phrase"));
    assert_eq!(r.json["items"][0]["default_severity"], "low");
    assert!(r.json["items"][0]["description"].is_string());
    assert_eq!(
        r.json["weights"][0],
        json!({ "severity": "low", "points": 1 })
    );
}

#[tokio::test]
async fn filter_preview_returns_filtered_text_and_warnings() {
    let server = support::fixture::FixtureServer::start().await;
    server.script(
        "/page",
        [support::fixture::Step::html(
            "<title>T</title><nav>Menu</nav><main><h1>News</h1>\
             <p class=ad>Buy now</p><p>Story <time>09:00</time></p></main>",
        )],
    );
    let app = app(dead_pool());
    let r = send(
        &app,
        "POST",
        "/api/v1/filters/preview",
        Some(json!({
            "url": server.url("/page").as_str(),
            "include_selectors": ["main", "#missing"],
            "exclude_selectors": [".ad"],
            "ignore_selectors": ["time"],
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["text"], "News\nStory");
    assert_eq!(
        r.json["warnings"],
        json!(["Include selector \"#missing\" matched nothing."])
    );
    assert_eq!(r.json["matches"]["include_selectors"], json!([1, 0]));
    assert_eq!(r.json["matches"]["exclude_selectors"], json!([1]));
    assert_eq!(r.json["status_code"], 200);

    // No selectors: the whole page's visible text.
    let r = send(
        &app,
        "POST",
        "/api/v1/filters/preview",
        Some(json!({ "url": server.url("/page").as_str() })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["text"], "T\nMenu\nNews\nBuy now\nStory 09:00");
    assert_eq!(r.json["warnings"], json!([]));
}

#[tokio::test]
async fn filter_preview_validates_and_uses_the_ssrf_guard() {
    let app = app(dead_pool());
    let r = send(
        &app,
        "POST",
        "/api/v1/filters/preview",
        Some(json!({ "include_selectors": ["div["] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["error"]["details"]["fields"]["url"], "is required");
    assert!(r.json["error"]["details"]["fields"]["include_selectors"].is_string());

    // Metadata and private addresses are refused before any request.
    for url in [
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.1/",
    ] {
        let r = send(
            &app,
            "POST",
            "/api/v1/filters/preview",
            Some(json!({ "url": url })),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{url}: {}", r.json);
        assert!(
            r.json["error"]["details"]["fields"]["url"]
                .as_str()
                .unwrap()
                .starts_with("blocked:"),
            "{}",
            r.json
        );
    }

    // A failed fetch is a 502 with the reason.
    let server = support::fixture::FixtureServer::start().await;
    server.script("/gone", [support::fixture::Step::status(404)]);
    let r = send(
        &app,
        "POST",
        "/api/v1/filters/preview",
        Some(json!({ "url": server.url("/gone").as_str() })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_GATEWAY, "{}", r.json);
    assert_eq!(r.json["error"]["code"], "fetch_failed");
    assert_eq!(
        r.json["error"]["message"],
        "could not fetch the page: HTTP 404"
    );
}
