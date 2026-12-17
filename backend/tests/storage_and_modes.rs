//! Integration tests for Group 6:
//! - #168: Transparent zstd compression for bodies & diffs + lazy migration
//! - #171: Offloading large bodies to LocalObjectStore & S3ObjectStore + safe missing-object fallback + retention/delete cleanup
//! - #178: Streamed CSV/JSON change history export with filters & CSV formula-injection protection
//! - #210: RSS 2.0 and Atom 1.0 feed mode
//! - #211: Bounded-size and bounded-time PDF text extraction mode

mod support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::get;
use chrono::{TimeZone, Utc};
use http_body_util::BodyExt;
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router};
use lookout::config::{AnalysisConfig, DataConfig, FetchConfig, Secret, default_user_agent};
use lookout::db::WorkspaceId;
use lookout::db::audit::Actor;
use lookout::db::changes::{self, NewChange};
use lookout::db::snapshots::{self, NewSnapshot};
use lookout::db::watches;
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use lookout::pdf::PdfLimits;
use lookout::retention;
use lookout::storage::{
    self, BodyStorage, LocalObjectStore, ObjectBackendConfig, ObjectStore, S3Config, S3ObjectStore,
};
use lookout::worker::check::{self, Context, Outcome};
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, Stream, dictionary};
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use url::Url;
use uuid::Uuid;

fn fetcher() -> Fetcher {
    Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(5),
            max_body_bytes: 2 * 1024 * 1024,
            max_redirects: 5,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy::local(),
    )
    .unwrap()
}

fn app_with_data(pool: PgPool, data: DataConfig) -> Router {
    let state = AppState {
        pool,
        max_page_size: 200,
        previewer: Previewer::new(fetcher(), AnalysisConfig::default()),
        alerting: support::alerting(SsrfPolicy::local()),
        ai: Default::default(),
        data,
        auth: support::open_auth(),
    };
    router(state, Vec::new())
}

async fn send_raw(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(path);
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let resp = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

async fn create_watch(app: &Router, payload: Value) -> Uuid {
    let (status, _, bytes) = send_raw(app, "POST", "/api/v1/watches", Some(payload)).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let json: Value = serde_json::from_slice(&bytes).unwrap();
    json["id"].as_str().unwrap().parse().unwrap()
}

async fn run_check(pool: &PgPool, watch_id: Uuid, context: &Context) -> Outcome {
    sqlx::query("UPDATE watches SET next_check_at = now() - interval '1 minute', lease_until = NULL WHERE id = $1")
        .bind(watch_id)
        .execute(pool)
        .await
        .unwrap();
    let claimed = watches::claim_due(pool, 50, 300)
        .await
        .unwrap()
        .into_iter()
        .find(|w| w.id == watch_id)
        .expect("watch should be claimed");
    check::run(pool, &fetcher(), context, &claimed)
        .await
        .unwrap()
}

#[derive(Clone)]
struct FixtureResponse {
    content_type: String,
    body: Vec<u8>,
}

async fn fixture_server(initial: FixtureResponse) -> (String, Arc<Mutex<FixtureResponse>>) {
    let shared = Arc::new(Mutex::new(initial));
    let app = Router::new()
        .route(
            "/doc",
            get(|State(st): State<Arc<Mutex<FixtureResponse>>>| async move {
                let r = st.lock().unwrap().clone();
                (
                    [(header::CONTENT_TYPE, r.content_type)],
                    Bytes::from(r.body),
                )
            }),
        )
        .with_state(shared.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/doc"), shared)
}

fn fixture_pdf(pages: &[&str]) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let mut kids = Vec::new();
    for text in pages {
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 12.into()]),
                Operation::new("Td", vec![50.into(), 700.into()]),
                Operation::new("Tj", vec![Object::string_literal(*text)]),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "Contents" => content_id,
            "Resources" => resources_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        kids.push(page_id.into());
    }
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Kids" => kids,
            "Count" => pages.len() as i64,
        }),
    );
    let catalog_id = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog_id);
    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    buf
}

