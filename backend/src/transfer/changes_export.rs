//! Streaming change history export as CSV and JSON (#178).
//!
//! Fetches rows in keyset-paginated pages so memory stays bounded regardless of
//! history size, transparently decompresses zstd-encoded diffs, and protects
//! CSV cells against spreadsheet formula injection.

use std::borrow::Cow;

use axum::body::Bytes;
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde::Serialize;
use sqlx::types::Json;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::db::WorkspaceId;
use crate::signals::Signal;
use crate::storage::{DEFAULT_MAX_DECOMPRESSED_BYTES, decode_diff_limited};

const PAGE: i64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("csv") => Ok(Self::Csv),
            Some("json") => Ok(Self::Json),
            Some(other) => Err(format!(
                "unsupported format {other:?}; expected csv or json"
            )),
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::Csv => "text/csv; charset=utf-8",
            Self::Json => "application/json; charset=utf-8",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExportFilter {
    pub watch_id: Option<Uuid>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub severity: Option<String>,
    pub reviewed: Option<bool>,
    pub include_diff: bool,
    pub max_decompressed_bytes: Option<usize>,
}

#[derive(Debug, FromRow)]
struct RawExportRow {
    id: Uuid,
    watch_id: Uuid,
    watch_name: String,
    watch_url: String,
    detected_at: DateTime<Utc>,
    severity: String,
    added_lines: i32,
    removed_lines: i32,
    signals: Json<Vec<Signal>>,
    reviewed_at: Option<DateTime<Utc>>,
    ai_verdict: Option<String>,
    ai_summary: Option<String>,
    diff_encoding: String,
    diff: Option<String>,
    diff_compressed: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
struct ExportChange {
    id: Uuid,
    watch_id: Uuid,
    watch_name: String,
    watch_url: String,
    detected_at: DateTime<Utc>,
    severity: String,
    added_lines: i32,
    removed_lines: i32,
    signal_count: usize,
    signals: Vec<Signal>,
    reviewed_at: Option<DateTime<Utc>>,
    ai_verdict: Option<String>,
    ai_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
}

/// Neutralise spreadsheet formula injection in a CSV cell (OWASP).
///
/// Any cell starting with `=`, `+`, `-`, `@`, horizontal tab (`\t`) or carriage
/// return (`\r`) is prefixed with a leading single quote (`'`) so Excel,
/// LibreOffice Calc and Google Sheets treat it strictly as literal text.
pub fn csv_safe_cell(value: &str) -> Cow<'_, str> {
    if value
        .chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'))
    {
        let mut escaped = String::with_capacity(value.len() + 1);
        escaped.push('\'');
        escaped.push_str(value);
        Cow::Owned(escaped)
    } else {
        Cow::Borrowed(value)
    }
}

enum CsvStep {
    Header,
    Rows(Option<(DateTime<Utc>, Uuid)>),
    Done,
}

enum JsonStep {
    Header,
    Rows {
        after: Option<(DateTime<Utc>, Uuid)>,
        first: bool,
    },
    Footer,
    Done,
}

