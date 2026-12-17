//! Users, workspaces, memberships, sessions, API tokens and the login
//! throttle.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{Cursor, Page, TimestampTextCursor};
use crate::auth::Role;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub role: Role,
}

fn secs(d: Duration) -> f64 {
    d.as_secs_f64()
}

pub async fn user_count(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(pool)
        .await
}

/// Create the first user as owner of the default workspace. Returns `None`
/// if any user already exists; concurrent calls serialise on a table lock.
pub async fn setup(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    password_hash: &str,
    workspace_name: Option<&str>,
) -> sqlx::Result<Option<User>> {
    let mut tx = pool.begin().await?;
    sqlx::query("LOCK TABLE users IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(&mut *tx)
        .await?;
    if exists {
        return Ok(None);
    }
    let user = insert_user(&mut tx, email, display_name, password_hash).await?;
    add_membership(&mut tx, user.id, WorkspaceId::DEFAULT, Role::Owner).await?;
    if let Some(name) = workspace_name {
        sqlx::query("UPDATE workspaces SET name = $2 WHERE id = $1")
            .bind(WorkspaceId::DEFAULT)
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Some(user))
}

async fn insert_user(
    tx: &mut sqlx::PgTransaction<'_>,
    email: &str,
    display_name: &str,
    password_hash: &str,
) -> sqlx::Result<User> {
    sqlx::query_as(
        "INSERT INTO users (id, email, display_name, password_hash) VALUES ($1, $2, $3, $4) \
         RETURNING id, email::text, display_name",
    )
    .bind(Uuid::new_v4())
    .bind(email)
    .bind(display_name)
    .bind(password_hash)
    .fetch_one(&mut **tx)
    .await
}

async fn add_membership(
    tx: &mut sqlx::PgTransaction<'_>,
    user_id: Uuid,
    workspace: WorkspaceId,
    role: Role,
) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "INSERT INTO memberships (user_id, workspace_id, role) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(workspace)
    .bind(role)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected() > 0)
}

#[derive(Debug, Clone, FromRow)]
pub struct Credentials {
    pub id: Uuid,
    pub password_hash: String,
    pub disabled: bool,
}

