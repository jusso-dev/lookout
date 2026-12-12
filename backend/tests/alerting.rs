//! Alerting end to end against Postgres and the fixture server acting as the
//! webhook receiver: outbox rows commit with the change, the dispatcher
//! signs, retries, gives up and survives restarts, and the channel API keeps
//! secrets write-only.

mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lookout::alert::dispatch::Dispatcher;
use lookout::alert::webhook::{DELIVERY_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, sign};
use lookout::alert::{Alerting, ChangeEvent};
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router};
use lookout::config::{AnalysisConfig, FetchConfig, default_user_agent};
use lookout::db::{WorkspaceId, channels, deliveries};
use lookout::fetch::Fetcher;
use lookout::fetch::retry::RetryPolicy;
use lookout::net::SsrfPolicy;
use lookout::worker::check::{self, Context, Outcome};
use serde_json::{Value, json};
use sqlx::PgPool;
use support::fixture::{FixtureServer, Received, Step};
use support::{alert_config, alerting, keyring, loopback_only};
use tower::ServiceExt;
use uuid::Uuid;

const SECRET: &str = "whsec_test_0123456789abcdef";

async fn insert_watch(pool: &PgPool, url: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO watches (workspace_id, id, name, url, interval_secs) VALUES ('00000000-0000-0000-0000-000000000001', $1, 'Home', $2, 60)")
        .bind(id)
        .bind(url)
        .execute(pool)
        .await
        .unwrap();
    id
}

/// A webhook channel pointing at `url`, with the test secret sealed as the
/// API would seal it.
async fn insert_channel(pool: &PgPool, url: &str, min_severity: &str, enabled: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO alert_channels (workspace_id, id, kind, name, config, secret_ciphertext, min_severity, enabled) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'webhook', 'hook', $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(json!({ "url": url }))
    .bind(keyring().seal(SECRET, id.as_bytes()))
    .bind(min_severity)
    .bind(enabled)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn map(pool: &PgPool, watch: Uuid, channel: Uuid) {
    sqlx::query("INSERT INTO watch_channels (watch_id, channel_id) VALUES ($1, $2)")
        .bind(watch)
        .bind(channel)
        .execute(pool)
        .await
        .unwrap();
}

/// Insert a change (with its two snapshots) and run the enqueue step on it,
/// as the check pipeline does.
async fn record_change(pool: &PgPool, watch: Uuid, severity: &str) -> Uuid {
    let mut tx = pool.begin().await.unwrap();
    let snap = || {
        let id = Uuid::new_v4();
        (
            id,
            sqlx::query(
                "INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, 'h', 'b')",
            )
            .bind(id)
            .bind(watch),
        )
    };
    let (from, q) = snap();
    q.execute(&mut *tx).await.unwrap();
    let (to, q) = snap();
    q.execute(&mut *tx).await.unwrap();
    let change = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, severity) \
         VALUES ($1, $2, $3, $4, '-old\n+new\n', $5)",
    )
    .bind(change)
    .bind(watch)
    .bind(from)
    .bind(to)
    .bind(severity)
    .execute(&mut *tx)
    .await
    .unwrap();
    deliveries::enqueue_for_snapshot(&mut *tx, to)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    change
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: Uuid,
    status: String,
    attempts: i32,
    last_status_code: Option<i32>,
    last_error: Option<String>,
    sent_at: Option<chrono::DateTime<chrono::Utc>>,
}

