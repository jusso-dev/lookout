//! One check: fetch, compare with the previous version (and the trusted
//! baseline, if set), and record the outcome.

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::FutureExt;
use sqlx::PgPool;
use url::Url;

use crate::config::{AnalysisConfig, DataConfig};
use crate::content::{content_hash, unified_diff};
use crate::crypto::Keyring;
use crate::db::changes::{self, NewChange};
use crate::db::hosts;
use crate::db::snapshots::{self, Baseline, NewSnapshot};
use crate::db::watches::{self, Claimed, Finish};
use crate::fetch::{
    AcceptMode, FetchError, FetchErrorKind, FetchResult, Fetcher, Page, Validators,
};
use crate::filter::Filters;
use crate::metrics::METRICS;
use crate::pipeline::{self, Options};
use crate::request::{Request, RequestSecret};
use crate::robots;
use crate::schedule::Schedule;
use crate::signals::{self, Comparison, Document, Signal};
use crate::storage::BodyStorage;
use crate::trigger::ChangeFacts;
use crate::visual::{
    self, BrowserClient, RenderError, RenderRequest, ScreenshotStore, VisualDiff, client::Viewport,
};

/// Warn once a watch has failed this many times in a row.
const FAILURE_WARN_THRESHOLD: i32 = 3;
/// Warn once include selectors have matched nothing this many times in a row.
pub const SELECTOR_WARN_THRESHOLD: i32 = 3;
/// How long a fetched robots.txt is trusted.
const ROBOTS_TTL: Duration = Duration::from_secs(24 * 3600);
/// How long to wait before asking again when robots.txt could not be read.
const ROBOTS_RETRY: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Baseline,
    Unchanged,
    Changed,
    Error,
    /// The worker lost its claim before writing back, so results were discarded.
    LeaseLost,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Baseline => "baseline",
            Outcome::Unchanged => "unchanged",
            Outcome::Changed => "changed",
            Outcome::Error => "error",
            Outcome::LeaseLost => "skipped",
        }
    }
}

/// How gently to treat watched hosts.
#[derive(Debug, Clone, Copy)]
pub struct Politeness {
    /// Minimum time between requests to one origin, across all workers.
    pub min_gap: Duration,
    /// Honour robots.txt unless the watch sets `ignore_robots`.
    pub respect_robots: bool,
}

impl Politeness {
    pub const OFF: Self = Self {
        min_gap: Duration::ZERO,
        respect_robots: false,
    };
}

/// What a check needs besides the database, the fetcher and politeness.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub analysis: AnalysisConfig,
    pub data: DataConfig,
    /// Opens sealed request headers and bodies.
    pub keys: Option<Keyring>,
    /// Transparent body/diff compression and optional object storage offload.
    pub storage: BodyStorage,
    /// Optional headless browser sidecar client (`LOOKOUT_BROWSER_URL`, #97).
    pub browser: Option<BrowserClient>,
    /// Optional screenshot/diff PNG store (`LOOKOUT_SCREENSHOT_DIR` or object store, #98).
    pub screenshots: Option<ScreenshotStore>,
}

impl From<&AnalysisConfig> for Context {
    fn from(analysis: &AnalysisConfig) -> Self {
        Self {
            analysis: analysis.clone(),
            ..Self::default()
        }
    }
}

impl From<AnalysisConfig> for Context {
    fn from(analysis: AnalysisConfig) -> Self {
        Self::from(&analysis)
    }
}

/// Run a check with no host pacing and no robots.txt.
pub async fn run(
    pool: &PgPool,
    fetcher: &Fetcher,
    context: &Context,
    watch: &Claimed,
) -> sqlx::Result<Outcome> {
    run_with(pool, fetcher, context, &Politeness::OFF, watch).await
}

/// Run a check for a claimed watch and store the result.
pub async fn run_with(
    pool: &PgPool,
    fetcher: &Fetcher,
    context: &Context,
    politeness: &Politeness,
    watch: &Claimed,
) -> sqlx::Result<Outcome> {
    run_with_on_pace(pool, fetcher, context, politeness, watch, &|_| {}).await
}

