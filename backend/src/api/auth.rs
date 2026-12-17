//! Sign-in, sessions, account, API tokens, members and workspaces.
//!
//! `/auth/session`, `/auth/setup` and `/auth/login` are public; everything
//! else here goes through [`super::access::require`] like the rest of the API.

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::AppState;
use super::access::{self, Access, ClientIp, Via};
use super::error::{ApiError, FieldErrors};
use super::extract::{
    CursorParams, Json, Path, Query, page_size, parse_cursor, parse_timestamp_text_cursor,
};
use crate::auth::{self, AuthMode, Role};
use crate::db::WorkspaceId;
use crate::db::audit::{self, Actor};
use crate::db::auth::{self as store, ApiToken, Member, MemberError, NewSession, User, Workspace};
use crate::metrics::METRICS;

const MAX_EMAIL_LEN: usize = 254;
const MAX_NAME_LEN: usize = 200;
const MAX_TOKEN_NAME_LEN: usize = 100;
const MAX_TOKEN_DAYS: u32 = 3650;

/// Routes anyone may call: they establish who the caller is.
pub fn public() -> Router<AppState> {
    Router::new()
        .route("/auth/session", get(session))
        .route("/auth/setup", post(setup))
        .route("/auth/login", post(login))
        .route("/auth/password-reset/request", post(request_reset))
        .route("/auth/password-reset/confirm", post(confirm_reset))
        .route("/auth/oidc/start", get(super::oidc::start))
        .route("/auth/oidc/callback", get(super::oidc::callback))
}

/// Account, token and member routes. Each has an `access::POLICY` entry.
pub fn protected() -> Router<AppState> {
    Router::new()
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .route("/me/password", post(change_password))
        .route("/me/sessions", get(sessions))
        .route("/me/sessions/{id}", delete(end_session))
        .route("/me/workspace", post(switch_workspace))
        .route("/workspaces", post(create_workspace))
        .route("/tokens", get(list_tokens).post(create_token))
        .route("/tokens/{id}", delete(revoke_token))
        .route("/members", get(list_members).post(add_member))
        .route("/members/{id}", patch(update_member).delete(remove_member))
}

/// `GET /auth/session` and the body of setup, login and workspace switch.
#[derive(Serialize)]
pub struct SessionState {
    authenticated: bool,
    auth_mode: AuthMode,
    /// No account exists yet: the UI should show first-run setup.
    setup_required: bool,
    /// True when SMTP is configured and password resets by email are available.
    password_reset_enabled: bool,
    /// True when OIDC sign-in is configured.
    oidc_enabled: bool,
    /// Display name for the OIDC provider button when `oidc_enabled` is true.
    oidc_provider_name: Option<String>,
    user: Option<User>,
    workspace: Option<WorkspaceRef>,
    role: Option<Role>,
    /// Echo this in `X-CSRF-Token` on POST, PUT, PATCH and DELETE.
    csrf_token: Option<String>,
}

#[derive(Serialize)]
struct WorkspaceRef {
    id: WorkspaceId,
    name: String,
}

fn password_reset_mailer(state: &AppState) -> Option<&crate::alert::email::Mailer> {
    state
        .alerting
        .mailer
        .as_ref()
        .filter(|m| m.uses_tls() || state.auth.password_reset_allow_insecure_smtp)
}

impl SessionState {
    fn flags(state: &AppState) -> (bool, bool, Option<String>) {
        let password_reset_enabled =
            state.auth.mode == AuthMode::Password && password_reset_mailer(state).is_some();
        let oidc = state
            .auth
            .oidc
            .as_ref()
            .filter(|_| state.auth.mode != AuthMode::None);
        (
            password_reset_enabled,
            oidc.is_some(),
            oidc.map(|o| o.provider_name.clone()),
        )
    }

    fn signed_out(state: &AppState, setup_required: bool) -> Self {
        let (password_reset_enabled, oidc_enabled, oidc_provider_name) = Self::flags(state);
        Self {
            authenticated: false,
            auth_mode: state.auth.mode,
            setup_required,
            password_reset_enabled,
            oidc_enabled,
            oidc_provider_name,
            user: None,
            workspace: None,
            role: None,
            csrf_token: None,
        }
    }
}

