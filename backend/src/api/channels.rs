//! `/api/v1/channels`, watch-channel mappings and change deliveries.
//!
//! Secrets are write-only: they are encrypted before they reach the
//! database and responses only say whether one is set (`secret_set`).

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::AppState;
use super::error::{ApiError, FieldErrors};
use super::extract::{Json, Path, Query, page_size};
use super::watches::{validate_name, validate_url};
use crate::alert::ChangeEvent;
use crate::db::WorkspaceId;
use crate::db::channels::{self, Channel, ChannelPatch, NewChannel, SetMappingError};
use crate::db::deliveries::{self, Delivery};
use crate::signals::Severity;

/// Kinds that can be created today. Slack and email arrive in v0.2.
const KINDS: &[&str] = &["webhook"];
const MIN_SECRET_LEN: usize = 16;
const MAX_SECRET_LEN: usize = 512;
const MAX_CHANNELS_PER_WATCH: usize = 50;

/// POST and PATCH body. Raw JSON values, so a wrong type gets a per-field
/// message (same approach as watches).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelBody {
    #[serde(default, deserialize_with = "present")]
    kind: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    name: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    url: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    secret: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    min_severity: Option<Value>,
    #[serde(default, deserialize_with = "present")]
    enabled: Option<Value>,
}

// Hand-written so a secret sent in the body can never reach a log line.
impl std::fmt::Debug for ChannelBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelBody").finish_non_exhaustive()
    }
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Serialize)]
pub struct ChannelList {
    items: Vec<Channel>,
    total: i64,
}

#[derive(Deserialize)]
pub struct ListParams {
    limit: Option<u32>,
    offset: Option<u32>,
}

pub async fn list(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<ListParams>,
) -> Result<Json<ChannelList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let offset = params.offset.unwrap_or(0);
    let (items, total) = channels::list(&state.pool, ws, limit.into(), offset.into()).await?;
    Ok(Json(ChannelList { items, total }))
}

pub async fn create(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Json(body): Json<ChannelBody>,
) -> Result<impl IntoResponse, ApiError> {
    let mut errors = FieldErrors::default();
    let kind = match &body.kind {
        None | Some(Value::Null) => {
            errors.add("kind", "is required");
            None
        }
        Some(v) => errors.check("kind", validate_kind(v)),
    };
    let url = required(&mut errors, "url", &body.url, validate_url);
    let secret = required(&mut errors, "secret", &body.secret, validate_secret);
    let name = match &body.name {
        None | Some(Value::Null) => url.as_deref().map(default_name),
        Some(v) => errors.check("name", validate_name(v)),
    };
    let min_severity = optional(
        &mut errors,
        "min_severity",
        &body.min_severity,
        validate_severity,
    );
    let enabled = optional(&mut errors, "enabled", &body.enabled, validate_bool);
    errors.into_result()?;
    let keys = keys(&state)?;

    let id = Uuid::new_v4();
    let new = NewChannel {
        id,
        kind: kind.unwrap_or_default(),
        name: name.unwrap_or_default(),
        config: json!({ "url": url }),
        secret_ciphertext: secret.map(|s| keys.seal(&s, id.as_bytes())),
        min_severity: min_severity.unwrap_or_else(|| Severity::None.as_str().into()),
        enabled: enabled.unwrap_or(true),
    };
    let channel = channels::create(&state.pool, ws, &new).await?;
    let location = format!("/api/v1/channels/{}", channel.id);
    Ok((
        StatusCode::CREATED,
        [(axum::http::header::LOCATION, location)],
        Json(channel),
    ))
}

pub async fn get(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<Channel>, ApiError> {
    channels::get(&state.pool, ws, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("channel"))
}

pub async fn update(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Json(body): Json<ChannelBody>,
) -> Result<Json<Channel>, ApiError> {
    let mut errors = FieldErrors::default();
    if body.kind.is_some() {
        errors.add("kind", "cannot be changed; create a new channel instead");
    }
    let name = optional(&mut errors, "name", &body.name, validate_name);
    let url = optional(&mut errors, "url", &body.url, validate_url);
    let secret = optional(&mut errors, "secret", &body.secret, validate_secret);
    let min_severity = optional(
        &mut errors,
        "min_severity",
        &body.min_severity,
        validate_severity,
    );
    let enabled = optional(&mut errors, "enabled", &body.enabled, validate_bool);
    errors.into_result()?;
    let secret_ciphertext = match secret {
        Some(s) => Some(keys(&state)?.seal(&s, id.as_bytes())),
        None => None,
    };
    let patch = ChannelPatch {
        name,
        config: url.map(|url| json!({ "url": url })),
        secret_ciphertext,
        min_severity,
        enabled,
    };
    channels::update(&state.pool, ws, id, &patch)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("channel"))
}

pub async fn delete(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if channels::delete(&state.pool, ws, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("channel"))
    }
}

#[derive(Serialize)]
pub struct TestResult {
    ok: bool,
    /// HTTP status from the receiver, when one answered.
    status_code: Option<u16>,
    /// Short error text on failure.
    error: Option<String>,
    delivery_id: Uuid,
}

