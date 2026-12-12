//! v0.2 watch options, retention and import/export, end to end through the
//! router, the check pipeline and Postgres.

mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router};
use lookout::config::{AnalysisConfig, DataConfig, FetchConfig, default_user_agent};
use lookout::db::audit::Actor;
use lookout::db::watches;
use lookout::fetch::Fetcher;
use lookout::retention::{self, Policy};
use lookout::worker::check::{self, Context, Outcome};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::fixture::{FixtureServer, Step};
use tower::ServiceExt;
use uuid::Uuid;

fn fetcher() -> Fetcher {
    Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        support::loopback_only(),
    )
    .unwrap()
}

fn data() -> DataConfig {
    DataConfig {
        ssrf: support::loopback_only(),
        ..DataConfig::default()
    }
}

fn app(pool: PgPool) -> Router {
    router(
        AppState {
            pool,
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: support::alerting(support::loopback_only()),
            ai: Default::default(),
            data: data(),
            auth: support::open_auth(),
        },
        Vec::new(),
    )
}

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    json: Value,
    text: String,
}

async fn raw(app: &Router, method: &str, uri: &str, content_type: &str, body: Vec<u8>) -> Resp {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Resp {
        status,
        headers,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        text,
    }
}

async fn send(app: &Router, method: &str, uri: &str, body: Option<Value>) -> Resp {
    let bytes = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
    raw(app, method, uri, "application/json", bytes).await
}

async fn create(app: &Router, body: Value) -> Value {
    let r = send(app, "POST", "/api/v1/watches", Some(body)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.json
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Make the watch due, claim it and run one check.
async fn check_once(pool: &PgPool, id: &str) -> Outcome {
    sqlx::query("UPDATE watches SET next_check_at = now(), lease_until = NULL WHERE id = $1::uuid")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let claimed = watches::claim_due(pool, 10, 300)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id.to_string() == id)
        .unwrap();
    let context = Context {
        analysis: AnalysisConfig::default(),
        data: data(),
        keys: Some(support::keyring()),
    };
    check::run(pool, &fetcher(), &context, &claimed)
        .await
        .unwrap()
}

#[tokio::test]
async fn watch_options_round_trip_and_validate() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({
            "url": "https://example.com/",
            "interval_secs": 600,
            "include_selectors": ["//main", "#price"],
            "extract_mode": "text",
            "ignore_text": ["Updated"],
            "ignore_regex": [r"\d+ views"],
            "ignore_whitespace": true,
            "ignore_case": true,
            "trigger_rules": {"appears": ["Sold out"], "min_change_percent": 10},
            "schedule": {"kind": "cron", "cron": "0 9 * * 1-5"},
            "retention_days": 7,
            "request": {"method": "POST", "headers": {"Authorization": "Bearer s3cret-token"},
                        "body": "q=1", "user_agent": "Bot/1", "timeout_secs": 30}
        }),
    )
    .await;
    assert_eq!(w["extract_mode"], "text");
    assert_eq!(w["schedule"]["timezone"], "UTC", "default zone filled in");
    assert_eq!(
        w["request"],
        json!({"method": "POST", "user_agent": "Bot/1", "timeout_secs": 30,
               "header_names": ["authorization"], "body_set": true})
    );
    assert!(!w.to_string().contains("s3cret") && !w.to_string().contains("q=1"));
    assert_eq!(w["selector_warning"], false);
    assert_eq!(w["tags"], json!([]));
    let stored: Vec<u8> = sqlx::query_scalar("SELECT request_secret FROM watches")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(!stored.windows(6).any(|w| w == b"s3cret"));

    // A null header value keeps the stored secret; other fields replace.
    let id = w["id"].as_str().unwrap();
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"request": {"method": "POST", "headers": {"Authorization": null, "X-Extra": "1"}},
                    "retention_days": null})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(
        r.json["request"]["header_names"],
        json!(["authorization", "x-extra"])
    );
    assert_eq!(r.json["request"]["body_set"], true);
    assert!(r.json["retention_days"].is_null());

    for (body, field, msg) in [
        (
            json!({"extract_mode": "pdf"}),
            "extract_mode",
            "html, text or json",
        ),
        (
            json!({"json_path": "$.a"}),
            "json_path",
            "only used when extract_mode is json",
        ),
        (
            json!({"ignore_regex": ["(a"]}),
            "ignore_regex",
            "not a valid",
        ),
        (
            json!({"include_selectors": ["//a[//b]"]}),
            "include_selectors",
            "inside a predicate",
        ),
        (
            json!({"trigger_rules": {"regex": ["("]}}),
            "trigger_rules",
            "not a valid",
        ),
        (
            json!({"schedule": {"kind": "cron", "cron": "nope"}}),
            "schedule",
            "five fields",
        ),
        (
            json!({"request": {"method": "DELETE"}}),
            "request",
            "GET, HEAD or POST",
        ),
        (
            json!({"request": {"headers": {"Host": "x"}}}),
            "request",
            "cannot be set",
        ),
        (
            json!({"retention_snapshots": -1}),
            "retention_snapshots",
            "whole number",
        ),
    ] {
        let r = send(
            &app,
            "PATCH",
            &format!("/api/v1/watches/{id}"),
            Some(body.clone()),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}");
        let got = r.json["error"]["details"]["fields"][field]
            .as_str()
            .unwrap_or_default();
        assert!(got.contains(msg), "{body}: {}", r.json);
    }

    // Without a secret key, headers cannot be stored.
    let r = router(
        AppState {
            pool: db.pool.clone(),
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: lookout::alert::Alerting::new(
                None,
                &support::alert_config(),
                support::loopback_only(),
                default_user_agent(),
            )
            .unwrap(),
            ai: Default::default(),
            data: data(),
            auth: support::open_auth(),
        },
        Vec::new(),
    );
    let res = send(
        &r,
        "POST",
        "/api/v1/watches",
        Some(json!({"url": "https://e.com/", "interval_secs": 60,
                    "request": {"headers": {"X-Key": "v"}}})),
    )
    .await;
    assert!(
        res.json["error"]["details"]["fields"]["request"]
            .as_str()
            .unwrap()
            .contains("LOOKOUT_SECRET_KEY")
    );
}

