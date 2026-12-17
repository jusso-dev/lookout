//! The worker loop end to end: create a watch, change the fixture, see a
//! change appear within a couple of ticks.

mod support;

use std::time::Duration;

use lookout::config::{FetchConfig, WorkerConfig, default_user_agent};
use lookout::db::watches;
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use lookout::worker::Worker;
use lookout::worker::check::{self, Context, Outcome};
use support::fixture::{FixtureServer, Step};
use uuid::Uuid;

#[tokio::test]
async fn worker_detects_a_change_within_two_ticks() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/site", [Step::html("<h1>Welcome</h1>")]);
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO watches (workspace_id, id, name, url, interval_secs) VALUES ('00000000-0000-0000-0000-000000000001', $1, 'site', $2, 60)")
        .bind(id)
        .bind(server.url("/site").as_str())
        .execute(&db.pool)
        .await
        .unwrap();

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
    let config = WorkerConfig {
        tick: Duration::from_millis(100),
        batch: 10,
        concurrency: 4,
        per_host_concurrency: 2,
        lease: Duration::from_secs(60),
        respect_robots: false,
        host_min_gap: Duration::ZERO,
        ..WorkerConfig::default()
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(db.pool.clone(), fetcher, config, Context::default()).run(async {
            let _ = stopped.await;
        }),
    );

    let count = |sql: &'static str| {
        let pool = db.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let wait_for = |sql: &'static str, want: i64| async move {
        for _ in 0..50 {
            if count(sql).await == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {sql} = {want}");
    };

    wait_for("SELECT count(*) FROM snapshots WHERE watch_id = $1", 1).await;

    // Change the page and make the watch due again (what "check now" does).
    server.script("/site", [Step::html("<h1>Hacked</h1>")]);
    sqlx::query("UPDATE watches SET next_check_at = now() WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    wait_for("SELECT count(*) FROM changes WHERE watch_id = $1", 1).await;

    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .expect("worker stops on shutdown")
        .unwrap();
    let lease: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT lease_until FROM watches WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(lease.is_none(), "lease released after the check");
}

#[tokio::test]
async fn slow_fetch_renews_lease_and_prevents_duplicate_checks() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/slow", [Step::html("<h1>Baseline</h1>")]);
    let watch_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'slow', $2, 3600)",
    )
    .bind(watch_id)
    .bind(server.url("/slow").as_str())
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO alert_channels (workspace_id, id, kind, name, config, min_severity, enabled) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'webhook', 'hook', \
                 '{\"url\":\"https://hooks.example/x\"}', 'none', true)",
    )
    .bind(channel_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO watch_channels (watch_id, channel_id) VALUES ($1, $2)")
        .bind(watch_id)
        .bind(channel_id)
        .execute(&db.pool)
        .await
        .unwrap();

    let make_fetcher = || {
        Fetcher::new(
            &FetchConfig {
                timeout: Duration::from_secs(5),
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
        .unwrap()
    };

    // Establish the baseline snapshot first.
    let baseline_claim = watches::claim_due(&db.pool, 1, 60).await.unwrap().remove(0);
    assert_eq!(
        check::run(
            &db.pool,
            &make_fetcher(),
            &Context::default(),
            &baseline_claim
        )
        .await
        .unwrap(),
        Outcome::Baseline
    );

    // Script a slow changed response that outlasts a short worker lease (1.2s vs 400ms),
    // then make the watch due and run two concurrent workers against the same DB.
    server.script(
        "/slow",
        [Step::html("<h1>Changed after slow fetch</h1>").delay(Duration::from_millis(1200))],
    );
    sqlx::query("UPDATE watches SET next_check_at = now() WHERE id = $1")
        .bind(watch_id)
        .execute(&db.pool)
        .await
        .unwrap();

    let config = WorkerConfig {
        tick: Duration::from_millis(50),
        batch: 10,
        concurrency: 4,
        per_host_concurrency: 2,
        lease: Duration::from_millis(400),
        respect_robots: false,
        host_min_gap: Duration::ZERO,
        ..WorkerConfig::default()
    };
    let (stop1, stopped1) = tokio::sync::oneshot::channel::<()>();
    let (stop2, stopped2) = tokio::sync::oneshot::channel::<()>();
    let w1 = tokio::spawn(
        Worker::new(
            db.pool.clone(),
            make_fetcher(),
            config.clone(),
            Context::default(),
        )
        .run(async {
            let _ = stopped1.await;
        }),
    );
    let w2 = tokio::spawn(
        Worker::new(db.pool.clone(), make_fetcher(), config, Context::default()).run(async {
            let _ = stopped2.await;
        }),
    );

    let mut recorded = false;
    for _ in 0..80 {
        let changes: i64 = sqlx::query_scalar("SELECT count(*) FROM changes WHERE watch_id = $1")
            .bind(watch_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
        if changes > 0 {
            recorded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        recorded,
        "timed out waiting for slow check to record change"
    );

    // Let a few more ticks pass to ensure no second worker starts another check.
    tokio::time::sleep(Duration::from_millis(250)).await;
    stop1.send(()).unwrap();
    stop2.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), w1)
        .await
        .expect("worker 1 stops")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), w2)
        .await
        .expect("worker 2 stops")
        .unwrap();

    assert_eq!(
        server.hits("/slow"),
        1,
        "heartbeat kept lease alive so only one worker fetched"
    );
    assert_eq!(server.max_in_flight("/slow"), 1);
    let snapshots: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE watch_id = $1")
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let changes: i64 = sqlx::query_scalar("SELECT count(*) FROM changes WHERE watch_id = $1")
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let deliveries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
         WHERE c.watch_id = $1",
    )
    .bind(watch_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(snapshots, 2, "baseline + one new snapshot");
    assert_eq!(changes, 1, "exactly one change recorded");
    assert_eq!(deliveries, 1, "exactly one alert delivery recorded");
}

