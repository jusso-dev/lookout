//! Who may call what: authentication, CSRF and roles, all in one place.
//!
//! [`require`] runs on every protected `/api/v1` route. It resolves the
//! caller from an `Authorization: Bearer lk_...` token or the
//! `lookout_session` cookie, checks `X-CSRF-Token` for cookie requests
//! with unsafe methods, looks the route up in [`POLICY`] and compares the
//! caller's role with the route's minimum. A route missing from the table
//! is refused, so a new route cannot ship unprotected by accident.
//!
//! Handlers then take [`WorkspaceId`] (or [`Access`] when they also need the
//! user) and pass it to every query. The workspace never comes from the
//! client.

use std::net::{IpAddr, SocketAddr};

use axum::extract::{ConnectInfo, FromRequestParts, MatchedPath, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use uuid::Uuid;

use super::AppState;
use super::error::ApiError;
use crate::auth::{AuthMode, Role, TOKEN_PREFIX, sha256};
use crate::db::{self, WorkspaceId};

pub const SESSION_COOKIE: &str = "lookout_session";
pub const OIDC_STATE_COOKIE: &str = "lookout_oidc_state";
pub static X_CSRF_TOKEN: HeaderName = HeaderName::from_static("x-csrf-token");

/// Minimum role per route, by method and route template (relative to
/// `/api/v1`). Reads need viewer; changing workspace data needs editor;
/// managing members needs owner. Account routes (own password, sessions
/// and tokens) only need membership. Routes in [`INSTANCE_ADMIN`] also need
/// an instance admin.
pub const POLICY: &[(&str, &str, Role)] = &[
    ("GET", "/watches", Role::Viewer),
    ("POST", "/watches", Role::Editor),
    ("GET", "/watches/{id}", Role::Viewer),
    ("PATCH", "/watches/{id}", Role::Editor),
    ("DELETE", "/watches/{id}", Role::Editor),
    ("POST", "/watches/{id}/check", Role::Editor),
    ("GET", "/watches/{id}/snapshots", Role::Viewer),
    ("GET", "/watches/{id}/changes", Role::Viewer),
    ("GET", "/watches/{id}/channels", Role::Viewer),
    ("PUT", "/watches/{id}/channels", Role::Editor),
    ("GET", "/channels", Role::Viewer),
    ("POST", "/channels", Role::Editor),
    ("GET", "/channels/{id}", Role::Viewer),
    ("PATCH", "/channels/{id}", Role::Editor),
    ("DELETE", "/channels/{id}", Role::Editor),
    ("POST", "/channels/{id}/test", Role::Editor),
    ("GET", "/changes", Role::Viewer),
    ("GET", "/changes/export", Role::Viewer),
    ("GET", "/changes/{id}", Role::Viewer),
    ("GET", "/changes/{id}/visual-diff", Role::Viewer),
    ("POST", "/changes/{id}/review", Role::Editor),
    ("DELETE", "/changes/{id}/review", Role::Editor),
    ("GET", "/changes/{id}/deliveries", Role::Viewer),
    ("GET", "/events", Role::Viewer),
    ("PUT", "/watches/{id}/baseline", Role::Editor),
    ("DELETE", "/watches/{id}/baseline", Role::Editor),
    ("PUT", "/watches/{id}/tags", Role::Editor),
    ("GET", "/watches/{id}/retention", Role::Viewer),
    ("GET", "/watches/{id}/storage", Role::Viewer),
    ("POST", "/watches/bulk", Role::Editor),
    ("POST", "/changes/{id}/analyse", Role::Editor),
    ("POST", "/watches/{id}/selector-suggestions", Role::Editor),
    ("GET", "/snapshots/{id}/body", Role::Viewer),
    ("GET", "/snapshots/{id}/screenshot", Role::Viewer),
    ("GET", "/tags", Role::Viewer),
    ("POST", "/tags", Role::Editor),
    ("PATCH", "/tags/{id}", Role::Editor),
    ("DELETE", "/tags/{id}", Role::Editor),
    ("GET", "/export", Role::Viewer),
    ("POST", "/import", Role::Editor),
    ("POST", "/import/changedetection", Role::Editor),
    ("GET", "/import/jobs", Role::Viewer),
    ("GET", "/import/jobs/{id}", Role::Viewer),
    ("GET", "/storage", Role::Viewer),
    ("GET", "/rules", Role::Viewer),
    // Instance-wide: the AI budget is shared and reported to everyone.
    ("GET", "/ai/status", Role::Viewer),
    ("GET", "/settings/retention", Role::Viewer),
    ("PUT", "/settings/retention", Role::Owner),
    ("POST", "/admin/prune", Role::Owner),
    // Previews fetch arbitrary URLs, so they count as editing.
    ("POST", "/filters/preview", Role::Editor),
    ("POST", "/schedules/preview", Role::Editor),
    ("POST", "/auth/logout", Role::Viewer),
    ("GET", "/me", Role::Viewer),
    ("POST", "/me/password", Role::Viewer),
    ("GET", "/me/sessions", Role::Viewer),
    ("DELETE", "/me/sessions/{id}", Role::Viewer),
    ("POST", "/me/workspace", Role::Viewer),
    ("POST", "/workspaces", Role::Owner),
    ("GET", "/tokens", Role::Viewer),
    ("POST", "/tokens", Role::Viewer),
    ("DELETE", "/tokens/{id}", Role::Viewer),
    ("GET", "/members", Role::Viewer),
    ("POST", "/members", Role::Owner),
    ("PATCH", "/members/{id}", Role::Owner),
    ("DELETE", "/members/{id}", Role::Owner),
    ("GET", "/audit", Role::Owner),
];

/// Routes that change the whole instance rather than one workspace. They
/// need an instance admin: an owner of the default workspace (the account
/// created at first-run setup, and everyone when auth is off).
pub const INSTANCE_ADMIN: &[(&str, &str)] =
    &[("PUT", "/settings/retention"), ("POST", "/admin/prune")];

/// Routes that change credentials or who has access. They need a signed-in
/// browser session: an API token gets `session_required`, so a leaked
/// script token cannot extend itself, lock people out or add members; and
/// `LOOKOUT_AUTH_MODE=none` gets `auth_disabled`, so auth-off mode never
/// creates accounts that would outlive it (or use up first-run setup).
pub const SESSION_ONLY: &[(&str, &str)] = &[
    ("POST", "/tokens"),
    ("POST", "/me/password"),
    ("POST", "/workspaces"),
    ("POST", "/members"),
    ("PATCH", "/members/{id}"),
    ("DELETE", "/members/{id}"),
];

fn listed(table: &[(&str, &str)], method: &Method, route: &str) -> bool {
    let route = route.strip_prefix("/api/v1").unwrap_or(route);
    table
        .iter()
        .any(|(m, r)| *m == method.as_str() && *r == route)
}

/// The minimum role for a route, or `None` if it has no policy entry.
pub fn required_role(method: &Method, route: &str) -> Option<Role> {
    let route = route.strip_prefix("/api/v1").unwrap_or(route);
    POLICY
        .iter()
        .find(|(m, r, _)| *m == method.as_str() && *r == route)
        .map(|(_, _, role)| *role)
}

/// How the caller authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Session(Uuid),
    Token(Uuid),
    /// `LOOKOUT_AUTH_MODE=none`.
    Open,
}

