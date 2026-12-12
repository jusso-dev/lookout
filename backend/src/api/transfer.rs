//! Import and export endpoints (Epic 15). See `docs/import-export.md`.
//!
//! - `GET /api/v1/export?include=watches,channels,tags,settings,history`
//! - `POST /api/v1/import?dry_run=&conflict_policy=` (a Lookout export)
//! - `POST /api/v1/import/changedetection?dry_run=&conflict_policy=`
//!   (`url-watches.json` or a backup zip)
//! - `POST /api/v1/watches/bulk?dry_run=` (list, CSV or OPML)
//! - `GET /api/v1/import/jobs` and `GET /api/v1/import/jobs/{id}`
//!
//! Upload endpoints take the raw file as the request body, up to
//! `LOOKOUT_MAX_IMPORT_BYTES`.

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::AppState;
use super::access::Access;
use super::error::{ApiError, FieldErrors};
use super::extract::{
    CursorParams, Json, Path, Query, RawBody, optional_bool, page_size, parse_cursor,
};
use super::watches::{Rules, validate_interval};
use crate::db::cursor::{Cursor, Page};
use crate::transfer::archive::Limits;
use crate::transfer::bulk::{self, Defaults, Format};
use crate::transfer::changedetection;
use crate::transfer::export::{self, Include, WatchSlice};
use crate::transfer::import::{self, ConflictPolicy, JobSummary, Parsed, Report};

#[derive(Deserialize)]
pub struct ExportParams {
    include: Option<String>,
    offset: Option<String>,
    limit: Option<String>,
}

fn parse_export_slice(params: &ExportParams) -> Result<WatchSlice, ApiError> {
    let offset = match params.offset.as_deref().filter(|s| !s.is_empty()) {
        None => 0,
        Some(raw) => raw.parse::<i64>().ok().filter(|&n| n >= 0).ok_or_else(|| {
            ApiError::bad_request("invalid_query", "offset must be a non-negative integer")
        })?,
    };
    let limit = match params.limit.as_deref().filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => Some(raw.parse::<i64>().ok().filter(|&n| n >= 1).ok_or_else(|| {
            ApiError::bad_request("invalid_query", "limit must be a positive integer")
        })?),
    };
    Ok(WatchSlice { offset, limit })
}

/// Stream an export document as a download.
/// Export the caller's workspace. Instance settings are included only for
/// instance admins.
pub async fn export(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<ExportParams>,
) -> Result<Response, ApiError> {
    let include = Include::parse(params.include.as_deref(), state.data.export_history_default)
        .map_err(|e| ApiError::bad_request("invalid_query", e))?;
    let slice = parse_export_slice(&params)?;
    let filename = format!(
        "lookout-export-{}.json",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    );
    let body = Body::from_stream(export::stream_slice(
        state.pool.clone(),
        access.workspace,
        include,
        access.is_instance_admin(),
        slice,
    ));
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{filename}\""),
            ),
        ],
        body,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct ImportParams {
    dry_run: Option<String>,
    conflict_policy: Option<String>,
}

impl ImportParams {
    fn parse(&self) -> Result<(bool, ConflictPolicy), ApiError> {
        let dry_run = optional_bool("dry_run", self.dry_run.as_deref())?.unwrap_or(false);
        let policy = ConflictPolicy::parse(self.conflict_policy.as_deref())
            .map_err(|e| ApiError::bad_request("invalid_query", e))?;
        Ok((dry_run, policy))
    }
}

fn check_size(state: &AppState, body: &Bytes) -> Result<(), ApiError> {
    if body.len() > state.data.max_import_bytes {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "imports are limited to {} bytes",
                state.data.max_import_bytes
            ),
        ));
    }
    if body.is_empty() {
        return Err(invalid_file("the file is empty"));
    }
    Ok(())
}

fn invalid_file(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_import", message)
}

async fn finish(
    state: &AppState,
    access: &Access,
    source: &str,
    parsed: Parsed,
    (dry_run, policy): (bool, ConflictPolicy),
) -> Result<Response, ApiError> {
    let report = import::run(
        &state.pool,
        access.actor(),
        access.is_instance_admin(),
        Rules::new(state),
        source,
        parsed,
        policy,
        dry_run,
    )
    .await?;
    let status = if dry_run {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(report)).into_response())
}

/// Import a Lookout export.
pub async fn import_lookout(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<ImportParams>,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let options = params.parse()?;
    check_size(&state, &body)?;
    // Parsing a large file is CPU-bound; keep it off the async workers.
    let parsed = tokio::task::spawn_blocking(move || {
        let doc: Value = serde_json::from_slice(&body)
            .map_err(|e| format!("the file is not valid JSON: {e}"))?;
        import::parse_lookout(doc).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| ApiError::internal())?
    .map_err(invalid_file)?;
    finish(&state, &access, "lookout", parsed, options).await
}

/// Import changedetection.io's `url-watches.json` or a backup zip.
pub async fn import_changedetection(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<ImportParams>,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let options = params.parse()?;
    check_size(&state, &body)?;
    // A backup zip holds url-watches.json plus history; only the JSON is
    // read, and it may be no larger than a plain upload.
    let limits = Limits {
        max_expanded: (state.data.max_import_bytes as u64).saturating_mul(4),
        max_read: state.data.max_import_bytes as u64,
        ..Limits::default()
    };
    // Unzipping and parsing are CPU-bound; keep them off the async workers.
    let parsed =
        tokio::task::spawn_blocking(move || changedetection::parse_upload(body.to_vec(), limits))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|e| invalid_file(e.to_string()))?;
    finish(&state, &access, "changedetection", parsed, options).await
}

