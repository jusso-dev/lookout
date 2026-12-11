//! One check: fetch, compare with the baseline, and record the outcome.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use url::Url;

use crate::config::AnalysisConfig;
use crate::content::{content_hash, normalise, unified_diff};
use crate::db::changes::{self, NewChange};
use crate::db::snapshots::{self, NewSnapshot};
use crate::db::watches::{self, Claimed, Finish};
use crate::fetch::{FetchError, FetchResult, Fetcher, Page};
use crate::filter::{self, Filters};
use crate::signals::{self, Document};

/// Warn once a watch has failed this many times in a row.
const FAILURE_WARN_THRESHOLD: i32 = 3;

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

/// Run a check for a claimed watch and store the result.
pub async fn run(
    pool: &PgPool,
    fetcher: &Fetcher,
    analysis: &AnalysisConfig,
    watch: &Claimed,
) -> sqlx::Result<Outcome> {
    let url = Url::parse(&watch.url);
    let host = url
        .as_ref()
        .ok()
        .and_then(|u| u.host_str())
        .unwrap_or_default()
        .to_owned();
    let mut fetched = match url {
        Ok(url) => fetcher.fetch(&url).await,
        Err(e) => FetchResult {
            outcome: Err(FetchError::invalid_url(e)),
            attempts: 0,
            duration: Default::default(),
        },
    };
    let filters = Filters {
        include: &watch.include_selectors,
        exclude: &watch.exclude_selectors,
        ignore: &watch.ignore_selectors,
    };
    fetched.outcome = fetched
        .outcome
        .and_then(|page| filter::apply_to_page(page, &filters, &analysis.html, watch.id));
    // Database time plus elapsed time, so api, worker and Postgres agree.
    let checked_at =
        watch.claimed_at + chrono::Duration::from_std(fetched.duration).unwrap_or_default();
    let duration_ms = i32::try_from(fetched.duration.as_millis()).unwrap_or(i32::MAX);

    let (outcome, status) = match &fetched.outcome {
        Ok(page) => {
            let outcome = record_page(pool, analysis, watch, page, checked_at, duration_ms).await?;
            (outcome, Some(page.status))
        }
        Err(err) => {
            record_error(pool, watch, err, checked_at, duration_ms).await?;
            (Outcome::Error, err.status)
        }
    };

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

async fn record_page(
    pool: &PgPool,
    analysis: &AnalysisConfig,
    watch: &Claimed,
    page: &Page,
    checked_at: DateTime<Utc>,
    duration_ms: i32,
) -> sqlx::Result<Outcome> {
    let body = normalise(&page.text);
    let hash = content_hash(&body);
    let mut tx = pool.begin().await?;
    let baseline = snapshots::latest_good(&mut *tx, watch.id).await?;

    if baseline.as_ref().is_some_and(|b| b.content_hash == hash) {
        watches::finish(
            &mut *tx,
            watch.id,
            watch.claimed_at,
            checked_at,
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
            fetched_at: checked_at,
            status_code: Some(i32::from(page.status)),
            final_url: Some(&page.final_url),
            content_type: page.content_type.as_deref(),
            content: Some((&hash, &body)),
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
                &body,
                &format!("before {}", previous.fetched_at.to_rfc3339()),
                &format!("after {}", checked_at.to_rfc3339()),
            );
            let final_url = Url::parse(&page.final_url).ok();
            let found = signals::evaluate(
                &Document::new(
                    &previous.body,
                    previous.content_type.as_deref(),
                    &analysis.html,
                ),
                &Document::new(&body, page.content_type.as_deref(), &analysis.html),
                &signals::Meta {
                    url: final_url.as_ref(),
                    overrides: &watch.severity_overrides,
                },
                &analysis.signals,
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
                    queue_ai: analysis.queue_ai,
                },
            )
            .await?;
            Outcome::Changed
        }
    };
    // Alerts commit with the change (nothing to queue for a baseline).
    crate::db::deliveries::enqueue_for_snapshot(&mut *tx, snapshot_id).await?;
    let finish = if outcome == Outcome::Changed {
        Finish::Changed
    } else {
        Finish::Baseline
    };
    watches::finish(&mut *tx, watch.id, watch.claimed_at, checked_at, finish).await?;
    tx.commit().await?;
    Ok(outcome)
}

async fn record_error(
    pool: &PgPool,
    watch: &Claimed,
    err: &FetchError,
    checked_at: DateTime<Utc>,
    duration_ms: i32,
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
    watches::finish(
        &mut *tx,
        watch.id,
        watch.claimed_at,
        checked_at,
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