/// Send a test event now (not through the outbox) and report what happened.
/// Works on disabled channels too, so they can be checked before enabling.
pub async fn test(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<TestResult>, ApiError> {
    let target = channels::target(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("channel"))?;
    keys(&state)?;
    let event = ChangeEvent::test(&state.alerting.public_url);
    let result = state.alerting.send(&target, &event).await;
    tracing::info!(
        channel_id = %id,
        channel_kind = target.kind,
        ok = result.is_ok(),
        status = result.as_ref().map_or_else(|e| e.status, |d| Some(d.status)),
        "test alert sent"
    );
    Ok(Json(match result {
        Ok(delivered) => TestResult {
            ok: true,
            status_code: Some(delivered.status),
            error: None,
            delivery_id: event.delivery_id,
        },
        Err(err) => TestResult {
            ok: false,
            status_code: err.status,
            error: Some(err.message),
            delivery_id: event.delivery_id,
        },
    }))
}

#[derive(Serialize)]
pub struct WatchChannels {
    channel_ids: Vec<Uuid>,
}

pub async fn watch_channels(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<WatchChannels>, ApiError> {
    channels::for_watch(&state.pool, ws, id)
        .await?
        .map(|channel_ids| Json(WatchChannels { channel_ids }))
        .ok_or_else(|| ApiError::not_found("watch"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetWatchChannels {
    channel_ids: Vec<Uuid>,
}

/// Replace the set of channels that alert for a watch.
pub async fn set_watch_channels(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Json(body): Json<SetWatchChannels>,
) -> Result<Json<WatchChannels>, ApiError> {
    if body.channel_ids.len() > MAX_CHANNELS_PER_WATCH {
        let mut errors = FieldErrors::default();
        errors.add(
            "channel_ids",
            format!("must have at most {MAX_CHANNELS_PER_WATCH} channels"),
        );
        errors.into_result()?;
    }
    match channels::set_for_watch(&state.pool, ws, id, &body.channel_ids).await? {
        Ok(channel_ids) => Ok(Json(WatchChannels { channel_ids })),
        Err(SetMappingError::WatchNotFound) => Err(ApiError::not_found("watch")),
        Err(SetMappingError::UnknownChannels(ids)) => {
            let mut errors = FieldErrors::default();
            let ids: Vec<String> = ids.iter().map(Uuid::to_string).collect();
            errors.add(
                "channel_ids",
                format!("unknown channel ids: {}", ids.join(", ")),
            );
            Err(errors.into_result().unwrap_err())
        }
    }
}

#[derive(Serialize)]
pub struct DeliveryList {
    items: Vec<Delivery>,
}

/// Alerts sent, pending, failed and dead for a change.
pub async fn change_deliveries(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<DeliveryList>, ApiError> {
    super::changes::ensure_exists(&state, ws, id).await?;
    let items = deliveries::for_change(&state.pool, ws, id).await?;
    Ok(Json(DeliveryList { items }))
}

fn keys(state: &AppState) -> Result<&crate::crypto::Keyring, ApiError> {
    state.alerting.keys.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "secret_key_missing",
            "LOOKOUT_SECRET_KEY is not set, so channel secrets cannot be stored or used",
        )
    })
}

fn required<T>(
    errors: &mut FieldErrors,
    field: &'static str,
    value: &Option<Value>,
    validate: impl FnOnce(&Value) -> Result<T, String>,
) -> Option<T> {
    match value {
        None | Some(Value::Null) => {
            errors.add(field, "is required");
            None
        }
        Some(v) => errors.check(field, validate(v)),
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

fn default_name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("Webhook to {h}")))
        .unwrap_or_else(|| "Webhook".into())
}

fn validate_kind(value: &Value) -> Result<String, String> {
    let kind = value.as_str().ok_or("must be a string")?;
    if KINDS.contains(&kind) {
        Ok(kind.to_owned())
    } else if matches!(kind, "slack" | "email") {
        Err(format!(
            "{kind} channels are not supported yet; use webhook"
        ))
    } else {
        Err("must be webhook".into())
    }
}

/// The secret itself never appears in a message.
fn validate_secret(value: &Value) -> Result<String, String> {
    let secret = value.as_str().ok_or("must be a string")?;
    let len = secret.chars().count();
    if !(MIN_SECRET_LEN..=MAX_SECRET_LEN).contains(&len) {
        return Err(format!(
            "must be between {MIN_SECRET_LEN} and {MAX_SECRET_LEN} characters"
        ));
    }
    if secret.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("must not contain whitespace or control characters".into());
    }
    Ok(secret.to_owned())
}

fn validate_severity(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .and_then(Severity::parse)
        .map(|s| s.as_str().to_owned())
        .ok_or_else(|| "must be one of none, low, medium, high, critical".into())
}

fn validate_bool(value: &Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| "must be true or false".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_rules() {
        assert_eq!(validate_kind(&json!("webhook")).unwrap(), "webhook");
        assert!(
            validate_kind(&json!("slack"))
                .unwrap_err()
                .contains("not supported yet")
        );
        assert!(validate_kind(&json!("sms")).is_err());
        assert!(validate_kind(&json!(1)).is_err());
    }

    #[test]
    fn secret_rules_never_echo_the_value() {
        assert!(validate_secret(&json!("0123456789abcdef")).is_ok());
        for bad in [
            "short-secret",
            "has a space in it ok",
            "tab\tseparated-secret",
        ] {
            let err = validate_secret(&json!(bad)).unwrap_err();
            assert!(!err.contains(bad), "{err}");
        }
        assert!(validate_secret(&json!("x".repeat(513))).is_err());
    }

    #[test]
    fn severity_rules() {
        assert_eq!(validate_severity(&json!("high")).unwrap(), "high");
        assert!(validate_severity(&json!("urgent")).is_err());
    }

    #[test]
    fn body_debug_hides_secret() {
        let body: ChannelBody =
            serde_json::from_value(json!({ "secret": "TOP-SECRET-VALUE-123" })).unwrap();
        assert!(!format!("{body:?}").contains("TOP-SECRET"));
    }
}
