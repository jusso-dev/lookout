//! v0.2 alerting against Postgres: Slack and email channels, per-watch
//! severity thresholds, and throttling with digests.

mod support;

use std::time::Duration;

use lookout::alert::dispatch::Dispatcher;
use lookout::alert::{Alerting, ChangeEvent};
use lookout::config::{AlertConfig, Secret, SmtpConfig, default_user_agent};
use lookout::db::deliveries;
use serde_json::{Value, json};
use sqlx::PgPool;
use support::fixture::{FixtureServer, Step};
use support::smtp::SmtpSink;
use support::{alert_config, keyring, loopback_only};
use uuid::Uuid;

async fn insert_watch(pool: &PgPool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO watches (workspace_id, id, name, url, interval_secs) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, 'Home <b>', 'https://example.com/', 60)",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn insert_channel(
    pool: &PgPool,
    kind: &str,
    config: Value,
    secret: Option<&str>,
    min_severity: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO alert_channels (workspace_id, id, kind, name, config, secret_ciphertext, \
             min_severity) \
         VALUES ('00000000-0000-0000-0000-000000000001', $1, $2, 'c', $3, $4, $5)",
    )
    .bind(id)
    .bind(kind)
    .bind(config)
    .bind(secret.map(|s| keyring().seal(s, id.as_bytes())))
    .bind(min_severity)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO watch_channels (watch_id, channel_id) SELECT id, $1 FROM watches")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

async fn record_change(pool: &PgPool, watch: Uuid, severity: &str) -> Uuid {
    let mut tx = pool.begin().await.unwrap();
    let (from, to) = (Uuid::new_v4(), Uuid::new_v4());
    for id in [from, to] {
        sqlx::query(
            "INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, 'h', 'b')",
        )
        .bind(id)
        .bind(watch)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    let change = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff, severity) \
         VALUES ($1, $2, $3, $4, '-old\n+<i>new</i>\n', $5)",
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

fn dispatcher(pool: &PgPool, config: AlertConfig) -> Dispatcher {
    let alerting = Alerting::new(
        Some(keyring()),
        &config,
        loopback_only(),
        default_user_agent(),
    )
    .unwrap();
    Dispatcher::new(pool.clone(), alerting, config)
}

async fn statuses(pool: &PgPool) -> Vec<(Uuid, String)> {
    sqlx::query_as(
        "SELECT c.id, d.status FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
         ORDER BY c.created_at, c.id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn slack_channel_posts_blocks_to_the_incoming_webhook() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/services/T/B/x", [Step::new(200, "text/plain", "ok")]);
    let watch = insert_watch(&db.pool).await;
    let url = server.url("/services/T/B/x").to_string();
    insert_channel(
        &db.pool,
        "slack",
        json!({ "host": "127.0.0.1" }),
        Some(&url),
        "none",
    )
    .await;
    record_change(&db.pool, watch, "high").await;
    assert_eq!(
        dispatcher(&db.pool, alert_config())
            .run_once()
            .await
            .unwrap(),
        1
    );
    let received = server.received("/services/T/B/x");
    assert_eq!(received.len(), 1);
    let body: Value = serde_json::from_slice(&received[0].body).unwrap();
    assert_eq!(body["blocks"][0]["type"], "header");
    let text = body.to_string();
    assert!(
        text.contains("Home &lt;b&gt;") && text.contains("&lt;i&gt;new"),
        "{text}"
    );
    assert_eq!(statuses(&db.pool).await[0].1, "sent");
}

#[tokio::test]
async fn teams_channel_posts_adaptive_card_to_the_incoming_webhook() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/workflows/teams", [Step::new(200, "text/plain", "1")]);
    let watch = insert_watch(&db.pool).await;
    let url = server.url("/workflows/teams").to_string();
    insert_channel(
        &db.pool,
        "teams",
        json!({ "host": "127.0.0.1" }),
        Some(&url),
        "none",
    )
    .await;
    record_change(&db.pool, watch, "high").await;
    assert_eq!(
        dispatcher(&db.pool, alert_config())
            .run_once()
            .await
            .unwrap(),
        1
    );
    let received = server.received("/workflows/teams");
    assert_eq!(received.len(), 1);
    let body: Value = serde_json::from_slice(&received[0].body).unwrap();
    assert_eq!(body["type"], "message");
    assert_eq!(
        body["attachments"][0]["contentType"],
        "application/vnd.microsoft.card.adaptive"
    );
    assert_eq!(body["attachments"][0]["content"]["type"], "AdaptiveCard");
    assert_eq!(
        body["attachments"][0]["content"]["body"][0]["color"],
        "Attention"
    );
    let text = body.to_string();
    assert!(!text.contains("<b>") && !text.contains("<i>"), "{text}");
    assert_eq!(statuses(&db.pool).await[0].1, "sent");
}

#[tokio::test]
async fn discord_channel_posts_embed_with_mentions_disabled() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/api/webhooks/1/tok", [Step::new(204, "text/plain", "")]);
    let watch = insert_watch(&db.pool).await;
    let url = server.url("/api/webhooks/1/tok").to_string();
    insert_channel(
        &db.pool,
        "discord",
        json!({ "host": "127.0.0.1" }),
        Some(&url),
        "none",
    )
    .await;
    record_change(&db.pool, watch, "critical").await;
    assert_eq!(
        dispatcher(&db.pool, alert_config())
            .run_once()
            .await
            .unwrap(),
        1
    );
    let received = server.received("/api/webhooks/1/tok");
    assert_eq!(received.len(), 1);
    let body: Value = serde_json::from_slice(&received[0].body).unwrap();
    assert_eq!(body["allowed_mentions"], json!({ "parse": [] }));
    assert_eq!(body["embeds"][0]["color"], 0xB91C1C);
    assert_eq!(body["embeds"][0]["fields"][0]["value"], "critical");
    assert_eq!(statuses(&db.pool).await[0].1, "sent");
}

