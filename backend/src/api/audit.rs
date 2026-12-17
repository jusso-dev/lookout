//! Owner-only filterable audit log read API (`GET /api/v1/audit`, #85).

use axum::extract::State;
use serde::{Deserialize, Serialize};

use super::AppState;
use super::access::Access;
use super::error::ApiError;
use super::extract::{Json, Query, optional_datetime, optional_uuid, page_size, parse_cursor};
use crate::db::audit::{self, AuditEntry, AuditFilter};

#[derive(Debug, Default, Deserialize)]
pub struct AuditParams {
    pub action: Option<String>,
    pub actor_id: Option<String>,
    pub target_type: Option<String>,
    pub target_id: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Serialize)]
pub struct AuditList {
    pub items: Vec<AuditEntry>,
    pub next_cursor: Option<String>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let t = s.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_owned())
        }
    })
}

/// `GET /api/v1/audit`: workspace-scoped audit entries, newest first.
///
/// Owners see entries for their workspace; instance admins (owners of the
/// Default workspace) also see instance-wide entries (`workspace_id IS NULL`).
pub async fn list(
    State(state): State<AppState>,
    access: Access,
    Query(params): Query<AuditParams>,
) -> Result<Json<AuditList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_cursor(params.cursor.as_deref())?;
    let filter = AuditFilter {
        action: non_empty(params.action),
        actor_id: optional_uuid("actor_id", params.actor_id.as_deref())?,
        target_type: non_empty(params.target_type),
        target_id: optional_uuid("target_id", params.target_id.as_deref())?,
        since: optional_datetime("since", params.since.as_deref())?,
        until: optional_datetime("until", params.until.as_deref())?,
    };
    let page = audit::list(
        &state.pool,
        access.workspace,
        access.is_instance_admin(),
        &filter,
        cursor,
        limit,
    )
    .await?;
    Ok(Json(AuditList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
    }))
}
