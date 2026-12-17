//! OpenAPI 3.1 specification generation (#121).
//!
//! Documents every public `/api/v1/*` route, request/response schema, security
//! scheme and RFC 9457 `ProblemDetails` error type. Internal endpoints such as
//! `/metrics` are intentionally excluded.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::LazyLock;

use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use utoipa::openapi::content::ContentBuilder;
use utoipa::openapi::response::ResponseBuilder;
use utoipa::openapi::security::{ApiKey, ApiKeyValue, HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::openapi::{Ref, RefOr};
use utoipa::{Modify, OpenApi, ToSchema};
use uuid::Uuid;

use super::error::{PROBLEM_BASE_URL, PROBLEM_TYPES, ProblemDetails};

static SPEC_JSON: LazyLock<String> = LazyLock::new(render_json);

/// Serve `GET /api/v1/openapi.json`.
pub async fn spec_json() -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json; charset=utf-8"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
        ],
        SPEC_JSON.as_str(),
    )
        .into_response()
}

/// The generated OpenAPI 3.1 document.
pub fn document() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

/// Deterministic, pretty-printed OpenAPI 3.1 JSON with trailing newline.
pub fn render_json() -> String {
    let value = serde_json::to_value(document()).expect("OpenAPI spec serialises");
    let canonical = canonicalize(value);
    let mut out = serde_json::to_string_pretty(&canonical).expect("canonical JSON");
    out.push('\n');
    out
}

fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> =
                map.into_iter().map(|(k, v)| (k, canonicalize(v))).collect();
            let mut out = serde_json::Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize).collect()),
        other => other,
    }
}

struct SecurityAndProblems;

impl Modify for SecurityAndProblems {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer_auth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("lk_...")
                    .description(Some(
                        "Workspace-scoped API token (`Authorization: Bearer lk_...`).",
                    ))
                    .build(),
            ),
        );
        components.add_security_scheme(
            "session_cookie",
            SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::with_description(
                "lookout_session",
                "HttpOnly session cookie set by `/api/v1/auth/login` or `/api/v1/auth/setup`.",
            ))),
        );
        components.add_security_scheme(
            "csrf_token",
            SecurityScheme::ApiKey(ApiKey::Header(ApiKeyValue::with_description(
                "X-CSRF-Token",
                "Required on unsafe methods (`POST`, `PUT`, `PATCH`, `DELETE`) when authenticating with `session_cookie`.",
            ))),
        );

        let mut desc = String::from(
            "Public HTTP API for Lookout (website change and defacement monitor).\n\n\
             ## Stability and deprecation policy\n\n\
             Within `/api/v1`, changes are strictly additive. Breaking changes move to `/api/v2` \
             with at least one minor release of overlap, signalled via `Deprecation`, `Sunset` and \
             `Link` response headers. See the full [API stability and deprecation policy]\
             (https://github.com/jusso-dev/lookout/blob/main/docs/api-stability.md).\n\n\
             ## Authentication\n\n\
             Protected endpoints accept either a Bearer API token (`Authorization: Bearer lk_...`) \
             or a browser session cookie (`lookout_session`). Unsafe methods authenticated with a \
             session cookie must also send the session's `X-CSRF-Token` header.\n\n\
             ## Concurrency and idempotency\n\n\
             Mutable resources (watches, alert channels and tags) return a strong `ETag` header. \
             Send `If-Match: \"<etag>\"` on `PATCH` requests for optimistic concurrency control \
             (`412 precondition_failed` on mismatch). Send `Idempotency-Key` on create endpoints \
             (`POST /watches`, `POST /channels`, `POST /tags`, `POST /workspaces`) to safely replay \
             retries for 24 hours (`Idempotency-Replayed: true`, or `409 idempotency_conflict` on \
             payload mismatch).\n\n\
             ## Live change feed (SSE)\n\n\
             `GET /api/v1/events` streams workspace changes as Server-Sent Events (`text/event-stream`) \
             with monotonic `id:` sequence numbers for `Last-Event-ID` resume, periodic heartbeats, \
             and per-token connection limits (`429 too_many_streams`).\n\n\
             ## Pagination\n\n\
             List endpoints support opaque cursor pagination (`?limit=&cursor=`) and return \
             `next_cursor` (`null` on the last page). Malformed or mismatched cursors return \
             `400 invalid_cursor`.\n\n\
             ## Errors (RFC 9457)\n\n\
             All non-2xx API responses use `Content-Type: application/problem+json` and carry \
             `type`, `title`, `status`, `detail`, `request_id`, `code`, and optional `details`.\n\n\
             | Status | Code | Type URI | Description |\n\
             | --- | --- | --- | --- |\n",
        );
        for p in PROBLEM_TYPES {
            desc.push_str(&format!(
                "| {} | `{}` | `{}{}` | {} |\n",
                p.status, p.code, PROBLEM_BASE_URL, p.code, p.description
            ));
        }
        openapi.info.description = Some(desc);

        // Ensure every operation documents the default RFC 9457 ProblemDetails
        // response so contract testers (Schemathesis) and generated clients
        // know all non-2xx error responses share the ProblemDetails envelope.
        let default_problem = ResponseBuilder::new()
            .description("RFC 9457 problem details error response")
            .content(
                super::error::PROBLEM_JSON,
                ContentBuilder::new()
                    .schema(Some(RefOr::Ref(Ref::from_schema_name("ProblemDetails"))))
                    .build(),
            )
            .build();
        for item in openapi.paths.paths.values_mut() {
            for op in [
                item.get.as_mut(),
                item.post.as_mut(),
                item.put.as_mut(),
                item.patch.as_mut(),
                item.delete.as_mut(),
            ]
            .into_iter()
            .flatten()
            {
                op.responses
                    .responses
                    .entry("default".to_owned())
                    .or_insert_with(|| RefOr::T(default_problem.clone()));
            }
        }
    }
}

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Lookout API",
        version = env!("CARGO_PKG_VERSION"),
        license(name = "MIT", identifier = "MIT")
    ),
    modifiers(&SecurityAndProblems),
    tags(
        (name = "Auth", description = "Session state, first-run setup, sign-in and sign-out"),
        (name = "Account", description = "Current user, sessions, workspaces, API tokens and workspace members"),
        (name = "Watches", description = "Monitored URLs, baselines, tags, channels and immediate checks"),
        (name = "Changes", description = "Detected changes, diffs, signals, review state and AI analysis"),
        (name = "Events", description = "Live Server-Sent Events change stream with Last-Event-ID resume"),
        (name = "Snapshots", description = "Stored snapshot metadata and sandboxed text bodies"),
        (name = "Channels", description = "Webhook, Slack, Teams, Discord and email alert channels"),
        (name = "Tags", description = "Coloured watch tags and accessible palette"),
        (name = "Storage & Retention", description = "Retention policies, storage usage and on-demand pruning"),
        (name = "Import & Export", description = "Workspace exports, Lookout/changedetection.io imports and bulk add"),
        (name = "Rules & Previews", description = "Defacement signal rules, filter preview and schedule preview"),
        (name = "AI", description = "Advisory AI configuration and daily budget status"),
        (name = "Meta", description = "OpenAPI specification")
    ),
    paths(
        // Meta
        op_openapi_json,
        // Auth
        op_auth_session,
        op_auth_setup,
        op_auth_login,
        op_auth_logout,
        op_auth_password_reset_request,
        op_auth_password_reset_confirm,
        op_auth_oidc_start,
        op_auth_oidc_callback,
        // Account
        op_me,
        op_me_password,
        op_me_sessions,
        op_me_session_delete,
        op_me_workspace,
        op_workspaces_create,
        op_tokens_list,
        op_tokens_create,
        op_tokens_revoke,
        op_members_list,
        op_members_add,
        op_members_update,
        op_members_remove,
        op_audit_list,
        // Watches
        op_watches_list,
        op_watches_create,
        op_watches_get,
        op_watches_update,
        op_watches_delete,
        op_watches_check,
        op_watches_baseline_set,
        op_watches_baseline_clear,
        op_watches_snapshots,
        op_watches_changes,
        op_watches_selector_suggestions,
        op_watches_channels_get,
        op_watches_channels_set,
        op_watches_tags_set,
        op_watches_retention,
        op_watches_storage,
        op_watches_bulk,
        // Channels
        op_channels_list,
        op_channels_create,
        op_channels_get,
        op_channels_update,
        op_channels_delete,
        op_channels_test,
        // Changes
        op_changes_list,
        op_changes_export,
        op_changes_get,
        op_changes_visual_diff,
        op_changes_review,
        op_changes_unreview,
        op_changes_deliveries,
        op_changes_analyse,
        // Events
        op_events_stream,
        // Snapshots
        op_snapshots_body,
        op_snapshots_screenshot,
        // Tags
        op_tags_list,
        op_tags_create,
        op_tags_update,
        op_tags_delete,
        // Storage & Retention
        op_storage_summary,
        op_settings_retention_get,
        op_settings_retention_put,
        op_admin_prune,
        // Import & Export
        op_export,
        op_import_lookout,
        op_import_changedetection,
        op_import_jobs_list,
        op_import_jobs_get,
        // Rules, Previews & AI
        op_rules_list,
        op_filters_preview,
        op_schedules_preview,
        op_ai_status,
    ),
    components(schemas(
        ProblemDetails,
        RoleSchema,
        AuthModeSchema,
        SeveritySchema,
        ComparisonSchema,
        UserSchema,
        WorkspaceRefSchema,
        WorkspaceSchema,
        SessionStateSchema,
        SetupRequest,
        LoginRequest,
        PasswordResetRequest,
        PasswordResetAcceptedSchema,
        PasswordResetConfirmRequest,
        MeSchema,
        PasswordRequest,
        SessionItemSchema,
        SessionListSchema,
        SwitchWorkspaceRequest,
        CreateWorkspaceRequest,
        ApiTokenSchema,
        TokenListSchema,
        CreateTokenRequest,
        CreatedTokenSchema,
        MemberSchema,
        MemberListSchema,
        AddMemberRequest,
        UpdateMemberRoleRequest,
        AuditEntrySchema,
        AuditListSchema,
        TagRefSchema,
        TriggerRulesSchema,
        RequestOptionsSchema,
        RequestInputSchema,
        ActiveHoursSchema,
        ScheduleSpecSchema,
        WatchSchema,
        WatchListSchema,
        WatchCreateRequest,
        WatchUpdateRequest,
        SetBaselineRequest,
        SetWatchTagsRequest,
        SetWatchChannelsRequest,
        WatchChannelsSchema,
        SignalSchema,
        ChangeSummarySchema,
        ChangeDetailSchema,
        ChangeListSchema,
        SnapshotSchema,
        SnapshotListSchema,
        ChannelSchema,
        ChannelListSchema,
        ChannelCreateRequest,
        ChannelUpdateRequest,
        ChannelTestResultSchema,
        DeliverySchema,
        DeliveryListSchema,
        TagSchema,
        PaletteColourSchema,
        TagListSchema,
        TagRequest,
        RuleInfoSchema,
        RuleWeightSchema,
        RuleListSchema,
        FilterPreviewRequest,
        FilterMatchesSchema,
        FilterPreviewResponse,
        SchedulePreviewRequest,
        SchedulePreviewResponse,
        AiStatusSchema,
        SelectorSuggestionsRequest,
        ValidatedSuggestionSchema,
        SelectorSuggestionsResponseSchema,
        RetentionPolicySchema,
        RetentionOverridesSchema,
        RetentionResolvedSchema,
        WatchRetentionSchema,
        PruneReportSchema,
        RetentionSettingsSchema,
        StorageUsageSchema,
        WatchStorageUsageSchema,
        StorageSummarySchema,
        BulkRequest,
        ImportSummarySchema,
        ImportItemSchema,
        ImportReportBodySchema,
        ImportJobSummarySchema,
        ImportJobListSchema,
        ImportReportSchema,
    ))
)]
pub struct ApiDoc;

