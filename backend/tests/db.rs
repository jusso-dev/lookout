//! Postgres-backed tests: migrations, constraints, scheduler and the check
//! pipeline. Skipped (with a message) when no database URL is set.

mod support;

use std::time::Duration;

use lookout::config::{AnalysisConfig, FetchConfig, default_user_agent};
use lookout::db::{self, WorkspaceId, watches};
use lookout::fetch::Fetcher;
use lookout::fetch::retry::RetryPolicy;
use lookout::net::SsrfPolicy;
use lookout::worker::check::{self, Outcome};
use sqlx::PgPool;
use support::fixture::{FixtureServer, Step};
use uuid::Uuid;

async fn insert_watch(pool: &PgPool, url: &str, interval: i32) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO watches (workspace_id, id, name, url, interval_secs) VALUES ('00000000-0000-0000-0000-000000000001', $1, 'w', $2, $3)")
        .bind(id)
        .bind(url)
        .bind(interval)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn count(pool: &PgPool, sql: &'static str, id: Uuid) -> i64 {
    sqlx::query_scalar(sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn fetcher() -> Fetcher {
    let config = FetchConfig {
        timeout: Duration::from_secs(2),
        max_body_bytes: 1024 * 1024,
        max_redirects: 5,
        attempts: 2,
        user_agent: default_user_agent(),
    };
    let policy = SsrfPolicy {
        allow: vec!["127.0.0.1/32".parse().unwrap()],
        allow_private: false,
    };
    Fetcher::new(&config, policy)
        .unwrap()
        .with_retry(RetryPolicy {
            attempts: 2,
            base: Duration::from_millis(10),
            budget: Duration::from_secs(1),
        })
}

#[tokio::test]
async fn migrations_are_idempotent() {
    let db = test_db!();
    db::migrate(&db.pool).await.unwrap();
    db::migrate(&db.pool).await.unwrap();
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables \
         WHERE table_schema = 'public' AND table_name IN \
             ('watches','snapshots','changes','alert_channels','watch_channels','alert_deliveries') \
         ORDER BY 1",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        tables,
        [
            "alert_channels",
            "alert_deliveries",
            "changes",
            "snapshots",
            "watch_channels",
            "watches"
        ]
    );
}

#[tokio::test]
async fn watches_table_enforces_interval_and_defaults() {
    let db = test_db!();
    let err = sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) VALUES ('00000000-0000-0000-0000-000000000001', $1, 'x', 'https://e.com', 59)",
    )
    .bind(Uuid::new_v4())
    .execute(&db.pool)
    .await
    .unwrap_err();
    assert!(err.to_string().contains("check constraint"), "{err}");

    let id = insert_watch(&db.pool, "https://example.com/", 60).await;
    let (enabled, failures, ignore): (bool, i32, Vec<String>) = sqlx::query_as(
        "SELECT enabled, consecutive_failures, ignore_selectors FROM watches WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(enabled);
    assert_eq!(failures, 0);
    assert!(ignore.is_empty());
}

#[tokio::test]
async fn snapshots_table_requires_hash_xor_error() {
    let db = test_db!();
    let watch = insert_watch(&db.pool, "https://example.com/", 60).await;
    let insert = |hash: Option<&'static str>,
                  body: Option<&'static str>,
                  error: Option<&'static str>| {
        sqlx::query(
            "INSERT INTO snapshots (id, watch_id, content_hash, body, error) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::new_v4())
        .bind(watch)
        .bind(hash)
        .bind(body)
        .bind(error)
        .execute(&db.pool)
    };
    insert(Some("h"), Some("b"), None).await.unwrap();
    insert(None, None, Some("timed out")).await.unwrap();
    assert!(insert(Some("h"), Some("b"), Some("e")).await.is_err());
    assert!(insert(None, None, None).await.is_err());
    assert!(insert(Some("h"), None, None).await.is_err());
}

