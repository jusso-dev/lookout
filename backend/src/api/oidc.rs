//! OpenID Connect sign-in routes (`GET /api/v1/auth/oidc/start` and
//! `GET /api/v1/auth/oidc/callback`, #84).

use std::time::Duration;

use axum::extract::{Extension, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::AppState;
use super::access::{self, ClientIp};
use super::error::ApiError;
use super::extract::Query;
use crate::auth::{self, AuthMode};
use crate::db::audit::{self, Actor};
use crate::db::auth::{self as store, NewSession, OidcUserError};
use crate::metrics::METRICS;
use crate::oidc::OidcClient;

/// Ephemeral PKCE/state record lifetime (10 minutes).
const OIDC_STATE_TTL_SECS: u64 = 600;

#[derive(Debug, Default, Deserialize)]
pub struct StartParams {
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct CallbackParams {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// Only allow relative in-app paths starting with a single `/` and containing
/// no backslashes or ASCII control characters.
fn safe_next(next: Option<&str>) -> String {
    match next {
        Some(s)
            if s.starts_with('/')
                && !s.starts_with("//")
                && !s.contains('\\')
                && !s.bytes().any(|b| b < 0x20 || b == 0x7f) =>
        {
            s.to_owned()
        }
        _ => "/".to_owned(),
    }
}

fn callback_url(state: &AppState) -> String {
    state
        .alerting
        .public_url
        .join("api/v1/auth/oidc/callback")
        .map_or_else(|_| "/api/v1/auth/oidc/callback".to_owned(), String::from)
}

/// Resolve an in-app destination relative to `public_url` without ever
/// changing the URL's authority or escaping a subpath deployment prefix.
fn resolve_ui_url(public_url: &url::Url, path: &str) -> String {
    let fallback = public_url.as_str().to_owned();
    let normalized_input = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    if normalized_input.starts_with("//")
        || normalized_input.contains('\\')
        || normalized_input.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return fallback;
    }
    // Parse against a fixed sentinel origin so URL normalization resolves `.`
    // and `..` segments while proving the input cannot override scheme/host.
    let Ok(parsed) = url::Url::parse(&format!("https://sentinel.invalid{normalized_input}")) else {
        return fallback;
    };
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("sentinel.invalid")
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return fallback;
    }
    let base_prefix = if public_url.path().ends_with('/') {
        public_url.path().to_owned()
    } else {
        format!("{}/", public_url.path())
    };
    let rel = parsed.path().trim_start_matches('/');
    let mut resolved = public_url.clone();
    resolved.set_path(&format!("{base_prefix}{rel}"));
    resolved.set_query(parsed.query());
    resolved.set_fragment(parsed.fragment());

    if resolved.origin() != public_url.origin() || !resolved.path().starts_with(&base_prefix) {
        return fallback;
    }
    resolved.into()
}

fn ui_url(state: &AppState, path: &str) -> String {
    resolve_ui_url(&state.alerting.public_url, path)
}

fn redirect_with_cookies(location: &str, cookies: &[String]) -> Response {
    let mut builder = Response::builder().status(StatusCode::FOUND);
    if let Ok(loc) = HeaderValue::from_str(location) {
        builder = builder.header(header::LOCATION, loc);
    }
    for cookie in cookies {
        if let Ok(val) = HeaderValue::from_str(cookie) {
            builder = builder.header(header::SET_COOKIE, val);
        }
    }
    builder
        .body(axum::body::Body::empty())
        .expect("redirect response")
}

fn oidc_error_redirect(state: &AppState, code: &str) -> Response {
    let clear = access::oidc_state_set_cookie(state, None, 0);
    let target = ui_url(state, &format!("login?error={code}"));
    redirect_with_cookies(&target, &[clear])
}

/// `GET /api/v1/auth/oidc/start`: initiate Authorization Code + PKCE (S256).
pub async fn start(
    State(state): State<AppState>,
    oidc: Option<Extension<OidcClient>>,
    Query(params): Query<StartParams>,
) -> Result<Response, ApiError> {
    if state.auth.mode == AuthMode::None {
        return Err(ApiError::bad_request(
            "auth_disabled",
            "sign-in is off because LOOKOUT_AUTH_MODE=none",
        ));
    }
    let Some(Extension(client)) = oidc else {
        return Err(ApiError::bad_request(
            "oidc_disabled",
            "OIDC sign-in is not configured on this instance",
        ));
    };

    let flow_state = auth::random_secret();
    let binding = auth::random_secret();
    let nonce = auth::random_secret();
    let pkce_verifier = auth::random_secret();
    let code_challenge = OidcClient::pkce_challenge(&pkce_verifier);
    let redirect_next = safe_next(params.next.as_deref());
    let redirect_uri = callback_url(&state);

    let authorize_url = client
        .authorization_url(&redirect_uri, &flow_state, &nonce, &code_challenge)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "OIDC discovery failed during start");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "fetch_failed",
                "could not contact the identity provider",
            )
        })?;

    store::create_oidc_state(
        &state.pool,
        &auth::sha256(&flow_state),
        &auth::sha256(&binding),
        &nonce,
        &pkce_verifier,
        &redirect_next,
        Duration::from_secs(OIDC_STATE_TTL_SECS),
    )
    .await?;

    let cookie = access::oidc_state_set_cookie(&state, Some(&binding), OIDC_STATE_TTL_SECS);
    Ok(redirect_with_cookies(&authorize_url, &[cookie]))
}