/// The authenticated caller, set by [`require`].
#[derive(Debug, Clone)]
pub struct Access {
    pub workspace: WorkspaceId,
    pub role: Role,
    /// `None` only when auth is off.
    pub user_id: Option<Uuid>,
    pub via: Via,
    /// Client IP resolved using `LOOKOUT_TRUSTED_PROXIES`, for the audit trail.
    pub ip: Option<IpAddr>,
}

impl Access {
    /// For the audit trail.
    pub fn actor(&self) -> crate::db::audit::Actor {
        crate::db::audit::Actor {
            workspace: Some(self.workspace),
            user: self.user_id,
            ip: self.ip,
        }
    }

    /// Owner of the default workspace: may change instance-wide settings.
    pub fn is_instance_admin(&self) -> bool {
        self.role == Role::Owner && self.workspace == WorkspaceId::DEFAULT
    }

    /// The signed-in user, for account routes that make no sense without one.
    pub fn user(&self) -> Result<Uuid, ApiError> {
        self.user_id.ok_or_else(|| {
            ApiError::bad_request(
                "auth_disabled",
                "accounts are not available while LOOKOUT_AUTH_MODE=none",
            )
        })
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Access {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        parts
            .extensions
            .get::<Access>()
            .cloned()
            .ok_or_else(ApiError::unauthenticated)
    }
}

/// The caller's workspace. Every workspace query takes one.
impl<S: Send + Sync> FromRequestParts<S> for WorkspaceId {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        Access::from_request_parts(parts, state)
            .await
            .map(|a| a.workspace)
    }
}