/// Like [`run_with`], invoking `on_pace` with each admitted per-origin pacing
/// wait right before sleeping so the caller can extend its check deadline and
/// lease heartbeat to cover queued reservations.
pub(crate) async fn run_with_on_pace(
    pool: &PgPool,
    fetcher: &Fetcher,
    context: &Context,
    politeness: &Politeness,
    watch: &Claimed,
    on_pace: &(dyn Fn(Duration) + Sync),
) -> sqlx::Result<Outcome> {
    let analysis = &context.analysis;
    let url = Url::parse(&watch.config.url);
    let host = url
        .as_ref()
        .ok()
        .and_then(|u| u.host_str())
        .unwrap_or_default()
        .to_owned();
    let previous = snapshots::latest_good_with_storage(pool, watch.id, &context.storage).await?;
    // Validators are only sent when the last finished comparison used the
    // current configuration, so an edit (even one made while a check was
    // running) is never answered with "not modified".
    let checked_since_edit = watch.compared_version == Some(watch.updated_at);
    let validators = previous
        .as_ref()
        .filter(|_| checked_since_edit)
        .map(|p| Validators {
            etag: p.etag.clone(),
            last_modified: p.last_modified.clone(),
        })
        .unwrap_or_default();

    let request = request(context, watch);
    let mut render_meta = RenderMeta::http();
    let mut fetched = match (&url, request) {
        (Err(e), _) => failed(FetchError::invalid_url(*e)),
        (_, Err(message)) => failed(FetchError::not_sent(message)),
        (Ok(url), _) if !robots_allow(pool, fetcher, politeness, watch, url, on_pace).await? => {
            failed(FetchError::new(FetchErrorKind::DisallowedByRobots))
        }
        (Ok(url), Ok(request)) => {
            let origin = url.origin().ascii_serialization();
            let (origin, gap) = (origin.as_str(), politeness.min_gap);
            let accept = if watch.config.extract_mode == "pdf" {
                AcceptMode::Pdf
            } else {
                AcceptMode::Text
            };
            if watch.config.render_mode == "browser" {
                fetch_browser_or_fallback(
                    pool,
                    fetcher,
                    context,
                    watch,
                    url,
                    &request,
                    &validators,
                    accept,
                    (origin, gap),
                    on_pace,
                    &mut render_meta,
                )
                .await
            } else {
                fetcher
                    .fetch_request_with_mode(url, &request, &validators, accept, move || {
                        pace(pool, origin, gap, on_pace)
                    })
                    .await
            }
        }
    };
    let mut include_matched_nothing = false;
    fetched.outcome = match fetched.outcome {
        Ok(page) => match compare(page, context, watch).await {
            Ok((page, empty)) => {
                include_matched_nothing = empty;
                match previous {
                    None if page.not_modified() => Err(FetchError::unusable(
                        &page,
                        "304 Not Modified, but no earlier version is stored".into(),
                    )),
                    _ => Ok(page),
                }
            }
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    };
    // Database time plus elapsed time, so api, worker and Postgres agree.
    let checked_at =
        watch.claimed_at + chrono::Duration::from_std(fetched.duration).unwrap_or_default();
    let duration_ms = i32::try_from(fetched.duration.as_millis()).unwrap_or(i32::MAX);
    let at = Recorded {
        checked_at,
        duration_ms,
        next: next_check(context, watch),
    };

    let (outcome, status) = match &fetched.outcome {
        Ok(page) => {
            let outcome = record_page(
                pool,
                analysis,
                &context.storage,
                context.screenshots.as_ref(),
                watch,
                previous,
                page,
                render_meta,
                at,
                include_matched_nothing,
            )
            .await?;
            (outcome, Some(page.status))
        }
        Err(err) => {
            let outcome = record_error(
                pool,
                analysis,
                &context.storage,
                watch,
                previous.as_ref(),
                err,
                &render_meta,
                at,
            )
            .await?;
            (outcome, err.status)
        }
    };

    METRICS.check(outcome.as_str(), fetched.duration.as_secs_f64());
    if outcome == Outcome::LeaseLost {
        tracing::warn!(
            watch_id = %watch.id,
            host,
            status,
            duration_ms,
            attempts = fetched.attempts,
            "check lease lost before write-back; discarding result"
        );
    } else {
        tracing::info!(
            watch_id = %watch.id,
            host,
            status,
            duration_ms,
            attempts = fetched.attempts,
            outcome = outcome.as_str(),
            "check finished"
        );
    }
    Ok(outcome)
}

/// Decrypt the watch's request options. A sealed secret that cannot be
/// opened (key missing or rotated away) fails the check rather than
/// sending the request without its credentials.
fn request(context: &Context, watch: &Claimed) -> Result<Request, String> {
    let secret = match (&watch.config.request_secret, &context.keys) {
        (None, _) => RequestSecret::default(),
        (Some(_), None) => {
            return Err("request headers are encrypted but LOOKOUT_SECRET_KEY is not set".into());
        }
        (Some(sealed), Some(keys)) => RequestSecret::open(keys, sealed, watch.id)
            .map_err(|e| format!("request headers could not be decrypted: {e}"))?,
    };
    let method = &watch.config.request.method;
    if !context.data.allowed_methods.contains(method) {
        return Err(format!(
            "request method {method} is not allowed on this instance (LOOKOUT_ALLOWED_METHODS)"
        ));
    }
    Ok(Request::new(&watch.config.request, secret))
}

/// The next check time from the watch's schedule, or `None` for a plain
/// interval (the database adds `interval_secs`).
fn next_check(context: &Context, watch: &Claimed) -> Option<DateTime<Utc>> {
    let spec = &watch.config.schedule;
    if spec.is_default() {
        return None;
    }
    match Schedule::compile(spec, &context.data.default_tz) {
        Ok(schedule) => Some(schedule.next_after(
            watch.claimed_at,
            chrono::Duration::seconds(watch.config.interval_secs.into()),
        )),
        Err(e) => {
            tracing::warn!(watch_id = %watch.id, error = %e, "stored schedule is invalid; using the interval");
            None
        }
    }
}

/// The output of `work`, or `None` if it panicked. The panic hook has already
/// logged the message and location by then.
async fn contain_panic<F: Future>(work: F) -> Option<F::Output> {
    AssertUnwindSafe(work).catch_unwind().await.ok()
}

/// Run the comparison pipeline (selectors, extraction, ignore options and
/// normalisation). A page it cannot handle becomes a failed fetch, so its
/// error is recorded instead of a change built from the unfiltered page.
/// That includes a parser panicking on it: an escaped panic would end the
/// check unrecorded, and the watch would be retried forever without an error.
/// Also returns whether the include selectors matched nothing.
async fn compare(
    mut page: Page,
    context: &Context,
    watch: &Claimed,
) -> Result<(Page, bool), FetchError> {
    if page.not_modified() {
        return Ok((page, false));
    }
    let c = &watch.config;
    let options = Options {
        filters: Filters {
            include: &c.include_selectors,
            exclude: &c.exclude_selectors,
            ignore: &c.ignore_selectors,
        },
        extract_mode: &c.extract_mode,
        json_path: c.json_path.as_deref(),
        ignore_text: &c.ignore_text,
        ignore_regex: &c.ignore_regex,
        ignore_whitespace: c.ignore_whitespace,
        ignore_case: c.ignore_case,
    };
    let raw_bytes = page.raw_bytes.take();
    let Some(result) = contain_panic(pipeline::run_async(
        &page.text,
        raw_bytes,
        page.content_type.as_deref(),
        &options,
        &context.analysis.html,
        context.analysis.pdf,
    ))
    .await
    else {
        tracing::error!(watch_id = %watch.id, "comparison pipeline panicked");
        return Err(FetchError::unusable(
            &page,
            "could not extract content: internal error while processing the page".into(),
        ));
    };
    match result {
        Ok(out) => {
            if out.include_matched_nothing {
                tracing::warn!(
                    watch_id = %watch.id,
                    include_selectors = ?c.include_selectors,
                    "include selectors matched nothing"
                );
            }
            page.text = out.text;
            Ok((page, out.include_matched_nothing))
        }
        Err(e) => {
            let message = match e {
                pipeline::PipelineError::Filter(e) => format!("could not apply filters: {e}"),
                other => format!("could not extract content: {other}"),
            };
            Err(FetchError::unusable(&page, message))
        }
    }
}

/// The timing this check was scheduled with.
fn claim(watch: &Claimed) -> watches::Claim<'_> {
    watches::Claim {
        version: watch.updated_at,
        interval_secs: watch.config.interval_secs,
        schedule: &watch.config.schedule,
    }
}

