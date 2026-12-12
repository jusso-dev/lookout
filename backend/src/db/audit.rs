//! The audit trail for destructive and bulk operations (watch deletes,
//! imports, prunes). Entries record counts and ids, never page content.
//! Epic 6 adds the acting user and an API to read them.

use serde_json::Value;
use sqlx::PgExecutor;
use uuid::Uuid;

pub async fn record(
    db: impl PgExecutor<'_>,
    action: &str,
    target_type: &str,
    target_id: Option<Uuid>,
    details: &Value,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO audit_entries (id, action, target_type, target_id, details) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(details)
    .execute(db)
    .await?;
    Ok(())
}