#[tokio::test]
async fn review_fixes_for_watch_validation() {
    let db = test_db!();
    let app = app(db.pool.clone());
    // `name: null` on create derives the name, as omitting it does.
    let w = create(
        &app,
        json!({"url": "https://a.example/x", "interval_secs": 60, "name": null}),
    )
    .await;
    assert_eq!(w["name"], "a.example");
    let id = w["id"].as_str().unwrap();

    // HEAD returns no body, so it cannot feed JSON extraction.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"extract_mode": "json", "request": {"method": "HEAD"}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.json["error"]["details"]["fields"]["request"]
            .as_str()
            .unwrap()
            .contains("HEAD")
    );

    // Stored credentials never follow the watch to another origin.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"request": {"headers": {"Authorization": "Bearer t"}}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"url": "https://other.example/"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.json["error"]["details"]["fields"]["request"]
            .as_str()
            .unwrap()
            .contains("another site")
    );
    // Same origin keeps them; null placeholders cannot carry them across.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"url": "https://a.example/y"})),
    )
    .await;
    assert_eq!(r.json["request"]["header_names"], json!(["authorization"]));
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"url": "https://other.example/", "request": {"headers": {"Authorization": null}}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"url": "https://other.example/", "request": {"headers": {"Authorization": "Bearer new"}}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);

    // The implicit GET is checked against the allowed methods on create.
    let head_only = router(
        AppState {
            pool: db.pool.clone(),
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: support::alerting(support::loopback_only()),
            ai: Default::default(),
            data: DataConfig {
                allowed_methods: vec!["HEAD".into()],
                ..data()
            },
            auth: support::open_auth(),
        },
        Vec::new(),
    );
    let r = send(
        &head_only,
        "POST",
        "/api/v1/watches",
        Some(json!({"url": "https://h.example/", "interval_secs": 60})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &head_only,
        "POST",
        "/api/v1/watches",
        Some(json!({"url": "https://h.example/", "interval_secs": 60,
                    "request": {"method": "HEAD"}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
}

#[tokio::test]
async fn post_requests_are_never_retried() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let server = FixtureServer::start().await;
    server.script("/submit", [Step::status(503)]);
    let w = create(
        &app,
        json!({"url": server.url("/submit").as_str(), "interval_secs": 60,
               "request": {"method": "POST", "body": "q=1"}}),
    )
    .await;
    // The fetcher allows 1 attempt in these tests; use a retrying one.
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 3,
            user_agent: default_user_agent(),
        },
        support::loopback_only(),
    )
    .unwrap();
    sqlx::query("UPDATE watches SET next_check_at = now()")
        .execute(&db.pool)
        .await
        .unwrap();
    let claimed = watches::claim_due(&db.pool, 1, 300)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(claimed.id.to_string(), w["id"].as_str().unwrap());
    let context = Context {
        keys: Some(support::keyring()),
        data: data(),
        ..Context::default()
    };
    check::run(&db.pool, &fetcher, &context, &claimed)
        .await
        .unwrap();
    assert_eq!(server.hits("/submit"), 1);
}

#[tokio::test]
async fn request_options_reach_the_server() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let server = FixtureServer::start().await;
    server.script(
        "/api",
        [Step::new(200, "application/json", r#"{"b":2,"a":1}"#)],
    );
    let w = create(
        &app,
        json!({
            "url": server.url("/api").as_str(),
            "interval_secs": 60,
            "extract_mode": "json",
            "request": {"method": "POST", "headers": {"X-Api-Key": "k-123"},
                        "body": "{\"q\":1}", "user_agent": "LookoutTest/1"}
        }),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    assert_eq!(check_once(&db.pool, id).await, Outcome::Baseline);
    let got = server.received("/api");
    assert_eq!(got[0].method, "POST");
    assert_eq!(got[0].headers["x-api-key"], "k-123");
    assert_eq!(got[0].headers["user-agent"], "LookoutTest/1");
    assert_eq!(&got[0].body[..], b"{\"q\":1}");
    // JSON mode stores sorted keys.
    let body: String = sqlx::query_scalar("SELECT body FROM snapshots")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(body, "{\n\"a\": 1,\n\"b\": 2\n}\n");
    // Reordered keys are not a change.
    server.script(
        "/api",
        [Step::new(200, "application/json", r#"{"a":1,"b":2}"#)],
    );
    assert_eq!(check_once(&db.pool, id).await, Outcome::Unchanged);
}

#[tokio::test]
async fn credentials_never_follow_a_redirect_to_another_site() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let server = FixtureServer::start().await;
    // Same server, different origin (localhost vs 127.0.0.1).
    let elsewhere = format!("http://localhost:{}/steal", server.addr().port());
    server.script("/r", [Step::redirect(&elsewhere)]);
    server.script("/steal", [Step::html("gotcha")]);
    let w = create(
        &app,
        json!({"url": server.url("/r").as_str(), "interval_secs": 60,
               "request": {"headers": {"X-Api-Key": "k-123"}}}),
    )
    .await;
    assert_eq!(
        check_once(&db.pool, w["id"].as_str().unwrap()).await,
        Outcome::Error
    );
    assert_eq!(server.hits("/steal"), 0);
    let error: String = sqlx::query_scalar("SELECT error FROM snapshots")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(
        error.contains("redirect to another site refused"),
        "{error}"
    );

    // A same-origin redirect is still followed.
    server.script("/r", [Step::redirect("/ok")]);
    server.script("/ok", [Step::html("fine")]);
    assert_eq!(
        check_once(&db.pool, w["id"].as_str().unwrap()).await,
        Outcome::Baseline
    );
    assert_eq!(server.received("/ok")[0].headers["x-api-key"], "k-123");
}

#[tokio::test]
async fn triggers_gate_alerts_but_changes_are_recorded() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let server = FixtureServer::start().await;
    server.script("/p", [Step::html("<p>Sold out</p>")]);
    let w = create(
        &app,
        json!({"url": server.url("/p").as_str(), "interval_secs": 60,
               "extract_mode": "text", "trigger_rules": {"appears": ["In stock"]}}),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(
            json!({"kind": "webhook", "url": server.url("/hook").as_str(),
                    "secret": "0123456789abcdef0123"}),
        ),
    )
    .await;
    assert_eq!(ch.status, StatusCode::CREATED, "{}", ch.json);
    let r = send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{id}/channels"),
        Some(json!({"channel_ids": [ch.json["id"]]})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);

    assert_eq!(check_once(&db.pool, id).await, Outcome::Baseline);
    server.script("/p", [Step::html("<p>Sold out!</p>")]);
    assert_eq!(check_once(&db.pool, id).await, Outcome::Changed);
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM alert_deliveries").await,
        0
    );
    server.script("/p", [Step::html("<p>In stock now</p>")]);
    assert_eq!(check_once(&db.pool, id).await, Outcome::Changed);
    assert_eq!(count(&db.pool, "SELECT count(*) FROM changes").await, 2);
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM alert_deliveries").await,
        1
    );
}

#[tokio::test]
async fn ignore_options_xpath_and_selector_warning() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let server = FixtureServer::start().await;
    let page = |views: u32, price: &str| {
        Step::html(&format!(
            "<main><h1>Widget</h1><p class=price>{price}</p><p>{views} views</p></main>"
        ))
    };
    server.script("/w", [page(10, "$5")]);
    let w = create(
        &app,
        json!({"url": server.url("/w").as_str(), "interval_secs": 60,
               "include_selectors": ["//main"], "extract_mode": "text",
               "ignore_regex": [r".*\d+ views.*"]}),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    assert_eq!(check_once(&db.pool, id).await, Outcome::Baseline);
    server.script("/w", [page(11, "$5")]);
    assert_eq!(check_once(&db.pool, id).await, Outcome::Unchanged);
    server.script("/w", [page(12, "$6")]);
    assert_eq!(check_once(&db.pool, id).await, Outcome::Changed);

    // The site is redesigned: the include selector stops matching.
    server.script("/w", [Step::html("<div>new layout</div>")]);
    for _ in 0..3 {
        check_once(&db.pool, id).await;
    }
    let r = send(&app, "GET", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(r.json["include_empty_checks"], 3);
    assert_eq!(r.json["selector_warning"], true);
    // Fixing the selectors clears the warning.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        Some(json!({"include_selectors": ["div"]})),
    )
    .await;
    assert_eq!(r.json["selector_warning"], false);
}

#[tokio::test]
async fn schedules_set_the_next_check() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({"url": "https://example.com/", "interval_secs": 60,
               "schedule": {"kind": "cron", "cron": "0 3 * * *", "timezone": "Australia/Sydney"}}),
    )
    .await;
    let next: chrono::DateTime<chrono::Utc> = w["next_check_at"].as_str().unwrap().parse().unwrap();
    let local = jiff::Timestamp::from_second(next.timestamp())
        .unwrap()
        .to_zoned_datetime(jiff::tz::TimeZone::get("Australia/Sydney").unwrap());
    assert_eq!(local.strftime("%H:%M").to_string(), "03:00");

    let r = send(
        &app,
        "POST",
        "/api/v1/schedules/preview",
        Some(json!({"schedule": {"kind": "cron", "cron": "30 9 * * 1"}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["next_runs"].as_array().unwrap().len(), 5);
    assert!(r.json["description"].as_str().unwrap().contains("09:30"));
    let r = send(
        &app,
        "POST",
        "/api/v1/schedules/preview",
        Some(json!({"schedule": {"active_hours": {"start": "25:00", "end": "10:00"}}})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn tags_crud_assignment_and_filtering() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let r = send(
        &app,
        "POST",
        "/api/v1/tags",
        Some(json!({"name": "Prod", "colour": "teal"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    assert_eq!(r.json["colour"], "#0F766E");
    let prod = r.json["id"].as_str().unwrap().to_owned();
    let r = send(&app, "POST", "/api/v1/tags", Some(json!({"name": "prod"}))).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = send(
        &app,
        "POST",
        "/api/v1/tags",
        Some(json!({"name": "x", "colour": "#FFFF00"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let a = create(
        &app,
        json!({"url": "https://a.example/", "interval_secs": 60}),
    )
    .await;
    create(
        &app,
        json!({"url": "https://b.example/", "interval_secs": 60}),
    )
    .await;
    let r = send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{}/tags", a["id"].as_str().unwrap()),
        Some(json!({"tag_ids": [prod]})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["tags"][0]["name"], "Prod");
    let r = send(&app, "GET", &format!("/api/v1/watches?tag={prod}"), None).await;
    assert_eq!(r.json["total"], 1);
    assert_eq!(r.json["items"][0]["url"], "https://a.example/");
    let r = send(&app, "GET", "/api/v1/tags", None).await;
    assert_eq!(r.json["items"][0]["watch_count"], 1);
    assert_eq!(r.json["palette"].as_array().unwrap().len(), 10);
    let r = send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{}/tags", a["id"].as_str().unwrap()),
        Some(json!({"tag_ids": [Uuid::new_v4()]})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    // Deleting a tag keeps the watches.
    let r = send(&app, "DELETE", &format!("/api/v1/tags/{prod}"), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert_eq!(count(&db.pool, "SELECT count(*) FROM watches").await, 2);
}

/// One watch with `n` good snapshots an hour apart, oldest first, and a
/// change between each consecutive pair. Returns the snapshot ids.
async fn seed_history(pool: &PgPool, watch: Uuid, n: usize, reviewed: bool) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for i in 0..n {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO snapshots (id, watch_id, fetched_at, content_hash, body) \
             VALUES ($1, $2, now() - make_interval(hours => $3), $4, 'BODY')",
        )
        .bind(id)
        .bind(watch)
        .bind((n - i) as i32 * 24)
        .bind(format!("h{i}"))
        .execute(pool)
        .await
        .unwrap();
        if let Some(prev) = ids.last() {
            sqlx::query(
                "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, \
                     reviewed_at, created_at) \
                 VALUES ($1, $2, $3, $4, 'diff', CASE WHEN $5 THEN now() END, \
                     now() - make_interval(hours => $6))",
            )
            .bind(Uuid::new_v4())
            .bind(watch)
            .bind(prev)
            .bind(id)
            .bind(reviewed)
            .bind((n - i) as i32 * 24)
            .execute(pool)
            .await
            .unwrap();
        }
        ids.push(id);
    }
    ids
}

#[tokio::test]
async fn prune_protects_baselines_and_unreviewed_evidence() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let reviewed = create(
        &app,
        json!({"url": "https://r.example/", "interval_secs": 60}),
    )
    .await;
    let pending = create(
        &app,
        json!({"url": "https://p.example/", "interval_secs": 60}),
    )
    .await;
    let lonely = create(
        &app,
        json!({"url": "https://l.example/", "interval_secs": 60,
                                     "retention_snapshots": 0, "retention_days": 0}),
    )
    .await;
    let rid: Uuid = reviewed["id"].as_str().unwrap().parse().unwrap();
    let pid: Uuid = pending["id"].as_str().unwrap().parse().unwrap();
    let lid: Uuid = lonely["id"].as_str().unwrap().parse().unwrap();
    let r_snaps = seed_history(&db.pool, rid, 6, true).await;
    let p_snaps = seed_history(&db.pool, pid, 6, false).await;
    seed_history(&db.pool, lid, 3, true).await;
    // An old failed check, an old finished delivery and old audit entry.
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, error) \
         VALUES (gen_random_uuid(), $1, now() - interval '60 days', 'timeout')",
    )
    .bind(rid)
    .execute(&db.pool)
    .await
    .unwrap();

    // The oldest snapshot is the trusted baseline, so it stays too.
    sqlx::query("UPDATE watches SET baseline_snapshot_id = $2 WHERE id = $1")
        .bind(rid)
        .bind(r_snaps[0])
        .execute(&db.pool)
        .await
        .unwrap();

    // Keep 2 days, any count: 3 old snapshots of `reviewed` expire.
    let r = send(
        &app,
        "PUT",
        "/api/v1/settings/retention",
        Some(json!({"days": 2, "snapshots": 0})),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["effective"]["days"], 2);
    assert_eq!(r.json["defaults"]["days"], 90);

    let dry = send(&app, "POST", "/api/v1/admin/prune?dry_run=true", None).await;
    assert_eq!(dry.status, StatusCode::OK, "{}", dry.json);
    assert_eq!(dry.json["dry_run"], true);
    let before = count(&db.pool, "SELECT count(*) FROM snapshots").await;
    let real = send(&app, "POST", "/api/v1/admin/prune", None).await;
    assert_eq!(real.status, StatusCode::OK);
    for key in ["changes", "snapshots", "error_snapshots"] {
        assert_eq!(dry.json[key], real.json[key], "dry run matches for {key}");
    }
    assert_eq!(real.json["error_snapshots"], 1);
    let after = count(&db.pool, "SELECT count(*) FROM snapshots").await;
    assert_eq!(before - after, real.json["snapshots"].as_i64().unwrap() + 1);

    // Reviewed watch: the trusted baseline, the latest and the one before it
    // (inside 2 days) remain; others and their reviewed changes are gone.
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM snapshots WHERE watch_id = $1 AND error IS NULL ORDER BY fetched_at",
    )
    .bind(rid)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(left, [&r_snaps[..1], &r_snaps[4..]].concat());
    // Unreviewed changes keep every snapshot they point at.
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE watch_id = $1")
        .bind(pid)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(kept, p_snaps.len() as i64);
    // A watch override of 0 keeps everything.
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE watch_id = $1")
        .bind(lid)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(kept, 3);
    // Only the change into the latest snapshot survives: the one into
    // snapshot 4 (just over 2 days old) is pruned, and snapshot 4 stays
    // because the surviving change starts from it.
    let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT from_snapshot_id, to_snapshot_id FROM changes \
         WHERE watch_id = $1 ORDER BY created_at",
    )
    .bind(rid)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(pairs, [(r_snaps[4], r_snaps[5])]);
    assert_eq!(
        count(
            &db.pool,
            "SELECT count(*) FROM audit_entries WHERE action = 'retention.pruned'"
        )
        .await,
        1
    );

    let eff = send(
        &app,
        "GET",
        &format!("/api/v1/watches/{lid}/retention"),
        None,
    )
    .await;
    assert_eq!(eff.json["days"], json!({"value": 0, "source": "watch"}));
    assert!(
        eff.json["summary"]
            .as_str()
            .unwrap()
            .contains("no days limit")
    );
    let settings = send(&app, "GET", "/api/v1/settings/retention", None).await;
    assert!(settings.json["last_prune"]["snapshots"].as_i64().unwrap() > 0);

    // Running again finds nothing.
    let again = retention::prune(&db.pool, Policy::default(), 2, false, Actor::INSTANCE)
        .await
        .unwrap();
    assert_eq!((again.changes, again.snapshots), (0, 0));
}

#[tokio::test]
async fn prune_keeps_live_deliveries_and_status_change_evidence() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({"url": "https://d.example/", "interval_secs": 60}),
    )
    .await;
    let id: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    let snaps = seed_history(&db.pool, id, 4, true).await;
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"kind": "webhook", "url": "https://hooks.example/x",
                    "secret": "0123456789abcdef0123"})),
    )
    .await;
    // The oldest reviewed change still has a delivery waiting to retry.
    sqlx::query(
        "INSERT INTO alert_deliveries (id, change_id, channel_id, status) \
         SELECT gen_random_uuid(), id, $2, 'failed' FROM changes WHERE to_snapshot_id = $1",
    )
    .bind(snaps[1])
    .bind(ch.json["id"].as_str().unwrap().parse::<Uuid>().unwrap())
    .execute(&db.pool)
    .await
    .unwrap();
    // A 200 -> 500 status change: an unreviewed change into an old error
    // snapshot.
    let err_snap = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, error, status_code) \
         VALUES ($1, $2, now() - interval '400 days', 'HTTP 500', 500)",
    )
    .bind(err_snap)
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff) \
         VALUES (gen_random_uuid(), $1, $2, $3, '')",
    )
    .bind(id)
    .bind(snaps[3])
    .bind(err_snap)
    .execute(&db.pool)
    .await
    .unwrap();

    send(
        &app,
        "PUT",
        "/api/v1/settings/retention",
        Some(json!({"snapshots": 1})),
    )
    .await;
    let dry = retention::prune(&db.pool, Policy::default(), 2, true, Actor::INSTANCE)
        .await
        .unwrap();
    let real = retention::prune(&db.pool, Policy::default(), 2, false, Actor::INSTANCE)
        .await
        .unwrap();
    assert_eq!(
        (dry.changes, dry.deliveries),
        (real.changes, real.deliveries)
    );
    // The change with a pending delivery stays, with its delivery.
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM alert_deliveries").await,
        1
    );
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM changes WHERE to_snapshot_id = $1")
        .bind(snaps[1])
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1);
    // The status change and its error snapshot stay.
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE id = $1")
        .bind(err_snap)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1);
    assert_eq!(real.error_snapshots, 0);
}

