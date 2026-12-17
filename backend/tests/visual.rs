//! Integration tests for Epic 8: Visual & screenshot comparison (#97-#104).

mod support;

use crate::support::db::TestDb;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode, header};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use http_body_util::BodyExt;
use lookout::api::{self, AppState, preview::Previewer};
use lookout::config::{AnalysisConfig, DataConfig, FetchConfig, default_user_agent};
use lookout::db::WorkspaceId;
use lookout::db::audit::Actor;
use lookout::db::watches;
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use lookout::retention::{self, Policy};
use lookout::storage::{LocalObjectStore, ObjectBackendConfig, ObjectStore, StorageConfig};
use lookout::visual::diff::{RgbaImage, decode_png_rgba, encode_png_rgba};
use lookout::visual::{BrowserClient, ScreenshotStore, VisualConfig};
use lookout::worker::check::{self, Outcome};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;

fn make_png(
    width: u32,
    height: u32,
    bg: [u8; 4],
    rect: Option<(u32, u32, u32, u32, [u8; 4])>,
) -> Vec<u8> {
    let mut data = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height {
        for x in 0..width {
            let px = match rect {
                Some((rx, ry, rw, rh, fg)) if x >= rx && x < rx + rw && y >= ry && y < ry + rh => {
                    fg
                }
                _ => bg,
            };
            data.extend_from_slice(&px);
        }
    }
    encode_png_rgba(&RgbaImage {
        width,
        height,
        data,
    })
    .unwrap()
}

fn fetcher_local() -> Fetcher {
    Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(5),
            max_body_bytes: 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy::local(),
    )
    .unwrap()
}

async fn send_json(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    let body = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let res = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json)
}

async fn send_bytes(app: &Router, path: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, headers, bytes)
}

#[derive(Clone)]
struct MockSidecarState {
    mode: Arc<Mutex<SidecarMode>>,
    received: Arc<Mutex<Vec<Value>>>,
}

#[derive(Clone)]
enum SidecarMode {
    Ok { html: String, png: Vec<u8> },
    Fail503,
    InvalidSelector(String),
}

async fn spawn_mock_sidecar(initial: SidecarMode) -> (Url, MockSidecarState) {
    let state = MockSidecarState {
        mode: Arc::new(Mutex::new(initial)),
        received: Arc::new(Mutex::new(Vec::new())),
    };
    let app = Router::new()
        .route(
            "/render",
            post(
                |State(st): State<MockSidecarState>, Json(req): Json<Value>| async move {
                    st.received.lock().await.push(req.clone());
                    let mode = st.mode.lock().await.clone();
                    match mode {
                        SidecarMode::Ok { html, png } => {
                            let b64 = base64::engine::general_purpose::STANDARD.encode(png);
                            (
                                StatusCode::OK,
                                Json(json!({
                                    "html": html,
                                    "screenshot_png_base64": b64,
                                    "status_code": 200,
                                    "final_url": req["url"].as_str().unwrap_or("http://127.0.0.1/"),
                                    "content_type": "text/html; charset=utf-8",
                                    "masked_count": 1,
                                    "blocked_requests": 0,
                                    "duration_ms": 15,
                                    "truncated_height": false
                                })),
                            )
                        }
                        SidecarMode::Fail503 => (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({
                                "error": "pool_exhausted",
                                "message": "browser pool busy"
                            })),
                        ),
                        SidecarMode::InvalidSelector(sel) => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({
                                "error": "invalid_selector",
                                "message": format!("Invalid mask selectors: {sel}"),
                                "invalid_selectors": [sel]
                            })),
                        ),
                    }
                },
            ),
        )
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (Url::parse(&format!("http://{addr}")).unwrap(), state)
}

