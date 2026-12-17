//! The outbox dispatcher, run by `lookout worker`.
//!
//! Each tick claims due deliveries with `FOR UPDATE SKIP LOCKED` (so any
//! number of workers can run), sends them one by one and records the result.
//! Failures retry after 1m, 5m, 30m, 2h, then every 12h, each with up to 10%
//! jitter, until `LOOKOUT_ALERT_MAX_ATTEMPTS`; then the delivery is `dead`.

use std::time::{Duration, Instant};

use sqlx::PgPool;

use super::{
    Alerting, ChangeEvent, DigestItem, NotifyError, SCHEMA_VERSION, change_url, diff_excerpt,
};
use crate::config::AlertConfig;
use crate::db::channels::Target;
use crate::db::deliveries::{self, Claimed, Outcome};
use crate::metrics::METRICS;
use crate::signals::Severity;

/// Wait before retry number `n` (1-based), before jitter.
const SCHEDULE: [Duration; 5] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(2 * 3600),
    Duration::from_secs(12 * 3600),
];
/// Deliveries claimed per tick.
const BATCH: u32 = 10;

/// Delay after `failed_attempts` failures: the schedule (repeating its last
/// step) plus up to 10% jitter, so a channel's backlog does not retry in step.
pub fn backoff(failed_attempts: u32) -> Duration {
    let index = (failed_attempts.max(1) as usize - 1).min(SCHEDULE.len() - 1);
    let base = SCHEDULE[index];
    let jitter_ms = rand::random_range(0..=base.as_millis() as u64 / 10);
    base + Duration::from_millis(jitter_ms)
}

/// What to record after a failed attempt.
fn after_failure(err: &NotifyError, attempts: u32, max_attempts: u32) -> Outcome<'_> {
    if err.retryable && attempts < max_attempts {
        Outcome::Retry {
            status: err.status,
            error: &err.message,
            after: backoff(attempts),
        }
    } else {
        Outcome::Dead {
            status: err.status,
            error: &err.message,
        }
    }
}

pub struct Dispatcher {
    pool: PgPool,
    alerting: Alerting,
    config: AlertConfig,
}

impl Dispatcher {
    pub fn new(pool: PgPool, alerting: Alerting, config: AlertConfig) -> Self {
        Self {
            pool,
            alerting,
            config,
        }
    }

    /// A claim outlives a whole batch of timed-out sends, so a live worker
    /// never loses its rows to another one.
    fn lease(&self) -> Duration {
        self.config.timeout * BATCH + Duration::from_secs(60)
    }

