//! Integration tests for Epic 10 v1.0 API features:
//! - #124 ETag, If-Match optimistic concurrency and Idempotency-Key replay
//! - #125 Server-Sent Events live change feed (`/api/v1/events`)

mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use chrono::Utc;
use http_body_util::BodyExt;
use lookout::api::error::{PROBLEM_BASE_URL, PROBLEM_JSON};
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router, router_with_limits};
use lookout::auth::{AuthConfig, AuthMode};
use lookout::config::{AnalysisConfig, ApiLimits, DataConfig, FetchConfig, default_user_agent};
use lookout::db::changes::{self, NewChange};
use lookout::db::snapshots::{self, NewSnapshot};
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

fn make_state(pool: PgPool, auth: AuthConfig) -> AppState {
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy::default(),
    )
    .unwrap();
    AppState {
        pool,
        max_page_size: 50,
        previewer: Previewer::new(fetcher, AnalysisConfig::default()),
        alerting: support::alerting(SsrfPolicy::default()),
        ai: Default::default(),
        data: DataConfig::default(),
        auth,
    }
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    json: Value,
    text: String,
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> Resp {
    let mut builder = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        builder = builder.header(*k, *v);
    }
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(req).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    Resp {
        status,
        headers,
        json,
        text,
    }
}

fn assert_problem(r: &Resp, status: StatusCode, code: &str) {
    assert_eq!(r.status, status, "body: {}", r.text);
    assert_eq!(
        r.headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some(PROBLEM_JSON),
        "body: {}",
        r.text
    );
    assert_eq!(r.json["type"], format!("{PROBLEM_BASE_URL}{code}"));
    assert_eq!(r.json["code"], code);
    assert_eq!(r.json["status"], status.as_u16());
    assert!(r.json["request_id"].as_str().is_some_and(|s| !s.is_empty()));
}

async fn setup_owner_and_token(app: &Router, email: &str) -> (String, String, String) {
    let setup = send(
        app,
        "POST",
        "/api/v1/auth/setup",
        &[],
        Some(json!({ "email": email, "password": "correct-horse-battery-staple" })),
    )
    .await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.text);
    let cookie = setup
        .headers
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = setup.json["csrf_token"].as_str().unwrap().to_owned();
    let tok = send(
        app,
        "POST",
        "/api/v1/tokens",
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        Some(json!({ "name": "tok-a", "role": "owner" })),
    )
    .await;
    assert_eq!(tok.status, StatusCode::CREATED, "{}", tok.text);
    let secret = tok.json["secret"].as_str().unwrap().to_owned();
    (cookie, csrf, secret)
}