#[tokio::test]
async fn changes_table_defaults_and_severity_check() {
    let db = test_db!();
    let watch = insert_watch(&db.pool, "https://example.com/", 60).await;
    let mut snaps = Vec::new();
    for _ in 0..2 {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, 'h', 'b')",
        )
        .bind(id)
        .bind(watch)
        .execute(&db.pool)
        .await
        .unwrap();
        snaps.push(id);
    }
    let change = Uuid::new_v4();
    sqlx::query("INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff) VALUES ($1, $2, $3, $4, 'd')")
        .bind(change)
        .bind(watch)
        .bind(snaps[0])
        .bind(snaps[1])
        .execute(&db.pool)
        .await
        .unwrap();
    let (signals, severity, reviewed): (
        serde_json::Value,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
    ) = sqlx::query_as("SELECT signals, severity, reviewed_at FROM changes WHERE id = $1")
        .bind(change)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(signals, serde_json::json!([]));
    assert_eq!(severity, "none");
    assert!(reviewed.is_none());

    let bad = sqlx::query("UPDATE changes SET severity = 'urgent' WHERE id = $1")
        .bind(change)
        .execute(&db.pool)
        .await;
    assert!(bad.is_err());

    // Deleting the watch cascades.
    sqlx::query("DELETE FROM watches WHERE id = $1")
        .bind(watch)
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        count(
            &db.pool,
            "SELECT count(*) FROM snapshots WHERE watch_id = $1",
            watch
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &db.pool,
            "SELECT count(*) FROM changes WHERE watch_id = $1",
            watch
        )
        .await,
        0
    );
}