pub async fn user(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<User>> {
    sqlx::query_as("SELECT id, email::text, display_name FROM users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn credentials_by_email(pool: &PgPool, email: &str) -> sqlx::Result<Option<Credentials>> {
    sqlx::query_as(
        "SELECT id, password_hash, disabled_at IS NOT NULL AS disabled FROM users WHERE email = $1::citext",
    )
    .bind(email)
    .fetch_optional(pool)
    .await
}

pub async fn password_hash(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
}

/// Optional audit entry written atomically inside a database transaction.
pub struct AuditWrite<'a> {
    pub actor: super::audit::Actor,
    pub action: &'a str,
    pub target_type: &'a str,
    pub target_id: Option<Uuid>,
    pub details: serde_json::Value,
}

/// Set a new password, end every other session of the user, invalidate any
/// outstanding password reset tokens, and optionally record an audit entry in
/// the same transaction. With `verified_hash` (a user changing their own
/// password) the update only happens if the password is still the one they
/// proved they know, so it cannot overwrite an operator's reset that landed in
/// between; returns false then. The command-line reset passes `None` and always
/// applies.
pub async fn set_password(
    pool: &PgPool,
    user_id: Uuid,
    hash: &str,
    verified_hash: Option<&str>,
    keep_session: Option<Uuid>,
    audit_write: Option<AuditWrite<'_>>,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    // Row lock: serialises with create_session.
    let updated = sqlx::query(
        "UPDATE users SET password_hash = $2 WHERE id = $1 \
           AND ($3::text IS NULL OR password_hash = $3)",
    )
    .bind(user_id)
    .bind(hash)
    .bind(verified_hash)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND id IS DISTINCT FROM $2")
        .bind(user_id)
        .bind(keep_session)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE password_reset_tokens SET used_at = now() \
         WHERE user_id = $1 AND used_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    if let Some(aw) = audit_write {
        super::audit::record(
            &mut *tx,
            aw.actor,
            aw.action,
            aw.target_type,
            aw.target_id,
            &aw.details,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// The user's workspaces, oldest membership first.
pub async fn workspaces(pool: &PgPool, user_id: Uuid) -> sqlx::Result<Vec<Workspace>> {
    sqlx::query_as(
        "SELECT w.id, w.name, m.role FROM memberships m JOIN workspaces w ON w.id = m.workspace_id \
         WHERE m.user_id = $1 ORDER BY m.created_at, w.name",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn workspace_name(pool: &PgPool, ws: WorkspaceId) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_one(pool)
        .await
}

/// A new workspace with `user_id` as its owner.
pub async fn create_workspace(pool: &PgPool, user_id: Uuid, name: &str) -> sqlx::Result<Workspace> {
    let mut tx = pool.begin().await?;
    let id = WorkspaceId(Uuid::new_v4());
    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, $2)")
        .bind(id)
        .bind(name)
        .execute(&mut *tx)
        .await?;
    add_membership(&mut tx, user_id, id, Role::Owner).await?;
    tx.commit().await?;
    Ok(Workspace {
        id,
        name: name.to_owned(),
        role: Role::Owner,
    })
}

// --- Sessions ----------------------------------------------------------------

pub struct NewSession<'a> {
    /// The password hash the sign-in was verified against (or that setup
    /// wrote). When `Some`, the session is only created if it is still the
    /// user's hash, so a password reset that lands in between cannot be
    /// bypassed. OIDC sign-ins pass `None`.
    pub verified_hash: Option<&'a str>,
    pub token_hash: &'a [u8],
    pub user_id: Uuid,
    pub workspace: WorkspaceId,
    pub csrf_token: &'a str,
    pub ip: Option<&'a str>,
    pub user_agent: Option<&'a str>,
    pub ttl: Duration,
    /// The browser's previous session (cookie hash), ended in the same
    /// transaction once this one exists. Sign-in rotation.
    pub replaces: Option<&'a [u8]>,
}

/// Create a session. `None` if the password changed since it was verified,
/// the user was disabled or is no longer a member of the workspace. The
/// user and membership rows are locked, so this serialises with
/// [`set_password`] and [`remove_member`]: either they see and delete this
/// session, or this sees their change and refuses.
pub async fn create_session(pool: &PgPool, s: &NewSession<'_>) -> sqlx::Result<Option<Uuid>> {
    let id = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    let created = sqlx::query(
        "WITH u AS (SELECT users.id FROM users \
             JOIN memberships m ON m.user_id = users.id AND m.workspace_id = $4 \
             WHERE users.id = $3 AND users.disabled_at IS NULL \
               AND ($9::text IS NULL OR users.password_hash = $9) FOR UPDATE) \
         INSERT INTO sessions (id, token_hash, user_id, workspace_id, csrf_token, ip, user_agent, \
             expires_at) \
         SELECT $1, $2, u.id, $4, $5, $6, $7, now() + make_interval(secs => $8) FROM u",
    )
    .bind(id)
    .bind(s.token_hash)
    .bind(s.user_id)
    .bind(s.workspace)
    .bind(s.csrf_token)
    .bind(s.ip)
    .bind(s.user_agent)
    .bind(secs(s.ttl))
    .bind(s.verified_hash)
    .execute(&mut *tx)
    .await?;
    if created.rows_affected() == 0 {
        // Nothing happened, so the previous session is kept.
        return Ok(None);
    }
    if let Some(old) = s.replaces {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(old)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Some(id))
}

/// Who a request is, from its session or token.
#[derive(Debug, Clone, FromRow)]
pub struct Principal {
    /// Session or token id.
    pub id: Uuid,
    pub user_id: Uuid,
    pub workspace_id: WorkspaceId,
    pub role: Role,
    /// Sessions only.
    pub csrf_token: Option<String>,
}

/// A live session whose user is enabled and still a member of the session's
/// workspace. The role is read on every request, so role changes and
/// removals apply at once.
pub async fn session(pool: &PgPool, token_hash: &[u8]) -> sqlx::Result<Option<Principal>> {
    sqlx::query_as(
        "UPDATE sessions s SET last_seen_at = now() \
         FROM memberships m, users u \
         WHERE s.token_hash = $1 AND s.expires_at > now() \
           AND m.user_id = s.user_id AND m.workspace_id = s.workspace_id \
           AND u.id = s.user_id AND u.disabled_at IS NULL \
         RETURNING s.id, s.user_id, s.workspace_id, m.role, s.csrf_token",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await
}

pub async fn delete_session(pool: &PgPool, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_session_by_hash(pool: &PgPool, token_hash: &[u8]) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// Move a session to another workspace the user belongs to. Returns false
/// if the user is not a member of it.
pub async fn switch_workspace(
    pool: &PgPool,
    session_id: Uuid,
    user_id: Uuid,
    ws: WorkspaceId,
) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE sessions SET workspace_id = $3 WHERE id = $1 AND user_id = $2 \
           AND EXISTS (SELECT 1 FROM memberships WHERE user_id = $2 AND workspace_id = $3)",
    )
    .bind(session_id)
    .bind(user_id)
    .bind(ws)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct SessionInfo {
    pub id: Uuid,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

pub async fn list_sessions(
    pool: &PgPool,
    user_id: Uuid,
    cursor: Option<Cursor>,
    limit: u32,
) -> sqlx::Result<Page<SessionInfo>> {
    let rows: Vec<SessionInfo> = sqlx::query_as(
        "SELECT id, ip, user_agent, created_at, last_seen_at, expires_at FROM sessions \
         WHERE user_id = $1 AND expires_at > now() \
           AND ($2::timestamptz IS NULL OR (last_seen_at, id) < ($2, $3)) \
         ORDER BY last_seen_at DESC, id DESC LIMIT $4",
    )
    .bind(user_id)
    .bind(cursor.map(|c| c.at))
    .bind(cursor.map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await?;
    Ok(Page::from_rows(rows, limit, |s| Cursor {
        at: s.last_seen_at,
        id: s.id,
    }))
}

pub async fn delete_user_session(pool: &PgPool, user_id: Uuid, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM sessions WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete_expired_sessions(pool: &PgPool) -> sqlx::Result<u64> {
    let result = sqlx::query("DELETE FROM sessions WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

// --- API tokens --------------------------------------------------------------

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct ApiToken {
    pub id: Uuid,
    pub name: String,
    pub prefix: String,
    pub role: Role,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
}

const TOKEN_COLUMNS: &str =
    "id, name, prefix, role, created_at, last_used_at, expires_at, revoked_at";

pub struct NewApiToken<'a> {
    pub user_id: Uuid,
    pub name: &'a str,
    pub prefix: &'a str,
    pub hash: &'a [u8],
    pub role: Role,
    pub expires_at: Option<DateTime<Utc>>,
}

/// Create a token. `None` if the user is no longer a member of the
/// workspace: the membership row is locked, so this serialises with
/// [`remove_member`], which either sees and revokes the new token or makes
/// this insert nothing.
pub async fn create_token(
    pool: &PgPool,
    ws: WorkspaceId,
    t: &NewApiToken<'_>,
) -> sqlx::Result<Option<ApiToken>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "WITH m AS (SELECT user_id FROM memberships \
             WHERE workspace_id = $2 AND user_id = $3 FOR KEY SHARE) \
         INSERT INTO api_tokens (id, workspace_id, user_id, name, prefix, token_hash, role, \
             expires_at) \
         SELECT $1, $2, m.user_id, $4, $5, $6, $7, $8 FROM m RETURNING {TOKEN_COLUMNS}"
    )))
    .bind(Uuid::new_v4())
    .bind(ws)
    .bind(t.user_id)
    .bind(t.name)
    .bind(t.prefix)
    .bind(t.hash)
    .bind(t.role)
    .bind(t.expires_at)
    .fetch_optional(pool)
    .await
}

/// The user's tokens in this workspace, newest first, revoked ones included.
pub async fn list_tokens(
    pool: &PgPool,
    ws: WorkspaceId,
    user_id: Uuid,
    cursor: Option<Cursor>,
    limit: u32,
) -> sqlx::Result<Page<ApiToken>> {
    let rows: Vec<ApiToken> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {TOKEN_COLUMNS} FROM api_tokens \
         WHERE workspace_id = $1 AND user_id = $2 \
           AND ($3::timestamptz IS NULL OR (created_at, id) < ($3, $4)) \
         ORDER BY created_at DESC, id DESC LIMIT $5"
    )))
    .bind(ws)
    .bind(user_id)
    .bind(cursor.map(|c| c.at))
    .bind(cursor.map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await?;
    Ok(Page::from_rows(rows, limit, |t| Cursor {
        at: t.created_at,
        id: t.id,
    }))
}

/// Revoke one of the user's tokens. Idempotent; false if there is no such token.
pub async fn revoke_token(
    pool: &PgPool,
    ws: WorkspaceId,
    user_id: Uuid,
    id: Uuid,
) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE api_tokens SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE id = $1 AND workspace_id = $2 AND user_id = $3",
    )
    .bind(id)
    .bind(ws)
    .bind(user_id)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// A live token whose user is enabled and still a member of its workspace.
/// Records the use. The role is the lower of the token's and the member's.
pub async fn token(pool: &PgPool, token_hash: &[u8]) -> sqlx::Result<Option<Principal>> {
    sqlx::query_as(
        "UPDATE api_tokens t SET last_used_at = now() \
         FROM memberships m, users u \
         WHERE t.token_hash = $1 AND t.revoked_at IS NULL \
           AND (t.expires_at IS NULL OR t.expires_at > now()) \
           AND m.user_id = t.user_id AND m.workspace_id = t.workspace_id \
           AND u.id = t.user_id AND u.disabled_at IS NULL \
         RETURNING t.id, t.user_id, t.workspace_id, \
             CASE WHEN array_position(ARRAY['viewer','editor','owner'], t.role) \
                     < array_position(ARRAY['viewer','editor','owner'], m.role) \
                  THEN t.role ELSE m.role END AS role, \
             NULL::text AS csrf_token",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await
}

// --- Members -----------------------------------------------------------------

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Member {
    pub user_id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: Role,
    pub joined_at: DateTime<Utc>,
}

const MEMBER_SELECT: &str = "SELECT u.id AS user_id, u.email::text AS email, u.display_name, \
     m.role, m.created_at AS joined_at \
     FROM memberships m JOIN users u ON u.id = m.user_id";

pub async fn list_members(
    pool: &PgPool,
    ws: WorkspaceId,
    cursor: Option<TimestampTextCursor>,
    limit: u32,
) -> sqlx::Result<Page<Member, TimestampTextCursor>> {
    let rows: Vec<Member> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{MEMBER_SELECT} WHERE m.workspace_id = $1 \
         AND ($2::timestamptz IS NULL OR (m.created_at, u.email, u.id) > ($2, $3::citext, $4)) \
         ORDER BY m.created_at ASC, u.email ASC, u.id ASC LIMIT $5"
    )))
    .bind(ws)
    .bind(cursor.as_ref().map(|c| c.at))
    .bind(cursor.as_ref().map(|c| c.text.as_str()))
    .bind(cursor.as_ref().map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await?;
    Ok(Page::from_rows(rows, limit, |m| TimestampTextCursor {
        at: m.joined_at,
        text: m.email.clone(),
        id: m.user_id,
    }))
}