async fn rows(pool: &PgPool) -> Vec<Row> {
    sqlx::query_as(
        "SELECT id, status, attempts, last_status_code, last_error, sent_at \
         FROM alert_deliveries ORDER BY created_at, id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Make every unfinished delivery due now (skipping the backoff wait).
async fn make_due(pool: &PgPool) {
    sqlx::query(
        "UPDATE alert_deliveries SET next_attempt_at = now() WHERE status IN ('pending','failed')",
    )
    .execute(pool)
    .await
    .unwrap();
}

fn dispatcher(pool: &PgPool) -> Dispatcher {
    Dispatcher::new(pool.clone(), alerting(loopback_only()), alert_config())
}

fn verify(r: &Received) -> ChangeEvent {
    assert_eq!(r.method, "POST");
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    let ts: i64 = r.headers[TIMESTAMP_HEADER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((chrono::Utc::now().timestamp() - ts).abs() < 60);
    assert_eq!(
        r.headers[SIGNATURE_HEADER].to_str().unwrap(),
        sign(SECRET.as_bytes(), ts, &r.body)
    );
    let event: ChangeEvent = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(
        r.headers[DELIVERY_HEADER].to_str().unwrap(),
        event.delivery_id.to_string()
    );
    event
}

#[tokio::test]
async fn migration_constraints_and_cascades() {
    let db = test_db!();
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, "https://hooks.example/", "none", true).await;
    map(&db.pool, watch, channel).await;

    for bad in [
        "INSERT INTO alert_channels (workspace_id, id, kind, name) VALUES ('00000000-0000-0000-0000-000000000001', gen_random_uuid(), 'sms', 'x')",
        "INSERT INTO alert_channels (workspace_id, id, kind, name, min_severity) VALUES ('00000000-0000-0000-0000-000000000001', gen_random_uuid(), 'webhook', 'x', 'urgent')",
        "INSERT INTO alert_channels (workspace_id, id, kind, name, config) VALUES ('00000000-0000-0000-0000-000000000001', gen_random_uuid(), 'webhook', 'x', '[]')",
    ] {
        assert!(sqlx::query(bad).execute(&db.pool).await.is_err(), "{bad}");
    }
    // A mapping to a missing channel is refused.
    assert!(
        sqlx::query("INSERT INTO watch_channels VALUES ($1, gen_random_uuid())")
            .bind(watch)
            .execute(&db.pool)
            .await
            .is_err()
    );

    record_change(&db.pool, watch, "none").await;
    assert_eq!(rows(&db.pool).await.len(), 1);
    // Deleting the channel removes its mapping and unsent deliveries.
    channels::delete(&db.pool, WorkspaceId::DEFAULT, channel)
        .await
        .unwrap();
    assert!(rows(&db.pool).await.is_empty());
    let mappings: i64 = sqlx::query_scalar("SELECT count(*) FROM watch_channels")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(mappings, 0);
}

#[tokio::test]
async fn enqueue_respects_mapping_enabled_and_min_severity() {
    let db = test_db!();
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let other_watch = insert_watch(&db.pool, "https://example.org/").await;
    let all = insert_channel(&db.pool, "https://a.example/", "none", true).await;
    let high = insert_channel(&db.pool, "https://b.example/", "high", true).await;
    let off = insert_channel(&db.pool, "https://c.example/", "none", false).await;
    let unmapped = insert_channel(&db.pool, "https://d.example/", "none", true).await;
    for c in [all, high, off] {
        map(&db.pool, watch, c).await;
    }
    map(&db.pool, other_watch, unmapped).await;

    let channels_for = |change: Uuid| {
        let pool = db.pool.clone();
        async move {
            let mut ids: Vec<Uuid> =
                sqlx::query_scalar("SELECT channel_id FROM alert_deliveries WHERE change_id = $1")
                    .bind(change)
                    .fetch_all(&pool)
                    .await
                    .unwrap();
            ids.sort();
            ids
        }
    };
    let low = record_change(&db.pool, watch, "low").await;
    assert_eq!(channels_for(low).await, vec![all]);
    let critical = record_change(&db.pool, watch, "critical").await;
    let mut want = vec![all, high];
    want.sort();
    assert_eq!(channels_for(critical).await, want);
    let exact = record_change(&db.pool, watch, "high").await;
    assert_eq!(channels_for(exact).await.len(), 2);
}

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
    .with_retry(RetryPolicy {
        attempts: 1,
        base: Duration::from_millis(10),
        budget: Duration::from_secs(1),
    })
}

/// The real check pipeline writes the outbox row with the change, and only
/// for changes (not baselines or errors).
#[tokio::test]
async fn check_pipeline_enqueues_in_the_change_transaction() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let watch = insert_watch(&db.pool, server.url("/page").as_str()).await;
    let channel = insert_channel(&db.pool, "https://hooks.example/", "none", true).await;
    map(&db.pool, watch, channel).await;
    let fetcher = fetcher();
    let check = |html: &'static str| {
        let pool = db.pool.clone();
        let server = server.clone();
        let fetcher = fetcher.clone();
        async move {
            server.script("/page", [Step::html(html)]);
            sqlx::query("UPDATE watches SET next_check_at = now(), lease_until = NULL")
                .execute(&pool)
                .await
                .unwrap();
            let claimed = lookout::db::watches::claim_due(&pool, 1, 300)
                .await
                .unwrap()
                .remove(0);
            check::run(&pool, &fetcher, &Context::default(), &claimed)
                .await
                .unwrap()
        }
    };
    assert_eq!(check("<p>one</p>").await, Outcome::Baseline);
    assert!(rows(&db.pool).await.is_empty());
    assert_eq!(check("<p>two</p>").await, Outcome::Changed);
    let change_id: Uuid = sqlx::query_scalar("SELECT id FROM changes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let queued: Vec<(Uuid, Uuid, String)> =
        sqlx::query_as("SELECT change_id, channel_id, status FROM alert_deliveries")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(queued, vec![(change_id, channel, "pending".to_owned())]);
}

