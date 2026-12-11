//! Prometheus metrics, served on a separate listener (`LOOKOUT_METRICS_BIND`,
//! off by default) and optionally behind a bearer token
//! (`LOOKOUT_METRICS_TOKEN`). See `docs/metrics.md`.
//!
//! Labels are small fixed sets (outcome, status, channel kind, rule id).
//! Nothing is ever labelled by URL, host or watch id, so cardinality stays
//! bounded and watched sites do not leak into metrics.

use std::net::SocketAddr;
use std::sync::LazyLock;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use prometheus_client::registry::Registry;
use sqlx::PgPool;

use crate::config::{MetricsConfig, Secret};

type Labels = [(&'static str, &'static str); 1];

pub struct Metrics {
    pub checks: Family<Labels, Counter>,
    pub check_duration: Histogram,
    pub queue_lag: Histogram,
    pub alerts: Family<Labels, Counter>,
    pub alerts_by_kind: Family<Labels, Counter>,
    pub rule_hits: Family<[(&'static str, String); 1], Counter>,
    pub http_requests: Family<Labels, Counter>,
    pub rate_limited: Counter,
    pub db_pool_in_use: Gauge,
    pub outbox_depth: Gauge,
    /// AI provider calls, by operation and outcome. Never labelled by model
    /// or prompt content.
    pub ai_calls: Family<[(&'static str, &'static str); 2], Counter>,
    pub ai_tokens: Family<Labels, Counter>,
    pub ai_budget_exhausted: Counter,
    registry: Registry,
}

/// The process-wide metrics. Recording is cheap and works whether or not
/// the endpoint is enabled.
pub static METRICS: LazyLock<Metrics> = LazyLock::new(Metrics::new);

impl Metrics {
    fn new() -> Self {
        let mut registry = Registry::with_prefix("lookout");
        let checks = Family::<Labels, Counter>::default();
        registry.register(
            "checks",
            "Checks finished, by outcome (baseline, unchanged, changed, error, skipped)",
            checks.clone(),
        );
        let check_duration = Histogram::new(exponential_buckets(0.05, 2.0, 12));
        registry.register(
            "check_duration_seconds",
            "Wall time of a check, including retries",
            check_duration.clone(),
        );
        let queue_lag = Histogram::new(exponential_buckets(0.5, 2.0, 14));
        registry.register(
            "queue_lag_seconds",
            "How late a watch was claimed after it became due",
            queue_lag.clone(),
        );
        let alerts = Family::<Labels, Counter>::default();
        registry.register(
            "alerts",
            "Alert delivery attempts, by result (sent, retry, dead)",
            alerts.clone(),
        );
        let alerts_by_kind = Family::<Labels, Counter>::default();
        registry.register(
            "alerts_sent_by_kind",
            "Alerts sent, by channel kind",
            alerts_by_kind.clone(),
        );
        let rule_hits = Family::<[(&'static str, String); 1], Counter>::default();
        registry.register(
            "rule_hits",
            "Defacement signals recorded, by rule id",
            rule_hits.clone(),
        );
        let http_requests = Family::<Labels, Counter>::default();
        registry.register(
            "http_requests",
            "API responses, by status class (2xx, 4xx, 5xx)",
            http_requests.clone(),
        );
        let rate_limited = Counter::default();
        registry.register(
            "rate_limited",
            "API requests refused with 429",
            rate_limited.clone(),
        );
        let db_pool_in_use = Gauge::default();
        registry.register(
            "db_pool_in_use",
            "Database connections in use by this process",
            db_pool_in_use.clone(),
        );
        let outbox_depth = Gauge::default();
        registry.register(
            "outbox_depth",
            "Alert deliveries waiting to be sent (worker only)",
            outbox_depth.clone(),
        );
        let ai_calls = Family::<[(&'static str, &'static str); 2], Counter>::default();
        registry.register(
            "ai_calls",
            "AI provider calls, by operation (summarise, classify) and outcome (ok, error)",
            ai_calls.clone(),
        );
        let ai_tokens = Family::<Labels, Counter>::default();
        registry.register(
            "ai_tokens",
            "AI tokens reported by the provider, by direction (in, out)",
            ai_tokens.clone(),
        );
        let ai_budget_exhausted = Counter::default();
        registry.register(
            "ai_budget_exhausted",
            "AI calls skipped because the daily call budget was used up",
            ai_budget_exhausted.clone(),
        );
        Self {
            checks,
            check_duration,
            queue_lag,
            alerts,
            alerts_by_kind,
            rule_hits,
            http_requests,
            rate_limited,
            db_pool_in_use,
            outbox_depth,
            ai_calls,
            ai_tokens,
            ai_budget_exhausted,
            registry,
        }
    }

    pub fn check(&self, outcome: &'static str, seconds: f64) {
        self.checks.get_or_create(&[("outcome", outcome)]).inc();
        self.check_duration.observe(seconds);
    }

    /// The Prometheus text format.
    pub fn render(&self) -> String {
        let mut out = String::new();
        prometheus_client::encoding::text::encode(&mut out, &self.registry)
            .expect("writing to a String cannot fail");
        out
    }
}

#[derive(Clone)]
struct MetricsState {
    token: Option<Secret>,
    pool: PgPool,
}

/// Router for the metrics listener: `GET /metrics` only.
pub fn router(token: Option<Secret>, pool: PgPool) -> Router {
    Router::new()
        .route("/metrics", get(metrics))
        .with_state(MetricsState { token, pool })
}

async fn metrics(State(state): State<MetricsState>, headers: HeaderMap) -> Response {
    if let Some(token) = &state.token {
        let given = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or_default();
        if verify_slices_are_equal(given.as_bytes(), token.expose().as_bytes()).is_err() {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Bearer")],
                "unauthorised\n",
            )
                .into_response();
        }
    }
    let in_use = state
        .pool
        .size()
        .saturating_sub(state.pool.num_idle() as u32);
    METRICS.db_pool_in_use.set(i64::from(in_use));
    (
        [(
            header::CONTENT_TYPE,
            "application/openmetrics-text; version=1.0.0; charset=utf-8",
        )],
        METRICS.render(),
    )
        .into_response()
}

/// Serve `/metrics` until `shutdown` resolves, if enabled.
pub async fn serve(
    config: &MetricsConfig,
    pool: PgPool,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let Some(bind) = config.bind else {
        return Ok(());
    };
    let listener = tokio::net::TcpListener::bind(bind).await?;
    log_listening(bind, config.token.is_some());
    axum::serve(listener, router(config.token.clone(), pool))
        .with_graceful_shutdown(shutdown)
        .await
}

fn log_listening(bind: SocketAddr, protected: bool) {
    if !protected && !bind.ip().is_loopback() {
        tracing::warn!(
            %bind,
            "metrics listen on a non-loopback address without LOOKOUT_METRICS_TOKEN"
        );
    }
    tracing::info!(%bind, protected, "metrics listening");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_without_urls() {
        METRICS.check("changed", 0.2);
        METRICS
            .rule_hits
            .get_or_create(&[("rule", "new_iframe".into())])
            .inc();
        let text = METRICS.render();
        assert!(
            text.contains("lookout_checks_total{outcome=\"changed\"}"),
            "{text}"
        );
        assert!(text.contains("lookout_check_duration_seconds_bucket"));
        assert!(text.contains("lookout_rule_hits_total{rule=\"new_iframe\"}"));
        assert!(text.ends_with("# EOF\n"));
    }
}