async fn member(
    tx: &mut sqlx::PgTransaction<'_>,
    ws: WorkspaceId,
    user_id: Uuid,
) -> sqlx::Result<Option<Member>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{MEMBER_SELECT} WHERE m.workspace_id = $1 AND m.user_id = $2"
    )))
    .bind(ws)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
}

#[derive(Debug, PartialEq, Eq)]
pub enum MemberError {
    NotFound,
    AlreadyMember,
    /// A workspace always keeps at least one owner.
    LastOwner,
    /// A new user needs an initial password.
    PasswordRequired,
}

/// Add a member. A new email creates the user with `password_hash`; an
/// existing user is added as they are (their password is not changed).
pub async fn add_member(
    pool: &PgPool,
    ws: WorkspaceId,
    email: &str,
    display_name: &str,
    password_hash: Option<&str>,
    role: Role,
) -> sqlx::Result<Result<Member, MemberError>> {
    let mut tx = pool.begin().await?;
    let existing: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE email = $1::citext")
            .bind(email)
            .fetch_optional(&mut *tx)
            .await?;
    let user_id = match (existing, password_hash) {
        (Some(id), _) => id,
        (None, None) => return Ok(Err(MemberError::PasswordRequired)),
        // Another workspace may create the same email at the same time: on
        // conflict, take the account that won and leave its password alone.
        (None, Some(hash)) => {
            let inserted: Option<Uuid> = sqlx::query_scalar(
                "INSERT INTO users (id, email, display_name, password_hash) \
                 VALUES ($1, $2, $3, $4) ON CONFLICT (email) DO NOTHING RETURNING id",
            )
            .bind(Uuid::new_v4())
            .bind(email)
            .bind(display_name)
            .bind(hash)
            .fetch_optional(&mut *tx)
            .await?;
            match inserted {
                Some(id) => id,
                // A separate statement gets a fresh snapshot under Read
                // Committed, so it sees the row the conflicting insert
                // committed (the same statement's snapshot would not).
                None => {
                    sqlx::query_scalar("SELECT id FROM users WHERE email = $1::citext")
                        .bind(email)
                        .fetch_one(&mut *tx)
                        .await?
                }
            }
        }
    };
    if !add_membership(&mut tx, user_id, ws, role).await? {
        return Ok(Err(MemberError::AlreadyMember));
    }
    let added = member(&mut tx, ws, user_id).await?;
    tx.commit().await?;
    Ok(added.ok_or(MemberError::NotFound))
}