// =============================================================================
// Component Schemas
// =============================================================================

#[derive(Serialize, ToSchema)]
#[schema(as = Role)]
#[serde(rename_all = "lowercase")]
enum RoleSchema {
    Viewer,
    Editor,
    Owner,
}

#[derive(Serialize, ToSchema)]
#[schema(as = AuthMode)]
#[serde(rename_all = "lowercase")]
enum AuthModeSchema {
    Password,
    Oidc,
    None,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Severity)]
#[serde(rename_all = "lowercase")]
enum SeveritySchema {
    None,
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Comparison)]
#[serde(rename_all = "lowercase")]
enum ComparisonSchema {
    Previous,
    Baseline,
}

#[derive(Serialize, ToSchema)]
#[schema(as = User)]
struct UserSchema {
    id: Uuid,
    email: String,
    display_name: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = WorkspaceRef)]
struct WorkspaceRefSchema {
    id: Uuid,
    name: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Workspace)]
struct WorkspaceSchema {
    id: Uuid,
    name: String,
    role: RoleSchema,
}

#[derive(Serialize, ToSchema)]
#[schema(as = SessionState)]
struct SessionStateSchema {
    authenticated: bool,
    auth_mode: AuthModeSchema,
    setup_required: bool,
    password_reset_enabled: bool,
    oidc_enabled: bool,
    oidc_provider_name: Option<String>,
    user: Option<UserSchema>,
    workspace: Option<WorkspaceRefSchema>,
    role: Option<RoleSchema>,
    csrf_token: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct PasswordResetRequest {
    email: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = PasswordResetAccepted)]
struct PasswordResetAcceptedSchema {
    message: String,
}

#[derive(Serialize, ToSchema)]
struct PasswordResetConfirmRequest {
    token: String,
    new_password: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = AuditEntry)]
struct AuditEntrySchema {
    id: Uuid,
    workspace_id: Option<Uuid>,
    actor_id: Option<Uuid>,
    actor_email: Option<String>,
    action: String,
    target_type: String,
    target_id: Option<Uuid>,
    ip: Option<String>,
    details: Value,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = AuditList)]
struct AuditListSchema {
    items: Vec<AuditEntrySchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct SetupRequest {
    email: String,
    password: String,
    display_name: Option<String>,
    workspace_name: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Me)]
struct MeSchema {
    auth_mode: AuthModeSchema,
    user: Option<UserSchema>,
    workspace: WorkspaceRefSchema,
    role: RoleSchema,
    workspaces: Vec<WorkspaceSchema>,
}

#[derive(Serialize, ToSchema)]
struct PasswordRequest {
    current_password: String,
    new_password: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = SessionItem)]
struct SessionItemSchema {
    id: Uuid,
    ip: Option<String>,
    user_agent: Option<String>,
    created_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    current: bool,
}

#[derive(Serialize, ToSchema)]
#[schema(as = SessionList)]
struct SessionListSchema {
    items: Vec<SessionItemSchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct SwitchWorkspaceRequest {
    workspace_id: Uuid,
}

#[derive(Serialize, ToSchema)]
struct CreateWorkspaceRequest {
    name: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ApiToken)]
struct ApiTokenSchema {
    id: Uuid,
    name: String,
    prefix: String,
    role: RoleSchema,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = TokenList)]
struct TokenListSchema {
    items: Vec<ApiTokenSchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct CreateTokenRequest {
    name: String,
    role: Option<RoleSchema>,
    expires_in_days: Option<u32>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = CreatedToken)]
struct CreatedTokenSchema {
    id: Uuid,
    name: String,
    prefix: String,
    role: RoleSchema,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
    expires_at: Option<DateTime<Utc>>,
    revoked_at: Option<DateTime<Utc>>,
    /// Full secret token, returned once at creation.
    secret: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Member)]
struct MemberSchema {
    user_id: Uuid,
    email: String,
    display_name: String,
    role: RoleSchema,
    joined_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = MemberList)]
struct MemberListSchema {
    items: Vec<MemberSchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct AddMemberRequest {
    email: String,
    role: RoleSchema,
    display_name: Option<String>,
    password: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct UpdateMemberRoleRequest {
    role: RoleSchema,
}

#[derive(Serialize, ToSchema)]
#[schema(as = TagRef)]
struct TagRefSchema {
    id: Uuid,
    name: String,
    colour: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = TriggerRules)]
struct TriggerRulesSchema {
    appears: Option<Vec<String>>,
    disappears: Option<Vec<String>>,
    regex: Option<Vec<String>>,
    min_change_percent: Option<f64>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RequestOptions)]
