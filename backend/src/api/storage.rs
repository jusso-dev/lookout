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
use super::error::{ApiError, FieldErrors};
use super::extract::{Json, Path, Query, optional_bool};
use crate::db::storage::{self, Usage, WatchUsage};
use crate::db::{settings, watches};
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
    Json(body): Json<Value>,
) -> Result<Json<RetentionSettings>, ApiError> {
    let mut errors = FieldErrors::default();
    let overrides = errors.check("retention", Overrides::validate(&body));
    errors.into_result()?;
    let value = serde_json::to_value(overrides.unwrap_or_default()).expect("serialisable");
    settings::put(&state.pool, retention::SETTINGS_KEY, &value).await?;
    retention_settings(&state).await.map(Json)
}

pub async fn watch_retention(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Effective>, ApiError> {
    let watch = watches::get(&state.pool, id)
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

/// Prune now. `?dry_run=true` only counts what would go.
pub async fn prune(
    State(state): State<AppState>,
    Query(params): Query<PruneParams>,
) -> Result<Json<Report>, ApiError> {
    let dry_run = optional_bool("dry_run", params.dry_run.as_deref())?.unwrap_or(false);
    let report = retention::prune(
        &state.pool,
        state.data.retention,
        state.data.prune_batch,
        dry_run,
    )
    .await?;
    Ok(Json(report))
}

#[derive(Serialize)]
pub struct StorageSummary {
    total: Usage,
    /// The whole database on disk, including indexes and other tables.
    database_bytes: i64,
    /// The ten watches using the most space.
    top_watches: Vec<WatchUsage>,
}

pub async fn summary(State(state): State<AppState>) -> Result<Json<StorageSummary>, ApiError> {
    Ok(Json(StorageSummary {
        total: storage::total(&state.pool).await?,
        database_bytes: storage::database_bytes(&state.pool).await?,
        top_watches: storage::top(&state.pool, 10).await?,
    }))
}

pub async fn watch(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<WatchUsage>, ApiError> {
    storage::for_watch(&state.pool, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("watch"))
}
