//! The `lookout` binary: subcommands, `--help` and `healthcheck`.

mod support;

use std::process::Command;

use support::fixture::{FixtureServer, Step};

fn lookout() -> Command {
    Command::new(env!("CARGO_BIN_EXE_lookout"))
}

#[test]
fn every_subcommand_has_help() {
    for sub in ["serve", "worker", "migrate", "healthcheck"] {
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
