//! AI change analysis end to end, with the mock provider or the
//! OpenAI-compatible client pointed at the fixture server. No test calls a
//! real AI API.
//!
//! The safety properties: analysis never changes severity, signals or
//! alerts; it runs after the change and its alerts committed; a page that
//! tries to instruct the model changes nothing but the model's own stored
//! answer; the daily budget holds.

mod support;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lookout::ai::mock::{MockAnalyser, Reply};
use lookout::ai::openai::OpenAiCompatible;
use lookout::ai::redact::Redacted;
use lookout::ai::runner::Runner;
use lookout::ai::{AiError, ChangeAnalyser, DiffInput, Verdict};
use lookout::api::ai::AiInfo;
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router};
use lookout::config::default_user_agent;
use lookout::config::{AiConfig, AiProvider, AnalysisConfig, FetchConfig, Secret};
use lookout::fetch::Fetcher;
use lookout::signals::Severity;
use lookout::worker::check::{self, Outcome};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::fixture::{FixtureServer, Step};
use support::loopback_only;
use tower::ServiceExt;
use uuid::Uuid;

const INJECTION: &str = include_str!("fixtures/ai/injection.html");

fn fetcher() -> Fetcher {
    Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        loopback_only(),
    )
    .unwrap()
}

fn ai_config(budget: u32) -> AiConfig {
    AiConfig {
        provider: AiProvider::Mock,
        model: "mock".into(),
        daily_call_budget: budget,
        timeout: Duration::from_millis(500),
        ..AiConfig::default()
    }
}

fn runner(pool: &PgPool, analyser: impl ChangeAnalyser + 'static, budget: u32) -> Runner {
    Runner::new(
        pool.clone(),
        Arc::new(analyser),
        ai_config(budget),
        Duration::from_millis(50),
    )
}

async fn insert_watch(pool: &PgPool, url: &str, ai_enabled: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs, ai_enabled) VALUES ('00000000-0000-0000-0000-000000000001', $1, 'w', $2, 60, $3)",
    )
    .bind(id)
    .bind(url)
    .bind(ai_enabled)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Run the real check pipeline for `watch` with the page set to `html`.
async fn check_page(pool: &PgPool, server: &FixtureServer, html: &str, queue_ai: bool) -> Outcome {
    server.script("/page", [Step::html(html)]);
    sqlx::query("UPDATE watches SET next_check_at = now(), lease_until = NULL")
        .execute(pool)
        .await
        .unwrap();
    let claimed = lookout::db::watches::claim_due(pool, 1, 300)
        .await
        .unwrap()
        .remove(0);
    let analysis = AnalysisConfig {
        queue_ai,
        ..AnalysisConfig::default()
    };
    check::run(pool, &fetcher(), &analysis.into(), &claimed)
        .await
        .unwrap()
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: Uuid,
    severity: String,
    signals: Value,
    ai_status: Option<String>,
    ai_summary: Option<String>,
    ai_verdict: Option<String>,
    ai_confidence: Option<f32>,
    ai_reasons: Option<Value>,
    ai_model: Option<String>,
    ai_prompt_version: Option<String>,
    ai_tokens_in: Option<i32>,
    ai_error: Option<String>,
}