#[derive(Deserialize)]
pub struct BulkParams {
    dry_run: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulkBody {
    format: Option<Value>,
    /// The pasted list, CSV text or OPML document.
    content: Option<Value>,
    interval_secs: Option<Value>,
    /// Tag names added to every watch (created if missing).
    tags: Option<Value>,
}

/// Add many watches at once. `dry_run=true` previews every row.
pub async fn bulk(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<BulkParams>,
    Json(body): Json<BulkBody>,
) -> Result<Response, ApiError> {
    let dry_run = optional_bool("dry_run", params.dry_run.as_deref())?.unwrap_or(false);
    let mut errors = FieldErrors::default();
    let format = match &body.format {
        None | Some(Value::Null) => Some(Format::List),
        Some(v) => errors.check(
            "format",
            v.as_str()
                .ok_or_else(|| "must be a string".to_owned())
                .and_then(Format::parse),
        ),
    };
    let content = match &body.content {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => {
            errors.add("content", "is required");
            None
        }
    };
    let interval = match &body.interval_secs {
        None | Some(Value::Null) => Some(3600),
        Some(v) => errors.check("interval_secs", validate_interval(v)),
    };
    let tags = match &body.tags {
        None | Some(Value::Null) => Some(Vec::new()),
        Some(v) => errors.check(
            "tags",
            serde_json::from_value::<Vec<String>>(v.clone())
                .map_err(|_| "must be an array of tag names".to_owned())
                .and_then(|t| {
                    let mut out: Vec<String> = Vec::new();
                    for n in t.iter().map(|n| n.trim()) {
                        if n.is_empty() || n.chars().count() > 50 || n.chars().any(char::is_control)
                        {
                            return Err("tag names must be 1 to 50 printable characters".into());
                        }
                        if !out.iter().any(|o| o.eq_ignore_ascii_case(n)) {
                            out.push(n.to_owned());
                        }
                        if out.len() > super::watches::MAX_TAGS_PER_WATCH {
                            return Err(format!(
                                "must have at most {} tags",
                                super::watches::MAX_TAGS_PER_WATCH
                            ));
                        }
                    }
                    Ok(out)
                }),
        ),
    };
    errors.into_result()?;
    let defaults = Defaults {
        interval_secs: interval.unwrap_or(3600).into(),
        tags: tags.unwrap_or_default(),
    };
    let parsed = bulk::parse(
        format.unwrap_or(Format::List),
        &content.unwrap_or_default(),
        &defaults,
    )
    .map_err(invalid_file)?;
    // Bulk add skips URLs that are already watched.
    finish(
        &state,
        &access,
        "bulk",
        parsed,
        (dry_run, ConflictPolicy::Skip),
    )
    .await
}

#[derive(serde::Serialize)]
pub struct JobList {
    pub items: Vec<JobSummary>,
    pub next_cursor: Option<String>,
}

pub async fn jobs(
    State(state): State<AppState>,
    ws: crate::db::WorkspaceId,
    Query(params): Query<CursorParams>,
) -> Result<Json<JobList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    let rows: Vec<JobSummary> = sqlx::query_as(
        "SELECT id, source, dry_run, conflict_policy, created_at, summary FROM import_jobs \
         WHERE workspace_id = $1 \
           AND ($2::timestamptz IS NULL OR (created_at, id) < ($2, $3)) \
         ORDER BY created_at DESC, id DESC LIMIT $4",
    )
    .bind(ws)
    .bind(cursor.map(|c| c.at))
    .bind(cursor.map(|c| c.id))
    .bind(i64::from(limit) + 1)
    .fetch_all(&state.pool)
    .await?;
    let page = Page::from_rows(rows, limit, |j| Cursor {
        at: j.created_at,
        id: j.id,
    });
    Ok(Json(JobList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}

/// One import report. Add `?download=true` to get it as a file.
pub async fn job(
    State(state): State<AppState>,
    ws: crate::db::WorkspaceId,
    Path(id): Path<Uuid>,
    Query(params): Query<DownloadParams>,
) -> Result<Response, ApiError> {
    let report: Report = import::get_job(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("import job"))?;
    let mut response = Json(report).into_response();
    if optional_bool("download", params.download.as_deref())?.unwrap_or(false) {
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"lookout-import-{id}.json\"")
                .parse()
                .expect("valid header"),
        );
    }
    Ok(response)
}

#[derive(Deserialize)]
pub struct DownloadParams {
    download: Option<String>,
}

/// The bulk body cap: list or OPML text up to the bulk limit, as JSON.
pub const BULK_BODY_BYTES: usize = bulk::MAX_BYTES * 2;