async fn spawn_plain_site(html: &'static str) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let app = Router::new().route(
        "/",
        axum::routing::get(move || {
            let h = hits_clone.clone();
            async move {
                h.fetch_add(1, Ordering::SeqCst);
                ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/"), hits)
}

fn build_app(pool: sqlx::PgPool, screenshot_dir: &std::path::Path) -> Router {
    let mut storage = StorageConfig {
        backend: ObjectBackendConfig::Local {
            dir: screenshot_dir.to_path_buf(),
        },
        ..StorageConfig::default()
    };
    storage.init().unwrap();
    let data = DataConfig {
        ssrf: SsrfPolicy::local(),
        storage,
        visual: VisualConfig {
            screenshot_dir: Some(screenshot_dir.to_path_buf()),
            ..VisualConfig::default()
        },
        ..DataConfig::default()
    };
    let state = AppState {
        pool,
        max_page_size: 200,
        previewer: Previewer::new(fetcher_local(), AnalysisConfig::default()),
        alerting: support::alerting(SsrfPolicy::local()),
        ai: Default::default(),
        data,
        auth: support::open_auth(),
    };
    api::router(state, Vec::new())
}

#[tokio::test]
async fn browser_render_visual_diff_signal_endpoints_and_retention() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn ObjectStore> = Arc::new(LocalObjectStore::new(tmp.path()));
    let screenshot_store = ScreenshotStore::new(store.clone());

    let baseline_png = make_png(100, 100, [255, 255, 255, 255], None);
    // 0.25% pixel shift (below 1.0% threshold).
    let tiny_shift_png = make_png(
        100,
        100,
        [255, 255, 255, 255],
        Some((10, 10, 5, 5, [0, 0, 0, 255])),
    );
    // 25% region change (above 1.0% threshold) with IDENTICAL HTML text!
    let swapped_banner_png = make_png(
        100,
        100,
        [255, 255, 255, 255],
        Some((0, 0, 50, 50, [20, 20, 20, 255])),
    );

    let rendered_html = "<!doctype html><html><body><h1>SPA Rendered</h1></body></html>".to_owned();
    let (sidecar_url, sidecar) = spawn_mock_sidecar(SidecarMode::Ok {
        html: rendered_html.clone(),
        png: baseline_png.clone(),
    })
    .await;
    let (site_url, _site_hits) = spawn_plain_site("<html><body>Static shell</body></html>").await;

    let app = build_app(db.pool.clone(), tmp.path());

    // Invalid mask selector must be rejected with 400 (never ignored silently, #100).
    let (status, err) = send_json(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({
            "url": site_url,
            "interval_secs": 300,
            "render_mode": "browser",
            "mask_selectors": ["div..invalid[[["]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{err}");
    assert!(err["details"]["fields"]["mask_selectors"].is_string());

    // Create browser watch with custom viewport, wait_until, threshold, and mask_selectors.
    let (status, created) = send_json(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({
            "name": "SPA Watch",
            "url": site_url,
            "interval_secs": 300,
            "render_mode": "browser",
            "viewport_width": 1440,
            "viewport_height": 900,
            "wait_until": "load",
            "visual_threshold_pct": 1.0,
            "mask_selectors": [".carousel", "#cookie-banner"]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let watch_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();
    assert_eq!(created["render_mode"], "browser");
    assert_eq!(created["viewport_width"], 1440);
    assert_eq!(created["viewport_height"], 900);
    assert_eq!(created["wait_until"], "load");
    assert_eq!(created["visual_threshold_pct"], 1.0);
    assert_eq!(
        created["mask_selectors"],
        json!([".carousel", "#cookie-banner"])
    );

    let browser_client = BrowserClient::new(sidecar_url, Duration::from_secs(10), 2).unwrap();
    let ctx = check::Context {
        analysis: AnalysisConfig::default(),
        data: DataConfig {
            ssrf: SsrfPolicy::local(),
            ..DataConfig::default()
        },
        keys: None,
        storage: Default::default(),
        browser: Some(browser_client),
        screenshots: Some(screenshot_store),
    };

    // Helper to force due and claim the watch.
    let claim_one = || async {
        watches::check_now(&db.pool, WorkspaceId::DEFAULT, watch_id)
            .await
            .unwrap();
        let claimed = watches::claim_due(&db.pool, 10, 60).await.unwrap();
        claimed.into_iter().find(|w| w.id == watch_id).unwrap()
    };

    // 1. Baseline check via browser sidecar.
    let claimed = claim_one().await;
    let out = check::run(&db.pool, &fetcher_local(), &ctx, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Baseline);

    // Verify sidecar received the exact viewport, wait_until, and mask_selectors (#97, #100).
    let reqs = sidecar.received.lock().await;
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["viewport"]["width"], 1440);
    assert_eq!(reqs[0]["viewport"]["height"], 900);
    assert_eq!(reqs[0]["wait_until"], "load");
    assert_eq!(
        reqs[0]["mask_selectors"],
        json!([".carousel", "#cookie-banner"])
    );
    drop(reqs);

    // Verify rendered HTML replaced raw HTTP HTML (#97) and screenshot endpoint serves PNG (#98).
    let (status, snaps) = send_json(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch_id}/snapshots"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let snap1_id = snaps["items"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(snaps["items"][0]["render_mode"], "browser");
    assert_eq!(snaps["items"][0]["has_screenshot"], true);

    let (status, _, body_bytes) =
        send_bytes(&app, &format!("/api/v1/snapshots/{snap1_id}/body")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&body_bytes).contains("SPA Rendered"));

    let (status, headers, png_bytes) =
        send_bytes(&app, &format!("/api/v1/snapshots/{snap1_id}/screenshot")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(png_bytes, baseline_png);

    // 2. Tiny 0.25% visual shift with unchanged HTML -> suppressed by 1.0% threshold (#99).
    *sidecar.mode.lock().await = SidecarMode::Ok {
        html: rendered_html.clone(),
        png: tiny_shift_png,
    };
    let claimed = claim_one().await;
    let out = check::run(&db.pool, &fetcher_local(), &ctx, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Unchanged);

    // 3. 25% visual change with IDENTICAL HTML -> recorded as Changed with `visual_change` signal (#99, #104)!
    *sidecar.mode.lock().await = SidecarMode::Ok {
        html: rendered_html.clone(),
        png: swapped_banner_png,
    };
    let claimed = claim_one().await;
    let out = check::run(&db.pool, &fetcher_local(), &ctx, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Changed);

    let (status, changes_json) = send_json(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch_id}/changes"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(changes_json["items"].as_array().unwrap().len(), 1);
    let change_id = changes_json["items"][0]["id"].as_str().unwrap().to_owned();
    let pct = changes_json["items"][0]["visual_change_pct"]
        .as_f64()
        .unwrap();
    assert!((pct - 25.0).abs() < 0.1, "expected ~25%, got {pct}");

    let (status, detail) =
        send_json(&app, "GET", &format!("/api/v1/changes/{change_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["severity"], "medium");
    assert_eq!(detail["has_visual_diff"], true);
    assert_eq!(detail["from_has_screenshot"], true);
    assert_eq!(detail["to_has_screenshot"], true);
    assert_eq!(detail["to_render_mode"], "browser");
    assert_eq!(detail["watch_render_mode"], "browser");
    let signals = detail["signals"].as_array().unwrap();
    assert!(
        signals
            .iter()
            .any(|s| s["rule_id"] == "visual_change" && s["severity"] == "medium"),
        "expected visual_change signal: {signals:?}"
    );

    // Visual diff endpoint returns valid highlighted PNG.
    let (status, headers, diff_bytes) =
        send_bytes(&app, &format!("/api/v1/changes/{change_id}/visual-diff")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    let decoded = decode_png_rgba(&diff_bytes).unwrap();
    assert_eq!((decoded.width, decoded.height), (100, 100));

    // 4. Retention cleanup deletes screenshots & visual diff images from object storage (#98).
    let (shot_ref, diff_ref): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT s.screenshot_ref, c.visual_diff_ref \
         FROM changes c JOIN snapshots s ON s.id = c.from_snapshot_id \
         WHERE c.id = $1",
    )
    .bind(Uuid::parse_str(&change_id).unwrap())
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let shot_key = shot_ref.unwrap();
    let diff_key = diff_ref.unwrap();
    assert!(store.exists(&shot_key).await.unwrap());
    assert!(store.exists(&diff_key).await.unwrap());

    // Delete the watch via API and verify its screenshot & visual diff objects are removed (#98).
    let (status, _) = send_json(&app, "DELETE", &format!("/api/v1/watches/{watch_id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        !store.exists(&shot_key).await.unwrap(),
        "screenshot object should be deleted on watch delete"
    );
    assert!(
        !store.exists(&diff_key).await.unwrap(),
        "visual diff object should be deleted on watch delete"
    );
}

#[tokio::test]
async fn sidecar_failure_and_disabled_fall_back_to_plain_http_and_record_degraded_reason() {
    let Some(db) = TestDb::new().await else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn ObjectStore> = Arc::new(LocalObjectStore::new(tmp.path()));
    let screenshot_store = ScreenshotStore::new(store.clone());

    let (site_url, site_hits) = spawn_plain_site("<html><body>Plain HTTP Body</body></html>").await;
    let (sidecar_url, sidecar) = spawn_mock_sidecar(SidecarMode::Fail503).await;
    let app = build_app(db.pool.clone(), tmp.path());

    let (status, created) = send_json(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({
            "name": "Fallback Watch",
            "url": site_url,
            "interval_secs": 300,
            "render_mode": "browser"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let watch_id = Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

    // Case A: sidecar returns 503 -> falls back cleanly to plain HTTP (#102).
    let ctx_503 = check::Context {
        analysis: AnalysisConfig::default(),
        data: DataConfig {
            ssrf: SsrfPolicy::local(),
            ..DataConfig::default()
        },
        keys: None,
        storage: Default::default(),
        browser: Some(BrowserClient::new(sidecar_url, Duration::from_secs(10), 2).unwrap()),
        screenshots: Some(screenshot_store.clone()),
    };

    watches::check_now(&db.pool, WorkspaceId::DEFAULT, watch_id)
        .await
        .unwrap();
    let claimed = watches::claim_due(&db.pool, 10, 60)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.id == watch_id)
        .unwrap();
    let out = check::run(&db.pool, &fetcher_local(), &ctx_503, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Baseline);
    assert_eq!(site_hits.load(Ordering::SeqCst), 1);

    let (_, watch_json) =
        send_json(&app, "GET", &format!("/api/v1/watches/{watch_id}"), None).await;
    let fallback_reason = watch_json["last_render_fallback_reason"].as_str().unwrap();
    assert!(
        fallback_reason.contains("503") && fallback_reason.contains("plain HTTP"),
        "{fallback_reason}"
    );

    let (_, snaps) = send_json(
        &app,
        "GET",
        &format!("/api/v1/watches/{watch_id}/snapshots"),
        None,
    )
    .await;
    assert_eq!(snaps["items"][0]["render_mode"], "http");
    assert_eq!(snaps["items"][0]["has_screenshot"], false);
    assert!(
        snaps["items"][0]["render_fallback_reason"]
            .as_str()
            .unwrap()
            .contains("503")
    );

    // Case B: sidecar recovers -> degraded reason clears automatically!
    *sidecar.mode.lock().await = SidecarMode::Ok {
        html: "<html><body>Plain HTTP Body</body></html>".into(),
        png: make_png(20, 20, [200, 200, 200, 255], None),
    };
    watches::check_now(&db.pool, WorkspaceId::DEFAULT, watch_id)
        .await
        .unwrap();
    let claimed = watches::claim_due(&db.pool, 10, 60)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.id == watch_id)
        .unwrap();
    let out = check::run(&db.pool, &fetcher_local(), &ctx_503, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Unchanged);

    let (_, watch_after) =
        send_json(&app, "GET", &format!("/api/v1/watches/{watch_id}"), None).await;
    assert!(
        watch_after["last_render_fallback_reason"].is_null(),
        "fallback reason should clear once browser render succeeds"
    );

    // Case C: sidecar disabled (`browser: None`) -> falls back cleanly with disabled reason.
    let ctx_disabled = check::Context {
        browser: None,
        ..ctx_503.clone()
    };
    watches::check_now(&db.pool, WorkspaceId::DEFAULT, watch_id)
        .await
        .unwrap();
    let claimed = watches::claim_due(&db.pool, 10, 60)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.id == watch_id)
        .unwrap();
    let out = check::run(&db.pool, &fetcher_local(), &ctx_disabled, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Unchanged);
    let (_, watch_disabled) =
        send_json(&app, "GET", &format!("/api/v1/watches/{watch_id}"), None).await;
    assert!(
        watch_disabled["last_render_fallback_reason"]
            .as_str()
            .unwrap()
            .contains("not configured")
    );

    // Case D: retention prune removes expired screenshot & visual diff objects (#98).
    let (shot_key, shot_len) = screenshot_store
        .put_png(make_png(10, 10, [0, 0, 0, 255], None))
        .await
        .unwrap();
    let (diff_key, diff_len) = screenshot_store
        .put_png(make_png(10, 10, [255, 0, 0, 255], None))
        .await
        .unwrap();
    let old_time = chrono::Utc::now() - chrono::Duration::days(120);
    let s_old = lookout::db::snapshots::insert(
        &db.pool,
        &lookout::db::snapshots::NewSnapshot {
            watch_id,
            fetched_at: old_time,
            status_code: Some(200),
            content: Some(("old_h", "old body")),
            render_mode: Some("browser"),
            screenshot_ref: Some(shot_key.as_str()),
            screenshot_bytes: shot_len,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let s_old2 = lookout::db::snapshots::insert(
        &db.pool,
        &lookout::db::snapshots::NewSnapshot {
            watch_id,
            fetched_at: old_time + chrono::Duration::minutes(1),
            status_code: Some(200),
            content: Some(("old_h2", "old body 2")),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let old_change = lookout::db::changes::insert(
        &db.pool,
        &lookout::db::changes::NewChange {
            watch_id,
            from_snapshot_id: s_old,
            to_snapshot_id: s_old2,
            created_at: old_time + chrono::Duration::minutes(1),
            diff: "-a\n+b\n",
            added_lines: 1,
            removed_lines: 1,
            signals: &[],
            severity: "low",
            queue_ai: false,
            visual_diff_ref: Some(diff_key.as_str()),
            visual_diff_bytes: diff_len,
            visual_change_pct: Some(5.0),
        },
    )
    .await
    .unwrap();
    lookout::db::changes::mark_reviewed(&db.pool, WorkspaceId::DEFAULT, old_change, None)
        .await
        .unwrap();

    let report = retention::prune_with_stores(
        &db.pool,
        Policy {
            days: 30,
            snapshots: 200,
            errors_days: 30,
            deliveries_days: 30,
            audit_days: 365,
        },
        100,
        false,
        Actor::INSTANCE,
        None,
        Some(store.as_ref()),
    )
    .await
    .unwrap();
    assert!(report.changes >= 1 && report.snapshots >= 1);
    assert!(!store.exists(shot_key.as_str()).await.unwrap());
    assert!(!store.exists(diff_key.as_str()).await.unwrap());

    // Case E: sidecar invalid selector error fails the check explicitly (#100).
    *sidecar.mode.lock().await = SidecarMode::InvalidSelector("bad[sel".into());
    watches::check_now(&db.pool, WorkspaceId::DEFAULT, watch_id)
        .await
        .unwrap();
    let claimed = watches::claim_due(&db.pool, 10, 60)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.id == watch_id)
        .unwrap();
    let out = check::run(&db.pool, &fetcher_local(), &ctx_503, &claimed)
        .await
        .unwrap();
    assert_eq!(out, Outcome::Error);
}
