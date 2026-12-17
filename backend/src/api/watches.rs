//! `/api/v1/watches`: CRUD, check-now and per-watch snapshots and changes.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::AppState;
use super::access::Access;
use super::changes::ChangeList;
use super::error::{ApiError, FieldErrors};
use super::etag;
use super::extract::{
    Json, Path, Query, optional_bool, optional_uuid, page_size, parse_cursor, parse_watch_cursor,
};
use crate::config::DataConfig;
use crate::crypto::Keyring;
use crate::db::WorkspaceId;
use crate::db::changes::ListFilter;
use crate::db::cursor::{SortOrder, WatchSort};
use crate::db::snapshots::{self, Snapshot};
use crate::db::tags::{self, SetTagsError};
use crate::db::watches::{self, Watch, WatchConfig};
use crate::request::{self, RequestOptions, RequestSecret};
use crate::schedule::{Schedule, ScheduleSpec};
use crate::signals::{self, Overrides, Severity};
use crate::trigger::TriggerRules;
use crate::{filter, pattern, pipeline, retention};

pub const MIN_INTERVAL_SECS: i64 = 60;
/// One week.
pub const MAX_INTERVAL_SECS: i64 = 604_800;
pub const MAX_URL_LEN: usize = 2048;
pub const MAX_NAME_LEN: usize = 200;
pub const MAX_SELECTORS: usize = 50;
pub const MAX_SELECTOR_LEN: usize = 500;
pub const MAX_TAGS_PER_WATCH: usize = 20;
pub const MAX_ALLOWLIST: usize = 100;

/// POST and PATCH body. Fields are raw JSON so a wrong type gets a per-field
/// message instead of a generic parse error. An absent field is `None`; an
/// explicit `null` is `Some(Value::Null)`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchBody {
    #[serde(default, deserialize_with = "present")]
    pub name: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub url: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub interval_secs: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub enabled: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub include_selectors: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub exclude_selectors: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ignore_selectors: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub severity_overrides: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub script_allowlist: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ignore_robots: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub alert_min_severity: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ai_enabled: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub extract_mode: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub json_path: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ignore_text: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ignore_regex: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ignore_whitespace: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub ignore_case: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub trigger_rules: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub request: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub schedule: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub retention_days: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub retention_snapshots: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub render_mode: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub viewport_width: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub viewport_height: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub wait_until: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub visual_threshold_pct: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    pub mask_selectors: Option<Value>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

/// Instance settings that validation depends on.
#[derive(Clone, Copy)]
pub struct Rules<'a> {
    pub data: &'a DataConfig,
    /// Seals request headers and bodies; `None` when `LOOKOUT_SECRET_KEY`
    /// is unset.
    pub keys: Option<&'a Keyring>,
}

impl<'a> Rules<'a> {
    pub fn new(state: &'a AppState) -> Self {
        Self {
            data: &state.data,
            keys: state.alerting.keys.as_ref(),
        }
    }
}

/// Validate a new watch. `url` and `interval_secs` are required.
pub fn validate_new(
    body: &WatchBody,
    id: Uuid,
    rules: Rules<'_>,
) -> Result<WatchConfig, FieldErrors> {
    let mut errors = FieldErrors::default();
    if matches!(body.url, None | Some(Value::Null)) {
        errors.add("url", "is required");
    }
    if matches!(body.interval_secs, None | Some(Value::Null)) {
        errors.add("interval_secs", "is required");
    }
    let mut config = WatchConfig {
        visual_threshold_pct: rules.data.visual.default_threshold_pct,
        ..WatchConfig::default()
    };
    // On create, `name: null` means "derive it from the URL", like omitting it.
    let derive_name = matches!(body.name, None | Some(Value::Null));
    let body = &WatchBody {
        name: if derive_name { None } else { body.name.clone() },
        ..body.clone()
    };
    apply(body, &mut config, id, rules, &mut errors);
    if derive_name {
        config.name = default_name(&config.url);
    }
    if errors.is_empty() {
        Ok(config)
    } else {
        Err(errors)
    }
}

