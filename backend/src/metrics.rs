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
    pub prune_rows: Family<Labels, Counter>,
    pub prune_bytes_freed: Counter,
    pub prune_duration: Histogram,
    pub prune_last_success: Gauge,
    pub prune_failures: Counter,
    pub worker_start: Gauge,
    /// Visual sidecar render metrics (Epic 8).
    pub render_duration: Histogram,
    pub render_failures: Family<Labels, Counter>,
    pub browser_pool_in_use: Gauge,
    pub logins: Family<Labels, Counter>,
    pub token_auth: Family<Labels, Counter>,
    pub lockouts: Counter,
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
        let prune_rows = Family::<Labels, Counter>::default();
        registry.register(
            "prune_rows",
            "Rows removed by retention pruning, by kind (changes, snapshots, error_snapshots, deliveries, audit_entries)",
            prune_rows.clone(),
        );
        let prune_bytes_freed = Counter::default();
        registry.register(
            "prune_bytes_freed",
            "Snapshot bodies, error messages and diffs freed by retention pruning, in bytes",
            prune_bytes_freed.clone(),
        );
        let prune_duration = Histogram::new(exponential_buckets(0.01, 2.0, 14));
        registry.register(
            "prune_duration_seconds",
            "Wall time of a retention prune pass",
            prune_duration.clone(),
        );
        let prune_last_success = Gauge::default();
        registry.register(
            "prune_last_success_timestamp_seconds",
            "Unix timestamp of the last successful non-dry retention prune",
            prune_last_success.clone(),
        );
        let prune_failures = Counter::default();
        registry.register(
            "prune_failures",
            "Scheduled retention prune passes that failed",
            prune_failures.clone(),
        );
        let worker_start = Gauge::default();
        registry.register(
            "worker_start_timestamp_seconds",
            "Unix timestamp when the worker's retention pruner started (worker only)",
            worker_start.clone(),
        );
        let render_duration = Histogram::new(exponential_buckets(0.1, 2.0, 12));
        registry.register(
            "render_duration_seconds",
            "Wall time of a browser sidecar render call",
            render_duration.clone(),
        );
        let render_failures = Family::<Labels, Counter>::default();
        registry.register(
            "render_failures",
            "Browser sidecar render failures, by reason",
            render_failures.clone(),
        );
        let browser_pool_in_use = Gauge::default();
        registry.register(
            "browser_pool_in_use",
            "Browser sidecar render slots currently in use",
            browser_pool_in_use.clone(),
        );
        let logins = Family::<Labels, Counter>::default();
        registry.register(
            "logins",
            "Sign-in attempts, by outcome (success, failed, locked, oidc_success, oidc_failed)",
            logins.clone(),
        );
        let token_auth = Family::<Labels, Counter>::default();
        registry.register(
            "token_auth",
            "API bearer token authentication checks, by outcome (ok, invalid)",
            token_auth.clone(),
        );
        let lockouts = Counter::default();
        registry.register(
            "lockouts",
            "Account or IP sign-in lockouts triggered",
            lockouts.clone(),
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
            prune_rows,
            prune_bytes_freed,
            prune_duration,
            prune_last_success,
            prune_failures,
            worker_start,
            render_duration,
            render_failures,
            browser_pool_in_use,
            logins,
            token_auth,
            lockouts,
            registry,
        }
    }

    pub fn check(&self, outcome: &'static str, seconds: f64) {
        self.checks.get_or_create(&[("outcome", outcome)]).inc();
        self.check_duration.observe(seconds);
    }

    /// Record rows and bytes freed by one committed non-dry deletion batch.
    pub fn record_prune_batch(&self, kind: &'static str, rows: i64, bytes: i64) {
        let rows = u64::try_from(rows).unwrap_or(0);
        if rows > 0 {
            self.prune_rows
                .get_or_create(&[("kind", kind)])
                .inc_by(rows);
        }
        let bytes = u64::try_from(bytes).unwrap_or(0);
        if bytes > 0 {
            self.prune_bytes_freed.inc_by(bytes);
        }
    }

    /// Record completion of a full non-dry retention prune pass (duration and
    /// last-success timestamp; row/byte deltas are already recorded per batch).
    pub fn record_prune_success(&self, duration_secs: f64, finished_at_unix: i64) {
        for kind in [
            "changes",
            "snapshots",
            "error_snapshots",
            "deliveries",
            "audit_entries",
        ] {
            self.prune_rows.get_or_create(&[("kind", kind)]).inc_by(0);
        }
        self.prune_duration.observe(duration_secs);
        self.prune_last_success.set(finished_at_unix);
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

    #[test]
    fn renders_prune_metrics() {
        let m = Metrics::new();
        m.record_prune_batch("changes", 3, 1024);
        m.record_prune_batch("snapshots", 5, 2048);
        m.record_prune_batch("error_snapshots", 2, 1024);
        m.record_prune_batch("deliveries", 4, 0);
        m.record_prune_batch("audit_entries", 7, 0);
        m.record_prune_success(0.12, 1_700_000_000);
        m.prune_failures.inc();
        m.worker_start.set(1_699_999_000);
        let text = m.render();
        assert!(
            text.contains("lookout_prune_rows_total{kind=\"changes\"} 3"),
            "{text}"
        );
        assert!(
            text.contains("lookout_prune_rows_total{kind=\"snapshots\"} 5"),
            "{text}"
        );
        assert!(
            text.contains("lookout_prune_rows_total{kind=\"error_snapshots\"} 2"),
            "{text}"
        );
        assert!(
            text.contains("lookout_prune_rows_total{kind=\"deliveries\"} 4"),
            "{text}"
        );
        assert!(
            text.contains("lookout_prune_rows_total{kind=\"audit_entries\"} 7"),
            "{text}"
        );
        assert!(
            text.contains("lookout_prune_bytes_freed_total 4096"),
            "{text}"
        );
        assert!(text.contains("lookout_prune_duration_seconds_bucket"));
        assert!(
            text.contains("lookout_prune_duration_seconds_count 1"),
            "{text}"
        );
        assert!(
            text.contains("lookout_prune_last_success_timestamp_seconds 1700000000"),
            "{text}"
        );
        assert!(text.contains("lookout_prune_failures_total 1"), "{text}");
        assert!(
            text.contains("lookout_worker_start_timestamp_seconds 1699999000"),
            "{text}"
        );
    }
}