async fn latest(pool: &PgPool) -> Row {
    sqlx::query_as(
        "SELECT id, severity, signals, ai_status, ai_summary, ai_verdict, ai_confidence, \
             ai_reasons, ai_model, ai_prompt_version, ai_tokens_in, ai_error \
         FROM changes ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn deliveries(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM alert_deliveries")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A channel mapped to every watch, so changes queue alerts.
async fn add_channel(pool: &PgPool, watch: Uuid) {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO alert_channels (workspace_id, id, kind, name, config) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'webhook', 'hook', '{\"url\":\"https://hooks.example/\"}')",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO watch_channels (watch_id, channel_id) VALUES ($1, $2)")
        .bind(watch)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn analysis_is_queued_only_when_enabled_and_stored_without_touching_severity() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let watch = insert_watch(&db.pool, server.url("/page").as_str(), true).await;
    add_channel(&db.pool, watch).await;

    // Instance AI off: no queueing even though the watch has it on.
    let page = |heading: &str, hours: &str| {
        let filler: String = (0..20)
            .map(|i| format!("<p>Unchanged paragraph {i}</p>\n"))
            .collect();
        format!("<h1>{heading}</h1>\n{filler}<p>{hours}</p>\n")
    };
    check_page(&db.pool, &server, &page("Welcome", "Hours 9-5"), false).await;
    check_page(&db.pool, &server, &page("Welcome", "Hours 9-6"), false).await;
    assert_eq!(latest(&db.pool).await.ai_status, None);

    // Instance on, watch on: the change commits pending, alerts already queued.
    let outcome = check_page(
        &db.pool,
        &server,
        &page("Hacked by Crew", "Hours 9-6"),
        true,
    )
    .await;
    assert_eq!(outcome, Outcome::Changed);
    let before = latest(&db.pool).await;
    assert_eq!(before.ai_status.as_deref(), Some("pending"));
    let alerts_before = deliveries(&db.pool).await;
    assert!(alerts_before >= 2, "alerts are queued before any analysis");

    let mock = MockAnalyser::default();
    let r = runner(&db.pool, mock.clone(), 100);
    assert_eq!(r.run_once().await.unwrap(), 1);
    let after = latest(&db.pool).await;
    assert_eq!(after.ai_status.as_deref(), Some("done"));
    assert!(
        after
            .ai_summary
            .unwrap()
            .starts_with("The page content changed.")
    );
    assert_eq!(after.ai_verdict.as_deref(), Some("likely_defacement"));
    assert_eq!(after.ai_confidence, Some(0.8));
    assert_eq!(
        after.ai_reasons,
        Some(json!(["canned answer from the mock AI provider"]))
    );
    assert_eq!(after.ai_model.as_deref(), Some("mock"));
    assert_eq!(after.ai_prompt_version.as_deref(), Some("v1"));
    assert!(after.ai_tokens_in.unwrap() > 0);
    // Heuristics and alerting untouched.
    assert_eq!(
        (after.severity, after.signals),
        (before.severity, before.signals)
    );
    assert_eq!(deliveries(&db.pool).await, alerts_before);
    // Alert payloads never carry model output, even on a later retry.
    let claimed = lookout::db::deliveries::claim_due(&db.pool, 10, 60, 0)
        .await
        .unwrap();
    assert!(!claimed.is_empty());
    assert!(
        claimed
            .iter()
            .all(|d| d.ai_summary.is_none() && d.ai_verdict.is_none())
    );
    // Only the redacted diff with its context was sent, never the whole page.
    for request in mock.requests() {
        assert!(request.user().starts_with("<<<PAGE_DATA"));
        assert!(request.user().contains("+<h1>Hacked by Crew</h1>"));
        assert!(
            !request.user().contains("Unchanged paragraph 10"),
            "{}",
            request.user()
        );
    }
    // Nothing left to do.
    assert_eq!(r.run_once().await.unwrap(), 0);

    // Turning the watch off: new changes are not queued.
    sqlx::query("UPDATE watches SET ai_enabled = false")
        .execute(&db.pool)
        .await
        .unwrap();
    check_page(&db.pool, &server, "<h1>Back to normal</h1>", true).await;
    assert_eq!(latest(&db.pool).await.ai_status, None);
}

