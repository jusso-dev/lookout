//! The audit trail for auth, user, watch, channel, config and destructive
//! operations. Entries record actor, IP, target and structured details — never
//! passwords, tokens or page content (#85).

use std::net::IpAddr;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgExecutor, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{Cursor, Page};

/// Who did it. Instance-wide jobs (scheduled pruning) have no workspace or
/// user; `LOOKOUT_AUTH_MODE=none` has a workspace but no user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Actor {
    pub workspace: Option<WorkspaceId>,
    pub user: Option<Uuid>,
    pub ip: Option<IpAddr>,
}

impl Actor {
    pub const INSTANCE: Self = Self {
        workspace: None,
        user: None,
        ip: None,
    };

    pub fn system(workspace: Option<WorkspaceId>, user: Option<Uuid>, ip: Option<IpAddr>) -> Self {
        Self {
            workspace,
            user,
            ip,
        }
    }
}

/// One row from `audit_entries`, joined with the actor's email when present.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct AuditEntry {
    pub id: Uuid,
    pub workspace_id: Option<WorkspaceId>,
    pub actor_id: Option<Uuid>,
    pub actor_email: Option<String>,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<Uuid>,
    pub ip: Option<String>,
    pub details: Value,
    pub created_at: DateTime<Utc>,
}

/// Optional filters for [`list`].
#[derive(Debug, Default, Clone)]
pub struct AuditFilter {
    pub action: Option<String>,
    pub actor_id: Option<Uuid>,
    pub target_type: Option<String>,
    pub target_id: Option<Uuid>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

pub async fn record(
    db: impl PgExecutor<'_>,
    actor: Actor,
    action: &str,
    target_type: &str,
    target_id: Option<Uuid>,
    details: &Value,
) -> sqlx::Result<()> {
    let ip = actor.ip.map(|ip| ip.to_string());
    sqlx::query(
        "INSERT INTO audit_entries (id, action, target_type, target_id, details, \
             workspace_id, actor_id, ip) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(Uuid::new_v4())
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(details)
    .bind(actor.workspace)
    .bind(actor.user)
    .bind(ip)
    .execute(db)
    .await?;
    Ok(())
}

/// Record an audit entry without failing the caller, logging any write failure
/// with structured context (never credentials) so audit loss is never silent.
pub async fn record_best_effort(
    db: impl PgExecutor<'_>,
    actor: Actor,
    action: &str,
    target_type: &str,
    target_id: Option<Uuid>,
    details: &Value,
) {
    if let Err(err) = record(db, actor, action, target_type, target_id, details).await {
        tracing::warn!(
            error = %err,
            action,
            target_type,
            target_id = ?target_id,
            workspace_id = ?actor.workspace,
            "failed to record audit entry"
        );
    }
}

/// List audit entries newest first with keyset cursor pagination.
///
/// Scoped strictly to `ws`. Only instance admins (`include_instance = true`,
/// i.e. owners of the Default workspace) also see instance-wide entries
/// (`workspace_id IS NULL`), such as scheduled pruning or unknown-email failed
/// sign-ins.
pub async fn list(
    pool: &PgPool,
    ws: WorkspaceId,
    include_instance: bool,
    filter: &AuditFilter,
    cursor: Option<Cursor>,
    limit: u32,
) -> sqlx::Result<Page<AuditEntry>> {
    let rows: Vec<AuditEntry> = sqlx::query_as(
        "SELECT a.id, a.workspace_id, a.actor_id, u.email::text AS actor_email, \
             a.action, a.target_type, a.target_id, a.ip, a.details, a.created_at \
         FROM audit_entries a \
         LEFT JOIN users u ON u.id = a.actor_id \
         WHERE (a.workspace_id = $1 OR ($2 AND a.workspace_id IS NULL)) \
           AND ($3::text IS NULL OR a.action = $3) \
           AND ($4::uuid IS NULL OR a.actor_id = $4) \
           AND ($5::text IS NULL OR a.target_type = $5) \
           AND ($6::uuid IS NULL OR a.target_id = $6) \
           AND ($7::timestamptz IS NULL OR a.created_at >= $7) \
           AND ($8::timestamptz IS NULL OR a.created_at <= $8) \
           AND ($9::timestamptz IS NULL OR (a.created_at, a.id) < ($9, $10)) \
         ORDER BY a.created_at DESC, a.id DESC \
         LIMIT $11",
    )
    .bind(ws)
    .bind(include_instance)
    .bind(filter.action.as_deref())
    .bind(filter.actor_id)
    .bind(filter.target_type.as_deref())
    .bind(filter.target_id)
    .bind(filter.since)
    .bind(filter.until)
    .bind(cursor.map(|c| c.at))
    .bind(cursor.map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await?;
    Ok(Page::from_rows(rows, limit, |e| Cursor {
        at: e.created_at,
        id: e.id,
    }))
}
