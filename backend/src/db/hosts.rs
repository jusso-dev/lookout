//! Per-origin politeness state shared by every worker: the next free request
//! slot and the cached robots.txt.

use std::time::Duration;

use sqlx::{FromRow, PgPool};

/// Reserve the next request slot for `origin`, `gap` after the previous
/// one, and return how long to wait for it. The row lock makes concurrent
/// reservations from any number of workers queue up one `gap` apart.
pub async fn reserve_slot(pool: &PgPool, origin: &str, gap: Duration) -> sqlx::Result<Duration> {
    let wait: f64 = sqlx::query_scalar(
        "INSERT INTO hosts AS h (origin, next_request_at) \
         VALUES ($1, now() + make_interval(secs => $2)) \
         ON CONFLICT (origin) DO UPDATE \
             SET next_request_at = GREATEST(h.next_request_at, now()) + make_interval(secs => $2) \
         RETURNING GREATEST(EXTRACT(EPOCH FROM \
             h.next_request_at - make_interval(secs => $2) - now()), 0)::float8",
    )
    .bind(origin)
    .bind(gap.as_secs_f64())
    .fetch_one(pool)
    .await?;
    Ok(Duration::from_secs_f64(wait))
}

#[derive(Debug, Clone, FromRow)]
pub struct Robots {
    /// `None` when the last fetch got no usable answer.
    pub robots_txt: Option<String>,
    pub robots_status: Option<i32>,
    /// Seconds since it was fetched (database time).
    pub age_secs: f64,
}

/// The cached robots.txt for `origin`, however old.
pub async fn cached_robots(pool: &PgPool, origin: &str) -> sqlx::Result<Option<Robots>> {
    sqlx::query_as(
        "SELECT robots_txt, robots_status, \
             EXTRACT(EPOCH FROM now() - robots_fetched_at)::float8 AS age_secs \
         FROM hosts WHERE origin = $1 AND robots_fetched_at IS NOT NULL",
    )
    .bind(origin)
    .fetch_optional(pool)
    .await
}

pub async fn store_robots(
    pool: &PgPool,
    origin: &str,
    status: Option<u16>,
    body: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO hosts (origin, robots_txt, robots_status, robots_fetched_at) \
         VALUES ($1, $2, $3, now()) \
         ON CONFLICT (origin) DO UPDATE SET robots_txt = $2, robots_status = $3, \
             robots_fetched_at = now()",
    )
    .bind(origin)
    .bind(body)
    .bind(status.map(i32::from))
    .execute(pool)
    .await?;
    Ok(())
}