#[tokio::test]
async fn etag_and_if_match_optimistic_concurrency_on_watches_channels_and_tags() {
    let db = test_db!();
    let app = router(
        make_state(db.pool.clone(), support::open_auth()),
        Vec::new(),
    );

    // Watch create returns ETag.
    let created = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[],
        Some(json!({ "name": "Home", "url": "https://home.example/", "interval_secs": 300 })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.text);
    let id = created.json["id"].as_str().unwrap();
    let etag1 = created
        .headers
        .get(header::ETAG)
        .expect("POST /watches must return ETag")
        .to_str()
        .unwrap()
        .to_owned();
    assert!(etag1.starts_with('"') && etag1.ends_with('"'));

    // GET returns the same ETag.
    let fetched = send(&app, "GET", &format!("/api/v1/watches/{id}"), &[], None).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(
        fetched.headers.get(header::ETAG).unwrap().to_str().unwrap(),
        etag1
    );

    // PATCH with matching If-Match succeeds and returns a new ETag.
    let updated = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        &[("if-match", &etag1)],
        Some(json!({ "name": "Home v2" })),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.text);
    let etag2 = updated
        .headers
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_ne!(etag1, etag2);

    // PATCH with stale ETag returns 412 precondition_failed and leaves watch untouched.
    let stale = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        &[("if-match", &etag1)],
        Some(json!({ "name": "Lost Update" })),
    )
    .await;
    assert_problem(
        &stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );

    let still_v2 = send(&app, "GET", &format!("/api/v1/watches/{id}"), &[], None).await;
    assert_eq!(still_v2.json["name"], "Home v2");

    // Weak ETag fails strong comparison (RFC 9110).
    let weak = format!("W/{etag2}");
    let weak_resp = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        &[("if-match", &weak)],
        Some(json!({ "name": "Weak" })),
    )
    .await;
    assert_problem(
        &weak_resp,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );

    // Wildcard If-Match: * succeeds.
    let wild = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{id}"),
        &[("if-match", "*")],
        Some(json!({ "name": "Home v3" })),
    )
    .await;
    assert_eq!(wild.status, StatusCode::OK);
    assert_eq!(wild.json["name"], "Home v3");

    // Channel ETag + If-Match.
    let ch = send(
        &app,
        "POST",
        "/api/v1/channels",
        &[],
        Some(json!({
            "kind": "webhook",
            "name": "Ops",
            "url": "https://hooks.example/ops",
            "secret": "0123456789abcdef"
        })),
    )
    .await;
    assert_eq!(ch.status, StatusCode::CREATED, "{}", ch.text);
    let ch_id = ch.json["id"].as_str().unwrap();
    let ch_etag1 = ch
        .headers
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let ch_ok = send(
        &app,
        "PATCH",
        &format!("/api/v1/channels/{ch_id}"),
        &[("if-match", &ch_etag1)],
        Some(json!({ "name": "Ops v2" })),
    )
    .await;
    assert_eq!(ch_ok.status, StatusCode::OK);
    let ch_stale = send(
        &app,
        "PATCH",
        &format!("/api/v1/channels/{ch_id}"),
        &[("if-match", &ch_etag1)],
        Some(json!({ "name": "Ops stale" })),
    )
    .await;
    assert_problem(
        &ch_stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );

    // Tag ETag + If-Match.
    let tag = send(
        &app,
        "POST",
        "/api/v1/tags",
        &[],
        Some(json!({ "name": "Critical", "colour": "red" })),
    )
    .await;
    assert_eq!(tag.status, StatusCode::CREATED);
    let tag_id = tag.json["id"].as_str().unwrap();
    let tag_etag = tag
        .headers
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let tag_ok = send(
        &app,
        "PATCH",
        &format!("/api/v1/tags/{tag_id}"),
        &[("if-match", &tag_etag)],
        Some(json!({ "colour": "orange" })),
    )
    .await;
    assert_eq!(tag_ok.status, StatusCode::OK);
    let tag_stale = send(
        &app,
        "PATCH",
        &format!("/api/v1/tags/{tag_id}"),
        &[("if-match", &tag_etag)],
        Some(json!({ "colour": "blue" })),
    )
    .await;
    assert_problem(
        &tag_stale,
        StatusCode::PRECONDITION_FAILED,
        "precondition_failed",
    );
}

