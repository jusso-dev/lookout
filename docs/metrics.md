# Metrics

Lookout exposes Prometheus metrics on a **separate listener** that is off by
default. Both `lookout serve` and `lookout worker` can serve it; each
reports its own process (checks and alerts come from the worker, HTTP and
rate-limit counters from the api).

| Variable | Default | Notes |
| --- | --- | --- |
| `LOOKOUT_METRICS_BIND` | unset (off) | Address for `GET /metrics`, for example `127.0.0.1:9090`. |
| `LOOKOUT_METRICS_TOKEN` | unset | When set, scrapes must send `Authorization: Bearer <token>`. Also `LOOKOUT_METRICS_TOKEN_FILE`. |

The metrics port is never served by the api listener and is not proxied by
the web container. Bind it to loopback or a private network that only
Prometheus can reach. Binding to a non-loopback address without a token
logs a warning at start.

In compose, give `api` and `worker` a `LOOKOUT_METRICS_BIND` of
`0.0.0.0:9090` in a `docker-compose.override.yml` and scrape them from a
Prometheus on the same compose network; do not publish the port.

## Series

No series is labelled by URL, host or watch id, so watched sites never
appear in metrics and cardinality stays fixed.

| Metric | Type | Labels |
| --- | --- | --- |
| `lookout_checks_total` | counter | `outcome`: `baseline`, `unchanged`, `changed`, `error`, `skipped` (`skipped` means the worker discarded the check result after losing its claim) |
| `lookout_check_duration_seconds` | histogram | Wall time of a check including retries and host pacing. |
| `lookout_queue_lag_seconds` | histogram | How late a watch was claimed after it became due. |
| `lookout_rule_hits_total` | counter | `rule`: a rule id from `GET /api/v1/rules` |
| `lookout_alerts_total` | counter | `result`: `sent`, `retry`, `dead` |
| `lookout_alerts_sent_by_kind_total` | counter | `kind`: `webhook`, `slack`, `email` |
| `lookout_outbox_depth` | gauge | Deliveries pending, failed or held by throttling. |
| `lookout_http_requests_total` | counter | `class`: `2xx`, `3xx`, `4xx`, `5xx` |
| `lookout_rate_limited_total` | counter | Requests refused with 429. |
| `lookout_db_pool_in_use` | gauge | Database connections in use, sampled at scrape time. |
| `lookout_ai_calls_total` | counter | `operation`: `summarise`, `classify`; `outcome`: `ok`, `error`. Worker only, when AI is on ([AI analysis](ai.md)). |
| `lookout_ai_tokens_total` | counter | `direction`: `in`, `out`. Tokens the provider reported. |
| `lookout_ai_budget_exhausted_total` | counter | AI calls skipped because `LOOKOUT_AI_DAILY_CALL_BUDGET` was used up. |
| `lookout_prune_rows_total` | counter | `kind`: `changes`, `snapshots`, `error_snapshots`, `deliveries`, `audit_entries`. Non-dry retention prune runs only. |
| `lookout_prune_bytes_freed_total` | counter | Snapshot bodies, error messages and diffs freed by non-dry retention prunes, in bytes. |
| `lookout_prune_duration_seconds` | histogram | Wall time of a non-dry retention prune pass. |
| `lookout_prune_last_success_timestamp_seconds` | gauge | Unix timestamp of the last successful non-dry retention prune. |
| `lookout_prune_failures_total` | counter | Scheduled retention prune passes that failed in the worker. |
| `lookout_worker_start_timestamp_seconds` | gauge | Unix timestamp when the worker's retention pruner started (worker only). |
| `lookout_render_duration_seconds` | histogram | Wall time of browser sidecar `/render` calls (worker only, [visual comparison](visual.md)). |
| `lookout_render_failures_total` | counter | `reason`: `disabled`, `unreachable`, `timeout`, `http_5xx`, `ssrf_blocked`, `invalid_selector`, `invalid_response`, `other`. |
| `lookout_browser_pool_in_use` | gauge | Browser render slots currently occupied in the worker. |
| `lookout_logins_total` | counter | `outcome`: `success`, `failed`, `locked`, `oidc_success`, `oidc_failed`. Sign-in attempts. |
| `lookout_token_auth_total` | counter | `outcome`: `ok`, `invalid`. API bearer token authentication checks. |
| `lookout_lockouts_total` | counter | Account or IP sign-in lockouts triggered. |

## Alert recommendations

In addition to check failure, queue lag and outbox alerts, monitor the worker's
scheduled retention pruner so storage growth does not go unnoticed. Scrape worker
targets under a dedicated Prometheus job label (`job="lookout-worker"`, distinct
from the API scrape job) so manual API-triggered prunes never cause stale-prune
alerts on API targets:

- Alert if a worker has not completed a prune in over 24 hours, including a
  worker whose first prune has never succeeded after a 24-hour startup grace
  period:
  `(lookout_prune_last_success_timestamp_seconds{job="lookout-worker"} > 0 and (time() - lookout_prune_last_success_timestamp_seconds{job="lookout-worker"}) > 86400) or (lookout_prune_last_success_timestamp_seconds{job="lookout-worker"} == 0 and lookout_worker_start_timestamp_seconds{job="lookout-worker"} > 0 and (time() - lookout_worker_start_timestamp_seconds{job="lookout-worker"}) > 86400)`.
- Alert if `increase(lookout_prune_failures_total[1h]) > 0` (scheduled prune failing).

An example dashboard is in
[`deploy/grafana/lookout.json`](../deploy/grafana/lookout.json) and alert
rules in [`deploy/prometheus/alerts.yml`](../deploy/prometheus/alerts.yml).