#[tokio::test]
async fn email_channel_sends_plain_and_html_parts() {
    let db = test_db!();
    let sink = SmtpSink::start(None).await;
    let config = AlertConfig {
        smtp: Some(SmtpConfig {
            url: Secret::new(sink.url()),
            from: "Lookout <lookout@example.com>".into(),
        }),
        ..alert_config()
    };
    let watch = insert_watch(&db.pool).await;
    insert_channel(
        &db.pool,
        "email",
        json!({ "to": ["ops@example.com", "Sec <sec@example.com>"] }),
        None,
        "none",
    )
    .await;
    record_change(&db.pool, watch, "critical").await;
    dispatcher(&db.pool, config.clone())
        .run_once()
        .await
        .unwrap();
    let messages = sink.messages();
    assert_eq!(messages.len(), 1);
    let m = &messages[0];
    assert!(
        m.contains("Subject: [Lookout] critical change: Home <b>"),
        "{m}"
    );
    assert!(m.contains("text/plain") && m.contains("text/html"));
    assert!(m.contains("&lt;i&gt;new"), "HTML part is escaped: {m}");
    assert_eq!(statuses(&db.pool).await[0].1, "sent");

    // A permanent SMTP rejection is dead at once, with only the code kept.
    let rejecting = SmtpSink::start(Some(550)).await;
    let config = AlertConfig {
        smtp: Some(SmtpConfig {
            url: Secret::new(rejecting.url()),
            from: "lookout@example.com".into(),
        }),
        ..alert_config()
    };
    record_change(&db.pool, watch, "critical").await;
    dispatcher(&db.pool, config).run_once().await.unwrap();
    let (status, error): (String, Option<String>) = sqlx::query_as(
        "SELECT status, last_error FROM alert_deliveries ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), error.as_deref()),
        ("dead", Some("SMTP 550"))
    );
}

#[tokio::test]
async fn watch_threshold_overrides_channel_threshold() {
    let db = test_db!();
    let watch = insert_watch(&db.pool).await;
    insert_channel(
        &db.pool,
        "webhook",
        json!({ "url": "https://hooks.example/" }),
        Some("whsec_test_0123456789abcdef"),
        "high",
    )
    .await;
    let queued = |change: Uuid| {
        let pool = db.pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM alert_deliveries WHERE change_id = $1",
            )
            .bind(change)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let low = record_change(&db.pool, watch, "low").await;
    assert_eq!(queued(low).await, 0, "channel threshold applies");
    sqlx::query("UPDATE watches SET alert_min_severity = 'low' WHERE id = $1")
        .bind(watch)
        .execute(&db.pool)
        .await
        .unwrap();
    let low = record_change(&db.pool, watch, "low").await;
    assert_eq!(queued(low).await, 1, "watch threshold lowers it");
    sqlx::query("UPDATE watches SET alert_min_severity = 'critical' WHERE id = $1")
        .bind(watch)
        .execute(&db.pool)
        .await
        .unwrap();
    let high = record_change(&db.pool, watch, "high").await;
    assert_eq!(queued(high).await, 0, "and raises it");
}