/// `GET /api/v1/auth/oidc/callback`: complete Authorization Code + PKCE flow.
pub async fn callback(
    State(state): State<AppState>,
    oidc: Option<Extension<OidcClient>>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(params): Query<CallbackParams>,
) -> Result<Response, ApiError> {
    if state.auth.mode == AuthMode::None {
        return Err(ApiError::bad_request(
            "auth_disabled",
            "sign-in is off because LOOKOUT_AUTH_MODE=none",
        ));
    }
    let Some(Extension(client)) = oidc else {
        return Err(ApiError::bad_request(
            "oidc_disabled",
            "OIDC sign-in is not configured on this instance",
        ));
    };

    if params.error.is_some() {
        record_oidc_failure(&state, ip, "provider_denied").await;
        return Ok(oidc_error_redirect(&state, "oidc_denied"));
    }

    let (Some(code), Some(flow_state), Some(binding)) = (
        params.code.as_deref().filter(|s| !s.is_empty()),
        params.state.as_deref().filter(|s| !s.is_empty()),
        access::oidc_state_cookie(&headers),
    ) else {
        record_oidc_failure(&state, ip, "invalid_state").await;
        return Ok(oidc_error_redirect(&state, "oidc_invalid_state"));
    };

    let Some(saved) = store::consume_oidc_state(
        &state.pool,
        &auth::sha256(flow_state),
        &auth::sha256(binding),
    )
    .await?
    else {
        record_oidc_failure(&state, ip, "expired_or_replayed_state").await;
        return Ok(oidc_error_redirect(&state, "oidc_invalid_state"));
    };

    let redirect_uri = callback_url(&state);
    let identity = match client
        .exchange_and_verify(code, &redirect_uri, &saved.pkce_verifier, &saved.nonce)
        .await
    {
        Ok(id) => id,
        Err(e) => {
            tracing::warn!(error = %e, ip = ?ip, "OIDC callback verification failed");
            record_oidc_failure(&state, ip, "token_verification_failed").await;
            return Ok(oidc_error_redirect(&state, "oidc_failed"));
        }
    };

    let cfg = client.config();
    let outcome = match store::find_or_provision_oidc_user(
        &state.pool,
        &identity.issuer,
        &identity.subject,
        &identity.email,
        &identity.display_name,
        cfg.allow_signup,
        cfg.default_role,
    )
    .await?
    {
        Ok(outcome) => outcome,
        Err(OidcUserError::SignupDisabled) => {
            tracing::warn!(ip = ?ip, "OIDC sign-in rejected: signup disabled");
            record_oidc_failure(&state, ip, "signup_disabled").await;
            return Ok(oidc_error_redirect(&state, "oidc_signup_disabled"));
        }
        Err(OidcUserError::Disabled) => {
            tracing::warn!(ip = ?ip, "OIDC sign-in rejected: account disabled");
            record_oidc_failure(&state, ip, "account_disabled").await;
            return Ok(oidc_error_redirect(&state, "oidc_account_disabled"));
        }
        Err(OidcUserError::SubjectMismatch) => {
            tracing::warn!(ip = ?ip, "OIDC sign-in rejected: subject mismatch");
            record_oidc_failure(&state, ip, "subject_mismatch").await;
            return Ok(oidc_error_redirect(&state, "oidc_failed"));
        }
    };

    let user = outcome.user;
    let Some(first_ws) = store::workspaces(&state.pool, user.id)
        .await?
        .into_iter()
        .next()
    else {
        record_oidc_failure(&state, ip, "no_workspace").await;
        return Ok(oidc_error_redirect(&state, "oidc_no_workspace"));
    };

    store::delete_expired_sessions(&state.pool).await?;
    let replaced = access::session_cookie(&headers).map(auth::sha256);
    let secret = auth::random_secret();
    let csrf = auth::random_secret();
    let ip_str = ip.map(|ip| ip.to_string());
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|ua| ua.chars().take(300).collect::<String>());

    let created = store::create_session(
        &state.pool,
        &NewSession {
            verified_hash: None,
            token_hash: &auth::sha256(&secret),
            user_id: user.id,
            workspace: first_ws.id,
            csrf_token: &csrf,
            ip: ip_str.as_deref(),
            user_agent: user_agent.as_deref(),
            ttl: state.auth.session_ttl,
            replaces: replaced.as_deref(),
        },
    )
    .await?;

    if created.is_none() {
        record_oidc_failure(&state, ip, "session_creation_refused").await;
        return Ok(oidc_error_redirect(&state, "oidc_failed"));
    }

    METRICS
        .logins
        .get_or_create(&[("outcome", "oidc_success")])
        .inc();
    audit::record_best_effort(
        &state.pool,
        Actor::system(Some(first_ws.id), Some(user.id), ip),
        "auth.oidc_login",
        "user",
        Some(user.id),
        &json!({
            "method": "oidc",
            "jit_created": outcome.created,
        }),
    )
    .await;
    tracing::info!(
        user_id = %user.id,
        ip = ?ip,
        jit_created = outcome.created,
        outcome = "oidc_success",
        "login"
    );

    let session_cookie = access::session_set_cookie(&state, Some(&secret));
    let clear_binding = access::oidc_state_set_cookie(&state, None, 0);
    let target = ui_url(&state, &saved.redirect_next);
    Ok(redirect_with_cookies(&target, &[session_cookie, clear_binding]).into_response())
}