/// Validate every field present in `body` and write it into `config`.
/// Absent fields keep their value.
pub fn apply(
    body: &WatchBody,
    config: &mut WatchConfig,
    id: Uuid,
    rules: Rules<'_>,
    errors: &mut FieldErrors,
) {
    let stored_url = config.url.clone();
    macro_rules! set {
        ($field:ident, $validate:expr) => {
            if let Some(v) = optional(errors, stringify!($field), &body.$field, $validate) {
                config.$field = v;
            }
        };
        ($field:ident, nullable $validate:expr) => {
            match &body.$field {
                None => {}
                Some(Value::Null) => config.$field = None,
                Some(v) => {
                    if let Some(v) = errors.check(stringify!($field), $validate(v)) {
                        config.$field = Some(v);
                    }
                }
            }
        };
    }
    set!(name, validate_name);
    set!(url, validate_url);
    set!(interval_secs, validate_interval);
    set!(enabled, validate_bool);
    set!(include_selectors, validate_selectors);
    set!(exclude_selectors, validate_selectors);
    set!(ignore_selectors, validate_selectors);
    if let Some(v) = optional(
        errors,
        "severity_overrides",
        &body.severity_overrides,
        validate_overrides,
    ) {
        config.severity_overrides = sqlx::types::Json(v);
    }
    set!(script_allowlist, validate_allowlist);
    set!(ignore_robots, validate_bool);
    set!(alert_min_severity, nullable validate_severity);
    set!(ai_enabled, validate_bool);
    set!(extract_mode, validate_extract_mode);
    set!(json_path, nullable validate_json_path);
    set!(ignore_text, validate_ignore_text);
    set!(ignore_regex, validate_ignore_regex);
    set!(ignore_whitespace, validate_bool);
    set!(ignore_case, validate_bool);
    if let Some(v) = optional(
        errors,
        "trigger_rules",
        &body.trigger_rules,
        TriggerRules::validate,
    ) {
        config.trigger_rules = sqlx::types::Json(v);
    }
    set!(retention_days, nullable validate_retention_days);
    set!(retention_snapshots, nullable validate_retention_snapshots);
    set!(render_mode, validate_render_mode);
    set!(viewport_width, validate_viewport_width);
    set!(viewport_height, validate_viewport_height);
    set!(wait_until, validate_wait_until);
    set!(visual_threshold_pct, validate_visual_threshold_pct);
    set!(mask_selectors, validate_mask_selectors);
    match &body.schedule {
        None => {}
        Some(Value::Null) => config.schedule = sqlx::types::Json::default(),
        Some(v) => {
            if let Some(spec) =
                errors.check("schedule", validate_schedule(v, &rules.data.default_tz))
            {
                config.schedule = sqlx::types::Json(spec);
            }
        }
    }
    // Saved credentials do not follow the watch to another origin.
    let moved = !stored_url.is_empty() && !same_origin(&stored_url, &config.url);
    match &body.request {
        None => {}
        Some(Value::Null) => {
            config.request = sqlx::types::Json::default();
            config.request_secret = None;
        }
        Some(v) => {
            if let Some((options, sealed)) =
                errors.check("request", validate_request(v, config, id, rules, !moved))
            {
                config.request = sqlx::types::Json(options);
                config.request_secret = sealed;
            }
        }
    }
    if config.json_path.is_some() && config.extract_mode != "json" {
        errors.add("json_path", "is only used when extract_mode is json");
    }
    if matches!(config.extract_mode.as_str(), "json" | "feed" | "pdf")
        && config.request.method == "HEAD"
    {
        errors.add(
            "request",
            format!(
                "HEAD returns no body, so it cannot be used with extract_mode {}",
                config.extract_mode
            ),
        );
    }
    // The effective method, including the GET default, must be allowed.
    if (body.request.is_some() || stored_url.is_empty())
        && let Err(e) = request::check_method(&config.request.method, &rules.data.allowed_methods)
    {
        errors.add("request", e);
    }
    // Stored header values and bodies were entered for one site; never send
    // them to another. Moving a watch to a new origin needs them re-entered
    // (or the request cleared) in the same update.
    if moved && body.request.is_none() && config.request_secret.is_some() {
        errors.add(
            "request",
            "the URL moves to another site: send the request again with its header \
             values and body (or null to clear it), so stored credentials are not sent there",
        );
    }
}

fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