#[tokio::test]
async fn stale_claim_refuses_write_back_without_duplicates() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script(
        "/steal",
        [Step::html("<main>Baseline</main>").header("etag", "\"v1\"")],
    );
    let watch_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs, include_selectors) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'steal', $2, 3600, '{main}')",
    )
    .bind(watch_id)
    .bind(server.url("/steal").as_str())
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO alert_channels (workspace_id, id, kind, name, config, min_severity, enabled) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'webhook', 'hook', \
                 '{\"url\":\"https://hooks.example/x\"}', 'none', true)",
    )
    .bind(channel_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO watch_channels (watch_id, channel_id) VALUES ($1, $2)")
        .bind(watch_id)
        .bind(channel_id)
        .execute(&db.pool)
        .await
        .unwrap();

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

    // Baseline check.
    let baseline = watches::claim_due(&db.pool, 1, 60).await.unwrap().remove(0);
    assert_eq!(
        check::run(&db.pool, &fetcher, &Context::default(), &baseline)
            .await
            .unwrap(),
        Outcome::Baseline
    );

    // Worker A claims the watch.
    sqlx::query("UPDATE watches SET next_check_at = now() WHERE id = $1")
        .bind(watch_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let stale_claim = watches::claim_due(&db.pool, 1, 60).await.unwrap().remove(0);

    // Simulate Worker A's lease expiring and Worker B stealing the claim.
    sqlx::query("UPDATE watches SET lease_until = now() - interval '1 second' WHERE id = $1")
        .bind(watch_id)
        .execute(&db.pool)
        .await
        .unwrap();
    let winner_claim = watches::claim_due(&db.pool, 1, 60).await.unwrap().remove(0);
    assert_ne!(stale_claim.lease_token, winner_claim.lease_token);

    // Renewal with the stale token must fail and not extend Worker B's lease.
    assert!(
        !watches::renew_lease(
            &db.pool,
            watch_id,
            stale_claim.lease_token,
            Duration::from_secs(60)
        )
        .await
        .unwrap()
    );

    // Worker A tries to write back an unchanged/empty-selector response while Worker B holds the claim.
    server.script(
        "/steal",
        [Step::html("<div>no main here</div>").header("etag", "\"stale-etag\"")],
    );
    assert_eq!(
        check::run(&db.pool, &fetcher, &Context::default(), &stale_claim)
            .await
            .unwrap(),
        Outcome::LeaseLost
    );

    // Worker B still holds its lease and nothing was mutated by Worker A.
    let (active_token, empty_checks): (Option<Uuid>, i32) =
        sqlx::query_as("SELECT lease_token, include_empty_checks FROM watches WHERE id = $1")
            .bind(watch_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(active_token, Some(winner_claim.lease_token));
    assert_eq!(empty_checks, 0);
    let baseline_etag: Option<String> = sqlx::query_scalar(
        "SELECT etag FROM snapshots WHERE watch_id = $1 ORDER BY fetched_at DESC LIMIT 1",
    )
    .bind(watch_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(baseline_etag.as_deref(), Some("\"v1\""));

    // Worker B finishes with the real changed page.
    server.script(
        "/steal",
        [Step::html("<main>Changed by winner</main>").header("etag", "\"v2\"")],
    );
    assert_eq!(
        check::run(&db.pool, &fetcher, &Context::default(), &winner_claim)
            .await
            .unwrap(),
        Outcome::Changed
    );
    let (winner_next_check, winner_empty): (chrono::DateTime<chrono::Utc>, i32) =
        sqlx::query_as("SELECT next_check_at, include_empty_checks FROM watches WHERE id = $1")
            .bind(watch_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // Even after Worker B has committed and released its lease, Worker A's stale claim
    // must still be rejected on both page and error write-backs.
    server.script(
        "/steal",
        [Step::html("<div>stale duplicate</div>").header("etag", "\"v-stale\"")],
    );
    assert_eq!(
        check::run(&db.pool, &fetcher, &Context::default(), &stale_claim)
            .await
            .unwrap(),
        Outcome::LeaseLost
    );
    server.script("/steal", [Step::status(500)]);
    assert_eq!(
        check::run(&db.pool, &fetcher, &Context::default(), &stale_claim)
            .await
            .unwrap(),
        Outcome::LeaseLost
    );

    let (after_next_check, after_empty, after_error): (
        chrono::DateTime<chrono::Utc>,
        i32,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT next_check_at, include_empty_checks, last_error FROM watches WHERE id = $1",
    )
    .bind(watch_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(after_next_check, winner_next_check);
    assert_eq!(after_empty, winner_empty);
    assert!(after_error.is_none());

    let snapshots: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE watch_id = $1")
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let changes: i64 = sqlx::query_scalar("SELECT count(*) FROM changes WHERE watch_id = $1")
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let deliveries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
         WHERE c.watch_id = $1",
    )
    .bind(watch_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let latest_etag: Option<String> = sqlx::query_scalar(
        "SELECT etag FROM snapshots WHERE watch_id = $1 ORDER BY fetched_at DESC LIMIT 1",
    )
    .bind(watch_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(snapshots, 2);
    assert_eq!(changes, 1);
    assert_eq!(deliveries, 1);
    assert_eq!(latest_etag.as_deref(), Some("\"v2\""));
}

#[tokio::test]
async fn host_permit_wait_does_not_consume_check_deadline_and_renews_lease() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let mut watch_ids = Vec::new();
    for i in 0..4 {
        let path = format!("/queued-{i}");
        server.script(
            &path,
            [Step::html(&format!("<p>page {i}</p>")).delay(Duration::from_millis(250))],
        );
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
             VALUES ('00000000-0000-0000-0000-000000000001', $1, $2, $3, 3600)",
        )
        .bind(id)
        .bind(format!("queued-{i}"))
        .bind(server.url(&path).as_str())
        .execute(&db.pool)
        .await
        .unwrap();
        watch_ids.push((id, path));
    }

    let make_fetcher = || {
        Fetcher::new(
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
        .unwrap()
    };

    // Four 250 ms checks share one host permit (per_host_concurrency = 1).
    // The 4th check waits ~750 ms for the permit and finishes at ~1000 ms —
    // well past both the 400 ms lease and the 550 ms active execution deadline.
    let config = WorkerConfig {
        tick: Duration::from_millis(50),
        batch: 10,
        concurrency: 4,
        per_host_concurrency: 1,
        lease: Duration::from_millis(400),
        respect_robots: false,
        host_min_gap: Duration::ZERO,
        ..WorkerConfig::default()
    };
    let (stop1, stopped1) = tokio::sync::oneshot::channel::<()>();
    let w1 = tokio::spawn(
        Worker::new(
            db.pool.clone(),
            make_fetcher(),
            config.clone(),
            Context::default(),
        )
        .with_deadline(Duration::from_millis(550))
        .run(async {
            let _ = stopped1.await;
        }),
    );

    // Wait until Worker 1 has claimed all 4 watches, then start Worker 2 to
    // verify leases stay renewed while watches wait for the host permit.
    for _ in 0..40 {
        let claimed: i64 =
            sqlx::query_scalar("SELECT count(*) FROM watches WHERE lease_until IS NOT NULL")
                .fetch_one(&db.pool)
                .await
                .unwrap();
        if claimed == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let (stop2, stopped2) = tokio::sync::oneshot::channel::<()>();
    let w2 = tokio::spawn(
        Worker::new(db.pool.clone(), make_fetcher(), config, Context::default())
            .with_deadline(Duration::from_millis(550))
            .run(async {
                let _ = stopped2.await;
            }),
    );

    let mut done = false;
    for _ in 0..80 {
        let snaps: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE error IS NULL")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        if snaps == 4 {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        done,
        "all 4 watches queued on one host permit should finish"
    );

    stop1.send(()).unwrap();
    stop2.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), w1)
        .await
        .expect("worker 1 stops")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), w2)
        .await
        .expect("worker 2 stops")
        .unwrap();

    for (_, path) in &watch_ids {
        assert_eq!(
            server.hits(path),
            1,
            "{path} should be fetched exactly once (no timeout or lease steal)"
        );
    }
}

#[tokio::test]
async fn queued_host_pacing_wait_extends_check_deadline() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    let mut paths = Vec::new();
    for i in 0..4 {
        let path = format!("/paced-{i}");
        server.script(&path, [Step::html(&format!("<p>paced {i}</p>"))]);
        sqlx::query(
            "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
             VALUES ('00000000-0000-0000-0000-000000000001', $1, $2, $3, 3600)",
        )
        .bind(Uuid::new_v4())
        .bind(format!("paced-{i}"))
        .bind(server.url(&path).as_str())
        .execute(&db.pool)
        .await
        .unwrap();
        paths.push(path);
    }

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

    // All 4 checks acquire a host permit immediately (per_host_concurrency = 4)
    // and reserve 250 ms slots on the same origin. The 4th check waits ~750 ms,
    // exceeding both the 400 ms lease and the 450 ms active execution budget.
    let config = WorkerConfig {
        tick: Duration::from_millis(50),
        batch: 10,
        concurrency: 4,
        per_host_concurrency: 4,
        lease: Duration::from_millis(400),
        respect_robots: false,
        host_min_gap: Duration::from_millis(250),
        ..WorkerConfig::default()
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let started = std::time::Instant::now();
    let worker = tokio::spawn(
        Worker::new(db.pool.clone(), fetcher, config, Context::default())
            .with_deadline(Duration::from_millis(450))
            .run(async {
                let _ = stopped.await;
            }),
    );

    let mut done = false;
    for _ in 0..80 {
        let snaps: i64 = sqlx::query_scalar("SELECT count(*) FROM snapshots WHERE error IS NULL")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        if snaps == 4 {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let elapsed = started.elapsed();
    assert!(
        done,
        "all 4 paced watches should finish without cancelling their reserved slots"
    );
    // 4 requests separated by 250 ms take at least 3 * 250 ms = 750 ms.
    assert!(
        elapsed >= Duration::from_millis(650),
        "configured spacing should be preserved (elapsed: {elapsed:?})"
    );

    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .expect("worker stops")
        .unwrap();

    for path in &paths {
        assert_eq!(server.hits(path), 1, "{path} should be fetched once");
    }
}