#[tokio::test]
async fn idempotency_key_replays_creates_rejects_mismatch_and_scopes_per_token() {
    let db = test_db!();
    let app = router(
        make_state(
            db.pool.clone(),
            AuthConfig {
                mode: AuthMode::Password,
                ..Default::default()
            },
        ),
        Vec::new(),
    );

    let (cookie, csrf, token_a) = setup_owner_and_token(&app, "owner@example.com").await;
    // Create a second API token to verify cross-token isolation.
    let tok_b_resp = send(
        &app,
        "POST",
        "/api/v1/tokens",
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        Some(json!({ "name": "tok-b", "role": "owner" })),
    )
    .await;
    assert_eq!(tok_b_resp.status, StatusCode::CREATED);
    let token_b = tok_b_resp.json["secret"].as_str().unwrap().to_owned();

    let auth_a = format!("Bearer {token_a}");
    let auth_b = format!("Bearer {token_b}");
    let payload =
        json!({ "name": "Idem Site", "url": "https://idem.example/", "interval_secs": 300 });

    // Invalid key rejected.
    let bad_key = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_a), ("idempotency-key", "   ")],
        Some(payload.clone()),
    )
    .await;
    assert_problem(&bad_key, StatusCode::BAD_REQUEST, "invalid_idempotency_key");

    // Failed validation releases the key so a corrected retry works.
    let bad_body = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_a), ("idempotency-key", "key-retry")],
        Some(json!({ "url": "ftp://invalid", "interval_secs": 1 })),
    )
    .await;
    assert_problem(&bad_body, StatusCode::BAD_REQUEST, "validation_failed");

    let first = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_a), ("idempotency-key", "key-retry")],
        Some(payload.clone()),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text);
    assert!(first.headers.get("idempotency-replayed").is_none());
    let watch_id = first.json["id"].as_str().unwrap().to_owned();
    let first_etag = first
        .headers
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    // Exact replay returns the first response and does not create a duplicate.
    let replay = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_a), ("idempotency-key", "key-retry")],
        Some(payload.clone()),
    )
    .await;
    assert_eq!(replay.status, StatusCode::CREATED, "{}", replay.text);
    assert_eq!(replay.json["id"], watch_id);
    assert_eq!(replay.headers.get("idempotency-replayed").unwrap(), "true");
    assert_eq!(
        replay.headers.get(header::LOCATION).unwrap(),
        &format!("/api/v1/watches/{watch_id}")
    );
    assert_eq!(
        replay.headers.get(header::ETAG).unwrap().to_str().unwrap(),
        first_etag
    );

    // Same key with different payload -> 409 idempotency_conflict.
    let conflict = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_a), ("idempotency-key", "key-retry")],
        Some(json!({ "name": "Different", "url": "https://other.example/", "interval_secs": 300 })),
    )
    .await;
    assert_problem(&conflict, StatusCode::CONFLICT, "idempotency_conflict");

    // Same key on different route -> 409 idempotency_conflict.
    let diff_route = send(
        &app,
        "POST",
        "/api/v1/tags",
        &[("authorization", &auth_a), ("idempotency-key", "key-retry")],
        Some(json!({ "name": "Tag1" })),
    )
    .await;
    assert_problem(&diff_route, StatusCode::CONFLICT, "idempotency_conflict");

    // Token B using the same key is isolated and creates its own watch.
    let from_b = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_b), ("idempotency-key", "key-retry")],
        Some(payload.clone()),
    )
    .await;
    assert_eq!(from_b.status, StatusCode::CREATED, "{}", from_b.text);
    assert!(from_b.headers.get("idempotency-replayed").is_none());
    assert_ne!(from_b.json["id"], watch_id);

    // Expire Token A's key and confirm prune_expired cleans it up and key can be reused.
    sqlx::query("UPDATE idempotency_keys SET expires_at = now() - interval '1 second' WHERE key = 'key-retry'")
        .execute(&db.pool)
        .await
        .unwrap();
    let pruned = lookout::db::idempotency::prune_expired(&db.pool)
        .await
        .unwrap();
    assert_eq!(pruned, 2);

    let after_expiry = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &auth_a), ("idempotency-key", "key-retry")],
        Some(payload),
    )
    .await;
    assert_eq!(after_expiry.status, StatusCode::CREATED);
    assert!(after_expiry.headers.get("idempotency-replayed").is_none());
    assert_ne!(after_expiry.json["id"], watch_id);
}

