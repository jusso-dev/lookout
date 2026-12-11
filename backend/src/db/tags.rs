//! Tags (#207): a named, coloured label any number of watches can carry.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

/// Colours a tag may use. Each has at least 4.5:1 contrast with white text
/// (WCAG AA), so a filled chip with a white label is always readable.
pub const PALETTE: &[(&str, &str)] = &[
    ("slate", "#475569"),
    ("red", "#B91C1C"),
    ("orange", "#C2410C"),
    ("amber", "#A16207"),
    ("green", "#15803D"),
    ("teal", "#0F766E"),
    ("cyan", "#0E7490"),
    ("blue", "#1D4ED8"),
    ("violet", "#6D28D9"),
    ("pink", "#BE185D"),
];

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Tag {
    pub id: Uuid,
    pub name: String,
    pub colour: String,
    pub created_at: DateTime<Utc>,
    pub watch_count: i64,
}

const COLUMNS: &str = "t.id, t.name, t.colour, t.created_at, \
    (SELECT count(*) FROM watch_tags wt WHERE wt.tag_id = t.id) AS watch_count";

pub async fn list(pool: &PgPool) -> sqlx::Result<Vec<Tag>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM tags t ORDER BY lower(t.name)"
    )))
    .fetch_all(pool)
    .await
}

pub async fn get(pool: &PgPool, id: Uuid) -> sqlx::Result<Option<Tag>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM tags t WHERE t.id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// Create a tag, or `None` if one with the same name (any case) exists.
pub async fn create(pool: &PgPool, name: &str, colour: &str) -> sqlx::Result<Option<Tag>> {
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO tags (id, name, colour) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(name)
    .bind(colour)
    .execute(pool)
    .await?;
    if inserted.rows_affected() == 0 {
        return Ok(None);
    }
    get(pool, id).await
}

/// Rename or recolour. `Err(())` when the new name is taken.
pub async fn update(
    pool: &PgPool,
    id: Uuid,
    name: Option<&str>,
    colour: Option<&str>,
) -> sqlx::Result<Result<Option<Tag>, ()>> {
    let result = sqlx::query(
        "UPDATE tags SET name = COALESCE($2, name), colour = COALESCE($3, colour) WHERE id = $1",
    )
    .bind(id)
    .bind(name)
    .bind(colour)
    .execute(pool)
    .await;
    match result {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(Err(())),
        Err(e) => Err(e),
        Ok(r) if r.rows_affected() == 0 => Ok(Ok(None)),
        Ok(_) => get(pool, id).await.map(Ok),
    }
}

/// Delete a tag; watches keep running and lose only the label.
pub async fn delete(pool: &PgPool, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Why a tag assignment failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetTagsError {
    WatchNotFound,
    UnknownTags(Vec<Uuid>),
}

/// Replace a watch's tags.
pub async fn set_for_watch(
    pool: &PgPool,
    watch_id: Uuid,
    tag_ids: &[Uuid],
) -> sqlx::Result<Result<(), SetTagsError>> {
    let mut tx = pool.begin().await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM watches WHERE id = $1 FOR UPDATE)")
            .bind(watch_id)
            .fetch_one(&mut *tx)
            .await?;
    if !exists {
        return Ok(Err(SetTagsError::WatchNotFound));
    }
    let unknown: Vec<Uuid> = sqlx::query_scalar(
        "SELECT u.id FROM unnest($1::uuid[]) AS u(id) \
         WHERE NOT EXISTS (SELECT 1 FROM tags t WHERE t.id = u.id)",
    )
    .bind(tag_ids)
    .fetch_all(&mut *tx)
    .await?;
    if !unknown.is_empty() {
        return Ok(Err(SetTagsError::UnknownTags(unknown)));
    }
    sqlx::query("DELETE FROM watch_tags WHERE watch_id = $1")
        .bind(watch_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO watch_tags (watch_id, tag_id) \
         SELECT $1, id FROM unnest($2::uuid[]) AS id ON CONFLICT DO NOTHING",
    )
    .bind(watch_id)
    .bind(tag_ids)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// Find tags by name (case-insensitive), creating missing ones with the
/// first palette colour. Used by imports.
pub async fn ensure(db: &mut sqlx::PgConnection, names: &[String]) -> sqlx::Result<Vec<Uuid>> {
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        sqlx::query(
            "INSERT INTO tags (id, name, colour) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(name)
        .bind(PALETTE[0].1)
        .execute(&mut *db)
        .await?;
        let id = sqlx::query_scalar("SELECT id FROM tags WHERE lower(name) = lower($1)")
            .bind(name)
            .fetch_one(&mut *db)
            .await?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}
