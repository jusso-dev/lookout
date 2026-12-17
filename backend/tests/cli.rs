//! The `lookout` binary: subcommands, `--help` and `healthcheck`.

mod support;

use std::process::Command;

use support::fixture::{FixtureServer, Step};

fn lookout() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lookout"))
}

#[test]
fn every_subcommand_has_help() {
    for sub in [
        "serve",
        "worker",
        "migrate",
        "healthcheck",
        "reset-password",
        "admin",
    ] {
        let out = lookout().args([sub, "--help"]).output().unwrap();
        assert!(out.status.success(), "{sub} --help failed");
        assert!(String::from_utf8_lossy(&out.stdout).contains("Usage: lookout"));
    }
}

#[test]
fn missing_database_url_fails_with_variable_name() {
    let out = lookout()
        .arg("migrate")
        .env_remove("DATABASE_URL")
        .env_remove("DATABASE_URL_FILE")
        .env("LOOKOUT_LOG_FORMAT", "text")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("DATABASE_URL is required"), "{stdout}");
}

#[test]
fn production_guard_refuses_default_password() {
    let out = lookout()
        .arg("serve")
        .env("LOOKOUT_ENV", "production")
        .env(
            "DATABASE_URL",
            "postgres://lookout:changeme@127.0.0.1:1/lookout",
        )
        .env("LOOKOUT_LOG_FORMAT", "json")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("refusing to start"), "{stdout}");
    assert!(
        !stdout.contains("changeme"),
        "password must not be logged: {stdout}"
    );
}

#[tokio::test]
async fn healthcheck_exit_codes() {
    let server = FixtureServer::start().await;
    server.script(
        "/healthz",
        [Step::new(200, "application/json", r#"{"status":"ok"}"#)],
    );
    server.script("/down", [Step::status(503)]);

    let run = |path: &str| {
        let url = server.url(path).to_string();
        tokio::task::spawn_blocking(move || {
            lookout()
                .args(["healthcheck", "--url", &url, "--timeout", "2"])
                .output()
                .unwrap()
        })
    };
    assert!(run("/healthz").await.unwrap().status.success());
    let down = run("/down").await.unwrap();
    assert_eq!(down.status.code(), Some(1));

    // Nothing listening.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let out = lookout()
        .args([
            "healthcheck",
            "--url",
            &format!("http://127.0.0.1:{port}/healthz"),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("unhealthy"));
}

#[test]
fn auth_none_is_refused_on_a_public_bind() {
    let out = lookout()
        .arg("serve")
        .env(
            "DATABASE_URL",
            "postgres://lookout:Str0ng-pw@127.0.0.1:1/lookout",
        )
        .env("LOOKOUT_AUTH_MODE", "none")
        .env("LOOKOUT_BIND", "0.0.0.0:0")
        .env_remove("LOOKOUT_ALLOW_INSECURE")
        .env("LOOKOUT_LOG_FORMAT", "json")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("LOOKOUT_ALLOW_INSECURE=true"), "{stdout}");
}

#[tokio::test]
async fn reset_password_sets_a_new_password_and_unlocks() {
    use std::io::Write;
    let db = test_db!();
    let old = lookout::auth::hash_password(&lookout::auth::random_secret()).await;
    let new_password = lookout::auth::random_secret();
    sqlx::query("INSERT INTO users (id, email, password_hash) VALUES (gen_random_uuid(), 'o@example.com', $1)")
        .bind(&old)
        .execute(&db.pool)
        .await
        .unwrap();
    let key = lookout::auth::email_key("o@example.com");
    sqlx::query("INSERT INTO login_throttle (key, failures, locked_until) VALUES ($1, 10, now() + interval '1 hour')")
        .bind(&key)
        .execute(&db.pool)
        .await
        .unwrap();
    let url = db.url.clone();
    let stdin_line = format!("{new_password}\n");
    let out = tokio::task::spawn_blocking(move || {
        let mut child = lookout()
            .args(["reset-password", "--email", "O@example.com"])
            // Only the throwaway database: an inherited _FILE would win.
            .env_remove("DATABASE_URL_FILE")
            .env("DATABASE_URL", url)
            .env("LOOKOUT_LOG_FORMAT", "json")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin_line.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        !stdout.contains(&new_password),
        "password must not be logged"
    );
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(lookout::auth::verify_password(&new_password, Some(&hash)).await);
    let locks: i64 = sqlx::query_scalar("SELECT count(*) FROM login_throttle")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(locks, 0);

    // Also works via `lookout admin reset-password`, ends sessions and records an audit entry.
    let second_password = lookout::auth::random_secret();
    let user_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO sessions (id, token_hash, user_id, workspace_id, csrf_token, expires_at) \
         VALUES (gen_random_uuid(), $1, $2, '00000000-0000-0000-0000-000000000001', 'c', now() + interval '1 hour')",
    )
    .bind(lookout::auth::sha256("sess-secret"))
    .bind(user_id)
    .execute(&db.pool)
    .await
    .unwrap();
    let url = db.url.clone();
    let stdin_line = format!("{second_password}\n");
    let out = tokio::task::spawn_blocking(move || {
        let mut child = lookout()
            .args(["admin", "reset-password", "--email", "o@example.com"])
            .env_remove("DATABASE_URL_FILE")
            .env("DATABASE_URL", url)
            .env("LOOKOUT_LOG_FORMAT", "json")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin_line.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(!stdout.contains(&second_password));
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(lookout::auth::verify_password(&second_password, Some(&hash)).await);
    let remaining_sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(remaining_sessions, 0);
    let cli_audits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_entries WHERE action = 'auth.password_reset_cli'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(cli_audits, 2);
}
