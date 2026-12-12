//! The audit trail for destructive and bulk operations (watch deletes,
//! imports, prunes). Entries record counts and ids, never page content.
//! Entries carry the workspace and acting user; the read API is #85.

use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

use super::WorkspaceId;

/// Who did it. Instance-wide jobs (scheduled pruning) have no workspace or
/// user; `LOOKOUT_AUTH_MODE=none` has a workspace but no user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Actor {
    pub workspace: Option<WorkspaceId>,
    pub user: Option<Uuid>,
}

impl Actor {
    pub const INSTANCE: Self = Self {
        workspace: None,
        user: None,
    };
}

pub async fn record(
    db: impl PgExecutor<'_>,
    actor: Actor,
    action: &str,
    target_type: &str,
    target_id: Option<Uuid>,
    details: &Value,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO audit_entries (id, action, target_type, target_id, details, \
             workspace_id, actor_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(Uuid::new_v4())
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(details)
    .bind(actor.workspace)
    .bind(actor.user)
    .execute(db)
    .await?;
    Ok(())
}