/// Drain small unread request bodies before returning an early rejection so
/// reverse proxies with `proxy_request_buffering off` (such as nginx on
/// `/api/v1/import`) receive our RFC 9457 error instead of EPIPE -> 502.
async fn reject_cleanly(request: Request, err: ApiError) -> Result<Response, ApiError> {
    const MAX_DRAIN: usize = 256 * 1024;
    let content_len = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok());
    if content_len.is_none_or(|n| n <= MAX_DRAIN) {
        let _ = axum::body::to_bytes(request.into_body(), MAX_DRAIN).await;
    }
    Err(err)
}

/// Authenticate, check CSRF and the route's role, then run the handler.
pub async fn require(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    let Some(needed) = required_role(request.method(), &route) else {
        let path = route.strip_prefix("/api/v1").unwrap_or(&route);
        if POLICY.iter().any(|(_, r, _)| *r == path) {
            return reject_cleanly(request, super::method_not_allowed().await).await;
        }
        tracing::error!(route, method = %request.method(), "route has no access policy");
        return reject_cleanly(request, ApiError::forbidden()).await;
    };
    let client_ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| super::limit::client_ip(&state.auth.trusted_proxies, c.0.ip(), request.headers()));
    let (mut access, csrf) = match authenticate(&state, request.headers()).await {
        Ok(pair) => pair,
        Err(err) => return reject_cleanly(request, err).await,
    };
    access.ip = client_ip;
    if let Some(stored) = csrf
        && !is_safe(request.method())
        && let Err(err) = check_csrf(request.headers(), &stored)
    {
        return reject_cleanly(request, err).await;
    }
    if access.role < needed
        || (listed(INSTANCE_ADMIN, request.method(), &route) && !access.is_instance_admin())
    {
        return reject_cleanly(request, ApiError::forbidden()).await;
    }
    if listed(SESSION_ONLY, request.method(), &route) {
        match access.via {
            Via::Session(_) => {}
            Via::Token(_) => {
                return reject_cleanly(
                    request,
                    ApiError::new(
                        StatusCode::FORBIDDEN,
                        "session_required",
                        "API tokens cannot do this; sign in to the UI instead",
                    ),
                )
                .await;
            }
            // Auth off: no accounts may be created or changed, or the
            // first one would use up first-run setup with no owner.
            Via::Open => {
                return reject_cleanly(
                    request,
                    ApiError::bad_request(
                        "auth_disabled",
                        "accounts cannot be changed while LOOKOUT_AUTH_MODE=none",
                    ),
                )
                .await;
            }
        }
    }
    request.extensions_mut().insert(access);
    Ok(next.run(request).await)
}

fn is_safe(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// The caller, plus the session's CSRF token for cookie requests.
async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Access, Option<String>), ApiError> {
    if state.auth.mode == AuthMode::None {
        let access = Access {
            workspace: WorkspaceId::DEFAULT,
            role: Role::Owner,
            user_id: None,
            via: Via::Open,
            ip: None,
        };
        return Ok((access, None));
    }
    let (principal, via): (_, fn(Uuid) -> Via) = match bearer(headers) {
        Some(token) if token.starts_with(TOKEN_PREFIX) => {
            let p = db::auth::token(&state.pool, &sha256(token)).await?;
            crate::metrics::METRICS
                .token_auth
                .get_or_create(&[("outcome", if p.is_some() { "ok" } else { "invalid" })])
                .inc();
            (p, Via::Token)
        }
        Some(_) => {
            crate::metrics::METRICS
                .token_auth
                .get_or_create(&[("outcome", "invalid")])
                .inc();
            (None, Via::Token)
        }
        None => match session_cookie(headers) {
            Some(secret) => (
                db::auth::session(&state.pool, &sha256(secret)).await?,
                Via::Session,
            ),
            None => (None, Via::Session),
        },
    };
    let p = principal.ok_or_else(ApiError::unauthenticated)?;
    let access = Access {
        workspace: p.workspace_id,
        role: p.role,
        user_id: Some(p.user_id),
        via: via(p.id),
        ip: None,
    };
    Ok((access, p.csrf_token))
}

/// Double submit: the header must equal the token stored with the session.
fn check_csrf(headers: &HeaderMap, stored: &str) -> Result<(), ApiError> {
    let sent = headers
        .get(&X_CSRF_TOKEN)
        .map(|v| v.as_bytes())
        .unwrap_or_default();
    aws_lc_rs::constant_time::verify_slices_are_equal(sent, stored.as_bytes()).map_err(|_| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "csrf_failed",
            "missing or invalid X-CSRF-Token header; reload the page and try again",
        )
    })
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

