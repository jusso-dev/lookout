//! `/api/v1/channels`, watch-channel mappings and change deliveries.
//!
//! Secrets are write-only: they are encrypted before they reach the
//! database and responses only say whether one is set (`secret_set`).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::AppState;
use super::access::Access;
use super::error::{ApiError, FieldErrors};
use super::etag;
use super::extract::{
    CursorParams, Json, Path, Query, page_size, parse_cursor, parse_timestamp_text_cursor,
};
use super::watches::{validate_name, validate_severity, validate_url};
use crate::alert::ChangeEvent;
use crate::db::WorkspaceId;
use crate::db::channels::{
    self, Channel, ChannelListPage, ChannelPatch, NewChannel, SetMappingError,
};
use crate::db::deliveries::{self, Delivery};
use crate::signals::Severity;

/// Channel kinds. A webhook has a URL and a signing secret; Slack, Teams and
/// Discord channels have an incoming webhook URL (stored encrypted, since it
/// is a credential); an email channel has a list of recipients (`to`) and uses
/// the server in `LOOKOUT_SMTP_URL`.
const KINDS: &[&str] = &["webhook", "slack", "teams", "discord", "email"];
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
    #[serde(default, deserialize_with = "present")]
    to: Option<Value>,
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
    pub items: Vec<Channel>,
    pub total: i64,
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
pub struct ListParams {
    pub cursor: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

pub async fn list(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<ListParams>,
) -> Result<Json<ChannelList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let has_cursor = params.cursor.as_deref().is_some_and(|c| !c.is_empty());
    if has_cursor && params.offset.is_some() {
        return Err(ApiError::bad_request(
            "invalid_query",
            "cursor and offset cannot be used together",
        ));
    }
    let page = if let Some(offset) = params.offset {
        ChannelListPage::Offset(i64::from(offset))
    } else {
        ChannelListPage::Cursor(parse_cursor(params.cursor.as_deref())?)
    };
    let (result, total) = channels::list(&state.pool, ws, page, limit).await?;
    Ok(Json(ChannelList {
        items: result.items,
        total,
        next_cursor: result.next_cursor.map(|c| c.encode()),
    }))
}

pub async fn create(
    State(state): State<AppState>,
    access: Access,
    Json(body): Json<ChannelBody>,
) -> Result<impl IntoResponse, ApiError> {
    let ws = access.workspace;
    let mut errors = FieldErrors::default();
    let kind = required(&mut errors, "kind", &body.kind, |v| {
        validate_kind(v, &state)
    });
    let min_severity = optional(
        &mut errors,
        "min_severity",
        &body.min_severity,
        validate_severity,
    );
    let enabled = optional(&mut errors, "enabled", &body.enabled, validate_bool);
    let settings = kind
        .as_deref()
        .map(|kind| Settings::read(&mut errors, kind, &body, true));
    let name = match &body.name {
        None | Some(Value::Null) => kind
            .as_deref()
            .zip(settings.as_ref())
            .map(|(k, s)| s.default_name(k)),
        Some(v) => errors.check("name", validate_name(v)),
    };
    errors.into_result()?;
    let settings = settings.unwrap_or_default();

    let id = Uuid::new_v4();
    let secret_ciphertext = match &settings.secret {
        Some(s) => Some(keys(&state)?.seal(s, id.as_bytes())),
        None => None,
    };
    let new = NewChannel {
        id,
        kind: kind.unwrap_or_default(),
        name: name.unwrap_or_default(),
        config: settings.config.unwrap_or_else(|| json!({})),
        secret_ciphertext,
        min_severity: min_severity.unwrap_or_else(|| Severity::None.as_str().into()),
        enabled: enabled.unwrap_or(true),
    };
    let channel = channels::create(&state.pool, ws, &new).await?;
    crate::db::audit::record(
        &state.pool,
        access.actor(),
        "channel.created",
        "channel",
        Some(channel.id),
        &json!({ "name": channel.name, "kind": channel.kind }),
    )
    .await?;
    let location = format!("/api/v1/channels/{}", channel.id);
    let tag = etag::channel(channel.id, channel.updated_at);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location), (header::ETAG, tag)],
        Json(channel),
    ))
}

