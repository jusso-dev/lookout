//! Watch rows: CRUD and the worker's claim/finish queries.

use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection, PgExecutor, PgPool};
use uuid::Uuid;

use super::WorkspaceId;
use super::audit::Actor;
use super::cursor::{SortOrder, WatchCursor, WatchSort};
use crate::request::RequestOptions;
use crate::schedule::ScheduleSpec;
use crate::signals::Overrides;
use crate::trigger::TriggerRules;

/// Every column a user configures, in [`WatchConfig`] field order.
macro_rules! config_columns {
    () => {
        "w.name, w.url, w.interval_secs, w.enabled, \
    w.include_selectors, w.exclude_selectors, w.ignore_selectors, w.severity_overrides, \
    w.script_allowlist, w.ignore_robots, w.alert_min_severity, w.ai_enabled, w.extract_mode, w.json_path, w.ignore_text, w.ignore_regex, w.ignore_whitespace, \
    w.ignore_case, w.trigger_rules, w.request, w.request_secret, w.schedule, \
    w.retention_days, w.retention_snapshots, \
    w.render_mode, w.viewport_width, w.viewport_height, w.wait_until, \
    w.visual_threshold_pct, w.mask_selectors"
    };
}

/// Columns returned to API clients (never `lease_until`, `lease_token` or `workspace_id`).
macro_rules! columns {
    () => {
        concat!(
            "w.id, ",
            config_columns!(),
            ", w.baseline_snapshot_id, w.last_checked_at, w.next_check_at, w.last_changed_at, \
    w.consecutive_failures, w.last_error, w.last_render_fallback_reason, w.created_at, w.updated_at, w.include_empty_checks, \
    w.include_empty_checks >= 3 AS selector_warning, \
    (SELECT count(*) FROM changes c WHERE c.watch_id = w.id AND c.reviewed_at IS NULL) \
        AS unreviewed_count, \
    COALESCE((SELECT jsonb_agg(jsonb_build_object('id', t.id, 'name', t.name, 'colour', t.colour) \
                ORDER BY lower(t.name)) \
              FROM watch_tags wt JOIN tags t ON t.id = wt.tag_id WHERE wt.watch_id = w.id), \
             '[]') AS tags"
        )
    };
}

