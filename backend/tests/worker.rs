//! The worker loop end to end: create a watch, change the fixture, see a
//! change appear within a couple of ticks.

mod support;

use std::time::Duration;

use lookout::config::{FetchConfig, WorkerConfig, default_user_agent};
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use lookout::worker::Worker;
use lookout::worker::check::Context;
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