fn failed(err: FetchError) -> FetchResult {
    FetchResult {
        outcome: Err(err),
        attempts: 0,
        duration: Duration::ZERO,
    }
}

/// Wait for this worker's turn on `origin`, `gap` after the previous request
/// from any worker. A database hiccup never blocks the check.
async fn pace(pool: &PgPool, origin: &str, gap: Duration, on_pace: &(dyn Fn(Duration) + Sync)) {
    if gap.is_zero() {
        return;
    }
    match hosts::reserve_slot(pool, origin, gap).await {
        Ok(wait) => {
            if !wait.is_zero() {
                on_pace(wait);
                tokio::time::sleep(wait).await;
            }
        }
        Err(e) => tracing::warn!(error = %e, "could not reserve a request slot; fetching anyway"),
    }
}

/// Whether robots.txt lets Lookout fetch `url`. The file is cached per
/// origin for a day. A missing (4xx) file allows everything; so does one
/// that cannot be read (5xx, timeout), which is retried after an hour,
/// because a monitor must not go quiet when a site is failing.
async fn robots_allow(
    pool: &PgPool,
    fetcher: &Fetcher,
    politeness: &Politeness,
    watch: &Claimed,
    url: &Url,
    on_pace: &(dyn Fn(Duration) + Sync),
) -> sqlx::Result<bool> {
    if !politeness.respect_robots || watch.config.ignore_robots {
        return Ok(true);
    }
    let origin = url.origin().ascii_serialization();
    let fresh = hosts::cached_robots(pool, &origin).await?.filter(|r| {
        let ttl = match r.robots_status {
            Some(200..500) => ROBOTS_TTL,
            _ => ROBOTS_RETRY,
        };
        r.age_secs < ttl.as_secs_f64()
    });
    let text = match fresh {
        Some(cached) => cached.robots_txt,
        None => {
            pace(pool, &origin, politeness.min_gap, on_pace).await;
            let (status, text) = match fetcher.robots(url).await {
                Some((status, body)) => {
                    (Some(status), (200..300).contains(&status).then_some(body))
                }
                None => (None, None),
            };
            hosts::store_robots(pool, &origin, status, text.as_deref()).await?;
            text
        }
    };
    let mut path = url.path().to_owned();
    if let Some(query) = url.query() {
        path.push('?');
        path.push_str(query);
    }
    // Rules are matched against the user agent this watch actually sends.
    let agent = watch
        .config
        .request
        .user_agent
        .as_deref()
        .map(robots::product_token);
    let agent = agent.as_deref().unwrap_or(fetcher.robots_agent());
    Ok(text.is_none_or(|t| robots::allows(&t, agent, &path)))
}

