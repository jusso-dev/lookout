//! v0.2 engine behaviour against Postgres and the fixture server:
//! conditional requests, robots.txt, host politeness, the trusted baseline,
//! status and host rules, per-host caps and graceful shutdown.

mod support;

use std::time::{Duration, Instant};

use lookout::config::{AnalysisConfig, FetchConfig, WorkerConfig, default_user_agent};
use lookout::db::{WorkspaceId, hosts, watches};
use lookout::fetch::Fetcher;
use lookout::fetch::retry::RetryPolicy;
use lookout::signals::Signal;
use lookout::worker::Worker;
use lookout::worker::check::{self, Outcome, Politeness};
use sqlx::PgPool;
use sqlx::types::Json;
use support::fixture::{FixtureServer, Step};
use support::loopback_only;
use uuid::Uuid;

fn fetcher() -> Fetcher {
    fetcher_with(loopback_only())
}

fn fetcher_with(policy: lookout::net::SsrfPolicy) -> Fetcher {
    Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        policy,
    )
    .unwrap()
    .with_retry(RetryPolicy {
        attempts: 1,
        base: Duration::from_millis(10),
        budget: Duration::from_secs(1),
    })
}

async fn insert_watch(pool: &PgPool, url: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO watches (workspace_id, id, name, url, interval_secs) VALUES ('00000000-0000-0000-0000-000000000001', $1, 'w', $2, 60)")
        .bind(id)
        .bind(url)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn check_with(pool: &PgPool, id: Uuid, politeness: &Politeness) -> Outcome {
    check_using(pool, id, politeness, &fetcher()).await
}

/// Make only watch `id` due, claim it and check it.
async fn check_using(
    pool: &PgPool,
    id: Uuid,
    politeness: &Politeness,
    fetcher: &Fetcher,
) -> Outcome {
    sqlx::query(
        "UPDATE watches SET lease_until = NULL, next_check_at = \
             CASE WHEN id = $1 THEN now() ELSE now() + interval '1 day' END",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    let claimed = watches::claim_due(pool, 1, 300).await.unwrap().remove(0);
    assert_eq!(claimed.id, id);
    check::run_with(
        pool,
        fetcher,
        &AnalysisConfig::default().into(),
        politeness,
        &claimed,
    )
    .await
    .unwrap()
}

async fn check(pool: &PgPool, id: Uuid) -> Outcome {
    check_with(pool, id, &Politeness::OFF).await
}

async fn latest_signals(pool: &PgPool, id: Uuid) -> Vec<Signal> {
    let Json(signals): Json<Vec<Signal>> = sqlx::query_scalar(
        "SELECT signals FROM changes WHERE watch_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap();
    signals
}

async fn scalar(pool: &PgPool, sql: &'static str, id: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn conditional_requests_use_stored_validators() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/page").as_str()).await;
    server.script(
        "/page",
        [Step::html("<p>v1</p>")
            .header("etag", "\"v1\"")
            .header("last-modified", "Tue, 01 Dec 2026 00:00:00 GMT")],
    );
    assert_eq!(check(&db.pool, id).await, Outcome::Baseline);
    assert!(
        server.received("/page")[0]
            .headers
            .get("if-none-match")
            .is_none()
    );

    // The server answers 304 to the conditional request: unchanged, no body.
    server.script(
        "/page",
        [Step::new(304, "text/html", "").header("etag", "\"v1\"")],
    );
    assert_eq!(check(&db.pool, id).await, Outcome::Unchanged);
    let sent = &server.received("/page")[0].headers;
    assert_eq!(sent["if-none-match"], "\"v1\"");
    assert_eq!(sent["if-modified-since"], "Tue, 01 Dec 2026 00:00:00 GMT");
    let snaps = scalar(
        &db.pool,
        "SELECT count(*) FROM snapshots WHERE watch_id = $1",
        id,
    )
    .await;
    assert_eq!(snaps, 1, "a 304 stores nothing new");

    // A 304 with a different ETag is inconsistent: fall back to a full GET.
    server.script(
        "/page",
        [
            Step::new(304, "text/html", "").header("etag", "\"other\""),
            Step::html("<p>v2</p>").header("etag", "\"v2\""),
        ],
    );
    assert_eq!(check(&db.pool, id).await, Outcome::Changed);
    let received = server.received("/page");
    assert_eq!(received.len(), 2);
    assert!(received[1].headers.get("if-none-match").is_none());
    let etag: Option<String> = sqlx::query_scalar(
        "SELECT etag FROM snapshots WHERE watch_id = $1 ORDER BY fetched_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(etag.as_deref(), Some("\"v2\""));

    // Editing the watch (say, its filters) skips validators for one full
    // fetch; after that check they are sent again.
    sqlx::query("UPDATE watches SET updated_at = now() + interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    server.script("/page", [Step::html("<p>v2</p>").header("etag", "\"v2\"")]);
    assert_eq!(check(&db.pool, id).await, Outcome::Unchanged);
    assert!(
        server.received("/page")[0]
            .headers
            .get("if-none-match")
            .is_none()
    );
    sqlx::query("UPDATE watches SET last_checked_at = updated_at WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    server.script(
        "/page",
        [Step::new(304, "text/html", "").header("etag", "\"v2\"")],
    );
    assert_eq!(check(&db.pool, id).await, Outcome::Unchanged);
    assert_eq!(
        server.received("/page")[0].headers["if-none-match"],
        "\"v2\""
    );
}

