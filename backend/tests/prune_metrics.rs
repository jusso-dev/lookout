//! Integration tests for retention pruning Prometheus metrics (#166).
//!
//! Kept in its own integration test binary so the process-wide `METRICS`
//! registry is isolated from parallel prune tests in `tests/data.rs`.

mod support;

use std::time::Duration;

use chrono::Utc;
use lookout::config::DataConfig;
use lookout::db::audit::Actor;
use lookout::metrics::METRICS;
use lookout::retention::{self, Policy};
use lookout::worker::Worker;
use uuid::Uuid;

#[tokio::test]
async fn prune_metrics_record_real_runs_and_ignore_dry_runs() {
    let db = test_db!();

    // Seed one watch with expired reviewed history, an expired error snapshot,
    // an expired finished delivery, and an expired audit entry.
    let watch_id = Uuid::new_v4();
    let channel_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'metrics-watch', \
                 'https://metrics.example/', 60)",
    )
    .bind(watch_id)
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

    // Three good snapshots (40, 30, 1 days old) and two reviewed changes between them.
    let (s0, s1, s2) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    for (id, days, hash) in [(s0, 40, "h0"), (s1, 30, "h1"), (s2, 1, "h2")] {
        sqlx::query(
            "INSERT INTO snapshots (id, watch_id, fetched_at, content_hash, body) \
             VALUES ($1, $2, now() - make_interval(days => $3), $4, 'BODY1234')",
        )
        .bind(id)
        .bind(watch_id)
        .bind(days)
        .bind(hash)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    let old_change = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, \
             reviewed_at, created_at) \
         VALUES ($1, $2, $3, $4, 'diff-old', now(), now() - interval '30 days')",
    )
    .bind(old_change)
    .bind(watch_id)
    .bind(s0)
    .bind(s1)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, \
             reviewed_at, created_at) \
         VALUES (gen_random_uuid(), $1, $2, $3, 'diff-new', now(), now() - interval '1 day')",
    )
    .bind(watch_id)
    .bind(s1)
    .bind(s2)
    .execute(&db.pool)
    .await
    .unwrap();

    // One old finished delivery on the expired change, one old error snapshot, and one old audit entry.
    sqlx::query(
        "INSERT INTO alert_deliveries (id, change_id, channel_id, status, created_at) \
         VALUES (gen_random_uuid(), $1, $2, 'sent', now() - interval '40 days')",
    )
    .bind(old_change)
    .bind(channel_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, error) \
         VALUES (gen_random_uuid(), $1, now() - interval '40 days', 'timeout')",
    )
    .bind(watch_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO audit_entries (id, action, target_type, created_at) \
         VALUES (gen_random_uuid(), 'test.old', 'instance', now() - interval '40 days')",
    )
    .execute(&db.pool)
    .await
    .unwrap();

    let policy = Policy {
        days: 7,
        snapshots: 0,
        errors_days: 7,
        deliveries_days: 7,
        audit_days: 7,
    };

    // 1. Dry run must NOT increment any prune metrics.
    let dry = retention::prune(&db.pool, policy, 100, true, Actor::INSTANCE)
        .await
        .unwrap();
    assert_eq!(dry.changes, 1);
    assert_eq!(dry.snapshots, 1);
    assert_eq!(dry.error_snapshots, 1);
    assert_eq!(dry.deliveries, 1);
    assert_eq!(dry.audit_entries, 1);
    assert!(dry.bytes > 0);

    let after_dry = METRICS.render();
    assert!(
        !after_dry.contains("lookout_prune_rows_total{"),
        "dry run must not emit prune_rows series:\n{after_dry}"
    );
    assert!(
        after_dry.contains("lookout_prune_bytes_freed_total 0"),
        "{after_dry}"
    );
    assert!(
        after_dry.contains("lookout_prune_duration_seconds_count 0"),
        "{after_dry}"
    );
    assert!(
        after_dry.contains("lookout_prune_last_success_timestamp_seconds 0"),
        "{after_dry}"
    );

    // 2. Real prune must record exact counts, bytes freed, duration, and last-success timestamp.
    let before_ts = Utc::now().timestamp();
    let real = retention::prune(&db.pool, policy, 100, false, Actor::INSTANCE)
        .await
        .unwrap();
    assert_eq!(
        (
            real.changes,
            real.snapshots,
            real.error_snapshots,
            real.deliveries,
            real.audit_entries,
            real.bytes,
        ),
        (
            dry.changes,
            dry.snapshots,
            dry.error_snapshots,
            dry.deliveries,
            dry.audit_entries,
            dry.bytes,
        )
    );

    let rendered = METRICS.render();
    for (kind, expected) in [
        ("changes", real.changes),
        ("snapshots", real.snapshots),
        ("error_snapshots", real.error_snapshots),
        ("deliveries", real.deliveries),
        ("audit_entries", real.audit_entries),
    ] {
        let needle = format!("lookout_prune_rows_total{{kind=\"{kind}\"}} {expected}");
        assert!(
            rendered.contains(&needle),
            "missing {needle} in:\n{rendered}"
        );
    }
    let bytes_line = format!("lookout_prune_bytes_freed_total {}", real.bytes);
    assert!(
        rendered.contains(&bytes_line),
        "missing {bytes_line} in:\n{rendered}"
    );
    assert!(
        rendered.contains("lookout_prune_duration_seconds_count 1"),
        "{rendered}"
    );
    let ts_line = rendered
        .lines()
        .find(|l| l.starts_with("lookout_prune_last_success_timestamp_seconds "))
        .expect("last_success_timestamp_seconds present");
    let ts: i64 = ts_line.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(ts >= before_ts, "ts={ts} < before_ts={before_ts}");

    // 2b. Committed deletion batches are still counted even when a later
    //     step (`settings::put`) fails, while last_success and duration stay unchanged.
    sqlx::query(
        "INSERT INTO snapshots (id, watch_id, fetched_at, error) \
         VALUES (gen_random_uuid(), $1, now() - interval '40 days', 'err-after-batch')",
    )
    .bind(watch_id)
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE OR REPLACE FUNCTION fail_prune_last_run() RETURNS trigger AS $$ \
         BEGIN \
           IF NEW.key = 'prune.last_run' THEN \
             RAISE EXCEPTION 'simulated settings::put failure'; \
           END IF; \
           RETURN NEW; \
         END; \
         $$ LANGUAGE plpgsql",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_prune_last_run_trg BEFORE INSERT OR UPDATE ON settings \
         FOR EACH ROW EXECUTE FUNCTION fail_prune_last_run()",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let failed_prune = retention::prune(&db.pool, policy, 100, false, Actor::INSTANCE).await;
    assert!(
        failed_prune.is_err(),
        "expected simulated settings::put error"
    );
    let after_partial = METRICS.render();
    assert!(
        after_partial.contains("lookout_prune_rows_total{kind=\"error_snapshots\"} 2"),
        "committed error_snapshot deletion must be counted despite later failure:\n{after_partial}"
    );
    assert!(
        after_partial.contains("lookout_prune_duration_seconds_count 1"),
        "duration must not record failed prune:\n{after_partial}"
    );
    let ts_after_fail: i64 = after_partial
        .lines()
        .find(|l| l.starts_with("lookout_prune_last_success_timestamp_seconds "))
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        ts_after_fail, ts,
        "last_success must not advance on failed prune"
    );

    // 3. Scheduled prune failure increments lookout_prune_failures_total and
    //    sets lookout_worker_start_timestamp_seconds on pruner startup.
    let closed_pool = db.pool.clone();
    closed_pool.close().await;
    let data = DataConfig {
        prune_interval: Duration::from_secs(3600),
        ..DataConfig::default()
    };
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let pruner = tokio::spawn(Worker::run_pruner(closed_pool, data, async {
        let _ = stopped.await;
    }));
    // `tokio::time::interval` fires its first tick immediately, hitting the closed pool.
    let mut failed = false;
    for _ in 0..50 {
        if METRICS.render().contains("lookout_prune_failures_total 1") {
            failed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = stop.send(());
    let _ = tokio::time::timeout(Duration::from_secs(2), pruner).await;
    let final_render = METRICS.render();
    assert!(
        failed,
        "expected lookout_prune_failures_total 1 in:\n{final_render}"
    );
    let start_ts: i64 = final_render
        .lines()
        .find(|l| l.starts_with("lookout_worker_start_timestamp_seconds "))
        .expect("worker_start_timestamp_seconds present")
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        start_ts >= before_ts,
        "worker_start_timestamp_seconds={start_ts} < {before_ts}"
    );
}
