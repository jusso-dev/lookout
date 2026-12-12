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
| `lookout_checks_total` | counter | `outcome`: `baseline`, `unchanged`, `changed`, `error` |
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

AI call counters arrive with Epic 5.

An example dashboard is in
[`deploy/grafana/lookout.json`](../deploy/grafana/lookout.json) and alert
rules in [`deploy/prometheus/alerts.yml`](../deploy/prometheus/alerts.yml).
