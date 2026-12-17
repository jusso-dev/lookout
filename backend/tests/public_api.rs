//! Integration tests for Wave 4 PR-B:
//! - #119 RFC 9457 `application/problem+json` error model + `request_id`
//! - #120 Cursor pagination, filtering and sorting across all list endpoints
//! - #61 Audit logging on watch `script_allowlist` changes

mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use chrono::{TimeZone, Utc};
use http_body_util::BodyExt;
use lookout::api::error::{PROBLEM_BASE_URL, PROBLEM_JSON};
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router, router_with_limits};
use lookout::auth::{AuthConfig, AuthMode};
use lookout::config::{AnalysisConfig, ApiLimits, DataConfig, FetchConfig, default_user_agent};
use lookout::db::WorkspaceId;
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
        max_page_size: 20,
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

fn assert_problem(r: &Resp, status: StatusCode, code: &str, req_id: Option<&str>) {
    assert_eq!(r.status, status, "body: {}", r.text);
    assert_eq!(
        r.headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some(PROBLEM_JSON),
        "body: {}",
        r.text
    );
    assert_eq!(
        r.json["type"],
        format!("{PROBLEM_BASE_URL}{code}"),
        "body: {}",
        r.text
    );
    assert!(
        r.json["title"].as_str().is_some_and(|s| !s.is_empty()),
        "body: {}",
        r.text
    );
    assert_eq!(r.json["status"], status.as_u16(), "body: {}", r.text);
    assert!(
        r.json["detail"].as_str().is_some_and(|s| !s.is_empty()),
        "body: {}",
        r.text
    );
    assert_eq!(r.json["code"], code, "body: {}", r.text);
    let header_id = r
        .headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .expect("X-Request-Id header");
    assert_eq!(
        r.json["request_id"].as_str(),
        Some(header_id),
        "request_id mismatch in body: {}",
        r.text
    );
    if let Some(expected) = req_id {
        assert_eq!(header_id, expected);
    }
}

#[tokio::test]
async fn problem_json_format_and_request_id_on_every_error_kind() {
    let db = test_db!();
    let limits = ApiLimits {
        rate_limit_per_min: 100,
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

    // 401 unauthenticated
    let r = send(
        &app,
        "GET",
        "/api/v1/watches",
        &[("x-request-id", "req-401")],
        None,
    )
    .await;
    assert_problem(
        &r,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        Some("req-401"),
    );

    // 404 unmatched route (both inside /api/v1 and outside)
    let r = send(
        &app,
        "GET",
        "/api/v1/does-not-exist",
        &[("x-request-id", "req-404a")],
        None,
    )
    .await;
    assert_problem(&r, StatusCode::NOT_FOUND, "not_found", Some("req-404a"));
    let r = send(&app, "GET", "/nope", &[("x-request-id", "req-404b")], None).await;
    assert_problem(&r, StatusCode::NOT_FOUND, "not_found", Some("req-404b"));

    // 405 method not allowed (inside /api/v1 and on /healthz)
    let r = send(
        &app,
        "DELETE",
        "/api/v1/watches",
        &[("x-request-id", "req-405a")],
        None,
    )
    .await;
    assert_problem(
        &r,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        Some("req-405a"),
    );
    let r = send(
        &app,
        "POST",
        "/healthz",
        &[("x-request-id", "req-405b")],
        None,
    )
    .await;
    assert_problem(
        &r,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        Some("req-405b"),
    );

    // 415 unsupported media type + 400 invalid_json on open-auth app
    let open = router(
        make_state(db.pool.clone(), support::open_auth()),
        Vec::new(),
    );
    let req = Request::post("/api/v1/watches")
        .header("x-request-id", "req-415")
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from("{}"))
        .unwrap();
    let res = open.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let json = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_problem(
        &Resp {
            status,
            headers,
            json,
            text,
        },
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
        Some("req-415"),
    );

    // 400 validation_failed includes details.fields
    let r = send(
        &open,
        "POST",
        "/api/v1/watches",
        &[("x-request-id", "req-val")],
        Some(json!({ "url": "ftp://bad", "interval_secs": 1 })),
    )
    .await;
    assert_problem(
        &r,
        StatusCode::BAD_REQUEST,
        "validation_failed",
        Some("req-val"),
    );
    assert!(r.json["details"]["fields"]["url"].is_string());
    assert!(r.json["details"]["fields"]["interval_secs"].is_string());

    // 400 invalid_id
    let r = send(
        &open,
        "GET",
        "/api/v1/watches/not-a-uuid",
        &[("x-request-id", "req-id")],
        None,
    )
    .await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_id", Some("req-id"));
}