async fn record_oidc_failure(state: &AppState, ip: Option<std::net::IpAddr>, reason: &str) {
    METRICS
        .logins
        .get_or_create(&[("outcome", "oidc_failed")])
        .inc();
    audit::record_best_effort(
        &state.pool,
        Actor::system(None, None, ip),
        "auth.oidc_login_failed",
        "auth",
        None,
        &json!({ "reason": reason }),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::{resolve_ui_url, safe_next};

    #[test]
    fn resolve_ui_url_stays_within_origin_and_subpath() {
        let root = url::Url::parse("https://lookout.example.com/").unwrap();
        assert_eq!(
            resolve_ui_url(&root, "/watches?tag=prod#top"),
            "https://lookout.example.com/watches?tag=prod#top"
        );
        // Scheme-like first path segments must remain app paths, never external redirects.
        assert_eq!(
            resolve_ui_url(&root, "/http:evil.example"),
            "https://lookout.example.com/http:evil.example"
        );
        assert_eq!(
            resolve_ui_url(&root, "/https://evil.example/steal"),
            "https://lookout.example.com/https://evil.example/steal"
        );
        assert_eq!(
            resolve_ui_url(&root, "//evil.example"),
            "https://lookout.example.com/"
        );
        assert_eq!(
            resolve_ui_url(&root, "/\\evil.example"),
            "https://lookout.example.com/"
        );

        let subpath = url::Url::parse("https://corp.example.com/lookout/").unwrap();
        assert_eq!(
            resolve_ui_url(&subpath, "/watches"),
            "https://corp.example.com/lookout/watches"
        );
        assert_eq!(
            resolve_ui_url(&subpath, "/../../escape"),
            "https://corp.example.com/lookout/escape"
        );
        assert_eq!(
            resolve_ui_url(&subpath, "login?error=oidc_failed"),
            "https://corp.example.com/lookout/login?error=oidc_failed"
        );
    }

    #[test]
    fn safe_next_rejects_protocol_relative_and_control_chars() {
        assert_eq!(safe_next(Some("/watches?page=2")), "/watches?page=2");
        assert_eq!(safe_next(Some("//evil.example")), "/");
        assert_eq!(safe_next(Some("/\\evil.example")), "/");
        assert_eq!(safe_next(Some("/ok\r\nX-Injected: 1")), "/");
        assert_eq!(safe_next(Some("https://evil.example")), "/");
    }
}
