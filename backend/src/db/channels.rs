//! Alert channels and their watch mappings.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{Cursor, Page};
use crate::crypto::Keyring;

/// Columns returned to API clients. The secret is reduced to `secret_set`.
const COLUMNS: &str = "id, kind, name, config, min_severity, enabled, \
    secret_ciphertext IS NOT NULL AS secret_set, created_at, updated_at";

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Channel {
    pub id: Uuid,
    pub kind: String,
    pub name: String,
    pub config: Json<Value>,
    pub min_severity: String,
    pub enabled: bool,
    pub secret_set: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Validated fields for a new channel. The secret is already encrypted.
#[derive(Debug, Clone)]
pub struct NewChannel {
    pub id: Uuid,
    pub kind: String,
    pub name: String,
    pub config: Value,
    pub secret_ciphertext: Option<Vec<u8>>,
    pub min_severity: String,
    pub enabled: bool,
}

/// Validated partial update; `None` leaves a field as it is.
#[derive(Debug, Clone, Default)]
pub struct ChannelPatch {
    pub name: Option<String>,
    pub config: Option<Value>,
    pub secret_ciphertext: Option<Vec<u8>>,
    pub min_severity: Option<String>,
    pub enabled: Option<bool>,
}

pub async fn create(pool: &PgPool, ws: WorkspaceId, new: &NewChannel) -> sqlx::Result<Channel> {
    sqlx::query(
        "INSERT INTO alert_channels \
             (id, kind, name, config, secret_ciphertext, min_severity, enabled, workspace_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(new.id)
    .bind(&new.kind)
    .bind(&new.name)
    .bind(Json(&new.config))
    .bind(&new.secret_ciphertext)
    .bind(&new.min_severity)
    .bind(new.enabled)
    .bind(ws)
    .execute(pool)
    .await?;
    get(pool, ws, new.id).await?.ok_or(sqlx::Error::RowNotFound)
}

pub async fn get(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Channel>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM alert_channels WHERE id = $1 AND workspace_id = $2"
    )))
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await
}

/// Lock an alert channel row for an atomic ETag-checked update.
pub async fn lock(
    conn: &mut PgConnection,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Channel>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM alert_channels WHERE id = $1 AND workspace_id = $2 FOR UPDATE"
    )))
    .bind(id)
    .bind(ws)
    .fetch_optional(conn)
    .await
}

pub enum ChannelListPage {
    Cursor(Option<Cursor>),
    Offset(i64),
}

pub async fn list(
    pool: &PgPool,
    ws: WorkspaceId,
    page: ChannelListPage,
    limit: u32,
) -> sqlx::Result<(Page<Channel>, i64)> {
    let fetch_limit = i64::from(limit) + 1;
    let rows: Vec<Channel> = match page {
        ChannelListPage::Offset(offset) => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM alert_channels WHERE workspace_id = $3 \
             ORDER BY created_at DESC, id DESC LIMIT $1 OFFSET $2"
            )))
            .bind(fetch_limit)
            .bind(offset)
            .bind(ws)
            .fetch_all(pool)
            .await?
        }
        ChannelListPage::Cursor(cursor) => {
            sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM alert_channels \
             WHERE workspace_id = $1 \
               AND ($2::timestamptz IS NULL OR (created_at, id) < ($2, $3)) \
             ORDER BY created_at DESC, id DESC LIMIT $4"
            )))
            .bind(ws)
            .bind(cursor.map(|c| c.at))
            .bind(cursor.map(|c| c.id))
            .bind(fetch_limit)
            .fetch_all(pool)
            .await?
        }
    };
    let total = sqlx::query_scalar("SELECT count(*) FROM alert_channels WHERE workspace_id = $1")
        .bind(ws)
        .fetch_one(pool)
        .await?;
    let page = Page::from_rows(rows, limit, |c| Cursor {
        at: c.created_at,
        id: c.id,
    });
    Ok((page, total))
}

pub async fn update(
    pool: &PgPool,
    ws: WorkspaceId,
    id: Uuid,
    patch: &ChannelPatch,
) -> sqlx::Result<Option<Channel>> {
    let mut conn = pool.acquire().await?;
    update_on(&mut conn, ws, id, patch).await
}

pub async fn update_on(
    conn: &mut PgConnection,
    ws: WorkspaceId,
    id: Uuid,
    patch: &ChannelPatch,
) -> sqlx::Result<Option<Channel>> {
    let updated = sqlx::query(
        "UPDATE alert_channels SET \
             name = COALESCE($2, name), \
             config = COALESCE($3, config), \
             secret_ciphertext = COALESCE($4, secret_ciphertext), \
             min_severity = COALESCE($5, min_severity), \
             enabled = COALESCE($6, enabled), \
             updated_at = GREATEST(now(), updated_at + interval '1 microsecond') \
         WHERE id = $1 AND workspace_id = $7",
    )
    .bind(id)
    .bind(&patch.name)
    .bind(patch.config.as_ref().map(Json))
    .bind(&patch.secret_ciphertext)
    .bind(&patch.min_severity)
    .bind(patch.enabled)
    .bind(ws)
    .execute(&mut *conn)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(None);
    }
    get(&mut *conn, ws, id).await
}