struct RequestOptionsSchema {
    method: String,
    user_agent: Option<String>,
    timeout_secs: Option<u32>,
    header_names: Vec<String>,
    body_set: bool,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RequestInput)]
struct RequestInputSchema {
    method: Option<String>,
    headers: Option<BTreeMap<String, Option<String>>>,
    body: Option<String>,
    user_agent: Option<String>,
    timeout_secs: Option<u32>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ActiveHours)]
struct ActiveHoursSchema {
    start: String,
    end: String,
    days: Vec<u8>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ScheduleSpec)]
struct ScheduleSpecSchema {
    kind: Option<String>,
    cron: Option<String>,
    timezone: Option<String>,
    active_hours: Option<ActiveHoursSchema>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Watch)]
struct WatchSchema {
    id: Uuid,
    name: String,
    url: String,
    interval_secs: i32,
    enabled: bool,
    include_selectors: Vec<String>,
    exclude_selectors: Vec<String>,
    ignore_selectors: Vec<String>,
    severity_overrides: BTreeMap<String, SeveritySchema>,
    script_allowlist: Vec<String>,
    ignore_robots: bool,
    alert_min_severity: Option<SeveritySchema>,
    ai_enabled: bool,
    extract_mode: String,
    json_path: Option<String>,
    ignore_text: Vec<String>,
    ignore_regex: Vec<String>,
    ignore_whitespace: bool,
    ignore_case: bool,
    trigger_rules: TriggerRulesSchema,
    request: RequestOptionsSchema,
    schedule: ScheduleSpecSchema,
    retention_days: Option<i32>,
    retention_snapshots: Option<i32>,
    render_mode: String,
    viewport_width: i32,
    viewport_height: i32,
    wait_until: String,
    visual_threshold_pct: f32,
    mask_selectors: Vec<String>,
    baseline_snapshot_id: Option<Uuid>,
    last_checked_at: Option<DateTime<Utc>>,
    next_check_at: DateTime<Utc>,
    last_changed_at: Option<DateTime<Utc>>,
    consecutive_failures: i32,
    last_error: Option<String>,
    last_render_fallback_reason: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    include_empty_checks: i32,
    selector_warning: bool,
    unreviewed_count: i64,
    tags: Vec<TagRefSchema>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = WatchList)]
struct WatchListSchema {
    items: Vec<WatchSchema>,
    total: i64,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct WatchCreateRequest {
    name: Option<String>,
    url: String,
    interval_secs: i32,
    enabled: Option<bool>,
    include_selectors: Option<Vec<String>>,
    exclude_selectors: Option<Vec<String>>,
    ignore_selectors: Option<Vec<String>>,
    severity_overrides: Option<BTreeMap<String, SeveritySchema>>,
    script_allowlist: Option<Vec<String>>,
    ignore_robots: Option<bool>,
    alert_min_severity: Option<SeveritySchema>,
    ai_enabled: Option<bool>,
    extract_mode: Option<String>,
    json_path: Option<String>,
    ignore_text: Option<Vec<String>>,
    ignore_regex: Option<Vec<String>>,
    ignore_whitespace: Option<bool>,
    ignore_case: Option<bool>,
    trigger_rules: Option<TriggerRulesSchema>,
    request: Option<RequestInputSchema>,
    schedule: Option<ScheduleSpecSchema>,
    retention_days: Option<i32>,
    retention_snapshots: Option<i32>,
    render_mode: Option<String>,
    viewport_width: Option<i32>,
    viewport_height: Option<i32>,
    wait_until: Option<String>,
    visual_threshold_pct: Option<f32>,
    mask_selectors: Option<Vec<String>>,
}

#[derive(Serialize, ToSchema)]
struct WatchUpdateRequest {
    name: Option<String>,
    url: Option<String>,
    interval_secs: Option<i32>,
    enabled: Option<bool>,
    include_selectors: Option<Vec<String>>,
    exclude_selectors: Option<Vec<String>>,
    ignore_selectors: Option<Vec<String>>,
    severity_overrides: Option<BTreeMap<String, SeveritySchema>>,
    script_allowlist: Option<Vec<String>>,
    ignore_robots: Option<bool>,
    alert_min_severity: Option<SeveritySchema>,
    ai_enabled: Option<bool>,
    extract_mode: Option<String>,
    json_path: Option<String>,
    ignore_text: Option<Vec<String>>,
    ignore_regex: Option<Vec<String>>,
    ignore_whitespace: Option<bool>,
    ignore_case: Option<bool>,
    trigger_rules: Option<TriggerRulesSchema>,
    request: Option<RequestInputSchema>,
    schedule: Option<ScheduleSpecSchema>,
    retention_days: Option<i32>,
    retention_snapshots: Option<i32>,
    render_mode: Option<String>,
    viewport_width: Option<i32>,
    viewport_height: Option<i32>,
    wait_until: Option<String>,
    visual_threshold_pct: Option<f32>,
    mask_selectors: Option<Vec<String>>,
}

#[derive(Serialize, ToSchema)]
struct SetBaselineRequest {
    snapshot_id: Uuid,
}

#[derive(Serialize, ToSchema)]
struct SetWatchTagsRequest {
    tag_ids: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
struct SetWatchChannelsRequest {
    channel_ids: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = WatchChannels)]
struct WatchChannelsSchema {
    channel_ids: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Signal)]
struct SignalSchema {
    rule_id: String,
    severity: SeveritySchema,
    message: String,
    details: Value,
    compared_to: ComparisonSchema,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ChangeSummary)]
struct ChangeSummarySchema {
    id: Uuid,
    watch_id: Uuid,
    watch_name: String,
    watch_url: String,
    created_at: DateTime<Utc>,
    severity: SeveritySchema,
    signal_count: i32,
    added_lines: i32,
    removed_lines: i32,
    reviewed_at: Option<DateTime<Utc>>,
    ai_status: Option<String>,
    ai_verdict: Option<String>,
    visual_change_pct: Option<f32>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ChangeDetail)]
struct ChangeDetailSchema {
    id: Uuid,
    watch_id: Uuid,
    watch_name: String,
    watch_url: String,
    created_at: DateTime<Utc>,
    from_snapshot_id: Uuid,
    to_snapshot_id: Uuid,
    from_fetched_at: DateTime<Utc>,
    to_fetched_at: DateTime<Utc>,
    diff: String,
    added_lines: i32,
    removed_lines: i32,
    signals: Vec<SignalSchema>,
    severity: SeveritySchema,
    visual_change_pct: Option<f32>,
    has_visual_diff: bool,
    from_has_screenshot: bool,
    to_has_screenshot: bool,
    to_render_mode: String,
    to_render_fallback_reason: Option<String>,
    watch_render_mode: String,
    ai_status: Option<String>,
    ai_summary: Option<String>,
    ai_verdict: Option<String>,
    ai_confidence: Option<f32>,
    ai_reasons: Option<Vec<String>>,
    ai_model: Option<String>,
    ai_prompt_version: Option<String>,
    ai_latency_ms: Option<i32>,
    ai_tokens_in: Option<i32>,
    ai_tokens_out: Option<i32>,
    ai_error: Option<String>,
    ai_analysed_at: Option<DateTime<Utc>>,
    reviewed_at: Option<DateTime<Utc>>,
    prev_id: Option<Uuid>,
    next_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ChangeList)]
struct ChangeListSchema {
    items: Vec<ChangeSummarySchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Snapshot)]
struct SnapshotSchema {
    id: Uuid,
    watch_id: Uuid,
    fetched_at: DateTime<Utc>,
    status_code: Option<i32>,
    final_url: Option<String>,
    content_type: Option<String>,
    content_hash: Option<String>,
    truncated: bool,
    error: Option<String>,
    duration_ms: i32,
    render_mode: String,
    has_screenshot: bool,
    render_fallback_reason: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = SnapshotList)]
struct SnapshotListSchema {
    items: Vec<SnapshotSchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Channel)]
struct ChannelSchema {
    id: Uuid,
    kind: String,
    name: String,
    config: Value,
    min_severity: SeveritySchema,
    enabled: bool,
    secret_set: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ChannelList)]