/// Lock the workspace's owners and refuse to leave it without one.
async fn guard_last_owner(
    tx: &mut sqlx::PgTransaction<'_>,
    ws: WorkspaceId,
    user_id: Uuid,
) -> sqlx::Result<Result<(), MemberError>> {
    let owners: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM memberships WHERE workspace_id = $1 AND role = 'owner' FOR UPDATE",
    )
    .bind(ws)
    .fetch_all(&mut **tx)
    .await?;
    Ok(if owners == [user_id] {
        Err(MemberError::LastOwner)
    } else {
        Ok(())
    })
}

pub async fn set_member_role(
    pool: &PgPool,
    ws: WorkspaceId,
    user_id: Uuid,
    role: Role,
) -> sqlx::Result<Result<Member, MemberError>> {
    let mut tx = pool.begin().await?;
    if role != Role::Owner
        && let Err(e) = guard_last_owner(&mut tx, ws, user_id).await?
    {
        return Ok(Err(e));
    }
    let updated =
        sqlx::query("UPDATE memberships SET role = $3 WHERE workspace_id = $1 AND user_id = $2")
            .bind(ws)
            .bind(user_id)
            .bind(role)
            .execute(&mut *tx)
            .await?;
    if updated.rows_affected() == 0 {
        return Ok(Err(MemberError::NotFound));
    }
    let member = member(&mut tx, ws, user_id).await?;
    tx.commit().await?;
    Ok(member.ok_or(MemberError::NotFound))
}

