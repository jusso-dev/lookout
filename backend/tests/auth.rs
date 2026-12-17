//! Accounts, sessions, CSRF, API tokens, roles, lockout and workspace
//! isolation, through the real router.

mod support;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use lookout::api::access::POLICY;
use lookout::api::preview::Previewer;
use lookout::api::{AppState, router};
use lookout::auth::{AuthConfig, AuthMode};
use lookout::config::{AnalysisConfig, FetchConfig, default_user_agent};
use lookout::fetch::Fetcher;
use lookout::net::SsrfPolicy;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// Random per test run, so no credential is ever embedded in the tests.
static PASSWORD: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(lookout::auth::random_secret);

/// Another random password, distinct from [`PASSWORD`].
fn other_password() -> String {
    lookout::auth::random_secret()
}

fn app_with(pool: PgPool, auth: AuthConfig) -> Router {
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 0,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy::default(),
    )
    .unwrap();
    let state = AppState {
        pool,
        max_page_size: 200,
        previewer: Previewer::new(fetcher, AnalysisConfig::default()),
        alerting: support::alerting(SsrfPolicy::default()),
        ai: Default::default(),
        data: Default::default(),
        auth,
    };
    router(state, Vec::new())
}

fn app(pool: PgPool) -> Router {
    app_with(pool, AuthConfig::default())
}

/// How a request authenticates.
#[derive(Clone, Default)]
struct Who {
    cookie: Option<String>,
    csrf: Option<String>,
    bearer: Option<String>,
}

impl Who {
    fn token(t: &str) -> Self {
        Self {
            bearer: Some(t.to_owned()),
            ..Self::default()
        }
    }
}

struct Resp {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    json: Value,
    text: String,
}