/// Stream filtered change history as RFC 4180 CSV with formula-injection protection.
pub fn stream_csv(
    pool: PgPool,
    ws: WorkspaceId,
    filter: ExportFilter,
) -> impl Stream<Item = Result<Bytes, sqlx::Error>> {
    futures_util::stream::try_unfold(CsvStep::Header, move |step| {
        let pool = pool.clone();
        let filter = filter.clone();
        async move {
            match step {
                CsvStep::Header => {
                    let mut wtr = csv::Writer::from_writer(Vec::new());
                    let mut cols = vec![
                        "id",
                        "watch_id",
                        "watch_name",
                        "watch_url",
                        "detected_at",
                        "severity",
                        "added_lines",
                        "removed_lines",
                        "signal_count",
                        "signals",
                        "reviewed_at",
                        "ai_verdict",
                        "ai_summary",
                    ];
                    if filter.include_diff {
                        cols.push("diff");
                    }
                    let _ = wtr.write_record(&cols);
                    let bytes = wtr.into_inner().unwrap_or_default();
                    Ok(Some((Bytes::from(bytes), CsvStep::Rows(None))))
                }
                CsvStep::Rows(after) => {
                    let rows = fetch_page(&pool, ws, &filter, after).await?;
                    if rows.is_empty() {
                        return Ok(None);
                    }
                    let next = if rows.len() as i64 == PAGE {
                        rows.last()
                            .map(|r| CsvStep::Rows(Some((r.detected_at, r.id))))
                            .unwrap_or(CsvStep::Done)
                    } else {
                        CsvStep::Done
                    };
                    let max_bytes = filter
                        .max_decompressed_bytes
                        .unwrap_or(DEFAULT_MAX_DECOMPRESSED_BYTES);
                    let mut wtr = csv::Writer::from_writer(Vec::new());
                    for row in rows {
                        let signal_rules: String = row
                            .signals
                            .0
                            .iter()
                            .map(|s| s.rule_id.as_str())
                            .collect::<Vec<_>>()
                            .join(";");
                        let reviewed = row.reviewed_at.map(|t| t.to_rfc3339()).unwrap_or_default();
                        let verdict = row.ai_verdict.as_deref().unwrap_or("");
                        let summary = row.ai_summary.as_deref().unwrap_or("");
                        let id_s = row.id.to_string();
                        let wid_s = row.watch_id.to_string();
                        let detected_s = row.detected_at.to_rfc3339();
                        let added_s = row.added_lines.to_string();
                        let removed_s = row.removed_lines.to_string();
                        let count_s = row.signals.0.len().to_string();

                        let mut record: Vec<Cow<'_, str>> = vec![
                            Cow::Borrowed(&id_s),
                            Cow::Borrowed(&wid_s),
                            csv_safe_cell(&row.watch_name),
                            csv_safe_cell(&row.watch_url),
                            Cow::Borrowed(&detected_s),
                            csv_safe_cell(&row.severity),
                            Cow::Borrowed(&added_s),
                            Cow::Borrowed(&removed_s),
                            Cow::Borrowed(&count_s),
                            csv_safe_cell(&signal_rules),
                            Cow::Borrowed(&reviewed),
                            csv_safe_cell(verdict),
                            csv_safe_cell(summary),
                        ];
                        let decoded_diff;
                        if filter.include_diff {
                            decoded_diff = decode_diff_or_warn(&row, max_bytes);
                            record.push(csv_safe_cell(&decoded_diff));
                        }
                        let _ = wtr.write_record(record.iter().map(Cow::as_ref));
                    }
                    let bytes = wtr.into_inner().unwrap_or_default();
                    Ok(Some((Bytes::from(bytes), next)))
                }
                CsvStep::Done => Ok(None),
            }
        }
    })
}

/// Stream filtered change history as a JSON document (`{"exported_at": ..., "changes": [...]}`).
pub fn stream_json(
    pool: PgPool,
    ws: WorkspaceId,
    filter: ExportFilter,
) -> impl Stream<Item = Result<Bytes, sqlx::Error>> {
    futures_util::stream::try_unfold(JsonStep::Header, move |step| {
        let pool = pool.clone();
        let filter = filter.clone();
        async move {
            match step {
                JsonStep::Header => {
                    let exported_at = serde_json::to_string(&Utc::now()).expect("timestamp");
                    let head = format!("{{\"exported_at\":{exported_at},\"changes\":[");
                    Ok(Some((
                        Bytes::from(head),
                        JsonStep::Rows {
                            after: None,
                            first: true,
                        },
                    )))
                }
                JsonStep::Rows { after, mut first } => {
                    let rows = fetch_page(&pool, ws, &filter, after).await?;
                    if rows.is_empty() {
                        return Ok(Some((Bytes::from_static(b"]}"), JsonStep::Done)));
                    }
                    let more = rows.len() as i64 == PAGE;
                    let last = rows.last().map(|r| (r.detected_at, r.id));
                    let max_bytes = filter
                        .max_decompressed_bytes
                        .unwrap_or(DEFAULT_MAX_DECOMPRESSED_BYTES);
                    let mut buf = String::new();
                    for row in rows {
                        if !first {
                            buf.push(',');
                        }
                        first = false;
                        let diff = if filter.include_diff {
                            Some(decode_diff_or_warn(&row, max_bytes))
                        } else {
                            None
                        };
                        let item = ExportChange {
                            id: row.id,
                            watch_id: row.watch_id,
                            watch_name: row.watch_name,
                            watch_url: row.watch_url,
                            detected_at: row.detected_at,
                            severity: row.severity,
                            added_lines: row.added_lines,
                            removed_lines: row.removed_lines,
                            signal_count: row.signals.0.len(),
                            signals: row.signals.0,
                            reviewed_at: row.reviewed_at,
                            ai_verdict: row.ai_verdict,
                            ai_summary: row.ai_summary,
                            diff,
                        };
                        buf.push_str(&serde_json::to_string(&item).expect("serialisable"));
                    }
                    let next = match last {
                        Some(cursor) if more => JsonStep::Rows {
                            after: Some(cursor),
                            first,
                        },
                        _ => JsonStep::Footer,
                    };
                    Ok(Some((Bytes::from(buf), next)))
                }
                JsonStep::Footer => Ok(Some((Bytes::from_static(b"]}"), JsonStep::Done))),
                JsonStep::Done => Ok(None),
            }
        }
    })
}