#[tokio::test]
async fn claim_returns_due_enabled_watches_in_order() {
    let db = test_db!();
    let late = insert_watch(&db.pool, "https://a.example/", 60).await;
    let early = insert_watch(&db.pool, "https://b.example/", 60).await;
    let future = insert_watch(&db.pool, "https://c.example/", 60).await;
    let disabled = insert_watch(&db.pool, "https://d.example/", 60).await;
    sqlx::query("UPDATE watches SET next_check_at = now() - interval '1 minute' WHERE id = $1")
        .bind(late)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE watches SET next_check_at = now() - interval '1 hour' WHERE id = $1")
        .bind(early)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE watches SET next_check_at = now() + interval '1 hour' WHERE id = $1")
        .bind(future)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE watches SET enabled = false WHERE id = $1")
        .bind(disabled)
        .execute(&db.pool)
        .await
        .unwrap();

    let claimed = watches::claim_due(&db.pool, 10, 300).await.unwrap();
    let ids: Vec<Uuid> = claimed.iter().map(|c| c.id).collect();
    assert_eq!(ids, [early, late]);

    // Leased watches are not handed out again.
    assert!(
        watches::claim_due(&db.pool, 10, 300)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn claim_respects_batch_size() {
    let db = test_db!();
    for i in 0..5 {
        insert_watch(&db.pool, &format!("https://{i}.example/"), 60).await;
    }
    assert_eq!(watches::claim_due(&db.pool, 2, 300).await.unwrap().len(), 2);
    assert_eq!(
        watches::claim_due(&db.pool, 10, 300).await.unwrap().len(),
        3
    );
}

#[tokio::test]
async fn concurrent_workers_never_claim_the_same_watch() {
    let db = test_db!();
    for i in 0..60 {
        insert_watch(&db.pool, &format!("https://{i}.example/"), 60).await;
    }
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let pool = db.pool.clone();
        tasks.push(tokio::spawn(async move {
            let mut mine = Vec::new();
            loop {
                let batch = watches::claim_due(&pool, 7, 300).await.unwrap();
                if batch.is_empty() {
                    break mine;
                }
                mine.extend(batch.into_iter().map(|c| c.id));
            }
        }));
    }
    let mut all = Vec::new();
    for t in tasks {
        all.extend(t.await.unwrap());
    }
    let total = all.len();
    all.sort();
    all.dedup();
    assert_eq!(total, 60, "every watch claimed");
    assert_eq!(all.len(), 60, "no watch claimed twice");
}

#[tokio::test]
async fn crashed_worker_lease_expires_and_watch_is_reclaimed() {
    let db = test_db!();
    let id = insert_watch(&db.pool, "https://example.com/", 60).await;
    let first = watches::claim_due(&db.pool, 10, 300).await.unwrap();
    assert_eq!(first.len(), 1);
    // The worker "dies": it never calls finish. Simulate the lease running out.
    assert!(
        watches::claim_due(&db.pool, 10, 300)
            .await
            .unwrap()
            .is_empty()
    );
    sqlx::query("UPDATE watches SET lease_until = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    let again = watches::claim_due(&db.pool, 10, 300).await.unwrap();
    assert_eq!(again.iter().map(|c| c.id).collect::<Vec<_>>(), [id]);
}

#[tokio::test]
async fn next_check_is_scheduled_from_check_start() {
    let db = test_db!();
    let id = insert_watch(&db.pool, "https://example.com/", 600).await;
    let claimed = watches::claim_due(&db.pool, 1, 300)
        .await
        .unwrap()
        .remove(0);
    let started = claimed.claimed_at;
    let finished = started + chrono::Duration::seconds(45);
    watches::finish(&db.pool, id, started, finished, watches::Finish::Unchanged)
        .await
        .unwrap();
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(w.next_check_at, started + chrono::Duration::seconds(600));
    assert_eq!(w.last_checked_at, Some(finished));
}

#[tokio::test]
async fn check_pipeline_baseline_unchanged_changed_and_error() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let url = server.url("/page");
    let id = insert_watch(&db.pool, url.as_str(), 60).await;
    let fetcher = fetcher();
    let claim = || async {
        sqlx::query("UPDATE watches SET next_check_at = now(), lease_until = NULL WHERE id = $1")
            .bind(id)
            .execute(&db.pool)
            .await
            .unwrap();
        watches::claim_due(&db.pool, 1, 300)
            .await
            .unwrap()
            .remove(0)
    };
    let snapshots = || {
        count(
            &db.pool,
            "SELECT count(*) FROM snapshots WHERE watch_id = $1",
            id,
        )
    };
    let changes = || {
        count(
            &db.pool,
            "SELECT count(*) FROM changes WHERE watch_id = $1",
            id,
        )
    };

    // 1. First good fetch: baseline only.
    server.script("/page", [Step::html("<h1>Hello</h1>\n<p>one</p>")]);
    assert_eq!(
        check::run(
            &db.pool,
            &fetcher,
            &AnalysisConfig::default(),
            &claim().await
        )
        .await
        .unwrap(),
        Outcome::Baseline
    );
    assert_eq!((snapshots().await, changes().await), (1, 0));
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert!(w.last_checked_at.is_some());
    assert!(w.last_changed_at.is_none());

    // 2. Whitespace-only edit: nothing stored, last_checked_at moves.
    server.script(
        "/page",
        [Step::html("  <h1>Hello</h1>  \r\n\r\n<p>one</p>\n")],
    );
    let before = w.last_checked_at;
    assert_eq!(
        check::run(
            &db.pool,
            &fetcher,
            &AnalysisConfig::default(),
            &claim().await
        )
        .await
        .unwrap(),
        Outcome::Unchanged
    );
    assert_eq!((snapshots().await, changes().await), (1, 0));
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert!(w.last_checked_at > before);

    // 3. Error: stored as an error snapshot, baseline untouched.
    server.script("/page", [Step::status(404)]);
    assert_eq!(
        check::run(
            &db.pool,
            &fetcher,
            &AnalysisConfig::default(),
            &claim().await
        )
        .await
        .unwrap(),
        Outcome::Error
    );
    assert_eq!((snapshots().await, changes().await), (2, 0));
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(w.consecutive_failures, 1);
    assert_eq!(w.last_error.as_deref(), Some("HTTP 404"));
    let (status, hash, error): (Option<i32>, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT status_code, content_hash, error FROM snapshots WHERE watch_id = $1 \
         ORDER BY fetched_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(status, Some(404));
    assert!(hash.is_none());
    assert_eq!(error.as_deref(), Some("HTTP 404"));

    server.script("/page", [Step::status(500)]);
    check::run(
        &db.pool,
        &fetcher,
        &AnalysisConfig::default(),
        &claim().await,
    )
    .await
    .unwrap();
    assert_eq!(
        watches::get(&db.pool, WorkspaceId::DEFAULT, id)
            .await
            .unwrap()
            .unwrap()
            .consecutive_failures,
        2
    );

    // 4. Content returns unchanged after errors: compared with the last good
    //    snapshot, so no change; failures reset.
    server.script("/page", [Step::html("<h1>Hello</h1>\n<p>one</p>")]);
    assert_eq!(
        check::run(
            &db.pool,
            &fetcher,
            &AnalysisConfig::default(),
            &claim().await
        )
        .await
        .unwrap(),
        Outcome::Unchanged
    );
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(w.consecutive_failures, 0);
    assert!(w.last_error.is_none());

    // 5. Real change: snapshot plus change with a diff.
    server.script(
        "/page",
        [Step::html("<h1>Hacked by nobody</h1>\n<p>one</p>")],
    );
    assert_eq!(
        check::run(
            &db.pool,
            &fetcher,
            &AnalysisConfig::default(),
            &claim().await
        )
        .await
        .unwrap(),
        Outcome::Changed
    );
    assert_eq!((snapshots().await, changes().await), (4, 1));
    let (diff, signals, severity, added, removed): (String, serde_json::Value, String, i32, i32) =
        sqlx::query_as(
            "SELECT diff, signals, severity, added_lines, removed_lines FROM changes WHERE watch_id = $1",
        )
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(
        diff.contains("-<h1>Hello</h1>\n+<h1>Hacked by nobody</h1>\n"),
        "{diff}"
    );
    assert!(diff.starts_with("--- before "), "{diff}");
    assert_eq!(signals[0]["rule_id"], "defacement_phrase");
    assert_eq!(severity, "high");
    assert_eq!((added, removed), (1, 1));
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert!(w.last_changed_at.is_some());
    assert_eq!(w.unreviewed_count, 1);
    assert!(w.next_check_at > chrono::Utc::now());
}

#[tokio::test]
async fn ssrf_blocked_watch_is_recorded_as_error() {
    let db = test_db!();
    let id = insert_watch(&db.pool, "http://169.254.169.254/latest/meta-data/", 60).await;
    let claimed = watches::claim_due(&db.pool, 1, 300)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(
        check::run(&db.pool, &fetcher(), &AnalysisConfig::default(), &claimed)
            .await
            .unwrap(),
        Outcome::Error
    );
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert!(w.last_error.unwrap().contains("metadata"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn check_logs_do_not_contain_bodies() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/secret", [Step::html("TOP-SECRET-BODY-CONTENT")]);
    let url = server.url("/secret");
    insert_watch(&db.pool, url.as_str(), 60).await;
    let claimed = watches::claim_due(&db.pool, 1, 300)
        .await
        .unwrap()
        .remove(0);
    let fetcher = fetcher();
    // Current-thread runtime: the check's events are on this thread.
    let handle = tokio::runtime::Handle::current();
    let (logs, outcome) = tokio::task::block_in_place(|| {
        lookout::logging::capture(|| {
            handle.block_on(check::run(
                &db.pool,
                &fetcher,
                &AnalysisConfig::default(),
                &claimed,
            ))
        })
    });
    assert_eq!(outcome.unwrap(), Outcome::Baseline);
    assert!(logs.contains("check finished"), "{logs}");
    assert!(logs.contains("\"outcome\":\"baseline\""), "{logs}");
    assert!(!logs.contains("TOP-SECRET-BODY-CONTENT"), "{logs}");
}

/// Claim the only due watch and run one check with default analysis.
async fn check_once(pool: &PgPool, fetcher: &Fetcher) -> Outcome {
    sqlx::query("UPDATE watches SET next_check_at = now()")
        .execute(pool)
        .await
        .unwrap();
    let claimed = watches::claim_due(pool, 1, 300).await.unwrap().remove(0);
    check::run(pool, fetcher, &AnalysisConfig::default(), &claimed)
        .await
        .unwrap()
}

#[tokio::test]
async fn defaced_page_records_signals_and_severity() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/home").as_str(), 60).await;
    let fetcher = fetcher();

    server.script(
        "/home",
        [Step::html(
            "<title>Shire Council</title><script src='/app.js'></script><p>Bin days</p>",
        )],
    );
    assert_eq!(check_once(&db.pool, &fetcher).await, Outcome::Baseline);

    server.script(
        "/home",
        [Step::html(
            "<title>Hacked by Th3 Crew</title><script src='https://evil.example/x.js'></script>\
             <h1>Hacked by Th3 Crew</h1>",
        )],
    );
    assert_eq!(check_once(&db.pool, &fetcher).await, Outcome::Changed);
    let (signals, severity): (serde_json::Value, String) =
        sqlx::query_as("SELECT signals, severity FROM changes WHERE watch_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let rules: Vec<&str> = signals
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["rule_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        rules,
        ["title_changed", "new_script_src", "defacement_phrase"]
    );
    assert_eq!(
        signals[1]["message"],
        "New script from evil.example (https://evil.example/x.js)"
    );
    assert_eq!(severity, "critical");
}

#[tokio::test]
async fn severity_overrides_apply_per_watch() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/p").as_str(), 60).await;
    sqlx::query(
        "UPDATE watches SET severity_overrides = \
         '{\"title_changed\": \"none\", \"new_iframe\": \"critical\"}' WHERE id = $1",
    )
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();
    let fetcher = fetcher();
    server.script("/p", [Step::html("<title>A</title><p>x</p>")]);
    check_once(&db.pool, &fetcher).await;
    server.script(
        "/p",
        [Step::html(
            "<title>B</title><iframe src='https://ads.example/'></iframe><p>x</p>",
        )],
    );
    assert_eq!(check_once(&db.pool, &fetcher).await, Outcome::Changed);
    let (signals, severity): (serde_json::Value, String) =
        sqlx::query_as("SELECT signals, severity FROM changes WHERE watch_id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(signals.as_array().unwrap().len(), 1, "{signals}");
    assert_eq!(signals[0]["rule_id"], "new_iframe");
    assert_eq!(signals[0]["severity"], "critical");
    assert_eq!(severity, "critical");
}

#[tokio::test]
async fn filters_apply_before_hashing() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/news").as_str(), 60).await;
    sqlx::query(
        "UPDATE watches SET include_selectors = '{main}', exclude_selectors = '{.ad}', \
         ignore_selectors = '{time}' WHERE id = $1",
    )
    .bind(id)
    .execute(&db.pool)
    .await
    .unwrap();
    let fetcher = fetcher();
    let page = |nav: &str, ad: &str, time: &str, story: &str| {
        Step::html(&format!(
            "<nav>{nav}</nav><main><p class=ad>{ad}</p><time>{time}</time><p>{story}</p></main>"
        ))
    };

    server.script("/news", [page("Menu", "Buy", "09:00", "Story")]);
    assert_eq!(check_once(&db.pool, &fetcher).await, Outcome::Baseline);
    let body: String = sqlx::query_scalar("SELECT body FROM snapshots WHERE watch_id = $1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(body, "<main><time></time><p>Story</p></main>\n");

    // Noise outside main, in the excluded ad and in the ignored time.
    server.script("/news", [page("Menu 2", "Sale", "09:05", "Story")]);
    assert_eq!(check_once(&db.pool, &fetcher).await, Outcome::Unchanged);

    // A real edit inside the included region.
    server.script("/news", [page("Menu 2", "Sale", "09:10", "New story")]);
    assert_eq!(check_once(&db.pool, &fetcher).await, Outcome::Changed);
}

#[tokio::test]
async fn unfilterable_page_is_recorded_as_error() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let id = insert_watch(&db.pool, server.url("/deep").as_str(), 60).await;
    sqlx::query("UPDATE watches SET include_selectors = '{main}' WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    server.script("/deep", [Step::html(&"<div>".repeat(1000))]);
    assert_eq!(check_once(&db.pool, &fetcher()).await, Outcome::Error);
    let w = watches::get(&db.pool, WorkspaceId::DEFAULT, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        w.last_error.as_deref(),
        Some("could not apply filters: HTML is nested more than 512 elements deep")
    );
}