async fn send(app: &Router, who: &Who, method: &str, uri: &str, body: Option<Value>) -> Resp {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(c) = &who.cookie {
        req = req.header(header::COOKIE, format!("lookout_session={c}"));
    }
    if let Some(c) = &who.csrf {
        req = req.header("x-csrf-token", c);
    }
    if let Some(t) = &who.bearer {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let body = match body {
        Some(v) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let response = app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Resp {
        status,
        headers,
        json,
        text,
    }
}

fn session_cookie(r: &Resp) -> String {
    let set = r.headers[header::SET_COOKIE].to_str().unwrap();
    set.strip_prefix("lookout_session=")
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

/// A signed-in browser: cookie plus CSRF token.
fn browser(r: &Resp) -> Who {
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    Who {
        cookie: Some(session_cookie(r)),
        csrf: Some(r.json["csrf_token"].as_str().unwrap().to_owned()),
        bearer: None,
    }
}

async fn setup_owner(app: &Router, email: &str) -> Who {
    let r = send(
        app,
        &Who::default(),
        "POST",
        "/api/v1/auth/setup",
        Some(json!({ "email": email, "password": &*PASSWORD, "display_name": "Owner" })),
    )
    .await;
    browser(&r)
}

async fn login(app: &Router, email: &str, password: &str) -> Resp {
    send(
        app,
        &Who::default(),
        "POST",
        "/api/v1/auth/login",
        Some(json!({ "email": email, "password": password })),
    )
    .await
}

async fn token(app: &Router, who: &Who, role: Option<&str>) -> String {
    let r = send(
        app,
        who,
        "POST",
        "/api/v1/tokens",
        Some(json!({ "name": "script", "role": role })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    r.json["secret"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn setup_only_works_once_and_signs_in() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let anon = Who::default();

    let r = send(&app, &anon, "GET", "/api/v1/auth/session", None).await;
    assert_eq!(r.json["authenticated"], false);
    assert_eq!(r.json["setup_required"], true);
    assert_eq!(r.json["auth_mode"], "password");

    let r = send(
        &app,
        &anon,
        "POST",
        "/api/v1/auth/setup",
        Some(json!({ "email": "nope", "password": "x".repeat(5) })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json["details"]["fields"]["email"].is_string());
    assert!(r.json["details"]["fields"]["password"].is_string());

    let r = send(
        &app,
        &anon,
        "POST",
        "/api/v1/auth/setup",
        Some(
            json!({ "email": "Owner@Example.com", "password": &*PASSWORD, "workspace_name": "Acme" }),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
    assert!(cookie.contains("Max-Age=604800"), "{cookie}");
    assert!(!cookie.contains("Secure"), "http public URL by default");
    assert_eq!(r.json["role"], "owner");
    assert_eq!(r.json["workspace"]["name"], "Acme");
    let owner = browser(&r);

    let r = send(&app, &owner, "GET", "/api/v1/auth/session", None).await;
    assert_eq!(r.json["authenticated"], true);
    assert_eq!(r.json["user"]["email"], "Owner@Example.com");
    assert_eq!(r.json["csrf_token"], owner.csrf.clone().unwrap());

    let again = send(
        &app,
        &anon,
        "POST",
        "/api/v1/auth/setup",
        Some(json!({ "email": "evil@example.com", "password": &*PASSWORD })),
    )
    .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(again.json["code"], "setup_complete");

    // Emails are case-insensitive.
    assert_eq!(
        login(&app, "owner@example.com", &PASSWORD).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn secure_cookie_when_configured() {
    let db = test_db!();
    let app = app_with(
        db.pool.clone(),
        AuthConfig {
            cookie_secure: true,
            ..AuthConfig::default()
        },
    );
    let r = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/setup",
        Some(json!({ "email": "o@example.com", "password": &*PASSWORD })),
    )
    .await;
    assert!(
        r.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("; Secure")
    );
}

#[tokio::test]
async fn api_needs_authentication() {
    let db = test_db!();
    let app = app(db.pool.clone());
    for (method, uri) in [
        ("GET", "/api/v1/watches"),
        ("GET", "/api/v1/me"),
        ("POST", "/api/v1/tokens"),
    ] {
        let r = send(&app, &Who::default(), method, uri, Some(json!({}))).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        assert_eq!(r.json["code"], "unauthenticated");
    }
    let r = send(
        &app,
        &Who {
            cookie: Some("forged".into()),
            ..Who::default()
        },
        "GET",
        "/api/v1/watches",
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // Health endpoints stay open.
    let r = send(&app, &Who::default(), "GET", "/healthz", None).await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn logout_and_expiry_end_the_session() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    assert_eq!(
        send(&app, &owner, "GET", "/api/v1/watches", None)
            .await
            .status,
        StatusCode::OK
    );

    let r = send(&app, &owner, "POST", "/api/v1/auth/logout", None).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(
        r.headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    let r = send(&app, &owner, "GET", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    let again = browser(&login(&app, "o@example.com", &PASSWORD).await);
    sqlx::query("UPDATE sessions SET expires_at = now() - interval '1 second'")
        .execute(&db.pool)
        .await
        .unwrap();
    let r = send(&app, &again, "GET", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_rotates_session_and_stores_only_hashes() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let first = setup_owner(&app, "o@example.com").await;
    // Signing in again from the same browser ends the old session.
    let r = send(
        &app,
        &first,
        "POST",
        "/api/v1/auth/login",
        Some(json!({ "email": "o@example.com", "password": &*PASSWORD })),
    )
    .await;
    let second = browser(&r);
    assert_ne!(first.cookie, second.cookie);
    assert_eq!(
        send(&app, &first, "GET", "/api/v1/me", None).await.status,
        StatusCode::UNAUTHORIZED
    );
    let secret = second.cookie.clone().unwrap();
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sessions WHERE token_hash = sha256(convert_to($1, 'UTF8'))",
    )
    .bind(&secret)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(stored, 1, "the cookie value is stored as its SHA-256");
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(hash.starts_with("$argon2id$"));
}

#[tokio::test]
async fn csrf_is_required_for_cookie_writes_only() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let body = json!({ "url": "https://example.com", "interval_secs": 300 });

    let no_csrf = Who {
        csrf: None,
        ..owner.clone()
    };
    let wrong = Who {
        csrf: Some("wrong".into()),
        ..owner.clone()
    };
    for who in [&no_csrf, &wrong] {
        let r = send(&app, who, "POST", "/api/v1/watches", Some(body.clone())).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(r.json["code"], "csrf_failed");
    }
    // Reads do not need it.
    let r = send(&app, &no_csrf, "GET", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = send(&app, &owner, "POST", "/api/v1/watches", Some(body.clone())).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);

    // Bearer tokens are exempt.
    let t = token(&app, &owner, None).await;
    let r = send(&app, &Who::token(&t), "POST", "/api/v1/watches", Some(body)).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
}

#[tokio::test]
async fn api_tokens_are_shown_once_and_revocable() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/tokens",
        Some(json!({ "name": "ci", "expires_in_days": 30 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let secret = r.json["secret"].as_str().unwrap().to_owned();
    let id = r.json["id"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("lk_") && secret.starts_with(r.json["prefix"].as_str().unwrap()));
    assert_eq!(r.json["role"], "owner");
    assert!(r.json["expires_at"].is_string());

    let bearer = Who::token(&secret);
    let r = send(&app, &bearer, "GET", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::OK);

    let r = send(&app, &owner, "GET", "/api/v1/tokens", None).await;
    let listed = &r.json["items"][0];
    assert_eq!(listed["name"], "ci");
    assert!(listed["last_used_at"].is_string(), "{listed}");
    assert!(listed.get("secret").is_none() && listed.get("token_hash").is_none());
    assert!(!r.json.to_string().contains(&secret));
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM api_tokens")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored.len(), 32);

    let r = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/v1/tokens/{id}"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let r = send(&app, &bearer, "GET", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // Expired tokens fail too.
    let t = token(&app, &owner, None).await;
    sqlx::query("UPDATE api_tokens SET expires_at = now() - interval '1 second'")
        .execute(&db.pool)
        .await
        .unwrap();
    let r = send(&app, &Who::token(&t), "GET", "/api/v1/watches", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    for bad in ["", "lk_nope", "not-a-token"] {
        let r = send(&app, &Who::token(bad), "GET", "/api/v1/watches", None).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{bad:?}");
    }

    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/tokens",
        Some(json!({ "name": " ", "expires_in_days": 0 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn disabled_user_tokens_and_sessions_stop_working() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let t = token(&app, &owner, None).await;
    sqlx::query("UPDATE users SET disabled_at = now()")
        .execute(&db.pool)
        .await
        .unwrap();
    for who in [owner, Who::token(&t)] {
        let r = send(&app, &who, "GET", "/api/v1/watches", None).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let r = login(&app, "o@example.com", &PASSWORD).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_failures_are_generic_and_lock_out() {
    let db = test_db!();
    let app = app_with(
        db.pool.clone(),
        AuthConfig {
            login_max_attempts: 3,
            ..AuthConfig::default()
        },
    );
    setup_owner(&app, "o@example.com").await;
    let bad = other_password();

    let wrong = login(&app, "o@example.com", &bad).await;
    let unknown = login(&app, "ghost@example.com", &bad).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    let mut wrong_body = wrong.json.clone();
    let mut unknown_body = unknown.json.clone();
    wrong_body.as_object_mut().unwrap().remove("request_id");
    unknown_body.as_object_mut().unwrap().remove("request_id");
    assert_eq!(wrong_body, unknown_body, "no account enumeration");
    assert_eq!(wrong.json["code"], "invalid_credentials");

    login(&app, "O@example.com", &bad).await;
    login(&app, "o@example.com", &bad).await;
    // Locked now, even with the right password.
    let r = login(&app, "o@example.com", &PASSWORD).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(r.json["code"], "too_many_attempts");
    // An unknown account locks the same way, so lockout reveals nothing.
    for _ in 0..3 {
        login(&app, "ghost@example.com", &bad).await;
    }
    let r = login(&app, "ghost@example.com", &PASSWORD).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);

    sqlx::query("UPDATE login_throttle SET locked_until = now() - interval '1 second'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(
        login(&app, "o@example.com", &PASSWORD).await.status,
        StatusCode::OK
    );
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM login_throttle WHERE key LIKE 'email:%' AND locked_until IS NULL",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "a successful sign-in clears its account counter");
    let emails: i64 =
        sqlx::query_scalar("SELECT count(*) FROM login_throttle WHERE key LIKE '%example%'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(emails, 0, "addresses are stored hashed");
}

#[tokio::test]
async fn tokens_cannot_change_credentials_or_access() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let t = Who::token(&token(&app, &owner, None).await);
    let me = send(&app, &owner, "GET", "/api/v1/me", None).await;
    let owner_id = me.json["user"]["id"].as_str().unwrap().to_owned();
    for (method, uri, body) in [
        (
            "POST",
            "/api/v1/tokens".to_owned(),
            json!({ "name": "child" }),
        ),
        (
            "POST",
            "/api/v1/me/password".to_owned(),
            json!({ "current_password": &*PASSWORD, "new_password": other_password() }),
        ),
        (
            "POST",
            "/api/v1/workspaces".to_owned(),
            json!({ "name": "W" }),
        ),
        (
            "POST",
            "/api/v1/members".to_owned(),
            json!({ "email": "x@example.com", "role": "owner", "password": other_password() }),
        ),
        (
            "PATCH",
            format!("/api/v1/members/{owner_id}"),
            json!({ "role": "owner" }),
        ),
        ("DELETE", format!("/api/v1/members/{owner_id}"), json!({})),
    ] {
        let r = send(&app, &t, method, &uri, Some(body)).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(r.json["code"], "session_required", "{method} {uri}");
    }
    // Reads and its own revocation still work with the token.
    let r = send(&app, &t, "GET", "/api/v1/members", None).await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn wrong_current_passwords_count_towards_lockout() {
    let db = test_db!();
    let app = app_with(
        db.pool.clone(),
        AuthConfig {
            login_max_attempts: 2,
            ..AuthConfig::default()
        },
    );
    let owner = setup_owner(&app, "o@example.com").await;
    let t = owner.clone();
    let guess = json!({ "current_password": other_password(), "new_password": other_password() });
    for _ in 0..2 {
        let r = send(&app, &t, "POST", "/api/v1/me/password", Some(guess.clone())).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let right = json!({ "current_password": &*PASSWORD, "new_password": other_password() });
    let r = send(&app, &t, "POST", "/api/v1/me/password", Some(right)).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.json);
    assert_eq!(
        login(&app, "o@example.com", &PASSWORD).await.status,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_password_reset_mid_sign_in_wins() {
    let db = test_db!();
    let app = app(db.pool.clone());
    setup_owner(&app, "o@example.com").await;
    let old: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let user: Uuid = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    // The password changes after the sign-in checked the old hash.
    let new = lookout::auth::hash_password(&other_password()).await;
    lookout::db::auth::set_password(&db.pool, user, &new, None, None, None)
        .await
        .unwrap();
    let created = lookout::db::auth::create_session(
        &db.pool,
        &lookout::db::auth::NewSession {
            verified_hash: Some(&old),
            token_hash: &[1; 32],
            user_id: user,
            workspace: lookout::db::WorkspaceId::DEFAULT,
            csrf_token: "c",
            ip: None,
            user_agent: None,
            ttl: Duration::from_secs(60),
            replaces: None,
        },
    )
    .await
    .unwrap();
    assert!(
        created.is_none(),
        "a stale verification must not create a session"
    );
}

#[tokio::test]
async fn password_change_ends_other_sessions() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let a = setup_owner(&app, "o@example.com").await;
    let b = browser(&login(&app, "o@example.com", &PASSWORD).await);
    let r = send(
        &app,
        &a,
        "POST",
        "/api/v1/me/password",
        Some(json!({ "current_password": other_password(), "new_password": "x".repeat(5) })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let fields = &r.json["details"]["fields"];
    assert!(fields["current_password"].is_string() && fields["new_password"].is_string());

    let r = send(&app, &a, "GET", "/api/v1/me/sessions", None).await;
    assert_eq!(r.json["items"].as_array().unwrap().len(), 2);

    let new_password = other_password();
    let r = send(
        &app,
        &a,
        "POST",
        "/api/v1/me/password",
        Some(json!({ "current_password": &*PASSWORD, "new_password": &new_password })),
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT, "{}", r.json);
    assert_eq!(
        send(&app, &a, "GET", "/api/v1/me", None).await.status,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, &b, "GET", "/api/v1/me", None).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        login(&app, "o@example.com", &new_password).await.status,
        StatusCode::OK
    );
}

/// Owner signs in, adds `email` with `role` and that person signs in.
async fn member(app: &Router, owner: &Who, email: &str, role: &str) -> Who {
    let r = send(
        app,
        owner,
        "POST",
        "/api/v1/members",
        Some(json!({ "email": email, "role": role, "password": &*PASSWORD })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    browser(&login(app, email, &PASSWORD).await)
}

#[tokio::test]
async fn role_matrix_is_enforced() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let editor = member(&app, &owner, "e@example.com", "editor").await;
    let viewer = member(&app, &owner, "v@example.com", "viewer").await;
    let watch = json!({ "url": "https://example.com", "interval_secs": 300 });

    // Viewer reads but cannot mutate anything.
    assert_eq!(
        send(&app, &viewer, "GET", "/api/v1/watches", None)
            .await
            .status,
        StatusCode::OK
    );
    for (method, uri, body) in [
        ("POST", "/api/v1/watches", Some(watch.clone())),
        ("POST", "/api/v1/channels", Some(json!({}))),
        ("POST", "/api/v1/filters/preview", Some(json!({}))),
        ("POST", "/api/v1/members", Some(json!({}))),
    ] {
        let r = send(&app, &viewer, method, uri, body).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(r.json["code"], "forbidden");
    }
    // A viewer may still manage their own tokens, capped at viewer.
    let r = send(
        &app,
        &viewer,
        "POST",
        "/api/v1/tokens",
        Some(json!({ "name": "x", "role": "editor" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let viewer_token = token(&app, &viewer, None).await;
    let r = send(
        &app,
        &Who::token(&viewer_token),
        "POST",
        "/api/v1/watches",
        Some(watch.clone()),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Editor edits workspace data but not members.
    let r = send(
        &app,
        &editor,
        "POST",
        "/api/v1/watches",
        Some(watch.clone()),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let r = send(&app, &editor, "POST", "/api/v1/members", Some(json!({}))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // An owner's viewer-scoped token is a viewer.
    let scoped = token(&app, &owner, Some("viewer")).await;
    let r = send(
        &app,
        &Who::token(&scoped),
        "POST",
        "/api/v1/watches",
        Some(watch),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn members_keep_an_owner_and_role_changes_apply_at_once() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let me = send(&app, &owner, "GET", "/api/v1/me", None).await;
    let owner_id = me.json["user"]["id"].as_str().unwrap().to_owned();

    for (method, body) in [
        ("PATCH", Some(json!({ "role": "viewer" }))),
        ("DELETE", None),
    ] {
        let r = send(
            &app,
            &owner,
            method,
            &format!("/api/v1/members/{owner_id}"),
            body,
        )
        .await;
        assert_eq!(r.status, StatusCode::CONFLICT, "{method}");
        assert_eq!(r.json["code"], "last_owner");
    }

    let editor = member(&app, &owner, "e@example.com", "editor").await;
    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/members",
        Some(json!({ "email": "E@example.com", "role": "viewer" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/members",
        Some(json!({ "email": "new@example.com", "role": "viewer" })),
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::BAD_REQUEST,
        "new accounts need a password"
    );

    let list = send(&app, &owner, "GET", "/api/v1/members", None).await;
    let editor_id = list.json["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["email"] == "e@example.com")
        .unwrap()["user_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let editor_token = token(&app, &editor, None).await;

    let r = send(
        &app,
        &owner,
        "PATCH",
        &format!("/api/v1/members/{editor_id}"),
        Some(json!({ "role": "viewer" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["role"], "viewer");
    let r = send(
        &app,
        &editor,
        "POST",
        "/api/v1/watches",
        Some(json!({ "url": "https://example.com", "interval_secs": 300 })),
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "demotion applies to live sessions"
    );

    let r = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/v1/members/{editor_id}"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    for who in [editor, Who::token(&editor_token)] {
        let r = send(&app, &who, "GET", "/api/v1/watches", None).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn auth_mode_none_is_open_and_says_so() {
    let db = test_db!();
    let app = app_with(db.pool.clone(), support::open_auth());
    let anon = Who::default();
    let r = send(&app, &anon, "GET", "/api/v1/auth/session", None).await;
    assert_eq!(r.json["authenticated"], true);
    assert_eq!(r.json["auth_mode"], "none");
    assert_eq!(r.json["role"], "owner");
    let r = send(
        &app,
        &anon,
        "POST",
        "/api/v1/watches",
        Some(json!({ "url": "https://example.com", "interval_secs": 300 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let r = send(
        &app,
        &anon,
        "POST",
        "/api/v1/auth/login",
        Some(json!({"email":"a@b.co","password":"x"})),
    )
    .await;
    assert_eq!(r.json["code"], "auth_disabled");
    let r = send(&app, &anon, "GET", "/api/v1/tokens", None).await;
    assert_eq!(r.json["code"], "auth_disabled");
    // Auth off never creates or changes accounts: the first account would
    // use up first-run setup, leaving no owner once sign-in is turned on.
    let pw = other_password();
    for (method, uri, body) in [
        (
            "POST",
            "/api/v1/members",
            json!({ "email": "v@example.com", "role": "viewer", "password": pw }),
        ),
        ("POST", "/api/v1/workspaces", json!({ "name": "W" })),
    ] {
        let r = send(&app, &anon, method, uri, Some(body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{method} {uri}");
        assert_eq!(r.json["code"], "auth_disabled", "{method} {uri}");
    }
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(users, 0);
    // Turning sign-in on afterwards still offers first-run setup.
    let signed = app_with(db.pool.clone(), AuthConfig::default());
    let r = send(&signed, &anon, "GET", "/api/v1/auth/session", None).await;
    assert_eq!(r.json["setup_required"], true);
}

#[tokio::test]
async fn a_password_change_does_not_overwrite_a_reset() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let user: Uuid = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let verified: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    // An operator resets the password after the browser change verified
    // the old one but before it writes.
    let reset = lookout::auth::hash_password(&other_password()).await;
    assert!(
        lookout::db::auth::set_password(&db.pool, user, &reset, None, None, None)
            .await
            .unwrap()
    );
    let stale = lookout::auth::hash_password(&other_password()).await;
    assert!(
        !lookout::db::auth::set_password(&db.pool, user, &stale, Some(&verified), None, None)
            .await
            .unwrap(),
        "a change verified against the old hash must not apply"
    );
    let now: String = sqlx::query_scalar("SELECT password_hash FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(now, reset);
    // Through the API the stale browser session was ended by the reset.
    let r = send(&app, &owner, "GET", "/api/v1/me", None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn removed_members_get_no_new_tokens_or_sessions() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let editor = member(&app, &owner, "e@example.com", "editor").await;
    let r = send(&app, &owner, "GET", "/api/v1/members", None).await;
    let editor_id = Uuid::parse_str(
        r.json["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["email"] == "e@example.com")
            .unwrap()["user_id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let hash: String = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(editor_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    // Removal commits between authorisation and the insert.
    let r = send(
        &app,
        &owner,
        "DELETE",
        &format!("/api/v1/members/{editor_id}"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    let ws = lookout::db::WorkspaceId::DEFAULT;
    let token = lookout::db::auth::create_token(
        &db.pool,
        ws,
        &lookout::db::auth::NewApiToken {
            user_id: editor_id,
            name: "late",
            prefix: "lk_late0000",
            hash: &[2; 32],
            role: lookout::auth::Role::Editor,
            expires_at: None,
        },
    )
    .await
    .unwrap();
    assert!(token.is_none(), "no token for a removed member");
    let session = lookout::db::auth::create_session(
        &db.pool,
        &lookout::db::auth::NewSession {
            verified_hash: Some(&hash),
            token_hash: &[3; 32],
            user_id: editor_id,
            workspace: ws,
            csrf_token: "c",
            ip: None,
            user_agent: None,
            ttl: Duration::from_secs(60),
            replaces: None,
        },
    )
    .await
    .unwrap();
    assert!(session.is_none(), "no session for a removed member");
    // Re-adding them does not bring anything stale back to life.
    member(&app, &owner, "e@example.com", "editor").await;
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM api_tokens WHERE token_hash = $1) \
              + (SELECT count(*) FROM sessions WHERE token_hash = $2)",
    )
    .bind(vec![2u8; 32])
    .bind(vec![3u8; 32])
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
    let _ = editor;
}

#[tokio::test]
async fn lock_and_count_are_one_step_and_success_keeps_a_lock() {
    let db = test_db!();
    let window = Duration::from_secs(600);
    let key = "email:test";
    for i in 1..=3 {
        let locked = lookout::db::auth::record_failure(&db.pool, key, 3, window)
            .await
            .unwrap();
        assert_eq!(locked, i == 3, "failure {i}");
    }
    let (failures, locked): (i32, bool) =
        sqlx::query_as("SELECT failures, locked_until > now() FROM login_throttle WHERE key = $1")
            .bind(key)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(
        locked,
        "reaching the limit sets the lock in the same statement"
    );
    assert_eq!(failures, 0, "and restarts the count");
    // A sign-in that raced the lock does not end it.
    lookout::db::auth::clear_failures(&db.pool, key)
        .await
        .unwrap();
    assert!(
        lookout::db::auth::is_locked(&db.pool, &[key])
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn names_with_control_characters_are_field_errors() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    for (uri, body, field) in [
        ("/api/v1/workspaces", json!({ "name": "a\u{0}b" }), "name"),
        ("/api/v1/tokens", json!({ "name": "a\u{0}b" }), "name"),
    ] {
        let r = send(&app, &owner, "POST", uri, Some(body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{uri}: {}", r.json);
        assert!(r.json["details"]["fields"][field].is_string(), "{uri}");
    }
    let r = login(&app, "o\u{0}@example.com", &PASSWORD).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.json["code"], "invalid_credentials");
}

#[tokio::test]
async fn workspace_switching() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    send(
        &app,
        &owner,
        "POST",
        "/api/v1/watches",
        Some(json!({ "url": "https://default.example", "interval_secs": 300 })),
    )
    .await;
    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/workspaces",
        Some(json!({ "name": "Client B" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let b = r.json["id"].as_str().unwrap().to_owned();

    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/me/workspace",
        Some(json!({ "workspace_id": b })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    assert_eq!(r.json["workspace"]["name"], "Client B");
    let r = send(&app, &owner, "GET", "/api/v1/watches", None).await;
    assert_eq!(r.json["total"], 0, "the new workspace is empty");
    let r = send(&app, &owner, "GET", "/api/v1/me", None).await;
    assert_eq!(r.json["workspaces"].as_array().unwrap().len(), 2);

    let r = send(
        &app,
        &owner,
        "POST",
        "/api/v1/me/workspace",
        Some(json!({ "workspace_id": Uuid::new_v4() })),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

// --- Isolation ---------------------------------------------------------------

/// Objects in workspace A, created through the API and direct inserts.
#[derive(Default)]
struct Fixture {
    watch: String,
    change: String,
    channel: String,
    snapshot: String,
    tag: String,
    import_job: String,
}

/// Objects for one workspace; `host` keeps each workspace's URLs apart.
async fn populate(app: &Router, pool: &PgPool, who: &Who, host: &str) -> Fixture {
    let r = send(
        app,
        who,
        "POST",
        "/api/v1/watches",
        Some(json!({ "url": format!("https://{host}"), "interval_secs": 300 })),
    )
    .await;
    let watch = r.json["id"].as_str().unwrap().to_owned();
    let r = send(
        app,
        who,
        "POST",
        "/api/v1/channels",
        Some(json!({ "kind": "webhook", "url": format!("https://hooks.{host}/x"), "secret": "0123456789abcdef" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let channel = r.json["id"].as_str().unwrap().to_owned();
    let r = send(
        app,
        who,
        "PUT",
        &format!("/api/v1/watches/{watch}/channels"),
        Some(json!({ "channel_ids": [channel] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let wid = Uuid::parse_str(&watch).unwrap();
    let (s1, s2, change) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    for s in [s1, s2] {
        sqlx::query(
            "INSERT INTO snapshots (id, watch_id, content_hash, body) VALUES ($1, $2, 'h', 'b')",
        )
        .bind(s)
        .bind(wid)
        .execute(pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO changes (id, watch_id, from_snapshot_id, to_snapshot_id, diff) \
         VALUES ($1, $2, $3, $4, 'd')",
    )
    .bind(change)
    .bind(wid)
    .bind(s1)
    .bind(s2)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO alert_deliveries (id, change_id, channel_id) VALUES ($1, $2, $3)")
        .bind(Uuid::new_v4())
        .bind(change)
        .bind(Uuid::parse_str(&channel).unwrap())
        .execute(pool)
        .await
        .unwrap();
    let r = send(
        app,
        who,
        "POST",
        "/api/v1/tags",
        Some(json!({ "name": "client" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.json);
    let tag = r.json["id"].as_str().unwrap().to_owned();
    let r = send(
        app,
        who,
        "PUT",
        &format!("/api/v1/watches/{watch}/tags"),
        Some(json!({ "tag_ids": [tag] })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = send(
        app,
        who,
        "POST",
        "/api/v1/watches/bulk?dry_run=true",
        Some(json!({ "content": format!("https://bulk.{host}/") })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let import_job = r.json["id"].as_str().unwrap().to_owned();
    Fixture {
        watch,
        change: change.to_string(),
        channel,
        snapshot: s1.to_string(),
        tag,
        import_job,
    }
}

/// One request per `access::POLICY` route that touches an object, aimed at
/// workspace A's objects. `isolation_suite_covers_every_route` fails when a
/// route is added without an entry here.
fn cross_workspace_requests(
    a: &Fixture,
) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    let (w, c, ch) = (&a.watch, &a.change, &a.channel);
    let (snap, tag, job) = (&a.snapshot, &a.tag, &a.import_job);
    vec![
        (
            "PUT",
            "/watches/{id}/baseline",
            format!("/watches/{w}/baseline"),
            Some(json!({ "snapshot_id": snap })),
        ),
        (
            "DELETE",
            "/watches/{id}/baseline",
            format!("/watches/{w}/baseline"),
            None,
        ),
        (
            "PUT",
            "/watches/{id}/tags",
            format!("/watches/{w}/tags"),
            Some(json!({ "tag_ids": [] })),
        ),
        (
            "GET",
            "/watches/{id}/retention",
            format!("/watches/{w}/retention"),
            None,
        ),
        (
            "GET",
            "/watches/{id}/storage",
            format!("/watches/{w}/storage"),
            None,
        ),
        (
            "POST",
            "/changes/{id}/analyse",
            format!("/changes/{c}/analyse"),
            None,
        ),
        (
            "GET",
            "/snapshots/{id}/body",
            format!("/snapshots/{snap}/body"),
            None,
        ),
        (
            "GET",
            "/snapshots/{id}/screenshot",
            format!("/snapshots/{snap}/screenshot"),
            None,
        ),
        (
            "PATCH",
            "/tags/{id}",
            format!("/tags/{tag}"),
            Some(json!({ "name": "pwned" })),
        ),
        ("DELETE", "/tags/{id}", format!("/tags/{tag}"), None),
        (
            "GET",
            "/import/jobs/{id}",
            format!("/import/jobs/{job}"),
            None,
        ),
        ("GET", "/watches/{id}", format!("/watches/{w}"), None),
        (
            "PATCH",
            "/watches/{id}",
            format!("/watches/{w}"),
            Some(json!({ "name": "pwned" })),
        ),
        ("DELETE", "/watches/{id}", format!("/watches/{w}"), None),
        (
            "POST",
            "/watches/{id}/check",
            format!("/watches/{w}/check"),
            None,
        ),
        (
            "GET",
            "/watches/{id}/snapshots",
            format!("/watches/{w}/snapshots"),
            None,
        ),
        (
            "GET",
            "/watches/{id}/changes",
            format!("/watches/{w}/changes"),
            None,
        ),
        (
            "POST",
            "/watches/{id}/selector-suggestions",
            format!("/watches/{w}/selector-suggestions"),
            Some(json!({})),
        ),
        (
            "GET",
            "/watches/{id}/channels",
            format!("/watches/{w}/channels"),
            None,
        ),
        (
            "PUT",
            "/watches/{id}/channels",
            format!("/watches/{w}/channels"),
            Some(json!({ "channel_ids": [] })),
        ),
        ("GET", "/channels/{id}", format!("/channels/{ch}"), None),
        (
            "PATCH",
            "/channels/{id}",
            format!("/channels/{ch}"),
            Some(json!({ "name": "pwned" })),
        ),
        ("DELETE", "/channels/{id}", format!("/channels/{ch}"), None),
        (
            "POST",
            "/channels/{id}/test",
            format!("/channels/{ch}/test"),
            None,
        ),
        ("GET", "/changes/{id}", format!("/changes/{c}"), None),
        (
            "GET",
            "/changes/{id}/visual-diff",
            format!("/changes/{c}/visual-diff"),
            None,
        ),
        (
            "POST",
            "/changes/{id}/review",
            format!("/changes/{c}/review"),
            None,
        ),
        (
            "DELETE",
            "/changes/{id}/review",
            format!("/changes/{c}/review"),
            None,
        ),
        (
            "GET",
            "/changes/{id}/deliveries",
            format!("/changes/{c}/deliveries"),
            None,
        ),
    ]
}

/// Routes with no object id. List, export, import and storage routes are
/// checked for leaks in `workspaces_cannot_see_or_change_each_other`;
/// instance routes in `instance_routes_need_an_instance_admin`; the rest act
/// only on the caller's own account or workspace, or read static data.
const UNSCOPED_ROUTES: &[(&str, &str)] = &[
    ("GET", "/watches"),
    ("POST", "/watches"),
    ("GET", "/channels"),
    ("POST", "/channels"),
    ("GET", "/changes"),
    ("GET", "/changes/export"),
    // SSE stream has no object id; cross-workspace isolation is verified in tests/api_v1.rs.
    ("GET", "/events"),
    ("GET", "/tags"),
    ("POST", "/tags"),
    ("GET", "/export"),
    ("POST", "/import"),
    ("POST", "/import/changedetection"),
    ("GET", "/import/jobs"),
    ("POST", "/watches/bulk"),
    ("GET", "/storage"),
    ("GET", "/ai/status"),
    ("GET", "/settings/retention"),
    ("PUT", "/settings/retention"),
    ("POST", "/admin/prune"),
    ("GET", "/rules"),
    ("POST", "/filters/preview"),
    ("POST", "/schedules/preview"),
    ("POST", "/auth/logout"),
    ("GET", "/me"),
    ("POST", "/me/password"),
    ("GET", "/me/sessions"),
    ("DELETE", "/me/sessions/{id}"),
    ("POST", "/me/workspace"),
    ("POST", "/workspaces"),
    ("GET", "/tokens"),
    ("POST", "/tokens"),
    ("DELETE", "/tokens/{id}"),
    ("GET", "/members"),
    ("POST", "/members"),
    ("PATCH", "/members/{id}"),
    ("DELETE", "/members/{id}"),
    ("GET", "/audit"),
];

#[test]
fn isolation_suite_covers_every_route() {
    let a = Fixture::default();
    let covered: Vec<(&str, &str)> = cross_workspace_requests(&a)
        .iter()
        .map(|(m, r, _, _)| (*m, *r))
        .chain(UNSCOPED_ROUTES.iter().copied())
        .collect();
    for (method, route, _) in POLICY {
        assert!(
            covered.contains(&(*method, *route)),
            "{method} {route} has no isolation test entry: add it to \
             cross_workspace_requests or UNSCOPED_ROUTES in tests/auth.rs"
        );
    }
}

#[tokio::test]
async fn workspaces_cannot_see_or_change_each_other() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner_a = setup_owner(&app, "a@example.com").await;
    let a = populate(&app, &db.pool, &owner_a, "a.example").await;
    let a_token = token(&app, &owner_a, None).await;

    // B owns a separate workspace and is not a member of A's.
    let ws_b = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO workspaces (id, name) VALUES (gen_random_uuid(), 'B') RETURNING id",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let r = send(
        &app,
        &owner_a,
        "POST",
        "/api/v1/members",
        Some(json!({ "email": "b@example.com", "role": "owner", "password": &*PASSWORD })),
    )
    .await;
    let b_id = Uuid::parse_str(r.json["user_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE memberships SET workspace_id = $2 WHERE user_id = $1")
        .bind(b_id)
        .bind(ws_b)
        .execute(&db.pool)
        .await
        .unwrap();
    let b = browser(&login(&app, "b@example.com", &PASSWORD).await);
    let b_token = Who::token(&token(&app, &b, None).await);
    let b_fixture = populate(&app, &db.pool, &b, "b.example").await;

    for who in [&b, &b_token] {
        for (method, _, path, body) in cross_workspace_requests(&a) {
            let uri = format!("/api/v1{path}");
            let r = send(&app, who, method, &uri, body).await;
            assert_eq!(
                r.status,
                StatusCode::NOT_FOUND,
                "{method} {uri} from workspace B: {}",
                r.json
            );
        }
        // Lists, the export and storage only show B's own objects.
        let a_ids = [&a.watch, &a.channel, &a.change, &a.tag, &a.import_job];
        for uri in [
            "/api/v1/watches",
            "/api/v1/channels",
            "/api/v1/changes",
            "/api/v1/tags",
            "/api/v1/import/jobs",
            "/api/v1/storage",
            "/api/v1/audit",
            "/api/v1/export?include=watches,channels,tags,settings,history",
        ] {
            let r = send(&app, who, "GET", uri, None).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json);
            // A malformed body would parse to null and pass vacuously.
            assert!(r.json.is_object(), "{uri} returned no JSON object");
            if uri.starts_with("/api/v1/export") {
                assert!(r.json["watches"].is_array() && r.json["history"].is_array());
                // Exactly B's fixture: its watch and its channel, nothing else.
                let urls: Vec<&str> = r.json["watches"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|w| w["url"].as_str().unwrap())
                    .collect();
                assert_eq!(
                    urls,
                    ["https://b.example/"],
                    "B's export holds only B's watch"
                );
                let channels: Vec<&str> = r.json["channels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c["config"]["url"].as_str().unwrap())
                    .collect();
                assert_eq!(channels, ["https://hooks.b.example/x"]);
                assert!(
                    r.json["history"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|h| h["watch_url"] == "https://b.example/"),
                    "history only from B's watch"
                );
            }
            let text = r.json.to_string();
            assert!(
                a_ids.iter().all(|id| !text.contains(id.as_str()))
                    && !text.contains("a.example")
                    && !text.contains("hooks.a.example"),
                "{uri} leaks workspace A: {text}"
            );
        }
        // Change history export (JSON & CSV) is scoped to workspace B only.
        for uri in [
            "/api/v1/changes/export?format=json",
            "/api/v1/changes/export?format=csv",
        ] {
            let r = send(&app, who, "GET", uri, None).await;
            assert_eq!(r.status, StatusCode::OK, "{uri}");
            assert!(
                a_ids.iter().all(|id| !r.text.contains(id.as_str()))
                    && !r.text.contains("a.example"),
                "{uri} leaks workspace A: {}",
                r.text
            );
            assert!(r.text.contains("b.example"), "{uri} missing workspace B");
        }
        for uri in [
            "/api/v1/watches",
            "/api/v1/channels",
            "/api/v1/changes",
            "/api/v1/tags",
        ] {
            let r = send(&app, who, "GET", uri, None).await;
            assert_eq!(r.json["items"].as_array().unwrap().len(), 1, "{uri}");
        }
        let r = send(&app, who, "GET", "/api/v1/storage", None).await;
        assert_eq!(r.json["total"]["snapshots"], 2, "only B's snapshots count");
        assert!(
            r.json["database_bytes"].is_null(),
            "instance size is admin only"
        );
        let r = send(
            &app,
            who,
            "GET",
            &format!("/api/v1/watches?tag={}", a.tag),
            None,
        )
        .await;
        assert_eq!(r.json["items"], json!([]));
        // B cannot tag its watch with A's tag.
        let r = send(
            &app,
            who,
            "PUT",
            &format!("/api/v1/watches/{}/tags", b_fixture.watch),
            Some(json!({ "tag_ids": [a.tag] })),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);
        // B cannot set A's snapshot as its own watch's baseline.
        let r = send(
            &app,
            who,
            "PUT",
            &format!("/api/v1/watches/{}/baseline", b_fixture.watch),
            Some(json!({ "snapshot_id": a.snapshot })),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);
        let r = send(
            &app,
            who,
            "GET",
            &format!("/api/v1/changes?watch_id={}", a.watch),
            None,
        )
        .await;
        assert_eq!(r.json["items"], json!([]));
        // B cannot map A's channel onto its own watch.
        let r = send(
            &app,
            who,
            "PUT",
            &format!("/api/v1/watches/{}/channels", b_fixture.watch),
            Some(json!({ "channel_ids": [a.channel] })),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json);
        // Members and tokens are per workspace.
        let r = send(&app, who, "GET", "/api/v1/members", None).await;
        assert!(!r.json.to_string().contains("a@example.com"));
        let r = send(&app, who, "GET", "/api/v1/tokens", None).await;
        assert!(
            r.json["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t["name"] == "script")
        );
    }
    // B cannot revoke A's token or change A's members.
    let a_token_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM api_tokens WHERE token_hash = sha256(convert_to($1, 'UTF8'))",
    )
    .bind(&a_token)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let r = send(
        &app,
        &b,
        "DELETE",
        &format!("/api/v1/tokens/{a_token_id}"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let a_user: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email = 'a@example.com'")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    for (method, body) in [
        ("PATCH", Some(json!({ "role": "viewer" }))),
        ("DELETE", None),
    ] {
        let r = send(&app, &b, method, &format!("/api/v1/members/{a_user}"), body).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{method}");
    }
    // B cannot switch its session into A's workspace.
    let r = send(
        &app,
        &b,
        "POST",
        "/api/v1/me/workspace",
        Some(json!({ "workspace_id": "00000000-0000-0000-0000-000000000001" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // A's data is untouched.
    let r = send(
        &app,
        &Who::token(&a_token),
        "GET",
        &format!("/api/v1/watches/{}", a.watch),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_ne!(r.json["name"], "pwned");
    let r = send(
        &app,
        &owner_a,
        "GET",
        &format!("/api/v1/changes/{}", a.change),
        None,
    )
    .await;
    assert!(r.json["reviewed_at"].is_null());
    let r = send(
        &app,
        &owner_a,
        "GET",
        &format!("/api/v1/watches/{}/channels", a.watch),
        None,
    )
    .await;
    assert_eq!(r.json["channel_ids"], json!([a.channel]));
    let r = send(
        &app,
        &owner_a,
        "GET",
        &format!("/api/v1/changes/{}/deliveries", a.change),
        None,
    )
    .await;
    assert_eq!(r.json["items"].as_array().unwrap().len(), 1);
    let r = send(&app, &owner_a, "GET", "/api/v1/tags", None).await;
    assert_eq!(r.json["items"][0]["name"], "client");
    assert_eq!(r.json["items"][0]["watch_count"], 1);
    let r = send(
        &app,
        &owner_a,
        "GET",
        &format!("/api/v1/import/jobs/{}", a.import_job),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    // A's export has only A's data, and tag names do not clash across
    // workspaces (both have "client").
    let r = send(
        &app,
        &owner_a,
        "GET",
        "/api/v1/export?include=watches,channels,tags",
        None,
    )
    .await;
    let text = r.json.to_string();
    assert!(
        text.contains("a.example") && !text.contains(&b_fixture.watch),
        "{text}"
    );
    assert_eq!(r.json["watches"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn imports_write_into_the_callers_workspace() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner_a = setup_owner(&app, "a@example.com").await;
    let a = populate(&app, &db.pool, &owner_a, "a.example").await;
    let r = send(
        &app,
        &owner_a,
        "PUT",
        "/api/v1/settings/retention",
        Some(json!({ "days": 30 })),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let export = send(
        &app,
        &owner_a,
        "GET",
        "/api/v1/export?include=watches,channels,tags,settings",
        None,
    )
    .await;
    assert_eq!(export.status, StatusCode::OK);
    assert!(
        export.json["settings"]["retention"].is_object(),
        "{}",
        export.json
    );

    // Owner of a second workspace imports A's export.
    let r = send(
        &app,
        &owner_a,
        "POST",
        "/api/v1/workspaces",
        Some(json!({ "name": "B" })),
    )
    .await;
    let ws_b = r.json["id"].as_str().unwrap().to_owned();
    send(
        &app,
        &owner_a,
        "POST",
        "/api/v1/me/workspace",
        Some(json!({ "workspace_id": ws_b })),
    )
    .await;
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/import?conflict_policy=skip")
        .header(
            header::COOKIE,
            format!("lookout_session={}", owner_a.cookie.clone().unwrap()),
        )
        .header("x-csrf-token", owner_a.csrf.clone().unwrap())
        .header(header::CONTENT_TYPE, "application/json");
    let response = app
        .clone()
        .oneshot(req.body(Body::from(export.json.to_string())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let report: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::CREATED, "{report}");
    // The URL exists in A but not in B, so B gets its own copy.
    assert_eq!(
        report["summary"]["created"], 3,
        "watch, channel and tag: {report}"
    );
    let settings = report["report"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "settings")
        .unwrap();
    assert_eq!(
        settings["status"], "skipped",
        "only instance admins import settings"
    );

    let by_ws: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT workspace_id, count(*) FROM watches GROUP BY workspace_id ORDER BY 2",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(by_ws.len(), 2, "{by_ws:?}");
    assert!(by_ws.iter().all(|(_, n)| *n == 1));
    for table in ["alert_channels", "tags"] {
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE workspace_id = $1"
        )))
        .bind(Uuid::parse_str(&ws_b).unwrap())
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "{table} in B");
    }
    // The imported watch maps only to B's channel, never to A's.
    let crossed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM watch_channels wc JOIN watches w ON w.id = wc.watch_id \
         JOIN alert_channels c ON c.id = wc.channel_id WHERE w.workspace_id <> c.workspace_id",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(crossed, 0);
    // B sees only its own import job, not A's dry run.
    let r = send(&app, &owner_a, "GET", "/api/v1/import/jobs", None).await;
    let jobs = r.json["items"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_ne!(jobs[0]["id"], a.import_job.as_str());
}

#[tokio::test]
async fn instance_routes_need_an_instance_admin() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let admin = setup_owner(&app, "admin@example.com").await;
    let editor = member(&app, &admin, "e@example.com", "editor").await;
    // Owner of another workspace only.
    let other = member(&app, &admin, "o@example.com", "viewer").await;
    let r = send(
        &app,
        &other,
        "POST",
        "/api/v1/workspaces",
        Some(json!({ "name": "Other" })),
    )
    .await;
    assert_eq!(
        r.status,
        StatusCode::FORBIDDEN,
        "viewers cannot create workspaces"
    );
    let ws: Uuid = sqlx::query_scalar(
        "INSERT INTO workspaces (id, name) VALUES (gen_random_uuid(), 'Other') RETURNING id",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE memberships SET workspace_id = $1, role = 'owner' \
         WHERE user_id = (SELECT id FROM users WHERE email = 'o@example.com')",
    )
    .bind(ws)
    .execute(&db.pool)
    .await
    .unwrap();
    let other = browser(&login(&app, "o@example.com", &PASSWORD).await);

    let settings = json!({ "days": 30 });
    for who in [&editor, &other] {
        let r = send(
            &app,
            who,
            "PUT",
            "/api/v1/settings/retention",
            Some(settings.clone()),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        let r = send(&app, who, "POST", "/api/v1/admin/prune?dry_run=true", None).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        // Reading the instance policy and the AI budget is fine.
        let r = send(&app, who, "GET", "/api/v1/settings/retention", None).await;
        assert_eq!(r.status, StatusCode::OK);
        let r = send(&app, who, "GET", "/api/v1/ai/status", None).await;
        assert_eq!(r.status, StatusCode::OK);
    }
    let r = send(
        &app,
        &admin,
        "PUT",
        "/api/v1/settings/retention",
        Some(settings),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = send(
        &app,
        &admin,
        "POST",
        "/api/v1/admin/prune?dry_run=true",
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let r = send(&app, &admin, "GET", "/api/v1/storage", None).await;
    assert!(r.json["database_bytes"].is_i64());
}

#[tokio::test]
async fn reviews_record_the_reviewer() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let a = populate(&app, &db.pool, &owner, "a.example").await;
    let r = send(
        &app,
        &owner,
        "POST",
        &format!("/api/v1/changes/{}/review", a.change),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.json);
    let by: Option<Uuid> = sqlx::query_scalar("SELECT reviewed_by FROM changes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(by.is_some());
}

#[tokio::test]
async fn migration_backfills_existing_data_into_the_default_workspace() {
    let Some(db) = support::db::TestDb::unmigrated().await else {
        return;
    };
    let before: Vec<_> = lookout::db::MIGRATOR
        .iter()
        .filter(|m| m.version < 8)
        .cloned()
        .collect();
    sqlx::migrate::Migrator::with_migrations(before)
        .run(&db.pool)
        .await
        .unwrap();
    let (watch, channel) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query("INSERT INTO watches (id, name, url, interval_secs) VALUES ($1, 'old', 'https://x.example', 60)")
        .bind(watch)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO alert_channels (id, kind, name) VALUES ($1, 'webhook', 'old')")
        .bind(channel)
        .execute(&db.pool)
        .await
        .unwrap();

    lookout::db::migrate(&db.pool).await.unwrap();
    for table in ["watches", "alert_channels"] {
        let ws: Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT workspace_id FROM {table}"
        )))
        .fetch_one(&db.pool)
        .await
        .unwrap();
        assert_eq!(ws, Uuid::from_u128(1), "{table}");
    }
    // The first account owns the backfilled data.
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "o@example.com").await;
    let r = send(
        &app,
        &owner,
        "GET",
        &format!("/api/v1/watches/{watch}"),
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json["name"], "old");
    assert_eq!(AuthMode::Password, AuthConfig::default().mode);
}

/// A login sent from `peer` (the TCP address) with `forwarded_for`.
async fn login_via(app: &Router, peer: &str, forwarded_for: &str, email: &str) -> StatusCode {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/login")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", forwarded_for)
        .body(Body::from(
            json!({ "email": email, "password": other_password() }).to_string(),
        ))
        .unwrap();
    req.extensions_mut().insert(axum::extract::ConnectInfo(
        peer.parse::<std::net::SocketAddr>().unwrap(),
    ));
    app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn clients_behind_a_trusted_proxy_are_throttled_separately() {
    let db = test_db!();
    let app = app_with(
        db.pool.clone(),
        AuthConfig {
            login_max_attempts: 1,
            trusted_proxies: vec!["172.31.250.10/32".parse().unwrap()],
            ..AuthConfig::default()
        },
    );
    let nginx = "172.31.250.10:40000";
    // Client A uses up the per-IP limit (5 x 1) across different accounts.
    for i in 0..5 {
        let email = format!("a{i}@example.com");
        assert_eq!(
            login_via(&app, nginx, "198.51.100.1", &email).await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        login_via(&app, nginx, "198.51.100.1", "fresh@example.com").await,
        StatusCode::TOO_MANY_REQUESTS,
        "A is locked by IP"
    );
    // Client B, through the same proxy, is not.
    assert_eq!(
        login_via(&app, nginx, "198.51.100.2", "fresh@example.com").await,
        StatusCode::UNAUTHORIZED,
        "B has its own limit"
    );
    // From an untrusted peer the header is ignored: the peer is the client.
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT key FROM login_throttle WHERE key LIKE 'ip:%' ORDER BY key")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(rows, ["ip:198.51.100.1", "ip:198.51.100.2"]);
    login_via(&app, "203.0.113.7:5000", "198.51.100.9", "x@example.com").await;
    let spoofed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM login_throttle WHERE key = 'ip:198.51.100.9'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(spoofed, 0);
}

#[tokio::test]
async fn concurrent_adds_of_one_new_email_share_the_account() {
    let db = test_db!();
    let ws_b = lookout::db::WorkspaceId(Uuid::new_v4());
    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, 'B')")
        .bind(ws_b)
        .execute(&db.pool)
        .await
        .unwrap();
    let hash = lookout::auth::hash_password(&other_password()).await;
    // Many rounds of two workspaces adding the same new email at once.
    for round in 0..20 {
        let email = format!("new{round}@example.com");
        let add = |ws| {
            let (pool, email, hash) = (db.pool.clone(), email.clone(), hash.clone());
            tokio::spawn(async move {
                lookout::db::auth::add_member(
                    &pool,
                    ws,
                    &email,
                    "",
                    Some(&hash),
                    lookout::auth::Role::Viewer,
                )
                .await
            })
        };
        let (a, b) = tokio::join!(add(lookout::db::WorkspaceId::DEFAULT), add(ws_b));
        let a = a.unwrap().expect("no database error").expect("added to A");
        let b = b.unwrap().expect("no database error").expect("added to B");
        assert_eq!(a.user_id, b.user_id, "round {round}: one account");
    }
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(users, 20);
}

#[tokio::test]
async fn sign_in_rotation_is_all_or_nothing() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let first = setup_owner(&app, "o@example.com").await;
    // A refused sign-in (wrong password) keeps the browser's session.
    let r = send(
        &app,
        &first,
        "POST",
        "/api/v1/auth/login",
        Some(json!({ "email": "o@example.com", "password": other_password() })),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        send(&app, &first, "GET", "/api/v1/me", None).await.status,
        StatusCode::OK
    );
    // A stale verification creates nothing and ends nothing.
    let user: Uuid = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let old_cookie = lookout::auth::sha256(first.cookie.as_deref().unwrap());
    let created = lookout::db::auth::create_session(
        &db.pool,
        &lookout::db::auth::NewSession {
            verified_hash: Some("not the current hash"),
            token_hash: &[9; 32],
            user_id: user,
            workspace: lookout::db::WorkspaceId::DEFAULT,
            csrf_token: "c",
            ip: None,
            user_agent: None,
            ttl: Duration::from_secs(60),
            replaces: Some(&old_cookie),
        },
    )
    .await
    .unwrap();
    assert!(created.is_none());
    assert_eq!(
        send(&app, &first, "GET", "/api/v1/me", None).await.status,
        StatusCode::OK,
        "the old session survives a refused rotation"
    );
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(sessions, 1);
}

// =============================================================================
// #83: Email password reset
// =============================================================================

fn app_with_smtp(pool: PgPool, auth: AuthConfig, smtp_url: Option<String>) -> Router {
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(2),
            max_body_bytes: 1024 * 1024,
            max_redirects: 0,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy::default(),
    )
    .unwrap();
    let mut alert_cfg = support::alert_config();
    alert_cfg.smtp = smtp_url.map(|url| lookout::config::SmtpConfig {
        url: lookout::config::Secret::new(url),
        from: "Lookout <lookout@example.com>".into(),
    });
    let alerting = lookout::alert::Alerting::new(
        Some(support::keyring()),
        &alert_cfg,
        SsrfPolicy::default(),
        default_user_agent(),
    )
    .unwrap();
    let state = AppState {
        pool,
        max_page_size: 200,
        previewer: Previewer::new(fetcher, AnalysisConfig::default()),
        alerting,
        ai: Default::default(),
        data: Default::default(),
        auth,
    };
    router(state, Vec::new())
}

fn extract_reset_token(raw_email: &str) -> String {
    // Handle both raw and quoted-printable line wrapping (`=\r\n` or `=3D`).
    let normalized = raw_email
        .replace("=\r\n", "")
        .replace("=\n", "")
        .replace("=3D", "=");
    let marker = "reset-password?token=";
    let start = normalized
        .find(marker)
        .unwrap_or_else(|| panic!("no reset token link in email:\n{raw_email}"))
        + marker.len();
    normalized[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect()
}

#[tokio::test]
async fn password_reset_requires_smtp_and_reports_availability_in_session() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let s = send(&app, &Who::default(), "GET", "/api/v1/auth/session", None).await;
    assert_eq!(s.json["password_reset_enabled"], false);
    assert_eq!(s.json["oidc_enabled"], false);

    let r = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/request",
        Some(json!({ "email": "owner@example.com" })),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json["code"], "smtp_not_configured");
}

#[tokio::test]
async fn password_reset_email_flow_is_single_use_non_enumerating_and_revokes_sessions() {
    let db = test_db!();
    let sink = support::smtp::SmtpSink::start(None).await;

    // Plaintext smtp:// must NOT send reset links by default.
    let app_default = app_with_smtp(db.pool.clone(), AuthConfig::default(), Some(sink.url()));
    let s_plain = send(
        &app_default,
        &Who::default(),
        "GET",
        "/api/v1/auth/session",
        None,
    )
    .await;
    assert_eq!(s_plain.json["password_reset_enabled"], false);
    let r_plain = send(
        &app_default,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/request",
        Some(json!({ "email": "owner@example.com" })),
    )
    .await;
    assert_eq!(r_plain.status, StatusCode::BAD_REQUEST);
    assert_eq!(r_plain.json["code"], "smtp_not_configured");

    // Opting in explicitly for a trusted local relay enables plaintext reset delivery.
    let app = app_with_smtp(
        db.pool.clone(),
        AuthConfig {
            password_reset_allow_insecure_smtp: true,
            ..AuthConfig::default()
        },
        Some(sink.url()),
    );

    let s = send(&app, &Who::default(), "GET", "/api/v1/auth/session", None).await;
    assert_eq!(s.json["password_reset_enabled"], true);

    let owner = setup_owner(&app, "owner@example.com").await;

    // Non-existent user gets the exact same 202 response and sends no email.
    let unknown = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/request",
        Some(json!({ "email": "nobody@example.com" })),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::ACCEPTED);
    assert!(sink.messages().is_empty());

    // Lock the account via login_throttle to prove reset lifts the lockout.
    sqlx::query(
        "INSERT INTO login_throttle (key, failures, locked_until) VALUES ($1, 10, now() + interval '1 hour')",
    )
    .bind(lookout::auth::email_key("owner@example.com"))
    .execute(&db.pool)
    .await
    .unwrap();

    // Existing user gets the exact same 202 response body and receives an email.
    let known = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/request",
        Some(json!({ "email": "owner@example.com" })),
    )
    .await;
    assert_eq!(known.status, StatusCode::ACCEPTED);
    assert_eq!(known.json, unknown.json);

    let messages = sink.messages();
    assert_eq!(messages.len(), 1);
    let token = extract_reset_token(&messages[0]);
    assert!(token.len() >= 32, "token should be 256-bit random: {token}");

    // Confirm with a new password.
    let new_pw = other_password();
    let confirm = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/confirm",
        Some(json!({ "token": token, "new_password": new_pw })),
    )
    .await;
    assert_eq!(confirm.status, StatusCode::NO_CONTENT, "{}", confirm.json);

    // Previous session was revoked.
    assert_eq!(
        send(&app, &owner, "GET", "/api/v1/me", None).await.status,
        StatusCode::UNAUTHORIZED
    );

    // Single-use: reusing the token fails.
    let reuse = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/confirm",
        Some(json!({ "token": token, "new_password": other_password() })),
    )
    .await;
    assert_eq!(reuse.status, StatusCode::BAD_REQUEST);
    assert_eq!(reuse.json["code"], "invalid_reset_token");

    // Lockout was lifted and new password works (old password fails).
    assert_eq!(
        login(&app, "owner@example.com", &PASSWORD).await.status,
        StatusCode::UNAUTHORIZED
    );
    let signed_in = login(&app, "owner@example.com", &new_pw).await;
    assert_eq!(signed_in.status, StatusCode::OK, "{}", signed_in.json);

    // Expired token is rejected.
    let expired_secret = lookout::auth::random_secret();
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO password_reset_tokens (id, user_id, token_hash, expires_at) \
         VALUES (gen_random_uuid(), $1, $2, now() - interval '1 minute')",
    )
    .bind(user_id)
    .bind(lookout::auth::sha256(&expired_secret))
    .execute(&db.pool)
    .await
    .unwrap();
    let expired = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/confirm",
        Some(json!({ "token": expired_secret, "new_password": other_password() })),
    )
    .await;
    assert_eq!(expired.status, StatusCode::BAD_REQUEST);
    assert_eq!(expired.json["code"], "invalid_reset_token");

    // Changing password via set_password invalidates any outstanding reset token.
    let stale_reset_secret = lookout::auth::random_secret();
    sqlx::query(
        "INSERT INTO password_reset_tokens (id, user_id, token_hash, expires_at) \
         VALUES (gen_random_uuid(), $1, $2, now() + interval '1 hour')",
    )
    .bind(user_id)
    .bind(lookout::auth::sha256(&stale_reset_secret))
    .execute(&db.pool)
    .await
    .unwrap();
    let rotated = lookout::auth::hash_password(&other_password()).await;
    assert!(
        lookout::db::auth::set_password(&db.pool, user_id, &rotated, None, None, None)
            .await
            .unwrap()
    );
    let invalidated = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/confirm",
        Some(json!({ "token": stale_reset_secret, "new_password": other_password() })),
    )
    .await;
    assert_eq!(invalidated.status, StatusCode::BAD_REQUEST);
    assert_eq!(invalidated.json["code"], "invalid_reset_token");

    // Rate limiting: 5 requests within the window locks the reset bucket.
    for _ in 0..4 {
        let r = send(
            &app,
            &Who::default(),
            "POST",
            "/api/v1/auth/password-reset/request",
            Some(json!({ "email": "owner@example.com" })),
        )
        .await;
        assert_eq!(r.status, StatusCode::ACCEPTED);
    }
    let throttled = send(
        &app,
        &Who::default(),
        "POST",
        "/api/v1/auth/password-reset/request",
        Some(json!({ "email": "owner@example.com" })),
    )
    .await;
    assert_eq!(throttled.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(throttled.json["code"], "too_many_attempts");

    // Audit entries recorded for both request and completion.
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_entries WHERE action LIKE 'auth.password_reset_%' ORDER BY action",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert!(actions.contains(&"auth.password_reset_requested".to_owned()));
    assert!(actions.contains(&"auth.password_reset_completed".to_owned()));
}

// =============================================================================
// #84: OIDC sign-in (Authorization Code + PKCE with in-process OIDC provider)
// =============================================================================

struct MockOidcProvider {
    issuer: String,
    expected_client_id: String,
    expected_client_secret: String,
    pending: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, MockAuthGrant>>>,
}

#[derive(Clone)]
struct MockAuthGrant {
    code_challenge: String,
    nonce: String,
    redirect_uri: String,
    sub: String,
    email: String,
    email_verified: Option<bool>,
    name: String,
    omit_email_in_id_token: bool,
}

impl MockOidcProvider {
    async fn start(client_id: &str, client_secret: &str) -> Self {
        use aws_lc_rs::rand::SystemRandom;
        use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
        use base64::Engine;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;

        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let key = std::sync::Arc::new(
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref()).unwrap(),
        );
        let pub_bytes = key.public_key().as_ref();
        let jwk = json!({
            "kty": "EC",
            "kid": "mock-key-1",
            "use": "sig",
            "alg": "ES256",
            "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]),
        });

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let issuer = format!("http://{addr}/dex");
        let pending = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
            String,
            MockAuthGrant,
        >::new()));
        let access_tokens =
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
                String,
                MockAuthGrant,
            >::new()));

        let iss_disc = issuer.clone();
        let jwk_val = jwk.clone();
        let pending_tok = pending.clone();
        let tokens_tok = access_tokens.clone();
        let key_tok = key.clone();
        let iss_tok = issuer.clone();
        let cid = client_id.to_owned();
        let csec = client_secret.to_owned();
        let tokens_ui = access_tokens.clone();

        let idp = Router::new()
            .route(
                "/dex/.well-known/openid-configuration",
                axum::routing::get(move || {
                    let iss = iss_disc.clone();
                    async move {
                        axum::Json(json!({
                            "issuer": iss,
                            "authorization_endpoint": format!("{iss}/auth"),
                            "token_endpoint": format!("{iss}/token"),
                            "jwks_uri": format!("{iss}/keys"),
                            "userinfo_endpoint": format!("{iss}/userinfo"),
                        }))
                    }
                }),
            )
            .route(
                "/dex/keys",
                axum::routing::get(move || {
                    let jwk = jwk_val.clone();
                    async move { axum::Json(json!({ "keys": [jwk] })) }
                }),
            )
            .route(
                "/dex/token",
                axum::routing::post(move |headers: axum::http::HeaderMap, body: String| {
                    let pending = pending_tok.clone();
                    let tokens = tokens_tok.clone();
                    let key = key_tok.clone();
                    let iss = iss_tok.clone();
                    let cid = cid.clone();
                    let csec = csec.clone();
                    async move {
                        use base64::engine::general_purpose::STANDARD;
                        let params: std::collections::HashMap<String, String> =
                            url::form_urlencoded::parse(body.as_bytes())
                                .into_owned()
                                .collect();
                        let code = params.get("code").cloned().unwrap_or_default();
                        let verifier = params.get("code_verifier").cloned().unwrap_or_default();
                        let redirect_uri = params.get("redirect_uri").cloned().unwrap_or_default();
                        let (got_cid, got_csec) = if let Some(basic) = headers
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.strip_prefix("Basic "))
                        {
                            let decoded =
                                String::from_utf8(STANDARD.decode(basic).unwrap_or_default())
                                    .unwrap_or_default();
                            let (u, p) = decoded.split_once(':').unwrap_or_default();
                            let decode_part = |s: &str| {
                                url::form_urlencoded::parse(format!("k={s}").as_bytes())
                                    .next()
                                    .map(|(_, v)| v.into_owned())
                                    .unwrap_or_default()
                            };
                            (decode_part(u), decode_part(p))
                        } else {
                            (
                                params.get("client_id").cloned().unwrap_or_default(),
                                params.get("client_secret").cloned().unwrap_or_default(),
                            )
                        };
                        let grant = pending.lock().unwrap().remove(&code);
                        let Some(grant) = grant else {
                            return (
                                StatusCode::BAD_REQUEST,
                                axum::Json(json!({ "error": "invalid_grant" })),
                            );
                        };
                        if got_cid != cid
                            || got_csec != csec
                            || redirect_uri != grant.redirect_uri
                            || lookout::oidc::OidcClient::pkce_challenge(&verifier)
                                != grant.code_challenge
                        {
                            return (
                                StatusCode::BAD_REQUEST,
                                axum::Json(json!({ "error": "invalid_request" })),
                            );
                        }
                        let now = chrono::Utc::now().timestamp();
                        let mut claims = json!({
                            "iss": iss,
                            "sub": grant.sub,
                            "aud": cid,
                            "exp": now + 600,
                            "iat": now,
                            "nonce": grant.nonce,
                            "name": grant.name,
                        });
                        if !grant.omit_email_in_id_token {
                            claims["email"] = json!(grant.email);
                            if let Some(verified) = grant.email_verified {
                                claims["email_verified"] = json!(verified);
                            }
                        }
                        let header = json!({ "alg": "ES256", "kid": "mock-key-1", "typ": "JWT" });
                        let h = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
                        let p = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
                        let input = format!("{h}.{p}");
                        let sig = key.sign(&SystemRandom::new(), input.as_bytes()).unwrap();
                        let id_token = format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));
                        let access_token = lookout::auth::random_secret();
                        tokens.lock().unwrap().insert(access_token.clone(), grant);
                        (
                            StatusCode::OK,
                            axum::Json(json!({
                                "access_token": access_token,
                                "token_type": "Bearer",
                                "id_token": id_token,
                            })),
                        )
                    }
                }),
            )
            .route(
                "/dex/userinfo",
                axum::routing::get(move |headers: axum::http::HeaderMap| {
                    let tokens = tokens_ui.clone();
                    async move {
                        let tok = headers
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.strip_prefix("Bearer "))
                            .unwrap_or_default();
                        match tokens.lock().unwrap().get(tok).cloned() {
                            Some(g) => {
                                let mut body = json!({
                                    "sub": g.sub,
                                    "email": g.email,
                                    "name": g.name,
                                });
                                if let Some(verified) = g.email_verified {
                                    body["email_verified"] = json!(verified);
                                }
                                (StatusCode::OK, axum::Json(body))
                            }
                            None => (
                                StatusCode::UNAUTHORIZED,
                                axum::Json(json!({ "error": "invalid_token" })),
                            ),
                        }
                    }
                }),
            );

        tokio::spawn(async move {
            axum::serve(listener, idp).await.unwrap();
        });

        Self {
            issuer,
            expected_client_id: client_id.to_owned(),
            expected_client_secret: client_secret.to_owned(),
            pending,
        }
    }

    fn oidc_config(
        &self,
        allow_signup: bool,
        default_role: lookout::auth::Role,
    ) -> lookout::auth::OidcConfig {
        lookout::auth::OidcConfig {
            issuer: self.issuer.clone(),
            client_id: self.expected_client_id.clone(),
            client_secret: Some(lookout::config::Secret::new(&self.expected_client_secret)),
            token_auth_method: lookout::auth::OidcTokenAuthMethod::ClientSecretBasic,
            scopes: "openid email profile".into(),
            allow_signup,
            default_role,
            provider_name: "Dex".into(),
            allow_insecure_http_loopback_for_tests: true,
        }
    }

    /// Simulate the user authenticating at the provider's `/auth` URL and
    /// returning the authorisation `code` + `state` to pass to Lookout's callback.
    fn approve(
        &self,
        authorize_location: &str,
        sub: &str,
        email: &str,
        name: &str,
        omit_email_in_id_token: bool,
    ) -> (String, String) {
        self.approve_with_verified(
            authorize_location,
            sub,
            email,
            Some(true),
            name,
            omit_email_in_id_token,
        )
    }

    fn approve_with_verified(
        &self,
        authorize_location: &str,
        sub: &str,
        email: &str,
        email_verified: Option<bool>,
        name: &str,
        omit_email_in_id_token: bool,
    ) -> (String, String) {
        let parsed = url::Url::parse(authorize_location).unwrap();
        let q: std::collections::HashMap<String, String> =
            parsed.query_pairs().into_owned().collect();
        assert_eq!(q.get("response_type").map(String::as_str), Some("code"));
        assert_eq!(
            q.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        let state = q["state"].clone();
        let code = lookout::auth::random_secret();
        self.pending.lock().unwrap().insert(
            code.clone(),
            MockAuthGrant {
                code_challenge: q["code_challenge"].clone(),
                nonce: q["nonce"].clone(),
                redirect_uri: q["redirect_uri"].clone(),
                sub: sub.to_owned(),
                email: email.to_owned(),
                email_verified,
                name: name.to_owned(),
                omit_email_in_id_token,
            },
        );
        (code, state)
    }
}

fn cookie_from_headers(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    let prefix = format!("{name}=");
    headers.get_all(header::SET_COOKIE).iter().find_map(|v| {
        let s = v.to_str().ok()?;
        let rest = s.strip_prefix(&prefix)?;
        let val = rest.split(';').next()?;
        (!val.is_empty()).then(|| val.to_owned())
    })
}

#[tokio::test]
async fn oidc_authorization_code_pkce_jit_and_login_csrf_protection() {
    let db = test_db!();
    let idp = MockOidcProvider::start("lookout-client", "mock-client-secret").await;

    // 1. Signup disabled rejects unknown user.
    let app_no_signup = app_with(
        db.pool.clone(),
        AuthConfig {
            mode: AuthMode::Oidc,
            oidc: Some(idp.oidc_config(false, lookout::auth::Role::Viewer)),
            ..AuthConfig::default()
        },
    );

    let sess = send(
        &app_no_signup,
        &Who::default(),
        "GET",
        "/api/v1/auth/session",
        None,
    )
    .await;
    assert_eq!(sess.json["auth_mode"], "oidc");
    assert_eq!(sess.json["setup_required"], false);
    assert_eq!(sess.json["oidc_enabled"], true);
    assert_eq!(sess.json["oidc_provider_name"], "Dex");
    assert_eq!(sess.json["password_reset_enabled"], false);

    // Password login and setup are disabled in OIDC-only mode.
    assert_eq!(
        login(&app_no_signup, "a@example.com", &PASSWORD).await.json["code"],
        "auth_mode_oidc"
    );

    let start = send(
        &app_no_signup,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start?next=/watches",
        None,
    )
    .await;
    assert_eq!(start.status, StatusCode::FOUND);
    let binding = cookie_from_headers(&start.headers, "lookout_oidc_state").unwrap();
    let loc = start.headers[header::LOCATION].to_str().unwrap();
    let (code, state) = idp.approve(loc, "sub-1", "alice@example.com", "Alice", false);

    // Missing binding cookie (Login CSRF) is rejected cleanly without consuming state.
    let no_cookie = app_no_signup
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code}&state={state}"
            ))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_cookie.status(), StatusCode::FOUND);
    assert!(
        no_cookie.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .ends_with("/login?error=oidc_invalid_state")
    );

    // With binding cookie, signup_disabled rejects unknown email.
    let cb = app_no_signup
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code}&state={state}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb.status(), StatusCode::FOUND);
    assert!(
        cb.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .ends_with("/login?error=oidc_signup_disabled")
    );

    // 2. Allow signup: first user becomes owner, second user gets default_role (editor).
    let app_jit = app_with(
        db.pool.clone(),
        AuthConfig {
            mode: AuthMode::Oidc,
            oidc: Some(idp.oidc_config(true, lookout::auth::Role::Editor)),
            ..AuthConfig::default()
        },
    );

    // First user signs in (using userinfo fallback for email!).
    let start1 = send(
        &app_jit,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start?next=/watches",
        None,
    )
    .await;
    let binding1 = cookie_from_headers(&start1.headers, "lookout_oidc_state").unwrap();
    let (code1, state1) = idp.approve(
        start1.headers[header::LOCATION].to_str().unwrap(),
        "sub-1",
        "alice@example.com",
        "Alice",
        true, // omit email from ID token to exercise userinfo endpoint!
    );
    let cb1 = app_jit
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code1}&state={state1}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding1}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb1.status(), StatusCode::FOUND);
    assert_eq!(
        cb1.headers()[header::LOCATION].to_str().unwrap(),
        "https://lookout.example/watches"
    );
    let alice_cookie = cookie_from_headers(cb1.headers(), "lookout_session").unwrap();
    let alice_sess = send(
        &app_jit,
        &Who {
            cookie: Some(alice_cookie.clone()),
            ..Who::default()
        },
        "GET",
        "/api/v1/auth/session",
        None,
    )
    .await;
    assert_eq!(alice_sess.json["authenticated"], true);
    assert_eq!(alice_sess.json["role"], "owner", "first OIDC user is owner");
    assert_eq!(alice_sess.json["user"]["email"], "alice@example.com");

    // Replaying the same callback state fails.
    let replay = app_jit
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code1}&state={state1}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding1}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        replay.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .ends_with("/login?error=oidc_invalid_state")
    );

    // Second user gets default_role (editor).
    let start2 = send(
        &app_jit,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start",
        None,
    )
    .await;
    let binding2 = cookie_from_headers(&start2.headers, "lookout_oidc_state").unwrap();
    let (code2, state2) = idp.approve(
        start2.headers[header::LOCATION].to_str().unwrap(),
        "sub-2",
        "bob@example.com",
        "Bob",
        false,
    );
    let cb2 = app_jit
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code2}&state={state2}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding2}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    let bob_cookie = cookie_from_headers(cb2.headers(), "lookout_session").unwrap();
    let bob_sess = send(
        &app_jit,
        &Who {
            cookie: Some(bob_cookie),
            ..Who::default()
        },
        "GET",
        "/api/v1/auth/session",
        None,
    )
    .await;
    assert_eq!(bob_sess.json["role"], "editor");
    assert_eq!(bob_sess.json["user"]["email"], "bob@example.com");

    // Returning user maps by (issuer, subject) without creating a duplicate account.
    let start3 = send(
        &app_jit,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start",
        None,
    )
    .await;
    let binding3 = cookie_from_headers(&start3.headers, "lookout_oidc_state").unwrap();
    let (code3, state3) = idp.approve(
        start3.headers[header::LOCATION].to_str().unwrap(),
        "sub-1",
        "alice@example.com",
        "Alice",
        false,
    );
    let cb3 = app_jit
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code3}&state={state3}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding3}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(cookie_from_headers(cb3.headers(), "lookout_session").is_some());
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(users, 2);

    // 3. OIDC alongside password mode links an existing password account by email.
    let app_hybrid = app_with(
        db.pool.clone(),
        AuthConfig {
            mode: AuthMode::Password,
            oidc: Some(idp.oidc_config(false, lookout::auth::Role::Viewer)),
            ..AuthConfig::default()
        },
    );
    let start4 = send(
        &app_hybrid,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start",
        None,
    )
    .await;
    let binding4 = cookie_from_headers(&start4.headers, "lookout_oidc_state").unwrap();
    let (code4, state4) = idp.approve(
        start4.headers[header::LOCATION].to_str().unwrap(),
        "sub-1",
        "alice@example.com",
        "Alice",
        false,
    );
    let cb4 = app_hybrid
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code4}&state={state4}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding4}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert!(cookie_from_headers(cb4.headers(), "lookout_session").is_some());
}

#[tokio::test]
async fn oidc_requires_https_verified_email_and_supports_client_secret_post() {
    let db = test_db!();
    let idp = MockOidcProvider::start("lookout-client", "mock-client-secret").await;

    // 1. Without the test-only loopback opt-in, an HTTP issuer is rejected before discovery.
    let mut strict_cfg = idp.oidc_config(true, lookout::auth::Role::Viewer);
    strict_cfg.allow_insecure_http_loopback_for_tests = false;
    let strict_client = lookout::oidc::OidcClient::new(strict_cfg).unwrap();
    let err = strict_client.discovery().await.unwrap_err();
    assert!(
        err.to_string().contains("must use https"),
        "unexpected error: {err}"
    );

    // 2. Existing local account cannot be linked when `email_verified` is omitted.
    let mut post_cfg = idp.oidc_config(false, lookout::auth::Role::Viewer);
    post_cfg.token_auth_method = lookout::auth::OidcTokenAuthMethod::ClientSecretPost;
    let app_post = app_with(
        db.pool.clone(),
        AuthConfig {
            mode: AuthMode::Password,
            oidc: Some(post_cfg),
            ..AuthConfig::default()
        },
    );
    let _owner = setup_owner(&app_post, "victim@example.com").await;

    let start_unverified = send(
        &app_post,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start",
        None,
    )
    .await;
    let binding = cookie_from_headers(&start_unverified.headers, "lookout_oidc_state").unwrap();
    let (code, state) = idp.approve_with_verified(
        start_unverified.headers[header::LOCATION].to_str().unwrap(),
        "attacker-sub",
        "victim@example.com",
        None, // email_verified omitted!
        "Attacker",
        false,
    );
    let cb_unverified = app_post
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code}&state={state}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_unverified.status(), StatusCode::FOUND);
    assert!(
        cb_unverified.headers()[header::LOCATION]
            .to_str()
            .unwrap()
            .ends_with("/login?error=oidc_failed"),
        "omitted email_verified must be rejected"
    );
    assert!(cookie_from_headers(cb_unverified.headers(), "lookout_session").is_none());
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM oidc_identities")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(links, 0, "unverified email must never bind an OIDC subject");

    // 3. Verified email with `client_secret_post` succeeds and links the account.
    let start_ok = send(
        &app_post,
        &Who::default(),
        "GET",
        "/api/v1/auth/oidc/start",
        None,
    )
    .await;
    let binding_ok = cookie_from_headers(&start_ok.headers, "lookout_oidc_state").unwrap();
    let (code_ok, state_ok) = idp.approve(
        start_ok.headers[header::LOCATION].to_str().unwrap(),
        "legit-sub",
        "victim@example.com",
        "Owner",
        false,
    );
    let cb_ok = app_post
        .clone()
        .oneshot(
            Request::get(format!(
                "/api/v1/auth/oidc/callback?code={code_ok}&state={state_ok}"
            ))
            .header(header::COOKIE, format!("lookout_oidc_state={binding_ok}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb_ok.status(), StatusCode::FOUND);
    assert!(cookie_from_headers(cb_ok.headers(), "lookout_session").is_some());
}

// =============================================================================
// #85: Audit log (recording, owner-only API, filters, pagination, retention)
// =============================================================================

#[tokio::test]
async fn audit_log_records_actions_filters_paginates_and_prunes_by_retention() {
    let db = test_db!();
    let app = app(db.pool.clone());
    let owner = setup_owner(&app, "owner@example.com").await;

    // Add an editor & viewer to verify owner-only access and member audit entries.
    let editor_resp = send(
        &app,
        &owner,
        "POST",
        "/api/v1/members",
        Some(json!({ "email": "editor@example.com", "role": "editor", "password": &*PASSWORD })),
    )
    .await;
    assert_eq!(editor_resp.status, StatusCode::CREATED);
    let editor_id = editor_resp.json["user_id"].as_str().unwrap().to_owned();
    let editor = browser(&login(&app, "editor@example.com", &PASSWORD).await);

    // Failed login records auth.login_failed.
    assert_eq!(
        login(&app, "editor@example.com", &other_password())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );

    // Non-owners cannot read GET /api/v1/audit.
    assert_eq!(
        send(&app, &editor, "GET", "/api/v1/audit", None)
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    // Token create + revoke, watch create + update + delete, channel create + delete,
    // member role update, retention settings update.
    let tok_resp = send(
        &app,
        &owner,
        "POST",
        "/api/v1/tokens",
        Some(json!({ "name": "ci" })),
    )
    .await;
    assert_eq!(tok_resp.status, StatusCode::CREATED);
    let tok_id = tok_resp.json["id"].as_str().unwrap();
    assert_eq!(
        send(
            &app,
            &owner,
            "DELETE",
            &format!("/api/v1/tokens/{tok_id}"),
            None
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );

    let watch_resp = send(
        &app,
        &owner,
        "POST",
        "/api/v1/watches",
        Some(json!({ "name": "Site", "url": "https://site.example/", "interval_secs": 300 })),
    )
    .await;
    assert_eq!(watch_resp.status, StatusCode::CREATED);
    let watch_id = watch_resp.json["id"].as_str().unwrap();
    assert_eq!(
        send(
            &app,
            &owner,
            "PATCH",
            &format!("/api/v1/watches/{watch_id}"),
            Some(json!({ "name": "Site v2" })),
        )
        .await
        .status,
        StatusCode::OK
    );
    assert_eq!(
        send(
            &app,
            &owner,
            "DELETE",
            &format!("/api/v1/watches/{watch_id}"),
            None
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );

    let chan_resp = send(
        &app,
        &owner,
        "POST",
        "/api/v1/channels",
        Some(json!({
            "kind": "webhook",
            "name": "Hook",
            "url": "https://hooks.site.example/cb",
            "secret": "super-secret-signing-key-1234",
        })),
    )
    .await;
    assert_eq!(chan_resp.status, StatusCode::CREATED);
    let chan_id = chan_resp.json["id"].as_str().unwrap();
    assert_eq!(
        send(
            &app,
            &owner,
            "DELETE",
            &format!("/api/v1/channels/{chan_id}"),
            None
        )
        .await
        .status,
        StatusCode::NO_CONTENT
    );

    assert_eq!(
        send(
            &app,
            &owner,
            "PATCH",
            &format!("/api/v1/members/{editor_id}"),
            Some(json!({ "role": "viewer" })),
        )
        .await
        .status,
        StatusCode::OK
    );

    assert_eq!(
        send(
            &app,
            &owner,
            "PUT",
            "/api/v1/settings/retention",
            Some(json!({ "audit_days": 30 })),
        )
        .await
        .status,
        StatusCode::OK
    );

    // Owner fetches full audit log and verifies every expected action is present.
    let all = send(&app, &owner, "GET", "/api/v1/audit?limit=100", None).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.json);
    let items = all.json["items"].as_array().unwrap();
    let actions: std::collections::HashSet<&str> = items
        .iter()
        .map(|i| i["action"].as_str().unwrap())
        .collect();
    for expected in [
        "auth.setup",
        "auth.login",
        "auth.login_failed",
        "member.added",
        "member.role_updated",
        "token.created",
        "token.revoked",
        "watch.created",
        "watch.updated",
        "watch.deleted",
        "channel.created",
        "channel.deleted",
        "settings.retention_updated",
    ] {
        assert!(
            actions.contains(expected),
            "missing {expected} in {actions:?}"
        );
    }

    // Filtering by action & target_type.
    let only_deletes = send(
        &app,
        &owner,
        "GET",
        "/api/v1/audit?action=watch.deleted&target_type=watch",
        None,
    )
    .await;
    assert_eq!(only_deletes.status, StatusCode::OK);
    let delete_items = only_deletes.json["items"].as_array().unwrap();
    assert_eq!(delete_items.len(), 1);
    assert_eq!(delete_items[0]["target_id"], watch_id);
    assert_eq!(delete_items[0]["actor_email"], "owner@example.com");

    // Cursor pagination walks through every entry without duplicates.
    let mut seen_ids = std::collections::HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let uri = match &cursor {
            Some(c) => format!("/api/v1/audit?limit=3&cursor={c}"),
            None => "/api/v1/audit?limit=3".to_owned(),
        };
        let page = send(&app, &owner, "GET", &uri, None).await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.json);
        for item in page.json["items"].as_array().unwrap() {
            assert!(seen_ids.insert(item["id"].as_str().unwrap().to_owned()));
        }
        pages += 1;
        cursor = page.json["next_cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    assert!(pages >= 4);
    assert_eq!(seen_ids.len(), items.len());

    // Epic 14 retention pruning prunes audit entries older than audit_days (30).
    let old_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO audit_entries (id, action, target_type, details, workspace_id, created_at) \
         VALUES ($1, 'auth.login', 'user', '{}', '00000000-0000-0000-0000-000000000001', \
                 now() - interval '60 days')",
    )
    .bind(old_id)
    .execute(&db.pool)
    .await
    .unwrap();
    let report = lookout::retention::prune(
        &db.pool,
        lookout::retention::Policy::default(),
        100,
        false,
        lookout::db::audit::Actor::INSTANCE,
    )
    .await
    .unwrap();
    assert_eq!(report.audit_entries, 1);
    let still_there: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_entries WHERE id = $1")
        .bind(old_id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(still_there, 0);
}
