//! Storage usage (#169). Sizes come from the generated `size_bytes` columns
//! on snapshots and changes, summed through covering indexes, so no body
//! is read.

use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, FromRow)]
pub struct Usage {
    pub snapshots: i64,
    pub snapshot_bytes: i64,
    pub changes: i64,
    pub change_bytes: i64,
    pub deliveries: i64,
    /// `snapshot_bytes + change_bytes`.
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct WatchUsage {
    pub watch_id: Uuid,
    pub name: String,
    pub url: String,
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub usage: Usage,
}

const PER_WATCH: &str = "\
    (SELECT count(*) FROM snapshots s WHERE s.watch_id = w.id) AS snapshots, \
    (SELECT COALESCE(sum(s.size_bytes), 0)::bigint FROM snapshots s WHERE s.watch_id = w.id) \
        AS snapshot_bytes, \
    (SELECT count(*) FROM changes c WHERE c.watch_id = w.id) AS changes, \
    (SELECT COALESCE(sum(c.size_bytes), 0)::bigint FROM changes c WHERE c.watch_id = w.id) \
        AS change_bytes, \
    (SELECT count(*) FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
        WHERE c.watch_id = w.id) AS deliveries";

pub async fn for_watch(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<WatchUsage>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT *, snapshot_bytes + change_bytes AS total_bytes FROM ( \
             SELECT w.id AS watch_id, w.name, w.url, {PER_WATCH} FROM watches w WHERE w.id = $1) u"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// The watches using the most space.
pub async fn top(pool: &PgPool, limit: i64) -> sqlx::Result<Vec<WatchUsage>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT *, snapshot_bytes + change_bytes AS total_bytes FROM ( \
             SELECT w.id AS watch_id, w.name, w.url, {PER_WATCH} FROM watches w) u \
         ORDER BY total_bytes DESC, watch_id LIMIT $1"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub async fn total(pool: &PgPool) -> sqlx::Result<Usage> {
    sqlx::query_as(
        "SELECT *, snapshot_bytes + change_bytes AS total_bytes FROM (SELECT \
             (SELECT count(*) FROM snapshots) AS snapshots, \
             (SELECT COALESCE(sum(size_bytes), 0)::bigint FROM snapshots) AS snapshot_bytes, \
             (SELECT count(*) FROM changes) AS changes, \
             (SELECT COALESCE(sum(size_bytes), 0)::bigint FROM changes) AS change_bytes, \
             (SELECT count(*) FROM alert_deliveries) AS deliveries) u",
    )
    .fetch_one(pool)
    .await
}

/// Size of the whole database on disk, including indexes and other tables.
pub async fn database_bytes(pool: &PgPool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(pool)
        .await
}
