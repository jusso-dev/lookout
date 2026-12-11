//! The AI loop, run by `lookout worker` beside the check and alert loops.
//!
//! Checks only mark a new change `pending` (in the same transaction that
//! stores it and queues its alerts); this loop picks pending changes up
//! later. So a slow or failing provider never delays a check or an alert,
//! and the result can only add advisory fields to the change.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use sqlx::PgPool;

use super::redact::Redacted;
use super::{AiError, Analysed, ChangeAnalyser, Classification, DiffInput, PROMPT_VERSION};
use crate::config::AiConfig;
use crate::db::ai::{self, Outcome, Pending};
use crate::metrics::METRICS;
use crate::signals::Severity;

/// Changes analysed per tick.
const BATCH: i64 = 4;

pub struct Runner {
    pool: PgPool,
    analyser: Arc<dyn ChangeAnalyser>,
    config: AiConfig,
    tick: Duration,
    deadline: Duration,
}

/// One provider operation's result: value, or the error message to keep.
type Step<T> = Result<Analysed<T>, AiError>;

impl Runner {
    pub fn new(
        pool: PgPool,
        analyser: Arc<dyn ChangeAnalyser>,
        config: AiConfig,
        tick: Duration,
    ) -> Self {
        Self {
            // Covers the provider's own bounded retries and their backoff.
            deadline: config.timeout * 4 + Duration::from_secs(20),
            pool,
            analyser,
            config,
            tick,
        }
    }

    /// Override the hard limit per operation (tests).
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// A claim outlives a whole batch of operations that hit the deadline.
    fn lease(&self) -> Duration {
        self.deadline * 2 * BATCH as u32 + Duration::from_secs(60)
    }

    /// Run until `shutdown` resolves. The change in progress is finished.
    pub async fn run(self, shutdown: impl std::future::Future<Output = ()>) {
        let mut ticker = tokio::time::interval(self.tick);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::pin!(shutdown);
        tracing::info!(
            provider = self.analyser.name(),
            model = self.analyser.model(),
            prompt_version = PROMPT_VERSION,
            daily_call_budget = self.config.daily_call_budget,
            "AI analysis started"
        );
        loop {
            tokio::select! {
                () = &mut shutdown => break,
                _ = ticker.tick() => {
                    if let Err(e) = self.run_once().await {
                        tracing::error!(error = %e, "AI analysis tick failed");
                    }
                }
            }
        }
        tracing::info!("AI analysis stopped");
    }

    /// Claim and analyse one batch. Returns how many changes were handled.
    pub async fn run_once(&self) -> sqlx::Result<usize> {
        ai::cancel_pending(&self.pool, true).await?;
        let claimed = ai::claim_pending(&self.pool, BATCH, self.lease().as_secs_f64()).await?;
        let n = claimed.len();
        for pending in claimed {
            self.analyse(&pending).await?;
        }
        Ok(n)
    }

    async fn analyse(&self, p: &Pending) -> sqlx::Result<()> {
        if !ai::claim_current(&self.pool, p.id, p.claim).await? {
            return Ok(());
        }
        let input = Redacted::new(
            &DiffInput {
                url: &p.watch_url,
                diff: &p.diff,
                signals: &p.signals,
                severity: Severity::parse(&p.severity).unwrap_or_default(),
            },
            self.config.max_input_chars,
        );
        // An outage usually hits both operations, so classify only runs
        // after a summary call that reached the provider.
        let summary = self
            .call("summarise", self.analyser.summarise(&input))
            .await?;
        let classification = match &summary {
            Some(Ok(_)) if !ai::claim_current(&self.pool, p.id, p.claim).await? => return Ok(()),
            Some(Ok(_)) => {
                self.call("classify", self.analyser.classify(&input))
                    .await?
            }
            _ => None,
        };
        let outcome = outcome(
            self.analyser.model(),
            summary.as_ref(),
            classification.as_ref(),
        );
        if !ai::record(&self.pool, p.id, p.claim, &outcome).await? {
            tracing::info!(change_id = %p.id, "AI result discarded: change was re-queued or deleted");
        }
        Ok(())
    }