struct ChannelListSchema {
    items: Vec<ChannelSchema>,
    total: i64,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
struct ChannelCreateRequest {
    kind: String,
    name: Option<String>,
    url: Option<String>,
    secret: Option<String>,
    to: Option<Vec<String>>,
    min_severity: Option<SeveritySchema>,
    enabled: Option<bool>,
}

#[derive(Serialize, ToSchema)]
struct ChannelUpdateRequest {
    name: Option<String>,
    url: Option<String>,
    secret: Option<String>,
    to: Option<Vec<String>>,
    min_severity: Option<SeveritySchema>,
    enabled: Option<bool>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ChannelTestResult)]
struct ChannelTestResultSchema {
    ok: bool,
    status_code: Option<u16>,
    error: Option<String>,
    delivery_id: Uuid,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Delivery)]
struct DeliverySchema {
    id: Uuid,
    change_id: Uuid,
    channel_id: Uuid,
    channel_name: String,
    channel_kind: String,
    status: String,
    attempts: i32,
    next_attempt_at: Option<DateTime<Utc>>,
    digest_id: Option<Uuid>,
    last_status_code: Option<i32>,
    last_error: Option<String>,
    created_at: DateTime<Utc>,
    sent_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = DeliveryList)]
struct DeliveryListSchema {
    items: Vec<DeliverySchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Tag)]
struct TagSchema {
    id: Uuid,
    name: String,
    colour: String,
    created_at: DateTime<Utc>,
    watch_count: i64,
}

#[derive(Serialize, ToSchema)]
#[schema(as = PaletteColour)]
struct PaletteColourSchema {
    name: String,
    hex: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = TagList)]
struct TagListSchema {
    items: Vec<TagSchema>,
    next_cursor: Option<String>,
    palette: Vec<PaletteColourSchema>,
}

#[derive(Serialize, ToSchema)]
struct TagRequest {
    name: Option<String>,
    colour: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RuleInfo)]
struct RuleInfoSchema {
    id: String,
    description: String,
    default_severity: SeveritySchema,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RuleWeight)]
struct RuleWeightSchema {
    severity: SeveritySchema,
    points: u32,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RuleList)]
struct RuleListSchema {
    items: Vec<RuleInfoSchema>,
    weights: Vec<RuleWeightSchema>,
}

#[derive(Serialize, ToSchema)]
struct FilterPreviewRequest {
    url: String,
    include_selectors: Option<Vec<String>>,
    exclude_selectors: Option<Vec<String>>,
    ignore_selectors: Option<Vec<String>>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = FilterMatches)]
struct FilterMatchesSchema {
    include_selectors: Vec<usize>,
    exclude_selectors: Vec<usize>,
    ignore_selectors: Vec<usize>,
}

#[derive(Serialize, ToSchema)]
struct FilterPreviewResponse {
    text: String,
    warnings: Vec<String>,
    matches: FilterMatchesSchema,
    final_url: String,
    status_code: u16,
}

#[derive(Serialize, ToSchema)]
struct SchedulePreviewRequest {
    schedule: Option<ScheduleSpecSchema>,
    interval_secs: Option<i32>,
}

#[derive(Serialize, ToSchema)]
struct SchedulePreviewResponse {
    schedule: ScheduleSpecSchema,
    description: Option<String>,
    next_runs: Vec<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = AiStatus)]
struct AiStatusSchema {
    enabled: bool,
    provider: String,
    model: Option<String>,
    prompt_version: String,
    daily_call_budget: u32,
    calls_today: i64,
    tokens_today: i64,
    budget_remaining: i64,
    budget_exhausted: bool,
    resets_at: DateTime<Utc>,
}

#[derive(Serialize, ToSchema)]
struct SelectorSuggestionsRequest {
    change_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ValidatedSuggestion)]
struct ValidatedSuggestionSchema {
    selector: String,
    reason: String,
    match_count: usize,
    preview: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = SelectorSuggestionsResponse)]
struct SelectorSuggestionsResponseSchema {
    change_id: Uuid,
    suggestions: Vec<ValidatedSuggestionSchema>,
    dropped: usize,
    model: String,
    prompt_version: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RetentionPolicy)]
struct RetentionPolicySchema {
    days: u32,
    snapshots: u32,
    errors_days: u32,
    deliveries_days: u32,
    audit_days: u32,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RetentionOverrides)]
struct RetentionOverridesSchema {
    days: Option<u32>,
    snapshots: Option<u32>,
    errors_days: Option<u32>,
    deliveries_days: Option<u32>,
    audit_days: Option<u32>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RetentionResolved)]
struct RetentionResolvedSchema {
    value: u32,
    source: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = WatchRetention)]
struct WatchRetentionSchema {
    days: RetentionResolvedSchema,
    snapshots: RetentionResolvedSchema,
    errors_days: RetentionResolvedSchema,
    summary: String,
}

#[derive(Serialize, ToSchema)]
#[schema(as = PruneReport)]
struct PruneReportSchema {
    dry_run: bool,
    changes: i64,
    snapshots: i64,
    error_snapshots: i64,
    deliveries: i64,
    audit_entries: i64,
    bytes: i64,
    started_at: Option<DateTime<Utc>>,
    duration_ms: i64,
}

#[derive(Serialize, ToSchema)]
#[schema(as = RetentionSettings)]
struct RetentionSettingsSchema {
    effective: RetentionPolicySchema,
    overrides: RetentionOverridesSchema,
    defaults: RetentionPolicySchema,
    last_prune: Option<PruneReportSchema>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = StorageUsage)]
struct StorageUsageSchema {
    snapshots: i64,
    snapshot_bytes: i64,
    changes: i64,
    change_bytes: i64,
    deliveries: i64,
    total_bytes: i64,
}

#[derive(Serialize, ToSchema)]
#[schema(as = WatchStorageUsage)]
struct WatchStorageUsageSchema {
    watch_id: Uuid,
    name: String,
    url: String,
    snapshots: i64,
    snapshot_bytes: i64,
    changes: i64,
    change_bytes: i64,
    deliveries: i64,
    total_bytes: i64,
}

#[derive(Serialize, ToSchema)]
#[schema(as = StorageSummary)]
struct StorageSummarySchema {
    total: StorageUsageSchema,
    database_bytes: Option<i64>,
    top_watches: Vec<WatchStorageUsageSchema>,
}

#[derive(Serialize, ToSchema)]
struct BulkRequest {
    format: Option<String>,
    content: String,
    interval_secs: Option<i32>,
    tags: Option<Vec<String>>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ImportSummary)]
struct ImportSummarySchema {
    total: usize,
    mapped: usize,
    mapped_with_changes: usize,
    skipped: usize,
    created: usize,
    overwritten: usize,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ImportItem)]
struct ImportItemSchema {
    kind: String,
    index: usize,
    name: String,
    url: Option<String>,
    status: String,
    action: String,
    reasons: Vec<String>,
    id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ImportReportBody)]
struct ImportReportBodySchema {
    warnings: Vec<String>,
    items: Vec<ImportItemSchema>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ImportJobSummary)]
struct ImportJobSummarySchema {
    id: Uuid,
    source: String,
    dry_run: bool,
    conflict_policy: String,
    created_at: DateTime<Utc>,
    summary: ImportSummarySchema,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ImportJobList)]
