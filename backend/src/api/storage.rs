//! Retention settings, pruning and storage usage (Epic 14).
//!
//! - `GET|PUT /api/v1/settings/retention`
//! - `GET /api/v1/watches/{id}/retention`: the effective policy, explained
//! - `POST /api/v1/admin/prune?dry_run=true`
//! - `GET /api/v1/storage` and `GET /api/v1/watches/{id}/storage`

use axum::extract::State;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::AppState;
use super::access::Access;
use super::error::{ApiError, FieldErrors};
use super::extract::{Json, Path, Query, optional_bool};
use crate::db::storage::{self, Usage, WatchUsage};
use crate::db::{WorkspaceId, settings, watches};
use crate::retention::{self, Effective, Overrides, Policy, Report};

#[derive(Serialize)]
pub struct RetentionSettings {
    /// What applies now.
    effective: Policy,
    /// Values set through the API; `null` falls back to `defaults`.
    overrides: Overrides,
    /// From the `LOOKOUT_RETENTION_*` environment variables.
    defaults: Policy,
    last_prune: Option<Report>,
}

async fn retention_settings(state: &AppState) -> Result<RetentionSettings, ApiError> {
    let defaults = state.data.retention;
    let (effective, overrides) = retention::global(&state.pool, defaults).await?;
    Ok(RetentionSettings {
        effective,
        overrides,
        defaults,
        last_prune: retention::last_run(&state.pool).await?,
    })
}

pub async fn get_retention(
    State(state): State<AppState>,
) -> Result<Json<RetentionSettings>, ApiError> {
    retention_settings(&state).await.map(Json)
}

/// Replace the global overrides. Fields left out or `null` inherit the
/// environment default; `0` means no limit.
pub async fn put_retention(
    State(state): State<AppState>,
    access: Access,
    Json(body): Json<Value>,
) -> Result<Json<RetentionSettings>, ApiError> {
    let mut errors = FieldErrors::default();
    let overrides = errors.check("retention", Overrides::validate(&body));
    errors.into_result()?;
    let value = serde_json::to_value(overrides.unwrap_or_default()).expect("serialisable");
    settings::put(&state.pool, retention::SETTINGS_KEY, &value).await?;
    crate::db::audit::record(
        &state.pool,
        access.actor(),
        "settings.retention_updated",
        "instance",
        None,
        &value,
    )
    .await?;
    retention_settings(&state).await.map(Json)
}

pub async fn watch_retention(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<Effective>, ApiError> {
    let watch = watches::get(&state.pool, ws, id)
        .await?
        .ok_or_else(|| ApiError::not_found("watch"))?;
    let (_, overrides) = retention::global(&state.pool, state.data.retention).await?;
    Ok(Json(retention::effective(
        state.data.retention,
        overrides,
        watch.config.retention_days,
        watch.config.retention_snapshots,
    )))
}

#[derive(Deserialize)]
pub struct PruneParams {
    dry_run: Option<String>,
}

/// Prune now, across every workspace. `?dry_run=true` only counts what
/// would go. Instance admins only (see `access::INSTANCE_ADMIN`).
pub async fn prune(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<PruneParams>,
) -> Result<Json<Report>, ApiError> {
    let dry_run = optional_bool("dry_run", params.dry_run.as_deref())?.unwrap_or(false);
    let body_storage = state.data.storage.body_storage();
    let screenshots = state
        .data
        .visual
        .screenshot_store(&state.data.storage)
        .ok()
        .flatten();
    let report = retention::prune_with_stores(
        &state.pool,
        state.data.retention,
        state.data.prune_batch,
        dry_run,
        access.actor(),
        body_storage.object_store.as_deref(),
        screenshots.as_ref().map(|s| s.object_store().as_ref()),
    )
    .await?;
    Ok(Json(report))
}

#[derive(Serialize)]
pub struct StorageSummary {
    /// The caller's workspace.
    total: Usage,
    /// The whole database on disk, including indexes and other tables.
    /// Instance admins only; `null` for everyone else.
    database_bytes: Option<i64>,
    /// The ten watches in the workspace using the most space.
    top_watches: Vec<WatchUsage>,
}

pub async fn summary(
    State(state): State<AppState>,
    access: Access,
) -> Result<Json<StorageSummary>, ApiError> {
    let database_bytes = match access.is_instance_admin() {
        true => Some(storage::database_bytes(&state.pool).await?),
        false => None,
    };
    Ok(Json(StorageSummary {
        total: storage::total(&state.pool, access.workspace).await?,
        database_bytes,
        top_watches: storage::top(&state.pool, access.workspace, 10).await?,
    }))
}

pub async fn watch(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<Json<WatchUsage>, ApiError> {
    storage::for_watch(&state.pool, ws, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("watch"))
}