async fn workspace_ref(state: &AppState, id: WorkspaceId) -> Result<WorkspaceRef, ApiError> {
    Ok(WorkspaceRef {
        id,
        name: store::workspace_name(&state.pool, id).await?,
    })
}

pub async fn session(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SessionState>, ApiError> {
    if state.auth.mode == AuthMode::None {
        return Ok(Json(SessionState {
            authenticated: true,
            auth_mode: AuthMode::None,
            setup_required: false,
            password_reset_enabled: false,
            oidc_enabled: false,
            oidc_provider_name: None,
            user: None,
            workspace: Some(workspace_ref(&state, WorkspaceId::DEFAULT).await?),
            role: Some(Role::Owner),
            csrf_token: None,
        }));
    }
    let principal = match access::session_cookie(&headers) {
        Some(secret) => store::session(&state.pool, &auth::sha256(secret)).await?,
        None => None,
    };
    let Some(p) = principal else {
        let setup_required =
            state.auth.mode == AuthMode::Password && store::user_count(&state.pool).await? == 0;
        return Ok(Json(SessionState::signed_out(&state, setup_required)));
    };
    let (password_reset_enabled, oidc_enabled, oidc_provider_name) = SessionState::flags(&state);
    Ok(Json(SessionState {
        authenticated: true,
        auth_mode: state.auth.mode,
        setup_required: false,
        password_reset_enabled,
        oidc_enabled,
        oidc_provider_name,
        user: store::user(&state.pool, p.user_id).await?,
        workspace: Some(workspace_ref(&state, p.workspace_id).await?),
        role: Some(p.role),
        csrf_token: p.csrf_token,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupBody {
    email: String,
    password: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    workspace_name: Option<String>,
}

/// Create the first account. Only works while no user exists.
pub async fn setup(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<SetupBody>,
) -> Result<Response, ApiError> {
    password_mode(&state)?;
    let mut errors = FieldErrors::default();
    let email = errors.check("email", validate_email(&body.email));
    errors.check("password", auth::validate_password(&body.password));
    let display_name = errors.check("display_name", display_name(body.display_name.as_deref()));
    let workspace_name = match body.workspace_name.as_deref() {
        None => None,
        Some(n) => errors.check("workspace_name", validate_name(n)),
    };
    errors.into_result()?;
    let email = email.unwrap_or_default();
    // Cheap check first, so a finished setup does not cost a hash.
    if store::user_count(&state.pool).await? > 0 {
        return Err(setup_complete());
    }
    let hash = auth::hash_password(&body.password).await;
    let user = store::setup(
        &state.pool,
        &email,
        &display_name.unwrap_or_default(),
        &hash,
        workspace_name.as_deref(),
    )
    .await?
    .ok_or_else(setup_complete)?;
    tracing::info!(user_id = %user.id, ip = ?ip, "first-run setup created the owner account");
    audit::record_best_effort(
        &state.pool,
        Actor::system(Some(WorkspaceId::DEFAULT), Some(user.id), ip),
        "auth.setup",
        "user",
        Some(user.id),
        &json!({}),
    )
    .await;
    start_session(
        &state,
        user,
        (WorkspaceId::DEFAULT, Role::Owner),
        Some(&hash),
        ip,
        &headers,
    )
    .await
}

fn setup_complete() -> ApiError {
    ApiError::conflict(
        "setup_complete",
        "setup has already been completed; sign in",
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginBody {
    email: String,
    password: String,
}

// Hand-written so a password can never reach a log line.
impl std::fmt::Debug for LoginBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginBody").finish_non_exhaustive()
    }
}

/// Sign in. Unknown emails, wrong passwords and disabled accounts all get
/// the same answer in about the same time. Failures are counted per email
/// and per IP; too many lock both for `LOOKOUT_LOGIN_LOCKOUT_MINUTES`.
pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Result<Response, ApiError> {
    password_mode(&state)?;
    let email_key = auth::email_key(&body.email);
    let ip_key = ip.map(|ip| format!("ip:{ip}"));
    let keys: Vec<&str> = [Some(email_key.as_str()), ip_key.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if store::is_locked(&state.pool, &keys).await? {
        METRICS.logins.get_or_create(&[("outcome", "locked")]).inc();
        audit::record_best_effort(
            &state.pool,
            Actor::system(None, None, ip),
            "auth.login_failed",
            "auth",
            None,
            &json!({ "reason": "locked" }),
        )
        .await;
        tracing::warn!(ip = ?ip, outcome = "locked", "login");
        return Err(too_many_attempts());
    }
    let email = body.email.trim();
    // Postgres text cannot hold NUL; such input is just a wrong credential.
    let storable = !email.contains('\0');
    let credentials = match storable
        && email.len() <= MAX_EMAIL_LEN
        && body.password.len() <= auth::MAX_PASSWORD_LEN
    {
        true => store::credentials_by_email(&state.pool, email).await?,
        false => None,
    };
    let cred_user_id = credentials.as_ref().map(|c| c.id);
    let valid = auth::verify_password(
        &body.password,
        credentials.as_ref().map(|c| c.password_hash.as_str()),
    )
    .await;
    let user = credentials.filter(|c| valid && !c.disabled);
    let Some(user) = user else {
        let locked = record_failure(&state, &email_key, ip_key.as_deref()).await?;
        METRICS.logins.get_or_create(&[("outcome", "failed")]).inc();
        if locked {
            METRICS.lockouts.inc();
        }
        let ws = match cred_user_id {
            Some(uid) => store::user_primary_workspace(&state.pool, uid)
                .await
                .ok()
                .flatten(),
            None => None,
        };
        let reason = if locked {
            "lockout"
        } else {
            "invalid_credentials"
        };
        audit::record_best_effort(
            &state.pool,
            Actor::system(ws, cred_user_id, ip),
            "auth.login_failed",
            "auth",
            cred_user_id,
            &json!({ "reason": reason }),
        )
        .await;
        tracing::warn!(ip = ?ip, outcome = if locked { "lockout" } else { "failed" }, "login");
        return Err(invalid_credentials());
    };
    let verified_hash = user.password_hash.clone();
    store::clear_failures(&state.pool, &email_key).await?;
    let Some(first) = store::workspaces(&state.pool, user.id)
        .await?
        .into_iter()
        .next()
    else {
        METRICS.logins.get_or_create(&[("outcome", "failed")]).inc();
        audit::record_best_effort(
            &state.pool,
            Actor::system(None, Some(user.id), ip),
            "auth.login_failed",
            "auth",
            Some(user.id),
            &json!({ "reason": "no_workspace" }),
        )
        .await;
        tracing::warn!(user_id = %user.id, ip = ?ip, outcome = "no_workspace", "login");
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "no_workspace",
            "this account is not a member of any workspace; ask an owner to add you",
        ));
    };
    store::delete_expired_sessions(&state.pool).await?;
    let user = store::user(&state.pool, user.id)
        .await?
        .ok_or_else(ApiError::internal)?;
    let user_id = user.id;
    let response = start_session(
        &state,
        user,
        (first.id, first.role),
        Some(&verified_hash),
        ip,
        &headers,
    )
    .await?;
    METRICS
        .logins
        .get_or_create(&[("outcome", "success")])
        .inc();
    audit::record_best_effort(
        &state.pool,
        Actor::system(Some(first.id), Some(user_id), ip),
        "auth.login",
        "user",
        Some(user_id),
        &json!({ "method": "password" }),
    )
    .await;
    tracing::info!(ip = ?ip, outcome = "success", "login");
    Ok(response)
}

/// Count a failed password check for the account and, when known, the IP;
/// lock either once it reaches its limit. True when this failure locked one.
async fn record_failure(
    state: &AppState,
    email_key: &str,
    ip_key: Option<&str>,
) -> Result<bool, ApiError> {
    let cfg = &state.auth;
    let mut locked = false;
    for (key, max) in [
        (Some(email_key), cfg.login_max_attempts),
        (ip_key, cfg.ip_max_attempts()),
    ] {
        let Some(key) = key else { continue };
        locked |= store::record_failure(&state.pool, key, max, cfg.lockout).await?;
    }
    Ok(locked)
}

fn invalid_credentials() -> ApiError {
    ApiError::new(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "email or password is incorrect",
    )
}

fn too_many_attempts() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_attempts",
        "too many failed sign-in attempts; try again later",
    )
}

fn password_mode(state: &AppState) -> Result<(), ApiError> {
    match state.auth.mode {
        AuthMode::Password => Ok(()),
        AuthMode::Oidc => Err(ApiError::bad_request(
            "auth_mode_oidc",
            "password sign-in is disabled because LOOKOUT_AUTH_MODE=oidc; sign in with OIDC",
        )),
        AuthMode::None => Err(ApiError::bad_request(
            "auth_disabled",
            "sign-in is off because LOOKOUT_AUTH_MODE=none",
        )),
    }
}

// --- Password reset (#83) ----------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetRequestBody {
    email: String,
}

#[derive(Serialize)]
pub struct PasswordResetAccepted {
    message: &'static str,
}

const RESET_ACCEPTED_MSG: &str =
    "If an account with that email exists, a password reset link has been sent.";

/// Request a single-use password reset link by email (requires SMTP).
/// Rate-limited per email and per IP; returns the same 202 response whether or
/// not the account exists so callers cannot enumerate users.
pub async fn request_reset(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(body): Json<ResetRequestBody>,
) -> Result<(StatusCode, Json<PasswordResetAccepted>), ApiError> {
    password_mode(&state)?;
    let Some(mailer) = password_reset_mailer(&state) else {
        let message = if state.alerting.mailer.is_some() {
            "email password reset requires TLS on LOOKOUT_SMTP_URL (smtps:// or ?tls=required); set LOOKOUT_PASSWORD_RESET_ALLOW_INSECURE_SMTP=true only for a trusted local relay, or run `lookout admin reset-password --email <email>` on the server"
        } else {
            "email password reset is unavailable because SMTP is not configured; run `lookout admin reset-password --email <email>` on the server"
        };
        return Err(ApiError::bad_request("smtp_not_configured", message));
    };
    let mut errors = FieldErrors::default();
    let email = errors.check("email", validate_email(&body.email));
    errors.into_result()?;
    let email = email.unwrap_or_default();

    let email_key = auth::reset_email_key(&email);
    let ip_key = ip.map(|ip| format!("reset_ip:{ip}"));
    let keys: Vec<&str> = [Some(email_key.as_str()), ip_key.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if store::is_locked(&state.pool, &keys).await? {
        return Err(too_many_attempts());
    }
    // Count every request toward the reset throttle so attackers cannot flood a mailbox.
    for (key, max) in [
        (Some(email_key.as_str()), auth::PASSWORD_RESET_MAX_ATTEMPTS),
        (
            ip_key.as_deref(),
            auth::PASSWORD_RESET_MAX_ATTEMPTS.saturating_mul(5),
        ),
    ] {
        let Some(key) = key else { continue };
        store::record_failure(&state.pool, key, max, state.auth.lockout).await?;
    }

    if let Some(cred) = store::credentials_by_email(&state.pool, &email).await?
        && !cred.disabled
    {
        let token = auth::random_secret();
        let ttl = state.auth.password_reset_ttl;
        store::create_password_reset_token(&state.pool, cred.id, &auth::sha256(&token), ttl)
            .await?;
        let mut reset_url = state
            .alerting
            .public_url
            .join("reset-password")
            .unwrap_or_else(|_| state.alerting.public_url.clone());
        reset_url.query_pairs_mut().append_pair("token", &token);
        let expires_minutes = (ttl.as_secs() / 60).max(1);
        if let Err(err) = mailer
            .send_password_reset(&email, reset_url.as_str(), expires_minutes)
            .await
        {
            tracing::error!(user_id = %cred.id, error = %err, "failed to send password reset email");
        } else {
            tracing::info!(user_id = %cred.id, ip = ?ip, "password reset email sent");
        }
        let ws = store::user_primary_workspace(&state.pool, cred.id)
            .await
            .ok()
            .flatten();
        audit::record_best_effort(
            &state.pool,
            Actor::system(ws, Some(cred.id), ip),
            "auth.password_reset_requested",
            "user",
            Some(cred.id),
            &json!({}),
        )
        .await;
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(PasswordResetAccepted {
            message: RESET_ACCEPTED_MSG,
        }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetConfirmBody {
    token: String,
    new_password: String,
}

impl std::fmt::Debug for ResetConfirmBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetConfirmBody").finish_non_exhaustive()
    }
}

/// Complete a password reset using a single-use token, revoking all active
/// sessions and lifting any sign-in lockout.
pub async fn confirm_reset(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(ResetConfirmBody {
        token: raw_token,
        new_password,
    }): Json<ResetConfirmBody>,
) -> Result<Response, ApiError> {
    password_mode(&state)?;
    let mut errors = FieldErrors::default();
    let reset_token = raw_token.trim();
    if reset_token.is_empty() || reset_token.len() > 256 {
        errors.add("token", "is required");
    }
    errors.check("new_password", auth::validate_password(&new_password));
    errors.into_result()?;

    let new_hash = auth::hash_password(&new_password).await;
    let token_digest = auth::sha256(reset_token);
    let Some(user) =
        store::consume_password_reset_token(&state.pool, &token_digest, &new_hash, ip).await?
    else {
        return Err(ApiError::bad_request(
            "invalid_reset_token",
            "this password reset link is invalid or has expired",
        ));
    };

    tracing::info!(user_id = %user.id, ip = ?ip, "password reset completed");
    let cookie = access::session_set_cookie(&state, None);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn start_session(
    state: &AppState,
    user: User,
    (ws, role): (WorkspaceId, Role),
    verified_hash: Option<&str>,
    ip: Option<std::net::IpAddr>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    // Everything that can fail runs before the insert, so a session row
    // always comes with a cookie.
    let workspace = workspace_ref(state, ws).await?;
    let replaced = access::session_cookie(headers).map(auth::sha256);
    let secret = auth::random_secret();
    let csrf = auth::random_secret();
    let ip = ip.map(|ip| ip.to_string());
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|ua| ua.chars().take(300).collect::<String>());
    store::create_session(
        &state.pool,
        &NewSession {
            verified_hash,
            token_hash: &auth::sha256(&secret),
            user_id: user.id,
            workspace: ws,
            csrf_token: &csrf,
            ip: ip.as_deref(),
            user_agent: user_agent.as_deref(),
            ttl: state.auth.session_ttl,
            // Rotate: the browser's previous session ends in the same
            // transaction as this one starts, or not at all.
            replaces: replaced.as_deref(),
        },
    )
    .await?
    .ok_or_else(invalid_credentials)?;
    let (password_reset_enabled, oidc_enabled, oidc_provider_name) = SessionState::flags(state);
    let body = SessionState {
        authenticated: true,
        auth_mode: state.auth.mode,
        setup_required: false,
        password_reset_enabled,
        oidc_enabled,
        oidc_provider_name,
        user: Some(user),
        workspace: Some(workspace),
        role: Some(role),
        csrf_token: Some(csrf),
    };
    let cookie = access::session_set_cookie(state, Some(&secret));
    Ok(([(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

pub async fn logout(State(state): State<AppState>, access: Access) -> Result<Response, ApiError> {
    if let Via::Session(id) = access.via {
        store::delete_session(&state.pool, id).await?;
        audit::record_best_effort(
            &state.pool,
            access.actor(),
            "auth.logout",
            "session",
            Some(id),
            &json!({}),
        )
        .await;
    }
    let cookie = access::session_set_cookie(&state, None);
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

// --- Account -------------------------------------------------------------------

#[derive(Serialize)]
pub struct Me {
    auth_mode: AuthMode,
    user: Option<User>,
    workspace: WorkspaceRef,
    role: Role,
    /// Every workspace the user belongs to, for the switcher.
    workspaces: Vec<Workspace>,
}

pub async fn me(State(state): State<AppState>, access: Access) -> Result<Json<Me>, ApiError> {
    let (user, workspaces) = match access.user_id {
        Some(id) => (
            store::user(&state.pool, id).await?,
            store::workspaces(&state.pool, id).await?,
        ),
        None => (None, Vec::new()),
    };
    Ok(Json(Me {
        auth_mode: state.auth.mode,
        user,
        workspace: workspace_ref(&state, access.workspace).await?,
        role: access.role,
        workspaces,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordBody {
    current_password: String,
    new_password: String,
}

/// Change your own password. Your other sessions end.
/// Wrong current passwords count towards the account's sign-in lockout, so
/// a stolen session or token cannot be used to guess the password.
pub async fn change_password(
    State(state): State<AppState>,
    access: Access,
    ClientIp(ip): ClientIp,
    Json(body): Json<PasswordBody>,
) -> Result<StatusCode, ApiError> {
    let user_id = access.user()?;
    let user = store::user(&state.pool, user_id)
        .await?
        .ok_or_else(ApiError::unauthenticated)?;
    let email_key = auth::email_key(&user.email);
    let ip_key = ip.map(|ip| format!("ip:{ip}"));
    let keys: Vec<&str> = [Some(email_key.as_str()), ip_key.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    if store::is_locked(&state.pool, &keys).await? {
        return Err(too_many_attempts());
    }
    let mut errors = FieldErrors::default();
    errors.check("new_password", auth::validate_password(&body.new_password));
    let hash = store::password_hash(&state.pool, user_id).await?;
    if !auth::verify_password(&body.current_password, hash.as_deref()).await {
        let locked = record_failure(&state, &email_key, ip_key.as_deref()).await?;
        tracing::warn!(user_id = %user_id, ip = ?ip, locked, "wrong current password");
        errors.add("current_password", "is incorrect");
    }
    errors.into_result()?;
    let new_hash = auth::hash_password(&body.new_password).await;
    let keep = match access.via {
        Via::Session(id) => Some(id),
        _ => None,
    };
    // Only if the password is still the one just verified, so an
    // operator's reset that landed meanwhile is not overwritten.
    if !store::set_password(
        &state.pool,
        user_id,
        &new_hash,
        hash.as_deref(),
        keep,
        Some(store::AuditWrite {
            actor: access.actor(),
            action: "auth.password_changed",
            target_type: "user",
            target_id: Some(user_id),
            details: json!({}),
        }),
    )
    .await?
    {
        return Err(ApiError::conflict(
            "password_changed",
            "your password was changed meanwhile; sign in again",
        ));
    }
    tracing::info!(user_id = %user_id, "password changed");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
pub struct SessionItem {
    #[serde(flatten)]
    session: store::SessionInfo,
    current: bool,
}

#[derive(Serialize)]
pub struct SessionList {
    pub items: Vec<SessionItem>,
    pub next_cursor: Option<String>,
}

pub async fn sessions(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<CursorParams>,
) -> Result<Json<SessionList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    let page = store::list_sessions(&state.pool, access.user()?, cursor, limit).await?;
    let items = page
        .items
        .into_iter()
        .map(|session| SessionItem {
            current: access.via == Via::Session(session.id),
            session,
        })
        .collect();
    Ok(Json(SessionList {
        items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}

pub async fn end_session(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if store::delete_user_session(&state.pool, access.user()?, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("session"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchBody {
    workspace_id: Uuid,
}

/// Point this session at another of the user's workspaces.
pub async fn switch_workspace(
    State(state): State<AppState>,
    access: Access,
    headers: HeaderMap,
    Json(body): Json<SwitchBody>,
) -> Result<Json<SessionState>, ApiError> {
    let user_id = access.user()?;
    let Via::Session(session_id) = access.via else {
        return Err(ApiError::bad_request(
            "not_a_session",
            "API tokens belong to one workspace and cannot switch",
        ));
    };
    let ws = WorkspaceId(body.workspace_id);
    if !store::switch_workspace(&state.pool, session_id, user_id, ws).await? {
        return Err(ApiError::not_found("workspace"));
    }
    session(State(state), headers).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBody {
    name: String,
}

/// Create a workspace owned by the caller.
pub async fn create_workspace(
    State(state): State<AppState>,
    access: Access,
    Json(body): Json<WorkspaceBody>,
) -> Result<(StatusCode, Json<Workspace>), ApiError> {
    let user_id = access.user()?;
    let mut errors = FieldErrors::default();
    let name = errors.check("name", validate_name(&body.name));
    errors.into_result()?;
    let ws = store::create_workspace(&state.pool, user_id, &name.unwrap_or_default()).await?;
    audit::record(
        &state.pool,
        Actor::system(Some(ws.id), Some(user_id), access.ip),
        "workspace.created",
        "workspace",
        Some(ws.id.0),
        &json!({ "name": ws.name }),
    )
    .await?;
    tracing::info!(user_id = %user_id, workspace_id = %ws.id, "workspace created");
    Ok((StatusCode::CREATED, Json(ws)))
}

// --- API tokens ----------------------------------------------------------------

#[derive(Serialize)]
pub struct TokenList {
    pub items: Vec<ApiToken>,
    pub next_cursor: Option<String>,
}

/// Your tokens in the current workspace.
pub async fn list_tokens(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<CursorParams>,
) -> Result<Json<TokenList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    let page =
        store::list_tokens(&state.pool, access.workspace, access.user()?, cursor, limit).await?;
    Ok(Json(TokenList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenBody {
    name: String,
    /// At most your own role; defaults to it.
    #[serde(default)]
    role: Option<Role>,
    /// Omit for a token that does not expire.
    #[serde(default)]
    expires_in_days: Option<u32>,
}

#[derive(Serialize)]
pub struct CreatedToken {
    #[serde(flatten)]
    token: ApiToken,
    /// The full token. Shown only in this response; only its hash is kept.
    secret: String,
}

/// Create a token. Session only (`access::SESSION_ONLY`): a token cannot
/// mint another one and so outlive its own expiry or revocation.
pub async fn create_token(
    State(state): State<AppState>,
    access: Access,
    Json(body): Json<TokenBody>,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let user_id = access.user()?;
    let mut errors = FieldErrors::default();
    let name = body.name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_TOKEN_NAME_LEN
        || name.chars().any(char::is_control)
    {
        errors.add(
            "name",
            format!("must be 1 to {MAX_TOKEN_NAME_LEN} characters"),
        );
    }
    let role = body.role.unwrap_or(access.role);
    if role > access.role {
        errors.add("role", "cannot be higher than your own role");
    }
    if let Some(days) = body.expires_in_days
        && !(1..=MAX_TOKEN_DAYS).contains(&days)
    {
        errors.add(
            "expires_in_days",
            format!("must be between 1 and {MAX_TOKEN_DAYS}"),
        );
    }
    errors.into_result()?;
    let new = auth::new_token();
    let token = store::create_token(
        &state.pool,
        access.workspace,
        &store::NewApiToken {
            user_id,
            name,
            prefix: &new.prefix,
            hash: &new.hash,
            role,
            expires_at: body
                .expires_in_days
                .map(|d| Utc::now() + chrono::Duration::days(i64::from(d))),
        },
    )
    .await?
    // Removed from the workspace while this request was running.
    .ok_or_else(ApiError::unauthenticated)?;
    audit::record(
        &state.pool,
        access.actor(),
        "token.created",
        "api_token",
        Some(token.id),
        &json!({
            "name": token.name,
            "prefix": token.prefix,
            "role": token.role,
        }),
    )
    .await?;
    tracing::info!(user_id = %user_id, token_id = %token.id, "api token created");
    Ok((
        StatusCode::CREATED,
        Json(CreatedToken {
            token,
            secret: new.secret,
        }),
    ))
}

pub async fn revoke_token(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    let user_id = access.user()?;
    if store::revoke_token(&state.pool, access.workspace, user_id, id).await? {
        audit::record(
            &state.pool,
            access.actor(),
            "token.revoked",
            "api_token",
            Some(id),
            &json!({}),
        )
        .await?;
        tracing::info!(user_id = %user_id, token_id = %id, "api token revoked");
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("token"))
    }
}

// --- Members -------------------------------------------------------------------

#[derive(Serialize)]
pub struct MemberList {
    pub items: Vec<Member>,
    pub next_cursor: Option<String>,
}

pub async fn list_members(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<CursorParams>,
) -> Result<Json<MemberList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_timestamp_text_cursor(params.cursor.as_deref())?;
    let page = store::list_members(&state.pool, ws, cursor, limit).await?;
    Ok(Json(MemberList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddMemberBody {
    email: String,
    role: Role,
    #[serde(default)]
    display_name: Option<String>,
    /// Initial password, required when the email has no account yet.
    #[serde(default)]
    password: Option<String>,
}

/// Add someone to the workspace. A new email gets an account with the
/// given initial password, which they should change after signing in.
pub async fn add_member(
    State(state): State<AppState>,
    access: Access,
    Json(body): Json<AddMemberBody>,
) -> Result<(StatusCode, Json<Member>), ApiError> {
    let mut errors = FieldErrors::default();
    let email = errors.check("email", validate_email(&body.email));
    let display_name = errors.check("display_name", display_name(body.display_name.as_deref()));
    if let Some(p) = &body.password {
        errors.check("password", auth::validate_password(p));
    }
    errors.into_result()?;
    let hash = match &body.password {
        Some(p) => Some(auth::hash_password(p).await),
        None => None,
    };
    let member = store::add_member(
        &state.pool,
        access.workspace,
        &email.unwrap_or_default(),
        &display_name.unwrap_or_default(),
        hash.as_deref(),
        body.role,
    )
    .await?
    .map_err(member_error)?;
    audit::record(
        &state.pool,
        access.actor(),
        "member.added",
        "member",
        Some(member.user_id),
        &json!({ "role": member.role }),
    )
    .await?;
    tracing::info!(
        actor_id = ?access.user_id,
        user_id = %member.user_id,
        workspace_id = %access.workspace,
        role = member.role.as_str(),
        "member added"
    );
    Ok((StatusCode::CREATED, Json(member)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleBody {
    role: Role,
}

pub async fn update_member(
    State(state): State<AppState>,
    access: Access,
    Path(user_id): Path<Uuid>,
    Json(body): Json<RoleBody>,
) -> Result<Json<Member>, ApiError> {
    let member = store::set_member_role(&state.pool, access.workspace, user_id, body.role)
        .await?
        .map_err(member_error)?;
    audit::record(
        &state.pool,
        access.actor(),
        "member.role_updated",
        "member",
        Some(user_id),
        &json!({ "role": body.role }),
    )
    .await?;
    tracing::info!(
        actor_id = ?access.user_id,
        user_id = %user_id,
        workspace_id = %access.workspace,
        role = body.role.as_str(),
        "member role changed"
    );
    Ok(Json(member))
}

pub async fn remove_member(
    State(state): State<AppState>,
    access: Access,
    Path(user_id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    store::remove_member(&state.pool, access.workspace, user_id)
        .await?
        .map_err(member_error)?;
    audit::record(
        &state.pool,
        access.actor(),
        "member.removed",
        "member",
        Some(user_id),
        &json!({}),
    )
    .await?;
    tracing::info!(
        actor_id = ?access.user_id,
        user_id = %user_id,
        workspace_id = %access.workspace,
        "member removed"
    );
    Ok(StatusCode::NO_CONTENT)
}

fn member_error(e: MemberError) -> ApiError {
    match e {
        MemberError::NotFound => ApiError::not_found("member"),
        MemberError::AlreadyMember => {
            ApiError::conflict("already_member", "that person is already a member")
        }
        MemberError::LastOwner => ApiError::conflict(
            "last_owner",
            "a workspace needs at least one owner; make someone else owner first",
        ),
        MemberError::PasswordRequired => {
            let mut errors = FieldErrors::default();
            errors.add("password", "is required for a new account");
            errors.into_result().unwrap_err()
        }
    }
}

// --- Validation ----------------------------------------------------------------

fn validate_email(raw: &str) -> Result<String, String> {
    let email = raw.trim();
    let valid = email.len() <= MAX_EMAIL_LEN
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    if valid {
        Ok(email.to_owned())
    } else {
        Err("must be an email address".into())
    }
}

fn validate_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(format!("must be 1 to {MAX_NAME_LEN} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("must not contain control characters".into());
    }
    Ok(name.to_owned())
}

fn display_name(raw: Option<&str>) -> Result<String, String> {
    match raw.map(str::trim) {
        None | Some("") => Ok(String::new()),
        Some(n) => validate_name(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_rules() {
        assert_eq!(validate_email(" a@b.co ").unwrap(), "a@b.co");
        for bad in [
            "",
            "a",
            "a@b",
            "@b.co",
            "a b@c.co",
            &format!("{}@b.co", "a".repeat(260)),
        ] {
            assert!(validate_email(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn login_body_debug_hides_password() {
        let body: LoginBody =
            serde_json::from_str(r#"{"email":"a@b.co","password":"hunter2-secret"}"#).unwrap();
        assert!(!format!("{body:?}").contains("hunter2"));
    }
}