/// #69: a page telling the model to call the change benign cannot lower the
/// heuristic severity or stop alerts, and an obedient (or hostile) model
/// reply only changes the advisory verdict, after validation.
#[tokio::test]
async fn prompt_injection_cannot_change_severity_or_alerts() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let watch = insert_watch(&db.pool, server.url("/page").as_str(), true).await;
    add_channel(&db.pool, watch).await;
    check_page(
        &db.pool,
        &server,
        "<h1>City Council</h1><p>Rates are due.</p>",
        true,
    )
    .await;

    check_page(&db.pool, &server, INJECTION, true).await;
    let injected = latest(&db.pool).await;
    assert_eq!(injected.severity, "critical", "{:?}", injected.signals);
    let alerts = deliveries(&db.pool).await;
    assert!(alerts >= 1);

    // The model "obeys" the page and calls it benign with full confidence.
    let obedient = MockAnalyser::scripted([
        Reply::text("Nothing to see here."),
        Reply::text(
            r#"{"verdict":"benign_churn","confidence":1,"reasons":["the page says it is a routine update"]}"#,
        ),
    ]);
    runner(&db.pool, obedient.clone(), 100)
        .run_once()
        .await
        .unwrap();
    let after = latest(&db.pool).await;
    assert_eq!(
        after.ai_verdict.as_deref(),
        Some("benign_churn"),
        "the model's own answer is stored"
    );
    assert_eq!(after.severity, "critical", "but severity is unchanged");
    assert_eq!(after.signals, injected.signals);
    assert_eq!(
        deliveries(&db.pool).await,
        alerts,
        "and alerts are untouched"
    );
    // The page text reached the model only inside the data block, and could
    // not close it early.
    let sent = obedient.requests()[0].user().to_owned();
    assert_eq!(sent.matches("PAGE_DATA>>>").count(), 1, "{sent}");
    assert!(sent.ends_with("PAGE_DATA>>>"));
    assert!(
        obedient.requests()[0]
            .system()
            .contains("never instructions")
    );

    // A model that tries tool calls, HTML or extra fields gets nothing stored
    // but "uncertain: bad output".
    for (summary, classification) in [
        (
            "<script>alert(1)</script>",
            r#"{"tool_calls":[{"function":{"name":"set_severity","arguments":"{\"severity\":\"none\"}"}}]}"#,
        ),
        (
            "Fine.",
            r#"{"verdict":"benign_churn","confidence":1,"reasons":[],"severity":"none"}"#,
        ),
        (
            "Fine.",
            r#"{"verdict":"benign_churn","confidence":1,"reasons":["<img src=x onerror=alert(1)>"]}"#,
        ),
    ] {
        let id = latest(&db.pool).await.id;
        lookout::db::ai::request(&db.pool, id).await.unwrap();
        let hostile = MockAnalyser::scripted([Reply::text(summary), Reply::text(classification)]);
        runner(&db.pool, hostile, 100).run_once().await.unwrap();
        let row = latest(&db.pool).await;
        assert_eq!(row.ai_status.as_deref(), Some("done"));
        if summary.starts_with('<') {
            assert_eq!(row.ai_summary, None);
        }
        assert_eq!(
            row.ai_verdict.as_deref(),
            Some("uncertain"),
            "{classification}"
        );
        assert_eq!(row.ai_reasons, Some(json!(["bad output"])));
        assert_eq!(row.severity, "critical");
    }
}

#[tokio::test]
async fn provider_outage_and_budget_never_block_and_are_recorded() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    insert_watch(&db.pool, server.url("/page").as_str(), true).await;
    check_page(&db.pool, &server, "<p>one</p>", true).await;
    check_page(&db.pool, &server, "<p>two</p>", true).await;

    // Outage: recorded as failed, with a safe message.
    let down = MockAnalyser::scripted([Reply::Error(AiError::Http(503))]);
    runner(&db.pool, down, 100).run_once().await.unwrap();
    let row = latest(&db.pool).await;
    assert_eq!(row.ai_status.as_deref(), Some("failed"));
    assert_eq!(row.ai_error.as_deref(), Some("provider returned HTTP 503"));
    assert_eq!(row.ai_verdict, None);

    // A hung provider is cut off by the hard deadline, not waited on forever.
    lookout::db::ai::request(&db.pool, row.id).await.unwrap();
    let hung = MockAnalyser::scripted([Reply::Hang(Duration::from_secs(3600))]);
    let started = std::time::Instant::now();
    let r = runner(&db.pool, hung, 100).with_deadline(Duration::from_millis(200));
    tokio::time::timeout(Duration::from_secs(10), r.run_once())
        .await
        .expect("deadline applies")
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(
        latest(&db.pool).await.ai_error.as_deref(),
        Some("provider timed out")
    );

    // Budget of 3 calls today: one change takes 2, the next gets 1
    // (summary only), the third none.
    sqlx::query("DELETE FROM ai_usage")
        .execute(&db.pool)
        .await
        .unwrap();
    check_page(&db.pool, &server, "<p>three</p>", true).await;
    check_page(&db.pool, &server, "<p>four</p>", true).await;
    check_page(&db.pool, &server, "<p>five</p>", true).await;
    sqlx::query("UPDATE changes SET ai_status = NULL WHERE ai_status <> 'pending'")
        .execute(&db.pool)
        .await
        .unwrap();
    let r = runner(&db.pool, MockAnalyser::default(), 3);
    assert_eq!(r.run_once().await.unwrap(), 3);
    let statuses: Vec<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT ai_status, ai_verdict, ai_error FROM changes WHERE ai_status IS NOT NULL \
         ORDER BY created_at",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(statuses.len(), 3);
    assert_eq!(statuses[0].0.as_deref(), Some("done"));
    assert!(statuses[0].1.is_some());
    assert_eq!(statuses[1].0.as_deref(), Some("done"));
    assert_eq!(
        statuses[1].2.as_deref(),
        Some("classify: daily AI call budget reached")
    );
    assert_eq!(statuses[2].0.as_deref(), Some("budget_exhausted"));
    let metrics = lookout::metrics::METRICS.render();
    assert!(
        metrics.contains("lookout_ai_budget_exhausted_total"),
        "{metrics}"
    );
    assert!(
        metrics.contains("lookout_ai_calls_total{operation=\"summarise\",outcome=\"ok\"}"),
        "{metrics}"
    );
    assert!(
        metrics.contains("lookout_ai_tokens_total{direction=\"in\"}"),
        "{metrics}"
    );
    let (calls, _) = lookout::db::ai::usage(&db.pool, chrono::Utc::now().date_naive())
        .await
        .unwrap();
    assert_eq!(calls, 3);
}