#[derive(Debug, Clone)]
struct RenderMeta {
    render_mode: &'static str,
    screenshot_png: Option<Vec<u8>>,
    fallback_reason: Option<String>,
}

impl RenderMeta {
    fn http() -> Self {
        Self {
            render_mode: "http",
            screenshot_png: None,
            fallback_reason: None,
        }
    }
}

/// Render through the optional browser sidecar (#97, #100), falling back to
/// plain HTTP fetch on sidecar unavailability, timeout or 5xx (#102).
#[allow(clippy::too_many_arguments)]
async fn fetch_browser_or_fallback(
    pool: &PgPool,
    fetcher: &Fetcher,
    context: &Context,
    watch: &Claimed,
    url: &Url,
    request: &Request,
    validators: &Validators,
    accept: AcceptMode,
    (origin, gap): (&str, Duration),
    on_pace: &(dyn Fn(Duration) + Sync),
    meta: &mut RenderMeta,
) -> FetchResult {
    // Enforce top-level SSRF guard before talking to the sidecar as well.
    if let Err(blocked) = context.data.ssrf.check_url(url) {
        return failed(FetchError::not_sent(blocked.to_string()));
    }

    let Some(browser) = &context.browser else {
        METRICS
            .render_failures
            .get_or_create(&[("reason", "disabled")])
            .inc();
        let reason = "Browser sidecar is not configured; used plain HTTP fetch".to_owned();
        tracing::warn!(
            watch_id = %watch.id,
            reason = %reason,
            "browser render requested but LOOKOUT_BROWSER_URL is unset; falling back to plain HTTP"
        );
        meta.render_mode = "http";
        meta.fallback_reason = Some(reason);
        return fetcher
            .fetch_request_with_mode(url, request, validators, accept, move || {
                pace(pool, origin, gap, on_pace)
            })
            .await;
    };

    pace(pool, origin, gap, on_pace).await;

    let timeout = watch
        .config
        .request
        .timeout_secs
        .map(|s| Duration::from_secs(u64::from(s)).min(browser.timeout()))
        .unwrap_or_else(|| browser.timeout());
    let render_req = RenderRequest {
        url: url.to_string(),
        viewport: Viewport {
            width: watch.config.viewport_width,
            height: watch.config.viewport_height,
        },
        wait_until: watch.config.wait_until.clone(),
        mask_selectors: watch.config.mask_selectors.clone(),
        timeout_ms: timeout.as_millis() as u64,
        user_agent: watch.config.request.user_agent.clone(),
        headers: request
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.expose().to_owned()))
            .collect(),
    };

    match browser.render(&render_req).await {
        Ok(rendered) => {
            tracing::info!(
                watch_id = %watch.id,
                status = rendered.status_code,
                masked_count = rendered.masked_count,
                blocked_requests = rendered.blocked_requests,
                duration_ms = rendered.duration.as_millis() as u64,
                truncated_height = rendered.truncated_height,
                "browser render finished"
            );
            meta.render_mode = "browser";
            meta.screenshot_png = Some(rendered.screenshot_png);
            meta.fallback_reason = None;
            FetchResult {
                outcome: Ok(Page {
                    status: rendered.status_code,
                    final_url: rendered.final_url,
                    content_type: rendered.content_type,
                    text: rendered.html,
                    raw_bytes: None,
                    truncated: false,
                    validators: Validators::default(),
                }),
                attempts: 1,
                duration: rendered.duration,
            }
        }
        Err(err) if err.should_fallback() => {
            let reason = err.fallback_reason();
            tracing::warn!(
                watch_id = %watch.id,
                reason = %reason,
                error = %err,
                "browser sidecar render failed; falling back to plain HTTP fetch"
            );
            meta.render_mode = "http";
            meta.screenshot_png = None;
            meta.fallback_reason = Some(reason);
            fetcher
                .fetch_request_with_mode(url, request, validators, accept, move || {
                    pace(pool, origin, gap, on_pace)
                })
                .await
        }
        Err(RenderError::SsrfBlocked(msg)) => failed(FetchError::not_sent(msg)),
        Err(RenderError::InvalidSelector { message, .. }) => failed(FetchError::not_sent(message)),
        Err(other) => failed(FetchError::not_sent(other.to_string())),
    }
}