/// Remove a member. Their sessions in the workspace end and their tokens
/// for it are revoked.
pub async fn remove_member(
    pool: &PgPool,
    ws: WorkspaceId,
    user_id: Uuid,
) -> sqlx::Result<Result<(), MemberError>> {
    let mut tx = pool.begin().await?;
    if let Err(e) = guard_last_owner(&mut tx, ws, user_id).await? {
        return Ok(Err(e));
    }
    let deleted = sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    if deleted.rows_affected() == 0 {
        return Ok(Err(MemberError::NotFound));
    }
    sqlx::query("DELETE FROM sessions WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE api_tokens SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

// --- Login throttle ----------------------------------------------------------

/// True if any of `keys` is locked out now.
pub async fn is_locked(pool: &PgPool, keys: &[&str]) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM login_throttle \
         WHERE key = ANY($1) AND locked_until > now())",
    )
    .bind(keys)
    .fetch_one(pool)
    .await
}

/// Count a failed sign-in for `key`. Failures older than `window` are
/// forgotten. Reaching `max` sets `locked_until` and restarts the count in
/// the same statement, so a count at the limit always comes with a lock.
/// Returns true when this failure caused the lock.
pub async fn record_failure(
    pool: &PgPool,
    key: &str,
    max: u32,
    window: Duration,
) -> sqlx::Result<bool> {
    // One row write: reaching `$2` sets `locked_until` and restarts the
    // count together, so a count at the limit never exists without its
    // lock. `now()` is fixed for the transaction, so a lock ending exactly
    // `window` from now was set by this statement.
    sqlx::query_scalar(
        "INSERT INTO login_throttle AS t (key, failures, window_start, locked_until) \
         VALUES ($1, CASE WHEN $2 <= 1 THEN 0 ELSE 1 END, now(), \
             CASE WHEN $2 <= 1 THEN now() + make_interval(secs => $3) END) \
         ON CONFLICT (key) DO UPDATE SET \
             failures = CASE \
                 WHEN t.window_start <= now() - make_interval(secs => $3) \
                     THEN CASE WHEN $2 <= 1 THEN 0 ELSE 1 END \
                 WHEN t.failures + 1 >= $2 THEN 0 \
                 ELSE t.failures + 1 END, \
             locked_until = CASE \
                 WHEN (CASE WHEN t.window_start <= now() - make_interval(secs => $3) \
                         THEN 1 ELSE t.failures + 1 END) >= $2 \
                     THEN now() + make_interval(secs => $3) \
                 ELSE t.locked_until END, \
             window_start = CASE \
                 WHEN t.window_start <= now() - make_interval(secs => $3) \
                   OR t.failures + 1 >= $2 THEN now() \
                 ELSE t.window_start END \
         RETURNING failures = 0 AND locked_until = now() + make_interval(secs => $3)",
    )
    .bind(key)
    .bind(i32::try_from(max).unwrap_or(i32::MAX))
    .bind(secs(window))
    .fetch_one(pool)
    .await
}

