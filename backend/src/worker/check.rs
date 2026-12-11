//! One check: fetch, compare with the previous version (and the trusted
//! baseline, if set), and record the outcome.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use url::Url;

use crate::config::AnalysisConfig;
use crate::content::{content_hash, normalise, unified_diff};
use crate::db::changes::{self, NewChange};
use crate::db::hosts;
use crate::db::snapshots::{self, Baseline, NewSnapshot};
use crate::db::watches::{self, Claimed, Finish};
use crate::fetch::{FetchError, FetchErrorKind, FetchResult, Fetcher, Page, Validators};
use crate::filter::{self, Filters};
use crate::metrics::METRICS;
use crate::robots;
use crate::signals::{self, Comparison, Document, Signal};

/// Warn once a watch has failed this many times in a row.
const FAILURE_WARN_THRESHOLD: i32 = 3;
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

/// Run a check with no host pacing and no robots.txt.
pub async fn run(
    pool: &PgPool,
    fetcher: &Fetcher,
    analysis: &AnalysisConfig,
    watch: &Claimed,
) -> sqlx::Result<Outcome> {
    run_with(pool, fetcher, analysis, &Politeness::OFF, watch).await
}

/// Run a check for a claimed watch and store the result.
pub async fn run_with(
    pool: &PgPool,
    fetcher: &Fetcher,
    analysis: &AnalysisConfig,
    politeness: &Politeness,
    watch: &Claimed,
) -> sqlx::Result<Outcome> {
    let url = Url::parse(&watch.url);
    let host = url
        .as_ref()
        .ok()
        .and_then(|u| u.host_str())
        .unwrap_or_default()
        .to_owned();
    let previous = snapshots::latest_good(pool, watch.id).await?;
    // Validators are only sent once a check has finished since the last
    // edit, so a filter change is never answered with "not modified".
    let checked_since_edit = watch.last_checked_at.is_some_and(|t| t >= watch.updated_at);
    let validators = previous
        .as_ref()
        .filter(|_| checked_since_edit)
        .map(|p| Validators {
            etag: p.etag.clone(),
            last_modified: p.last_modified.clone(),
        })
        .unwrap_or_default();

    let mut fetched = match &url {
        Err(e) => failed(FetchError::invalid_url(*e)),
        Ok(url) if !robots_allow(pool, fetcher, politeness, watch, url).await? => {
            failed(FetchError::new(FetchErrorKind::DisallowedByRobots))
        }
        Ok(url) => {
            let origin = url.origin().ascii_serialization();
            let (origin, gap) = (origin.as_str(), politeness.min_gap);
            fetcher
                .fetch_with(url, &validators, move || pace(pool, origin, gap))
                .await
        }
    };
    let filters = Filters {
        include: &watch.include_selectors,
        exclude: &watch.exclude_selectors,
        ignore: &watch.ignore_selectors,
    };
    fetched.outcome = fetched
        .outcome
        .and_then(|page| filter::apply_to_page(page, &filters, &analysis.html, watch.id))
        .and_then(|page| match previous {
            None if page.not_modified() => Err(FetchError::unusable(
                &page,
                "304 Not Modified, but no earlier version is stored".into(),
            )),
            _ => Ok(page),
        });
    // Database time plus elapsed time, so api, worker and Postgres agree.
    let checked_at =
        watch.claimed_at + chrono::Duration::from_std(fetched.duration).unwrap_or_default();
    let duration_ms = i32::try_from(fetched.duration.as_millis()).unwrap_or(i32::MAX);
    let at = Recorded {
        checked_at,
        duration_ms,
    };

    let (outcome, status) = match &fetched.outcome {
        Ok(page) => {
            let outcome = record_page(pool, analysis, watch, previous, page, at).await?;
            (outcome, Some(page.status))
        }
        Err(err) => {
            record_error(pool, analysis, watch, previous.as_ref(), err, at).await?;
            (Outcome::Error, err.status)
        }
    };

    METRICS.check(outcome.as_str(), fetched.duration.as_secs_f64());
    tracing::info!(
        watch_id = %watch.id,
        host,
        status,
        duration_ms,
        attempts = fetched.attempts,
        outcome = outcome.as_str(),
        "check finished"
    );
    Ok(outcome)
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
async fn pace(pool: &PgPool, origin: &str, gap: Duration) {
    if gap.is_zero() {
        return;
    }
    match hosts::reserve_slot(pool, origin, gap).await {
        Ok(wait) => tokio::time::sleep(wait).await,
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
) -> sqlx::Result<bool> {
    if !politeness.respect_robots || watch.ignore_robots {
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
            pace(pool, &origin, politeness.min_gap).await;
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
    Ok(text.is_none_or(|t| robots::allows(&t, fetcher.robots_agent(), &path)))
}

#[derive(Debug, Clone, Copy)]
struct Recorded {
    checked_at: DateTime<Utc>,
    duration_ms: i32,
}

async fn record_page(
    pool: &PgPool,
    analysis: &AnalysisConfig,
    watch: &Claimed,
    previous: Option<Baseline>,
    page: &Page,
    at: Recorded,
) -> sqlx::Result<Outcome> {
    let body = normalise(&page.text);
    let hash = content_hash(&body);
    let mut tx = pool.begin().await?;

    if let Some(prev) = previous
        .as_ref()
        .filter(|p| page.not_modified() || p.content_hash == hash)
    {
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
        watches::finish(
            &mut *tx,
            watch.id,
            watch.claimed_at,
            at.checked_at,
            Finish::Unchanged,
        )
        .await?;
        tx.commit().await?;
        return Ok(Outcome::Unchanged);
    }

    let snapshot_id = snapshots::insert(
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
        },
    )
    .await?;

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
                Some(id) => snapshots::good(&mut *tx, id).await?,
                None => None,
            };
            let found = {
                let after = Document::new(&body, page.content_type.as_deref(), &analysis.html);
                let response = Response {
                    status: Some(page.status),
                    final_url: Some(&page.final_url),
                };
                let compare = |before: &Baseline, compared_to| {
                    let doc =
                        Document::new(&before.body, before.content_type.as_deref(), &analysis.html);
                    evaluate(analysis, watch, before, &doc, &after, response, compared_to)
                };
                let found = compare(&previous, Comparison::Previous);
                match &trusted {
                    Some(t) => signals::merge_baseline(found, compare(t, Comparison::Baseline)),
                    None => found,
                }
            };
            insert_change(
                &mut tx,
                analysis,
                watch,
                previous.id,
                snapshot_id,
                at,
                (&diff.unified, diff.added, diff.removed),
                &found,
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
    watches::finish(&mut *tx, watch.id, watch.claimed_at, at.checked_at, finish).await?;
    tx.commit().await?;
    Ok(outcome)
}

/// Response metadata of the new fetch, for the rules that look at it.
#[derive(Debug, Clone, Copy)]
struct Response<'a> {
    status: Option<u16>,
    final_url: Option<&'a str>,
}

fn evaluate(
    analysis: &AnalysisConfig,
    watch: &Claimed,
    before: &Baseline,
    before_doc: &Document,
    after_doc: &Document,
    response: Response<'_>,
    compared_to: Comparison,
) -> Vec<Signal> {
    let parse = |u: Option<&str>| u.and_then(|u| Url::parse(u).ok());
    let (url, before_url, watch_url) = (
        parse(response.final_url),
        parse(before.final_url.as_deref()),
        parse(Some(&watch.url)),
    );
    signals::evaluate(
        before_doc,
        after_doc,
        &signals::Meta {
            url: url.as_ref(),
            overrides: &watch.severity_overrides,
            before_url: before_url.as_ref(),
            watch_url: watch_url.as_ref(),
            before_status: before.status_code.and_then(|s| u16::try_from(s).ok()),
            status: response.status,
            script_allowlist: &watch.script_allowlist,
            compared_to,
        },
        &analysis.signals,
    )
}

/// Store a change and queue its alerts in the same transaction.
#[allow(clippy::too_many_arguments)]
async fn insert_change(
    tx: &mut sqlx::PgConnection,
    analysis: &AnalysisConfig,
    watch: &Claimed,
    from: uuid::Uuid,
    to: uuid::Uuid,
    at: Recorded,
    (diff, added, removed): (&str, i32, i32),
    found: &[Signal],
) -> sqlx::Result<()> {
    let severity = signals::overall_severity(found);
    changes::insert(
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
        },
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
    crate::db::deliveries::enqueue_for_snapshot(&mut *tx, to).await?;
    Ok(())
}

async fn record_error(
    pool: &PgPool,
    analysis: &AnalysisConfig,
    watch: &Claimed,
    previous: Option<&Baseline>,
    err: &FetchError,
    at: Recorded,
) -> sqlx::Result<()> {
    let message = err.kind.to_string();
    let mut tx = pool.begin().await?;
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
            )
        };
        if !found.is_empty() {
            insert_change(
                &mut tx,
                analysis,
                watch,
                previous.id,
                snapshot_id,
                at,
                ("", 0, 0),
                &found,
            )
            .await?;
        }
    }
    watches::finish(
        &mut *tx,
        watch.id,
        watch.claimed_at,
        at.checked_at,
        Finish::Failed(&message),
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
