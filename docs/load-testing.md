# Load testing: 10,000 watches scheduling

This page documents the reproducible 10,000-watch scheduling load test (#152), how to run it locally, the queue-lag targets, and measured results on a stated machine.

## Goal and targets

Lookout's worker claims due watches from PostgreSQL using `FOR UPDATE SKIP LOCKED` over the partial index on `(next_check_at) WHERE enabled`. At 10,000 enabled watches, scheduling overhead must remain negligible so checks run close to their scheduled time without backlog growth:

| Metric | Target |
| --- | --- |
| Queue lag p95 (`lookout_queue_lag_seconds` and live overdue poll) | `<= 5.0 s` |
| Queue lag p99 (`lookout_queue_lag_seconds` and live overdue poll) | `<= 10.0 s` |
| Failed checks during steady state | `0` |
| Duplicate claims under full 10,000-watch backlog | `0` |

## Harness (`backend/examples/load_test.rs`)

The harness is a standalone Rust binary compiled with `--release` so it runs the real `lookout::worker::Worker`, `lookout::fetch::Fetcher`, HTML normalisation, snapshot writes, and `db::watches::claim_due_for` SQL against a real PostgreSQL 17 server and an in-process `axum` HTTP fixture server:

1. Creates a uniquely named throwaway database, applies all migrations, and drops it on exit.
2. Seeds `10,000` enabled watches via `db::watches::create_batch`, with `next_check_at` uniformly staggered across `[now, now + interval_secs]`, and runs `ANALYZE watches`.
3. **Phase 1 (steady-state worker scheduling):** runs `Worker::run` for `LOAD_DURATION_SECS` against the local fixture server (which returns a realistic HTML status page after `LOAD_FIXTURE_DELAY_MS`). Because one local fixture server stands in for thousands of distinct monitored hosts, `per_host_concurrency` is set equal to `concurrency`, `host_min_gap` is `0`, and `respect_robots` is `false`. Every 250 ms the harness polls PostgreSQL for unclaimed due watch depth and max overdue age, and on shutdown parses the worker's Prometheus `lookout_queue_lag_seconds` and `lookout_check_duration_seconds` histograms.
4. **Phase 2 (full-backlog claim stress):** marks all `10,000` watches immediately due and drains them via `claim_due_for` in batches of `LOAD_BATCH`, measuring per-batch SQL latency and verifying every watch is claimed exactly once.
5. Exits non-zero if p95/p99 queue lag exceeds the target or if any check fails.

### Running it

Point `DATABASE_URL` (or `TEST_DATABASE_URL`) at a PostgreSQL 17 server where the role can create databases, then run from the repository root:

```bash
DATABASE_URL=postgres://lookout:password@127.0.0.1:5432/lookout make load-test
```

Or directly from `backend/` with optional overrides:

```bash
DATABASE_URL=postgres://lookout:password@127.0.0.1:5432/lookout \
  LOAD_WATCHES=10000 \
  LOAD_INTERVAL_SECS=300 \
  LOAD_DURATION_SECS=30 \
  LOAD_CONCURRENCY=64 \
  LOAD_BATCH=100 \
  LOAD_TICK_MS=250 \
  LOAD_FIXTURE_DELAY_MS=5 \
  LOAD_DB_MAX_CONNS=32 \
  cargo run --release --example load_test
```

## Recorded results

### Machine specification

- **Hardware:** Apple M5 Max (18 CPU cores, 128 GB unified memory)
- **OS:** macOS (aarch64-apple-darwin)
- **Database:** PostgreSQL 17.12 (local single instance, default configuration, `max_connections=100`)
- **Build:** `cargo run --release --example load_test` (worker + fixture server + Postgres on the same host)

### Scenario A: 10,000 watches, 5-minute interval (33.3 checks/s steady state)

Command: default settings (`LOAD_WATCHES=10000`, `LOAD_INTERVAL_SECS=300`, `LOAD_DURATION_SECS=30`, `LOAD_CONCURRENCY=64`, `LOAD_BATCH=100`, `LOAD_TICK_MS=250`, `LOAD_FIXTURE_DELAY_MS=5`, `LOAD_DB_MAX_CONNS=32`).

| Metric | Observed | Target |
| --- | --- | --- |
| Seed 10,000 watches (`create_batch`) | 0.15 s (66,566 watches/s) | — |
| Steady-state checks completed (30.01 s) | 1,006 (33.5 checks/s, 0 errors) | 0 errors |
| Queue lag (worker metric mean / p50 / p95 / p99) | 0.123 s / 0.250 s / 0.475 s / 0.495 s | p95 <= 5.0 s, p99 <= 10.0 s |
| Live overdue lag (250 ms poll p50 / p95 / max) | 0.233 s / 0.244 s / 0.244 s | p95 <= 5.0 s |
| Unclaimed due depth (p95 / max) | 9 / 9 watches | — |
| Check duration (p50 / p95) | 0.025 s / 0.048 s | — |
| Full-backlog claim stress (10,000 due watches) | 0.19 s (53,343 watches/s, 0 duplicates) | 0 duplicates |
| `claim_due_for` batch latency (p50 / p95 / p99 / max) | 1.66 ms / 3.16 ms / 3.96 ms / 4.85 ms | — |

### Scenario B: 10,000 watches, 1-minute interval (166.7 checks/s steady state)

Command: `LOAD_INTERVAL_SECS=60 LOAD_DURATION_SECS=20` (all other settings default).

| Metric | Observed | Target |
| --- | --- | --- |
| Seed 10,000 watches (`create_batch`) | 0.14 s (69,638 watches/s) | — |
| Steady-state checks completed (20.01 s) | 3,358 (167.8 checks/s, 0 errors) | 0 errors |
| Queue lag (worker metric mean / p50 / p95 / p99) | 0.125 s / 0.250 s / 0.475 s / 0.495 s | p95 <= 5.0 s, p99 <= 10.0 s |
| Live overdue lag (250 ms poll p50 / p95 / max) | 0.247 s / 0.251 s / 0.252 s | p95 <= 5.0 s |
| Unclaimed due depth (p95 / max) | 42 / 43 watches | — |
| Check duration (p50 / p95) | 0.025 s / 0.048 s | — |
| Full-backlog claim stress (10,000 due watches) | 0.25 s (40,542 watches/s, 0 duplicates) | 0 duplicates |
| `claim_due_for` batch latency (p50 / p95 / p99 / max) | 1.94 ms / 3.95 ms / 4.07 ms / 5.30 ms | — |

## Observations

- At both 33.5 checks/s and 167.8 checks/s, queue lag is dominated solely by the worker's 250 ms polling tick (`mean ≈ 0.125 s`, `max live lag ≈ 0.25 s`, histogram p95 `0.475 s` because the smallest `lookout_queue_lag_seconds` histogram bucket upper bound is `0.5 s`).
- `claim_due_for` sustains 40,000–53,000 watch claims/sec with sub-5 ms p99 batch latency even when all 10,000 rows are simultaneously due, confirming the partial index on due watches avoids table scans and lock contention.
- In production with slower external origin responses (e.g. 200–500 ms per site), size `LOOKOUT_WORKER_CONCURRENCY` using Little's Law (`concurrency >= arrival_rate * avg_check_seconds`, e.g. `>= 17` for 10,000 watches at 5-minute intervals and 500 ms average latency, or `>= 85` at 1-minute intervals).