/// A named cookie value from the `Cookie` header.
pub fn cookie_value<'a>(headers: &'a HeaderMap, target: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == target)
        .map(|(_, value)| value)
        .filter(|v| !v.is_empty())
}

/// The session secret from the `Cookie` header.
pub fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    cookie_value(headers, SESSION_COOKIE)
}

/// The OIDC state binding secret from the `Cookie` header.
pub fn oidc_state_cookie(headers: &HeaderMap) -> Option<&str> {
    cookie_value(headers, OIDC_STATE_COOKIE)
}

/// `Set-Cookie` for a new session, or to clear it when `value` is `None`.
pub fn session_set_cookie(state: &AppState, value: Option<&str>) -> String {
    let secure = if state.auth.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    match value {
        Some(v) => format!(
            "{SESSION_COOKIE}={v}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
            state.auth.session_ttl.as_secs()
        ),
        None => format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}"),
    }
}

/// `Set-Cookie` for the short-lived OIDC login CSRF binding cookie.
pub fn oidc_state_set_cookie(state: &AppState, value: Option<&str>, max_age_secs: u64) -> String {
    let secure = if state.auth.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    match value {
        Some(v) => format!(
            "{OIDC_STATE_COOKIE}={v}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}{secure}"
        ),
        None => {
            format!("{OIDC_STATE_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}")
        }
    }
}

/// The client address, for sign-in throttling and the sessions list.
/// Resolved like the rate limiter does (see `limit::client_ip`).
pub struct ClientIp(pub Option<IpAddr>);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
        Ok(Self(peer.map(|c| {
            super::limit::client_ip(&state.auth.trusted_proxies, c.0.ip(), &parts.headers)
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn role_matrix() {
        let get = Method::GET;
        let post = Method::POST;
        let patch = Method::PATCH;
        assert_eq!(required_role(&get, "/api/v1/watches"), Some(Role::Viewer));
        assert_eq!(required_role(&post, "/watches"), Some(Role::Editor));
        assert_eq!(
            required_role(&Method::DELETE, "/changes/{id}/review"),
            Some(Role::Editor)
        );
        assert_eq!(required_role(&post, "/members"), Some(Role::Owner));
        assert_eq!(required_role(&patch, "/members/{id}"), Some(Role::Owner));
        assert_eq!(required_role(&post, "/tokens"), Some(Role::Viewer));
        assert_eq!(required_role(&get, "/nope"), None);
        // Every unsafe method on workspace data needs at least editor.
        for (method, route, role) in POLICY {
            let account = ["/auth/", "/me", "/tokens"]
                .iter()
                .any(|p| route.starts_with(p));
            if *method != "GET" && !account {
                assert!(*role >= Role::Editor, "{method} {route}");
            }
        }
    }

    #[test]
    fn instance_routes_are_in_the_policy_as_owner() {
        for (method, route) in INSTANCE_ADMIN {
            let m = Method::from_bytes(method.as_bytes()).unwrap();
            assert_eq!(
                required_role(&m, route),
                Some(Role::Owner),
                "{method} {route}"
            );
        }
        let admin = |ws, role| Access {
            workspace: ws,
            role,
            user_id: None,
            via: Via::Open,
            ip: None,
        };
        assert!(admin(WorkspaceId::DEFAULT, Role::Owner).is_instance_admin());
        assert!(!admin(WorkspaceId::DEFAULT, Role::Editor).is_instance_admin());
        assert!(!admin(WorkspaceId(Uuid::new_v4()), Role::Owner).is_instance_admin());
    }

    #[test]
    fn session_only_routes_are_in_the_policy() {
        for (method, route) in SESSION_ONLY {
            let m = Method::from_bytes(method.as_bytes()).unwrap();
            assert!(required_role(&m, route).is_some(), "{method} {route}");
        }
    }

    #[test]
    fn policy_has_no_duplicates() {
        let mut seen = std::collections::HashSet::new();
        for (method, route, _) in POLICY {
            assert!(seen.insert((method, route)), "{method} {route}");
        }
    }

    #[test]
    fn cookie_and_bearer_parsing() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("theme=dark; lookout_session=abc123; x=y"),
        );
        assert_eq!(session_cookie(&h), Some("abc123"));
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer lk_x"),
        );
        assert_eq!(bearer(&h), Some("lk_x"));
        h.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert_eq!(bearer(&h), None);
        assert_eq!(session_cookie(&HeaderMap::new()), None);
    }
}