#[tokio::test]
async fn watches_filtering_sorting_and_cursor_pagination() {
    let db = test_db!();
    let app = router(
        make_state(db.pool.clone(), support::open_auth()),
        Vec::new(),
    );

    // Create a tag
    let tag_res = send(
        &app,
        "POST",
        "/api/v1/tags",
        &[],
        Some(json!({ "name": "Prod", "colour": "teal" })),
    )
    .await;
    assert_eq!(tag_res.status, StatusCode::CREATED);
    let tag_id = tag_res.json["id"].as_str().unwrap().to_owned();

    // Create 4 watches with distinct names, enabled states and URLs
    let specs = [
        ("Alpha 100%", "https://alpha.example/a", true),
        ("beta_site", "https://beta.example/b", false),
        ("Charlie", "https://charlie.example/c", true),
        ("delta", "https://delta.example/special_100%", true),
    ];
    let mut ids = Vec::new();
    for (name, url, enabled) in specs {
        let r = send(
            &app,
            "POST",
            "/api/v1/watches",
            &[],
            Some(json!({ "name": name, "url": url, "interval_secs": 300, "enabled": enabled })),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        ids.push(r.json["id"].as_str().unwrap().to_owned());
    }

    // Tag alpha & charlie; set selector_warning on charlie; set distinct timestamps
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{}/tags", ids[0]),
        &[],
        Some(json!({ "tag_ids": [tag_id] })),
    )
    .await;
    send(
        &app,
        "PUT",
        &format!("/api/v1/watches/{}/tags", ids[2]),
        &[],
        Some(json!({ "tag_ids": [tag_id] })),
    )
    .await;
    sqlx::query("UPDATE watches SET include_empty_checks = 4 WHERE id = $1::uuid")
        .bind(&ids[2])
        .execute(&db.pool)
        .await
        .unwrap();
    // Set explicit created_at, next_check_at and nullable last_checked_at
    let t0 = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
    for (i, id) in ids.iter().enumerate() {
        let created = t0 + chrono::Duration::minutes(i as i64 * 10);
        let next_check = t0 + chrono::Duration::minutes((4 - i) as i64 * 10);
        // Leave ids[1] and ids[3] with NULL last_checked_at to test NULLS LAST cursor paging
        let last_checked = match i {
            0 => Some(t0 + chrono::Duration::minutes(5)),
            2 => Some(t0 + chrono::Duration::minutes(25)),
            _ => None,
        };
        sqlx::query(
            "UPDATE watches SET created_at = $2, next_check_at = $3, last_checked_at = $4 \
             WHERE id = $1::uuid",
        )
        .bind(id)
        .bind(created)
        .bind(next_check)
        .bind(last_checked)
        .execute(&db.pool)
        .await
        .unwrap();
    }

    // Filtering: enabled
    let r = send(&app, "GET", "/api/v1/watches?enabled=false", &[], None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["total"], 1);
    assert_eq!(r.json["items"][0]["name"], "beta_site");

    // Filtering: tag
    let r = send(
        &app,
        "GET",
        &format!("/api/v1/watches?tag={tag_id}"),
        &[],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["total"], 2);

    // Filtering: q (matches name or URL case-insensitively, escaping % and _)
    let r = send(&app, "GET", "/api/v1/watches?q=100%25", &[], None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["total"], 2);
    let r = send(&app, "GET", "/api/v1/watches?q=BETA_", &[], None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["total"], 1);
    assert_eq!(r.json["items"][0]["name"], "beta_site");

    // Filtering: selector_warning
    let r = send(
        &app,
        "GET",
        "/api/v1/watches?selector_warning=true",
        &[],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["total"], 1);
    assert_eq!(r.json["items"][0]["name"], "Charlie");

    // Sorting + full cursor traversal across every sort x order
    for (sort, order, expected_names) in [
        (
            "name",
            "asc",
            vec!["Alpha 100%", "beta_site", "Charlie", "delta"],
        ),
        (
            "name",
            "desc",
            vec!["delta", "Charlie", "beta_site", "Alpha 100%"],
        ),
        (
            "created_at",
            "asc",
            vec!["Alpha 100%", "beta_site", "Charlie", "delta"],
        ),
        (
            "created_at",
            "desc",
            vec!["delta", "Charlie", "beta_site", "Alpha 100%"],
        ),
        (
            "next_check_at",
            "asc",
            vec!["delta", "Charlie", "beta_site", "Alpha 100%"],
        ),
        (
            "next_check_at",
            "desc",
            vec!["Alpha 100%", "beta_site", "Charlie", "delta"],
        ),
    ] {
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let uri = match &cursor {
                None => format!("/api/v1/watches?limit=2&sort={sort}&order={order}"),
                Some(c) => format!("/api/v1/watches?limit=2&sort={sort}&order={order}&cursor={c}"),
            };
            let r = send(&app, "GET", &uri, &[], None).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.text);
            assert_eq!(r.json["total"], 4);
            for item in r.json["items"].as_array().unwrap() {
                collected.push(item["name"].as_str().unwrap().to_owned());
            }
            cursor = r.json["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(collected, expected_names, "sort={sort} order={order}");
    }

    // Nullable last_checked_at cursor traversal (NULLS LAST in both asc & desc)
    for (order, first_two) in [
        ("desc", vec!["Charlie", "Alpha 100%"]),
        ("asc", vec!["Alpha 100%", "Charlie"]),
    ] {
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let uri = match &cursor {
                None => format!("/api/v1/watches?limit=1&sort=last_checked_at&order={order}"),
                Some(c) => {
                    format!("/api/v1/watches?limit=1&sort=last_checked_at&order={order}&cursor={c}")
                }
            };
            let r = send(&app, "GET", &uri, &[], None).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.text);
            for item in r.json["items"].as_array().unwrap() {
                collected.push(item["name"].as_str().unwrap().to_owned());
            }
            cursor = r.json["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(collected.len(), 4, "last_checked_at {order}: {collected:?}");
        assert_eq!(&collected[..2], &first_two[..]);
    }

    // Mismatched sort cursor returns 400 invalid_cursor
    let p1 = send(
        &app,
        "GET",
        "/api/v1/watches?limit=1&sort=name&order=asc",
        &[],
        None,
    )
    .await;
    let cur = p1.json["next_cursor"].as_str().unwrap();
    let bad = send(
        &app,
        "GET",
        &format!("/api/v1/watches?limit=1&sort=created_at&order=asc&cursor={cur}"),
        &[],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // cursor + offset together is rejected
    let both = send(
        &app,
        "GET",
        &format!("/api/v1/watches?limit=1&offset=1&cursor={cur}"),
        &[],
        None,
    )
    .await;
    assert_problem(&both, StatusCode::BAD_REQUEST, "invalid_query", None);

    // Invalid sort / order / limit / cursor
    let r = send(&app, "GET", "/api/v1/watches?sort=nope", &[], None).await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_query", None);
    let r = send(&app, "GET", "/api/v1/watches?order=sideways", &[], None).await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_query", None);
    let r = send(&app, "GET", "/api/v1/watches?limit=0", &[], None).await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_query", None);
    let r = send(&app, "GET", "/api/v1/watches?limit=21", &[], None).await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_query", None);
    let r = send(&app, "GET", "/api/v1/watches?cursor=tampered!!!", &[], None).await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_cursor", None);
}

#[tokio::test]
async fn changes_filtering_sorting_and_cursor_pagination() {
    let db = test_db!();
    let app = router(
        make_state(db.pool.clone(), support::open_auth()),
        Vec::new(),
    );

    let w = send(
        &app,
        "POST",
        "/api/v1/watches",
        &[],
        Some(json!({ "name": "Site", "url": "https://site.example/", "interval_secs": 300 })),
    )
    .await;
    let watch_id = Uuid::parse_str(w.json["id"].as_str().unwrap()).unwrap();

    let t0 = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap();
    let mut prev_snap = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id,
            fetched_at: t0,
            status_code: Some(200),
            content: Some(("h0", "v0")),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let mut change_ids = Vec::new();
    for (i, sev) in ["low", "critical", "medium", "high"].iter().enumerate() {
        let ts = t0 + chrono::Duration::hours((i + 1) as i64);
        let snap = snapshots::insert(
            &db.pool,
            &NewSnapshot {
                watch_id,
                fetched_at: ts,
                status_code: Some(200),
                content: Some((&format!("h{}", i + 1), &format!("v{}", i + 1))),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let cid = changes::insert(
            &db.pool,
            &NewChange {
                watch_id,
                from_snapshot_id: prev_snap,
                to_snapshot_id: snap,
                created_at: ts,
                diff: "+x",
                added_lines: 1,
                removed_lines: 0,
                signals: &[],
                severity: sev,
                queue_ai: false,
                visual_diff_ref: None,
                visual_diff_bytes: 0,
                visual_change_pct: None,
            },
        )
        .await
        .unwrap();
        prev_snap = snap;
        change_ids.push(cid);
    }

    // Filter by severity
    let r = send(&app, "GET", "/api/v1/changes?severity=critical", &[], None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["items"].as_array().unwrap().len(), 1);
    assert_eq!(r.json["items"][0]["severity"], "critical");

    // Filter by since and until (hours 2 and 3 => critical & medium)
    let r = send(
        &app,
        "GET",
        "/api/v1/changes?since=2026-05-01T14:00:00Z&until=2026-05-01T15:00:00Z",
        &[],
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.json["items"].as_array().unwrap().len(), 2);

    // Sort by severity desc and asc with cursor pagination
    for (order, expected) in [
        ("desc", vec!["critical", "high", "medium", "low"]),
        ("asc", vec!["low", "medium", "high", "critical"]),
    ] {
        let mut sevs = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let uri = match &cursor {
                None => format!("/api/v1/changes?limit=2&sort=severity&order={order}"),
                Some(c) => {
                    format!("/api/v1/changes?limit=2&sort=severity&order={order}&cursor={c}")
                }
            };
            let r = send(&app, "GET", &uri, &[], None).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.text);
            for item in r.json["items"].as_array().unwrap() {
                sevs.push(item["severity"].as_str().unwrap().to_owned());
            }
            cursor = r.json["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(sevs, expected);
    }

    // Mismatched sort cursor rejected
    let p1 = send(
        &app,
        "GET",
        "/api/v1/changes?limit=1&sort=severity&order=desc",
        &[],
        None,
    )
    .await;
    let cur = p1.json["next_cursor"].as_str().unwrap();
    let bad = send(
        &app,
        "GET",
        &format!("/api/v1/changes?limit=1&sort=created_at&order=desc&cursor={cur}"),
        &[],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // Invalid filter / sort values
    for query in [
        "severity=urgent",
        "since=not-a-date",
        "until=nope",
        "sort=bogus",
        "order=sideways",
        "limit=0",
        "limit=21",
    ] {
        let r = send(&app, "GET", &format!("/api/v1/changes?{query}"), &[], None).await;
        assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_query", None);
    }
    let r = send(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch_id}/changes?cursor=bad!"),
        &[],
        None,
    )
    .await;
    assert_problem(&r, StatusCode::BAD_REQUEST, "invalid_cursor", None);
}

#[tokio::test]
async fn cursor_pagination_across_all_remaining_list_endpoints() {
    let db = test_db!();
    let open = router(
        make_state(db.pool.clone(), support::open_auth()),
        Vec::new(),
    );

    // 1. Channels: create 3, paginate by 2, reject cursor+offset, bad limit, bad cursor
    for i in 1..=3 {
        let r = send(
            &open,
            "POST",
            "/api/v1/channels",
            &[],
            Some(json!({
                "kind": "webhook",
                "name": format!("Hook {i}"),
                "url": format!("https://hooks.example/{i}"),
                "secret": "0123456789abcdef"
            })),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    }
    let p1 = send(&open, "GET", "/api/v1/channels?limit=2", &[], None).await;
    assert_eq!(p1.status, StatusCode::OK);
    assert_eq!(p1.json["total"], 3);
    assert_eq!(p1.json["items"].as_array().unwrap().len(), 2);
    let cur = p1.json["next_cursor"].as_str().unwrap();
    let p2 = send(
        &open,
        "GET",
        &format!("/api/v1/channels?limit=2&cursor={cur}"),
        &[],
        None,
    )
    .await;
    assert_eq!(p2.status, StatusCode::OK);
    assert_eq!(p2.json["items"].as_array().unwrap().len(), 1);
    assert!(p2.json["next_cursor"].is_null());
    let both = send(
        &open,
        "GET",
        &format!("/api/v1/channels?offset=1&cursor={cur}"),
        &[],
        None,
    )
    .await;
    assert_problem(&both, StatusCode::BAD_REQUEST, "invalid_query", None);
    let bad = send(&open, "GET", "/api/v1/channels?cursor=nope", &[], None).await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // 2. Tags: create 3, paginate by 2, palette preserved
    for name in ["Alpha", "Beta", "Gamma"] {
        let r = send(
            &open,
            "POST",
            "/api/v1/tags",
            &[],
            Some(json!({ "name": name })),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED);
    }
    let t1 = send(&open, "GET", "/api/v1/tags?limit=2", &[], None).await;
    assert_eq!(t1.status, StatusCode::OK);
    assert_eq!(t1.json["items"].as_array().unwrap().len(), 2);
    assert!(!t1.json["palette"].as_array().unwrap().is_empty());
    let tcur = t1.json["next_cursor"].as_str().unwrap();
    let t2 = send(
        &open,
        "GET",
        &format!("/api/v1/tags?limit=2&cursor={tcur}"),
        &[],
        None,
    )
    .await;
    assert_eq!(t2.status, StatusCode::OK);
    assert_eq!(t2.json["items"].as_array().unwrap().len(), 1);
    assert_eq!(t2.json["items"][0]["name"], "Gamma");
    assert!(t2.json["next_cursor"].is_null());
    let bad = send(&open, "GET", "/api/v1/tags?cursor=bad", &[], None).await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);
    let bad_lim = send(&open, "GET", "/api/v1/tags?limit=0", &[], None).await;
    assert_problem(&bad_lim, StatusCode::BAD_REQUEST, "invalid_query", None);

    // 3. Import jobs: run 3 dry-run bulk imports and paginate by 2
    for i in 1..=3 {
        let r = send(
            &open,
            "POST",
            "/api/v1/watches/bulk?dry_run=true",
            &[],
            Some(json!({ "content": format!("https://bulk{i}.example/") })),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    }
    let j1 = send(&open, "GET", "/api/v1/import/jobs?limit=2", &[], None).await;
    assert_eq!(j1.status, StatusCode::OK);
    assert_eq!(j1.json["items"].as_array().unwrap().len(), 2);
    let jcur = j1.json["next_cursor"].as_str().unwrap();
    let j2 = send(
        &open,
        "GET",
        &format!("/api/v1/import/jobs?limit=2&cursor={jcur}"),
        &[],
        None,
    )
    .await;
    assert_eq!(j2.status, StatusCode::OK);
    assert_eq!(j2.json["items"].as_array().unwrap().len(), 1);
    assert!(j2.json["next_cursor"].is_null());
    let bad = send(&open, "GET", "/api/v1/import/jobs?cursor=bad", &[], None).await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // 4. Deliveries + Snapshots on a watch/change
    let w = send(
        &open,
        "POST",
        "/api/v1/watches",
        &[],
        Some(json!({ "url": "https://deliv.example/", "interval_secs": 300 })),
    )
    .await;
    let watch_id = Uuid::parse_str(w.json["id"].as_str().unwrap()).unwrap();
    let ch_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM alert_channels WHERE workspace_id = $1 ORDER BY name")
            .bind(WorkspaceId::DEFAULT)
            .fetch_all(&db.pool)
            .await
            .unwrap();
    let t0 = Utc::now();
    let s1 = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id,
            fetched_at: t0,
            status_code: Some(200),
            content: Some(("a", "a")),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let s2 = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id,
            fetched_at: t0 + chrono::Duration::seconds(10),
            status_code: Some(200),
            content: Some(("b", "b")),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let change_id = changes::insert(
        &db.pool,
        &NewChange {
            watch_id,
            from_snapshot_id: s1,
            to_snapshot_id: s2,
            created_at: t0 + chrono::Duration::seconds(10),
            diff: "+b",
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
    .unwrap();
    for ch_id in &ch_ids {
        sqlx::query("INSERT INTO alert_deliveries (id, change_id, channel_id) VALUES ($1, $2, $3)")
            .bind(Uuid::new_v4())
            .bind(change_id)
            .bind(ch_id)
            .execute(&db.pool)
            .await
            .unwrap();
    }
    let d1 = send(
        &open,
        "GET",
        &format!("/api/v1/changes/{change_id}/deliveries?limit=2"),
        &[],
        None,
    )
    .await;
    assert_eq!(d1.status, StatusCode::OK);
    assert_eq!(d1.json["items"].as_array().unwrap().len(), 2);
    let dcur = d1.json["next_cursor"].as_str().unwrap();
    let d2 = send(
        &open,
        "GET",
        &format!("/api/v1/changes/{change_id}/deliveries?limit=2&cursor={dcur}"),
        &[],
        None,
    )
    .await;
    assert_eq!(d2.status, StatusCode::OK);
    assert_eq!(d2.json["items"].as_array().unwrap().len(), 1);
    assert!(d2.json["next_cursor"].is_null());
    let bad = send(
        &open,
        "GET",
        &format!("/api/v1/changes/{change_id}/deliveries?cursor=bad"),
        &[],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // Snapshots tampered cursor & limit bounds
    let bad = send(
        &open,
        "GET",
        &format!("/api/v1/watches/{watch_id}/snapshots?cursor=bad"),
        &[],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);
    let bad_lim = send(
        &open,
        "GET",
        &format!("/api/v1/watches/{watch_id}/snapshots?limit=21"),
        &[],
        None,
    )
    .await;
    assert_problem(&bad_lim, StatusCode::BAD_REQUEST, "invalid_query", None);

    // 5. Auth endpoints: /tokens, /members, /me/sessions
    let auth_app = router(
        make_state(
            db.pool.clone(),
            AuthConfig {
                mode: AuthMode::Password,
                ..Default::default()
            },
        ),
        Vec::new(),
    );
    let setup = send(
        &auth_app,
        "POST",
        "/api/v1/auth/setup",
        &[],
        Some(json!({
            "email": "owner@example.com",
            "password": "very-long-owner-password"
        })),
    )
    .await;
    assert_eq!(setup.status, StatusCode::OK, "{}", setup.text);
    let cookie = setup.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = setup.json["csrf_token"].as_str().unwrap().to_owned();

    // Create 3 tokens and paginate by 2
    for i in 1..=3 {
        let r = send(
            &auth_app,
            "POST",
            "/api/v1/tokens",
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
            Some(json!({ "name": format!("tok-{i}") })),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    }
    let tk1 = send(
        &auth_app,
        "GET",
        "/api/v1/tokens?limit=2",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(tk1.status, StatusCode::OK);
    assert_eq!(tk1.json["items"].as_array().unwrap().len(), 2);
    let tkcur = tk1.json["next_cursor"].as_str().unwrap();
    let tk2 = send(
        &auth_app,
        "GET",
        &format!("/api/v1/tokens?limit=2&cursor={tkcur}"),
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(tk2.status, StatusCode::OK);
    assert_eq!(tk2.json["items"].as_array().unwrap().len(), 1);
    assert!(tk2.json["next_cursor"].is_null());
    let bad = send(
        &auth_app,
        "GET",
        "/api/v1/tokens?cursor=bad",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // Add 2 more members (total 3) and paginate by 2
    for email in ["alice@example.com", "bob@example.com"] {
        let r = send(
            &auth_app,
            "POST",
            "/api/v1/members",
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
            Some(json!({
                "email": email,
                "role": "viewer",
                "password": "very-long-member-password"
            })),
        )
        .await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    }
    let m1 = send(
        &auth_app,
        "GET",
        "/api/v1/members?limit=2",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(m1.status, StatusCode::OK);
    assert_eq!(m1.json["items"].as_array().unwrap().len(), 2);
    let mcur = m1.json["next_cursor"].as_str().unwrap();
    let m2 = send(
        &auth_app,
        "GET",
        &format!("/api/v1/members?limit=2&cursor={mcur}"),
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_eq!(m2.status, StatusCode::OK);
    assert_eq!(m2.json["items"].as_array().unwrap().len(), 1);
    assert!(m2.json["next_cursor"].is_null());
    let bad = send(
        &auth_app,
        "GET",
        "/api/v1/members?cursor=bad",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);

    // Sessions tampered cursor & limit bounds
    let bad = send(
        &auth_app,
        "GET",
        "/api/v1/me/sessions?cursor=bad",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_problem(&bad, StatusCode::BAD_REQUEST, "invalid_cursor", None);
    let bad_lim = send(
        &auth_app,
        "GET",
        "/api/v1/me/sessions?limit=0",
        &[("cookie", &cookie)],
        None,
    )
    .await;
    assert_problem(&bad_lim, StatusCode::BAD_REQUEST, "invalid_query", None);
}

#[tokio::test]
async fn updating_script_allowlist_records_audit_entry() {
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
    let setup = send(
        &app,
        "POST",
        "/api/v1/auth/setup",
        &[],
        Some(json!({
            "email": "auditor@example.com",
            "password": "very-long-audit-password"
        })),
    )
    .await;
    assert_eq!(setup.status, StatusCode::OK);
    let user_id = Uuid::parse_str(setup.json["user"]["id"].as_str().unwrap()).unwrap();
    let cookie = setup.headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = setup.json["csrf_token"].as_str().unwrap().to_owned();
    let auth = [("cookie", cookie.as_str()), ("x-csrf-token", csrf.as_str())];

    let created = send(
        &app,
        "POST",
        "/api/v1/watches",
        &auth,
        Some(json!({
            "url": "https://audit.example/",
            "interval_secs": 300,
            "script_allowlist": ["cdn.example.com"]
        })),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let watch_id = Uuid::parse_str(created.json["id"].as_str().unwrap()).unwrap();

    // Unrelated update does NOT record an allowlist audit entry.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{watch_id}"),
        &auth,
        Some(json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_entries WHERE action = 'watch.script_allowlist_updated'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(count, 0);

    // Changing script_allowlist records an audit entry with previous and current values.
    let r = send(
        &app,
        "PATCH",
        &format!("/api/v1/watches/{watch_id}"),
        &auth,
        Some(json!({ "script_allowlist": ["cdn.example.com", "static.example.org"] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);

    let row: (
        String,
        String,
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
        Value,
    ) = sqlx::query_as(
        "SELECT action, target_type, target_id, workspace_id, actor_id, details \
         FROM audit_entries WHERE action = 'watch.script_allowlist_updated'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(row.0, "watch.script_allowlist_updated");
    assert_eq!(row.1, "watch");
    assert_eq!(row.2, Some(watch_id));
    assert_eq!(row.3, Some(WorkspaceId::DEFAULT.0));
    assert_eq!(row.4, Some(user_id));
    assert_eq!(row.5["previous"], json!(["cdn.example.com"]));
    assert_eq!(
        row.5["current"],
        json!(["cdn.example.com", "static.example.org"])
    );
}