struct ImportJobListSchema {
    items: Vec<ImportJobSummarySchema>,
    next_cursor: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[schema(as = ImportReport)]
struct ImportReportSchema {
    id: Uuid,
    source: String,
    dry_run: bool,
    conflict_policy: String,
    created_at: DateTime<Utc>,
    summary: ImportSummarySchema,
    report: ImportReportBodySchema,
}

// =============================================================================
// Path Operations
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v1/openapi.json",
    tag = "Meta",
    summary = "OpenAPI 3.1 specification",
    description = "Returns the OpenAPI 3.1 JSON document for the Lookout public API when LOOKOUT_API_DOCS_ENABLED=true.",
    responses(
        (status = 200, description = "OpenAPI 3.1 document", content_type = "application/json", body = Value),
        (status = 404, description = "API docs are disabled", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_openapi_json() {}

// --- Auth ---

#[utoipa::path(
    get,
    path = "/api/v1/auth/session",
    tag = "Auth",
    summary = "Read current session state",
    responses(
        (status = 200, description = "Session state", body = SessionStateSchema),
    )
)]
fn op_auth_session() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/setup",
    tag = "Auth",
    summary = "Complete first-run owner setup",
    request_body = SetupRequest,
    responses(
        (status = 200, description = "Owner created and signed in", body = SessionStateSchema),
        (status = 400, description = "Validation failed or auth disabled", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Setup already completed", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_setup() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    tag = "Auth",
    summary = "Sign in with email and password",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Signed in", body = SessionStateSchema),
        (status = 400, description = "Auth disabled or invalid JSON", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Invalid credentials", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Account has no workspace", content_type = "application/problem+json", body = ProblemDetails),
        (status = 429, description = "Too many attempts", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_login() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    tag = "Auth",
    summary = "Sign out and clear session cookie",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    responses(
        (status = 204, description = "Signed out"),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "CSRF verification failed", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_logout() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/password-reset/request",
    tag = "Auth",
    summary = "Request a password reset email",
    description = "Sends a single-use expiring password reset link when SMTP is configured. Always returns 202 to avoid enumerating accounts.",
    request_body = PasswordResetRequest,
    responses(
        (status = 202, description = "Reset request accepted", body = PasswordResetAcceptedSchema),
        (status = 400, description = "Validation failed, password sign-in disabled, or SMTP not configured", content_type = "application/problem+json", body = ProblemDetails),
        (status = 429, description = "Too many reset requests", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_password_reset_request() {}

#[utoipa::path(
    post,
    path = "/api/v1/auth/password-reset/confirm",
    tag = "Auth",
    summary = "Confirm a password reset with a single-use token",
    description = "Consumes a single-use reset token, updates the password, revokes all active sessions and lifts any login lockout.",
    request_body = PasswordResetConfirmRequest,
    responses(
        (status = 204, description = "Password reset completed"),
        (status = 400, description = "Validation failed or invalid/expired reset token", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_password_reset_confirm() {}

#[utoipa::path(
    get,
    path = "/api/v1/auth/oidc/start",
    tag = "Auth",
    summary = "Start OpenID Connect Authorization Code + PKCE sign-in",
    params(
        ("next" = Option<String>, Query, description = "Safe relative in-app path to redirect to after sign-in"),
    ),
    responses(
        (status = 302, description = "Redirect to the identity provider authorisation endpoint"),
        (status = 400, description = "OIDC or auth disabled", content_type = "application/problem+json", body = ProblemDetails),
        (status = 502, description = "Could not contact identity provider", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_oidc_start() {}

#[utoipa::path(
    get,
    path = "/api/v1/auth/oidc/callback",
    tag = "Auth",
    summary = "Complete OpenID Connect Authorization Code + PKCE sign-in",
    params(
        ("code" = Option<String>, Query, description = "Authorisation code from the identity provider"),
        ("state" = Option<String>, Query, description = "Opaque CSRF state parameter"),
        ("error" = Option<String>, Query, description = "Optional error code returned by the provider"),
    ),
    responses(
        (status = 302, description = "Redirect to the application with a session cookie, or to /login with an error code"),
        (status = 400, description = "OIDC or auth disabled", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_auth_oidc_callback() {}

#[utoipa::path(
    get,
    path = "/api/v1/audit",
    tag = "Account",
    summary = "List workspace audit log entries (owner only)",
    description = "Returns workspace-scoped audit entries newest first with keyset cursor pagination. Instance admins (owners of the Default workspace) also see instance-wide entries.",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("action" = Option<String>, Query, description = "Exact action name (for example `auth.login`, `watch.deleted`)"),
        ("actor_id" = Option<Uuid>, Query, description = "Filter by acting user UUID"),
        ("target_type" = Option<String>, Query, description = "Filter by target type (for example `watch`, `member`, `api_token`, `user`, `channel`, `instance`)"),
        ("target_id" = Option<Uuid>, Query, description = "Filter by target UUID"),
        ("since" = Option<DateTime<Utc>>, Query, description = "Include entries at or after this RFC 3339 timestamp"),
        ("until" = Option<DateTime<Utc>>, Query, description = "Include entries at or before this RFC 3339 timestamp"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated audit entries", body = AuditListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Owner role required", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_audit_list() {}

// --- Account ---

#[utoipa::path(
    get,
    path = "/api/v1/me",
    tag = "Account",
    summary = "Current user and workspaces",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Caller profile and workspace list", body = MeSchema),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_me() {}

#[utoipa::path(
    post,
    path = "/api/v1/me/password",
    tag = "Account",
    summary = "Change current user password",
    security(("session_cookie" = [], "csrf_token" = [])),
    request_body = PasswordRequest,
    responses(
        (status = 204, description = "Password updated"),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Session required or CSRF failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Password changed concurrently", content_type = "application/problem+json", body = ProblemDetails),
        (status = 429, description = "Too many attempts", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_me_password() {}

#[utoipa::path(
    get,
    path = "/api/v1/me/sessions",
    tag = "Account",
    summary = "List active sessions",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated active sessions", body = SessionListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_me_sessions() {}

#[utoipa::path(
    delete,
    path = "/api/v1/me/sessions/{id}",
    tag = "Account",
    summary = "Revoke an active session",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Session ID")),
    responses(
        (status = 204, description = "Session revoked"),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Session not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_me_session_delete() {}

#[utoipa::path(
    post,
    path = "/api/v1/me/workspace",
    tag = "Account",
    summary = "Switch active workspace for current session",
    security(("session_cookie" = [], "csrf_token" = [])),
    request_body = SwitchWorkspaceRequest,
    responses(
        (status = 200, description = "Updated session state", body = SessionStateSchema),
        (status = 400, description = "Not a browser session", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Workspace not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_me_workspace() {}

#[utoipa::path(
    post,
    path = "/api/v1/workspaces",
    tag = "Account",
    summary = "Create a new workspace",
    security(("session_cookie" = [], "csrf_token" = [])),
    params(
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (1-255 printable ASCII chars) for 24-hour create replay"),
    ),
    request_body = CreateWorkspaceRequest,
    responses(
        (status = 201, description = "Workspace created", body = WorkspaceSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Owner session required", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Idempotency key conflict", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_workspaces_create() {}

#[utoipa::path(
    get,
    path = "/api/v1/tokens",
    tag = "Account",
    summary = "List API tokens",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated API tokens", body = TokenListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tokens_list() {}

#[utoipa::path(
    post,
    path = "/api/v1/tokens",
    tag = "Account",
    summary = "Create an API token",
    security(("session_cookie" = [], "csrf_token" = [])),
    request_body = CreateTokenRequest,
    responses(
        (status = 201, description = "Created token with one-time secret", body = CreatedTokenSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Session required", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tokens_create() {}

#[utoipa::path(
    delete,
    path = "/api/v1/tokens/{id}",
    tag = "Account",
    summary = "Revoke an API token",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Token ID")),
    responses(
        (status = 204, description = "Token revoked"),
        (status = 404, description = "Token not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tokens_revoke() {}

#[utoipa::path(
    get,
    path = "/api/v1/members",
    tag = "Account",
    summary = "List workspace members",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated workspace members", body = MemberListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_members_list() {}

#[utoipa::path(
    post,
    path = "/api/v1/members",
    tag = "Account",
    summary = "Add a member to the workspace",
    security(("session_cookie" = [], "csrf_token" = [])),
    request_body = AddMemberRequest,
    responses(
        (status = 201, description = "Member added", body = MemberSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Owner session required", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Already a member", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_members_add() {}

#[utoipa::path(
    patch,
    path = "/api/v1/members/{id}",
    tag = "Account",
    summary = "Update a workspace member's role",
    security(("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Member user ID")),
    request_body = UpdateMemberRoleRequest,
    responses(
        (status = 200, description = "Updated member", body = MemberSchema),
        (status = 403, description = "Owner session required", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Member not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Cannot demote the last owner", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_members_update() {}

#[utoipa::path(
    delete,
    path = "/api/v1/members/{id}",
    tag = "Account",
    summary = "Remove a member from the workspace",
    security(("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Member user ID")),
    responses(
        (status = 204, description = "Member removed"),
        (status = 403, description = "Owner session required", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Member not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Cannot remove the last owner", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_members_remove() {}

// --- Watches ---

#[utoipa::path(
    get,
    path = "/api/v1/watches",
    tag = "Watches",
    summary = "List watches",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page (cannot be combined with offset)"),
        ("offset" = Option<u32>, Query, description = "Legacy offset pagination (cannot be combined with cursor)"),
        ("tag" = Option<Uuid>, Query, description = "Filter to watches carrying this tag ID"),
        ("enabled" = Option<bool>, Query, description = "Filter by enabled state (`true` or `false`)"),
        ("q" = Option<String>, Query, description = "Case-insensitive substring search on watch name or URL"),
        ("selector_warning" = Option<bool>, Query, description = "Filter by selector warning state (`true` or `false`)"),
        ("sort" = Option<String>, Query, description = "Sort field: `created_at` (default), `name`, `last_checked_at`, or `next_check_at`"),
        ("order" = Option<String>, Query, description = "Sort direction: `desc` (default) or `asc`"),
    ),
    responses(
        (status = 200, description = "Paginated watches", body = WatchListSchema),
        (status = 400, description = "Invalid query parameter or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_list() {}

#[utoipa::path(
    post,
    path = "/api/v1/watches",
    tag = "Watches",
    summary = "Create a watch",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (1-255 printable ASCII chars) for 24-hour create replay"),
    ),
    request_body = WatchCreateRequest,
    responses(
        (status = 201, description = "Watch created (returns Location and strong ETag)", body = WatchSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Editor role required", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Idempotency key conflict", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_create() {}

#[utoipa::path(
    get,
    path = "/api/v1/watches/{id}",
    tag = "Watches",
    summary = "Get a watch",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 200, description = "Watch (includes strong ETag header)", body = WatchSchema),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_get() {}

#[utoipa::path(
    patch,
    path = "/api/v1/watches/{id}",
    tag = "Watches",
    summary = "Update a watch",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("id" = Uuid, Path, description = "Watch ID"),
        ("If-Match" = Option<String>, Header, description = "Optional strong ETag for optimistic concurrency control"),
    ),
    request_body = WatchUpdateRequest,
    responses(
        (status = 200, description = "Updated watch (returns new ETag)", body = WatchSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 412, description = "Precondition failed (If-Match ETag mismatch)", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_update() {}

#[utoipa::path(
    delete,
    path = "/api/v1/watches/{id}",
    tag = "Watches",
    summary = "Hard delete a watch and its history",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 204, description = "Watch deleted"),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_delete() {}

#[utoipa::path(
    post,
    path = "/api/v1/watches/{id}/check",
    tag = "Watches",
    summary = "Queue an immediate check",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 202, description = "Check queued"),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_check() {}

#[utoipa::path(
    put,
    path = "/api/v1/watches/{id}/baseline",
    tag = "Watches",
    summary = "Set trusted baseline snapshot",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    request_body = SetBaselineRequest,
    responses(
        (status = 200, description = "Updated watch", body = WatchSchema),
        (status = 400, description = "Snapshot does not belong to watch or failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_baseline_set() {}

#[utoipa::path(
    delete,
    path = "/api/v1/watches/{id}/baseline",
    tag = "Watches",
    summary = "Clear trusted baseline snapshot",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 200, description = "Updated watch", body = WatchSchema),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_baseline_clear() {}

#[utoipa::path(
    get,
    path = "/api/v1/watches/{id}/snapshots",
    tag = "Snapshots",
    summary = "List snapshots for a watch",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Watch ID"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
        ("errors" = Option<bool>, Query, description = "When true, list only failed fetches"),
    ),
    responses(
        (status = 200, description = "Paginated snapshots", body = SnapshotListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_snapshots() {}

#[utoipa::path(
    get,
    path = "/api/v1/watches/{id}/changes",
    tag = "Changes",
    summary = "List changes for a watch",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Watch ID"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
        ("reviewed" = Option<bool>, Query, description = "Filter by review state"),
        ("severity" = Option<SeveritySchema>, Query, description = "Filter by severity"),
        ("since" = Option<DateTime<Utc>>, Query, description = "Include changes at or after this RFC 3339 timestamp"),
        ("until" = Option<DateTime<Utc>>, Query, description = "Include changes at or before this RFC 3339 timestamp"),
        ("sort" = Option<String>, Query, description = "Sort field: `created_at` (default) or `severity`"),
        ("order" = Option<String>, Query, description = "Sort direction: `desc` (default) or `asc`"),
    ),
    responses(
        (status = 200, description = "Paginated changes", body = ChangeListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_changes() {}

#[utoipa::path(
    post,
    path = "/api/v1/watches/{id}/selector-suggestions",
    tag = "AI",
    summary = "Suggest narrow CSS ignore selectors for noisy regions of a watch's latest change",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    request_body = SelectorSuggestionsRequest,
    responses(
        (status = 200, description = "Validated CSS selector suggestions", body = SelectorSuggestionsResponseSchema),
        (status = 400, description = "Invalid JSON", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch or change not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "AI disabled or watch has no changes", content_type = "application/problem+json", body = ProblemDetails),
        (status = 422, description = "Snapshot is not HTML or unavailable", content_type = "application/problem+json", body = ProblemDetails),
        (status = 429, description = "Daily AI call budget exhausted or rate limited", content_type = "application/problem+json", body = ProblemDetails),
        (status = 502, description = "AI provider failed", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_selector_suggestions() {}

#[utoipa::path(
    get,
    path = "/api/v1/watches/{id}/channels",
    tag = "Watches",
    summary = "List alert channels mapped to a watch",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 200, description = "Mapped channel IDs", body = WatchChannelsSchema),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_channels_get() {}

#[utoipa::path(
    put,
    path = "/api/v1/watches/{id}/channels",
    tag = "Watches",
    summary = "Replace alert channels mapped to a watch",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    request_body = SetWatchChannelsRequest,
    responses(
        (status = 200, description = "Mapped channel IDs", body = WatchChannelsSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_channels_set() {}

#[utoipa::path(
    put,
    path = "/api/v1/watches/{id}/tags",
    tag = "Watches",
    summary = "Replace tags assigned to a watch",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    request_body = SetWatchTagsRequest,
    responses(
        (status = 200, description = "Updated watch", body = WatchSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_tags_set() {}

#[utoipa::path(
    get,
    path = "/api/v1/watches/{id}/retention",
    tag = "Storage & Retention",
    summary = "Effective retention policy for a watch",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 200, description = "Effective watch retention", body = WatchRetentionSchema),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_retention() {}

#[utoipa::path(
    get,
    path = "/api/v1/watches/{id}/storage",
    tag = "Storage & Retention",
    summary = "Storage usage for a watch",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Watch ID")),
    responses(
        (status = 200, description = "Watch storage usage", body = WatchStorageUsageSchema),
        (status = 404, description = "Watch not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_storage() {}

#[utoipa::path(
    post,
    path = "/api/v1/watches/bulk",
    tag = "Import & Export",
    summary = "Bulk add watches from list, CSV or OPML",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("dry_run" = Option<bool>, Query, description = "Preview without creating watches")),
    request_body = BulkRequest,
    responses(
        (status = 200, description = "Dry-run import report", body = ImportReportSchema),
        (status = 201, description = "Import report", body = ImportReportSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 413, description = "Payload too large", content_type = "application/problem+json", body = ProblemDetails),
        (status = 422, description = "Invalid bulk content", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_watches_bulk() {}

// --- Channels ---

#[utoipa::path(
    get,
    path = "/api/v1/channels",
    tag = "Channels",
    summary = "List alert channels",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page (cannot be combined with offset)"),
        ("offset" = Option<u32>, Query, description = "Legacy offset pagination (cannot be combined with cursor)"),
    ),
    responses(
        (status = 200, description = "Paginated channels", body = ChannelListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_channels_list() {}

#[utoipa::path(
    post,
    path = "/api/v1/channels",
    tag = "Channels",
    summary = "Create an alert channel",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (1-255 printable ASCII chars) for 24-hour create replay"),
    ),
    request_body = ChannelCreateRequest,
    responses(
        (status = 201, description = "Channel created (returns Location and strong ETag)", body = ChannelSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Idempotency key conflict", content_type = "application/problem+json", body = ProblemDetails),
        (status = 503, description = "LOOKOUT_SECRET_KEY not configured", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_channels_create() {}

#[utoipa::path(
    get,
    path = "/api/v1/channels/{id}",
    tag = "Channels",
    summary = "Get an alert channel",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Channel ID")),
    responses(
        (status = 200, description = "Channel (includes strong ETag header)", body = ChannelSchema),
        (status = 404, description = "Channel not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_channels_get() {}

#[utoipa::path(
    patch,
    path = "/api/v1/channels/{id}",
    tag = "Channels",
    summary = "Update an alert channel",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("id" = Uuid, Path, description = "Channel ID"),
        ("If-Match" = Option<String>, Header, description = "Optional strong ETag for optimistic concurrency control"),
    ),
    request_body = ChannelUpdateRequest,
    responses(
        (status = 200, description = "Updated channel (returns new ETag)", body = ChannelSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Channel not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 412, description = "Precondition failed (If-Match ETag mismatch)", content_type = "application/problem+json", body = ProblemDetails),
        (status = 503, description = "LOOKOUT_SECRET_KEY not configured", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_channels_update() {}

#[utoipa::path(
    delete,
    path = "/api/v1/channels/{id}",
    tag = "Channels",
    summary = "Delete an alert channel",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Channel ID")),
    responses(
        (status = 204, description = "Channel deleted"),
        (status = 404, description = "Channel not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_channels_delete() {}

#[utoipa::path(
    post,
    path = "/api/v1/channels/{id}/test",
    tag = "Channels",
    summary = "Send a test alert to a channel",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Channel ID")),
    responses(
        (status = 200, description = "Test delivery result", body = ChannelTestResultSchema),
        (status = 404, description = "Channel not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 503, description = "LOOKOUT_SECRET_KEY not configured", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_channels_test() {}

// --- Changes ---

#[utoipa::path(
    get,
    path = "/api/v1/changes",
    tag = "Changes",
    summary = "List changes across the workspace",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
        ("reviewed" = Option<bool>, Query, description = "Filter by review state"),
        ("watch_id" = Option<Uuid>, Query, description = "Filter to a single watch"),
        ("severity" = Option<SeveritySchema>, Query, description = "Filter by severity"),
        ("since" = Option<DateTime<Utc>>, Query, description = "Include changes at or after this RFC 3339 timestamp"),
        ("until" = Option<DateTime<Utc>>, Query, description = "Include changes at or before this RFC 3339 timestamp"),
        ("sort" = Option<String>, Query, description = "Sort field: `created_at` (default) or `severity`"),
        ("order" = Option<String>, Query, description = "Sort direction: `desc` (default) or `asc`"),
    ),
    responses(
        (status = 200, description = "Paginated changes", body = ChangeListSchema),
        (status = 400, description = "Invalid query parameter or cursor", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_list() {}

#[utoipa::path(
    get,
    path = "/api/v1/changes/export",
    tag = "Changes",
    summary = "Stream filtered change history as CSV or JSON",
    description = "Streams change history filtered by watch, date range, severity and review state. CSV cells are protected against spreadsheet formula injection.",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("format" = Option<String>, Query, description = "Output format: `csv` (default) or `json`"),
        ("watch_id" = Option<Uuid>, Query, description = "Filter to a single watch"),
        ("since" = Option<DateTime<Utc>>, Query, description = "Include changes at or after this RFC 3339 timestamp"),
        ("until" = Option<DateTime<Utc>>, Query, description = "Include changes at or before this RFC 3339 timestamp"),
        ("severity" = Option<SeveritySchema>, Query, description = "Filter by severity"),
        ("reviewed" = Option<bool>, Query, description = "Filter by review state"),
        ("include_diff" = Option<bool>, Query, description = "Include unified diffs in exported rows (default `true`)"),
    ),
    responses(
        (status = 200, description = "Streamed change history attachment (CSV or JSON)", content_type = "text/csv", body = String),
        (status = 400, description = "Invalid query parameter", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_export() {}

#[utoipa::path(
    get,
    path = "/api/v1/changes/{id}",
    tag = "Changes",
    summary = "Get change detail",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Change ID")),
    responses(
        (status = 200, description = "Change detail including diff and signals", body = ChangeDetailSchema),
        (status = 404, description = "Change not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_get() {}

#[utoipa::path(
    get,
    path = "/api/v1/changes/{id}/visual-diff",
    tag = "Changes",
    summary = "Read highlighted visual diff PNG for a change",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Change ID")),
    responses(
        (status = 200, description = "Highlighted PNG visual diff image served with sandbox CSP", content_type = "image/png", body = String),
        (status = 404, description = "Change or visual diff image not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 503, description = "Screenshot storage backend temporarily unavailable", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_visual_diff() {}

#[utoipa::path(
    post,
    path = "/api/v1/changes/{id}/review",
    tag = "Changes",
    summary = "Mark a change as reviewed",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Change ID")),
    responses(
        (status = 200, description = "Reviewed change", body = ChangeDetailSchema),
        (status = 404, description = "Change not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_review() {}

#[utoipa::path(
    delete,
    path = "/api/v1/changes/{id}/review",
    tag = "Changes",
    summary = "Clear reviewed state on a change",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Change ID")),
    responses(
        (status = 204, description = "Review cleared"),
        (status = 404, description = "Change not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_unreview() {}

#[utoipa::path(
    get,
    path = "/api/v1/changes/{id}/deliveries",
    tag = "Changes",
    summary = "List alert deliveries for a change",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Change ID"),
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated deliveries", body = DeliveryListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Change not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_deliveries() {}

#[utoipa::path(
    post,
    path = "/api/v1/changes/{id}/analyse",
    tag = "Changes",
    summary = "Queue AI analysis for a change",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Change ID")),
    responses(
        (status = 202, description = "AI analysis queued", body = ChangeDetailSchema),
        (status = 404, description = "Change not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "AI disabled globally or for watch", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_changes_analyse() {}

// --- Snapshots ---

#[utoipa::path(
    get,
    path = "/api/v1/snapshots/{id}/body",
    tag = "Snapshots",
    summary = "Read stored snapshot text body",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Snapshot ID")),
    responses(
        (status = 200, description = "Plain-text snapshot body served with sandbox CSP", content_type = "text/plain", body = String),
        (status = 404, description = "Snapshot or body not found (including when an offloaded object is missing)", content_type = "application/problem+json", body = ProblemDetails),
        (status = 503, description = "Object storage backend temporarily unavailable", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_snapshots_body() {}

#[utoipa::path(
    get,
    path = "/api/v1/snapshots/{id}/screenshot",
    tag = "Snapshots",
    summary = "Read captured PNG screenshot for a snapshot",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("id" = Uuid, Path, description = "Snapshot ID")),
    responses(
        (status = 200, description = "PNG screenshot image served with sandbox CSP", content_type = "image/png", body = String),
        (status = 404, description = "Snapshot or screenshot not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 503, description = "Screenshot storage backend temporarily unavailable", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_snapshots_screenshot() {}

// --- Tags ---

#[utoipa::path(
    get,
    path = "/api/v1/tags",
    tag = "Tags",
    summary = "List workspace tags and palette",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated tags plus colour palette", body = TagListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tags_list() {}

#[utoipa::path(
    post,
    path = "/api/v1/tags",
    tag = "Tags",
    summary = "Create a tag",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (1-255 printable ASCII chars) for 24-hour create replay"),
    ),
    request_body = TagRequest,
    responses(
        (status = 201, description = "Tag created (returns Location and strong ETag)", body = TagSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Tag already exists or idempotency conflict", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tags_create() {}

#[utoipa::path(
    patch,
    path = "/api/v1/tags/{id}",
    tag = "Tags",
    summary = "Update a tag",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("id" = Uuid, Path, description = "Tag ID"),
        ("If-Match" = Option<String>, Header, description = "Optional strong ETag for optimistic concurrency control"),
    ),
    request_body = TagRequest,
    responses(
        (status = 200, description = "Updated tag (returns new ETag)", body = TagSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 404, description = "Tag not found", content_type = "application/problem+json", body = ProblemDetails),
        (status = 409, description = "Tag already exists", content_type = "application/problem+json", body = ProblemDetails),
        (status = 412, description = "Precondition failed (If-Match ETag mismatch)", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tags_update() {}

// --- Events (SSE) ---

#[utoipa::path(
    get,
    path = "/api/v1/events",
    tag = "Events",
    summary = "Stream live workspace changes (Server-Sent Events)",
    description = "Streams new changes for the caller's workspace as `text/event-stream` (`event: change` with `ChangeSummary` JSON data and monotonic integer `id:`). Supports `Last-Event-ID` resume, periodic `: heartbeat` comments and per-token connection limits.",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("Last-Event-ID" = Option<i64>, Header, description = "Resume strictly after this event sequence number"),
        ("watch_id" = Option<Uuid>, Query, description = "Filter events to one watch"),
        ("severity" = Option<SeveritySchema>, Query, description = "Filter events to one severity"),
        ("last_event_id" = Option<i64>, Query, description = "Query fallback when Last-Event-ID header is not set"),
    ),
    responses(
        (status = 200, description = "Server-Sent Events stream (`event: change` frames carrying `ChangeSummary` JSON)", content_type = "text/event-stream", body = String),
        (status = 400, description = "Invalid header or query parameter", content_type = "application/problem+json", body = ProblemDetails),
        (status = 401, description = "Unauthenticated", content_type = "application/problem+json", body = ProblemDetails),
        (status = 429, description = "Per-token concurrent stream limit exceeded", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_events_stream() {}

#[utoipa::path(
    delete,
    path = "/api/v1/tags/{id}",
    tag = "Tags",
    summary = "Delete a tag",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("id" = Uuid, Path, description = "Tag ID")),
    responses(
        (status = 204, description = "Tag deleted"),
        (status = 404, description = "Tag not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_tags_delete() {}

// --- Storage & Retention ---

#[utoipa::path(
    get,
    path = "/api/v1/storage",
    tag = "Storage & Retention",
    summary = "Workspace storage usage summary",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Storage summary", body = StorageSummarySchema),
    )
)]
fn op_storage_summary() {}

#[utoipa::path(
    get,
    path = "/api/v1/settings/retention",
    tag = "Storage & Retention",
    summary = "Get global retention settings",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Retention settings", body = RetentionSettingsSchema),
    )
)]
fn op_settings_retention_get() {}

#[utoipa::path(
    put,
    path = "/api/v1/settings/retention",
    tag = "Storage & Retention",
    summary = "Update global retention overrides (instance admin)",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    request_body = RetentionOverridesSchema,
    responses(
        (status = 200, description = "Updated retention settings", body = RetentionSettingsSchema),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Instance admin required", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_settings_retention_put() {}

#[utoipa::path(
    post,
    path = "/api/v1/admin/prune",
    tag = "Storage & Retention",
    summary = "Run retention pruning now (instance admin)",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(("dry_run" = Option<bool>, Query, description = "Count prunable rows without deleting")),
    responses(
        (status = 200, description = "Prune report", body = PruneReportSchema),
        (status = 400, description = "Invalid query parameter", content_type = "application/problem+json", body = ProblemDetails),
        (status = 403, description = "Instance admin required", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_admin_prune() {}

// --- Import & Export ---

#[utoipa::path(
    get,
    path = "/api/v1/export",
    tag = "Import & Export",
    summary = "Export workspace as JSON download",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(("include" = Option<String>, Query, description = "Comma-separated sections: watches,channels,tags,settings,history")),
    responses(
        (status = 200, description = "Streamed Lookout export JSON", content_type = "application/json", body = Value),
        (status = 400, description = "Invalid include section", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_export() {}

#[utoipa::path(
    post,
    path = "/api/v1/import",
    tag = "Import & Export",
    summary = "Import a Lookout export file",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("dry_run" = Option<bool>, Query, description = "Validate and preview without modifying data"),
        ("conflict_policy" = Option<String>, Query, description = "`skip` (default), `rename`, or `overwrite`"),
    ),
    request_body(content = Value, description = "Raw Lookout export JSON document", content_type = "application/json"),
    responses(
        (status = 200, description = "Dry-run import report", body = ImportReportSchema),
        (status = 201, description = "Import report", body = ImportReportSchema),
        (status = 400, description = "Invalid query parameter", content_type = "application/problem+json", body = ProblemDetails),
        (status = 413, description = "Upload exceeds LOOKOUT_MAX_IMPORT_BYTES", content_type = "application/problem+json", body = ProblemDetails),
        (status = 422, description = "Invalid export file", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_import_lookout() {}

#[utoipa::path(
    post,
    path = "/api/v1/import/changedetection",
    tag = "Import & Export",
    summary = "Import changedetection.io JSON or backup zip",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    params(
        ("dry_run" = Option<bool>, Query, description = "Validate and preview without modifying data"),
        ("conflict_policy" = Option<String>, Query, description = "`skip` (default), `rename`, or `overwrite`"),
    ),
    request_body(content = Vec<u8>, description = "Raw `url-watches.json` or backup `.zip`", content_type = "application/octet-stream"),
    responses(
        (status = 200, description = "Dry-run import report", body = ImportReportSchema),
        (status = 201, description = "Import report", body = ImportReportSchema),
        (status = 400, description = "Invalid query parameter", content_type = "application/problem+json", body = ProblemDetails),
        (status = 413, description = "Upload exceeds LOOKOUT_MAX_IMPORT_BYTES", content_type = "application/problem+json", body = ProblemDetails),
        (status = 422, description = "Invalid or unsafe archive", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_import_changedetection() {}

#[utoipa::path(
    get,
    path = "/api/v1/import/jobs",
    tag = "Import & Export",
    summary = "List import jobs",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("limit" = Option<u32>, Query, description = "Page size (1..=LOOKOUT_API_MAX_PAGE_SIZE, default 50)"),
        ("cursor" = Option<String>, Query, description = "Opaque cursor from a previous page"),
    ),
    responses(
        (status = 200, description = "Paginated import job summaries", body = ImportJobListSchema),
        (status = 400, description = "Invalid query or cursor", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_import_jobs_list() {}

#[utoipa::path(
    get,
    path = "/api/v1/import/jobs/{id}",
    tag = "Import & Export",
    summary = "Get an import job report",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    params(
        ("id" = Uuid, Path, description = "Import job ID"),
        ("download" = Option<bool>, Query, description = "When true, send as Content-Disposition attachment"),
    ),
    responses(
        (status = 200, description = "Full import report", body = ImportReportSchema),
        (status = 404, description = "Import job not found", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_import_jobs_get() {}

// --- Rules, Previews & AI ---

#[utoipa::path(
    get,
    path = "/api/v1/rules",
    tag = "Rules & Previews",
    summary = "List defacement signal rules and weights",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "Rules and severity weights", body = RuleListSchema),
    )
)]
fn op_rules_list() {}

#[utoipa::path(
    post,
    path = "/api/v1/filters/preview",
    tag = "Rules & Previews",
    summary = "Preview CSS/XPath filters against a URL",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    request_body = FilterPreviewRequest,
    responses(
        (status = 200, description = "Filtered text and selector match counts", body = FilterPreviewResponse),
        (status = 400, description = "Validation failed or blocked URL", content_type = "application/problem+json", body = ProblemDetails),
        (status = 422, description = "Page exceeded HTML limits", content_type = "application/problem+json", body = ProblemDetails),
        (status = 429, description = "Too many concurrent previews", content_type = "application/problem+json", body = ProblemDetails),
        (status = 502, description = "Upstream fetch failed", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_filters_preview() {}

#[utoipa::path(
    post,
    path = "/api/v1/schedules/preview",
    tag = "Rules & Previews",
    summary = "Validate a schedule and preview its next five runs",
    security(("bearer_auth" = []), ("session_cookie" = [], "csrf_token" = [])),
    request_body = SchedulePreviewRequest,
    responses(
        (status = 200, description = "Normalised schedule and next runs", body = SchedulePreviewResponse),
        (status = 400, description = "Validation failed", content_type = "application/problem+json", body = ProblemDetails),
    )
)]
fn op_schedules_preview() {}

#[utoipa::path(
    get,
    path = "/api/v1/ai/status",
    tag = "AI",
    summary = "Get AI analysis status and daily budget usage",
    security(("bearer_auth" = []), ("session_cookie" = [])),
    responses(
        (status = 200, description = "AI status", body = AiStatusSchema),
    )
)]
fn op_ai_status() {}
