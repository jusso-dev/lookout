//! Reproducible 10,000-watch scheduling load test (#152).
//!
//! Seeds `LOAD_WATCHES` (default `10_000`) enabled watches into a throwaway
//! Postgres database, runs the real Lookout [`Worker`] against an in-process
//! HTTP fixture server, measures queue lag and check throughput, and runs a
//! 10,000-watch claim-query stress pass to verify the scheduling index under
//! full backlog.
//!
//! Run from `backend/`:
//!
//! ```sh
//! DATABASE_URL=postgres://lookout:password@127.0.0.1:5432/lookout \
//!   cargo run --release --example load_test
//! ```
//!
//! Environment overrides (all optional):
//! - `LOAD_WATCHES` (default `10000`)
//! - `LOAD_INTERVAL_SECS` (default `300`, i.e. 33.3 checks/s steady state)
//! - `LOAD_DURATION_SECS` (default `30`)
//! - `LOAD_CONCURRENCY` (default `64`)
//! - `LOAD_BATCH` (default `100`)
//! - `LOAD_TICK_MS` (default `250`)
//! - `LOAD_FIXTURE_DELAY_MS` (default `5`)
//! - `LOAD_DB_MAX_CONNS` (default `32`)
//! - `LOAD_MAX_P95_LAG_SECS` (default `5.0`)
//! - `LOAD_MAX_P99_LAG_SECS` (default `10.0`)

use std::collections::HashSet;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use chrono::Utc;
use lookout::config::{FetchConfig, WorkerConfig, default_user_agent};
use lookout::db::WorkspaceId;
use lookout::db::watches::{self, WatchConfig};
use lookout::fetch::Fetcher;
use lookout::metrics::METRICS;
use lookout::net::SsrfPolicy;
use lookout::worker::Worker;
use lookout::worker::check::Context;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, Connection, Executor, PgPool};
use tokio::net::TcpListener;
use uuid::Uuid;

struct LoadConfig {
    watches: usize,
    interval_secs: i32,
    duration_secs: u64,
    concurrency: usize,
    batch: u32,
    tick_ms: u64,
    fixture_delay_ms: u64,
    db_max_conns: u32,
    max_p95_lag_secs: f64,
    max_p99_lag_secs: f64,
}

impl LoadConfig {
    fn from_env() -> Self {
        Self {
            watches: env_parse("LOAD_WATCHES", 10_000),
            interval_secs: env_parse("LOAD_INTERVAL_SECS", 300),
            duration_secs: env_parse("LOAD_DURATION_SECS", 30),
            concurrency: env_parse("LOAD_CONCURRENCY", 64),
            batch: env_parse("LOAD_BATCH", 100),
            tick_ms: env_parse("LOAD_TICK_MS", 250),
            fixture_delay_ms: env_parse("LOAD_FIXTURE_DELAY_MS", 5),
            db_max_conns: env_parse("LOAD_DB_MAX_CONNS", 32),
            max_p95_lag_secs: env_parse("LOAD_MAX_P95_LAG_SECS", 5.0),
            max_p99_lag_secs: env_parse("LOAD_MAX_P99_LAG_SECS", 10.0),
        }
    }
}

fn env_parse<T: FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

#[derive(Clone)]
struct FixtureState {
    delay: Duration,
    requests: Arc<AtomicU64>,
}

async fn start_fixture_server(delay: Duration) -> (SocketAddr, Arc<AtomicU64>) {
    let requests = Arc::new(AtomicU64::new(0));
    let state = FixtureState {
        delay,
        requests: requests.clone(),
    };
    let app = Router::new()
        .route("/watch/{id}", get(serve_watch))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fixture server");
    let addr = listener.local_addr().expect("fixture local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, requests)
}

async fn serve_watch(
    State(state): State<FixtureState>,
    Path(id): Path<usize>,
) -> impl IntoResponse {
    state.requests.fetch_add(1, Ordering::Relaxed);
    if !state.delay.is_zero() {
        tokio::time::sleep(state.delay).await;
    }
    let body = format!(
        "<!doctype html><html><head><title>Load Watch {id}</title></head>\
         <body><main><h1>Service {id}</h1>\
         <p>Routine operational status page for watch {id}. All systems nominal.</p>\
         <ul><li>Region: ap-southeast-2</li><li>Tier: standard</li><li>Check target: {id}</li></ul>\
         </main></body></html>"
    );
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], body)
}