#[tokio::test]
async fn robots_txt_is_cached_and_respected_with_an_override() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script(
        "/robots.txt",
        [Step::new(
            200,
            "text/plain",
            "User-agent: *\nDisallow: /private\n",
        )],
    );
    server.script("/private/page", [Step::html("<p>secret</p>")]);
    server.script("/public", [Step::html("<p>hello</p>")]);
    let polite = Politeness {
        min_gap: Duration::ZERO,
        respect_robots: true,
    };
    let private = insert_watch(&db.pool, server.url("/private/page").as_str()).await;
    let public = insert_watch(&db.pool, server.url("/public").as_str()).await;

    assert_eq!(check_with(&db.pool, private, &polite).await, Outcome::Error);
    assert_eq!(server.hits("/private/page"), 0, "never fetched");
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, private)
        .await
        .unwrap()
        .unwrap();
    assert!(w.last_error.unwrap().contains("robots.txt"));

    assert_eq!(
        check_with(&db.pool, public, &polite).await,
        Outcome::Baseline
    );
    assert_eq!(server.hits("/robots.txt"), 1, "cached per origin");

    sqlx::query("UPDATE watches SET ignore_robots = true WHERE id = $1")
        .bind(private)
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        check_with(&db.pool, private, &polite).await,
        Outcome::Baseline
    );

    // A missing robots.txt allows everything.
    let other = FixtureServer::start().await;
    other.script("/x", [Step::html("<p>x</p>")]);
    let x = insert_watch(&db.pool, other.url("/x").as_str()).await;
    assert_eq!(check_with(&db.pool, x, &polite).await, Outcome::Baseline);
}

#[tokio::test]
async fn host_slots_are_spaced_across_workers() {
    let db = test_db!();
    // A wide gap: nothing sleeps (reserve_slot only returns the wait), and
    // it keeps a lost reservation (one gap short) far outside the drift a
    // slow runner adds between the batch's first and last statement. With
    // 100 ms gaps that drift alone failed CI.
    let gap = Duration::from_secs(10);
    // Fifty concurrent reservations (as from many workers) each take their
    // own slot: none is lost, so the next free slot ends up 50 gaps out and
    // the longest wait is about 49 gaps.
    let waits: Vec<Duration> = futures_util::future::join_all(
        (0..50).map(|_| hosts::reserve_slot(&db.pool, "https://one.example", gap)),
    )
    .await
    .into_iter()
    .map(Result::unwrap)
    .collect();
    let ahead: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM next_request_at - now())::float8 FROM hosts \
         WHERE origin = 'https://one.example'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(ahead > 495.0 && ahead <= 500.0, "next slot {ahead}s ahead");
    let longest = waits.iter().max().unwrap();
    assert!(
        *longest > Duration::from_secs(485) && *longest <= gap * 49,
        "{longest:?}"
    );
    // Another origin is independent.
    let other = hosts::reserve_slot(&db.pool, "https://two.example", gap)
        .await
        .unwrap();
    assert!(other < Duration::from_millis(20));
}

