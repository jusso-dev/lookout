//! Tags (#207): a named, coloured label any number of watches can carry.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::cursor::{Page, TextCursor};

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

pub async fn list(
    pool: &PgPool,
    ws: WorkspaceId,
    cursor: Option<TextCursor>,
    limit: u32,
) -> sqlx::Result<Page<Tag, TextCursor>> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        tag: Tag,
        sort_name: String,
    }
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS}, lower(t.name) AS sort_name FROM tags t \
         WHERE t.workspace_id = $1 \
           AND ($2::text IS NULL OR (lower(t.name), t.id) > ($2, $3)) \
         ORDER BY lower(t.name) ASC, t.id ASC LIMIT $4"
    )))
    .bind(ws)
    .bind(cursor.as_ref().map(|c| c.text.as_str()))
    .bind(cursor.as_ref().map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(pool)
    .await?;
    let page = Page::from_rows(rows, limit, |r| TextCursor {
        text: r.sort_name.clone(),
        id: r.tag.id,
    });
    Ok(Page {
        items: page.items.into_iter().map(|r| r.tag).collect(),
        next_cursor: page.next_cursor,
    })
}

pub async fn get(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<Option<Tag>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM tags t WHERE t.id = $1 AND t.workspace_id = $2"
    )))
    .bind(id)
    .bind(ws)
    .fetch_optional(pool)
    .await
}

/// Create a tag, or `None` if one with the same name (any case) exists.
pub async fn create(
    pool: &PgPool,
    ws: WorkspaceId,
    name: &str,
    colour: &str,
) -> sqlx::Result<Option<Tag>> {
    sqlx::query_as(
        "INSERT INTO tags (id, name, colour, workspace_id) VALUES ($1, $2, $3, $4) \
         ON CONFLICT DO NOTHING \
         RETURNING id, name, colour, created_at, 0::bigint AS watch_count",
    )
    .bind(Uuid::new_v4())
    .bind(name)
    .bind(colour)
    .bind(ws)
    .fetch_optional(pool)
    .await
}

/// Rename or recolour. `Err(())` when the new name is taken.
pub async fn update(
    pool: &PgPool,
    ws: WorkspaceId,
    id: Uuid,
    name: Option<&str>,
    colour: Option<&str>,
) -> sqlx::Result<Result<Option<Tag>, ()>> {
    // The updated row comes back from the update itself, so a concurrent
    // rename or delete cannot change what this caller sees.
    let result = sqlx::query_as(
        "UPDATE tags t SET name = COALESCE($2, name), colour = COALESCE($3, colour) \
         WHERE id = $1 AND workspace_id = $4 RETURNING t.id, t.name, t.colour, t.created_at, \
             (SELECT count(*) FROM watch_tags wt WHERE wt.tag_id = t.id) AS watch_count",
    )
    .bind(id)
    .bind(name)
    .bind(colour)
    .bind(ws)
    .fetch_optional(pool)
    .await;
    match result {
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(Err(())),
        Err(e) => Err(e),
        Ok(tag) => Ok(Ok(tag)),
    }
}

/// Delete a tag; watches keep running and lose only the label.
pub async fn delete(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<bool> {
    let result = sqlx::query("DELETE FROM tags WHERE id = $1 AND workspace_id = $2")
        .bind(id)
        .bind(ws)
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
    ws: WorkspaceId,
    watch_id: Uuid,
    tag_ids: &[Uuid],
) -> sqlx::Result<Result<(), SetTagsError>> {
    let mut tx = pool.begin().await?;
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM watches WHERE id = $1 AND workspace_id = $2 FOR UPDATE)",
    )
    .bind(watch_id)
    .bind(ws)
    .fetch_one(&mut *tx)
    .await?;
    if !exists {
        return Ok(Err(SetTagsError::WatchNotFound));
    }
    // Lock the tags that exist so none is deleted before the assignment
    // commits; any missing one is reported as unknown.
    let found: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM tags WHERE id = ANY($1) AND workspace_id = $2 FOR KEY SHARE",
    )
    .bind(tag_ids)
    .bind(ws)
    .fetch_all(&mut *tx)
    .await?;
    let unknown: Vec<Uuid> = tag_ids
        .iter()
        .filter(|id| !found.contains(id))
        .copied()
        .collect();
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
pub async fn ensure(
    db: &mut sqlx::PgConnection,
    ws: WorkspaceId,
    names: &[String],
) -> sqlx::Result<Vec<Uuid>> {
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        sqlx::query(
            "INSERT INTO tags (id, name, colour, workspace_id) VALUES ($1, $2, $3, $4) \
             ON CONFLICT DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(name)
        .bind(PALETTE[0].1)
        .bind(ws)
        .execute(&mut *db)
        .await?;
        let id = sqlx::query_scalar(
            "SELECT id FROM tags WHERE workspace_id = $1 AND lower(name) = lower($2)",
        )
        .bind(ws)
        .bind(name)
        .fetch_one(&mut *db)
        .await?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}