/// Lift a lockout and forget the failures for `key` (operator reset).
pub async fn unlock(pool: &PgPool, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM login_throttle WHERE key = $1")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

/// After a successful sign-in, forget the failures for `key`. A lock that
/// is still running is kept: a sign-in that raced a lockout cannot end it.
pub async fn clear_failures(pool: &PgPool, key: &str) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM login_throttle WHERE key = $1 \
           AND (locked_until IS NULL OR locked_until <= now())",
    )
    .bind(key)
    .execute(pool)
    .await?;
    Ok(())
}

/// The user's primary (oldest) workspace, if any.
pub async fn user_primary_workspace(
    pool: &PgPool,
    user_id: Uuid,
) -> sqlx::Result<Option<WorkspaceId>> {
    sqlx::query_scalar(
        "SELECT workspace_id FROM memberships WHERE user_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

// --- Password reset tokens (#83) ---------------------------------------------

/// Store a single-use expiring password reset token hash for `user_id` and
/// clean up expired tokens.
pub async fn create_password_reset_token(
    pool: &PgPool,
    user_id: Uuid,
    token_hash: &[u8],
    ttl: Duration,
) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM password_reset_tokens WHERE expires_at <= now()")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO password_reset_tokens (id, user_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, now() + make_interval(secs => $4))",
    )
    .bind(id)
    .bind(user_id)
    .bind(token_hash)
    .bind(secs(ttl))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Atomically consume a valid, unused, unexpired password reset token, update
/// the user's password hash, invalidate all other reset tokens and all active
/// sessions for the user, and lift any email login lockout.
///
/// Returns `None` if the token does not exist, was already used, has expired,
/// or the user is disabled.
pub async fn consume_password_reset_token(
    pool: &PgPool,
    token_hash: &[u8],
    new_password_hash: &str,
    actor_ip: Option<std::net::IpAddr>,
) -> sqlx::Result<Option<User>> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, Uuid, String, String)> = sqlx::query_as(
        "SELECT t.id, u.id, u.email::text, u.display_name \
         FROM password_reset_tokens t \
         JOIN users u ON u.id = t.user_id \
         WHERE t.token_hash = $1 AND t.used_at IS NULL AND t.expires_at > now() \
           AND u.disabled_at IS NULL \
         FOR UPDATE",
    )
    .bind(token_hash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((token_id, user_id, email, display_name)) = row else {
        return Ok(None);
    };
    sqlx::query("UPDATE password_reset_tokens SET used_at = now() WHERE id = $1")
        .bind(token_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM password_reset_tokens WHERE user_id = $1 AND id <> $2")
        .bind(user_id)
        .bind(token_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(user_id)
        .bind(new_password_hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM login_throttle WHERE key = $1")
        .bind(crate::auth::email_key(&email))
        .execute(&mut *tx)
        .await?;
    let ws: Option<WorkspaceId> = sqlx::query_scalar(
        "SELECT workspace_id FROM memberships WHERE user_id = $1 ORDER BY created_at LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;
    super::audit::record(
        &mut *tx,
        super::audit::Actor::system(ws, Some(user_id), actor_ip),
        "auth.password_reset_completed",
        "user",
        Some(user_id),
        &serde_json::json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(User {
        id: user_id,
        email,
        display_name,
    }))
}

// --- OIDC auth states and linked identities (#84) ----------------------------

#[derive(Debug, Clone, FromRow)]
pub struct OidcAuthState {
    pub nonce: String,
    pub pkce_verifier: String,
    pub redirect_next: String,
}

/// Persist an ephemeral OIDC PKCE/state/nonce record bound to a browser cookie.
pub async fn create_oidc_state(
    pool: &PgPool,
    state_hash: &[u8],
    binding_hash: &[u8],
    nonce: &str,
    pkce_verifier: &str,
    redirect_next: &str,
    ttl: Duration,
) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM oidc_auth_states WHERE expires_at <= now()")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO oidc_auth_states (state_hash, binding_hash, nonce, pkce_verifier, \
             redirect_next, expires_at) \
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6))",
    )
    .bind(state_hash)
    .bind(binding_hash)
    .bind(nonce)
    .bind(pkce_verifier)
    .bind(redirect_next)
    .bind(secs(ttl))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Atomically consume a single-use unexpired OIDC auth state matching both
/// `state_hash` and `binding_hash`.
pub async fn consume_oidc_state(
    pool: &PgPool,
    state_hash: &[u8],
    binding_hash: &[u8],
) -> sqlx::Result<Option<OidcAuthState>> {
    sqlx::query_as(
        "DELETE FROM oidc_auth_states \
         WHERE state_hash = $1 AND binding_hash = $2 AND expires_at > now() \
         RETURNING nonce, pkce_verifier, redirect_next",
    )
    .bind(state_hash)
    .bind(binding_hash)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone)]
pub struct OidcUserOutcome {
    pub user: User,
    pub created: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OidcUserError {
    Disabled,
    SignupDisabled,
    SubjectMismatch,
}

async fn resolve_existing_oidc_user(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    issuer: &str,
    subject: &str,
    email: &str,
) -> sqlx::Result<Option<Result<OidcUserOutcome, OidcUserError>>> {
    // 1. Existing linked identity.
    let linked: Option<(Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT u.id, u.email::text, u.display_name, u.disabled_at IS NOT NULL \
         FROM oidc_identities oi \
         JOIN users u ON u.id = oi.user_id \
         WHERE oi.issuer = $1 AND oi.subject = $2",
    )
    .bind(issuer)
    .bind(subject)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, email, display_name, disabled)) = linked {
        if disabled {
            return Ok(Some(Err(OidcUserError::Disabled)));
        }
        return Ok(Some(Ok(OidcUserOutcome {
            user: User {
                id,
                email,
                display_name,
            },
            created: false,
        })));
    }

    // 2. Existing user matched by verified email.
    let by_email: Option<(Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT id, email::text, display_name, disabled_at IS NOT NULL \
         FROM users WHERE email = $1::citext FOR UPDATE",
    )
    .bind(email)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, user_email, user_name, disabled)) = by_email {
        if disabled {
            return Ok(Some(Err(OidcUserError::Disabled)));
        }
        // Prevent hijacking an existing account already bound to a different sub on this issuer.
        let existing_sub: Option<String> = sqlx::query_scalar(
            "SELECT subject FROM oidc_identities WHERE issuer = $1 AND user_id = $2 LIMIT 1",
        )
        .bind(issuer)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(other) = existing_sub
            && other != subject
        {
            return Ok(Some(Err(OidcUserError::SubjectMismatch)));
        }
        let inserted = sqlx::query(
            "INSERT INTO oidc_identities (issuer, subject, user_id) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(issuer)
        .bind(subject)
        .bind(id)
        .execute(&mut **tx)
        .await?;
        if inserted.rows_affected() == 0 {
            // Another transaction bound (issuer, subject) or (issuer, user_id)
            // concurrently; verify the committed binding actually points to this user.
            let committed_user: Option<Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM oidc_identities WHERE issuer = $1 AND subject = $2",
            )
            .bind(issuer)
            .bind(subject)
            .fetch_optional(&mut **tx)
            .await?;
            if committed_user != Some(id) {
                return Ok(Some(Err(OidcUserError::SubjectMismatch)));
            }
        }
        return Ok(Some(Ok(OidcUserOutcome {
            user: User {
                id,
                email: user_email,
                display_name: user_name,
            },
            created: false,
        })));
    }

    Ok(None)
}