// ---------------------------------------------------------------------------
// #168: Transparent zstd compression + lazy migration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn zstd_compression_round_trip_and_lazy_migration() {
    let db = test_db!();
    let data = DataConfig {
        ssrf: SsrfPolicy::local(),
        ..DataConfig::default()
    };
    let app = app_with_data(db.pool.clone(), data.clone());

    let page_v1 = format!(
        "<html><body>{}</body></html>",
        "<p>Lookout repeated paragraph line for compression testing.</p>\n".repeat(40)
    );
    let page_v2 = page_v1.replace(
        "Lookout repeated paragraph line for compression testing.",
        "Lookout updated paragraph line for compression testing!",
    );
    let (url, fixture) = fixture_server(FixtureResponse {
        content_type: "text/html".into(),
        body: page_v1.as_bytes().to_vec(),
    })
    .await;

    let watch_id = create_watch(
        &app,
        json!({"name": "Compressed Watch", "url": url, "interval_secs": 300}),
    )
    .await;

    let ctx = Context {
        data: data.clone(),
        storage: data.storage.body_storage(),
        ..Context::default()
    };
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Baseline);

    fixture.lock().unwrap().body = page_v2.as_bytes().to_vec();
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Changed);

    // Verify stored rows use zstd compression in Postgres and are smaller than plain.
    let (snap_id, enc, plain, compressed_len): (Uuid, String, Option<String>, i32) =
        sqlx::query_as(
            "SELECT id, body_encoding, body, octet_length(body_compressed) \
             FROM snapshots WHERE watch_id = $1 ORDER BY fetched_at DESC LIMIT 1",
        )
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(enc, "zstd");
    assert!(plain.is_none());
    assert!(
        (compressed_len as usize) < page_v2.len() / 2,
        "expected strong zstd savings: {compressed_len} vs {}",
        page_v2.len()
    );

    let (change_id, diff_enc, diff_plain, diff_comp_len): (Uuid, String, Option<String>, i32) =
        sqlx::query_as(
            "SELECT id, diff_encoding, diff, octet_length(diff_compressed) \
             FROM changes WHERE watch_id = $1 LIMIT 1",
        )
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(diff_enc, "zstd");
    assert!(diff_plain.is_none());
    assert!(diff_comp_len > 0);

    // Transparent reads via API: snapshot body, change detail, and workspace export.
    let (status, _, body_bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{snap_id}/body"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let body_text = String::from_utf8(body_bytes).unwrap();
    assert!(body_text.contains("Lookout updated paragraph line"));

    let (status, _, change_bytes) =
        send_raw(&app, "GET", &format!("/api/v1/changes/{change_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let change_json: Value = serde_json::from_slice(&change_bytes).unwrap();
    assert!(
        change_json["diff"]
            .as_str()
            .unwrap()
            .contains("+<p>Lookout updated paragraph line")
    );

    // Backwards-compatible uncompressed existing rows + lazy compression batch.
    let legacy_body = "Legacy uncompressed body content\n".repeat(25);
    let legacy_snap_1 = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id,
            fetched_at: Utc::now() - chrono::Duration::minutes(10),
            status_code: Some(200),
            content: Some(("legacy-hash-1", &legacy_body)),
            ..NewSnapshot::default()
        },
    )
    .await
    .unwrap();
    let legacy_snap_2 = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id,
            fetched_at: Utc::now() - chrono::Duration::minutes(9),
            status_code: Some(200),
            content: Some(("legacy-hash-2", &legacy_body)),
            ..NewSnapshot::default()
        },
    )
    .await
    .unwrap();
    let legacy_diff = "--- before\n+++ after\n".to_owned() + &"-old line\n+new line\n".repeat(20);
    let legacy_change = changes::insert(
        &db.pool,
        &NewChange {
            watch_id,
            from_snapshot_id: legacy_snap_1,
            to_snapshot_id: legacy_snap_2,
            created_at: Utc::now() - chrono::Duration::minutes(9),
            diff: &legacy_diff,
            added_lines: 20,
            removed_lines: 20,
            signals: &[],
            severity: "low",
            queue_ai: false,
            visual_diff_ref: None,
            visual_diff_bytes: 0,
            visual_change_pct: None,
        },
    )
    .await
    .unwrap();

    // Legacy plain rows are readable before migration.
    let (status, _, bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{legacy_snap_1}/body"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(bytes).unwrap(), legacy_body);

    // Run lazy compression batch.
    let batch_report = storage::compress_plain_batch(&db.pool, 100).await.unwrap();
    assert_eq!(batch_report.snapshots_compressed, 2);
    assert_eq!(batch_report.changes_compressed, 1);
    assert!(batch_report.bytes_saved > 0);

    // Rows are now zstd in DB and still transparently readable.
    let enc_after: String = sqlx::query_scalar("SELECT body_encoding FROM snapshots WHERE id = $1")
        .bind(legacy_snap_1)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(enc_after, "zstd");

    let (status, _, bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{legacy_snap_1}/body"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(bytes).unwrap(), legacy_body);

    let (status, _, bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/changes/{legacy_change}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let ch: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(ch["diff"].as_str().unwrap(), legacy_diff);
}

// ---------------------------------------------------------------------------
// #171: Offload large bodies to LocalObjectStore & S3ObjectStore + fallback + cleanup
// ---------------------------------------------------------------------------

#[tokio::test]
async fn local_object_store_offload_missing_fallback_and_cleanup() {
    let db = test_db!();
    let dir = tempfile::tempdir().unwrap();
    let local_store: Arc<dyn ObjectStore> = Arc::new(LocalObjectStore::new(dir.path()));

    let mut data = DataConfig {
        ssrf: SsrfPolicy::local(),
        ..DataConfig::default()
    };
    data.storage.compress_bodies = true;
    data.storage.offload_threshold_bytes = 128;
    data.storage.backend = ObjectBackendConfig::Local {
        dir: dir.path().to_path_buf(),
    };
    data.storage.object_store = Some(local_store.clone());

    let app = app_with_data(db.pool.clone(), data.clone());
    let large_v1 = format!(
        "<html><body>{}</body></html>",
        "<p>Offloaded v1</p>\n".repeat(30)
    );
    let large_v2 = format!(
        "<html><body>{}</body></html>",
        "<p>Offloaded v2</p>\n".repeat(30)
    );
    let (url, fixture) = fixture_server(FixtureResponse {
        content_type: "text/html".into(),
        body: large_v1.as_bytes().to_vec(),
    })
    .await;

    let watch_id = create_watch(
        &app,
        json!({"name": "Offload Watch", "url": url, "interval_secs": 300}),
    )
    .await;

    let ctx = Context {
        data: data.clone(),
        storage: data.storage.body_storage(),
        ..Context::default()
    };
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Baseline);

    let (snap1_id, body_ref_1, body_inline, ref_bytes): (
        Uuid,
        Option<String>,
        Option<String>,
        i32,
    ) = sqlx::query_as(
        "SELECT id, body_ref, body, body_ref_bytes FROM snapshots WHERE watch_id = $1",
    )
    .bind(watch_id)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let key1 = body_ref_1.expect("body over threshold should offload");
    assert!(key1.starts_with("bodies/"));
    assert!(body_inline.is_none());
    assert!(ref_bytes > 0);
    assert!(local_store.exists(&key1).await.unwrap());

    // Transparent API read of offloaded body.
    let (status, _, bytes) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{snap1_id}/body"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8(bytes).unwrap().contains("Offloaded v1"));

    // Simulate missing object: API returns 404 safely, and next worker check still recovers.
    local_store.delete(&key1).await.unwrap();
    let (status, _, _) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{snap1_id}/body"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    fixture.lock().unwrap().body = large_v2.as_bytes().to_vec();
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Changed);

    let key2: String =
        sqlx::query_scalar("SELECT body_ref FROM snapshots WHERE watch_id = $1 AND id <> $2")
            .bind(watch_id)
            .bind(snap1_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(local_store.exists(&key2).await.unwrap());

    // Add an older, unreferenced expired snapshot to verify retention pruning deletes its object.
    let expired_prepared = data
        .storage
        .body_storage()
        .prepare_body(&"Expired offloaded snapshot body\n".repeat(20))
        .await;
    let expired_key = expired_prepared.object_ref.clone().unwrap();
    assert!(local_store.exists(&expired_key).await.unwrap());
    snapshots::insert_prepared(
        &db.pool,
        &NewSnapshot {
            watch_id,
            fetched_at: Utc::now() - chrono::Duration::days(120),
            status_code: Some(200),
            content: Some(("expired-hash", "placeholder")),
            ..NewSnapshot::default()
        },
        Some(&expired_prepared),
    )
    .await
    .unwrap();

    let report = retention::prune_with_store(
        &db.pool,
        retention::Policy::default(),
        100,
        false,
        Actor::INSTANCE,
        Some(local_store.as_ref()),
    )
    .await
    .unwrap();
    assert_eq!(report.snapshots, 1);
    assert!(
        !local_store.exists(&expired_key).await.unwrap(),
        "retention prune should remove offloaded object"
    );

    // Hard-deleting the watch removes all remaining offloaded objects.
    let (status, _, _) =
        send_raw(&app, "DELETE", &format!("/api/v1/watches/{watch_id}"), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        !local_store.exists(&key2).await.unwrap(),
        "watch hard delete should remove offloaded objects"
    );
}

type MockS3Bucket = Arc<Mutex<HashMap<String, Vec<u8>>>>;

async fn mock_s3() -> (Url, MockS3Bucket) {
    let db: MockS3Bucket = Arc::default();
    let app = Router::new()
        .route(
            "/{bucket}/{*key}",
            get(
                |State(db): State<MockS3Bucket>, Path((b, k)): Path<(String, String)>| async move {
                    match db.lock().unwrap().get(&format!("{b}/{k}")).cloned() {
                        Some(v) => (StatusCode::OK, Bytes::from(v)),
                        None => (StatusCode::NOT_FOUND, Bytes::new()),
                    }
                },
            )
            .put(
                |State(db): State<MockS3Bucket>,
                 Path((b, k)): Path<(String, String)>,
                 body: Bytes| async move {
                    db.lock().unwrap().insert(format!("{b}/{k}"), body.to_vec());
                    StatusCode::OK
                },
            )
            .delete(
                |State(db): State<MockS3Bucket>, Path((b, k)): Path<(String, String)>| async move {
                    db.lock().unwrap().remove(&format!("{b}/{k}"));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(db.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (Url::parse(&format!("http://{addr}")).unwrap(), db)
}

#[tokio::test]
async fn s3_object_store_offload_and_pending_delete_retry() {
    let db = test_db!();
    let (endpoint, bucket_data) = mock_s3().await;
    let s3_store: Arc<dyn ObjectStore> = Arc::new(
        S3ObjectStore::new(S3Config {
            endpoint: Some(endpoint),
            bucket: "lookout-bodies".into(),
            region: "us-east-1".into(),
            access_key: Secret::new("AKIAEXAMPLE"),
            secret_key: Secret::new("SECRETEXAMPLE"),
            force_path_style: true,
            prefix: Some("test".into()),
        })
        .unwrap(),
    );

    let mut data = DataConfig {
        ssrf: SsrfPolicy::local(),
        ..DataConfig::default()
    };
    data.storage.offload_threshold_bytes = 64;
    data.storage.object_store = Some(s3_store.clone());

    let app = app_with_data(db.pool.clone(), data.clone());
    let body = "<html><body>".to_owned() + &"S3 body content line\n".repeat(20) + "</body></html>";
    let (url, _) = fixture_server(FixtureResponse {
        content_type: "text/html".into(),
        body: body.as_bytes().to_vec(),
    })
    .await;
    let watch_id = create_watch(
        &app,
        json!({"name": "S3 Watch", "url": url, "interval_secs": 300}),
    )
    .await;
    let ctx = Context {
        data: data.clone(),
        storage: data.storage.body_storage(),
        ..Context::default()
    };
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Baseline);
    assert_eq!(bucket_data.lock().unwrap().len(), 1);

    let (snap_id, key): (Uuid, String) =
        sqlx::query_as("SELECT id, body_ref FROM snapshots WHERE watch_id = $1")
            .bind(watch_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // API reads transparently from S3.
    let (status, _, got) = send_raw(
        &app,
        "GET",
        &format!("/api/v1/snapshots/{snap_id}/body"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        String::from_utf8(got)
            .unwrap()
            .contains("S3 body content line")
    );

    // Simulate deletion when no object store is configured -> queued in pending_object_deletes,
    // then drained once the S3 store is back.
    storage::delete_objects(&db.pool, None, std::slice::from_ref(&key)).await;
    let pending: i64 = sqlx::query_scalar("SELECT count(*) FROM pending_object_deletes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(pending, 1);

    let drained = storage::drain_pending_deletes(&db.pool, Some(s3_store.as_ref()), 10)
        .await
        .unwrap();
    assert_eq!(drained, 1);
    assert!(bucket_data.lock().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// #178: Streamed CSV and JSON change history export with formula protection
// ---------------------------------------------------------------------------

#[tokio::test]
async fn change_history_export_csv_and_json_with_filters_and_formula_protection() {
    let db = test_db!();
    let app = app_with_data(
        db.pool.clone(),
        DataConfig {
            ssrf: SsrfPolicy::local(),
            ..DataConfig::default()
        },
    );

    let w1 = create_watch(
        &app,
        json!({"name": "=CMD|' /C calc'!A0", "url": "https://one.example/", "interval_secs": 300}),
    )
    .await;
    let w2 = create_watch(
        &app,
        json!({"name": "Benign Watch", "url": "https://two.example/", "interval_secs": 300}),
    )
    .await;

    let t1 = Utc.with_ymd_and_hms(2026, 5, 1, 10, 0, 0).unwrap();
    let t2 = Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0).unwrap();

    let s1a = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id: w1,
            fetched_at: t1 - chrono::Duration::minutes(5),
            status_code: Some(200),
            content: Some(("h1a", "old")),
            ..NewSnapshot::default()
        },
    )
    .await
    .unwrap();
    let s1b = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id: w1,
            fetched_at: t1,
            status_code: Some(200),
            content: Some(("h1b", "new")),
            ..NewSnapshot::default()
        },
    )
    .await
    .unwrap();
    let big_diff =
        "--- before\n+++ after\n".to_owned() + &"+injected line\n-removed line\n".repeat(15);
    changes::insert_with_storage(
        &db.pool,
        &NewChange {
            watch_id: w1,
            from_snapshot_id: s1a,
            to_snapshot_id: s1b,
            created_at: t1,
            diff: &big_diff,
            added_lines: 15,
            removed_lines: 15,
            signals: &[],
            severity: "high",
            queue_ai: false,
            visual_diff_ref: None,
            visual_diff_bytes: 0,
            visual_change_pct: None,
        },
        &BodyStorage::default(),
    )
    .await
    .unwrap();

    let s2a = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id: w2,
            fetched_at: t2 - chrono::Duration::minutes(5),
            status_code: Some(200),
            content: Some(("h2a", "a")),
            ..NewSnapshot::default()
        },
    )
    .await
    .unwrap();
    let s2b = snapshots::insert(
        &db.pool,
        &NewSnapshot {
            watch_id: w2,
            fetched_at: t2,
            status_code: Some(200),
            content: Some(("h2b", "b")),
            ..NewSnapshot::default()
        },
    )
    .await
    .unwrap();
    changes::insert(
        &db.pool,
        &NewChange {
            watch_id: w2,
            from_snapshot_id: s2a,
            to_snapshot_id: s2b,
            created_at: t2,
            diff: "@@ -1 +1 @@\n-a\n+b\n",
            added_lines: 1,
            removed_lines: 1,
            signals: &[],
            severity: "low",
            queue_ai: false,
            visual_diff_ref: None,
            visual_diff_bytes: 0,
            visual_change_pct: None,
        },
    )
    .await
    .unwrap();

    // 1. CSV export of all changes: verifies formula injection escaping & zstd diff decoding.
    let (status, headers, bytes) =
        send_raw(&app, "GET", "/api/v1/changes/export?format=csv", None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/csv")
    );
    assert!(
        headers[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .contains(".csv\"")
    );
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

    let mut rdr = csv::Reader::from_reader(bytes.as_slice());
    let csv_headers = rdr.headers().unwrap().clone();
    let name_col = csv_headers.iter().position(|h| h == "watch_name").unwrap();
    let diff_col = csv_headers.iter().position(|h| h == "diff").unwrap();
    let records: Vec<_> = rdr.records().map(|r| r.unwrap()).collect();
    assert_eq!(records.len(), 2);
    // Ordered newest first: w2 then w1.
    assert_eq!(&records[0][name_col], "Benign Watch");
    assert!(records[0][diff_col].starts_with("'@@ -1 +1 @@"));
    assert_eq!(
        &records[1][name_col], "'=CMD|' /C calc'!A0",
        "leading '=' must be escaped with single quote"
    );
    assert!(
        records[1][diff_col].starts_with("'--- before\n+++ after\n"),
        "leading '-' in decompressed diff must be escaped"
    );

    // 2. JSON export filtered by watch_id and date range.
    let (status, headers, bytes) = send_raw(
        &app,
        "GET",
        &format!(
            "/api/v1/changes/export?format=json&watch_id={w1}&since=2026-04-30T00:00:00Z&until=2026-05-02T00:00:00Z"
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("application/json")
    );
    let exported: Value = serde_json::from_slice(&bytes).unwrap();
    let list = exported["changes"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["watch_id"], w1.to_string());
    assert_eq!(list[0]["diff"], big_diff);

    // 3. include_diff=false omits diffs.
    let (status, _, bytes) = send_raw(
        &app,
        "GET",
        "/api/v1/changes/export?format=json&include_diff=false",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let exported: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(exported["changes"][0].get("diff").is_none());

    // 4. Invalid query parameters rejected cleanly with 400.
    let (status, _, _) = send_raw(&app, "GET", "/api/v1/changes/export?format=xml", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = send_raw(
        &app,
        "GET",
        "/api/v1/changes/export?since=2026-06-02T00:00:00Z&until=2026-05-01T00:00:00Z",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Unused import check helper
    let _ = WorkspaceId::DEFAULT;
}

// ---------------------------------------------------------------------------
// #210: RSS 2.0 & Atom 1.0 feed mode end-to-end
// ---------------------------------------------------------------------------

#[tokio::test]
async fn feed_mode_diffs_new_items_only_and_handles_missing_ids() {
    let db = test_db!();
    let data = DataConfig {
        ssrf: SsrfPolicy::local(),
        ..DataConfig::default()
    };
    let app = app_with_data(db.pool.clone(), data.clone());

    let rss_v1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>Releases</title>
  <lastBuildDate>Mon, 01 Jan 2026 00:00:00 GMT</lastBuildDate>
  <item><guid>v1</guid><title>Version 1</title><link>https://example.com/v1</link></item>
  <item><title>No Guid Item</title><link>https://example.com/no-guid</link></item>
</channel></rss>"#;

    let (url, fixture) = fixture_server(FixtureResponse {
        content_type: "application/rss+xml; charset=utf-8".into(),
        body: rss_v1.as_bytes().to_vec(),
    })
    .await;

    // HEAD is refused with extract_mode=feed.
    let (status, _, _) = send_raw(
        &app,
        "POST",
        "/api/v1/watches",
        Some(json!({
            "name": "Bad HEAD Feed",
            "url": url,
            "interval_secs": 300,
            "extract_mode": "feed",
            "request": {"method": "HEAD"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let watch_id = create_watch(
        &app,
        json!({
            "name": "RSS Feed",
            "url": url,
            "interval_secs": 300,
            "extract_mode": "feed"
        }),
    )
    .await;

    let ctx = Context {
        data: data.clone(),
        storage: data.storage.body_storage(),
        ..Context::default()
    };
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Baseline);

    // Reordered items + changed feed timestamp => Unchanged.
    fixture.lock().unwrap().body = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>Releases</title>
  <lastBuildDate>Tue, 02 Jan 2026 12:00:00 GMT</lastBuildDate>
  <item><title>No Guid Item</title><link>https://example.com/no-guid</link></item>
  <item><guid>v1</guid><title>Version 1</title><link>https://example.com/v1</link></item>
</channel></rss>"#
        .as_bytes()
        .to_vec();
    assert_eq!(
        run_check(&db.pool, watch_id, &ctx).await,
        Outcome::Unchanged
    );

    // Adding one item => Changed with exactly 1 added line and 0 removed.
    fixture.lock().unwrap().body = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel>
  <title>Releases</title>
  <item><guid>v1</guid><title>Version 1</title><link>https://example.com/v1</link></item>
  <item><title>No Guid Item</title><link>https://example.com/no-guid</link></item>
  <item><guid>v2</guid><title>Version 2</title><link>https://example.com/v2</link></item>
</channel></rss>"#
        .as_bytes()
        .to_vec();
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Changed);

    let (added, removed): (i32, i32) =
        sqlx::query_as("SELECT added_lines, removed_lines FROM changes WHERE watch_id = $1")
            .bind(watch_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!((added, removed), (1, 0));
}

// ---------------------------------------------------------------------------
// #211: Bounded PDF text extraction mode end-to-end
// ---------------------------------------------------------------------------

#[tokio::test]
async fn pdf_extract_mode_tracks_changes_and_enforces_limits() {
    let db = test_db!();
    let data = DataConfig {
        ssrf: SsrfPolicy::local(),
        ..DataConfig::default()
    };
    let app = app_with_data(db.pool.clone(), data.clone());

    let pdf_v1 = fixture_pdf(&["Policy Document v1", "Section A: Standard terms"]);
    let pdf_v2 = fixture_pdf(&["Policy Document v2", "Section A: Updated terms"]);

    let (url, fixture) = fixture_server(FixtureResponse {
        content_type: "application/pdf".into(),
        body: pdf_v1,
    })
    .await;

    let watch_id = create_watch(
        &app,
        json!({
            "name": "PDF Policy",
            "url": url,
            "interval_secs": 300,
            "extract_mode": "pdf"
        }),
    )
    .await;

    let ctx = Context {
        data: data.clone(),
        storage: data.storage.body_storage(),
        ..Context::default()
    };
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Baseline);

    // Same PDF again => Unchanged.
    assert_eq!(
        run_check(&db.pool, watch_id, &ctx).await,
        Outcome::Unchanged
    );

    // Updated PDF => Changed with readable text diff.
    fixture.lock().unwrap().body = pdf_v2;
    assert_eq!(run_check(&db.pool, watch_id, &ctx).await, Outcome::Changed);

    let change_id: Uuid = sqlx::query_scalar("SELECT id FROM changes WHERE watch_id = $1")
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let (status, _, bytes) =
        send_raw(&app, "GET", &format!("/api/v1/changes/{change_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let detail: Value = serde_json::from_slice(&bytes).unwrap();
    let diff = detail["diff"].as_str().unwrap();
    assert!(diff.contains("Policy Document v1"), "{diff}");
    assert!(diff.contains("Policy Document v2"), "{diff}");

    // Strict page cap fails the check gracefully and records an error snapshot.
    let tight_ctx = Context {
        analysis: AnalysisConfig {
            pdf: PdfLimits {
                max_pages: 1,
                ..PdfLimits::default()
            },
            ..AnalysisConfig::default()
        },
        data: data.clone(),
        storage: data.storage.body_storage(),
        ..Context::default()
    };
    assert_eq!(
        run_check(&db.pool, watch_id, &tight_ctx).await,
        Outcome::Error
    );
    let last_err: String = sqlx::query_scalar("SELECT last_error FROM watches WHERE id = $1")
        .bind(watch_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(
        last_err.contains("exceeding the limit of 1"),
        "unexpected error: {last_err}"
    );
}