struct EphemeralDb {
    pool: PgPool,
    admin: PgConnectOptions,
    name: String,
}

impl EphemeralDb {
    async fn create(url: &str, max_connections: u32) -> Result<Self, Box<dyn std::error::Error>> {
        let admin = PgConnectOptions::from_str(url)?;
        let name = format!("lookout_load_{}", Uuid::new_v4().simple());
        let mut conn = admin.connect().await?;
        conn.execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .await?;
        conn.close().await?;

        let pool = match PgPoolOptions::new()
            .max_connections(max_connections)
            .connect_with(admin.clone().database(&name))
            .await
        {
            Ok(pool) => pool,
            Err(err) => {
                let _ = Self::drop_named(&admin, &name).await;
                return Err(err.into());
            }
        };

        if let Err(err) = lookout::db::migrate(&pool).await {
            pool.close().await;
            let _ = Self::drop_named(&admin, &name).await;
            return Err(err.into());
        }

        Ok(Self { pool, admin, name })
    }

    async fn drop_named(
        admin: &PgConnectOptions,
        name: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut conn = admin.connect().await?;
        let drop_res = conn
            .execute(sqlx::AssertSqlSafe(format!(
                "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
            )))
            .await;
        let close_res = conn.close().await;
        drop_res?;
        close_res?;
        Ok(())
    }

    async fn drop_db(self) -> Result<(), Box<dyn std::error::Error>> {
        self.pool.close().await;
        Self::drop_named(&self.admin, &self.name)
            .await
            .map_err(|err| format!("failed to drop temporary database {}: {err}", self.name).into())
    }
}

