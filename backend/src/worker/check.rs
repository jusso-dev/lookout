//! One check: fetch, compare with the baseline, and record the outcome.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use url::Url;

use crate::config::{AnalysisConfig, DataConfig};
use crate::content::{content_hash, unified_diff};
use crate::crypto::Keyring;
use crate::db::changes::{self, NewChange};
use crate::db::snapshots::{self, NewSnapshot};
use crate::db::watches::{self, Claimed, Finish};
use crate::fetch::{FetchError, FetchResult, Fetcher, Page};
use crate::filter::Filters;
use crate::pipeline::{self, Options};
use crate::request::{Request, RequestSecret};
use crate::schedule::Schedule;
use crate::signals::{self, Document};
use crate::trigger::ChangeFacts;

/// Warn once a watch has failed this many times in a row.
const FAILURE_WARN_THRESHOLD: i32 = 3;
/// Warn once include selectors have matched nothing this many times in a row.
pub const SELECTOR_WARN_THRESHOLD: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Baseline,
    Unchanged,
    Changed,
    Error,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Baseline => "baseline",
            Outcome::Unchanged => "unchanged",
            Outcome::Changed => "changed",
            Outcome::Error => "error",
        }
    }
}

/// What a check needs besides the database and the fetcher.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub analysis: AnalysisConfig,
    pub data: DataConfig,
    /// Opens sealed request headers and bodies.
    pub keys: Option<Keyring>,
}

/// A page after the watch's pipeline.
struct Compared {
    page: Page,
    include_matched_nothing: bool,
}