#[tokio::test]
async fn dispatcher_sends_a_signed_event_once() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/hook", [Step::new(204, "text/plain", "")]);
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, receiver.url("/hook").as_str(), "none", true).await;
    map(&db.pool, watch, channel).await;
    let change = record_change(&db.pool, watch, "high").await;

    let d = dispatcher(&db.pool);
    assert_eq!(d.run_once().await.unwrap(), 1);
    assert_eq!(
        d.run_once().await.unwrap(),
        0,
        "sent deliveries are not resent"
    );

    let got = receiver.received("/hook");
    assert_eq!(got.len(), 1);
    let event = verify(&got[0]);
    let row = &rows(&db.pool).await[0];
    assert_eq!(event.schema, 1);
    assert_eq!(event.delivery_id, row.id);
    assert_eq!(event.change_id, change);
    assert_eq!(event.watch_id, watch);
    assert_eq!(event.name, "Home");
    assert_eq!(event.severity.as_str(), "high");
    assert_eq!(event.diff_excerpt, "-old\n+new\n");
    assert_eq!(
        event.change_url,
        format!("https://lookout.example/changes/{change}")
    );
    assert!(!event.test);
    assert_eq!(row.status, "sent");
    assert_eq!(row.attempts, 1);
    assert_eq!(row.last_status_code, Some(204));
    assert!(row.sent_at.is_some());
}

#[tokio::test]
async fn retries_then_succeeds_keeping_the_delivery_id() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/hook", [Step::status(500), Step::status(200)]);
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, receiver.url("/hook").as_str(), "none", true).await;
    map(&db.pool, watch, channel).await;
    record_change(&db.pool, watch, "none").await;

    let d = dispatcher(&db.pool);
    d.run_once().await.unwrap();
    let row = &rows(&db.pool).await[0];
    assert_eq!(row.status, "failed");
    assert_eq!(row.last_status_code, Some(500));
    assert_eq!(row.last_error.as_deref(), Some("HTTP 500"));
    // Backoff: not due yet, roughly one minute out.
    let wait: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM next_attempt_at - now())::float8 FROM alert_deliveries",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!((50.0..=70.0).contains(&wait), "{wait}");
    assert_eq!(d.run_once().await.unwrap(), 0);

    make_due(&db.pool).await;
    d.run_once().await.unwrap();
    let row = &rows(&db.pool).await[0];
    assert_eq!((row.status.as_str(), row.attempts), ("sent", 2));
    assert!(row.last_error.is_none());
    let got = receiver.received("/hook");
    assert_eq!(got.len(), 2);
    assert_eq!(verify(&got[0]).delivery_id, verify(&got[1]).delivery_id);
}