#[derive(Serialize)]
pub struct WatchList {
    pub items: Vec<Watch>,
    pub total: i64,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct ListParams {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
    /// Only watches carrying this tag.
    pub tag: Option<String>,
    pub enabled: Option<String>,
    /// Case-insensitive search on watch name or URL.
    pub q: Option<String>,
    pub selector_warning: Option<String>,
    /// `created_at` (default), `name`, `last_checked_at`, or `next_check_at`.
    pub sort: Option<String>,
    /// `desc` (default) or `asc`.
    pub order: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<ListParams>,
) -> Result<Json<WatchList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let sort = WatchSort::parse(params.sort.as_deref())
        .map_err(|m| ApiError::bad_request("invalid_query", m))?;
    let order = SortOrder::parse(params.order.as_deref())
        .map_err(|m| ApiError::bad_request("invalid_query", m))?;
    let has_cursor = params.cursor.as_deref().is_some_and(|c| !c.is_empty());
    if has_cursor && params.offset.is_some() {
        return Err(ApiError::bad_request(
            "invalid_query",
            "cursor and offset cannot be used together",
        ));
    }
    let page = if let Some(offset) = params.offset {
        watches::ListPage::Offset(i64::from(offset))
    } else {
        watches::ListPage::Cursor(parse_watch_cursor(params.cursor.as_deref(), sort, order)?)
    };
    let filter = watches::ListFilter {
        tag_id: optional_uuid("tag", params.tag.as_deref())?,
        enabled: optional_bool("enabled", params.enabled.as_deref())?,
        query: params.q.filter(|q| !q.trim().is_empty()),
        selector_warning: optional_bool("selector_warning", params.selector_warning.as_deref())?,
    };
    let result = watches::list(&state.pool, ws, filter, sort, order, page, limit).await?;
    Ok(Json(WatchList {
        items: result.items,
        total: result.total,
        next_cursor: result.next_cursor.map(|c| c.encode()),
    }))
}

pub async fn create(
    State(state): State<AppState>,
    access: Access,
    Json(body): Json<WatchBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ws = access.workspace;
    let id = Uuid::new_v4();
    let config = validate_new(&body, id, Rules::new(&state)).map_err(ApiError::validation)?;
    let first = first_run(&config, &state.data.default_tz, None);
    watches::create(&state.pool, ws, id, &config, first).await?;
    crate::db::audit::record(
        &state.pool,
        access.actor(),
        "watch.created",
        "watch",
        Some(id),
        &serde_json::json!({ "name": config.name, "url": config.url }),
    )
    .await?;
    let watch = watches::get(&state.pool, ws, id)
        .await?
        .ok_or_else(ApiError::internal)?;
    let location = format!("/api/v1/watches/{}", watch.id);
    let tag = etag::watch(watch.id, watch.updated_at);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location), (header::ETAG, tag)],
        Json(watch),
    ))
}

/// When a watch should next run after its schedule changed: from the last
/// check if there was one, else as soon as the schedule allows.
pub fn first_run(
    config: &WatchConfig,
    default_tz: &jiff::tz::TimeZone,
    last_checked_at: Option<chrono::DateTime<chrono::Utc>>,
) -> chrono::DateTime<chrono::Utc> {
    let interval = chrono::Duration::seconds(config.interval_secs.into());
    let now = chrono::Utc::now();
    // Validated on save, so this only fails for rows written before.
    let Ok(schedule) = Schedule::compile(&config.schedule, default_tz) else {
        return now;
    };
    match last_checked_at {
        None => schedule.first_run(now, interval),
        Some(last) => schedule.next_after(last, interval),
    }
}