#[tokio::test]
async fn check_paces_requests_to_one_origin() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/a", [Step::html("<p>a</p>")]);
    server.script("/b", [Step::html("<p>b</p>")]);
    let a = insert_watch(&db.pool, server.url("/a").as_str()).await;
    let b = insert_watch(&db.pool, server.url("/b").as_str()).await;
    let polite = Politeness {
        min_gap: Duration::from_millis(300),
        respect_robots: false,
    };
    let started = Instant::now();
    check_with(&db.pool, a, &polite).await;
    check_with(&db.pool, b, &polite).await;
    assert!(
        started.elapsed() >= Duration::from_millis(280),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn trusted_baseline_is_compared_and_labelled() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/").as_str()).await;
    server.script("/", [Step::html("<title>Home</title><p>v1</p>")]);
    check(&db.pool, id).await;
    let trusted: Uuid = sqlx::query_scalar("SELECT id FROM snapshots WHERE watch_id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();

    // A script arrives, then the page changes again. Compared with the
    // previous fetch the script is old news; compared with the trusted
    // baseline it is still new, and that signal is labelled.
    server.script(
        "/",
        [Step::html(
            "<title>Home</title><p>v2</p><script src='https://evil.example/x.js'></script>",
        )],
    );
    check(&db.pool, id).await;
    watches::set_baseline(&db.pool, WorkspaceId::DEFAULT, id, trusted)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    server.script(
        "/",
        [Step::html(
            "<title>Home</title><p>v3</p><script src='https://evil.example/x.js'></script>",
        )],
    );
    assert_eq!(check(&db.pool, id).await, Outcome::Changed);
    let signals = latest_signals(&db.pool, id).await;
    let script = signals
        .iter()
        .find(|s| s.rule_id == "new_script_src")
        .expect("flagged against the baseline");
    assert_eq!(
        serde_json::to_value(script.compared_to).unwrap(),
        "baseline"
    );

    // The allowlist silences the host for both comparisons.
    sqlx::query("UPDATE watches SET script_allowlist = '{evil.example}' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    server.script(
        "/",
        [Step::html(
            "<title>Home</title><p>v4</p><script src='https://evil.example/x.js'></script>",
        )],
    );
    check(&db.pool, id).await;
    assert!(
        latest_signals(&db.pool, id)
            .await
            .iter()
            .all(|s| s.rule_id != "new_script_src")
    );

    // Only successful snapshots of the same watch can be trusted.
    let other = insert_watch(&db.pool, "https://other.example/").await;
    assert!(
        watches::set_baseline(&db.pool, WorkspaceId::DEFAULT, other, trusted)
            .await
            .unwrap()
            .unwrap()
            .is_err()
    );
    // Deleting the snapshot clears the baseline.
    sqlx::query("DELETE FROM changes WHERE watch_id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM snapshots WHERE id = $1")
        .bind(trusted)
        .execute(&db.pool)
        .await
        .unwrap();
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert!(w.baseline_snapshot_id.is_none());
}

#[tokio::test]
async fn status_regression_and_host_change_record_changes() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/").as_str()).await;
    server.script("/", [Step::html("<p>ok</p>")]);
    check(&db.pool, id).await;

    server.script("/", [Step::status(503)]);
    assert_eq!(check(&db.pool, id).await, Outcome::Error);
    let signals = latest_signals(&db.pool, id).await;
    assert_eq!(signals[0].rule_id, "status_regressed");
    assert!(signals[0].message.contains("200 to 503"));
    // Still failing: no second change.
    assert_eq!(check(&db.pool, id).await, Outcome::Error);
    assert_eq!(
        scalar(
            &db.pool,
            "SELECT count(*) FROM changes WHERE watch_id = $1",
            id
        )
        .await,
        1
    );

    // Recovers onto another host (127.0.0.1 then localhost, both loopback).
    let other = format!("http://localhost:{}/landing", server.addr().port());
    server.script("/", [Step::redirect(&other)]);
    server.script("/landing", [Step::html("<p>casino</p>")]);
    let policy = lookout::net::SsrfPolicy {
        allow: ["127.0.0.1/32", "::1/128", "localhost"]
            .iter()
            .map(|a| a.parse().unwrap())
            .collect(),
        allow_private: false,
    };
    let outcome = check_using(&db.pool, id, &Politeness::OFF, &fetcher_with(policy)).await;
    assert_eq!(outcome, Outcome::Changed);
    let signals = latest_signals(&db.pool, id).await;
    assert!(
        signals.iter().any(|s| s.rule_id == "final_host_changed"),
        "{signals:?}"
    );
}

