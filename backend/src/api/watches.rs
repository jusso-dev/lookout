//! `/api/v1/watches`: CRUD, check-now and per-watch snapshots and changes.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::AppState;
use super::changes::ChangeList;
use super::error::{ApiError, FieldErrors};
use super::extract::{Json, Path, Query, page_size, parse_cursor};
use crate::db::changes::ListFilter;
use crate::db::snapshots::{self, Snapshot};
use crate::db::watches::{self, NewWatch, Watch, WatchPatch};
use crate::filter;
use crate::signals::{self, Overrides, Severity};

pub const MIN_INTERVAL_SECS: i64 = 60;
/// One week.
pub const MAX_INTERVAL_SECS: i64 = 604_800;
pub const MAX_URL_LEN: usize = 2048;
pub const MAX_NAME_LEN: usize = 200;
pub const MAX_SELECTORS: usize = 50;
pub const MAX_SELECTOR_LEN: usize = 500;
pub const MAX_ALLOWLIST: usize = 100;

/// POST and PATCH body. Fields are raw JSON so a wrong type gets a per-field
/// message instead of a generic parse error. An absent field is `None`; an
/// explicit `null` is `Some(Value::Null)`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchBody {
    #[serde(default, deserialize_with = "present")]
    name: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    url: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    interval_secs: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    enabled: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    include_selectors: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    exclude_selectors: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    ignore_selectors: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    severity_overrides: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    script_allowlist: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    ignore_robots: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    alert_min_severity: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    ai_enabled: Option<Value>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Serialize)]
pub struct WatchList {
    items: Vec<Watch>,
    total: i64,
}

#[derive(Deserialize)]
pub struct ListParams {
    limit: Option<u32>,
    offset: Option<u32>,
}

pub async fn list(
    State(state): State<AppState>,
    Query(params): Query<ListParams>,
) -> Result<Json<WatchList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let offset = params.offset.unwrap_or(0);
    let (items, total) = watches::list(&state.pool, limit.into(), offset.into()).await?;
    Ok(Json(WatchList { items, total }))
}

pub async fn create(
    State(state): State<AppState>,
    Json(body): Json<WatchBody>,
) -> Result<impl IntoResponse, ApiError> {
    let mut errors = FieldErrors::default();
    let url = match &body.url {
        None | Some(Value::Null) => {
            errors.add("url", "is required");
            None
        }
        Some(v) => errors.check("url", validate_url(v)),
    };
    let name = match &body.name {
        None | Some(Value::Null) => url.as_ref().map(|u| default_name(u)),
        Some(v) => errors.check("name", validate_name(v)),
    };
    let interval_secs = match &body.interval_secs {
        None | Some(Value::Null) => {
            errors.add("interval_secs", "is required");
            None
        }
        Some(v) => errors.check("interval_secs", validate_interval(v)),
    };
    let enabled = optional(&mut errors, "enabled", &body.enabled, validate_bool);
    let include = optional(
        &mut errors,
        "include_selectors",
        &body.include_selectors,
        validate_selectors,
    );
    let exclude = optional(
        &mut errors,
        "exclude_selectors",
        &body.exclude_selectors,
        validate_selectors,
    );
    let ignore = optional(
        &mut errors,
        "ignore_selectors",
        &body.ignore_selectors,
        validate_selectors,
    );
    let overrides = optional(
        &mut errors,
        "severity_overrides",
        &body.severity_overrides,
        validate_overrides,
    );
    let allowlist = optional(
        &mut errors,
        "script_allowlist",
        &body.script_allowlist,
        validate_allowlist,
    );
    let ignore_robots = optional(
        &mut errors,
        "ignore_robots",
        &body.ignore_robots,
        validate_bool,
    );
    let alert_min_severity = nullable(
        &mut errors,
        "alert_min_severity",
        &body.alert_min_severity,
        validate_severity,
    );
    let ai_enabled = optional(&mut errors, "ai_enabled", &body.ai_enabled, validate_bool);
    errors.into_result()?;

    let new = NewWatch {
        name: name.unwrap_or_default(),
        url: url.unwrap_or_default(),
        interval_secs: interval_secs.unwrap_or_default(),
        enabled: enabled.unwrap_or(true),
        include_selectors: include.unwrap_or_default(),
        exclude_selectors: exclude.unwrap_or_default(),
        ignore_selectors: ignore.unwrap_or_default(),
        severity_overrides: overrides.unwrap_or_default(),
        script_allowlist: allowlist.unwrap_or_default(),
        ignore_robots: ignore_robots.unwrap_or(false),
        alert_min_severity: alert_min_severity.flatten(),
        ai_enabled: ai_enabled.unwrap_or(false),
    };
    let watch = watches::create(&state.pool, &new).await?;
    let location = format!("/api/v1/watches/{}", watch.id);
    Ok((
        StatusCode::CREATED,
        [(axum::http::header::LOCATION, location)],
        Json(watch),
    ))
}

pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Watch>, ApiError> {
    watches::get(&state.pool, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("watch"))
}

pub async fn update(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<WatchBody>,
) -> Result<Json<Watch>, ApiError> {
    let mut errors = FieldErrors::default();
    let patch = WatchPatch {
        name: optional(&mut errors, "name", &body.name, validate_name),
        url: optional(&mut errors, "url", &body.url, validate_url),
        interval_secs: optional(
            &mut errors,
            "interval_secs",
            &body.interval_secs,
            validate_interval,
        ),
        enabled: optional(&mut errors, "enabled", &body.enabled, validate_bool),
        include_selectors: optional(
            &mut errors,
            "include_selectors",
            &body.include_selectors,
            validate_selectors,
        ),
        exclude_selectors: optional(
            &mut errors,
            "exclude_selectors",
            &body.exclude_selectors,
            validate_selectors,
        ),
        ignore_selectors: optional(
            &mut errors,
            "ignore_selectors",
            &body.ignore_selectors,
            validate_selectors,
        ),
        severity_overrides: optional(
            &mut errors,
            "severity_overrides",
            &body.severity_overrides,
            validate_overrides,
        ),
        script_allowlist: optional(
            &mut errors,
            "script_allowlist",
            &body.script_allowlist,
            validate_allowlist,
        ),
        ignore_robots: optional(
            &mut errors,
            "ignore_robots",
            &body.ignore_robots,
            validate_bool,
        ),
        alert_min_severity: nullable(
            &mut errors,
            "alert_min_severity",
            &body.alert_min_severity,
            validate_severity,
        ),
        ai_enabled: optional(&mut errors, "ai_enabled", &body.ai_enabled, validate_bool),
    };
    errors.into_result()?;
    let watch = watches::update(&state.pool, id, &patch)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;
    if let Some(hosts) = &patch.script_allowlist {
        // Until the audit log lands (Epic 6), allowlist edits go to the log.
        tracing::info!(watch_id = %id, ?hosts, "script allowlist changed");
    }
    Ok(Json(watch))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetBaseline {
    snapshot_id: Uuid,
}

/// `PUT /watches/{id}/baseline`: trust a successful snapshot of this watch.
pub async fn set_baseline(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<SetBaseline>,
) -> Result<Json<Watch>, ApiError> {
    match watches::set_baseline(&state.pool, id, body.snapshot_id).await? {
        None => Err(ApiError::not_found("watch")),
        Some(Ok(watch)) => {
            tracing::info!(watch_id = %id, snapshot_id = %body.snapshot_id, "trusted baseline set");
            Ok(Json(watch))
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
    Path(id): Path<Uuid>,
) -> Result<Json<Watch>, ApiError> {
    watches::clear_baseline(&state.pool, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("watch"))
}

pub async fn delete(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if watches::delete(&state.pool, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("watch"))
    }
}

/// Queue a check: the watch becomes due now and the next worker tick runs it.
pub async fn check_now(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if watches::check_now(&state.pool, id).await? {
        Ok(StatusCode::ACCEPTED)
    } else {
        Err(ApiError::not_found("watch"))
    }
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
    Path(id): Path<Uuid>,
    Query(params): Query<SnapshotParams>,
) -> Result<Json<SnapshotList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    let errors_only =
        super::extract::optional_bool("errors", params.errors.as_deref())?.unwrap_or(false);
    ensure_exists(&state, id).await?;
    let page = snapshots::list(&state.pool, id, errors_only, cursor, limit).await?;
    Ok(Json(SnapshotList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}

pub async fn changes(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(params): Query<super::changes::ListParams>,
) -> Result<Json<ChangeList>, ApiError> {
    ensure_exists(&state, id).await?;
    super::changes::list_filtered(
        &state,
        params,
        ListFilter {
            watch_id: Some(id),
            reviewed: None,
        },
    )
    .await
    .map(Json)
}

async fn ensure_exists(state: &AppState, id: Uuid) -> Result<(), ApiError> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM watches WHERE id = $1)")
        .bind(id)
        .fetch_one(&state.pool)
        .await?;
    if exists {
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

/// Like `optional`, but an explicit `null` clears the field (`Some(None)`).
fn nullable<T>(
    errors: &mut FieldErrors,
    field: &'static str,
    value: &Option<Value>,
    validate: impl FnOnce(&Value) -> Result<T, String>,
) -> Option<Option<T>> {
    match value {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => errors.check(field, validate(v)).map(Some),
    }
}

fn default_name(url: &str) -> String {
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
        assert_eq!(default_name("https://Example.com/path"), "example.com");
    }
}