#[tokio::test]
async fn throttling_rolls_changes_into_one_digest() {
    let db = test_db!();
    let server = FixtureServer::start().await;
    server.script("/hook", [Step::new(200, "text/plain", "ok")]);
    let watch = insert_watch(&db.pool).await;
    insert_channel(
        &db.pool,
        "webhook",
        json!({ "url": server.url("/hook").to_string() }),
        Some("whsec_test_0123456789abcdef"),
        "none",
    )
    .await;
    let config = AlertConfig {
        throttle: Duration::from_secs(900),
        ..alert_config()
    };
    let d = dispatcher(&db.pool, config);

    let first = record_change(&db.pool, watch, "low").await;
    d.run_once().await.unwrap();
    let second = record_change(&db.pool, watch, "medium").await;
    let third = record_change(&db.pool, watch, "low").await;
    d.run_once().await.unwrap();
    assert_eq!(server.received("/hook").len(), 1, "inside the window");
    assert_eq!(
        statuses(&db.pool).await,
        vec![
            (first, "sent".into()),
            (second, "suppressed".into()),
            (third, "suppressed".into())
        ]
    );

    // Critical bypasses the window.
    let critical = record_change(&db.pool, watch, "critical").await;
    d.run_once().await.unwrap();
    assert_eq!(server.received("/hook").len(), 2);

    // When the window ends the newest suppressed change goes out as a
    // digest listing the earlier one.
    sqlx::query("UPDATE alert_deliveries SET next_attempt_at = now() WHERE status = 'suppressed'")
        .execute(&db.pool)
        .await
        .unwrap();
    d.run_once().await.unwrap();
    let received = server.received("/hook");
    assert_eq!(received.len(), 3);
    let digest: ChangeEvent = serde_json::from_slice(&received[2].body).unwrap();
    assert_eq!(digest.change_id, third);
    assert_eq!(digest.digest.len(), 1);
    assert_eq!(digest.digest[0].change_id, second);
    let all = statuses(&db.pool).await;
    assert_eq!(all[1], (second, "digested".into()));
    assert_eq!(all[2], (third, "sent".into()));
    assert_eq!(all[3], (critical, "sent".into()));
}

/// A delivery is held only while the last one let through for the same
/// watch and channel is younger than the window.
#[tokio::test]
async fn throttle_window_edges() {
    let db = test_db!();
    let watch = insert_watch(&db.pool).await;
    insert_channel(
        &db.pool,
        "webhook",
        json!({ "url": "https://hooks.example/" }),
        Some("whsec_test_0123456789abcdef"),
        "none",
    )
    .await;
    // The send itself fails (SSRF-blocked host) but the window still opens
    // when the delivery is let through.
    let d = dispatcher(
        &db.pool,
        AlertConfig {
            throttle: Duration::from_secs(900),
            ..alert_config()
        },
    );
    record_change(&db.pool, watch, "low").await;
    d.run_once().await.unwrap();
    for (age_secs, held) in [(899, true), (901, false)] {
        sqlx::query(
            "DELETE FROM alert_deliveries WHERE queued_at IS NULL OR status = 'suppressed'",
        )
        .execute(&db.pool)
        .await
        .unwrap();
        sqlx::query("UPDATE alert_deliveries SET queued_at = now() - make_interval(secs => $1)")
            .bind(f64::from(age_secs))
            .execute(&db.pool)
            .await
            .unwrap();
        let change = record_change(&db.pool, watch, "medium").await;
        d.run_once().await.unwrap();
        let status: String =
            sqlx::query_scalar("SELECT status FROM alert_deliveries WHERE change_id = $1")
                .bind(change)
                .fetch_one(&db.pool)
                .await
                .unwrap();
        assert_eq!(status == "suppressed", held, "{age_secs}s: {status}");
    }
}