#[derive(Debug, Clone, Copy)]
struct Recorded {
    checked_at: DateTime<Utc>,
    duration_ms: i32,
    /// From the watch's schedule; `None` means `interval_secs`.
    next: Option<DateTime<Utc>>,
}

#[allow(clippy::too_many_arguments)]
async fn record_page(
    pool: &PgPool,
    analysis: &AnalysisConfig,
    storage: &BodyStorage,
    screenshots: Option<&ScreenshotStore>,
    watch: &Claimed,
    previous: Option<Baseline>,
    page: &Page,
    render_meta: RenderMeta,
    at: Recorded,
    include_matched_nothing: bool,
) -> sqlx::Result<Outcome> {
    // The pipeline already normalised the text.
    let body = page.text.clone();
    let hash = content_hash(&body);

    // Run pixel diff outside the database transaction when both current and
    // previous screenshots exist (#99).
    let visual_diff: Option<VisualDiff> = match (
        &render_meta.screenshot_png,
        previous.as_ref().and_then(|p| p.screenshot_ref.as_deref()),
        screenshots,
    ) {
        (Some(curr_png), Some(prev_ref), Some(store)) => match store.get_png(prev_ref).await {
            Ok(Some(prev_png)) => {
                let curr_clone = curr_png.clone();
                match tokio::task::spawn_blocking(move || {
                    visual::compare_pngs(&prev_png, &curr_clone)
                })
                .await
                {
                    Ok(Ok(diff)) => Some(diff),
                    Ok(Err(e)) => {
                        tracing::warn!(watch_id = %watch.id, error = %e, "visual diff failed");
                        None
                    }
                    Err(e) => {
                        tracing::warn!(watch_id = %watch.id, error = %e, "visual diff task panicked");
                        None
                    }
                }
            }
            Ok(None) => {
                tracing::warn!(watch_id = %watch.id, key = prev_ref, "previous screenshot missing from store");
                None
            }
            Err(e) => {
                tracing::warn!(watch_id = %watch.id, error = %e, "could not read previous screenshot");
                None
            }
        },
        _ => None,
    };

    let visual_changed = visual_diff
        .as_ref()
        .is_some_and(|d| d.change_pct > 0.0 && d.change_pct >= watch.config.visual_threshold_pct);
    let unchanged = previous
        .as_ref()
        .is_some_and(|p| (page.not_modified() || p.content_hash == hash) && !visual_changed);

    // Prepare (compress / offload) and upload screenshots outside the DB transaction
    // so object-store I/O never holds a Postgres row lock.
    let prepared_body = if unchanged {
        None
    } else {
        Some(storage.prepare_body(&body).await)
    };

    let mut uploaded_screenshot: Option<(String, i32)> = None;
    let mut uploaded_diff: Option<(String, i32)> = None;
    let need_baseline_screenshot = unchanged
        && previous
            .as_ref()
            .is_some_and(|p| p.screenshot_ref.is_none());

    if (!unchanged || need_baseline_screenshot)
        && let Some(png_bytes) = render_meta.screenshot_png
    {
        match screenshots {
            Some(store) => match store.put_png(png_bytes).await {
                Ok((key, bytes)) => uploaded_screenshot = Some((key.as_str().to_owned(), bytes)),
                Err(e) => {
                    tracing::warn!(watch_id = %watch.id, error = %e, "could not store screenshot PNG");
                }
            },
            None => {
                tracing::warn!(
                    watch_id = %watch.id,
                    "screenshot captured but no screenshot store (LOOKOUT_SCREENSHOT_DIR or object store) is configured"
                );
            }
        }
    }

    let visual_change_pct = visual_diff.as_ref().map(|d| d.change_pct);
    if !unchanged
        && previous.is_some()
        && let (Some(vd), Some(store)) = (visual_diff, screenshots)
    {
        match store.put_png(vd.diff_png).await {
            Ok((key, bytes)) => uploaded_diff = Some((key.as_str().to_owned(), bytes)),
            Err(e) => {
                tracing::warn!(watch_id = %watch.id, error = %e, "could not store visual diff PNG");
            }
        }
    }

    async fn cleanup_uploads(
        screenshots: Option<&ScreenshotStore>,
        shot: Option<String>,
        diff: Option<String>,
    ) {
        if let Some(store) = screenshots {
            if let Some(key) = shot {
                let _ = store.delete(&key).await;
            }
            if let Some(key) = diff {
                let _ = store.delete(&key).await;
            }
        }
    }

    let mut tx = pool.begin().await?;
    if !watches::lock_claim(&mut tx, watch.id, watch.lease_token).await? {
        drop(tx);
        if let Some(p) = &prepared_body {
            storage.discard_prepared(p).await;
        }
        cleanup_uploads(
            screenshots,
            uploaded_screenshot.map(|(k, _)| k),
            uploaded_diff.map(|(k, _)| k),
        )
        .await;
        return Ok(Outcome::LeaseLost);
    }
    if !page.not_modified() {
        let empty_checks = watches::record_include_health(
            &mut *tx,
            watch.id,
            include_matched_nothing,
            watch.updated_at,
        )
        .await?;
        if empty_checks == Some(SELECTOR_WARN_THRESHOLD) {
            tracing::warn!(
                watch_id = %watch.id,
                checks = empty_checks,
                "include selectors have matched nothing for several checks; the watch shows a warning"
            );
        }
    }

    if unchanged && let Some(prev) = previous.as_ref() {
        let v = &page.validators;
        if !v.is_empty() && (v.etag != prev.etag || v.last_modified != prev.last_modified) {
            snapshots::update_validators(
                &mut *tx,
                prev.id,
                v.etag.as_deref(),
                v.last_modified.as_deref(),
            )
            .await?;
        }
        if let Some((ref key, bytes)) = uploaded_screenshot {
            snapshots::attach_screenshot(&mut *tx, prev.id, key, bytes).await?;
        }
        if watch.config.render_mode == "browser" {
            watches::record_render_fallback(
                &mut *tx,
                watch.id,
                render_meta.fallback_reason.as_deref(),
            )
            .await?;
        }
        watches::finish_versioned(
            &mut *tx,
            watch.id,
            watch.claimed_at,
            at.checked_at,
            Finish::Unchanged,
            at.next,
            Some(claim(watch)),
        )
        .await?;
        if let Err(e) = tx.commit().await {
            cleanup_uploads(
                screenshots,
                uploaded_screenshot.map(|(k, _)| k),
                uploaded_diff.map(|(k, _)| k),
            )
            .await;
            return Err(e);
        }
        return Ok(Outcome::Unchanged);
    }

    let snapshot_id = match snapshots::insert_prepared(
        &mut *tx,
        &NewSnapshot {
            watch_id: watch.id,
            fetched_at: at.checked_at,
            status_code: Some(i32::from(page.status)),
            final_url: Some(&page.final_url),
            content_type: page.content_type.as_deref(),
            content: Some((&hash, &body)),
            truncated: page.truncated,
            error: None,
            duration_ms: at.duration_ms,
            etag: page.validators.etag.as_deref(),
            last_modified: page.validators.last_modified.as_deref(),
            render_mode: Some(render_meta.render_mode),
            screenshot_ref: uploaded_screenshot.as_ref().map(|(k, _)| k.as_str()),
            screenshot_bytes: uploaded_screenshot.as_ref().map_or(0, |(_, b)| *b),
            render_fallback_reason: render_meta.fallback_reason.as_deref(),
        },
        prepared_body.as_ref(),
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            drop(tx);
            if let Some(p) = &prepared_body {
                storage.discard_prepared(p).await;
            }
            cleanup_uploads(
                screenshots,
                uploaded_screenshot.map(|(k, _)| k),
                uploaded_diff.map(|(k, _)| k),
            )
            .await;
            return Err(e);
        }
    };

    let outcome = match previous {
        None => Outcome::Baseline,
        Some(previous) => {
            let diff = unified_diff(
                &previous.body,
                &body,
                &format!("before {}", previous.fetched_at.to_rfc3339()),
                &format!("after {}", at.checked_at.to_rfc3339()),
            );
            // The trusted baseline is loaded first: parsed documents are not
            // `Send`, so no await may happen while one is alive.
            let trusted = match watch.baseline_snapshot_id.filter(|id| *id != previous.id) {
                Some(id) => snapshots::good_with_storage(&mut *tx, id, storage).await?,
                None => None,
            };
            let found = {
                let after = Document::new(&body, page.content_type.as_deref(), &analysis.html);
                let response = Response {
                    status: Some(page.status),
                    final_url: Some(&page.final_url),
                };
                let compare = |before: &Baseline, compared_to, v_pct| {
                    let doc =
                        Document::new(&before.body, before.content_type.as_deref(), &analysis.html);
                    evaluate(
                        analysis,
                        watch,
                        before,
                        &doc,
                        &after,
                        response,
                        compared_to,
                        v_pct,
                    )
                };
                let found = compare(&previous, Comparison::Previous, visual_change_pct);
                match &trusted {
                    Some(t) => {
                        signals::merge_baseline(found, compare(t, Comparison::Baseline, None))
                    }
                    None => found,
                }
            };
            // Trigger rules decide whether the change alerts; it is always
            // recorded.
            let triggered = watch.config.trigger_rules.evaluate(&ChangeFacts {
                before: &previous.body,
                after: &body,
                added: diff.added,
                removed: diff.removed,
                diff: &diff.unified,
            });
            if let Err(reason) = &triggered {
                tracing::info!(watch_id = %watch.id, reason, "change recorded without alerts");
            }
            insert_change(
                &mut tx,
                analysis,
                storage,
                watch,
                previous.id,
                snapshot_id,
                at,
                (&diff.unified, diff.added, diff.removed),
                &found,
                triggered.is_ok(),
                (
                    uploaded_diff.as_ref().map(|(k, _)| k.as_str()),
                    uploaded_diff.as_ref().map_or(0, |(_, b)| *b),
                    visual_change_pct,
                ),
            )
            .await?;
            Outcome::Changed
        }
    };
    let finish = if outcome == Outcome::Changed {
        Finish::Changed
    } else {
        Finish::Baseline
    };
    if watch.config.render_mode == "browser" {
        watches::record_render_fallback(&mut *tx, watch.id, render_meta.fallback_reason.as_deref())
            .await?;
    }
    watches::finish_versioned(
        &mut *tx,
        watch.id,
        watch.claimed_at,
        at.checked_at,
        finish,
        at.next,
        Some(claim(watch)),
    )
    .await?;
    if let Err(e) = tx.commit().await {
        if let Some(p) = &prepared_body {
            storage.discard_prepared(p).await;
        }
        cleanup_uploads(
            screenshots,
            uploaded_screenshot.map(|(k, _)| k),
            uploaded_diff.map(|(k, _)| k),
        )
        .await;
        return Err(e);
    }
    Ok(outcome)
}