#[tokio::test]
async fn permanent_errors_and_exhausted_retries_end_dead() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/gone", [Step::status(410)]);
    receiver.script("/down", [Step::status(503)]);
    receiver.script("/slow", [Step::status(200).delay(Duration::from_secs(2))]);
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    for path in ["/gone", "/down", "/slow"] {
        let c = insert_channel(&db.pool, receiver.url(path).as_str(), "none", true).await;
        map(&db.pool, watch, c).await;
    }
    record_change(&db.pool, watch, "none").await;
    let d = dispatcher(&db.pool);

    // max_attempts is 3 in tests.
    for _ in 0..3 {
        make_due(&db.pool).await;
        d.run_once().await.unwrap();
    }
    let by_error = |rows: &[Row], needle: &str| {
        rows.iter()
            .find(|r| r.last_error.as_deref().is_some_and(|e| e.contains(needle)))
            .map(|r| (r.status.clone(), r.attempts))
    };
    let all = rows(&db.pool).await;
    assert_eq!(by_error(&all, "HTTP 410"), Some(("dead".into(), 1)));
    assert_eq!(by_error(&all, "HTTP 503"), Some(("dead".into(), 3)));
    assert_eq!(by_error(&all, "timed out"), Some(("dead".into(), 3)));
    assert_eq!(receiver.hits("/gone"), 1);
    assert_eq!(receiver.hits("/down"), 3);
    // Nothing left to do.
    make_due(&db.pool).await;
    assert_eq!(d.run_once().await.unwrap(), 0);
}

#[tokio::test]
async fn ssrf_blocked_and_redirecting_targets_are_dead_without_retry() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/moved", [Step::redirect("/hook")]);
    receiver.script("/hook", [Step::status(200)]);
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let blocked = insert_channel(&db.pool, "http://169.254.169.254/latest", "none", true).await;
    let moved = insert_channel(&db.pool, receiver.url("/moved").as_str(), "none", true).await;
    map(&db.pool, watch, blocked).await;
    map(&db.pool, watch, moved).await;
    record_change(&db.pool, watch, "none").await;

    dispatcher(&db.pool).run_once().await.unwrap();
    let all = rows(&db.pool).await;
    assert!(
        all.iter().all(|r| r.status == "dead" && r.attempts == 1),
        "{all:?}"
    );
    let errors: Vec<String> = all.iter().filter_map(|r| r.last_error.clone()).collect();
    assert!(
        errors.iter().any(|e| e.contains("cloud metadata")),
        "{errors:?}"
    );
    assert!(errors.iter().any(|e| e.contains("redirect")), "{errors:?}");
    assert_eq!(receiver.hits("/hook"), 0, "redirect not followed");
    // Default policy (no loopback allowance) refuses the fixture server too.
    assert!(
        errors.iter().all(|e| !e.contains("127.0.0.1:")),
        "no URLs in errors"
    );
}

#[tokio::test]
async fn concurrent_dispatchers_never_claim_the_same_delivery() {
    let db = test_db!();
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, "https://hooks.example/", "none", true).await;
    map(&db.pool, watch, channel).await;
    for _ in 0..30 {
        record_change(&db.pool, watch, "none").await;
    }
    let claims = (0..6).map(|_| deliveries::claim_due(&db.pool, 10, 300, 0));
    let mut ids: Vec<Uuid> = futures_util::future::join_all(claims)
        .await
        .into_iter()
        .flat_map(|r| r.unwrap())
        .map(|c| c.id)
        .collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n, "a delivery was claimed twice");
    assert_eq!(n, 30);
}

/// A worker that claims and then dies (never records a result) loses
/// nothing: the delivery comes back once the lease runs out, and a fresh
/// dispatcher sends it.
#[tokio::test]
async fn restart_loses_no_alerts() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/hook", [Step::status(200)]);
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, receiver.url("/hook").as_str(), "none", true).await;
    map(&db.pool, watch, channel).await;
    record_change(&db.pool, watch, "none").await;
    record_change(&db.pool, watch, "none").await;

    // "Crashed" worker: claims both with a lease, then vanishes.
    let claimed = deliveries::claim_due(&db.pool, 10, 300, 0).await.unwrap();
    assert_eq!(claimed.len(), 2);
    let d = dispatcher(&db.pool);
    assert_eq!(d.run_once().await.unwrap(), 0, "leased rows are not stolen");

    // Lease runs out.
    sqlx::query("UPDATE alert_deliveries SET next_attempt_at = now() - interval '1 second'")
        .execute(&db.pool)
        .await
        .unwrap();
    // A new worker process (fresh dispatcher) picks them up.
    let restarted = dispatcher(&db.pool);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(restarted.run(async {
        let _ = stopped.await;
    }));
    for _ in 0..50 {
        if rows(&db.pool).await.iter().all(|r| r.status == "sent") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(()).unwrap();
    task.await.unwrap();
    let all = rows(&db.pool).await;
    assert!(
        all.iter().all(|r| r.status == "sent" && r.attempts == 2),
        "{all:?}"
    );
    assert_eq!(receiver.hits("/hook"), 2);
}

