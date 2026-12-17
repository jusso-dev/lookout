//! End-to-end CLI tests for `lookoutctl` against a local mock API server (#126).

use std::process::Command;

use axum::Router;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lookoutctl"))
}

async fn start_mock_server() -> (String, tokio::task::JoinHandle<()>) {
    let watch_id = Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap();
    let change_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();

    let app = Router::new()
        .route(
            "/api/v1/watches",
            get(move |headers: HeaderMap| async move {
                assert_eq!(
                    headers.get(header::AUTHORIZATION).unwrap(),
                    "Bearer lk_test_secret"
                );
                axum::Json(json!({
                    "items": [{
                        "id": watch_id,
                        "name": "Example Site",
                        "url": "https://example.com/",
                        "interval_secs": 300,
                        "enabled": true,
                        "unreviewed_count": 2
                    }],
                    "total": 1,
                    "next_cursor": null
                }))
            })
            .post(move |headers: HeaderMap, axum::Json(body): axum::Json<Value>| async move {
                assert_eq!(
                    headers.get(header::AUTHORIZATION).unwrap(),
                    "Bearer lk_test_secret"
                );
                assert_eq!(headers.get("idempotency-key").unwrap(), "idem-1");
                (
                    StatusCode::CREATED,
                    [(header::ETAG, "\"etag-abc\"")],
                    axum::Json(json!({
                        "id": watch_id,
                        "name": body.get("name").and_then(Value::as_str).unwrap_or("example.com"),
                        "url": body["url"],
                        "interval_secs": body["interval_secs"],
                        "enabled": body.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                        "unreviewed_count": 0
                    })),
                )
            }),
        )
        .route(
            "/api/v1/watches/{id}/check",
            post(|| async { StatusCode::ACCEPTED }),
        )
        .route(
            "/api/v1/watches/{id}",
            delete(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/api/v1/changes",
            get(move || async move {
                axum::Json(json!({
                    "items": [{
                        "id": change_id,
                        "watch_id": watch_id,
                        "watch_name": "Example Site",
                        "watch_url": "https://example.com/",
                        "created_at": "2026-12-17T10:00:00Z",
                        "severity": "high",
                        "signal_count": 1,
                        "added_lines": 5,
                        "removed_lines": 2,
                        "reviewed_at": null
                    }],
                    "next_cursor": null
                }))
            }),
        )
        .route(
            "/api/v1/changes/{id}",
            get(move |axum::extract::Path(id): axum::extract::Path<Uuid>| async move {
                if id != change_id {
                    return (
                        StatusCode::NOT_FOUND,
                        [(header::CONTENT_TYPE, "application/problem+json")],
                        axum::Json(json!({
                            "type": "https://lookout.dev/problems/not_found",
                            "title": "Not found",
                            "status": 404,
                            "detail": "change not found",
                            "request_id": "req-404",
                            "code": "not_found"
                        })),
                    )
                        .into_response();
                }
                axum::Json(json!({
                    "id": change_id,
                    "watch_id": watch_id,
                    "watch_name": "Example Site",
                    "watch_url": "https://example.com/",
                    "created_at": "2026-12-17T10:00:00Z",
                    "severity": "high",
                    "added_lines": 5,
                    "removed_lines": 2,
                    "reviewed_at": null,
                    "diff": "+new line\n-old line\n"
                }))
                .into_response()
            }),
        )
        .route(
            "/api/v1/export",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    r#"{"schema_version":1,"watches":[]}"#,
                )
            }),
        )
        .route(
            "/api/v1/import",
            post(|| async {
                (
                    StatusCode::OK,
                    axum::Json(json!({
                        "id": "33333333-3333-4333-8333-333333333333",
                        "source": "lookout",
                        "dry_run": true,
                        "conflict_policy": "skip",
                        "summary": { "created": 1, "updated": 0, "skipped": 0, "failed": 0 }
                    })),
                )
            }),
        )
        .route(
            "/api/v1/events",
            get(move || async move {
                let body = format!(
                    ": heartbeat\n\nid: 7\nevent: change\ndata: {}\n\n",
                    json!({
                        "id": change_id,
                        "watch_id": watch_id,
                        "watch_name": "Example Site",
                        "watch_url": "https://example.com/",
                        "created_at": "2026-12-17T10:00:00Z",
                        "severity": "critical",
                        "signal_count": 2,
                        "added_lines": 10,
                        "removed_lines": 1
                    })
                );
                ([(header::CONTENT_TYPE, "text/event-stream")], body)
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_json_table_config_and_errors() {
    let (base, server) = start_mock_server().await;
    let dir = tempfile::tempdir().unwrap();
    let token_file = dir.path().join("token");
    std::fs::write(&token_file, "lk_test_secret\n").unwrap();

    // 1. watch list (table + json) using LOOKOUT_URL + LOOKOUT_TOKEN_FILE
    let out = bin()
        .args(["watch", "list"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN_FILE", &token_file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("Example Site"), "{stdout}");
    assert!(
        stdout.contains("ID") && stdout.contains("INTERVAL"),
        "{stdout}"
    );

    let out_json = bin()
        .args(["--output", "json", "watch", "list"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN_FILE", &token_file)
        .output()
        .unwrap();
    assert!(out_json.status.success());
    let parsed: Value = serde_json::from_slice(&out_json.stdout).unwrap();
    assert_eq!(parsed["total"], 1);

    // 2. watch add with idempotency key
    let add = bin()
        .args([
            "watch",
            "add",
            "https://example.com/",
            "--name",
            "My Watch",
            "--interval",
            "300",
            "--idempotency-key",
            "idem-1",
        ])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    let add_out = String::from_utf8(add.stdout).unwrap();
    assert!(
        add_out.contains("My Watch") && add_out.contains("\"etag-abc\""),
        "{add_out}"
    );

    // 3. watch check and watch remove
    let chk = bin()
        .args([
            "--output",
            "json",
            "watch",
            "check",
            "11111111-1111-4111-8111-111111111111",
        ])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(chk.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&chk.stdout).unwrap()["queued"],
        true
    );

    let rm = bin()
        .args(["watch", "remove", "11111111-1111-4111-8111-111111111111"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(rm.status.success());

    // 4. change list, change show, and 404 problem+json error
    let clist = bin()
        .args(["change", "list"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(clist.status.success());
    assert!(String::from_utf8(clist.stdout).unwrap().contains("high"));

    let cshow = bin()
        .args(["change", "show", "22222222-2222-4222-8222-222222222222"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(cshow.status.success());
    let cshow_out = String::from_utf8(cshow.stdout).unwrap();
    assert!(cshow_out.contains("+new line"), "{cshow_out}");

    let missing = bin()
        .args(["change", "show", "99999999-9999-4999-8999-999999999999"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(!missing.status.success());
    let err_text = String::from_utf8(missing.stderr).unwrap();
    assert!(
        err_text.contains("404 not_found") && err_text.contains("req-404"),
        "{err_text}"
    );

    // 5. export -> file and import --dry-run
    let export_path = dir.path().join("export.json");
    let exp = bin()
        .args(["export", "--file", export_path.to_str().unwrap()])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(
        exp.status.success(),
        "{}",
        String::from_utf8_lossy(&exp.stderr)
    );
    let exported = std::fs::read_to_string(&export_path).unwrap();
    assert!(exported.contains("\"schema_version\":1"), "{exported}");

    let imp = bin()
        .args([
            "--output",
            "json",
            "import",
            export_path.to_str().unwrap(),
            "--dry-run",
        ])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(
        imp.status.success(),
        "{}",
        String::from_utf8_lossy(&imp.stderr)
    );
    let imp_json: Value = serde_json::from_slice(&imp.stdout).unwrap();
    assert_eq!(imp_json["summary"]["created"], 1);

    // 6. SSE events stream (--max-events 1)
    let ev = bin()
        .args(["--output", "json", "events", "--max-events", "1"])
        .env("LOOKOUT_URL", &base)
        .env("LOOKOUT_TOKEN", "lk_test_secret")
        .output()
        .unwrap();
    assert!(
        ev.status.success(),
        "{}",
        String::from_utf8_lossy(&ev.stderr)
    );
    let ev_json: Value = serde_json::from_slice(&ev.stdout).unwrap();
    assert_eq!(ev_json["seq"], "7");
    assert_eq!(ev_json["change"]["severity"], "critical");

    // 7. Config file mode 0644 emits warning on stderr
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let cfg = dir.path().join("config.toml");
        std::fs::write(
            &cfg,
            format!("url = \"{base}\"\ntoken = \"lk_test_secret\"\n"),
        )
        .unwrap();
        std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o644)).unwrap();
        let warn_out = bin()
            .args(["--config", cfg.to_str().unwrap(), "watch", "list"])
            .env_remove("LOOKOUT_URL")
            .env_remove("LOOKOUT_TOKEN")
            .env_remove("LOOKOUT_TOKEN_FILE")
            .output()
            .unwrap();
        assert!(warn_out.status.success());
        let stderr = String::from_utf8(warn_out.stderr).unwrap();
        assert!(stderr.contains("0600"), "{stderr}");
    }

    server.abort();
}