/// Response metadata of the new fetch, for the rules that look at it.
#[derive(Debug, Clone, Copy)]
struct Response<'a> {
    status: Option<u16>,
    final_url: Option<&'a str>,
}

#[allow(clippy::too_many_arguments)]
fn evaluate(
    analysis: &AnalysisConfig,
    watch: &Claimed,
    before: &Baseline,
    before_doc: &Document,
    after_doc: &Document,
    response: Response<'_>,
    compared_to: Comparison,
    visual_change_pct: Option<f32>,
) -> Vec<Signal> {
    let parse = |u: Option<&str>| u.and_then(|u| Url::parse(u).ok());
    let (url, before_url, watch_url) = (
        parse(response.final_url),
        parse(before.final_url.as_deref()),
        parse(Some(&watch.config.url)),
    );
    signals::evaluate(
        before_doc,
        after_doc,
        &signals::Meta {
            url: url.as_ref(),
            overrides: &watch.config.severity_overrides,
            before_url: before_url.as_ref(),
            watch_url: watch_url.as_ref(),
            before_status: before.status_code.and_then(|s| u16::try_from(s).ok()),
            status: response.status,
            script_allowlist: &watch.config.script_allowlist,
            compared_to,
            visual_change_pct,
            visual_threshold_pct: watch.config.visual_threshold_pct,
        },
        &analysis.signals,
    )
}