#[tokio::test]
async fn disabled_channel_drops_queued_deliveries() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/hook", [Step::status(200)]);
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, receiver.url("/hook").as_str(), "none", true).await;
    map(&db.pool, watch, channel).await;
    record_change(&db.pool, watch, "none").await;
    sqlx::query("UPDATE alert_channels SET enabled = false")
        .execute(&db.pool)
        .await
        .unwrap();
    dispatcher(&db.pool).run_once().await.unwrap();
    let row = &rows(&db.pool).await[0];
    assert_eq!(row.status, "dead");
    assert_eq!(row.last_error.as_deref(), Some("channel was disabled"));
    assert_eq!(receiver.hits("/hook"), 0);
}

#[tokio::test]
async fn missing_key_retries_instead_of_dying() {
    let db = test_db!();
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, "https://hooks.example/", "none", true).await;
    map(&db.pool, watch, channel).await;
    record_change(&db.pool, watch, "none").await;
    let no_key =
        Alerting::new(None, &alert_config(), loopback_only(), default_user_agent()).unwrap();
    Dispatcher::new(db.pool.clone(), no_key, alert_config())
        .run_once()
        .await
        .unwrap();
    let row = &rows(&db.pool).await[0];
    assert_eq!(row.status, "failed");
    assert_eq!(
        row.last_error.as_deref(),
        Some("LOOKOUT_SECRET_KEY is not set")
    );
}

#[tokio::test]
async fn reencrypt_moves_secrets_to_the_new_key() {
    let db = test_db!();
    let channel = insert_channel(&db.pool, "https://hooks.example/", "none", true).await;
    let new_key =
        lookout::crypto::SecretKey::from_base64("UyoERo6DyV4P2wJ/z+EfJEnLh9PEPYbIHiBOddeXqx8=")
            .unwrap();
    let rotating = lookout::crypto::Keyring {
        current: new_key.clone(),
        previous: Some(keyring().current),
    };
    // A watch with sealed request headers rotates in the same pass.
    let watch = uuid::Uuid::new_v4();
    let request = lookout::request::RequestSecret {
        headers: [("x-api-key".to_owned(), "k".to_owned())].into(),
        body: None,
    };
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs, request_secret) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'w', 'https://e.example/', 60, $2)",
    )
    .bind(watch)
    .bind(request.seal(&keyring(), watch))
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        channels::reencrypt_secrets(&db.pool, &rotating)
            .await
            .unwrap(),
        2
    );
    let sealed_watch: Vec<u8> =
        sqlx::query_scalar("SELECT request_secret FROM watches WHERE id = $1")
            .bind(watch)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        lookout::request::RequestSecret::open(
            &lookout::crypto::Keyring::new(new_key.clone()),
            &sealed_watch,
            watch
        )
        .unwrap(),
        request
    );
    let sealed: Vec<u8> =
        sqlx::query_scalar("SELECT secret_ciphertext FROM alert_channels WHERE id = $1")
            .bind(channel)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let only_new = lookout::crypto::Keyring::new(new_key);
    assert_eq!(
        only_new.open(&sealed, channel.as_bytes()).unwrap().expose(),
        SECRET
    );
    // With neither key, nothing changes and the error names the channel.
    let unrelated = lookout::crypto::Keyring::new(
        lookout::crypto::SecretKey::from_base64("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=")
            .unwrap(),
    );
    let err = channels::reencrypt_secrets(&db.pool, &unrelated)
        .await
        .unwrap_err();
    assert!(err.to_string().contains(&channel.to_string()), "{err}");
}