    /// Run until `shutdown` resolves. A batch in progress is finished first.
    pub async fn run(self, shutdown: impl std::future::Future<Output = ()>) {
        let mut ticker = tokio::time::interval(self.config.tick);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        tracing::info!(
            tick_secs = self.config.tick.as_secs(),
            throttle_secs = self.config.throttle.as_secs(),
            email = self.alerting.mailer.is_some(),
            "alert dispatcher started"
        );
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                _ = ticker.tick() => {
                    if let Err(e) = self.run_once().await {
                        tracing::error!(error = %e, "failed to dispatch alerts");
                    }
                }
            }
        }
        tracing::info!("alert dispatcher stopped");
    }

    /// Claim and send one batch. Returns how many deliveries were attempted.
    pub async fn run_once(&self) -> sqlx::Result<usize> {
        let claimed = deliveries::claim_due(
            &self.pool,
            i64::from(BATCH),
            self.lease().as_secs() as i64,
            self.config.throttle.as_secs() as i64,
        )
        .await?;
        let n = claimed.len();
        for delivery in claimed {
            self.deliver(delivery).await?;
        }
        METRICS
            .outbox_depth
            .set(deliveries::depth(&self.pool).await?);
        Ok(n)
    }

    async fn deliver(&self, d: Claimed) -> sqlx::Result<()> {
        let started = Instant::now();
        let attempts = u32::try_from(d.attempts).unwrap_or(u32::MAX);
        let result = if d.channel_enabled {
            let target = Target {
                id: d.channel_id,
                kind: d.channel_kind.clone(),
                config: d.channel_config.clone(),
                secret_ciphertext: d.secret_ciphertext.clone(),
            };
            let event = self.event(&d).await?;
            self.alerting.send(&target, &event).await
        } else {
            Err(NotifyError::permanent("channel was disabled"))
        };
        let outcome = match &result {
            Ok(delivered) => Outcome::Sent {
                status: delivered.status,
            },
            Err(err) => after_failure(err, attempts, self.config.max_attempts),
        };
        deliveries::record(&self.pool, d.id, &outcome).await?;

        let latency_ms = started.elapsed().as_millis() as u64;
        let (status, outcome_name) = match &outcome {
            Outcome::Sent { status } => (Some(*status), "sent"),
            Outcome::Retry { status, .. } => (*status, "retry"),
            Outcome::Dead { status, .. } => (*status, "dead"),
        };
        METRICS
            .alerts
            .get_or_create(&[("result", outcome_name)])
            .inc();
        if outcome_name == "sent" {
            METRICS
                .alerts_by_kind
                .get_or_create(&[("kind", kind_label(&d.channel_kind))])
                .inc();
        }
        let error = result.err().map(|e| e.message);
        tracing::info!(
            delivery_id = %d.id,
            change_id = %d.change_id,
            channel_id = %d.channel_id,
            channel_kind = d.channel_kind,
            attempt = attempts,
            status,
            latency_ms,
            outcome = outcome_name,
            error,
            "alert attempt finished"
        );
        Ok(())
    }

    async fn event(&self, d: &Claimed) -> sqlx::Result<ChangeEvent> {
        let public = &self.alerting.public_url;
        let digest = deliveries::digest_items(&self.pool, d.id)
            .await?
            .into_iter()
            .map(|(change_id, detected_at, severity)| DigestItem {
                change_id,
                detected_at,
                severity: Severity::parse(&severity).unwrap_or_default(),
                change_url: change_url(public, change_id),
            })
            .collect();
        Ok(ChangeEvent {
            schema: SCHEMA_VERSION,
            delivery_id: d.id,
            test: false,
            change_id: d.change_id,
            watch_id: d.watch_id,
            name: d.watch_name.clone(),
            url: d.watch_url.clone(),
            detected_at: d.detected_at,
            severity: Severity::parse(&d.severity).unwrap_or_default(),
            diff_excerpt: diff_excerpt(&d.diff),
            signals: d.signals.0.clone(),
            ai_summary: d.ai_summary.clone(),
            ai_verdict: d.ai_verdict.clone(),
            change_url: change_url(public, d.change_id),
            digest,
        })
    }
}

/// Metric label for a channel kind (a fixed set, never free text).
fn kind_label(kind: &str) -> &'static str {
    match kind {
        "webhook" => "webhook",
        "slack" => "slack",
        "teams" => "teams",
        "discord" => "discord",
        "email" => "email",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_follows_the_schedule_with_bounded_jitter() {
        let mins = |m: u64| Duration::from_secs(m * 60);
        for (failed, base) in [
            (1, mins(1)),
            (2, mins(5)),
            (3, mins(30)),
            (4, mins(120)),
            (5, mins(720)),
            (9, mins(720)),
        ] {
            for _ in 0..20 {
                let d = backoff(failed);
                assert!(d >= base && d <= base + base / 10, "{failed}: {d:?}");
            }
        }
        assert_eq!(backoff(0).as_secs() / 60, 1);
    }

    fn err(retryable: bool) -> NotifyError {
        NotifyError {
            message: "HTTP 500".into(),
            status: Some(500),
            retryable,
        }
    }

    #[test]
    fn attempts_are_capped_and_permanent_errors_stop_at_once() {
        assert!(matches!(
            after_failure(&err(true), 1, 6),
            Outcome::Retry { .. }
        ));
        assert!(matches!(
            after_failure(&err(true), 5, 6),
            Outcome::Retry { .. }
        ));
        assert!(matches!(
            after_failure(&err(true), 6, 6),
            Outcome::Dead { .. }
        ));
        assert!(matches!(
            after_failure(&err(false), 1, 6),
            Outcome::Dead { .. }
        ));
    }
}