/// A backlog of watches on one host never exceeds the per-host cap, while
/// the total stays within the worker's concurrency.
#[tokio::test]
async fn backlog_on_one_host_respects_the_cap() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script(
        "/slow",
        [Step::html("<p>x</p>").delay(Duration::from_millis(40))],
    );
    let url = server.url("/slow");
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
         SELECT '00000000-0000-0000-0000-000000000001', gen_random_uuid(), 'w', $1 || '?n=' || n, 3600 FROM generate_series(1, 500) n",
    )
    .bind(url.as_str())
    .execute(&db.pool)
    .await
    .unwrap();
    // `?n=` keeps the URLs distinct; the fixture ignores the query.
    let config = WorkerConfig {
        tick: Duration::from_millis(20),
        batch: 100,
        concurrency: 16,
        per_host_concurrency: 2,
        host_min_gap: Duration::ZERO,
        respect_robots: false,
        ..WorkerConfig::default()
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(
            db.pool.clone(),
            fetcher(),
            config,
            AnalysisConfig::default(),
        )
        .run(async {
            let _ = stopped.await;
        }),
    );
    let mut max_seen = 0;
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        max_seen = max_seen.max(server.max_in_flight("/slow"));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    stop.send(()).unwrap();
    worker.await.unwrap();
    assert!(
        server.hits("/slow") >= 20,
        "made progress: {}",
        server.hits("/slow")
    );
    assert_eq!(server.max_in_flight("/slow"), 2, "per-host cap");
    assert!(max_seen <= 2);
}

/// On shutdown, checks get the grace period; ones still running after it
/// are cut short and their claims released so they run again at once.
#[tokio::test]
async fn shutdown_releases_unfinished_claims() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script(
        "/hang",
        [Step::html("<p>x</p>").delay(Duration::from_secs(10))],
    );
    let id = insert_watch(&db.pool, server.url("/hang").as_str()).await;
    let slow_fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(30),
            max_body_bytes: 1024,
            max_redirects: 0,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        loopback_only(),
    )
    .unwrap();
    let config = WorkerConfig {
        tick: Duration::from_millis(20),
        shutdown_grace: Duration::from_millis(200),
        host_min_gap: Duration::ZERO,
        respect_robots: false,
        ..WorkerConfig::default()
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(
            db.pool.clone(),
            slow_fetcher,
            config,
            AnalysisConfig::default(),
        )
        .run(async {
            let _ = stopped.await;
        }),
    );
    for _ in 0..100 {
        if server.hits("/hang") > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let lease: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT lease_until FROM watches WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(lease.is_some(), "claimed");

    let started = Instant::now();
    stop.send(()).unwrap();
    worker.await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    let (lease, checked): (
        Option<chrono::DateTime<chrono::Utc>>,
        Option<chrono::DateTime<chrono::Utc>>,
    ) = sqlx::query_as("SELECT lease_until, last_checked_at FROM watches WHERE id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(lease.is_none(), "claim released");
    assert!(checked.is_none(), "the check did not finish");
    assert_eq!(
        watches::claim_due(&db.pool, 1, 60).await.unwrap().len(),
        1,
        "due again now"
    );
}