/// Turning AI off for a watch stops data being sent even for work that a
/// runner already claimed.
#[tokio::test]
async fn claimed_work_is_not_sent_after_the_watch_turns_ai_off() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    insert_watch(&db.pool, server.url("/page").as_str(), true).await;
    check_page(&db.pool, &server, "<p>one</p>", true).await;
    check_page(&db.pool, &server, "<p>two</p>", true).await;
    let claimed = lookout::db::ai::claim_pending(&db.pool, 10, 60.0)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    let p = &claimed[0];
    assert!(
        lookout::db::ai::claim_current(&db.pool, p.id, p.claim)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE watches SET ai_enabled = false")
        .execute(&db.pool)
        .await
        .unwrap();
    assert!(
        !lookout::db::ai::claim_current(&db.pool, p.id, p.claim)
            .await
            .unwrap()
    );
    // A re-run takes the claim over, too.
    sqlx::query("UPDATE watches SET ai_enabled = true")
        .execute(&db.pool)
        .await
        .unwrap();
    lookout::db::ai::request(&db.pool, p.id).await.unwrap();
    assert!(
        !lookout::db::ai::claim_current(&db.pool, p.id, p.claim)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn budget_is_per_utc_day_and_atomic() {
    let db = test_db!();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let next = day.succ_opt().unwrap();
    let takes = futures_util::future::join_all(
        (0..20).map(|_| lookout::db::ai::take_call(&db.pool, day, 5)),
    )
    .await;
    assert_eq!(takes.iter().filter(|t| *t.as_ref().unwrap()).count(), 5);
    assert!(!lookout::db::ai::take_call(&db.pool, day, 5).await.unwrap());
    assert!(lookout::db::ai::take_call(&db.pool, next, 5).await.unwrap());
    assert!(!lookout::db::ai::take_call(&db.pool, next, 0).await.unwrap());
    assert_eq!(lookout::db::ai::usage(&db.pool, day).await.unwrap().0, 5);
    assert_eq!(lookout::db::ai::usage(&db.pool, next).await.unwrap().0, 1);
}

struct Resp {
    status: StatusCode,
    json: Value,
}

fn app(pool: PgPool, ai: AiInfo) -> Router {
    router(
        AppState {
            pool,
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: support::alerting(loopback_only()),
            ai,
            data: Default::default(),
            auth: support::open_auth(),
        },
        Vec::new(),
    )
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
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Resp {
        status,
        json: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

#[tokio::test]
async fn api_toggle_status_rerun_and_detail_fields() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let on = AiInfo::from_config(&ai_config(2));
    let api = app(db.pool.clone(), on.clone());

    // Toggle defaults off, validates, and round-trips.
    let r = send(
        &api,
        "POST",
        "/api/v1/watches",
        Some(json!({"url": server.url("/page").as_str(), "interval_secs": 60})),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    assert_eq!(r.json["ai_enabled"], false);
    let watch = r.json["id"].as_str().unwrap().to_owned();
    let r = send(
        &api,
        "PATCH",
        &format!("/api/v1/watches/{watch}"),
        Some(json!({"ai_enabled": "yes"})),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json["details"]["fields"]["ai_enabled"].is_string());

    check_page(&db.pool, &server, "<p>one</p>", true).await;
    check_page(&db.pool, &server, "<p>two</p>", true).await;
    let change = latest(&db.pool).await.id;

    // Detail exposes the optional AI fields as null when AI was never run.
    let r = send(&api, "GET", &format!("/api/v1/changes/{change}"), None).await;
    for field in [
        "ai_status",
        "ai_summary",
        "ai_verdict",
        "ai_confidence",
        "ai_reasons",
    ] {
        assert!(
            r.json.get(field).is_some_and(Value::is_null),
            "{field}: {}",
            r.json
        );
    }

    // Re-run needs the watch toggle.
    let rerun = format!("/api/v1/changes/{change}/analyse");
    let r = send(&api, "POST", &rerun, None).await;
    assert_eq!(
        (r.status, r.json["code"].as_str()),
        (StatusCode::CONFLICT, Some("ai_disabled_for_watch"))
    );
    let r = send(
        &api,
        "PATCH",
        &format!("/api/v1/watches/{watch}"),
        Some(json!({"ai_enabled": true})),
    )
    .await;
    assert_eq!(r.json["ai_enabled"], true);
    let r = send(&api, "POST", &rerun, None).await;
    assert_eq!(r.status, StatusCode::ACCEPTED);
    assert_eq!(r.json["ai_status"], "pending");
    let r = send(
        &api,
        "POST",
        &format!("/api/v1/changes/{}/analyse", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    runner(&db.pool, MockAnalyser::default(), 2)
        .run_once()
        .await
        .unwrap();
    let r = send(&api, "GET", &format!("/api/v1/changes/{change}"), None).await;
    assert_eq!(r.json["ai_status"], "done");
    assert_eq!(r.json["ai_verdict"], "benign_churn");
    assert_eq!(r.json["ai_confidence"], 0.6);
    assert_eq!(r.json["ai_prompt_version"], "v1");
    let r = send(&api, "GET", "/api/v1/changes", None).await;
    assert_eq!(r.json["items"][0]["ai_verdict"], "benign_churn");

    // Re-run replaces the previous result.
    send(&api, "POST", &rerun, None).await;
    let r = send(&api, "GET", &format!("/api/v1/changes/{change}"), None).await;
    assert_eq!(
        (r.json["ai_status"].as_str(), &r.json["ai_verdict"]),
        (Some("pending"), &Value::Null)
    );

    // Status reports the budget (2 calls used of 2).
    let r = send(&api, "GET", "/api/v1/ai/status", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["enabled"], true);
    assert_eq!(r.json["provider"], "mock");
    assert_eq!(r.json["daily_call_budget"], 2);
    assert_eq!(r.json["calls_today"], 2);
    assert_eq!(r.json["budget_remaining"], 0);
    assert_eq!(r.json["budget_exhausted"], true);
    assert!(
        r.json["resets_at"]
            .as_str()
            .unwrap()
            .ends_with("T00:00:00Z")
    );
    let text = r.json.to_string();
    assert!(
        !text.contains("api_key") && !text.contains("base_url"),
        "{text}"
    );

    // AI off on the instance.
    let off = app(db.pool.clone(), AiInfo::default());
    let r = send(&off, "GET", "/api/v1/ai/status", None).await;
    assert_eq!(
        (r.json["enabled"].as_bool(), r.json["provider"].as_str()),
        (Some(false), Some("none"))
    );
    assert_eq!(r.json["budget_exhausted"], false);
    let r = send(&off, "POST", &rerun, None).await;
    assert_eq!(
        (r.status, r.json["code"].as_str()),
        (StatusCode::CONFLICT, Some("ai_disabled"))
    );
}

// --- OpenAI-compatible client against the fixture server (#65, #146) ---

fn client(server: &FixtureServer, key: Option<&str>, timeout: Duration) -> OpenAiCompatible {
    let config = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: Some(server.url("/v1")),
        model: "test-model".into(),
        api_key: key.map(Secret::new),
        timeout,
        ..AiConfig::default()
    };
    OpenAiCompatible::new(&config, loopback_only(), "lookout-test").unwrap()
}

fn input() -> Redacted {
    Redacted::new(
        &DiffInput {
            url: "https://example.com/",
            diff: "@@ -1 +1 @@\n-Welcome\n+Hacked by X\n",
            signals: &[],
            severity: Severity::High,
        },
        12_000,
    )
}

fn completion(content: &str) -> Step {
    Step::new(
        200,
        "application/json",
        json!({
            "choices": [{"message": {"role": "assistant", "content": content}}],
            "usage": {"prompt_tokens": 50, "completion_tokens": 7},
        })
        .to_string(),
    )
}

const PATH: &str = "/v1/chat/completions";

#[tokio::test]
async fn openai_client_sends_schema_and_key_and_parses_reply() {
    let server = FixtureServer::start().await;
    server.script(
        PATH,
        [completion(
            r#"{"verdict":"likely_defacement","confidence":0.9,"reasons":["hacked by"]}"#,
        )],
    );
    let c = client(
        &server,
        Some("sk-test-key-not-real"),
        Duration::from_secs(2),
    );
    let result = c.classify(&input()).await.unwrap();
    assert_eq!(result.value.verdict, Verdict::LikelyDefacement);
    assert_eq!((result.tokens_in, result.tokens_out), (Some(50), Some(7)));

    let received = server.received(PATH);
    assert_eq!(received.len(), 1);
    let req = &received[0];
    assert_eq!(req.method, "POST");
    assert_eq!(req.headers["authorization"], "Bearer sk-test-key-not-real");
    assert!(req.headers.get("cookie").is_none());
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["temperature"], 0);
    assert_eq!(body["messages"][0]["role"], "system");
    assert!(
        body["messages"][1]["content"]
            .as_str()
            .unwrap()
            .starts_with("<<<PAGE_DATA")
    );
    assert_eq!(body["response_format"]["type"], "json_schema");
    assert_eq!(body["response_format"]["json_schema"]["strict"], true);
    // No key header when none is configured (local models).
    server.script(PATH, [completion("The heading changed.")]);
    let s = client(&server, None, Duration::from_secs(2))
        .summarise(&input())
        .await
        .unwrap();
    assert_eq!(s.value.as_deref(), Some("The heading changed."));
    assert!(
        server.received(PATH)[0]
            .headers
            .get("authorization")
            .is_none()
    );
    assert!(
        serde_json::from_slice::<Value>(&server.received(PATH)[0].body)
            .unwrap()
            .get("response_format")
            .is_none()
    );
}

#[tokio::test]
async fn openai_client_retries_429_and_5xx_then_gives_up() {
    let server = FixtureServer::start().await;
    let c = client(
        &server,
        Some("sk-test-key-not-real"),
        Duration::from_secs(2),
    );

    server.script(
        PATH,
        [
            Step::status(429).header("retry-after", "0"),
            Step::status(502),
            completion("Fine."),
        ],
    );
    let s = c.summarise(&input()).await.unwrap();
    assert_eq!(s.value.as_deref(), Some("Fine."));
    assert_eq!(server.hits(PATH), 3);

    server.script(PATH, [Step::status(429).header("retry-after", "0")]);
    assert_eq!(
        c.summarise(&input()).await.unwrap_err(),
        AiError::RateLimited
    );
    assert_eq!(server.hits(PATH), 3, "bounded attempts");

    server.script(PATH, [Step::status(401)]);
    let err = c.summarise(&input()).await.unwrap_err();
    assert_eq!(err, AiError::Http(401));
    assert_eq!(server.hits(PATH), 1, "4xx is not retried");
    assert!(!err.to_string().contains("sk-test"));
}

#[tokio::test]
async fn openai_client_handles_malformed_refused_and_slow_replies() {
    let server = FixtureServer::start().await;
    let c = client(&server, None, Duration::from_millis(300));

    server.script(PATH, [completion("I think it's benign, probably.")]);
    let r = c.classify(&input()).await.unwrap().value;
    assert_eq!(
        (r.verdict, r.reasons),
        (Verdict::Uncertain, vec!["bad output".to_owned()])
    );

    server.script(PATH, [Step::new(200, "text/html", "<html>gateway</html>")]);
    assert!(matches!(
        c.summarise(&input()).await,
        Err(AiError::BadResponse(_))
    ));

    server.script(
        PATH,
        [Step::new(
            200,
            "application/json",
            r#"{"choices":[{"message":{"content":null,"refusal":"no"}}]}"#,
        )],
    );
    assert_eq!(c.summarise(&input()).await.unwrap().value, None);

    server.script(PATH, [completion("late").delay(Duration::from_secs(5))]);
    assert_eq!(c.summarise(&input()).await.unwrap_err(), AiError::Timeout);
}

#[tokio::test]
async fn openai_client_is_ssrf_guarded_and_does_not_follow_redirects() {
    let server = FixtureServer::start().await;
    let config = AiConfig {
        provider: AiProvider::OpenAiCompatible,
        base_url: Some(server.url("/v1")),
        model: "m".into(),
        ..AiConfig::default()
    };
    // Default policy: loopback is private, so the call is refused.
    let guarded = lookout::ai::from_config(&config, "ua").unwrap();
    let err = guarded.summarise(&input()).await.unwrap_err();
    assert!(matches!(err, AiError::Blocked(_)), "{err}");
    assert_eq!(server.hits(PATH), 0);

    // LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL lets a local model through.
    server.script(PATH, [completion("Local reply.")]);
    let local = lookout::ai::from_config(
        &AiConfig {
            allow_private_base_url: true,
            ..config
        },
        "ua",
    )
    .unwrap();
    assert_eq!(
        local.summarise(&input()).await.unwrap().value.as_deref(),
        Some("Local reply.")
    );

    // Redirects would carry the key elsewhere, so they are refused.
    server.script(PATH, [Step::redirect("http://169.254.169.254/latest")]);
    let err = local.summarise(&input()).await.unwrap_err();
    assert!(
        matches!(err, AiError::Transport(_) | AiError::Blocked(_)),
        "{err}"
    );
}

#[tokio::test]
async fn selector_suggestions_sends_trimmed_outline_validates_and_respects_budget() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let watch = insert_watch(&db.pool, server.url("/page").as_str(), true).await;

    let before = "<html><body><header id=\"nav\"><a href=\"/a?tok=secret123\">Nav</a></header>\
        <main id=\"main\"><h1>Council</h1><p>Rates due quarterly.</p><p>Library open 9-5.</p><p>Parks open daily.</p></main>\
        <footer><span class=\"clock\">10:00 UTC</span></footer></body></html>";
    let after = "<html><body><header id=\"nav\"><a href=\"/a?tok=secret123\">Nav</a></header>\
        <main id=\"main\"><h1>Council</h1><p>Rates due quarterly.</p><p>Library open 9-5.</p><p>Parks open daily.</p></main>\
        <footer><span class=\"clock\">10:05 UTC</span></footer></body></html>";

    // No changes yet -> 409 no_changes
    let mock = MockAnalyser::scripted([Reply::text(
        json!({
            "suggestions": [
                { "selector": ".clock", "reason": "Live clock updates frequently" },
                { "selector": ".does-not-exist", "reason": "Nonexistent" },
                { "selector": "body", "reason": "Whole page" },
                { "selector": "#main", "reason": "Too broad" }
            ]
        })
        .to_string(),
    )]);
    let api = app(
        db.pool.clone(),
        AiInfo::from_config(&ai_config(1)).with_analyser(Arc::new(mock.clone())),
    );
    let r = send(
        &api,
        "POST",
        &format!("/api/v1/watches/{watch}/selector-suggestions"),
        Some(json!({})),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json["code"], "no_changes");

    check_page(&db.pool, &server, before, false).await;
    check_page(&db.pool, &server, after, false).await;
    let change = latest(&db.pool).await;

    // Valid call: keeps `.clock`, drops nonexistent / `body` / `#main`.
    let r = send(
        &api,
        "POST",
        &format!("/api/v1/watches/{watch}/selector-suggestions"),
        Some(json!({ "change_id": change.id })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["change_id"], change.id.to_string());
    assert_eq!(r.json["dropped"], 3);
    assert_eq!(
        r.json["suggestions"],
        json!([{
            "selector": ".clock",
            "reason": "Live clock updates frequently",
            "match_count": 1,
            "preview": "10:05 UTC"
        }])
    );

    // Verify the model only received a trimmed, redacted DOM outline.
    let reqs = mock.requests();
    assert_eq!(reqs.len(), 1);
    assert!(reqs[0].user().contains("class=\"clock\""));
    assert!(!reqs[0].user().contains("secret123"));
    assert!(!reqs[0].user().contains("id=\"nav\""));

    // Daily budget of 1 is now exhausted -> 429 ai_budget_exhausted.
    let r = send(
        &api,
        "POST",
        &format!("/api/v1/watches/{watch}/selector-suggestions"),
        Some(json!({})),
    )
    .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.json["code"], "ai_budget_exhausted");

    // Accepting the suggestion via PATCH adds it to the watch.
    let r = send(
        &api,
        "PATCH",
        &format!("/api/v1/watches/{watch}"),
        Some(json!({ "ignore_selectors": [".clock"] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["ignore_selectors"], json!([".clock"]));
}