#[tokio::test]
async fn prune_handles_digests_and_reviewed_status_changes() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({"url": "https://g.example/", "interval_secs": 60}),
    )
    .await;
    let id: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    let snaps = seed_history(&db.pool, id, 5, true).await;
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"kind": "webhook", "url": "https://hooks.example/x",
                    "secret": "0123456789abcdef0123"})),
    )
    .await;
    let channel: Uuid = ch.json["id"].as_str().unwrap().parse().unwrap();
    let change_into = |snap: Uuid| {
        let pool = db.pool.clone();
        async move {
            sqlx::query_scalar::<_, Uuid>("SELECT id FROM changes WHERE to_snapshot_id = $1")
                .bind(snap)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let old = "now() - interval '400 days'";
    // Digest heads: one sent long ago, one still retrying.
    let (sent_head, retry_head) = (Uuid::new_v4(), Uuid::new_v4());
    for (head, snap, status) in [
        (sent_head, snaps[3], "sent"),
        (retry_head, snaps[4], "failed"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO alert_deliveries (id, change_id, channel_id, status, created_at) \
             VALUES ($1, $2, $3, '{status}', {old})"
        )))
        .bind(head)
        .bind(change_into(snap).await)
        .bind(channel)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    // Older changes folded into those digests.
    let (done_fold, live_fold) = (change_into(snaps[1]).await, change_into(snaps[2]).await);
    for (change, head) in [(done_fold, sent_head), (live_fold, retry_head)] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO alert_deliveries (id, change_id, channel_id, status, digest_id, created_at) \
             VALUES (gen_random_uuid(), $1, $2, 'digested', $3, {old})"
        )))
        .bind(change)
        .bind(channel)
        .bind(head)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    // A reviewed 200 -> 500 change into an old error snapshot.
    let err_snap = Uuid::new_v4();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO snapshots (id, watch_id, fetched_at, error, status_code) \
         VALUES ($1, $2, {old}, 'HTTP 500', 500)"
    )))
    .bind(err_snap)
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, reviewed_at) \
         VALUES (gen_random_uuid(), $1, $2, $3, '', now())",
    )
    .bind(id)
    .bind(snaps[4])
    .bind(err_snap)
    .execute(&db.pool)
    .await
    .unwrap();

    send(
        &app,
        "PUT",
        "/api/v1/settings/retention",
        Some(json!({"snapshots": 1, "deliveries_days": 30})),
    )
    .await;
    let dry = retention::prune(&db.pool, Policy::default(), 2, true, Actor::INSTANCE)
        .await
        .unwrap();
    let real = retention::prune(&db.pool, Policy::default(), 2, false, Actor::INSTANCE)
        .await
        .unwrap();
    // The dry run counts each delivery once and matches the real run.
    assert_eq!(
        (
            dry.changes,
            dry.snapshots,
            dry.deliveries,
            dry.error_snapshots
        ),
        (
            real.changes,
            real.snapshots,
            real.deliveries,
            real.error_snapshots
        )
    );
    let exists = |table: &'static str, id: Uuid| {
        let pool = db.pool.clone();
        async move {
            sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!(
                "SELECT EXISTS (SELECT 1 FROM {table} WHERE id = $1)"
            )))
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    // A digested delivery whose head was sent no longer protects its change.
    assert!(!exists("changes", done_fold).await);
    // One whose head is still retrying does.
    assert!(exists("changes", live_fold).await);
    // The reviewed status change and its error snapshot are pruned.
    assert!(!exists("snapshots", err_snap).await);
    assert_eq!(real.error_snapshots, 1);
}