/// Kind-specific fields from a create or patch body, validated. `config` is
/// the non-secret part stored and returned; `secret` is encrypted.
#[derive(Default)]
struct Settings {
    config: Option<Value>,
    secret: Option<String>,
}

impl Settings {
    fn read(errors: &mut FieldErrors, kind: &str, body: &ChannelBody, creating: bool) -> Self {
        fn need<T>(
            creating: bool,
            errors: &mut FieldErrors,
            field: &'static str,
            value: &Option<Value>,
            validate: impl FnOnce(&Value) -> Result<T, String>,
        ) -> Option<T> {
            if creating {
                required(errors, field, value, validate)
            } else {
                optional(errors, field, value, validate)
            }
        }
        let unused = |errors: &mut FieldErrors, field: &'static str, value: &Option<Value>| {
            if value.is_some() {
                errors.add(field, format!("is not used by {kind} channels"));
            }
        };
        match kind {
            "webhook" => {
                unused(errors, "to", &body.to);
                let url = need(creating, errors, "url", &body.url, validate_url);
                Self {
                    config: url.map(|url| json!({ "url": url })),
                    secret: need(creating, errors, "secret", &body.secret, validate_secret),
                }
            }
            "slack" | "teams" | "discord" => {
                unused(errors, "to", &body.to);
                unused(errors, "secret", &body.secret);
                let url = need(
                    creating,
                    errors,
                    "url",
                    &body.url,
                    validate_incoming_webhook_url,
                );
                Self {
                    config: url.as_ref().map(|u| json!({ "host": host_of(u) })),
                    secret: url,
                }
            }
            "email" => {
                unused(errors, "url", &body.url);
                unused(errors, "secret", &body.secret);
                let to = need(creating, errors, "to", &body.to, validate_recipients);
                Self {
                    config: to.map(|to| json!({ "to": to })),
                    secret: None,
                }
            }
            _ => Self::default(),
        }
    }

    fn default_name(&self, kind: &str) -> String {
        let config = self.config.as_ref();
        if let Some(url) = config.and_then(|c| c.get("url")).and_then(Value::as_str) {
            return default_name(url);
        }
        if let Some(first) = config
            .and_then(|c| c.get("to"))
            .and_then(|t| t.get(0))
            .and_then(Value::as_str)
        {
            return format!("Email to {first}");
        }
        match kind {
            "teams" => "Teams".into(),
            "discord" => "Discord".into(),
            _ => "Slack".into(),
        }
    }
}
pub async fn get(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let channel = channels::get(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("channel"))?;
    let tag = etag::channel(channel.id, channel.updated_at);
    Ok(([(header::ETAG, tag)], Json(channel)).into_response())
}

