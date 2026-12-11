//! Postgres access. Runtime queries only (no compile-time `query!` macros),
//! so building never needs a database.

pub mod ai;
pub mod audit;
pub mod changes;
pub mod channels;
pub mod cursor;
pub mod deliveries;
pub mod hosts;
pub mod settings;
pub mod snapshots;
pub mod storage;
pub mod tags;
pub mod watches;

use std::time::Duration;

use sqlx::PgPool;
use sqlx::migrate::Migrator;
use sqlx::postgres::PgPoolOptions;

use crate::config::Secret;

pub static MIGRATOR: Migrator = sqlx::migrate!();

/// Connect a pool. Errors never include the URL, which holds the password.
pub async fn connect(url: &Secret, max_connections: u32) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(url.expose())
        .await
}

/// Apply pending migrations. Safe to run any number of times.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    MIGRATOR.run(pool).await
}

/// `SELECT 1` with a short timeout, for readiness checks.
pub async fn ping(pool: &PgPool) -> bool {
    let query = sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(pool);
    matches!(
        tokio::time::timeout(Duration::from_secs(2), query).await,
        Ok(Ok(1))
    )
}
