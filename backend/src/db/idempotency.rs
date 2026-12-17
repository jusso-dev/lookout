//! Idempotency key storage for create endpoints (#124).
//!
//! Keys are scoped per caller (`scope_key`: API token id, browser session id,
//! or open-auth workspace) and expire after 24 hours. Only the SHA-256 hash of
//! the request and the non-secret response payload are stored.

use std::collections::BTreeMap;

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::WorkspaceId;

#[derive(Debug, Clone)]
pub struct StoredResponse {
    pub status_code: u16,
    pub headers: BTreeMap<String, String>,
    pub response: Value,
}

#[derive(Debug, Clone)]
pub enum ClaimOutcome {
    /// This caller claimed the key and should execute the handler.
    Acquired,
    /// A previous matching request succeeded; replay its stored response.
    Replayed(StoredResponse),
    /// The same key was already used with a different request payload or path.
    Conflict,
    /// Another request with the same key and payload is still running.
    InProgress,
}

#[derive(FromRow)]
struct Row {
    request_hash: Vec<u8>,
    status_code: Option<i32>,
    headers: Json<BTreeMap<String, String>>,
    response: Option<Json<Value>>,
}

/// Atomically claim `(scope_key, key)` or return an existing non-expired entry.
pub async fn claim(
    pool: &PgPool,
    scope_key: &str,
    key: &str,
    token_id: Option<Uuid>,
    workspace_id: WorkspaceId,
    request_hash: &[u8],
) -> sqlx::Result<ClaimOutcome> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM idempotency_keys \
         WHERE scope_key = $1 AND key = $2 AND expires_at <= now()",
    )
    .bind(scope_key)
    .bind(key)
    .execute(&mut *tx)
    .await?;

    let inserted = sqlx::query(
        "INSERT INTO idempotency_keys \
             (scope_key, key, token_id, workspace_id, request_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, now() + interval '24 hours') \
         ON CONFLICT (scope_key, key) DO NOTHING",
    )
    .bind(scope_key)
    .bind(key)
    .bind(token_id)
    .bind(workspace_id)
    .bind(request_hash)
    .execute(&mut *tx)
    .await?;

    if inserted.rows_affected() == 1 {
        tx.commit().await?;
        return Ok(ClaimOutcome::Acquired);
    }

    let existing: Option<Row> = sqlx::query_as(
        "SELECT request_hash, status_code, headers, response \
         FROM idempotency_keys \
         WHERE scope_key = $1 AND key = $2 AND expires_at > now()",
    )
    .bind(scope_key)
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;

    let Some(row) = existing else {
        return Ok(ClaimOutcome::InProgress);
    };
    if row.request_hash != request_hash {
        return Ok(ClaimOutcome::Conflict);
    }
    match (row.status_code, row.response) {
        (Some(status), Some(Json(response))) => {
            let status_code = u16::try_from(status).unwrap_or(200);
            Ok(ClaimOutcome::Replayed(StoredResponse {
                status_code,
                headers: row.headers.0,
                response,
            }))
        }
        _ => Ok(ClaimOutcome::InProgress),
    }
}

/// Record the successful response for a claimed idempotency key.
pub async fn complete(
    pool: &PgPool,
    scope_key: &str,
    key: &str,
    status_code: u16,
    headers: &BTreeMap<String, String>,
    response: &Value,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE idempotency_keys \
         SET status_code = $3, headers = $4, response = $5 \
         WHERE scope_key = $1 AND key = $2",
    )
    .bind(scope_key)
    .bind(key)
    .bind(i32::from(status_code))
    .bind(Json(headers))
    .bind(Json(response))
    .execute(pool)
    .await?;
    Ok(())
}

/// Remove an unfinished claim (for example when validation or execution fails).
pub async fn release(pool: &PgPool, scope_key: &str, key: &str) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM idempotency_keys \
         WHERE scope_key = $1 AND key = $2 AND status_code IS NULL",
    )
    .bind(scope_key)
    .bind(key)
    .execute(pool)
    .await?;
    Ok(())
}

/// Delete expired idempotency keys. Called by the background pruner.
pub async fn prune_expired(pool: &PgPool) -> sqlx::Result<u64> {
    let result = sqlx::query("DELETE FROM idempotency_keys WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}
