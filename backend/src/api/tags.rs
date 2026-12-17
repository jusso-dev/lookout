//! `/api/v1/tags`: tag CRUD and the palette. Assign with
//! `PUT /api/v1/watches/{id}/tags`; filter with `GET /api/v1/watches?tag=`.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::AppState;
use super::error::{ApiError, FieldErrors};
use super::etag;
use super::extract::{CursorParams, Json, Path, Query, page_size, parse_text_cursor};
use crate::db::WorkspaceId;
use crate::db::tags::{self, PALETTE, Tag};

pub const MAX_NAME_LEN: usize = 50;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagBody {
    name: Option<Value>,
    colour: Option<Value>,
}

#[derive(Serialize)]
pub struct TagList {
    pub items: Vec<Tag>,
    pub next_cursor: Option<String>,
    /// Colours a tag may use: `{name, hex}`, all readable with white text.
    pub palette: Vec<PaletteColour>,
}

#[derive(Serialize)]
pub struct PaletteColour {
    pub name: &'static str,
    pub hex: &'static str,
}

pub async fn list(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Query(params): Query<CursorParams>,
) -> Result<Json<TagList>, ApiError> {
    let limit = page_size(params.limit, state.max_page_size)?;
    let cursor = parse_text_cursor(params.cursor.as_deref())?;
    let page = tags::list(&state.pool, ws, cursor, limit).await?;
    Ok(Json(TagList {
        items: page.items,
        next_cursor: page.next_cursor.map(|c| c.encode()),
        palette: PALETTE
            .iter()
            .map(|&(name, hex)| PaletteColour { name, hex })
            .collect(),
    }))
}

pub async fn create(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Json(body): Json<TagBody>,
) -> Result<impl IntoResponse, ApiError> {
    let mut errors = FieldErrors::default();
    let name = match &body.name {
        None | Some(Value::Null) => {
            errors.add("name", "is required");
            None
        }
        Some(v) => errors.check("name", validate_name(v)),
    };
    let colour = match &body.colour {
        None | Some(Value::Null) => Some(PALETTE[0].1.to_owned()),
        Some(v) => errors.check("colour", validate_colour(v)),
    };
    errors.into_result()?;
    let (name, colour) = (name.unwrap_or_default(), colour.unwrap_or_default());
    let tag = tags::create(&state.pool, ws, &name, &colour)
        .await?
        .ok_or_else(|| duplicate(&name))?;
    let tag_etag = etag::tag(tag.id, &tag.name, &tag.colour);
    Ok((
        StatusCode::CREATED,
        [
            (header::LOCATION, format!("/api/v1/tags/{}", tag.id)),
            (header::ETAG, tag_etag),
        ],
        Json(tag),
    ))
}

pub async fn update(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<TagBody>,
) -> Result<Response, ApiError> {
    if headers.contains_key(header::IF_MATCH) {
        let current = tags::get(&state.pool, ws, id)
            .await?
            .ok_or_else(|| ApiError::not_found("tag"))?;
        let current_etag = etag::tag(current.id, &current.name, &current.colour);
        etag::check_if_match(&headers, &current_etag)?;
    }
    let mut errors = FieldErrors::default();
    let name = body
        .name
        .as_ref()
        .and_then(|v| errors.check("name", validate_name(v)));
    let colour = body
        .colour
        .as_ref()
        .and_then(|v| errors.check("colour", validate_colour(v)));
    errors.into_result()?;
    match tags::update(&state.pool, ws, id, name.as_deref(), colour.as_deref()).await? {
        Ok(Some(tag)) => {
            let new_etag = etag::tag(tag.id, &tag.name, &tag.colour);
            Ok(([(header::ETAG, new_etag)], Json(tag)).into_response())
        }
        Ok(None) => Err(ApiError::not_found("tag")),
        Err(()) => Err(duplicate(name.as_deref().unwrap_or_default())),
    }
}

/// Delete a tag. Watches keep running; they only lose the label.
pub async fn delete(
    State(state): State<AppState>,
    ws: WorkspaceId,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    if tags::delete(&state.pool, ws, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("tag"))
    }
}

fn duplicate(name: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "tag_exists",
        format!("a tag named \"{name}\" already exists"),
    )
}

fn validate_name(value: &Value) -> Result<String, String> {
    let name = value.as_str().ok_or("must be a string")?.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(format!("must be 1 to {MAX_NAME_LEN} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("must not contain control characters".into());
    }
    Ok(name.to_owned())
}

/// A palette name (`teal`) or hex value (`#0F766E`), stored as the hex.
fn validate_colour(value: &Value) -> Result<String, String> {
    let given = value.as_str().ok_or("must be a string")?.trim();
    PALETTE
        .iter()
        .find(|(name, hex)| name.eq_ignore_ascii_case(given) || hex.eq_ignore_ascii_case(given))
        .map(|(_, hex)| (*hex).to_owned())
        .ok_or_else(|| {
            let names: Vec<&str> = PALETTE.iter().map(|(n, _)| *n).collect();
            format!("must be one of the palette colours: {}", names.join(", "))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn colours_come_from_the_palette() {
        assert_eq!(validate_colour(&json!("teal")).unwrap(), "#0F766E");
        assert_eq!(validate_colour(&json!("#0f766e")).unwrap(), "#0F766E");
        assert!(validate_colour(&json!("#FFFF00")).is_err());
        assert!(validate_name(&json!(" ")).is_err());
        assert_eq!(validate_name(&json!(" prod ")).unwrap(), "prod");
    }
}