/// Everything a user sets on a watch. `request_secret` (sealed header values
/// and body) is never serialised.
#[derive(Debug, Clone, Serialize, FromRow)]
pub struct WatchConfig {
    pub name: String,
    pub url: String,
    pub interval_secs: i32,
    pub enabled: bool,
    pub include_selectors: Vec<String>,
    pub exclude_selectors: Vec<String>,
    pub ignore_selectors: Vec<String>,
    pub severity_overrides: Json<Overrides>,
    pub script_allowlist: Vec<String>,
    pub ignore_robots: bool,
    /// Overrides each mapped channel's `min_severity` when set.
    pub alert_min_severity: Option<String>,
    pub ai_enabled: bool,
    pub extract_mode: String,
    pub json_path: Option<String>,
    pub ignore_text: Vec<String>,
    pub ignore_regex: Vec<String>,
    pub ignore_whitespace: bool,
    pub ignore_case: bool,
    pub trigger_rules: Json<TriggerRules>,
    pub request: Json<RequestOptions>,
    #[serde(skip)]
    pub request_secret: Option<Vec<u8>>,
    pub schedule: Json<ScheduleSpec>,
    pub retention_days: Option<i32>,
    pub retention_snapshots: Option<i32>,
    /// Visual comparison settings (Epic 8).
    pub render_mode: String,
    pub viewport_width: i32,
    pub viewport_height: i32,
    pub wait_until: String,
    pub visual_threshold_pct: f32,
    pub mask_selectors: Vec<String>,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            url: String::new(),
            interval_secs: 3600,
            enabled: true,
            include_selectors: Vec::new(),
            exclude_selectors: Vec::new(),
            ignore_selectors: Vec::new(),
            severity_overrides: Json::default(),
            script_allowlist: Vec::new(),
            ignore_robots: false,
            alert_min_severity: None,
            ai_enabled: false,
            extract_mode: "html".into(),
            json_path: None,
            ignore_text: Vec::new(),
            ignore_regex: Vec::new(),
            ignore_whitespace: false,
            ignore_case: false,
            trigger_rules: Json::default(),
            request: Json::default(),
            request_secret: None,
            schedule: Json::default(),
            retention_days: None,
            retention_snapshots: None,
            render_mode: "http".into(),
            viewport_width: crate::visual::DEFAULT_VIEWPORT_WIDTH,
            viewport_height: crate::visual::DEFAULT_VIEWPORT_HEIGHT,
            wait_until: "networkidle".into(),
            visual_threshold_pct: crate::visual::DEFAULT_VISUAL_THRESHOLD_PCT,
            mask_selectors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagRef {
    pub id: Uuid,
    pub name: String,
    pub colour: String,
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct Watch {
    pub id: Uuid,
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub config: WatchConfig,
    /// Trusted snapshot every change is also compared against.
    pub baseline_snapshot_id: Option<Uuid>,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub next_check_at: DateTime<Utc>,
    pub last_changed_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
    pub last_error: Option<String>,
    /// Reason the most recent browser-mode check degraded to plain HTTP fetch (#102).
    pub last_render_fallback_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Checks in a row where the include selectors matched nothing.
    pub include_empty_checks: i32,
    /// `include_empty_checks` reached three: the selectors probably broke.
    pub selector_warning: bool,
    pub unreviewed_count: i64,
    pub tags: Json<Vec<TagRef>>,
}

/// Write every configurable column of a new watch.
pub async fn create(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
    c: &WatchConfig,
    next_check_at: DateTime<Utc>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO watches (id, name, url, interval_secs, enabled, \
             include_selectors, exclude_selectors, ignore_selectors, severity_overrides, \
             extract_mode, json_path, ignore_text, ignore_regex, ignore_whitespace, ignore_case, \
             trigger_rules, request, request_secret, schedule, retention_days, \
             retention_snapshots, next_check_at, script_allowlist, ignore_robots, \
             alert_min_severity, ai_enabled, workspace_id, \
             render_mode, viewport_width, viewport_height, wait_until, \
             visual_threshold_pct, mask_selectors) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
             $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30, $31, $32, $33)",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.url)
    .bind(c.interval_secs)
    .bind(c.enabled)
    .bind(&c.include_selectors)
    .bind(&c.exclude_selectors)
    .bind(&c.ignore_selectors)
    .bind(&c.severity_overrides)
    .bind(&c.extract_mode)
    .bind(&c.json_path)
    .bind(&c.ignore_text)
    .bind(&c.ignore_regex)
    .bind(c.ignore_whitespace)
    .bind(c.ignore_case)
    .bind(&c.trigger_rules)
    .bind(&c.request)
    .bind(&c.request_secret)
    .bind(&c.schedule)
    .bind(c.retention_days)
    .bind(c.retention_snapshots)
    .bind(next_check_at)
    .bind(&c.script_allowlist)
    .bind(c.ignore_robots)
    .bind(&c.alert_min_severity)
    .bind(c.ai_enabled)
    .bind(ws)
    .bind(&c.render_mode)
    .bind(c.viewport_width)
    .bind(c.viewport_height)
    .bind(&c.wait_until)
    .bind(c.visual_threshold_pct)
    .bind(&c.mask_selectors)
    .execute(db)
    .await?;
    Ok(())
}

/// Insert many new watches in batched multi-row statements (at most 500 rows
/// per query to stay well under PostgreSQL's 65,535 bind-parameter limit).
pub async fn create_batch(
    conn: &mut PgConnection,
    ws: WorkspaceId,
    rows: &[(Uuid, WatchConfig, DateTime<Utc>)],
) -> sqlx::Result<()> {
    const CHUNK_SIZE: usize = 500;
    for chunk in rows.chunks(CHUNK_SIZE) {
        let mut qb = sqlx::QueryBuilder::<sqlx::Postgres>::new(
            "INSERT INTO watches (id, name, url, interval_secs, enabled, \
                 include_selectors, exclude_selectors, ignore_selectors, severity_overrides, \
                 extract_mode, json_path, ignore_text, ignore_regex, ignore_whitespace, \
                 ignore_case, trigger_rules, request, request_secret, schedule, retention_days, \
                 retention_snapshots, next_check_at, script_allowlist, ignore_robots, \
                 alert_min_severity, ai_enabled, workspace_id, \
                 render_mode, viewport_width, viewport_height, wait_until, \
                 visual_threshold_pct, mask_selectors) ",
        );
        qb.push_values(chunk, |mut b, (id, c, next_check_at)| {
            b.push_bind(*id)
                .push_bind(&c.name)
                .push_bind(&c.url)
                .push_bind(c.interval_secs)
                .push_bind(c.enabled)
                .push_bind(&c.include_selectors)
                .push_bind(&c.exclude_selectors)
                .push_bind(&c.ignore_selectors)
                .push_bind(&c.severity_overrides)
                .push_bind(&c.extract_mode)
                .push_bind(&c.json_path)
                .push_bind(&c.ignore_text)
                .push_bind(&c.ignore_regex)
                .push_bind(c.ignore_whitespace)
                .push_bind(c.ignore_case)
                .push_bind(&c.trigger_rules)
                .push_bind(&c.request)
                .push_bind(&c.request_secret)
                .push_bind(&c.schedule)
                .push_bind(c.retention_days)
                .push_bind(c.retention_snapshots)
                .push_bind(*next_check_at)
                .push_bind(&c.script_allowlist)
                .push_bind(c.ignore_robots)
                .push_bind(&c.alert_min_severity)
                .push_bind(c.ai_enabled)
                .push_bind(ws)
                .push_bind(&c.render_mode)
                .push_bind(c.viewport_width)
                .push_bind(c.viewport_height)
                .push_bind(&c.wait_until)
                .push_bind(c.visual_threshold_pct)
                .push_bind(&c.mask_selectors);
        });
        qb.build().execute(&mut *conn).await?;
    }
    Ok(())
}

pub async fn get(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Watch>> {
    sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM watches w WHERE w.id = $1 AND w.workspace_id = $2"
    ))
    .bind(id)
    .bind(ws)
    .fetch_optional(db)
    .await
}

