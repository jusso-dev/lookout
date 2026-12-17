//! Streaming export (#173). The document is written section by section,
//! reading watches and history from the database in pages, so memory use
//! does not grow with the number of rows.

use std::collections::BTreeSet;

use axum::body::Bytes;
use futures_util::Stream;
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{ExportedChannel, ExportedTag, ExportedWatch, FORMAT, SCHEMA_VERSION};
use crate::db::WorkspaceId;
use crate::db::watches::{self, ExportRow};
use crate::storage::{DEFAULT_MAX_DECOMPRESSED_BYTES, decode_diff_limited};

/// Rows fetched per database round trip.
const PAGE: i64 = 200;

/// Sections a caller can ask for with `?include=`.
pub const SECTIONS: &[&str] = &["watches", "channels", "tags", "settings", "history"];

#[derive(Debug, Clone)]
pub struct Include(BTreeSet<&'static str>);

impl Include {
    /// Parse `watches,channels,...`. `None` gives everything except
    /// history, plus history when `history_default` is set.
    pub fn parse(raw: Option<&str>, history_default: bool) -> Result<Self, String> {
        let Some(raw) = raw.filter(|r| !r.trim().is_empty()) else {
            let mut all: BTreeSet<_> = SECTIONS.iter().copied().collect();
            if !history_default {
                all.remove("history");
            }
            return Ok(Self(all));
        };
        raw.split(',')
            .map(str::trim)
            .map(|s| {
                SECTIONS
                    .iter()
                    .find(|k| **k == s)
                    .copied()
                    .ok_or_else(|| format!("unknown section {s:?}; use {}", SECTIONS.join(", ")))
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub fn has(&self, section: &str) -> bool {
        self.0.contains(section)
    }
}

/// A watch's exported form.
pub fn watch_json(row: &ExportRow) -> ExportedWatch {
    let mut map = match serde_json::to_value(&row.config) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    // Empty or default fields are left out to keep files small and readable.
    map.retain(|_, v| {
        !(v.is_null()
            || v.as_array().is_some_and(Vec::is_empty)
            || v.as_object().is_some_and(Map::is_empty))
    });
    if row.config.request.0 == Default::default() {
        map.remove("request");
    } else if let Some(Value::Object(request)) = map.get_mut("request") {
        request.retain(|_, v| !v.is_null());
    }
    map.insert("tags".into(), json!(row.tag_names));
    map.insert("channels".into(), json!(row.channel_names));
    map
}

/// Optional watch slice for chunked exports (`?offset=&limit=`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatchSlice {
    pub offset: i64,
    pub limit: Option<i64>,
}

enum Step {
    Header,
    Watches {
        after: Option<Uuid>,
        offset: Option<i64>,
        remaining: Option<i64>,
        first: bool,
    },
    Channels,
    Tags,
    Settings,
    History(Option<(chrono::DateTime<chrono::Utc>, Uuid)>),
    Footer,
    Done,
}

/// Stream an export of one workspace as JSON bytes. Instance-wide settings
/// are only included when `settings` is true (instance admins).
pub fn stream(
    pool: PgPool,
    ws: WorkspaceId,
    include: Include,
    settings: bool,
) -> impl Stream<Item = Result<Bytes, sqlx::Error>> {
    stream_slice(pool, ws, include, settings, WatchSlice::default())
}

/// [`stream`] restricted to a watch slice (`offset`/`limit`) for chunked
/// exports of very large instances.
pub fn stream_slice(
    pool: PgPool,
    ws: WorkspaceId,
    include: Include,
    settings: bool,
    slice: WatchSlice,
) -> impl Stream<Item = Result<Bytes, sqlx::Error>> {
    futures_util::stream::try_unfold(Step::Header, move |step| {
        let pool = pool.clone();
        let include = include.clone();
        async move {
            let (chunk, next) = match step {
                Step::Header => {
                    let header = json!({
                        "format": FORMAT,
                        "schema_version": SCHEMA_VERSION,
                        "exported_at": chrono::Utc::now(),
                        "lookout_version": env!("CARGO_PKG_VERSION"),
                    })
                    .to_string();
                    // Open the object, keeping the header fields.
                    let mut s = header[..header.len() - 1].to_owned();
                    s.push_str(",\"watches\":[");
                    let next = if include.has("watches") {
                        Step::Watches {
                            after: None,
                            offset: (slice.offset > 0).then_some(slice.offset),
                            remaining: slice.limit,
                            first: true,
                        }
                    } else {
                        Step::Channels
                    };
                    (s, next)
                }
                Step::Watches {
                    after,
                    offset,
                    remaining,
                    mut first,
                } => {
                    let page_limit = remaining.map_or(PAGE, |rem| rem.min(PAGE));
                    let rows = if page_limit <= 0 {
                        Vec::new()
                    } else if let Some(off) = offset {
                        watches::export_page_offset(&pool, ws, off, page_limit).await?
                    } else {
                        watches::export_page(&pool, ws, after, page_limit).await?
                    };
                    let mut s = String::new();
                    for row in &rows {
                        if !first {
                            s.push(',');
                        }
                        first = false;
                        s.push_str(&Value::Object(watch_json(row)).to_string());
                    }
                    let next_remaining = remaining.map(|rem| rem - rows.len() as i64);
                    let more =
                        rows.len() as i64 == page_limit && next_remaining.is_none_or(|rem| rem > 0);
                    let next = match rows.last() {
                        Some(last) if more => Step::Watches {
                            after: Some(last.id),
                            offset: None,
                            remaining: next_remaining,
                            first,
                        },
                        _ => Step::Channels,
                    };
                    (s, next)
                }
                Step::Channels => {
                    let channels = if include.has("channels") {
                        export_channels(&pool, ws).await?
                    } else {
                        Vec::new()
                    };
                    (
                        format!(
                            "],\"channels\":{}",
                            serde_json::to_string(&channels).expect("json")
                        ),
                        Step::Tags,
                    )
                }
                Step::Tags => {
                    let tags: Vec<ExportedTag> = if include.has("tags") {
                        sqlx::query_as::<_, (String, String)>(
                            "SELECT name, colour FROM tags WHERE workspace_id = $1 \
                             ORDER BY lower(name)",
                        )
                        .bind(ws)
                        .fetch_all(&pool)
                        .await?
                        .into_iter()
                        .map(|(name, colour)| ExportedTag { name, colour })
                        .collect()
                    } else {
                        Vec::new()
                    };
                    (
                        format!(",\"tags\":{}", serde_json::to_string(&tags).expect("json")),
                        Step::Settings,
                    )
                }
                Step::Settings => {
                    let settings: Map<String, Value> = if settings && include.has("settings") {
                        sqlx::query_as::<_, (String, Value)>(
                            "SELECT key, value FROM settings WHERE key = 'retention'",
                        )
                        .fetch_all(&pool)
                        .await?
                        .into_iter()
                        .collect()
                    } else {
                        Map::new()
                    };
                    let mut s = format!(",\"settings\":{}", Value::Object(settings));
                    let next = if include.has("history") {
                        s.push_str(",\"history\":[");
                        Step::History(None)
                    } else {
                        Step::Footer
                    };
                    (s, next)
                }
                Step::History(after) => {
                    let rows = history_page(&pool, ws, after).await?;
                    let mut s = String::new();
                    for (i, row) in rows.iter().enumerate() {
                        if after.is_some() || i > 0 {
                            s.push(',');
                        }
                        s.push_str(&row.0.to_string());
                    }
                    let next = match rows.last() {
                        Some((_, at, id)) if rows.len() as i64 == PAGE => {
                            Step::History(Some((*at, *id)))
                        }
                        _ => {
                            s.push(']');
                            Step::Footer
                        }
                    };
                    (s, next)
                }
                Step::Footer => ("}".to_owned(), Step::Done),
                Step::Done => return Ok(None),
            };
            Ok(Some((Bytes::from(chunk), next)))
        }
    })
}

async fn export_channels(pool: &PgPool, ws: WorkspaceId) -> sqlx::Result<Vec<ExportedChannel>> {
    let rows: Vec<(String, String, Value, String, bool)> = sqlx::query_as(
        "SELECT name, kind, config, min_severity, enabled FROM alert_channels \
         WHERE workspace_id = $1 ORDER BY name, id",
    )
    .bind(ws)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(name, kind, config, min_severity, enabled)| ExportedChannel {
                name,
                kind,
                config,
                min_severity,
                enabled,
            },
        )
        .collect())
}

/// One page of change history: metadata and diff, never snapshot bodies.
async fn history_page(
    pool: &PgPool,
    ws: WorkspaceId,
    after: Option<(chrono::DateTime<chrono::Utc>, Uuid)>,
) -> sqlx::Result<Vec<(Value, chrono::DateTime<chrono::Utc>, Uuid)>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        meta: Value,
        diff_encoding: String,
        diff: Option<String>,
        diff_compressed: Option<Vec<u8>>,
        created_at: chrono::DateTime<chrono::Utc>,
        id: Uuid,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT jsonb_build_object('watch_url', w.url, 'watch_name', w.name, \
             'detected_at', c.created_at, 'severity', c.severity, 'signals', c.signals, \
             'added_lines', c.added_lines, 'removed_lines', c.removed_lines, \
             'reviewed_at', c.reviewed_at) AS meta, \
             c.diff_encoding, c.diff, c.diff_compressed, c.created_at, c.id \
         FROM changes c JOIN watches w ON w.id = c.watch_id \
         WHERE w.workspace_id = $4 \
           AND ($1::timestamptz IS NULL OR (c.created_at, c.id) > ($1, $2)) \
         ORDER BY c.created_at, c.id LIMIT $3",
    )
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(PAGE)
    .bind(ws)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|mut r| {
            let diff = decode_diff_limited(
                &r.diff_encoding,
                r.diff,
                r.diff_compressed,
                DEFAULT_MAX_DECOMPRESSED_BYTES,
            )
            .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
            if let Value::Object(ref mut map) = r.meta {
                map.insert("diff".into(), Value::String(diff));
            }
            Ok((r.meta, r.created_at, r.id))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented JSON Schema and the format constants agree.
    #[test]
    fn schema_matches_the_format() {
        let schema: Value =
            serde_json::from_str(include_str!("../../../docs/export-format.schema.json")).unwrap();
        assert_eq!(schema["properties"]["format"]["const"], FORMAT);
        let required: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for key in [
            "format",
            "schema_version",
            "watches",
            "channels",
            "tags",
            "settings",
        ] {
            assert!(required.contains(&key), "{key}");
        }
        // Every watch field the API accepts is described.
        let props = schema["$defs"]["watch"]["properties"].as_object().unwrap();
        for field in crate::transfer::import::WATCH_FIELDS {
            assert!(props.contains_key(*field), "schema lacks {field}");
        }
    }

    #[test]
    fn include_parsing() {
        let all = Include::parse(None, false).unwrap();
        assert!(all.has("watches") && all.has("settings") && !all.has("history"));
        assert!(Include::parse(None, true).unwrap().has("history"));
        let some = Include::parse(Some("watches, history"), false).unwrap();
        assert!(some.has("history") && !some.has("channels"));
        assert!(Include::parse(Some("secrets"), false).is_err());
    }
}