// ---- API ----

struct Resp {
    status: StatusCode,
    json: Value,
}

fn app(pool: PgPool, ssrf: SsrfPolicy) -> Router {
    router(
        AppState {
            pool,
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: alerting(ssrf),
            ai: Default::default(),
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
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    Resp { status, json }
}

#[tokio::test]
async fn channel_crud_never_returns_the_secret() {
    let db = test_db!();
    let app = app(db.pool.clone(), SsrfPolicy::default());
    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({
            "kind": "webhook",
            "url": "https://hooks.example.com/lookout",
            "secret": "TOP-SECRET-SIGNING-KEY",
            "min_severity": "medium"
        })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let id = r.json["id"].as_str().unwrap().to_owned();
    assert_eq!(r.json["kind"], "webhook");
    assert_eq!(r.json["name"], "Webhook to hooks.example.com");
    assert_eq!(r.json["config"]["url"], "https://hooks.example.com/lookout");
    assert_eq!(r.json["min_severity"], "medium");
    assert_eq!(r.json["enabled"], true);
    assert_eq!(r.json["secret_set"], true);
    assert!(r.json.get("secret").is_none());
    assert!(r.json.get("secret_ciphertext").is_none());

    // Stored encrypted, not in plain text.
    let stored: Vec<u8> = sqlx::query_scalar("SELECT secret_ciphertext FROM alert_channels")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(!stored.windows(10).any(|w| w == b"TOP-SECRET"));

    let list = send(&app, "GET", "/api/v1/channels", None).await;
    assert_eq!(list.json["total"], 1);
    let get = send(&app, "GET", &format!("/api/v1/channels/{id}"), None).await;
    for r in [&list.json, &get.json] {
        assert!(!r.to_string().contains("TOP-SECRET"), "{r}");
    }

    // Patch without a secret keeps it; with one replaces it.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/channels/{id}"),
        Some(json!({ "name": "Ops", "enabled": false })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(
        (r.json["name"].clone(), r.json["enabled"].clone()),
        (json!("Ops"), json!(false))
    );
    let after: Vec<u8> = sqlx::query_scalar("SELECT secret_ciphertext FROM alert_channels")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(after, stored);
    send(
        &app,
        "PATCH",
        &format!("/api/v1/channels/{id}"),
        Some(json!({ "secret": "another-secret-value-1" })),
    )
    .await;
    let replaced: Vec<u8> = sqlx::query_scalar("SELECT secret_ciphertext FROM alert_channels")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let uuid: Uuid = id.parse().unwrap();
    assert_eq!(
        keyring().open(&replaced, uuid.as_bytes()).unwrap().expose(),
        "another-secret-value-1"
    );

    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/channels/{id}"),
        Some(json!({ "kind": "email" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json["error"]["details"]["fields"]["kind"].is_string());

    let r = send(&app, "DELETE", &format!("/api/v1/channels/{id}"), None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = send(&app, "GET", &format!("/api/v1/channels/{id}"), None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json["error"]["code"], "not_found");
}

#[tokio::test]
async fn channel_validation_is_per_field() {
    let db = test_db!();
    let app = app(db.pool.clone(), SsrfPolicy::default());
    let r = send(&app, "POST", "/api/v1/channels", Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["error"]["code"], "validation_failed");
    assert_eq!(r.json["error"]["details"]["fields"]["kind"], "is required");

    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({ "kind": "webhook" })),
    )
    .await;
    let fields = &r.json["error"]["details"]["fields"];
    for f in ["url", "secret"] {
        assert_eq!(fields[f], "is required", "{f}: {}", r.json);
    }

    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({
            "kind": "webhook",
            "url": "ftp://x",
            "secret": "short-pw",
            "min_severity": "urgent",
            "enabled": "yes",
            "to": ["a@example.com"]
        })),
    )
    .await;
    let fields = &r.json["error"]["details"]["fields"];
    assert_eq!(fields["url"], "must be http or https");
    assert!(fields["secret"].as_str().unwrap().contains("between 16"));
    assert!(fields["min_severity"].is_string());
    assert!(fields["enabled"].is_string());
    assert!(
        fields["to"]
            .as_str()
            .unwrap()
            .contains("not used by webhook")
    );
    assert!(!r.json.to_string().contains("short-pw"));

    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({ "kind": "sms" })),
    )
    .await;
    assert!(
        r.json["error"]["details"]["fields"]["kind"]
            .as_str()
            .unwrap()
            .contains("webhook, slack or email")
    );
    // No SMTP server configured: email channels are refused up front.
    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({ "kind": "email", "to": ["ops@example.com"] })),
    )
    .await;
    assert!(
        r.json["error"]["details"]["fields"]["kind"]
            .as_str()
            .unwrap()
            .contains("LOOKOUT_SMTP_URL")
    );
    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({ "kind": "slack", "url": "http://hooks.example/x" })),
    )
    .await;
    assert_eq!(
        r.json["error"]["details"]["fields"]["url"],
        "must be an https URL"
    );

    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(json!({ "kind": "webhook", "unknown": 1 })),
    )
    .await;
    assert_eq!(r.json["error"]["code"], "invalid_json");
}