pub async fn update(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ChannelBody>,
) -> Result<Response, ApiError> {
    let ws = access.workspace;
    let mut tx = state.pool.begin().await?;
    let current = channels::lock(&mut tx, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("channel"))?;
    let current_etag = etag::channel(current.id, current.updated_at);
    etag::check_if_match(&headers, &current_etag)?;
    let mut errors = FieldErrors::default();
    if body.kind.is_some() {
        errors.add("kind", "cannot be changed; create a new channel instead");
    }
    let name = optional(&mut errors, "name", &body.name, validate_name);
    let settings = Settings::read(&mut errors, &current.kind, &body, false);
    let min_severity = optional(
        &mut errors,
        "min_severity",
        &body.min_severity,
        validate_severity,
    );
    let enabled = optional(&mut errors, "enabled", &body.enabled, validate_bool);
    errors.into_result()?;
    let secret_ciphertext = match settings.secret {
        Some(s) => Some(keys(&state)?.seal(&s, id.as_bytes())),
        None => None,
    };
    let patch = ChannelPatch {
        name,
        config: settings.config,
        secret_ciphertext,
        min_severity,
        enabled,
    };
    let updated = channels::update_on(&mut tx, ws, id, &patch)
        .await?
        .ok_or_else(|| ApiError::not_found("channel"))?;
    crate::db::audit::record(
        &mut *tx,
        access.actor(),
        "channel.updated",
        "channel",
        Some(id),
        &json!({ "name": updated.name, "kind": updated.kind, "enabled": updated.enabled }),
    )
    .await?;
    tx.commit().await?;
    let new_etag = etag::channel(updated.id, updated.updated_at);
    Ok(([(header::ETAG, new_etag)], Json(updated)).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    access: Access,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if channels::delete(&state.pool, access.workspace, id).await? {
        crate::db::audit::record(
            &state.pool,
            access.actor(),
            "channel.deleted",
            "channel",
            Some(id),
            &json!({}),
        )
        .await?;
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
    if target.secret_ciphertext.is_some() {
        keys(&state)?;
    }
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
    pub items: Vec<Delivery>,
    pub next_cursor: Option<String>,
}

/// Alerts sent, pending, failed and dead for a change.
pub async fn change_deliveries(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    Query(params): Query<CursorParams>,
) -> Result<Json<DeliveryList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_timestamp_text_cursor(params.cursor.as_deref())?;
    super::changes::ensure_exists(&state, ws, id).await?;
    let page = deliveries::for_change(&state.pool, ws, id, cursor, limit).await?;
    Ok(Json(DeliveryList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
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

fn validate_kind(value: &Value, state: &AppState) -> Result<String, String> {
    let kind = value.as_str().ok_or("must be a string")?;
    if !KINDS.contains(&kind) {
        return Err("must be webhook, slack, teams, discord or email".into());
    }
    if !state.alerting.supports(kind) {
        return Err(format!(
            "{kind} channels need LOOKOUT_SMTP_URL and LOOKOUT_SMTP_FROM to be set"
        ));
    }
    Ok(kind.to_owned())
}

/// An incoming webhook (Slack, Teams or Discord): https only. Any host is
/// accepted (compatible receivers and custom relays exist); the SSRF guard
/// still applies when sending.
fn validate_incoming_webhook_url(value: &Value) -> Result<String, String> {
    let url = validate_url(value)?;
    if !url.starts_with("https://") {
        return Err("must be an https URL".into());
    }
    Ok(url)
}

fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default()
}

fn validate_recipients(value: &Value) -> Result<Vec<String>, String> {
    let list: Vec<String> = value
        .as_array()
        .ok_or("must be an array of email addresses")?
        .iter()
        .map(|v| v.as_str().map(|s| s.trim().to_owned()))
        .collect::<Option<_>>()
        .ok_or("must be an array of email addresses")?;
    crate::alert::email::parse_recipients(&list)?;
    Ok(list)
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

fn validate_bool(value: &Value) -> Result<bool, String> {
    value
        .as_bool()
        .ok_or_else(|| "must be true or false".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_webhook_and_recipient_rules() {
        assert!(
            validate_incoming_webhook_url(&json!("https://hooks.slack.com/services/T/B/x")).is_ok()
        );
        assert!(
            validate_incoming_webhook_url(&json!(
                "https://discord.com/api/webhooks/123456789/token"
            ))
            .is_ok()
        );
        assert!(
            validate_incoming_webhook_url(&json!(
                "https://prod-00.eastus.logic.azure.com/workflows/abc"
            ))
            .is_ok()
        );
        assert!(validate_incoming_webhook_url(&json!("http://hooks.slack.com/x")).is_err());
        assert_eq!(
            validate_recipients(&json!([" ops@example.com "])).unwrap(),
            vec!["ops@example.com"]
        );
        assert!(validate_recipients(&json!(["nope"])).is_err());
        assert!(validate_recipients(&json!([])).is_err());
        assert!(validate_recipients(&json!("ops@example.com")).is_err());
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