    /// Take a call from the budget and run one operation under the hard
    /// deadline. `None` means the budget was exhausted before calling.
    async fn call<T>(
        &self,
        operation: &'static str,
        future: futures_util::future::BoxFuture<'_, Step<T>>,
    ) -> sqlx::Result<Option<Step<T>>> {
        let day = Utc::now().date_naive();
        if !ai::take_call(&self.pool, day, self.config.daily_call_budget).await? {
            METRICS.ai_budget_exhausted.inc();
            tracing::warn!(
                operation,
                daily_call_budget = self.config.daily_call_budget,
                "AI daily call budget exhausted"
            );
            return Ok(None);
        }
        let result = tokio::time::timeout(self.deadline, future)
            .await
            .unwrap_or(Err(AiError::Timeout));
        let (outcome, tokens_in, tokens_out, latency_ms) = match &result {
            Ok(a) => (
                "ok",
                a.tokens_in,
                a.tokens_out,
                Some(a.latency.as_millis() as u64),
            ),
            Err(_) => ("error", None, None, None),
        };
        METRICS
            .ai_calls
            .get_or_create(&[("operation", operation), ("outcome", outcome)])
            .inc();
        for (direction, n) in [("in", tokens_in), ("out", tokens_out)] {
            METRICS
                .ai_tokens
                .get_or_create(&[("direction", direction)])
                .inc_by(u64::from(n.unwrap_or(0)));
        }
        let tokens = i64::from(tokens_in.unwrap_or(0)) + i64::from(tokens_out.unwrap_or(0));
        if tokens > 0 {
            ai::add_tokens(&self.pool, day, tokens).await?;
        }
        // Never the prompt or reply text.
        tracing::info!(
            provider = self.analyser.name(),
            model = self.analyser.model(),
            prompt_version = PROMPT_VERSION,
            operation,
            outcome,
            tokens_in,
            tokens_out,
            latency_ms,
            error = result.as_ref().err().map(tracing::field::display),
            "AI call finished"
        );
        Ok(Some(result))
    }
}

/// Map the two operations' results to what is stored. `None` means the
/// call was not made because the budget ran out.
fn outcome<'a>(
    model: &'a str,
    summary: Option<&'a Step<Option<String>>>,
    classification: Option<&'a Step<Classification>>,
) -> Outcome<'a> {
    let summary = match summary {
        None => return Outcome::BudgetExhausted,
        Some(Err(e)) => {
            return Outcome::Failed {
                error: e.to_string(),
            };
        }
        Some(Ok(s)) => s,
    };
    let (class, error) = match classification {
        None => (
            None,
            Some("classify: daily AI call budget reached".to_owned()),
        ),
        Some(Err(e)) => (None, Some(format!("classify: {e}"))),
        Some(Ok(c)) => (Some(c), None),
    };
    // Token counts come from the provider: never trust them not to overflow.
    let add = |a: Option<u32>, b: Option<u32>| match (a, b) {
        (None, None) => None,
        _ => Some(
            i32::try_from(u64::from(a.unwrap_or(0)) + u64::from(b.unwrap_or(0)))
                .unwrap_or(i32::MAX),
        ),
    };
    let latency = summary.latency + class.map_or(Duration::ZERO, |c| c.latency);
    Outcome::Done {
        summary: summary.value.as_deref(),
        classification: class.map(|c| &c.value),
        model,
        latency_ms: i32::try_from(latency.as_millis()).unwrap_or(i32::MAX),
        tokens_in: add(summary.tokens_in, class.and_then(|c| c.tokens_in)),
        tokens_out: add(summary.tokens_out, class.and_then(|c| c.tokens_out)),
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::Verdict;

    fn ok<T>(value: T, tokens: u32) -> Step<T> {
        Ok(Analysed {
            value,
            tokens_in: Some(tokens),
            tokens_out: Some(1),
            latency: Duration::from_millis(5),
        })
    }

    #[test]
    fn outcomes() {
        assert_eq!(outcome("m", None, None), Outcome::BudgetExhausted);
        assert_eq!(
            outcome("m", Some(&Err(AiError::Timeout)), None),
            Outcome::Failed {
                error: "provider timed out".into()
            }
        );

        let summary = ok(Some("Changed.".to_owned()), 10);
        let class = ok(
            Classification {
                verdict: Verdict::BenignChurn,
                confidence: 0.5,
                reasons: vec![],
            },
            20,
        );
        let Outcome::Done {
            summary: s,
            classification: c,
            latency_ms,
            tokens_in,
            tokens_out,
            error,
            ..
        } = outcome("m", Some(&summary), Some(&class))
        else {
            panic!("expected done")
        };
        assert_eq!(s, Some("Changed."));
        assert_eq!(c.unwrap().verdict, Verdict::BenignChurn);
        assert_eq!((latency_ms, tokens_in, tokens_out), (10, Some(30), Some(2)));
        assert_eq!(error, None);

        // Summary kept when classify fails or the budget ran out in between.
        let summary = ok(Some("S.".to_owned()), 1);
        for (class, want) in [
            (
                Some(&Err(AiError::Http(500))),
                "classify: provider returned HTTP 500",
            ),
            (None, "classify: daily AI call budget reached"),
        ] {
            let Outcome::Done { summary, error, .. } = outcome("m", Some(&summary), class) else {
                panic!("expected done")
            };
            assert_eq!(summary, Some("S."));
            assert_eq!(error.as_deref(), Some(want));
        }
    }
}