/// Run a check for a claimed watch and store the result.
pub async fn run(
    pool: &PgPool,
    fetcher: &Fetcher,
    context: &Context,
    watch: &Claimed,
) -> sqlx::Result<Outcome> {
    let config = &watch.config;
    let url = Url::parse(&config.url);
    let host = url
        .as_ref()
        .ok()
        .and_then(|u| u.host_str())
        .unwrap_or_default()
        .to_owned();
    let fetched = match (url, request(context, watch)) {
        (Ok(url), Ok(request)) => fetcher.fetch_with(&url, &request).await,
        (Err(e), _) => FetchResult {
            outcome: Err(FetchError::invalid_url(e)),
            attempts: 0,
            duration: Default::default(),
        },
        (_, Err(message)) => FetchResult {
            outcome: Err(FetchError::not_sent(message)),
            attempts: 0,
            duration: Default::default(),
        },
    };
    let outcome = fetched
        .outcome
        .and_then(|page| compare(page, context, watch));
    // Database time plus elapsed time, so api, worker and Postgres agree.
    let checked_at =
        watch.claimed_at + chrono::Duration::from_std(fetched.duration).unwrap_or_default();
    let duration_ms = i32::try_from(fetched.duration.as_millis()).unwrap_or(i32::MAX);
    let next = next_check(context, watch);

    let (result, status) = match &outcome {
        Ok(compared) => {
            let result = record_page(
                pool,
                context,
                watch,
                compared,
                checked_at,
                duration_ms,
                next,
            )
            .await?;
            (result, Some(compared.page.status))
        }
        Err(err) => {
            record_error(pool, watch, err, checked_at, duration_ms, next).await?;
            (Outcome::Error, err.status)
        }
    };

    tracing::info!(
        watch_id = %watch.id,
        host,
        status,
        duration_ms,
        attempts = fetched.attempts,
        outcome = result.as_str(),
        "check finished"
    );
    Ok(result)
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

/// Run the comparison pipeline. A page it cannot handle becomes a failed
/// fetch, so its error is recorded instead of a change built from the
/// unfiltered page.
fn compare(mut page: Page, context: &Context, watch: &Claimed) -> Result<Compared, FetchError> {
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
    match pipeline::run(
        &page.text,
        page.content_type.as_deref(),
        &options,
        &context.analysis.html,
    ) {
        Ok(out) => {
            if out.include_matched_nothing {
                tracing::warn!(
                    watch_id = %watch.id,
                    include_selectors = ?c.include_selectors,
                    "include selectors matched nothing"
                );
            }
            page.text = out.text;
            Ok(Compared {
                page,
                include_matched_nothing: out.include_matched_nothing,
            })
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

async fn record_page(
    pool: &PgPool,
    context: &Context,
    watch: &Claimed,
    compared: &Compared,
    checked_at: DateTime<Utc>,
    duration_ms: i32,
    next: Option<DateTime<Utc>>,
) -> sqlx::Result<Outcome> {
    let page = &compared.page;
    // The pipeline already normalised the text.
    let body = &page.text;
    let hash = content_hash(body);
    let mut tx = pool.begin().await?;
    let empty_checks =
        watches::record_include_health(&mut *tx, watch.id, compared.include_matched_nothing)
            .await?;
    if empty_checks == SELECTOR_WARN_THRESHOLD {
        tracing::warn!(
            watch_id = %watch.id,
            checks = empty_checks,
            "include selectors have matched nothing for several checks; the watch shows a warning"
        );
    }
    let baseline = snapshots::latest_good(&mut *tx, watch.id).await?;

    if baseline.as_ref().is_some_and(|b| b.content_hash == hash) {
        watches::finish_at(
            &mut *tx,
            watch.id,
            watch.claimed_at,
            checked_at,
            Finish::Unchanged,
            next,
        )
        .await?;
        tx.commit().await?;
        return Ok(Outcome::Unchanged);
    }

    let snapshot_id = snapshots::insert(
        &mut *tx,
        &NewSnapshot {
            watch_id: watch.id,
            fetched_at: checked_at,
            status_code: Some(i32::from(page.status)),
            final_url: Some(&page.final_url),
            content_type: page.content_type.as_deref(),
            content: Some((&hash, body)),
            truncated: page.truncated,
            error: None,
            duration_ms,
        },
    )
    .await?;

    let outcome = match baseline {
        None => Outcome::Baseline,
        Some(previous) => {
            let diff = unified_diff(
                &previous.body,
                body,
                &format!("before {}", previous.fetched_at.to_rfc3339()),
                &format!("after {}", checked_at.to_rfc3339()),
            );
            let final_url = Url::parse(&page.final_url).ok();
            let found = signals::evaluate(
                &Document::new(
                    &previous.body,
                    previous.content_type.as_deref(),
                    &context.analysis.html,
                ),
                &Document::new(body, page.content_type.as_deref(), &context.analysis.html),
                &signals::Meta {
                    url: final_url.as_ref(),
                    overrides: &watch.config.severity_overrides,
                },
                &context.analysis.signals,
            );
            changes::insert(
                &mut *tx,
                &NewChange {
                    watch_id: watch.id,
                    from_snapshot_id: previous.id,
                    to_snapshot_id: snapshot_id,
                    created_at: checked_at,
                    diff: &diff.unified,
                    added_lines: diff.added,
                    removed_lines: diff.removed,
                    signals: &found,
                    severity: signals::overall_severity(&found).as_str(),
                },
            )
            .await?;
            // Trigger rules decide whether the change alerts; it is always
            // recorded.
            let triggered = watch.config.trigger_rules.evaluate(&ChangeFacts {
                before: &previous.body,
                after: body,
                added: diff.added,
                removed: diff.removed,
                diff: &diff.unified,
            });
            match triggered {
                // Alerts commit with the change.
                Ok(()) => {
                    crate::db::deliveries::enqueue_for_snapshot(&mut *tx, snapshot_id).await?;
                }
                Err(reason) => {
                    tracing::info!(watch_id = %watch.id, reason, "change recorded without alerts");
                }
            }
            Outcome::Changed
        }
    };
    let finish = if outcome == Outcome::Changed {
        Finish::Changed
    } else {
        Finish::Baseline
    };
    watches::finish_at(
        &mut *tx,
        watch.id,
        watch.claimed_at,
        checked_at,
        finish,
        next,
    )
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

async fn record_error(
    pool: &PgPool,
    watch: &Claimed,
    err: &FetchError,
    checked_at: DateTime<Utc>,
    duration_ms: i32,
    next: Option<DateTime<Utc>>,
) -> sqlx::Result<()> {
    let message = err.kind.to_string();
    let mut tx = pool.begin().await?;
    snapshots::insert(
        &mut *tx,
        &NewSnapshot {
            watch_id: watch.id,
            fetched_at: checked_at,
            status_code: err.status.map(i32::from),
            final_url: err.final_url.as_deref(),
            content_type: err.content_type.as_deref(),
            content: None,
            truncated: false,
            error: Some(&message),
            duration_ms,
        },
    )
    .await?;
    watches::finish_at(
        &mut *tx,
        watch.id,
        watch.claimed_at,
        checked_at,
        Finish::Failed(&message),
        next,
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
    Ok(())
}