#[tokio::test]
async fn secret_endpoints_need_the_key() {
    let db = test_db!();
    let app = router(
        AppState {
            pool: db.pool.clone(),
            max_page_size: 200,
            previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
            alerting: Alerting::new(
                None,
                &alert_config(),
                SsrfPolicy::default(),
                default_user_agent(),
            )
            .unwrap(),
            ai: Default::default(),
            data: Default::default(),
            auth: support::open_auth(),
        },
        Vec::new(),
    );
    let r = send(
        &app,
        "POST",
        "/api/v1/channels",
        Some(
            json!({ "kind": "webhook", "url": "https://h.example/", "secret": "0123456789abcdef" }),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.json["error"]["code"], "secret_key_missing");
}

#[tokio::test]
async fn watch_channel_mapping_replace_and_validate() {
    let db = test_db!();
    let app = app(db.pool.clone(), SsrfPolicy::default());
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let a = insert_channel(&db.pool, "https://a.example/", "none", true).await;
    let b = insert_channel(&db.pool, "https://b.example/", "none", true).await;
    let uri = format!("/api/v1/watches/{watch}/channels");

    let r = send(&app, "GET", &uri, None).await;
    assert_eq!(r.json, json!({ "channel_ids": [] }));
    let r = send(&app, "PUT", &uri, Some(json!({ "channel_ids": [a, b, a] }))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let mut want = vec![a.to_string(), b.to_string()];
    want.sort();
    assert_eq!(r.json["channel_ids"], json!(want));
    let r = send(&app, "PUT", &uri, Some(json!({ "channel_ids": [b] }))).await;
    assert_eq!(r.json["channel_ids"], json!([b]));
    assert_eq!(
        send(&app, "GET", &uri, None).await.json["channel_ids"],
        json!([b])
    );

    let missing = Uuid::new_v4();
    let r = send(
        &app,
        "PUT",
        &uri,
        Some(json!({ "channel_ids": [a, missing] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(
        r.json["error"]["details"]["fields"]["channel_ids"]
            .as_str()
            .unwrap()
            .contains(&missing.to_string())
    );
    // Unchanged after a rejected replace.
    assert_eq!(
        send(&app, "GET", &uri, None).await.json["channel_ids"],
        json!([b])
    );

    let r = send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{}/channels", Uuid::new_v4()),
        Some(json!({ "channel_ids": [] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, "PUT", &uri, Some(json!({ "channel_ids": ["nope"] }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn test_endpoint_reports_remote_status() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/ok", [Step::status(200)]);
    receiver.script("/bad", [Step::status(500)]);
    let app = app(db.pool.clone(), loopback_only());
    let ok = insert_channel(&db.pool, receiver.url("/ok").as_str(), "none", false).await;
    let bad = insert_channel(&db.pool, receiver.url("/bad").as_str(), "none", true).await;
    let blocked = insert_channel(&db.pool, "http://10.1.2.3/hook", "none", true).await;

    let r = send(&app, "POST", &format!("/api/v1/channels/{ok}/test"), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["ok"], true);
    assert_eq!(r.json["status_code"], 200);
    assert!(r.json["error"].is_null());
    let got = receiver.received("/ok");
    assert_eq!(got.len(), 1);
    let event = verify(&got[0]);
    assert!(event.test);
    assert_eq!(r.json["delivery_id"], event.delivery_id.to_string());

    let r = send(&app, "POST", &format!("/api/v1/channels/{bad}/test"), None).await;
    assert_eq!(r.json["ok"], false);
    assert_eq!(r.json["status_code"], 500);
    assert_eq!(r.json["error"], "HTTP 500");

    let r = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{blocked}/test"),
        None,
    )
    .await;
    assert_eq!(r.json["ok"], false);
    assert!(r.json["status_code"].is_null());
    assert!(
        r.json["error"]
            .as_str()
            .unwrap()
            .contains("private address")
    );

    // Test sends never touch the outbox.
    assert!(rows(&db.pool).await.is_empty());
    let r = send(
        &app,
        "POST",
        &format!("/api/v1/channels/{}/test", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn change_deliveries_show_dead_attempts() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/gone", [Step::status(404)]);
    let app = app(db.pool.clone(), loopback_only());
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let channel = insert_channel(&db.pool, receiver.url("/gone").as_str(), "none", true).await;
    map(&db.pool, watch, channel).await;
    let change = record_change(&db.pool, watch, "none").await;

    let uri = format!("/api/v1/changes/{change}/deliveries");
    let r = send(&app, "GET", &uri, None).await;
    assert_eq!(r.json["items"][0]["status"], "pending");
    assert!(r.json["items"][0]["next_attempt_at"].is_string());

    dispatcher(&db.pool).run_once().await.unwrap();
    let r = send(&app, "GET", &uri, None).await;
    assert_eq!(r.status, StatusCode::OK);
    let item = &r.json["items"][0];
    assert_eq!(item["status"], "dead");
    assert_eq!(item["attempts"], 1);
    assert_eq!(item["last_status_code"], 404);
    assert_eq!(item["last_error"], "HTTP 404");
    assert_eq!(item["channel_id"], channel.to_string());
    assert_eq!(item["channel_kind"], "webhook");
    assert!(item["next_attempt_at"].is_null());
    assert!(item.get("payload").is_none());

    let r = send(
        &app,
        "GET",
        &format!("/api/v1/changes/{}/deliveries", Uuid::new_v4()),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn secrets_never_reach_the_logs() {
    let db = test_db!();
    let receiver = FixtureServer::start().await;
    receiver.script("/hook", [Step::status(500)]);
    let url = receiver.url("/hook?token=URL-TOKEN-VALUE");
    let app = app(db.pool.clone(), loopback_only());
    let watch = insert_watch(&db.pool, "https://example.com/").await;
    let handle = tokio::runtime::Handle::current();
    let (logs, ()) = tokio::task::block_in_place(|| {
        lookout::logging::capture(|| {
            handle.block_on(async {
                let r = send(
                    &app,
                    "POST",
                    "/api/v1/channels",
                    Some(json!({
                        "kind": "webhook",
                        "url": url.as_str(),
                        "secret": "LOGGED-SECRET-VALUE-XYZ"
                    })),
                )
                .await;
                assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
                let id = r.json["id"].as_str().unwrap();
                send(&app, "POST", &format!("/api/v1/channels/{id}/test"), None).await;
                map(&db.pool, watch, id.parse().unwrap()).await;
                record_change(&db.pool, watch, "none").await;
                dispatcher(&db.pool).run_once().await.unwrap();
            })
        })
    });
    assert!(logs.contains("test alert sent"), "{logs}");
    assert!(logs.contains("alert attempt finished"), "{logs}");
    assert!(logs.contains("\"outcome\":\"retry\""), "{logs}");
    for secret in [
        "LOGGED-SECRET-VALUE-XYZ",
        "URL-TOKEN-VALUE",
        "-old",
        "diff_excerpt",
    ] {
        assert!(!logs.contains(secret), "{secret} leaked: {logs}");
    }
}