fn percentile_f64(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn parse_histogram_quantile(rendered: &str, metric: &str, quantile: f64) -> Option<f64> {
    let prefix = format!("{metric}_bucket{{");
    let mut buckets: Vec<(f64, u64)> = Vec::new();
    for line in rendered.lines() {
        if let Some(rest) = line.strip_prefix(&prefix) {
            let (labels, count_str) = rest.split_once("} ")?;
            let le_str = labels.strip_prefix("le=\"")?.strip_suffix('"')?;
            let le = if le_str == "+Inf" {
                f64::INFINITY
            } else {
                le_str.parse::<f64>().ok()?
            };
            let count = count_str.trim().parse::<u64>().ok()?;
            buckets.push((le, count));
        }
    }
    let total = buckets.last()?.1;
    if total == 0 {
        return Some(0.0);
    }
    let target = (total as f64) * quantile;
    let mut prev_le = 0.0;
    let mut prev_count = 0u64;
    for (le, count) in buckets {
        if (count as f64) >= target {
            if !le.is_finite() {
                return Some(prev_le);
            }
            let bucket_count = count.saturating_sub(prev_count);
            if bucket_count == 0 {
                return Some(le);
            }
            let frac = (target - prev_count as f64) / (bucket_count as f64);
            return Some(prev_le + (le - prev_le) * frac.clamp(0.0, 1.0));
        }
        prev_le = le;
        prev_count = count;
    }
    None
}

fn parse_scalar_metric(rendered: &str, name: &str) -> Option<f64> {
    let prefix = format!("{name} ");
    rendered
        .lines()
        .find_map(|line| line.strip_prefix(&prefix)?.trim().parse::<f64>().ok())
}

fn parse_checks_by_outcome(rendered: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    for line in rendered.lines() {
        if let Some(rest) = line.strip_prefix("lookout_checks_total{outcome=\"")
            && let Some((outcome, count_str)) = rest.split_once("\"} ")
            && let Ok(count) = count_str.trim().parse::<u64>()
        {
            out.push((outcome.to_owned(), count));
        }
    }
    out
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = LoadConfig::from_env();
    let db_url = std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .map_err(|_| "set DATABASE_URL or TEST_DATABASE_URL to a Postgres 17 instance")?;

    let (fixture_addr, fixture_requests) =
        start_fixture_server(Duration::from_millis(cfg.fixture_delay_ms)).await;
    let db = EphemeralDb::create(&db_url, cfg.db_max_conns).await?;

    let run_result = run_load_test(&db.pool, &cfg, fixture_addr, fixture_requests).await;
    let drop_result = db.drop_db().await;
    match (run_result, drop_result) {
        (Err(run_err), Err(drop_err)) => {
            eprintln!("warning: {drop_err}");
            Err(run_err)
        }
        (Err(run_err), Ok(())) => Err(run_err),
        (Ok(()), Err(drop_err)) => Err(drop_err),
        (Ok(()), Ok(())) => Ok(()),
    }
}

async fn run_load_test(
    pool: &PgPool,
    cfg: &LoadConfig,
    fixture_addr: SocketAddr,
    fixture_requests: Arc<AtomicU64>,
) -> Result<(), Box<dyn std::error::Error>> {
    println!("# Lookout 10,000-watch scheduling load test");
    println!(
        "Config: watches={}, interval={}s, duration={}s, concurrency={}, batch={}, tick={}ms, fixture_delay={}ms, db_pool={}",
        cfg.watches,
        cfg.interval_secs,
        cfg.duration_secs,
        cfg.concurrency,
        cfg.batch,
        cfg.tick_ms,
        cfg.fixture_delay_ms,
        cfg.db_max_conns
    );

    // 1. Seed watches with uniformly staggered next_check_at across [now, now + interval_secs].
    let seed_start = Instant::now();
    let base_now = Utc::now();
    let step_ms = (f64::from(cfg.interval_secs) * 1000.0) / (cfg.watches.max(1) as f64);
    let rows: Vec<(Uuid, WatchConfig, chrono::DateTime<Utc>)> = (0..cfg.watches)
        .map(|i| {
            let offset_ms = (i as f64 * step_ms) as i64;
            let next_check_at = base_now + chrono::Duration::milliseconds(offset_ms);
            let config = WatchConfig {
                name: format!("Load Watch {i:05}"),
                url: format!("http://{fixture_addr}/watch/{i}"),
                interval_secs: cfg.interval_secs,
                enabled: true,
                ..WatchConfig::default()
            };
            (Uuid::new_v4(), config, next_check_at)
        })
        .collect();

    {
        let mut conn = pool.acquire().await?;
        watches::create_batch(&mut conn, WorkspaceId::DEFAULT, &rows).await?;
    }
    sqlx::query("ANALYZE watches").execute(pool).await?;
    let seed_elapsed = seed_start.elapsed();
    println!(
        "Seeded {} watches in {:.2}s ({:.0} watches/s)",
        cfg.watches,
        seed_elapsed.as_secs_f64(),
        cfg.watches as f64 / seed_elapsed.as_secs_f64()
    );

    // 2. Run the real Worker in steady state.
    let fetcher = Fetcher::new(
        &FetchConfig {
            timeout: Duration::from_secs(5),
            max_body_bytes: 1024 * 1024,
            max_redirects: 2,
            attempts: 1,
            user_agent: default_user_agent(),
        },
        SsrfPolicy {
            allow: vec!["127.0.0.1/32".parse()?],
            allow_private: false,
        },
    )?;

    let worker_config = WorkerConfig {
        tick: Duration::from_millis(cfg.tick_ms),
        batch: cfg.batch,
        concurrency: cfg.concurrency,
        // One local fixture server stands in for thousands of distinct customer hosts.
        per_host_concurrency: cfg.concurrency,
        lease: Duration::from_secs(60),
        shutdown_grace: Duration::from_secs(10),
        respect_robots: false,
        host_min_gap: Duration::ZERO,
    };

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let worker_handle = tokio::spawn(
        Worker::new(pool.clone(), fetcher, worker_config, Context::default()).run(async move {
            let _ = stop_rx.await;
        }),
    );

    let mut sampled_overdue_secs: Vec<f64> = Vec::new();
    let mut sampled_due_depth: Vec<f64> = Vec::new();
    let run_start = Instant::now();
    let target_end = run_start + Duration::from_secs(cfg.duration_secs);
    let mut sample_tick = tokio::time::interval(Duration::from_millis(250));
    while Instant::now() < target_end {
        sample_tick.tick().await;
        let (due_count, max_lag): (i64, f64) = sqlx::query_as(
            "SELECT count(*), \
                    coalesce(max(extract(epoch from (now() - next_check_at)))::float8, 0.0) \
             FROM watches \
             WHERE enabled AND next_check_at <= now() \
               AND (lease_until IS NULL OR lease_until <= now())",
        )
        .fetch_one(pool)
        .await?;
        sampled_due_depth.push(due_count as f64);
        sampled_overdue_secs.push(max_lag.max(0.0));
    }

    let _ = stop_tx.send(());
    worker_handle.await?;
    let steady_elapsed = run_start.elapsed().as_secs_f64();

    // Verify no watches were left leased after the worker drained (which
    // indicates a check failed to record in the database).
    let leased_after_stop: i64 =
        sqlx::query_scalar("SELECT count(*) FROM watches WHERE lease_until IS NOT NULL")
            .fetch_one(pool)
            .await?;
    let http_requests = fixture_requests.load(Ordering::Relaxed);

    sampled_overdue_secs.sort_by(f64::total_cmp);
    sampled_due_depth.sort_by(f64::total_cmp);

    let rendered = METRICS.render();
    let outcomes = parse_checks_by_outcome(&rendered);
    let total_checks: u64 = outcomes.iter().map(|(_, n)| *n).sum();
    let error_checks: u64 = outcomes
        .iter()
        .find(|(k, _)| k == "error")
        .map_or(0, |(_, n)| *n);
    let lag_count =
        parse_scalar_metric(&rendered, "lookout_queue_lag_seconds_count").unwrap_or(0.0);
    let lag_sum = parse_scalar_metric(&rendered, "lookout_queue_lag_seconds_sum").unwrap_or(0.0);
    let lag_mean = if lag_count > 0.0 {
        lag_sum / lag_count
    } else {
        0.0
    };
    let hist_p50_lag =
        parse_histogram_quantile(&rendered, "lookout_queue_lag_seconds", 0.50).unwrap_or(0.0);
    let hist_p95_lag =
        parse_histogram_quantile(&rendered, "lookout_queue_lag_seconds", 0.95).unwrap_or(0.0);
    let hist_p99_lag =
        parse_histogram_quantile(&rendered, "lookout_queue_lag_seconds", 0.99).unwrap_or(0.0);
    let check_p50 =
        parse_histogram_quantile(&rendered, "lookout_check_duration_seconds", 0.50).unwrap_or(0.0);
    let check_p95 =
        parse_histogram_quantile(&rendered, "lookout_check_duration_seconds", 0.95).unwrap_or(0.0);

    let live_p50_lag = percentile_f64(&sampled_overdue_secs, 0.50);
    let live_p95_lag = percentile_f64(&sampled_overdue_secs, 0.95);
    let live_p99_lag = percentile_f64(&sampled_overdue_secs, 0.99);
    let live_max_lag = sampled_overdue_secs.last().copied().unwrap_or(0.0);
    let depth_p95 = percentile_f64(&sampled_due_depth, 0.95);
    let depth_max = sampled_due_depth.last().copied().unwrap_or(0.0);

    println!(
        "\n## Phase 1: Steady-state worker scheduling ({} watches)",
        cfg.watches
    );
    println!("- Elapsed: {:.2}s", steady_elapsed);
    println!(
        "- Checks completed: {} ({:.1} checks/s, fixture HTTP requests: {})",
        total_checks,
        total_checks as f64 / steady_elapsed,
        fixture_requests.load(Ordering::Relaxed)
    );
    println!("- Outcomes: {:?}", outcomes);
    println!(
        "- Queue lag (worker metric): mean={:.3}s, p50={:.3}s, p95={:.3}s, p99={:.3}s (n={:.0})",
        lag_mean, hist_p50_lag, hist_p95_lag, hist_p99_lag, lag_count
    );
    println!(
        "- Live overdue lag (250ms poll): p50={:.3}s, p95={:.3}s, p99={:.3}s, max={:.3}s",
        live_p50_lag, live_p95_lag, live_p99_lag, live_max_lag
    );
    println!(
        "- Unclaimed due depth (250ms poll): p95={:.0}, max={:.0}",
        depth_p95, depth_max
    );
    println!(
        "- Check duration (worker metric): p50={:.3}s, p95={:.3}s",
        check_p50, check_p95
    );

    // 3. Burst claim-query stress pass across all 10,000 watches.
    sqlx::query(
        "UPDATE watches SET next_check_at = now() - interval '1 second', \
         lease_until = NULL, lease_token = NULL",
    )
    .execute(pool)
    .await?;

    let burst_start = Instant::now();
    let mut seen_ids: HashSet<Uuid> = HashSet::with_capacity(cfg.watches);
    let mut batch_latencies_ms: Vec<f64> = Vec::new();
    loop {
        let t0 = Instant::now();
        let claimed =
            watches::claim_due_for(pool, i64::from(cfg.batch), Duration::from_secs(300)).await?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        if claimed.is_empty() {
            break;
        }
        batch_latencies_ms.push(ms);
        for w in claimed {
            assert!(
                seen_ids.insert(w.id),
                "duplicate watch claimed during burst pass: {}",
                w.id
            );
        }
    }
    let burst_elapsed = burst_start.elapsed().as_secs_f64();
    batch_latencies_ms.sort_by(f64::total_cmp);

    println!(
        "\n## Phase 2: Full-backlog claim stress ({} due watches)",
        cfg.watches
    );
    println!(
        "- Claimed: {}/{} unique watches in {:.2}s ({:.0} watches/s across {} batches of {})",
        seen_ids.len(),
        cfg.watches,
        burst_elapsed,
        seen_ids.len() as f64 / burst_elapsed,
        batch_latencies_ms.len(),
        cfg.batch
    );
    println!(
        "- claim_due_for latency: p50={:.2}ms, p95={:.2}ms, p99={:.2}ms, max={:.2}ms",
        percentile_f64(&batch_latencies_ms, 0.50),
        percentile_f64(&batch_latencies_ms, 0.95),
        percentile_f64(&batch_latencies_ms, 0.99),
        batch_latencies_ms.last().copied().unwrap_or(0.0)
    );

    // 4. Target assertions.
    if seen_ids.len() != cfg.watches {
        return Err(format!(
            "expected {} unique claimed watches in burst pass, got {}",
            cfg.watches,
            seen_ids.len()
        )
        .into());
    }
    let claimed_checks = lag_count.round() as u64;
    if error_checks > 0 {
        return Err(format!("expected 0 failed checks, got {error_checks}").into());
    }
    if leased_after_stop > 0 {
        return Err(format!(
            "expected 0 watches still leased after worker drain, got {leased_after_stop}"
        )
        .into());
    }
    if total_checks != claimed_checks {
        return Err(format!(
            "worker claimed {claimed_checks} checks but recorded {total_checks} (fixture HTTP requests: {http_requests})"
        )
        .into());
    }
    if total_checks == 0 {
        return Err("expected steady-state worker to complete checks, got 0".into());
    }
    if hist_p95_lag > cfg.max_p95_lag_secs || live_p95_lag > cfg.max_p95_lag_secs {
        return Err(format!(
            "p95 queue lag exceeded target {:.2}s (metric={:.3}s, live={:.3}s)",
            cfg.max_p95_lag_secs, hist_p95_lag, live_p95_lag
        )
        .into());
    }
    if hist_p99_lag > cfg.max_p99_lag_secs || live_p99_lag > cfg.max_p99_lag_secs {
        return Err(format!(
            "p99 queue lag exceeded target {:.2}s (metric={:.3}s, live={:.3}s)",
            cfg.max_p99_lag_secs, hist_p99_lag, live_p99_lag
        )
        .into());
    }

    println!(
        "\nPASS: queue lag stayed within target (p95 <= {:.1}s, p99 <= {:.1}s, 0 errors).",
        cfg.max_p95_lag_secs, cfg.max_p99_lag_secs
    );
    Ok(())
}