/// Resolve an authenticated OIDC identity to a Lookout user.
///
/// 1. Looks up `(issuer, subject)` in `oidc_identities`.
/// 2. Falls back to matching verified `email` (case-insensitive) and links the
///    identity, refusing if that user is already bound to a different subject on
///    the same issuer or a concurrent binding committed to another user.
/// 3. If no user exists and `allow_signup` is true, starts a provisioning
///    transaction that acquires the `users` table lock first (avoiding lock
///    upgrades), re-checks identity/email, creates the user with an unusable
///    password hash, and adds them to the Default workspace (as `owner` if they
///    are the very first user, otherwise `default_role`).
pub async fn find_or_provision_oidc_user(
    pool: &PgPool,
    issuer: &str,
    subject: &str,
    email: &str,
    display_name: &str,
    allow_signup: bool,
    default_role: Role,
) -> sqlx::Result<Result<OidcUserOutcome, OidcUserError>> {
    // Fast path for existing users without taking a table-level lock.
    {
        let mut tx = pool.begin().await?;
        if let Some(resolved) = resolve_existing_oidc_user(&mut tx, issuer, subject, email).await? {
            if resolved.is_ok() {
                tx.commit().await?;
            }
            return Ok(resolved);
        }
        // Roll back before provisioning so we never upgrade ROW SHARE -> EXCLUSIVE.
        tx.rollback().await?;
    }

    // 3. JIT user creation if allowed.
    if !allow_signup {
        return Ok(Err(OidcUserError::SignupDisabled));
    }
    let mut tx = pool.begin().await?;
    // Acquire EXCLUSIVE lock BEFORE any SELECT on `users` so concurrent signups
    // serialise cleanly without deadlocking on lock upgrades.
    sqlx::query("LOCK TABLE users IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    if let Some(resolved) = resolve_existing_oidc_user(&mut tx, issuer, subject, email).await? {
        if resolved.is_ok() {
            tx.commit().await?;
        }
        return Ok(resolved);
    }
    let has_users: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(&mut *tx)
        .await?;
    let role = if has_users { default_role } else { Role::Owner };
    let user = insert_user(
        &mut tx,
        email,
        display_name,
        crate::auth::UNUSABLE_PASSWORD_HASH,
    )
    .await?;
    add_membership(&mut tx, user.id, WorkspaceId::DEFAULT, role).await?;
    sqlx::query("INSERT INTO oidc_identities (issuer, subject, user_id) VALUES ($1, $2, $3)")
        .bind(issuer)
        .bind(subject)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Ok(OidcUserOutcome {
        user,
        created: true,
    }))
}
