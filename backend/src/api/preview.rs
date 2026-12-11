//! `POST /api/v1/filters/preview`: fetch a URL once and show what a watch
//! with these selectors would compare.
//!
//! The fetch goes through the same SSRF-guarded [`Fetcher`] as the worker,
//! with no retries. Time is bounded by the fetch timeout, size by the body
//! cap and the HTML limits, and concurrency by a small semaphore.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Semaphore;
use url::Url;

use super::AppState;
use super::error::{ApiError, FieldErrors};
use super::extract::Json;
use super::watches::{validate_selectors, validate_url};
use crate::config::AnalysisConfig;
use crate::fetch::{FetchErrorKind, Fetcher};
use crate::filter::{self, Filters};
use crate::html::{self, excerpt};

/// Most characters of text returned.
pub const MAX_PREVIEW_CHARS: usize = 100_000;
/// Previews running at once; more get 429.
pub const MAX_CONCURRENT_PREVIEWS: usize = 4;

/// What the preview endpoint needs besides the database.
#[derive(Clone)]
pub struct Previewer {
    fetcher: Fetcher,
    analysis: AnalysisConfig,
    permits: Arc<Semaphore>,
}

impl Previewer {
    /// `fetcher` should make a single attempt: a person is waiting.
    pub fn new(fetcher: Fetcher, analysis: AnalysisConfig) -> Self {
        Self {
            fetcher,
            analysis,
            permits: Arc::new(Semaphore::new(MAX_CONCURRENT_PREVIEWS)),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewBody {
    url: Option<Value>,
    include_selectors: Option<Value>,
    exclude_selectors: Option<Value>,
    ignore_selectors: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Preview {
    /// Visible text of what the watch would compare.
    text: String,
    warnings: Vec<String>,
    /// Elements matched per selector, in the order given.
    matches: filter::Matches,
    final_url: String,
    status_code: u16,
}

pub async fn preview(
    State(state): State<AppState>,
    Json(body): Json<PreviewBody>,
) -> Result<Json<Preview>, ApiError> {
    let mut errors = FieldErrors::default();
    let url = match &body.url {
        None | Some(Value::Null) => {
            errors.add("url", "is required");
            None
        }
        Some(v) => errors.check("url", validate_url(v)),
    };
    let mut selectors = |field: &'static str, value: &Option<Value>| match value {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => errors
            .check(field, validate_selectors(v))
            .unwrap_or_default(),
    };
    let include = selectors("include_selectors", &body.include_selectors);
    let exclude = selectors("exclude_selectors", &body.exclude_selectors);
    let ignore = selectors("ignore_selectors", &body.ignore_selectors);
    errors.into_result()?;
    let url = Url::parse(&url.unwrap_or_default()).map_err(|_| ApiError::internal())?;

    let previewer = &state.previewer;
    let _permit = previewer.permits.try_acquire().map_err(|_| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_previews",
            "too many previews are running; try again shortly",
        )
    })?;

    let page = previewer
        .fetcher
        .fetch(&url)
        .await
        .outcome
        .map_err(|e| match e.kind {
            FetchErrorKind::Blocked(reason) => {
                let mut fields = FieldErrors::default();
                fields.add("url", reason);
                ApiError::validation(fields)
            }
            kind => ApiError::new(
                StatusCode::BAD_GATEWAY,
                "fetch_failed",
                format!("could not fetch the page: {kind}"),
            ),
        })?;

    let filters = Filters {
        include: &include,
        exclude: &exclude,
        ignore: &ignore,
    };
    let limits = &previewer.analysis.html;
    let filtered = filter::apply(&page.text, page.content_type.as_deref(), &filters, limits)
        .map_err(|e| {
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_page",
                format!("could not apply filters: {e}"),
            )
        })?;

    let mut warnings = Vec::new();
    if page.truncated {
        warnings.push("The page was cut off at the size limit; only the start is shown.".into());
    }
    let is_html = html::is_html(page.content_type.as_deref(), &page.text);
    if !is_html && !filters.is_empty() {
        warnings.push("The page is not HTML, so selectors do not apply.".into());
    }
    for (kind, given, counts) in [
        ("Include", &include, &filtered.matches.include_selectors),
        ("Exclude", &exclude, &filtered.matches.exclude_selectors),
        ("Ignore", &ignore, &filtered.matches.ignore_selectors),
    ] {
        for (selector, _) in given.iter().zip(counts).filter(|(_, n)| **n == 0) {
            warnings.push(format!("{kind} selector \"{selector}\" matched nothing."));
        }
    }

    let text = if is_html {
        // The filtered HTML is no bigger than the page, which already parsed.
        html::parse(&filtered.body, limits)
            .map(|doc| html::visible_text(doc.tree.root()))
            .unwrap_or_default()
    } else {
        filtered.body
    };
    let shown = excerpt(&text, MAX_PREVIEW_CHARS);
    if shown.len() != text.len() {
        warnings.push(format!(
            "The text was cut to the first {MAX_PREVIEW_CHARS} characters."
        ));
    }
    Ok(Json(Preview {
        text: shown,
        warnings,
        matches: filtered.matches,
        final_url: page.final_url,
        status_code: page.status,
    }))
}