async fn insert_change_for_watch(pool: &PgPool, watch_id: Uuid, label: &str) -> Uuid {
    let now = Utc::now();
    let s1 = snapshots::insert(
        pool,
        &NewSnapshot {
            watch_id,
            fetched_at: now - chrono::Duration::seconds(2),
            status_code: Some(200),
            content: Some((&format!("h1-{label}"), "old")),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let s2 = snapshots::insert(
        pool,
        &NewSnapshot {
            watch_id,
            fetched_at: now,
            status_code: Some(200),
            content: Some((&format!("h2-{label}"), label)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    changes::insert(
        pool,
        &NewChange {
            watch_id,
            from_snapshot_id: s1,
            to_snapshot_id: s2,
            created_at: now,
            diff: &format!("+{label}"),
            added_lines: 1,
            removed_lines: 0,
            signals: &[],
            severity: "high",
            queue_ai: false,
            visual_diff_ref: None,
            visual_diff_bytes: 0,
            visual_change_pct: None,
        },
    )
    .await
    .unwrap()
}

/// Read SSE chunks until `predicate` returns true or timeout elapses.
async fn read_sse_until(
    resp: &mut reqwest::Response,
    timeout: Duration,
    predicate: impl Fn(&str) -> bool,
) -> String {
    let mut buf = String::new();
    let deadline = tokio::time::Instant::now() + timeout;
    while !predicate(&buf) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, resp.chunk()).await {
            Ok(Ok(Some(chunk))) => buf.push_str(&String::from_utf8_lossy(&chunk)),
            _ => break,
        }
    }
    buf
}

#[tokio::test]
async fn sse_events_stream_workspace_scoping_resume_heartbeats_and_connection_limits() {
    let db = test_db!();
    let limits = ApiLimits {
        sse_max_connections_per_token: 2,
        sse_heartbeat: Duration::from_millis(120),
        sse_poll_interval: Duration::from_millis(80),
        ..ApiLimits::default()
    };
    let app = router_with_limits(
        make_state(
            db.pool.clone(),
            AuthConfig {
                mode: AuthMode::Password,
                ..Default::default()
            },
        ),
        Vec::new(),
        &limits,
    );

    // Unauthenticated SSE returns 401 problem+json.
    let unauth = send(&app, "GET", "/api/v1/events", &[], None).await;
    assert_problem(&unauth, StatusCode::UNAUTHORIZED, "unauthenticated");

    let (cookie, csrf, token_ws1) = setup_owner_and_token(&app, "sse@example.com").await;

    // Create a second workspace and token for cross-workspace isolation testing.
    let ws2 = send(
        &app,
        "POST",
        "/api/v1/workspaces",
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        Some(json!({ "name": "Other Workspace" })),
    )
    .await;
    assert_eq!(ws2.status, StatusCode::CREATED, "{}", ws2.text);
    let ws2_id = ws2.json["id"].as_str().unwrap().to_owned();
    let sw = send(
        &app,
        "POST",
        "/api/v1/me/workspace",
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        Some(json!({ "workspace_id": ws2_id })),
    )
    .await;
    assert_eq!(sw.status, StatusCode::OK, "{}", sw.text);
    let tok2 = send(
        &app,
        "POST",
        "/api/v1/tokens",
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        Some(json!({ "name": "ws2-tok", "role": "owner" })),
    )
    .await;
    assert_eq!(tok2.status, StatusCode::CREATED, "{}", tok2.text);
    let token_ws2 = tok2.json["secret"].as_str().unwrap().to_owned();

    // Validation errors on query / Last-Event-ID.
    let bad_hdr = send(
        &app,
        "GET",
        "/api/v1/events",
        &[
            ("authorization", &format!("Bearer {token_ws1}")),
            ("last-event-id", "not-a-number"),
        ],
        None,
    )
    .await;
    assert_problem(&bad_hdr, StatusCode::BAD_REQUEST, "invalid_header");

    let bad_sev = send(
        &app,
        "GET",
        "/api/v1/events?severity=bogus",
        &[("authorization", &format!("Bearer {token_ws1}"))],
        None,
    )
    .await;
    assert_problem(&bad_sev, StatusCode::BAD_REQUEST, "invalid_query");

    // Create one watch in ws1 and one watch in ws2.
    let w1 = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &format!("Bearer {token_ws1}"))],
        Some(json!({ "name": "WS1 Watch", "url": "https://ws1.example/", "interval_secs": 300 })),
    )
    .await;
    assert_eq!(w1.status, StatusCode::CREATED);
    let w1_id = Uuid::parse_str(w1.json["id"].as_str().unwrap()).unwrap();

    let w2 = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[("authorization", &format!("Bearer {token_ws2}"))],
        Some(json!({ "name": "WS2 Watch", "url": "https://ws2.example/", "interval_secs": 300 })),
    )
    .await;
    assert_eq!(w2.status, StatusCode::CREATED);
    let w2_id = Uuid::parse_str(w2.json["id"].as_str().unwrap()).unwrap();

    // Bind a real TCP listener so we can stream SSE responses cleanly over HTTP.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::new();
    let base = format!("http://{addr}");

    // 1. Connect to SSE stream for ws1 and verify headers + heartbeat + live event + workspace isolation.
    let mut stream1 = client
        .get(format!("{base}/api/v1/events"))
        .bearer_auth(&token_ws1)
        .send()
        .await
        .unwrap();
    assert_eq!(stream1.status(), StatusCode::OK);
    assert!(
        stream1
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_eq!(stream1.headers().get("x-accel-buffering").unwrap(), "no");

    // Insert a change in ws2 (must NOT appear on ws1's stream) and then one in ws1.
    let ws2_change_id = insert_change_for_watch(&db.pool, w2_id, "ws2-secret").await;
    let ws1_change_1 = insert_change_for_watch(&db.pool, w1_id, "ws1-first").await;

    let body1 = read_sse_until(&mut stream1, Duration::from_secs(3), |s| {
        s.contains(&ws1_change_1.to_string()) && s.contains(": heartbeat")
    })
    .await;
    assert!(
        body1.contains(": heartbeat"),
        "expected heartbeat in:\n{body1}"
    );
    assert!(
        body1.contains("event: change"),
        "expected change event in:\n{body1}"
    );
    assert!(
        body1.contains(&ws1_change_1.to_string()),
        "expected ws1 change in:\n{body1}"
    );
    assert!(
        !body1.contains(&ws2_change_id.to_string()),
        "ws2 change leaked into ws1 stream:\n{body1}"
    );

    // Extract the `id: <seq>` from the first ws1 event.
    let first_seq: i64 = body1
        .lines()
        .find_map(|line| line.strip_prefix("id: "))
        .expect("SSE event must carry id:")
        .trim()
        .parse()
        .unwrap();
    assert!(first_seq > 0);

    // 2. Per-token connection limit (limit is 2): open 2nd stream with token_ws1 -> 200;
    //    3rd stream with token_ws1 -> 429 too_many_streams; stream with token_ws2 -> 200.
    let stream2 = client
        .get(format!("{base}/api/v1/events"))
        .bearer_auth(&token_ws1)
        .send()
        .await
        .unwrap();
    assert_eq!(stream2.status(), StatusCode::OK);

    let stream3 = client
        .get(format!("{base}/api/v1/events"))
        .bearer_auth(&token_ws1)
        .send()
        .await
        .unwrap();
    assert_eq!(stream3.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(
        stream3.headers().get(header::CONTENT_TYPE).unwrap(),
        PROBLEM_JSON
    );
    let err3: Value = serde_json::from_str(&stream3.text().await.unwrap()).unwrap();
    assert_eq!(err3["code"], "too_many_streams");

    // Different token has its own independent limit.
    let stream_ws2 = client
        .get(format!("{base}/api/v1/events"))
        .bearer_auth(&token_ws2)
        .send()
        .await
        .unwrap();
    assert_eq!(stream_ws2.status(), StatusCode::OK);

    // Drop ws1's two streams and wait briefly for server-side disconnect cleanup.
    drop(stream1);
    drop(stream2);
    drop(stream_ws2);
    tokio::time::sleep(Duration::from_millis(200)).await;

    // 3. Last-Event-ID resume: insert two changes while disconnected, then reconnect with Last-Event-ID.
    let ws1_change_2 = insert_change_for_watch(&db.pool, w1_id, "ws1-second").await;
    let ws1_change_3 = insert_change_for_watch(&db.pool, w1_id, "ws1-third").await;

    let mut resumed = client
        .get(format!("{base}/api/v1/events"))
        .bearer_auth(&token_ws1)
        .header("Last-Event-ID", first_seq.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(resumed.status(), StatusCode::OK);

    let body_resumed = read_sse_until(&mut resumed, Duration::from_secs(3), |s| {
        s.contains(&ws1_change_2.to_string()) && s.contains(&ws1_change_3.to_string())
    })
    .await;
    let pos2 = body_resumed
        .find(&ws1_change_2.to_string())
        .unwrap_or_else(|| panic!("missing change 2 in:\n{body_resumed}"));
    let pos3 = body_resumed
        .find(&ws1_change_3.to_string())
        .unwrap_or_else(|| panic!("missing change 3 in:\n{body_resumed}"));
    assert!(pos2 < pos3, "events must replay in ascending order");
    assert!(
        !body_resumed.contains(&ws1_change_1.to_string()),
        "already-seen event must not replay:\n{body_resumed}"
    );

    drop(resumed);
    server.abort();
}