/// List filters for `GET /api/v1/watches`.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    /// Only watches with this tag.
    pub tag_id: Option<Uuid>,
    pub enabled: Option<bool>,
    /// Case-insensitive substring match against `name` or `url`.
    pub query: Option<String>,
    pub selector_warning: Option<bool>,
}

/// Pagination mode for `GET /api/v1/watches`.
#[derive(Debug, Clone)]
pub enum ListPage {
    Cursor(Option<WatchCursor>),
    Offset(i64),
}

/// One page of watches plus the filtered total and optional next cursor.
#[derive(Debug)]
pub struct WatchPage {
    pub items: Vec<Watch>,
    pub total: i64,
    pub next_cursor: Option<WatchCursor>,
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('%');
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

pub async fn list(
    pool: &PgPool,
    ws: WorkspaceId,
    filter: ListFilter,
    sort: WatchSort,
    order: SortOrder,
    page: ListPage,
    limit: u32,
) -> sqlx::Result<WatchPage> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        watch: Watch,
        sort_name: String,
        total: i64,
    }

    // $1 workspace, $2 tag, $3 enabled, $4 ilike pattern, $5 selector_warning.
    const WHERE: &str = " WHERE w.workspace_id = $1 \
        AND ($2::uuid IS NULL OR EXISTS \
            (SELECT 1 FROM watch_tags wt WHERE wt.watch_id = w.id AND wt.tag_id = $2)) \
        AND ($3::bool IS NULL OR w.enabled = $3) \
        AND ($4::text IS NULL OR w.name ILIKE $4 ESCAPE '\\' OR w.url ILIKE $4 ESCAPE '\\') \
        AND ($5::bool IS NULL OR (w.include_empty_checks >= 3) = $5)";

    let pattern = filter
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(escape_like);
    let fetch_limit = i64::from(limit) + 1;

    let order_clause = match (sort, order) {
        (WatchSort::CreatedAt, SortOrder::Desc) => "ORDER BY w.created_at DESC, w.id DESC",
        (WatchSort::CreatedAt, SortOrder::Asc) => "ORDER BY w.created_at ASC, w.id ASC",
        (WatchSort::Name, SortOrder::Desc) => "ORDER BY lower(w.name) DESC, w.id DESC",
        (WatchSort::Name, SortOrder::Asc) => "ORDER BY lower(w.name) ASC, w.id ASC",
        (WatchSort::LastCheckedAt, SortOrder::Desc) => {
            "ORDER BY w.last_checked_at DESC NULLS LAST, w.id DESC"
        }
        (WatchSort::LastCheckedAt, SortOrder::Asc) => {
            "ORDER BY w.last_checked_at ASC NULLS LAST, w.id ASC"
        }
        (WatchSort::NextCheckAt, SortOrder::Desc) => "ORDER BY w.next_check_at DESC, w.id DESC",
        (WatchSort::NextCheckAt, SortOrder::Asc) => "ORDER BY w.next_check_at ASC, w.id ASC",
    };

    let mut rows: Vec<Row> = match page {
        ListPage::Offset(offset) => {
            let sql = format!(
                concat!(
                    "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                     SELECT ",
                    columns!(),
                    ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                     FROM watches w{where} {order} LIMIT $6 OFFSET $7"
                ),
                where = WHERE,
                order = order_clause,
            );
            sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .bind(ws)
                .bind(filter.tag_id)
                .bind(filter.enabled)
                .bind(&pattern)
                .bind(filter.selector_warning)
                .bind(fetch_limit)
                .bind(offset)
                .fetch_all(pool)
                .await?
        }
        ListPage::Cursor(cursor) => match (sort, order) {
            (WatchSort::CreatedAt, SortOrder::Desc) => {
                let (at, id) = match cursor {
                    Some(WatchCursor::CreatedAt { at, id, .. }) => (Some(at), Some(id)),
                    _ => (None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND ($6::timestamptz IS NULL OR (w.created_at, w.id) < ($6, $7)) \
                         {order} LIMIT $8"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(at)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::CreatedAt, SortOrder::Asc) => {
                let (at, id) = match cursor {
                    Some(WatchCursor::CreatedAt { at, id, .. }) => (Some(at), Some(id)),
                    _ => (None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND ($6::timestamptz IS NULL OR (w.created_at, w.id) > ($6, $7)) \
                         {order} LIMIT $8"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(at)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::NextCheckAt, SortOrder::Desc) => {
                let (at, id) = match cursor {
                    Some(WatchCursor::NextCheckAt { at, id, .. }) => (Some(at), Some(id)),
                    _ => (None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND ($6::timestamptz IS NULL OR (w.next_check_at, w.id) < ($6, $7)) \
                         {order} LIMIT $8"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(at)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::NextCheckAt, SortOrder::Asc) => {
                let (at, id) = match cursor {
                    Some(WatchCursor::NextCheckAt { at, id, .. }) => (Some(at), Some(id)),
                    _ => (None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND ($6::timestamptz IS NULL OR (w.next_check_at, w.id) > ($6, $7)) \
                         {order} LIMIT $8"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(at)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::Name, SortOrder::Desc) => {
                let (name, id) = match cursor {
                    Some(WatchCursor::Name { name, id, .. }) => (Some(name), Some(id)),
                    _ => (None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND ($6::text IS NULL OR (lower(w.name), w.id) < ($6, $7)) \
                         {order} LIMIT $8"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(name)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::Name, SortOrder::Asc) => {
                let (name, id) = match cursor {
                    Some(WatchCursor::Name { name, id, .. }) => (Some(name), Some(id)),
                    _ => (None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND ($6::text IS NULL OR (lower(w.name), w.id) > ($6, $7)) \
                         {order} LIMIT $8"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(name)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::LastCheckedAt, SortOrder::Desc) => {
                let (has_cursor, at, id) = match cursor {
                    Some(WatchCursor::LastCheckedAt { at, id, .. }) => (true, at, Some(id)),
                    _ => (false, None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND (NOT $6 \
                                OR ($7::timestamptz IS NOT NULL AND (w.last_checked_at IS NULL \
                                    OR w.last_checked_at < $7 \
                                    OR (w.last_checked_at = $7 AND w.id < $8))) \
                                OR ($7::timestamptz IS NULL AND w.last_checked_at IS NULL AND w.id < $8)) \
                         {order} LIMIT $9"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(has_cursor)
                    .bind(at)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
            (WatchSort::LastCheckedAt, SortOrder::Asc) => {
                let (has_cursor, at, id) = match cursor {
                    Some(WatchCursor::LastCheckedAt { at, id, .. }) => (true, at, Some(id)),
                    _ => (false, None, None),
                };
                let sql = format!(
                    concat!(
                        "WITH total AS (SELECT count(*) AS n FROM watches w{where}) \
                         SELECT ",
                        columns!(),
                        ", lower(w.name) AS sort_name, (SELECT n FROM total) AS total \
                         FROM watches w{where} \
                           AND (NOT $6 \
                                OR ($7::timestamptz IS NOT NULL AND (w.last_checked_at IS NULL \
                                    OR w.last_checked_at > $7 \
                                    OR (w.last_checked_at = $7 AND w.id > $8))) \
                                OR ($7::timestamptz IS NULL AND w.last_checked_at IS NULL AND w.id > $8)) \
                         {order} LIMIT $9"
                    ),
                    where = WHERE,
                    order = order_clause,
                );
                sqlx::query_as(sqlx::AssertSqlSafe(sql))
                    .bind(ws)
                    .bind(filter.tag_id)
                    .bind(filter.enabled)
                    .bind(&pattern)
                    .bind(filter.selector_warning)
                    .bind(has_cursor)
                    .bind(at)
                    .bind(id)
                    .bind(fetch_limit)
                    .fetch_all(pool)
                    .await?
            }
        },
    };

    let total = match rows.first() {
        Some(row) => row.total,
        None => {
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT count(*) FROM watches w{WHERE}"
            )))
            .bind(ws)
            .bind(filter.tag_id)
            .bind(filter.enabled)
            .bind(&pattern)
            .bind(filter.selector_warning)
            .fetch_one(pool)
            .await?
        }
    };

    let has_more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next_cursor = if has_more {
        rows.last().map(|r| match sort {
            WatchSort::CreatedAt => WatchCursor::CreatedAt {
                order,
                at: r.watch.created_at,
                id: r.watch.id,
            },
            WatchSort::Name => WatchCursor::Name {
                order,
                name: r.sort_name.clone(),
                id: r.watch.id,
            },
            WatchSort::LastCheckedAt => WatchCursor::LastCheckedAt {
                order,
                at: r.watch.last_checked_at,
                id: r.watch.id,
            },
            WatchSort::NextCheckAt => WatchCursor::NextCheckAt {
                order,
                at: r.watch.next_check_at,
                id: r.watch.id,
            },
        })
    } else {
        None
    };

    Ok(WatchPage {
        items: rows.into_iter().map(|r| r.watch).collect(),
        total,
        next_cursor,
    })
}

/// The stored configuration plus scheduling state, locked for an update.
#[derive(Debug, Clone, FromRow)]
pub struct Locked {
    #[sqlx(flatten)]
    pub config: WatchConfig,
    pub last_checked_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

pub async fn lock_config(
    conn: &mut PgConnection,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Locked>> {
    sqlx::query_as(concat!(
        "SELECT ",
        config_columns!(),
        ", w.last_checked_at, w.updated_at FROM watches w WHERE w.id = $1 AND w.workspace_id = $2 FOR UPDATE"
    ))
    .bind(id)
    .bind(ws)
    .fetch_optional(conn)
    .await
}

/// Write every configurable column. `next_check_at` reschedules when set.
pub async fn write_config(
    db: impl PgExecutor<'_>,
    ws: WorkspaceId,
    id: Uuid,
    c: &WatchConfig,
    next_check_at: Option<DateTime<Utc>>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE watches SET name = $2, url = $3, interval_secs = $4, enabled = $5, \
             include_selectors = $6, exclude_selectors = $7, ignore_selectors = $8, \
             severity_overrides = $9, extract_mode = $10, json_path = $11, ignore_text = $12, \
             ignore_regex = $13, ignore_whitespace = $14, ignore_case = $15, \
             trigger_rules = $16, request = $17, request_secret = $18, schedule = $19, \
             retention_days = $20, retention_snapshots = $21, \
             next_check_at = COALESCE($22, next_check_at), \
             script_allowlist = $23, ignore_robots = $24, alert_min_severity = $25, \
             ai_enabled = $26, \
             render_mode = $28, viewport_width = $29, viewport_height = $30, \
             wait_until = $31, visual_threshold_pct = $32, mask_selectors = $33, \
             last_render_fallback_reason = CASE WHEN $28 = 'http' THEN NULL ELSE last_render_fallback_reason END, \
             include_empty_checks = CASE WHEN include_selectors = $6 \
                 THEN include_empty_checks ELSE 0 END, \
             updated_at = GREATEST(now(), updated_at + interval '1 microsecond') \
         WHERE id = $1 AND workspace_id = $27",
    )
    .bind(id)
    .bind(&c.name)
    .bind(&c.url)
    .bind(c.interval_secs)
    .bind(c.enabled)
    .bind(&c.include_selectors)
    .bind(&c.exclude_selectors)
    .bind(&c.ignore_selectors)
    .bind(&c.severity_overrides)
    .bind(&c.extract_mode)
    .bind(&c.json_path)
    .bind(&c.ignore_text)
    .bind(&c.ignore_regex)
    .bind(c.ignore_whitespace)
    .bind(c.ignore_case)
    .bind(&c.trigger_rules)
    .bind(&c.request)
    .bind(&c.request_secret)
    .bind(&c.schedule)
    .bind(c.retention_days)
    .bind(c.retention_snapshots)
    .bind(next_check_at)
    .bind(&c.script_allowlist)
    .bind(c.ignore_robots)
    .bind(&c.alert_min_severity)
    .bind(c.ai_enabled)
    .bind(ws)
    .bind(&c.render_mode)
    .bind(c.viewport_width)
    .bind(c.viewport_height)
    .bind(&c.wait_until)
    .bind(c.visual_threshold_pct)
    .bind(&c.mask_selectors)
    .execute(db)
    .await?;
    Ok(())
}

/// Whether the watch exists in the workspace.
pub async fn exists(db: impl PgExecutor<'_>, ws: WorkspaceId, id: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM watches WHERE id = $1 AND workspace_id = $2)")
        .bind(id)
        .bind(ws)
        .fetch_one(db)
        .await
}

/// Set the trusted baseline to one of the watch's successful snapshots.
/// `Ok(None)` if the watch does not exist; `Err(())` if the snapshot is not
/// a successful snapshot of this watch.
pub async fn set_baseline(
    pool: &PgPool,
    ws: WorkspaceId,
    id: Uuid,
    snapshot_id: Uuid,
) -> sqlx::Result<Option<Result<Watch, ()>>> {
    let mut tx = pool.begin().await?;
    if get(&mut *tx, ws, id).await?.is_none() {
        return Ok(None);
    }
    let updated = sqlx::query(
        "UPDATE watches SET baseline_snapshot_id = $2, \
             updated_at = GREATEST(now(), updated_at + interval '1 microsecond') \
         WHERE id = $1 AND EXISTS (SELECT 1 FROM snapshots s \
             WHERE s.id = $2 AND s.watch_id = $1 AND s.error IS NULL)",
    )
    .bind(id)
    .bind(snapshot_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(Some(Err(())));
    }
    let watch = get(&mut *tx, ws, id)
        .await?
        .ok_or(sqlx::Error::RowNotFound)?;
    tx.commit().await?;
    Ok(Some(Ok(watch)))
}

/// Clear the trusted baseline. `None` if the watch does not exist.
pub async fn clear_baseline(
    pool: &PgPool,
    ws: WorkspaceId,
    id: Uuid,
) -> sqlx::Result<Option<Watch>> {
    let updated = sqlx::query(
        "UPDATE watches SET baseline_snapshot_id = NULL, \
             updated_at = GREATEST(now(), updated_at + interval '1 microsecond') \
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(id)
    .bind(ws)
    .execute(pool)
    .await?;
    if updated.rows_affected() == 0 {
        return Ok(None);
    }
    get(pool, ws, id).await
}

/// A watch as exported: its configuration plus tag and channel names.
#[derive(Debug, Clone, FromRow)]
pub struct ExportRow {
    pub id: Uuid,
    #[sqlx(flatten)]
    pub config: WatchConfig,
    pub tag_names: Vec<String>,
    pub channel_names: Vec<String>,
}

/// One page of watches in id order, after `after`.
pub async fn export_page(
    pool: &PgPool,
    ws: WorkspaceId,
    after: Option<Uuid>,
    limit: i64,
) -> sqlx::Result<Vec<ExportRow>> {
    sqlx::query_as(concat!(
        "SELECT w.id, ",
        config_columns!(),
        ", ARRAY(SELECT t.name FROM watch_tags wt JOIN tags t ON t.id = wt.tag_id               WHERE wt.watch_id = w.id ORDER BY lower(t.name)) AS tag_names,            ARRAY(SELECT c.name FROM watch_channels wc JOIN alert_channels c ON c.id = wc.channel_id               WHERE wc.watch_id = w.id ORDER BY c.name) AS channel_names          FROM watches w WHERE w.workspace_id = $3 AND ($1::uuid IS NULL OR w.id > $1) \
         ORDER BY w.id LIMIT $2"
    ))
    .bind(after)
    .bind(limit)
    .bind(ws)
    .fetch_all(pool)
    .await
}

/// First page of a chunked export in id order, skipping `offset` rows.
pub async fn export_page_offset(
    pool: &PgPool,
    ws: WorkspaceId,
    offset: i64,
    limit: i64,
) -> sqlx::Result<Vec<ExportRow>> {
    sqlx::query_as(concat!(
        "SELECT w.id, ",
        config_columns!(),
        ", ARRAY(SELECT t.name FROM watch_tags wt JOIN tags t ON t.id = wt.tag_id \
              WHERE wt.watch_id = w.id ORDER BY lower(t.name)) AS tag_names, \
           ARRAY(SELECT c.name FROM watch_channels wc JOIN alert_channels c ON c.id = wc.channel_id \
              WHERE wc.watch_id = w.id ORDER BY c.name) AS channel_names \
         FROM watches w WHERE w.workspace_id = $3 \
         ORDER BY w.id LIMIT $2 OFFSET $1"
    ))
    .bind(offset)
    .bind(limit)
    .bind(ws)
    .fetch_all(pool)
    .await
}

/// Rows removed by a hard delete.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, FromRow)]
pub struct Deleted {
    pub snapshots: i64,
    pub changes: i64,
    pub deliveries: i64,
    pub bytes: i64,
    /// Offloaded body object keys that must be removed from object storage after commit.
    #[sqlx(skip)]
    #[serde(skip)]
    pub body_refs: Vec<String>,
    /// Screenshot and visual diff object keys that must be removed after commit (#98).
    #[sqlx(skip)]
    #[serde(skip)]
    pub screenshot_refs: Vec<String>,
}

/// Hard delete a watch and everything that hangs off it (snapshots,
/// changes, deliveries, channel and tag mappings cascade), and record it in
/// the audit trail in the same transaction. `None` if it does not exist.
pub async fn delete(pool: &PgPool, actor: Actor, id: Uuid) -> sqlx::Result<Option<Deleted>> {
    let ws = actor.workspace.ok_or(sqlx::Error::RowNotFound)?;
    let mut tx = pool.begin().await?;
    let Some(name): Option<String> = sqlx::query_scalar(
        "SELECT name FROM watches WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(ws)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    let mut deleted: Deleted = sqlx::query_as(
        "SELECT \
             (SELECT count(*) FROM snapshots WHERE watch_id = $1) AS snapshots, \
             (SELECT count(*) FROM changes WHERE watch_id = $1) AS changes, \
             (SELECT count(*) FROM alert_deliveries d JOIN changes c ON c.id = d.change_id \
                WHERE c.watch_id = $1) AS deliveries, \
             (SELECT COALESCE(sum(size_bytes), 0) FROM snapshots WHERE watch_id = $1) \
               + (SELECT COALESCE(sum(size_bytes), 0) FROM changes WHERE watch_id = $1) \
               AS bytes",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    deleted.body_refs = sqlx::query_scalar(
        "SELECT body_ref FROM snapshots WHERE watch_id = $1 AND body_ref IS NOT NULL",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    deleted.screenshot_refs = sqlx::query_scalar(
        "SELECT screenshot_ref FROM snapshots WHERE watch_id = $1 AND screenshot_ref IS NOT NULL \
         UNION ALL \
         SELECT visual_diff_ref FROM changes WHERE watch_id = $1 AND visual_diff_ref IS NOT NULL",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM watches WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    super::audit::record(
        &mut *tx,
        actor,
        "watch.deleted",
        "watch",
        Some(id),
        &serde_json::json!({ "name": name, "removed": deleted }),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(deleted))
}

/// Make a watch due now. Returns false if it does not exist.
pub async fn check_now(pool: &PgPool, ws: WorkspaceId, id: Uuid) -> sqlx::Result<bool> {
    let result =
        sqlx::query("UPDATE watches SET next_check_at = now() WHERE id = $1 AND workspace_id = $2")
            .bind(id)
            .bind(ws)
            .execute(pool)
            .await?;
    Ok(result.rows_affected() > 0)
}

/// What a worker needs to run one check.
#[derive(Debug, Clone, FromRow)]
pub struct Claimed {
    pub id: Uuid,
    #[sqlx(flatten)]
    pub config: WatchConfig,
    pub baseline_snapshot_id: Option<Uuid>,
    pub consecutive_failures: i32,
    pub include_empty_checks: i32,
    /// Last edit to the watch. Validators are only sent once a check has
    /// finished since then, so a filter change is never answered with
    /// "not modified".
    pub updated_at: DateTime<Utc>,
    pub last_checked_at: Option<DateTime<Utc>>,
    /// `updated_at` of the configuration the last finished comparison used.
    pub compared_version: Option<DateTime<Utc>>,
    /// Unique token for this claim; required to renew the lease or write back
    /// check results.
    pub lease_token: Uuid,
    /// Database time when the claim was made; the check's start time.
    pub claimed_at: DateTime<Utc>,
    /// Seconds between becoming due and being claimed.
    pub lag_secs: f64,
}

/// Claim up to `batch` due watches for `lease_secs`.
///
/// `SKIP LOCKED` lets concurrent workers claim disjoint sets. A claim only
/// sets `lease_until` and `lease_token`; the watch stays due, so if the worker
/// dies it is claimed again as soon as the lease has passed. [`finish`] moves
/// `next_check_at` on.
pub async fn claim_due(pool: &PgPool, batch: i64, lease_secs: i64) -> sqlx::Result<Vec<Claimed>> {
    claim_due_for(pool, batch, Duration::from_secs(lease_secs.max(0) as u64)).await
}

/// [`claim_due`] with an arbitrary [`Duration`] lease.
pub async fn claim_due_for(
    pool: &PgPool,
    batch: i64,
    lease: Duration,
) -> sqlx::Result<Vec<Claimed>> {
    sqlx::query_as(concat!(
        "WITH claimed AS ( \
             UPDATE watches w \
             SET lease_until = now() + make_interval(secs => $2), \
                 lease_token = gen_random_uuid() \
             WHERE w.id IN ( \
                 SELECT id FROM watches \
                 WHERE enabled \
                   AND next_check_at <= now() \
                   AND (lease_until IS NULL OR lease_until <= now()) \
                 ORDER BY next_check_at \
                 LIMIT $1 \
                 FOR UPDATE SKIP LOCKED) \
             RETURNING w.*) \
         SELECT w.id, ",
        config_columns!(),
        ", w.baseline_snapshot_id, w.consecutive_failures, w.include_empty_checks, \
             w.updated_at, w.last_checked_at, w.compared_version, w.lease_token, \
             now() AS claimed_at, \
             GREATEST(EXTRACT(EPOCH FROM now() - w.next_check_at), 0)::float8 AS lag_secs \
         FROM claimed w ORDER BY w.next_check_at"
    ))
    .bind(batch)
    .bind(lease.as_secs_f64())
    .fetch_all(pool)
    .await
}

/// Extend an active lease while a check is still in flight. Returns `false` if
/// the claim is no longer current (stolen by another worker, released, or the
/// watch was deleted).
pub async fn renew_lease(
    pool: &PgPool,
    id: Uuid,
    lease_token: Uuid,
    lease: Duration,
) -> sqlx::Result<bool> {
    let result = sqlx::query(
        "UPDATE watches \
         SET lease_until = now() + make_interval(secs => $3) \
         WHERE id = $1 AND lease_token = $2 AND lease_until IS NOT NULL",
    )
    .bind(id)
    .bind(lease_token)
    .bind(lease.as_secs_f64())
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Lock the watch row inside the write-back transaction and verify that
/// `lease_token` still owns its active claim. Holding `FOR UPDATE` prevents a
/// concurrent worker from stealing the watch while results are being recorded.
pub async fn lock_claim(
    conn: &mut PgConnection,
    id: Uuid,
    lease_token: Uuid,
) -> sqlx::Result<bool> {
    let row: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM watches \
         WHERE id = $1 AND lease_token = $2 AND lease_until IS NOT NULL \
         FOR UPDATE",
    )
    .bind(id)
    .bind(lease_token)
    .fetch_optional(conn)
    .await?;
    Ok(row.is_some())
}

/// Give back claims that will not finish (a worker shutting down), so the
/// watches run again straight away instead of after the lease.
pub async fn release(pool: &PgPool, ids: &[Uuid]) -> sqlx::Result<u64> {
    let result =
        sqlx::query("UPDATE watches SET lease_until = NULL, lease_token = NULL WHERE id = ANY($1)")
            .bind(ids)
            .execute(pool)
            .await?;
    Ok(result.rows_affected())
}

/// Release only the claims whose `lease_token` still matches, so a shutting-down
/// worker never clears a lease taken over by another worker.
pub async fn release_claims(pool: &PgPool, claims: &[(Uuid, Uuid)]) -> sqlx::Result<u64> {
    if claims.is_empty() {
        return Ok(0);
    }
    let ids: Vec<Uuid> = claims.iter().map(|(id, _)| *id).collect();
    let tokens: Vec<Uuid> = claims.iter().map(|(_, token)| *token).collect();
    let result = sqlx::query(
        "UPDATE watches w \
         SET lease_until = NULL, lease_token = NULL \
         FROM unnest($1::uuid[], $2::uuid[]) AS c(id, token) \
         WHERE w.id = c.id AND w.lease_token = c.token",
    )
    .bind(&ids)
    .bind(&tokens)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// How a check ended, for updating the watch row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish<'a> {
    Unchanged,
    Baseline,
    Changed,
    Failed(&'a str),
}

/// Record the end of a check and release the lease. The next check is
/// scheduled from `started_at`, not from now, so slow fetches do not make
/// the schedule drift. The current interval is used, so an interval edited
/// mid-check applies straight away.
pub async fn finish(
    db: impl PgExecutor<'_>,
    id: Uuid,
    started_at: DateTime<Utc>,
    checked_at: DateTime<Utc>,
    outcome: Finish<'_>,
) -> sqlx::Result<()> {
    finish_at(db, id, started_at, checked_at, outcome, None).await
}

/// [`finish`] with the next check time given by a schedule (`None` means
/// `started_at + interval_secs`).
///
/// `version` is the watch's `updated_at` when it was claimed. If the watch
/// was edited during the check and the edit changed its timing (interval
/// or schedule), the edit already rescheduled it, so the appointment
/// computed from the old timing is ignored and the edit's `next_check_at`
/// stays. Other edits keep the computed appointment. The lease is released
/// either way.
pub async fn finish_at(
    db: impl PgExecutor<'_>,
    id: Uuid,
    started_at: DateTime<Utc>,
    checked_at: DateTime<Utc>,
    outcome: Finish<'_>,
    next_check_at: Option<DateTime<Utc>>,
) -> sqlx::Result<()> {
    finish_versioned(db, id, started_at, checked_at, outcome, next_check_at, None).await
}

/// The timing a check was scheduled with, to tell rescheduling edits apart.
#[derive(Debug, Clone, Copy)]
pub struct Claim<'a> {
    pub version: DateTime<Utc>,
    pub interval_secs: i32,
    pub schedule: &'a Json<ScheduleSpec>,
}

/// [`finish_at`] for a check of the configuration claimed as `claim`.
#[allow(clippy::too_many_arguments)]
pub async fn finish_versioned(
    db: impl PgExecutor<'_>,
    id: Uuid,
    started_at: DateTime<Utc>,
    checked_at: DateTime<Utc>,
    outcome: Finish<'_>,
    next_check_at: Option<DateTime<Utc>>,
    claim: Option<Claim<'_>>,
) -> sqlx::Result<()> {
    let (failed, error, changed) = match outcome {
        Finish::Failed(e) => (true, Some(e), false),
        Finish::Changed => (false, None, true),
        Finish::Unchanged | Finish::Baseline => (false, None, false),
    };
    sqlx::query(
        "UPDATE watches SET \
             last_checked_at = $2, \
             next_check_at = CASE WHEN $8::timestamptz IS NOT NULL AND updated_at <> $8 \
                     AND (interval_secs <> $9 OR schedule <> $10) \
                 THEN next_check_at \
                 ELSE COALESCE($7, $6 + make_interval(secs => interval_secs)) END, \
             lease_until = NULL, \
             lease_token = NULL, \
             consecutive_failures = CASE WHEN $3 THEN consecutive_failures + 1 ELSE 0 END, \
             last_error = $4, \
             last_changed_at = CASE WHEN $5 THEN $2 ELSE last_changed_at END, \
             compared_version = CASE WHEN NOT $3 AND $8::timestamptz IS NOT NULL \
                 AND updated_at = $8 THEN $8 ELSE compared_version END \
         WHERE id = $1",
    )
    .bind(id)
    .bind(checked_at)
    .bind(failed)
    .bind(error)
    .bind(changed)
    .bind(started_at)
    .bind(next_check_at)
    .bind(claim.map(|c| c.version))
    .bind(claim.map(|c| c.interval_secs))
    .bind(claim.map(|c| c.schedule))
    .execute(db)
    .await?;
    Ok(())
}

/// Count checks in a row where the include selectors matched nothing.
/// Returns the new count, or `None` when the watch was edited since
/// `version` (the result describes selectors that no longer apply).
pub async fn record_include_health(
    db: impl PgExecutor<'_>,
    id: Uuid,
    matched_nothing: bool,
    version: DateTime<Utc>,
) -> sqlx::Result<Option<i32>> {
    sqlx::query_scalar(
        "UPDATE watches SET include_empty_checks = \
             CASE WHEN $2 THEN include_empty_checks + 1 ELSE 0 END \
         WHERE id = $1 AND updated_at = $3 RETURNING include_empty_checks",
    )
    .bind(id)
    .bind(matched_nothing)
    .bind(version)
    .fetch_optional(db)
    .await
}

/// Record or clear the watch's last browser-render fallback reason (#102).
pub async fn record_render_fallback(
    db: impl PgExecutor<'_>,
    id: Uuid,
    reason: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE watches SET last_render_fallback_reason = $2 WHERE id = $1")
        .bind(id)
        .bind(reason)
        .execute(db)
        .await?;
    Ok(())
}