/// Delete a channel. Its mappings and any unsent deliveries go with it.
pub async fn delete(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM alert_channels WHERE id = $1 AND workspace_id = $2")
        .bind(id)
        .bind(ws)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// What sending needs: the kind, the non-secret config and the sealed secret.
#[derive(Debug, Clone, FromRow)]
pub struct Target {
    pub id: Uuid,
    pub kind: String,
    pub config: Json<Value>,
    pub secret_ciphertext: Option<Vec<u8>>,
}

pub async fn target(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<Option<Target>> {
    sqlx::query_as(
        "SELECT id, kind, config, secret_ciphertext FROM alert_channels \
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(pool)
    .await
}

/// Channel ids mapped to a watch, or `None` if the watch does not exist.
pub async fn for_watch(
    pool: &PgPool,
    ws: WorkspaceId,
    watch_id: Uuid,
) -> sqlx::Result<Option<Vec<Uuid>>> {
    if !super::watches::exists(pool, ws, watch_id).await? {
        return Ok(None);
    }
    let ids = sqlx::query_scalar(
        "SELECT channel_id FROM watch_channels WHERE watch_id = $1 ORDER BY channel_id",
    )
    .bind(watch_id)
    .fetch_all(pool)
    .await?;
    Ok(Some(ids))
}

#[derive(Debug, PartialEq, Eq)]
pub enum SetMappingError {
    WatchNotFound,
    /// These ids are not channels in the workspace.
    UnknownChannels(Vec<Uuid>),
}

/// Replace the channels mapped to a watch, atomically.
pub async fn set_for_watch(
    pool: &PgPool,
    ws: WorkspaceId,
    watch_id: Uuid,
    channel_ids: &[Uuid],
) -> sqlx::Result<Result<Vec<Uuid>, SetMappingError>> {
    let mut tx = pool.begin().await?;
    // Lock the watch so concurrent replacements serialise.
    let exists =
        sqlx::query("SELECT 1 FROM watches WHERE id = $1 AND workspace_id = $2 FOR UPDATE")
            .bind(watch_id)
            .bind(ws)
            .fetch_optional(&mut *tx)
            .await?
            .is_some();
    if !exists {
        return Ok(Err(SetMappingError::WatchNotFound));
    }
    let unknown: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM unnest($1::uuid[]) AS u(id) \
         WHERE NOT EXISTS (SELECT 1 FROM alert_channels c \
             WHERE c.id = u.id AND c.workspace_id = $2) ORDER BY u.id",
    )
    .bind(channel_ids)
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    if !unknown.is_empty() {
        return Ok(Err(SetMappingError::UnknownChannels(unknown)));
    }
    sqlx::query("DELETE FROM watch_channels WHERE watch_id = $1")
        .bind(watch_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO watch_channels (watch_id, channel_id) \
         SELECT $1, u.id FROM unnest($2::uuid[]) AS u(id) ON CONFLICT DO NOTHING",
    )
    .bind(watch_id)
    .bind(channel_ids)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut ids = channel_ids.to_vec();
    ids.sort();
    ids.dedup();
    Ok(Ok(ids))
}

/// Re-encrypt every channel secret and watch request secret with the current key (after rotating
/// `LOOKOUT_SECRET_KEY`). Returns how many secrets were rewritten. Fails
/// without changing anything if any secret cannot be decrypted.
pub async fn reencrypt_secrets(pool: &PgPool, keys: &Keyring) -> Result<u64, ReencryptError> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT id, secret_ciphertext FROM alert_channels \
         WHERE secret_ciphertext IS NOT NULL FOR UPDATE",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (id, sealed) in &rows {
        let secret = keys
            .open(sealed, id.as_bytes())
            .map_err(|_| ReencryptError::Undecryptable(*id))?;
        sqlx::query("UPDATE alert_channels SET secret_ciphertext = $2 WHERE id = $1")
            .bind(id)
            .bind(keys.seal(secret.expose(), id.as_bytes()))
            .execute(&mut *tx)
            .await?;
    }
    // Watch request headers and bodies use the same keyring, bound to the
    // watch id, and rotate in the same transaction.
    let watches: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT id, request_secret FROM watches WHERE request_secret IS NOT NULL FOR UPDATE",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (id, sealed) in &watches {
        let secret = keys
            .open(sealed, id.as_bytes())
            .map_err(|_| ReencryptError::UndecryptableWatch(*id))?;
        sqlx::query("UPDATE watches SET request_secret = $2 WHERE id = $1")
            .bind(id)
            .bind(keys.seal(secret.expose(), id.as_bytes()))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok((rows.len() + watches.len()) as u64)
}

#[derive(Debug, thiserror::Error)]
pub enum ReencryptError {
    #[error(
        "the secret of channel {0} cannot be decrypted with LOOKOUT_SECRET_KEY or \
         LOOKOUT_SECRET_KEY_PREVIOUS; nothing was changed"
    )]
    Undecryptable(Uuid),
    #[error(
        "the request headers of watch {0} cannot be decrypted with LOOKOUT_SECRET_KEY or \
         LOOKOUT_SECRET_KEY_PREVIOUS; nothing was changed"
    )]
    UndecryptableWatch(Uuid),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}