/// Store a change and, when `alert` is set, queue its alerts in the same
/// transaction.
#[allow(clippy::too_many_arguments)]
async fn insert_change(
    tx: &mut sqlx::PgConnection,
    analysis: &AnalysisConfig,
    storage: &BodyStorage,
    watch: &Claimed,
    from: uuid::Uuid,
    to: uuid::Uuid,
    at: Recorded,
    (diff, added, removed): (&str, i32, i32),
    found: &[Signal],
    alert: bool,
    (visual_diff_ref, visual_diff_bytes, visual_change_pct): (Option<&str>, i32, Option<f32>),
) -> sqlx::Result<()> {
    let severity = signals::overall_severity(found);
    changes::insert_with_storage(
        &mut *tx,
        &NewChange {
            watch_id: watch.id,
            from_snapshot_id: from,
            to_snapshot_id: to,
            created_at: at.checked_at,
            diff,
            added_lines: added,
            removed_lines: removed,
            signals: found,
            severity: severity.as_str(),
            // Marked pending in this transaction, before alerts are queued
            // below; the AI loop never writes severity, signals or deliveries.
            // Status-only changes have no diff for a model to explain.
            queue_ai: analysis.queue_ai && !diff.is_empty(),
            visual_diff_ref,
            visual_diff_bytes,
            visual_change_pct,
        },
        storage,
    )
    .await?;
    for signal in found {
        METRICS
            .rule_hits
            .get_or_create(&[("rule", signal.rule_id.clone())])
            .inc();
    }
    if severity == signals::Severity::Critical {
        let rules: Vec<&str> = found.iter().map(|s| s.rule_id.as_str()).collect();
        tracing::warn!(watch_id = %watch.id, ?rules, "critical change recorded");
    }
    if alert {
        crate::db::deliveries::enqueue_for_snapshot(&mut *tx, to).await?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn record_error(
    pool: &PgPool,
    analysis: &AnalysisConfig,
    storage: &BodyStorage,
    watch: &Claimed,
    previous: Option<&Baseline>,
    err: &FetchError,
    render_meta: &RenderMeta,
    at: Recorded,
) -> sqlx::Result<Outcome> {
    let message = err.kind.to_string();
    let mut tx = pool.begin().await?;
    if !watches::lock_claim(&mut tx, watch.id, watch.lease_token).await? {
        return Ok(Outcome::LeaseLost);
    }
    let snapshot_id = snapshots::insert(
        &mut *tx,
        &NewSnapshot {
            watch_id: watch.id,
            fetched_at: at.checked_at,
            status_code: err.status.map(i32::from),
            final_url: err.final_url.as_deref(),
            content_type: err.content_type.as_deref(),
            content: None,
            truncated: false,
            error: Some(&message),
            duration_ms: at.duration_ms,
            render_mode: Some(render_meta.render_mode),
            render_fallback_reason: render_meta.fallback_reason.as_deref(),
            ..NewSnapshot::default()
        },
    )
    .await?;
    // A page that answered 2xx last time and now answers with another status
    // (or from another site) is recorded as a change once, when it happens,
    // so takeovers and outages alert like content changes do.
    if watch.consecutive_failures == 0
        && err.status.is_some()
        && let Some(previous) = previous
    {
        let response = Response {
            status: err.status,
            final_url: err.final_url.as_deref(),
        };
        let found = {
            let empty = Document::empty();
            evaluate(
                analysis,
                watch,
                previous,
                &empty,
                &empty,
                response,
                Comparison::Previous,
                None,
            )
        };
        if !found.is_empty() {
            // Trigger rules apply here too: the page text is gone, so only
            // `disappears` (everything did) and `min_change_percent` (100%)
            // can match.
            let triggered = watch.config.trigger_rules.evaluate(&ChangeFacts {
                before: &previous.body,
                after: "",
                added: 0,
                removed: previous.body.lines().count() as i32,
                diff: "",
            });
            if let Err(reason) = &triggered {
                tracing::info!(watch_id = %watch.id, reason, "status change recorded without alerts");
            }
            insert_change(
                &mut tx,
                analysis,
                storage,
                watch,
                previous.id,
                snapshot_id,
                at,
                ("", 0, 0),
                &found,
                triggered.is_ok(),
                (None, 0, None),
            )
            .await?;
        }
    }
    watches::record_render_fallback(&mut *tx, watch.id, render_meta.fallback_reason.as_deref())
        .await?;
    watches::finish_versioned(
        &mut *tx,
        watch.id,
        watch.claimed_at,
        at.checked_at,
        Finish::Failed(&message),
        at.next,
        Some(claim(watch)),
    )
    .await?;
    tx.commit().await?;

    let failures = watch.consecutive_failures + 1;
    if failures >= FAILURE_WARN_THRESHOLD {
        tracing::warn!(
            watch_id = %watch.id,
            consecutive_failures = failures,
            error = %message,
            "watch keeps failing"
        );
    }
    Ok(Outcome::Error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panic_is_contained() {
        assert_eq!(contain_panic(async { 1 }).await, Some(1));
        let page = String::from("page");
        let panics = async {
            assert!(page.is_empty(), "parser bug");
        };
        assert_eq!(contain_panic(panics).await, None);
    }
}