fn decode_diff_or_warn(row: &RawExportRow, max_bytes: usize) -> String {
    match decode_diff_limited(
        &row.diff_encoding,
        row.diff.clone(),
        row.diff_compressed.clone(),
        max_bytes,
    ) {
        Ok(text) => text,
        Err(e) => {
            tracing::warn!(change_id = %row.id, error = %e, "could not decompress change diff during export");
            String::new()
        }
    }
}

async fn fetch_page(
    pool: &PgPool,
    ws: WorkspaceId,
    filter: &ExportFilter,
    after: Option<(DateTime<Utc>, Uuid)>,
) -> sqlx::Result<Vec<RawExportRow>> {
    sqlx::query_as(
        "SELECT c.id, c.watch_id, w.name AS watch_name, w.url AS watch_url, \
             c.created_at AS detected_at, c.severity, c.added_lines, c.removed_lines, \
             c.signals, c.reviewed_at, c.ai_verdict, c.ai_summary, \
             c.diff_encoding, \
             CASE WHEN $10 THEN c.diff ELSE NULL END AS diff, \
             CASE WHEN $10 THEN c.diff_compressed ELSE NULL END AS diff_compressed \
         FROM changes c JOIN watches w ON w.id = c.watch_id \
         WHERE w.workspace_id = $1 \
           AND ($2::uuid IS NULL OR c.watch_id = $2) \
           AND ($3::timestamptz IS NULL OR c.created_at >= $3) \
           AND ($4::timestamptz IS NULL OR c.created_at <= $4) \
           AND ($5::text IS NULL OR c.severity = $5) \
           AND ($6::bool IS NULL OR (c.reviewed_at IS NOT NULL) = $6) \
           AND ($7::timestamptz IS NULL OR (c.created_at, c.id) < ($7, $8)) \
         ORDER BY c.created_at DESC, c.id DESC \
         LIMIT $9",
    )
    .bind(ws)
    .bind(filter.watch_id)
    .bind(filter.since)
    .bind(filter.until)
    .bind(&filter.severity)
    .bind(filter.reviewed)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(PAGE)
    .bind(filter.include_diff)
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formula_injection_prefixes_are_neutralised() {
        for dangerous in [
            "=CMD|' /C calc'!A0",
            "+1+1",
            "-2+3",
            "@SUM(1+1)*cmd|' /C calc'!A0",
            "\t=1+1",
            "\r=1+1",
            "--- before\n+++ after\n",
        ] {
            let safe = csv_safe_cell(dangerous);
            assert!(
                safe.starts_with('\''),
                "expected leading quote for {dangerous:?}, got {safe:?}"
            );
            assert_eq!(&safe[1..], dangerous);
        }
        for benign in [
            "",
            "Example Watch",
            "https://example.com/?a=1+2",
            "2026-12-17T14:00:00Z",
            "medium",
            "0",
        ] {
            let safe = csv_safe_cell(benign);
            assert_eq!(safe.as_ref(), benign);
        }
    }

    #[test]
    fn export_format_parsing() {
        assert_eq!(ExportFormat::parse(None).unwrap(), ExportFormat::Csv);
        assert_eq!(ExportFormat::parse(Some("")).unwrap(), ExportFormat::Csv);
        assert_eq!(ExportFormat::parse(Some("csv")).unwrap(), ExportFormat::Csv);
        assert_eq!(
            ExportFormat::parse(Some("json")).unwrap(),
            ExportFormat::Json
        );
        assert!(ExportFormat::parse(Some("xml")).is_err());
    }
}