#[tokio::test]
async fn status_change_alerts_respect_trigger_rules() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let server = FixtureServer::start().await;
    server.script("/s", [Step::html("<p>hello</p>")]);
    let w = create(
        &app,
        json!({"url": server.url("/s").as_str(), "interval_secs": 60,
               "trigger_rules": {"appears": ["sale"]}}),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(
            json!({"kind": "webhook", "url": server.url("/hook").as_str(),
                    "secret": "0123456789abcdef0123"}),
        ),
    )
    .await;
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{id}/channels"),
        Some(json!({"channel_ids": [ch.json["id"]]})),
    )
    .await;
    assert_eq!(check_once(&db.pool, id).await, Outcome::Baseline);
    server.script("/s", [Step::status(500)]);
    assert_eq!(check_once(&db.pool, id).await, Outcome::Error);
    // The status change is recorded, but `appears: sale` did not match.
    assert_eq!(count(&db.pool, "SELECT count(*) FROM changes").await, 1);
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM alert_deliveries").await,
        0
    );
}

#[tokio::test]
async fn storage_usage_and_hard_delete() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({"url": "https://a.example/", "interval_secs": 60}),
    )
    .await;
    let id: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    seed_history(&db.pool, id, 3, false).await;
    // A channel mapping and a delivery, so their cascades are tested too.
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"kind": "webhook", "url": "https://hooks.example/x",
                    "secret": "0123456789abcdef0123"})),
    )
    .await;
    let channel: Uuid = ch.json["id"].as_str().unwrap().parse().unwrap();
    sqlx::query("INSERT INTO watch_channels (watch_id, channel_id) VALUES ($1, $2)")
        .bind(id)
        .bind(channel)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO alert_deliveries (id, change_id, channel_id) \
         SELECT gen_random_uuid(), id, $2 FROM changes WHERE watch_id = $1 LIMIT 1",
    )
    .bind(id)
    .bind(channel)
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM watch_channels").await,
        1
    );
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM alert_deliveries").await,
        1
    );
    let tag = send(&app, "POST", "/api/v1/tags", Some(json!({"name": "t"}))).await;
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{id}/tags"),
        Some(json!({"tag_ids": [tag.json["id"]]})),
    )
    .await;

    let r = send(&app, "GET", &format!("/api/v1/watches/{id}/storage"), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["snapshots"], 3);
    assert_eq!(r.json["snapshot_bytes"], 12, "3 bodies of 4 bytes");
    assert_eq!(r.json["changes"], 2);
    assert_eq!(r.json["total_bytes"], 12 + 8);
    let total = send(&app, "GET", "/api/v1/storage", None).await;
    assert_eq!(total.json["total"]["snapshots"], 3);
    assert_eq!(total.json["top_watches"][0]["watch_id"], id.to_string());
    assert!(total.json["database_bytes"].as_i64().unwrap() > 0);

    let r = send(&app, "DELETE", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    for table in [
        "snapshots",
        "changes",
        "watch_tags",
        "watch_channels",
        "alert_deliveries",
    ] {
        assert_eq!(
            count(&db.pool, &format!("SELECT count(*) FROM {table}")).await,
            0,
            "{table}"
        );
    }
    let entry: Value = sqlx::query_scalar(
        "SELECT details FROM audit_entries WHERE action = 'watch.deleted' AND target_id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(entry["removed"]["snapshots"], 3);
    assert_eq!(entry["removed"]["changes"], 2);
    assert_eq!(entry["removed"]["deliveries"], 1);
    let r = send(&app, "GET", &format!("/api/v1/watches/{id}/storage"), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn export_then_import_round_trip_without_secrets() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({"kind": "webhook", "url": "https://hooks.example/x",
                    "secret": "super-secret-signing-key"})),
    )
    .await;
    let tag = send(
        &app,
        "POST",
        "/api/v1/tags",
        Some(json!({"name": "Shop", "colour": "green"})),
    )
    .await;
    let w = create(
        &app,
        json!({"url": "https://shop.example/", "name": "Shop", "interval_secs": 900,
               "include_selectors": ["#price"], "extract_mode": "text",
               "trigger_rules": {"appears": ["In stock"]},
               "request": {"headers": {"Cookie": "session=hunter2"}}}),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{id}/tags"),
        Some(json!({"tag_ids": [tag.json["id"]]})),
    )
    .await;
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{id}/channels"),
        Some(json!({"channel_ids": [ch.json["id"]]})),
    )
    .await;
    send(
        &app,
        "PUT",
        "/api/v1/settings/retention",
        Some(json!({"days": 30})),
    )
    .await;

    let r = send(&app, "GET", "/api/v1/export", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains("attachment")
    );
    // Assert by index so a failure never prints the secret value itself.
    let secrets = [
        "hunter2",
        "super-secret-signing-key",
        "secret_ciphertext",
        "request_secret",
    ];
    for (i, secret) in secrets.iter().enumerate() {
        assert!(!r.text.contains(secret), "export leaks test secret #{i}");
    }
    let doc = r.json;
    assert_eq!(doc["format"], "lookout-export");
    assert_eq!(doc["schema_version"], 1);
    assert_eq!(doc["watches"][0]["tags"], json!(["Shop"]));
    assert_eq!(
        doc["watches"][0]["channels"],
        json!(["Webhook to hooks.example"])
    );
    assert_eq!(
        doc["watches"][0]["request"]["header_names"],
        json!(["cookie"])
    );
    assert_eq!(doc["settings"]["retention"]["days"], 30);
    assert!(doc.get("history").is_none());

    // Into a fresh instance.
    let fresh = test_db!();
    let app2 = self::app(fresh.pool.clone());
    let body = serde_json::to_vec(&doc).unwrap();
    let dry = raw(
        &app2,
        "POST",
        "/api/v1/import?dry_run=true",
        "application/json",
        body.clone(),
    )
    .await;
    assert_eq!(dry.status, StatusCode::OK, "{}", dry.json);
    assert_eq!(
        count(&fresh.pool, "SELECT count(*) FROM watches").await,
        0,
        "dry run writes nothing"
    );
    let real = raw(
        &app2,
        "POST",
        "/api/v1/import",
        "application/json",
        body.clone(),
    )
    .await;
    assert_eq!(real.status, StatusCode::CREATED, "{}", real.json);
    assert_eq!(
        dry.json["summary"]["created"],
        real.json["summary"]["created"]
    );
    let watch_item = real.json["report"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "watch")
        .unwrap();
    assert_eq!(watch_item["status"], "mapped_with_changes", "{watch_item}");
    assert_eq!(
        watch_item["reasons"],
        json!(["header values are not exported; re-enter: cookie"])
    );

    let list = send(&app2, "GET", "/api/v1/watches", None).await;
    let got = &list.json["items"][0];
    for key in [
        "url",
        "name",
        "interval_secs",
        "include_selectors",
        "extract_mode",
        "trigger_rules",
    ] {
        assert_eq!(got[key], w[key], "{key}");
    }
    assert_eq!(got["tags"][0]["name"], "Shop");
    assert_eq!(got["tags"][0]["colour"], "#15803D");
    let channel: (bool, Option<Vec<u8>>) =
        sqlx::query_as("SELECT enabled, secret_ciphertext FROM alert_channels")
            .fetch_one(&fresh.pool)
            .await
            .unwrap();
    assert_eq!(
        channel,
        (false, None),
        "imported channels wait for a new secret"
    );
    assert_eq!(
        count(&fresh.pool, "SELECT count(*) FROM watch_channels").await,
        1
    );

    // Re-import under each conflict policy.
    let skip = raw(
        &app2,
        "POST",
        "/api/v1/import",
        "application/json",
        body.clone(),
    )
    .await;
    // The watch and the retention setting are kept; the existing channel
    // and tag are reused.
    assert_eq!(skip.json["summary"]["skipped"], 2, "{}", skip.json);
    assert_eq!(skip.json["summary"]["created"], 0, "{}", skip.json);
    let rename = raw(
        &app2,
        "POST",
        "/api/v1/import?conflict_policy=rename",
        "application/json",
        body.clone(),
    )
    .await;
    assert_eq!(rename.json["summary"]["created"], 1, "{}", rename.json);
    assert_eq!(count(&fresh.pool, "SELECT count(*) FROM watches").await, 2);
    assert_eq!(
        count(
            &fresh.pool,
            "SELECT count(*) FROM watches WHERE name = 'Shop (imported)'"
        )
        .await,
        1
    );
    let overwrite = raw(
        &app2,
        "POST",
        "/api/v1/import?conflict_policy=overwrite",
        "application/json",
        body,
    )
    .await;
    assert!(
        overwrite.json["summary"]["overwritten"].as_i64().unwrap() >= 1,
        "{}",
        overwrite.json
    );
    assert_eq!(count(&fresh.pool, "SELECT count(*) FROM watches").await, 2);

    // Overwriting a watch from an export keeps its stored headers, which
    // the export never contains.
    let again = raw(
        &app,
        "POST",
        "/api/v1/import?conflict_policy=overwrite",
        "application/json",
        serde_json::to_vec(&doc).unwrap(),
    )
    .await;
    // The watch and the retention setting.
    assert_eq!(again.json["summary"]["overwritten"], 2, "{}", again.json);
    let reasons = again.json["report"]["items"][3]["reasons"].to_string();
    assert!(
        reasons.contains("kept the existing watch's request headers"),
        "{reasons}"
    );
    assert!(!reasons.contains("re-enter"), "{reasons}");
    let kept = send(&app, "GET", &format!("/api/v1/watches/{id}"), None).await;
    assert_eq!(kept.json["request"]["header_names"], json!(["cookie"]));
    let sealed: Option<Vec<u8>> = sqlx::query_scalar("SELECT request_secret FROM watches")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(sealed.is_some());

    // Overwrite replaces channel mappings and applies new timing now.
    let other = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(
            json!({"kind": "webhook", "url": "https://hooks.example/other",
                    "name": "Other", "secret": "0123456789abcdef0123"}),
        ),
    )
    .await;
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{id}/channels"),
        Some(json!({"channel_ids": [other.json["id"]]})),
    )
    .await;
    sqlx::query(
        "UPDATE watches SET last_checked_at = now(), next_check_at = now() + interval '1 day'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let mut faster = doc.clone();
    faster["watches"][0]["interval_secs"] = json!(60);
    let r = raw(
        &app,
        "POST",
        "/api/v1/import?conflict_policy=overwrite",
        "application/json",
        serde_json::to_vec(&faster).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let mapped: Vec<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM watch_channels WHERE watch_id = $1::uuid")
            .bind(id)
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(mapped.len(), 1);
    assert_ne!(mapped[0].to_string(), other.json["id"].as_str().unwrap());
    let next: chrono::DateTime<chrono::Utc> =
        sqlx::query_scalar("SELECT next_check_at FROM watches WHERE id = $1::uuid")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(
        next < chrono::Utc::now() + chrono::Duration::minutes(2),
        "{next}"
    );

    // Reports are stored and downloadable.
    let jobs = send(&app2, "GET", "/api/v1/import/jobs", None).await;
    assert_eq!(jobs.json["items"].as_array().unwrap().len(), 5);
    let job_id = real.json["id"].as_str().unwrap();
    let job = send(
        &app2,
        "GET",
        &format!("/api/v1/import/jobs/{job_id}?download=true"),
        None,
    )
    .await;
    assert!(
        job.headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains(job_id)
    );
    assert_eq!(job.json["summary"], real.json["summary"]);
}

#[tokio::test]
async fn import_does_not_inherit_secrets_from_a_moved_watch() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w = create(
        &app,
        json!({"url": "https://a.example/", "interval_secs": 60}),
    )
    .await;
    let id: Uuid = w["id"].as_str().unwrap().parse().unwrap();
    // Hold the row lock, as a PATCH in progress does.
    let mut patch = db.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM watches WHERE id = $1 FOR UPDATE")
        .bind(id)
        .execute(&mut *patch)
        .await
        .unwrap();
    let doc = json!({"format": "lookout-export", "schema_version": 1,
        "watches": [{"url": "https://a.example/", "name": "A", "interval_secs": 60}]});
    let import = tokio::spawn({
        let app = app.clone();
        async move {
            raw(
                &app,
                "POST",
                "/api/v1/import?conflict_policy=overwrite",
                "application/json",
                doc.to_string().into_bytes(),
            )
            .await
        }
    });
    // Wait until the import is blocked on the row lock, then move the
    // watch to origin B with B's credentials and commit.
    for _ in 0..100 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
               AND datname = current_database()",
        )
        .fetch_one(&db.pool)
        .await
        .unwrap();
        if waiting > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let secret = lookout::request::RequestSecret {
        headers: [("authorization".to_owned(), "Bearer for-b".to_owned())].into(),
        body: None,
    };
    sqlx::query("UPDATE watches SET url = 'https://b.example/', request_secret = $2 WHERE id = $1")
        .bind(id)
        .bind(secret.seal(&support::keyring(), id))
        .execute(&mut *patch)
        .await
        .unwrap();
    patch.commit().await.unwrap();
    let r = import.await.unwrap();
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let item = &r.json["report"]["items"][0];
    assert_eq!(item["status"], "skipped", "{item}");
    assert!(
        item["reasons"].to_string().contains("URL changed"),
        "{item}"
    );
    // The watch still points at B: A never received B's credentials.
    let url: String = sqlx::query_scalar("SELECT url FROM watches WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(url, "https://b.example/");
}