pub async fn get(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let watch = watches::get(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;
    let tag = etag::watch(watch.id, watch.updated_at);
    Ok(([(header::ETAG, tag)], Json(watch)).into_response())
}

pub async fn update(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<WatchBody>,
) -> Result<Response, ApiError> {
    let ws = access.workspace;
    let mut tx = state.pool.begin().await?;
    let stored = watches::lock_config(&mut tx, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;
    let current_etag = etag::watch(id, stored.updated_at);
    etag::check_if_match(&headers, &current_etag)?;
    let mut config = stored.config.clone();
    let mut errors = FieldErrors::default();
    apply(&body, &mut config, id, Rules::new(&state), &mut errors);
    errors.into_result()?;
    // A new interval or schedule reschedules from the last check (or now),
    // so shortening it takes effect without waiting out the old one.
    let rescheduled = config.interval_secs != stored.config.interval_secs
        || config.schedule != stored.config.schedule;
    let next =
        rescheduled.then(|| first_run(&config, &state.data.default_tz, stored.last_checked_at));
    watches::write_config(&mut *tx, ws, id, &config, next).await?;
    let allowlist_changed = config.script_allowlist != stored.config.script_allowlist;
    if allowlist_changed {
        crate::db::audit::record(
            &mut *tx,
            access.actor(),
            "watch.script_allowlist_updated",
            "watch",
            Some(id),
            &serde_json::json!({
                "previous": stored.config.script_allowlist,
                "current": config.script_allowlist,
            }),
        )
        .await?;
    } else {
        crate::db::audit::record(
            &mut *tx,
            access.actor(),
            "watch.updated",
            "watch",
            Some(id),
            &serde_json::json!({ "name": config.name, "enabled": config.enabled }),
        )
        .await?;
    }
    tx.commit().await?;
    if allowlist_changed {
        tracing::info!(watch_id = %id, hosts = ?config.script_allowlist, "script allowlist changed");
    }
    let watch = watches::get(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;
    let new_etag = etag::watch(watch.id, watch.updated_at);
    Ok(([(header::ETAG, new_etag)], Json(watch)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetBaseline {
    snapshot_id: Uuid,
}

/// `PUT /watches/{id}/baseline`: trust a successful snapshot of this watch.
pub async fn set_baseline(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Json(body): Json<SetBaseline>,
) -> Result<Response, ApiError> {
    match watches::set_baseline(&state.pool, ws, id, body.snapshot_id).await? {
        None => Err(ApiError::not_found("watch")),
        Some(Ok(watch)) => {
            tracing::info!(watch_id = %id, snapshot_id = %body.snapshot_id, "trusted baseline set");
            let tag = etag::watch(watch.id, watch.updated_at);
            Ok(([(header::ETAG, tag)], Json(watch)).into_response())
        }
        Some(Err(())) => {
            let mut fields = FieldErrors::default();
            fields.add("snapshot_id", "must be a successful snapshot of this watch");
            Err(ApiError::validation(fields))
        }
    }
}

/// `DELETE /watches/{id}/baseline`: compare with the previous fetch only.
pub async fn clear_baseline(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let watch = watches::clear_baseline(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;
    let tag = etag::watch(watch.id, watch.updated_at);
    Ok(([(header::ETAG, tag)], Json(watch)).into_response())
}

/// Hard delete: the watch, its snapshots, changes and deliveries, and its
/// channel and tag mappings. Audit logged with the counts removed.
pub async fn delete(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    match watches::delete(&state.pool, access.actor(), id).await? {
        Some(deleted) => {
            let mut all_refs = deleted.body_refs.clone();
            all_refs.extend(deleted.screenshot_refs.clone());
            if !all_refs.is_empty() {
                let body_storage = state.data.storage.body_storage();
                let screenshots = state
                    .data
                    .visual
                    .screenshot_store(&state.data.storage)
                    .ok()
                    .flatten();
                crate::storage::delete_objects_routed(
                    &state.pool,
                    body_storage.object_store.as_deref(),
                    screenshots.as_ref().map(|s| s.object_store().as_ref()),
                    &all_refs,
                )
                .await;
            }
            tracing::info!(watch_id = %id, snapshots = deleted.snapshots, changes = deleted.changes,
                bytes = deleted.bytes, objects = all_refs.len(), "watch deleted");
            Ok(StatusCode::NO_CONTENT)
        }
        None => Err(ApiError::not_found("watch")),
    }
}

/// Queue a check: the watch becomes due now and the next worker tick runs it.
pub async fn check_now(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if watches::check_now(&state.pool, ws, id).await? {
        Ok(StatusCode::ACCEPTED)
    } else {
        Err(ApiError::not_found("watch"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetTags {
    tag_ids: Vec<Uuid>,
}

/// Replace a watch's tags.
pub async fn set_tags(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Json(body): Json<SetTags>,
) -> Result<Response, ApiError> {
    let invalid = |message: String| {
        let mut errors = FieldErrors::default();
        errors.add("tag_ids", message);
        ApiError::validation(errors)
    };
    if body.tag_ids.len() > MAX_TAGS_PER_WATCH {
        return Err(invalid(format!(
            "must have at most {MAX_TAGS_PER_WATCH} tags"
        )));
    }
    match tags::set_for_watch(&state.pool, ws, id, &body.tag_ids).await? {
        Ok(()) => {}
        Err(SetTagsError::WatchNotFound) => return Err(ApiError::not_found("watch")),
        Err(SetTagsError::UnknownTags(ids)) => {
            let ids: Vec<String> = ids.iter().map(Uuid::to_string).collect();
            return Err(invalid(format!("unknown tag ids: {}", ids.join(", "))));
        }
    }
    get(State(state), ws, Path(id)).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedulePreviewBody {
    schedule: Option<Value>,
    interval_secs: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct SchedulePreview {
    /// The schedule as it would be stored (time zone filled in).
    schedule: ScheduleSpec,
    /// Human-readable cron summary, if a cron schedule.
    description: Option<String>,
    /// The next five runs from now, in UTC.
    next_runs: Vec<chrono::DateTime<chrono::Utc>>,
}

/// `POST /api/v1/schedules/preview`: validate a schedule and list its next
/// five runs, for the schedule editor.
pub async fn schedule_preview(
    State(state): State<AppState>,
    Json(body): Json<SchedulePreviewBody>,
) -> Result<Json<SchedulePreview>, ApiError> {
    let mut errors = FieldErrors::default();
    let interval = match &body.interval_secs {
        None | Some(Value::Null) => Some(3600),
        Some(v) => errors.check("interval_secs", validate_interval(v)),
    };
    let tz = &state.data.default_tz;
    let schedule = match &body.schedule {
        None | Some(Value::Null) => Some(ScheduleSpec::default()),
        Some(v) => errors.check("schedule", validate_schedule(v, tz)),
    };
    errors.into_result()?;
    let (spec, interval) = (schedule.unwrap_or_default(), interval.unwrap_or(3600));
    let compiled = Schedule::compile(&spec, tz).map_err(|_| ApiError::internal())?;
    // The first run of a new watch may be now (an interval schedule inside
    // its window); the rest follow from it.
    let interval = chrono::Duration::seconds(interval.into());
    let first = compiled.first_run(chrono::Utc::now(), interval);
    let mut next_runs = vec![first];
    next_runs.extend(compiled.upcoming(first, interval, 4));
    Ok(Json(SchedulePreview {
        description: compiled.describe(),
        schedule: spec,
        next_runs,
    }))
}

#[derive(Serialize)]
pub struct SnapshotList {
    items: Vec<Snapshot>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct SnapshotParams {
    cursor: Option<String>,
    limit: Option<u32>,
    /// `true` lists only failed fetches.
    errors: Option<String>,
}

pub async fn snapshots(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Query(params): Query<SnapshotParams>,
) -> Result<Json<SnapshotList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    let errors_only =
        super::extract::optional_bool("errors", params.errors.as_deref())?.unwrap_or(false);
    ensure_exists(&state, ws, id).await?;
    let page = snapshots::list(&state.pool, ws, id, errors_only, cursor, limit).await?;
    Ok(Json(SnapshotList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}

pub async fn changes(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Query(params): Query<super::changes::ListParams>,
) -> Result<Json<ChangeList>, ApiError> {
    ensure_exists(&state, ws, id).await?;
    super::changes::list_filtered(
        &state,
        ws,
        params,
        ListFilter {
            watch_id: Some(id),
            ..ListFilter::default()
        },
    )
    .await
    .map(Json)
}

async fn ensure_exists(state: &AppState, ws: WorkspaceId, id: Uuid) -> Result<(), ApiError> {
    if watches::exists(&state.pool, ws, id).await? {
        Ok(())
    } else {
        Err(ApiError::not_found("watch"))
    }
}

fn optional<T>(
    errors: &mut FieldErrors,
    field: &'static str,
    value: &Option<Value>,
    validate: impl FnOnce(&Value) -> Result<T, String>,
) -> Option<T> {
    match value {
        None => None,
        Some(Value::Null) => {
            errors.add(field, "must not be null");
            None
        }
        Some(v) => errors.check(field, validate(v)),
    }
}

pub fn default_name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}

pub fn validate_url(value: &Value) -> Result<String, String> {
    let raw = value.as_str().ok_or("must be a string")?.trim();
    if raw.is_empty() {
        return Err("is required".into());
    }
    if raw.len() > MAX_URL_LEN {
        return Err(format!("must be at most {MAX_URL_LEN} characters"));
    }
    let url = url::Url::parse(raw).map_err(|e| format!("is not a valid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("must be http or https".into());
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err("must include a host".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("must not contain credentials".into());
    }
    let normalised = url.to_string();
    if normalised.len() > MAX_URL_LEN {
        return Err(format!("must be at most {MAX_URL_LEN} characters"));
    }
    Ok(normalised)
}

pub fn validate_name(value: &Value) -> Result<String, String> {
    let name = value.as_str().ok_or("must be a string")?.trim();
    if name.is_empty() {
        return Err("must not be empty".into());
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(format!("must be at most {MAX_NAME_LEN} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("must not contain control characters".into());
    }
    Ok(name.to_owned())
}

pub fn validate_interval(value: &Value) -> Result<i32, String> {
    let secs = value.as_i64().ok_or("must be a whole number of seconds")?;
    if secs < MIN_INTERVAL_SECS {
        return Err(format!("must be at least {MIN_INTERVAL_SECS} seconds"));
    }
    if secs > MAX_INTERVAL_SECS {
        return Err(format!(
            "must be at most {MAX_INTERVAL_SECS} seconds (one week)"
        ));
    }
    Ok(secs as i32)
}

fn validate_bool(value: &Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| "must be true or false".into())
}

/// A list of CSS selectors, each checked by the filter pipeline's parser.
pub fn validate_selectors(value: &Value) -> Result<Vec<String>, String> {
    let items = value.as_array().ok_or("must be an array of strings")?;
    if items.len() > MAX_SELECTORS {
        return Err(format!("must have at most {MAX_SELECTORS} selectors"));
    }
    items
        .iter()
        .map(|item| {
            let s = item.as_str().ok_or("must be an array of strings")?.trim();
            if s.is_empty() {
                return Err("selectors must not be empty".to_owned());
            }
            if s.len() > MAX_SELECTOR_LEN {
                return Err(format!(
                    "selectors must be at most {MAX_SELECTOR_LEN} characters"
                ));
            }
            if s.chars().any(char::is_control) {
                return Err("selectors must not contain control characters".to_owned());
            }
            filter::parse_selector(s).map_err(|e| format!("\"{s}\" {e}"))?;
            Ok(s.to_owned())
        })
        .collect()
}

pub fn validate_severity(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .and_then(Severity::parse)
        .map(|s| s.as_str().to_owned())
        .ok_or_else(|| "must be one of none, low, medium, high, critical".into())
}

/// Script hosts allowed for `new_script_src`: host names (their subdomains
/// are allowed too), stored lowercase in IDNA (`xn--`) form, deduplicated.
pub fn validate_allowlist(value: &Value) -> Result<Vec<String>, String> {
    let items = value.as_array().ok_or("must be an array of host names")?;
    if items.len() > MAX_ALLOWLIST {
        return Err(format!("must have at most {MAX_ALLOWLIST} hosts"));
    }
    let mut hosts: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let raw = item
            .as_str()
            .ok_or("must be an array of host names")?
            .trim();
        let host = match url::Host::parse(raw.trim_end_matches('.')) {
            Ok(url::Host::Domain(d))
                if !raw.is_empty()
                    && raw.len() <= 253
                    && d.contains('.')
                    && !d.contains(['/', ':', '@', '*']) =>
            {
                d.to_ascii_lowercase()
            }
            _ => return Err(format!("\"{raw}\" is not a host name like cdn.example.com")),
        };
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    Ok(hosts)
}

/// An object of rule id to severity. `none` turns a rule off.
pub fn validate_overrides(value: &Value) -> Result<Overrides, String> {
    let map = value
        .as_object()
        .ok_or("must be an object of rule id to severity")?;
    map.iter()
        .map(|(rule, severity)| {
            if signals::rule(rule).is_none() {
                return Err(format!("\"{rule}\" is not a known rule id"));
            }
            let severity = severity.as_str().and_then(Severity::parse).ok_or_else(|| {
                format!("\"{rule}\" must be one of none, low, medium, high or critical")
            })?;
            Ok((rule.clone(), severity))
        })
        .collect()
}

/// A schedule object, normalised with the default time zone.
fn validate_schedule(
    value: &Value,
    default_tz: &jiff::tz::TimeZone,
) -> Result<ScheduleSpec, String> {
    if !value.is_object() {
        return Err("must be a schedule object".into());
    }
    let spec = serde_json::from_value::<ScheduleSpec>(value.clone())
        .map_err(|e| format!("must be a schedule object: {e}"))?;
    Schedule::normalise(&spec, default_tz)
}

pub fn validate_extract_mode(value: &Value) -> Result<String, String> {
    let mode = value.as_str().ok_or("must be a string")?;
    if pipeline::EXTRACT_MODES.contains(&mode) {
        Ok(mode.to_owned())
    } else {
        Err("must be html, text, json, feed or pdf".into())
    }
}

fn validate_json_path(value: &Value) -> Result<String, String> {
    let path = value.as_str().ok_or("must be a string or null")?.trim();
    pipeline::parse_json_path(path)?;
    Ok(path.to_owned())
}

fn string_list(value: &Value, max_len: usize) -> Result<Vec<String>, String> {
    let items = value.as_array().ok_or("must be an array of strings")?;
    if items.len() > pattern::MAX_PATTERNS {
        return Err(format!(
            "must have at most {} entries",
            pattern::MAX_PATTERNS
        ));
    }
    items
        .iter()
        .map(|item| {
            let s = item.as_str().ok_or("must be an array of strings")?;
            if s.trim().is_empty() || s.chars().count() > max_len {
                return Err(format!("entries must be 1 to {max_len} characters"));
            }
            Ok(s.to_owned())
        })
        .collect()
}

fn validate_ignore_text(value: &Value) -> Result<Vec<String>, String> {
    string_list(value, pipeline::MAX_IGNORE_TEXT_LEN)
}

/// Each pattern compiles with the bounded engine in [`crate::pattern`].
pub fn validate_ignore_regex(value: &Value) -> Result<Vec<String>, String> {
    let patterns = string_list(value, pattern::MAX_PATTERN_LEN)?;
    for p in &patterns {
        pattern::compile(p)?;
    }
    Ok(patterns)
}

fn validate_count(value: &Value, max: u32) -> Result<i32, String> {
    match value.as_u64() {
        Some(n) if n <= u64::from(max) => Ok(n as i32),
        _ => Err(format!(
            "must be a whole number from 0 to {max}, or null to inherit"
        )),
    }
}

fn validate_retention_days(value: &Value) -> Result<i32, String> {
    validate_count(value, retention::MAX_DAYS)
}

fn validate_retention_snapshots(value: &Value) -> Result<i32, String> {
    validate_count(value, retention::MAX_SNAPSHOTS)
}

pub fn validate_render_mode(value: &Value) -> Result<String, String> {
    let mode = value.as_str().ok_or("must be a string")?;
    if crate::visual::RENDER_MODES.contains(&mode) {
        Ok(mode.to_owned())
    } else {
        Err("must be http or browser".into())
    }
}

pub fn validate_viewport_width(value: &Value) -> Result<i32, String> {
    let w = value.as_i64().ok_or("must be a whole number of pixels")?;
    if !(i64::from(crate::visual::MIN_VIEWPORT_WIDTH)
        ..=i64::from(crate::visual::MAX_VIEWPORT_WIDTH))
        .contains(&w)
    {
        return Err(format!(
            "must be between {} and {} pixels",
            crate::visual::MIN_VIEWPORT_WIDTH,
            crate::visual::MAX_VIEWPORT_WIDTH
        ));
    }
    Ok(w as i32)
}

pub fn validate_viewport_height(value: &Value) -> Result<i32, String> {
    let h = value.as_i64().ok_or("must be a whole number of pixels")?;
    if !(i64::from(crate::visual::MIN_VIEWPORT_HEIGHT)
        ..=i64::from(crate::visual::MAX_VIEWPORT_HEIGHT))
        .contains(&h)
    {
        return Err(format!(
            "must be between {} and {} pixels",
            crate::visual::MIN_VIEWPORT_HEIGHT,
            crate::visual::MAX_VIEWPORT_HEIGHT
        ));
    }
    Ok(h as i32)
}

pub fn validate_wait_until(value: &Value) -> Result<String, String> {
    let strategy = value.as_str().ok_or("must be a string")?;
    if crate::visual::WAIT_STRATEGIES.contains(&strategy) {
        Ok(strategy.to_owned())
    } else {
        Err("must be load, domcontentloaded or networkidle".into())
    }
}

pub fn validate_visual_threshold_pct(value: &Value) -> Result<f32, String> {
    let pct = value.as_f64().ok_or("must be a number between 0 and 100")?;
    if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
        return Err("must be between 0 and 100".into());
    }
    Ok(pct as f32)
}

/// Mask selectors run in Chromium via `document.querySelectorAll`, so only pure
/// CSS selectors are accepted (XPath is rejected). Invalid selectors are
/// reported explicitly rather than ignored (#100).
pub fn validate_mask_selectors(value: &Value) -> Result<Vec<String>, String> {
    let items = value
        .as_array()
        .ok_or("must be an array of CSS selectors")?;
    if items.len() > MAX_SELECTORS {
        return Err(format!("must have at most {MAX_SELECTORS} selectors"));
    }
    items
        .iter()
        .map(|item| {
            let s = item
                .as_str()
                .ok_or("must be an array of CSS selectors")?
                .trim();
            if s.is_empty() {
                return Err("selectors must not be empty".to_owned());
            }
            if s.len() > MAX_SELECTOR_LEN {
                return Err(format!(
                    "selectors must be at most {MAX_SELECTOR_LEN} characters"
                ));
            }
            if s.chars().any(char::is_control) {
                return Err("selectors must not contain control characters".to_owned());
            }
            scraper::Selector::parse(s)
                .map_err(|_| format!("\"{s}\" is not a valid CSS selector"))?;
            Ok(s.to_owned())
        })
        .collect()
}

/// Validate `request`, merging with the stored secret and sealing the
/// result. Header values and the body never appear in messages.
fn validate_request(
    value: &Value,
    config: &WatchConfig,
    id: Uuid,
    rules: Rules<'_>,
    inherit: bool,
) -> Result<(RequestOptions, Option<Vec<u8>>), String> {
    const NO_KEY: &str =
        "header values and bodies are stored encrypted; set LOOKOUT_SECRET_KEY first";
    let stored = match (&config.request_secret, rules.keys) {
        (None, _) => RequestSecret::default(),
        // Not carried to another origin: values must be sent again.
        (Some(_), _) if !inherit => RequestSecret::default(),
        (Some(_), None) => return Err(NO_KEY.into()),
        (Some(sealed), Some(keys)) => {
            RequestSecret::open(keys, sealed, id).map_err(|e| e.to_string())?
        }
    };
    let validated = request::validate(value, &stored, &rules.data.allowed_methods)?;
    let sealed = if validated.secret.is_empty() {
        None
    } else {
        Some(validated.secret.seal(rules.keys.ok_or(NO_KEY)?, id))
    };
    Ok((validated.options, sealed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn url_rules() {
        assert_eq!(
            validate_url(&json!("https://example.com")).unwrap(),
            "https://example.com/"
        );
        assert_eq!(
            validate_url(&json!("  http://example.com/a?b=c ")).unwrap(),
            "http://example.com/a?b=c"
        );
        for (bad, msg) in [
            (json!("ftp://example.com"), "must be http or https"),
            (json!("javascript:alert(1)"), "must be http or https"),
            (json!("file:///etc/passwd"), "must be http or https"),
            (json!("not a url"), "is not a valid URL"),
            (json!(""), "is required"),
            (json!(42), "must be a string"),
            (
                json!("https://user:pw@example.com"),
                "must not contain credentials",
            ),
            (
                json!(format!("https://example.com/{}", "a".repeat(2048))),
                "at most 2048",
            ),
        ] {
            let err = validate_url(&bad).unwrap_err();
            assert!(err.contains(msg), "{bad}: {err}");
        }
    }

    #[test]
    fn interval_bounds() {
        assert_eq!(validate_interval(&json!(60)), Ok(60));
        assert_eq!(validate_interval(&json!(604_800)), Ok(604_800));
        assert!(
            validate_interval(&json!(59))
                .unwrap_err()
                .contains("at least 60")
        );
        assert!(validate_interval(&json!(0)).is_err());
        assert!(validate_interval(&json!(-60)).is_err());
        assert!(validate_interval(&json!(604_801)).is_err());
        assert!(validate_interval(&json!(60.5)).is_err());
        assert!(validate_interval(&json!("60")).is_err());
    }

    #[test]
    fn selector_rules() {
        assert_eq!(
            validate_selectors(&json!([" .ad ", "#clock"])).unwrap(),
            vec![".ad", "#clock"]
        );
        assert!(validate_selectors(&json!("div")).is_err());
        assert!(validate_selectors(&json!([""])).is_err());
        assert!(validate_selectors(&json!([1])).is_err());
        assert!(validate_selectors(&json!(["a\u{0}b"])).is_err());
        assert!(
            validate_selectors(&json!(["main", "div["]))
                .unwrap_err()
                .starts_with("\"div[\" is not a valid CSS selector")
        );
        let many: Vec<_> = (0..51).map(|i| format!(".c{i}")).collect();
        assert!(validate_selectors(&json!(many)).is_err());
    }

    #[test]
    fn override_rules() {
        let ok =
            validate_overrides(&json!({"title_changed": "none", "new_iframe": "high"})).unwrap();
        assert_eq!(ok["title_changed"], Severity::None);
        assert_eq!(ok["new_iframe"], Severity::High);
        assert!(validate_overrides(&json!({})).unwrap().is_empty());
        assert!(validate_overrides(&json!([])).is_err());
        assert!(
            validate_overrides(&json!({"nope": "high"}))
                .unwrap_err()
                .contains("not a known rule id")
        );
        assert!(validate_overrides(&json!({"title_changed": "urgent"})).is_err());
        assert!(validate_overrides(&json!({"title_changed": 3})).is_err());
    }

    #[test]
    fn allowlist_rules() {
        assert_eq!(
            validate_allowlist(&json!([
                " CDN.Example.com ",
                "cdn.example.com",
                "bücher.example"
            ]))
            .unwrap(),
            vec!["cdn.example.com", "xn--bcher-kva.example"]
        );
        for bad in [
            json!(["https://cdn.example.com/x"]),
            json!(["*.example.com"]),
            json!(["localhost"]),
            json!(["10.0.0.1"]),
            json!([""]),
            json!("cdn.example.com"),
            json!([1]),
        ] {
            assert!(validate_allowlist(&bad).is_err(), "{bad}");
        }
        let many: Vec<_> = (0..101).map(|i| format!("h{i}.example")).collect();
        assert!(validate_allowlist(&json!(many)).is_err());
    }

    #[test]
    fn name_rules() {
        assert_eq!(validate_name(&json!("  Home ")), Ok("Home".into()));
        assert!(validate_name(&json!("   ")).is_err());
        assert!(validate_name(&json!("x".repeat(201))).is_err());
        assert!(validate_name(&json!("a\u{0}b")).is_err());
        assert_eq!(default_name("https://Example.com/path"), "example.com");
    }
}