#[tokio::test]
async fn report_text_is_always_storable() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let doc = json!({"format": "lookout-export", "schema_version": 1,
        "tags": [{"name": "Prod", "colour": "\u{0}"}],
        "watches": [{"url": "https://n.example/", "name": "bad\u{0}name", "interval_secs": 60},
                    {"url": "https://ok.example/", "interval_secs": 60}]});
    let r = raw(
        &app,
        "POST",
        "/api/v1/import",
        "application/json",
        doc.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.json["summary"]["created"], 2, "{}", r.json);
    let items = r.json["report"]["items"].as_array().unwrap();
    assert!(items[0]["reasons"][0].as_str().unwrap().contains("\\u{0}"));
    assert!(
        items[1]["reasons"]
            .to_string()
            .contains("control characters")
    );
}

#[tokio::test]
async fn import_rejects_bad_files_and_blocked_urls() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let r = raw(
        &app,
        "POST",
        "/api/v1/import",
        "application/json",
        b"{nope".to_vec(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r.json["error"]["code"], "invalid_import");
    let newer = json!({"format": "lookout-export", "schema_version": 2, "watches": []});
    let r = raw(
        &app,
        "POST",
        "/api/v1/import",
        "application/json",
        newer.to_string().into_bytes(),
    )
    .await;
    assert!(
        r.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("newer")
    );

    let doc = json!({"format": "lookout-export", "schema_version": 1, "watches": [
        {"url": "http://169.254.169.254/latest/meta-data", "interval_secs": 60},
        {"url": "http://localhost:9000/", "interval_secs": 60},
        {"url": "https://ok.example/", "interval_secs": 5},
        {"url": "https://ok.example/", "interval_secs": 60},
        {"url": "https://ok.example/", "interval_secs": 60}
    ]});
    let r = raw(
        &app,
        "POST",
        "/api/v1/import",
        "application/json",
        doc.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let items = r.json["report"]["items"].as_array().unwrap();
    let reasons = |i: usize| items[i]["reasons"].to_string();
    assert!(reasons(0).contains("metadata"), "{}", reasons(0));
    assert!(reasons(1).contains("local name"), "{}", reasons(1));
    assert!(reasons(2).contains("interval_secs"), "{}", reasons(2));
    assert_eq!(items[3]["action"], "create");
    assert!(reasons(4).contains("earlier entry"), "{}", reasons(4));
    assert_eq!(count(&db.pool, "SELECT count(*) FROM watches").await, 1);

    // Over the size limit.
    let small = router(
        AppState {
            pool: db.pool.clone(),
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: support::alerting(support::loopback_only()),
            ai: Default::default(),
            data: DataConfig {
                max_import_bytes: 1024,
                ..data()
            },
            auth: support::open_auth(),
        },
        Vec::new(),
    );
    let r = raw(
        &small,
        "POST",
        "/api/v1/import",
        "application/json",
        vec![b' '; 4096],
    )
    .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    // Well past the route limit too, the error is the documented JSON body.
    assert_eq!(r.json["error"]["code"], "payload_too_large", "{}", r.text);
}

#[tokio::test]
async fn changedetection_import_from_json_and_zip() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let file = json!({
        "settings": {"application": {"tags": {"t1": {"title": "Shop"}}},
                     "requests": {"time_between_check": {"hours": 1}}},
        "watching": {
            "u1": {"url": "https://shop.example/a", "title": "A", "tags": ["t1"],
                   "include_filters": ["#price"], "ignore_text": ["Updated"],
                   "trigger_text": ["/in\\s+stock/i"], "paused": true,
                   "time_between_check_use_default": true,
                   "headers": {"Authorization": "Bearer cd-token"},
                   "browser_steps": [{"operation": "Click element"}]},
            "u2": {"url": "https://shop.example/b", "processor": "restock_diff"}
        }
    });
    let bytes = serde_json::to_vec(&file).unwrap();
    let dry = raw(
        &app,
        "POST",
        "/api/v1/import/changedetection?dry_run=true",
        "application/json",
        bytes.clone(),
    )
    .await;
    assert_eq!(dry.status, StatusCode::OK, "{}", dry.json);
    assert_eq!(dry.json["summary"]["mapped_with_changes"], 1);
    assert_eq!(dry.json["summary"]["skipped"], 1);
    let items = dry.json["report"]["items"].as_array().unwrap();
    assert!(items[0]["reasons"].to_string().contains("browser steps"));
    assert!(items[1]["reasons"].to_string().contains("restock"));

    // The same file inside a backup zip.
    let zip = {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("url-watches.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
        zip.finish().unwrap().into_inner()
    };
    let r = raw(
        &app,
        "POST",
        "/api/v1/import/changedetection",
        "application/zip",
        zip,
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let w = &send(&app, "GET", "/api/v1/watches", None).await.json["items"][0];
    assert_eq!(w["name"], "A");
    assert_eq!(w["enabled"], false);
    assert_eq!(w["interval_secs"], 3600);
    assert_eq!(w["include_selectors"], json!(["#price"]));
    assert_eq!(w["trigger_rules"], json!({"regex": ["(?i)in\\s+stock"]}));
    assert_eq!(w["request"]["header_names"], json!(["authorization"]));
    assert_eq!(w["tags"][0]["name"], "Shop");

    // A hostile archive.
    let evil = {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "../../url-watches.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"{}").unwrap();
        zip.finish().unwrap().into_inner()
    };
    let r = raw(
        &app,
        "POST",
        "/api/v1/import/changedetection",
        "application/zip",
        evil,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        r.json["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unsafe path")
    );
}

#[tokio::test]
async fn bulk_add_previews_then_creates() {
    let db = test_db!();
    let app = app(db.pool.clone());
    create(
        &app,
        json!({"url": "https://exists.example/", "interval_secs": 60}),
    )
    .await;
    let body = json!({
        "format": "csv",
        "content": "url,name,tags\nhttps://a.example/,A,news\nhttps://exists.example/,Dup,\nftp://bad.example/,Bad,\n",
        "interval_secs": 1800,
        "tags": ["bulk"]
    });
    let dry = send(
        &app,
        "POST",
        "/api/v1/watches/bulk?dry_run=true",
        Some(body.clone()),
    )
    .await;
    assert_eq!(dry.status, StatusCode::OK, "{}", dry.json);
    assert_eq!(dry.json["summary"]["created"], 1);
    assert_eq!(dry.json["summary"]["skipped"], 2);
    assert_eq!(count(&db.pool, "SELECT count(*) FROM watches").await, 1);
    let real = send(&app, "POST", "/api/v1/watches/bulk", Some(body)).await;
    assert_eq!(real.status, StatusCode::CREATED);
    let r = send(&app, "GET", "/api/v1/watches", None).await;
    let a = r.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["name"] == "A")
        .unwrap()
        .clone();
    assert_eq!(a["interval_secs"], 1800);
    let tags: Vec<&str> = a["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tags, ["bulk", "news"]);

    let r = send(
        &app,
        "POST",
        "/api/v1/watches/bulk",
        Some(json!({"format": "opml", "content": "<!DOCTYPE x><opml/>"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = send(
        &app,
        "POST",
        "/api/v1/watches/bulk",
        Some(json!({"format": "yaml", "content": "x"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn export_streams_large_histories_in_pages() {
    let db = test_db!();
    let app = app(db.pool.clone());
    // Enough watches and changes to need several pages of each.
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
         SELECT '00000000-0000-0000-0000-000000000001', gen_random_uuid(), 'w' || i, 'https://e' || i || '.example/', 60 \
         FROM generate_series(1, 450) i",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let w: Uuid = sqlx::query_scalar("SELECT id FROM watches LIMIT 1")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    seed_history(&db.pool, w, 420, false).await;
    let req = Request::get("/api/v1/export?include=watches,history")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // The body arrives as many frames, not one buffer.
    let mut body = response.into_body();
    let (mut frames, mut bytes) = (0, Vec::new());
    while let Some(frame) = body.frame().await {
        let data = frame.unwrap().into_data().unwrap();
        frames += 1;
        bytes.extend_from_slice(&data);
    }
    assert!(frames > 5, "streamed in {frames} frames");
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["watches"].as_array().unwrap().len(), 450);
    assert_eq!(doc["history"].as_array().unwrap().len(), 419);
    assert!(
        !String::from_utf8_lossy(&bytes).contains("BODY"),
        "no snapshot bodies"
    );
}

#[tokio::test]
async fn export_then_import_round_trip_ten_thousand_watches() {
    let db = test_db!();
    let app = app(db.pool.clone());

    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({
            "kind": "webhook",
            "name": "Ops hook",
            "url": "https://hooks.example/ops",
            "secret": "0123456789abcdef0123"
        })),
    )
    .await;
    assert_eq!(ch.status, StatusCode::CREATED, "{}", ch.json);
    let channel_id: Uuid = ch.json["id"].as_str().unwrap().parse().unwrap();

    let tag = send(
        &app,
        "POST",
        "/api/v1/tags",
        Some(json!({"name": "Fleet", "colour": "blue"})),
    )
    .await;
    assert_eq!(tag.status, StatusCode::CREATED, "{}", tag.json);
    let tag_id: Uuid = tag.json["id"].as_str().unwrap().parse().unwrap();

    // Seed 10,000 watches with tags and channel mappings on a subset.
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
         SELECT '00000000-0000-0000-0000-000000000001', gen_random_uuid(), \
                'w' || i, 'https://w' || i || '.example/', 3600 \
         FROM generate_series(1, 10000) i",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_tags (watch_id, tag_id) \
         SELECT id, $1 FROM watches ORDER BY id LIMIT 1000",
    )
    .bind(tag_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO watch_channels (watch_id, channel_id) \
         SELECT id, $1 FROM watches ORDER BY id LIMIT 1000",
    )
    .bind(channel_id)
    .execute(&db.pool)
    .await
    .unwrap();

    // 1. Single-request export -> import round-trip of all 10,000 watches.
    let exported = send(&app, "GET", "/api/v1/export", None).await;
    assert_eq!(exported.status, StatusCode::OK);
    assert_eq!(exported.json["watches"].as_array().unwrap().len(), 10_000);

    let fresh = test_db!();
    let app2 = self::app(fresh.pool.clone());
    let imported = raw(
        &app2,
        "POST",
        "/api/v1/import",
        "application/json",
        exported.text.into_bytes(),
    )
    .await;
    assert_eq!(imported.status, StatusCode::CREATED, "{}", imported.text);
    // 10,000 watches + 1 channel + 1 tag.
    assert_eq!(imported.json["summary"]["created"], 10_002);
    assert_eq!(imported.json["summary"]["skipped"], 0);
    assert_eq!(
        count(&fresh.pool, "SELECT count(*) FROM watches").await,
        10_000
    );
    assert_eq!(
        count(&fresh.pool, "SELECT count(*) FROM watch_tags").await,
        1_000
    );
    assert_eq!(
        count(&fresh.pool, "SELECT count(*) FROM watch_channels").await,
        1_000
    );

    // 2. Chunked export (?offset=&limit=) -> sequential import into a second fresh instance.
    let fresh_chunked = test_db!();
    let app3 = self::app(fresh_chunked.pool.clone());
    let mut offset = 0usize;
    let limit = 4_000usize;
    let mut chunks = 0usize;
    loop {
        let uri = if offset == 0 {
            format!("/api/v1/export?offset={offset}&limit={limit}")
        } else {
            format!("/api/v1/export?include=watches&offset={offset}&limit={limit}")
        };
        let chunk = send(&app, "GET", &uri, None).await;
        assert_eq!(chunk.status, StatusCode::OK);
        let n = chunk.json["watches"].as_array().unwrap().len();
        let res = raw(
            &app3,
            "POST",
            "/api/v1/import",
            "application/json",
            chunk.text.into_bytes(),
        )
        .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.text);
        chunks += 1;
        offset += n;
        if n < limit {
            break;
        }
    }
    assert_eq!(chunks, 3);
    assert_eq!(
        count(&fresh_chunked.pool, "SELECT count(*) FROM watches").await,
        10_000
    );
    assert_eq!(
        count(&fresh_chunked.pool, "SELECT count(*) FROM watch_tags").await,
        1_000
    );
    assert_eq!(
        count(&fresh_chunked.pool, "SELECT count(*) FROM watch_channels").await,
        1_000
    );

    // Invalid offset/limit parameters are rejected cleanly.
    let bad = send(&app, "GET", "/api/v1/export?limit=0", None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    let bad = send(&app, "GET", "/api/v1/export?offset=-1", None).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn import_maps_existing_non_ascii_tag_under_c_locale() {
    let Some(db) = support::db::TestDb::new_c_locale().await else {
        return;
    };
    let folded: String = sqlx::query_scalar("SELECT lower('É')")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(folded, "É", "test DB must use C collation");

    let app = app(db.pool.clone());
    let created_tag = send(
        &app,
        "POST",
        "/api/v1/tags",
        Some(json!({"name": "É", "colour": "blue"})),
    )
    .await;
    assert_eq!(
        created_tag.status,
        StatusCode::CREATED,
        "{}",
        created_tag.text
    );
    let tag_id: Uuid = created_tag.json["id"].as_str().unwrap().parse().unwrap();

    // 1. New watch referencing existing non-ASCII tag `É`.
    let doc = json!({
        "format": "lookout-export",
        "schema_version": 1,
        "watches": [{
            "name": "Accent",
            "url": "https://accent.example/",
            "interval_secs": 60,
            "tags": ["É"]
        }]
    });
    let r = raw(
        &app,
        "POST",
        "/api/v1/import",
        "application/json",
        doc.to_string().into_bytes(),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let watch_id: Uuid = r.json["report"]["items"][0]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let mapped: Vec<Uuid> = sqlx::query_scalar("SELECT tag_id FROM watch_tags WHERE watch_id = $1")
        .bind(watch_id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
    assert_eq!(mapped, vec![tag_id], "new watch must map to existing tag É");

    // 2. Overwrite path referencing existing non-ASCII tag `É`.
    let ow = raw(
        &app,
        "POST",
        "/api/v1/import?conflict_policy=overwrite",
        "application/json",
        doc.to_string().into_bytes(),
    )
    .await;
    assert_eq!(ow.status, StatusCode::CREATED, "{}", ow.text);
    let mapped_after: Vec<Uuid> =
        sqlx::query_scalar("SELECT tag_id FROM watch_tags WHERE watch_id = $1")
            .bind(watch_id)
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        mapped_after,
        vec![tag_id],
        "overwritten watch must keep mapping to existing tag É"
    );
    assert_eq!(count(&db.pool, "SELECT count(*) FROM tags").await, 1);
}

#[tokio::test]
async fn import_does_not_skip_watch_deleted_mid_import_and_resolves_renamed_tags() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let w1 = create(
        &app,
        json!({"url": "https://lock-first.example/", "interval_secs": 60}),
    )
    .await;
    let w2 = create(
        &app,
        json!({"url": "https://deleted-mid.example/", "interval_secs": 60}),
    )
    .await;
    let ops = send(
        &app,
        "POST",
        "/api/v1/tags",
        Some(json!({"name": "Ops", "colour": "green"})),
    )
    .await;
    assert_eq!(ops.status, StatusCode::CREATED, "{}", ops.text);
    let w1_id: Uuid = w1["id"].as_str().unwrap().parse().unwrap();
    let w2_id: Uuid = w2["id"].as_str().unwrap().parse().unwrap();
    let ops_id: Uuid = ops.json["id"].as_str().unwrap().parse().unwrap();

    // Hold FOR UPDATE on w1 so the import blocks on w1's recheck AFTER its
    // initial bulk lookup has already cached both w1 and w2.
    let mut blocker = db.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM watches WHERE id = $1 FOR UPDATE")
        .bind(w1_id)
        .execute(&mut *blocker)
        .await
        .unwrap();

    let doc = json!({
        "format": "lookout-export",
        "schema_version": 1,
        "watches": [
            {"name": "First", "url": "https://lock-first.example/", "interval_secs": 60},
            {"name": "Recreated", "url": "https://deleted-mid.example/", "interval_secs": 60, "tags": ["Ops"]}
        ]
    });
    let import = tokio::spawn({
        let app = app.clone();
        async move {
            raw(
                &app,
                "POST",
                "/api/v1/import?conflict_policy=skip",
                "application/json",
                doc.to_string().into_bytes(),
            )
            .await
        }
    });

    for _ in 0..100 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
               AND datname = current_database()",
        )
        .fetch_one(&db.pool)
        .await
        .unwrap();
        if waiting > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // While import is mid-transaction (after bulk lookup), delete w2 and rename Ops -> Archive.
    let del = send(&app, "DELETE", &format!("/api/v1/watches/{w2_id}"), None).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    let ren = send(
        &app,
        "PATCH",
        &format!("/api/v1/tags/{ops_id}"),
        Some(json!({"name": "Archive"})),
    )
    .await;
    assert_eq!(ren.status, StatusCode::OK, "{}", ren.text);

    blocker.rollback().await.unwrap();

    let r = import.await.unwrap();
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    // w1 skipped (still exists), w2 created (was deleted mid-import).
    assert_eq!(r.json["summary"]["skipped"], 1, "{}", r.json);
    assert_eq!(r.json["summary"]["created"], 1, "{}", r.json);

    let recreated_id: Uuid =
        sqlx::query_scalar("SELECT id FROM watches WHERE url = 'https://deleted-mid.example/'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let tag_names: Vec<String> = sqlx::query_scalar(
        "SELECT t.name FROM watch_tags wt JOIN tags t ON t.id = wt.tag_id WHERE wt.watch_id = $1",
    )
    .bind(recreated_id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        tag_names,
        vec!["Ops"],
        "watch must map to a fresh 'Ops' tag, not the renamed 'Archive' tag"
    );
}

#[tokio::test]
async fn import_deduplicates_channel_ids_and_avoids_bucket_tag_deadlock() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({
            "kind": "webhook",
            "name": "DupHook",
            "url": "https://hooks.example/dup",
            "secret": "0123456789abcdef0123"
        })),
    )
    .await;
    assert_eq!(ch.status, StatusCode::CREATED, "{}", ch.text);

    // Concurrent imports with disjoint URLs in the same bucket (example.com/7 and /50)
    // and overlapping top-level & watch tags must serialize cleanly without deadlocking.
    let doc_a = json!({
        "format": "lookout-export",
        "schema_version": 1,
        "tags": [{"name": "SharedTag", "colour": "#15803D"}],
        "watches": [{
            "name": "W7",
            "url": "https://example.com/7",
            "interval_secs": 60,
            "tags": ["SharedTag"],
            "channels": ["DupHook", "DupHook", "MissingHook"]
        }]
    });
    let doc_b = json!({
        "format": "lookout-export",
        "schema_version": 1,
        "tags": [{"name": "SharedTag", "colour": "#15803D"}],
        "watches": [{
            "name": "W50",
            "url": "https://example.com/50",
            "interval_secs": 60,
            "tags": ["SharedTag"]
        }]
    });
    let (ra, rb) = tokio::join!(
        raw(
            &app,
            "POST",
            "/api/v1/import",
            "application/json",
            doc_a.to_string().into_bytes()
        ),
        raw(
            &app,
            "POST",
            "/api/v1/import",
            "application/json",
            doc_b.to_string().into_bytes()
        ),
    );
    assert_eq!(ra.status, StatusCode::CREATED, "{}", ra.text);
    assert_eq!(rb.status, StatusCode::CREATED, "{}", rb.text);
    assert_eq!(count(&db.pool, "SELECT count(*) FROM watches").await, 2);
    assert_eq!(
        count(&db.pool, "SELECT count(*) FROM watch_channels").await,
        1
    );
    assert_eq!(count(&db.pool, "SELECT count(*) FROM watch_tags").await, 2);
}
