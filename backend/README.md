# Lookout backend

One Rust crate and one binary, `lookout`, with four subcommands:

| Command | What it does |
| --- | --- |
| `lookout serve` | HTTP API on `LOOKOUT_BIND`. Applies pending migrations first. |
| `lookout worker` | Claims due watches and checks them. Never migrates. |
| `lookout migrate` | Applies pending migrations and exits. Safe to run repeatedly. |
| `lookout healthcheck [--url URL] [--timeout SECS]` | GET a URL (default `http://127.0.0.1:8080/healthz`); exit 0 on 2xx, 1 otherwise. For container health checks without curl. |

API conventions are in [docs/adr/0001-api-conventions.md](../docs/adr/0001-api-conventions.md).

## How a check works

1. Each worker tick claims up to `LOOKOUT_WORKER_BATCH` due, enabled watches
   with `UPDATE ... WHERE id IN (SELECT ... FOR UPDATE SKIP LOCKED)`, setting
   `lease_until`. Concurrent workers get disjoint sets. If a worker dies, the
   lease runs out and the watch is claimed again.
2. The page is fetched through the one guarded HTTP client
   (`src/net/client.rs`): SSRF checks on the URL, every redirect and every
   resolved address; timeout, redirect cap, body cap (streamed and cut off,
   marked `truncated`), accepted content types, charset decoding. Timeouts,
   connection errors, 5xx, 408 and 429 are retried with exponential backoff
   and jitter, honouring `Retry-After`, with at most 30 seconds of waiting.
3. For HTML pages, the watch's include, exclude and ignore selectors are
   applied (`src/filter.rs`, order in [docs/filters.md](../docs/filters.md)).
   Then the text is normalised (lines trimmed, blank lines dropped, `\n`
   endings) and hashed with SHA-256.
   - First good fetch: stored as the baseline snapshot.
   - Same hash as the last good snapshot: nothing stored, `last_checked_at` moves.
   - Different hash: new snapshot plus a change with a unified diff (3 lines
     of context). `signals::evaluate` runs the defacement rules over both
     versions and the change stores the signals and a severity
     ([docs/signals.md](../docs/signals.md)).
   - Error: a snapshot with `error` set and no hash; the baseline is
     untouched and `consecutive_failures` goes up.
4. `next_check_at` is set to the check's start time plus the interval, so
   slow fetches do not make the schedule drift.

If the change's watch is mapped to alert channels, the same transaction
queues one outbox row per channel. The worker's alert dispatcher sends them;
see [docs/alerting.md](../docs/alerting.md).

Concurrency is bounded globally (`LOOKOUT_WORKER_CONCURRENCY`) and per host
(`LOOKOUT_PER_HOST_CONCURRENCY`).

## Configuration

All configuration is environment variables. Invalid values stop startup with
an error that names the variable.

| Variable | Default | Notes |
| --- | --- | --- |
| `DATABASE_URL` | required | Secret. Also accepted as `DATABASE_URL_FILE`. |
| `LOOKOUT_ENV` | `development` | `production` refuses to start with a default or example database password, or without a real `LOOKOUT_SECRET_KEY`. |
| `LOOKOUT_BIND` | `0.0.0.0:8080` | API listen address. |
| `LOOKOUT_CORS_ORIGIN` | unset | Comma-separated UI origins allowed by CORS. Unset means same-origin only. |
| `LOOKOUT_API_MAX_PAGE_SIZE` | `200` | Largest `limit` a list endpoint accepts. |
| `LOOKOUT_LOG_FORMAT` | `json` | `json` or `text`. Filter with `RUST_LOG`. |
| `LOOKOUT_WORKER_TICK_SECS` | `15` | How often the worker looks for due watches. |
| `LOOKOUT_WORKER_BATCH` | `20` | Most watches claimed per tick. |
| `LOOKOUT_WORKER_CONCURRENCY` | `8` | Checks running at once per worker. |
| `LOOKOUT_PER_HOST_CONCURRENCY` | `2` | Checks running at once against one host. |
| `LOOKOUT_LEASE_SECS` | `300` | How long a claim lasts before another worker may take over. |
| `LOOKOUT_FETCH_TIMEOUT_SECS` | `20` | Per request. |
| `LOOKOUT_MAX_BODY_BYTES` | `5242880` | Bodies are cut off here (after decompression). |
| `LOOKOUT_MAX_REDIRECTS` | `5` | |
| `LOOKOUT_FETCH_RETRIES` | `3` | Total attempts per check, including the first. |
| `LOOKOUT_USER_AGENT` | `Lookout/<version> (+https://github.com/jusso-dev/lookout)` | |
| `LOOKOUT_SSRF_ALLOW` | unset | Comma list of CIDRs, IPs or host names that may resolve to private addresses. |
| `LOOKOUT_SSRF_ALLOW_PRIVATE` | `false` | Allow all private ranges. Cloud metadata addresses stay blocked. |
| `LOOKOUT_HTML_MAX_BYTES` | `8388608` | HTML larger than this is not parsed for filters or signals. |
| `LOOKOUT_HTML_MAX_DEPTH` | `512` | Deepest element nesting parsed. |
| `LOOKOUT_HTML_MAX_NODES` | `200000` | Most nodes parsed in one page. |
| `LOOKOUT_SHRINK_RATIO` | `0.2` | `content_shrank` fires below this fraction of the previous size. |
| `LOOKOUT_MIN_BODY_FOR_SHRINK` | `500` | Pages with less visible text (bytes) never count as shrinking. |
| `LOOKOUT_PHRASES_FILE` | unset | Extra defacement phrases, one per line, added to `src/signals/phrases.txt`. |
| `LOOKOUT_SECRET_KEY` | unset | Secret. 32 random bytes, base64 (`openssl rand -base64 32`). Encrypts alert channel secrets. Required in production. |
| `LOOKOUT_SECRET_KEY_PREVIOUS` | unset | Secret. The old key while rotating; see [alerting](../docs/alerting.md#rotating-the-key). |
| `LOOKOUT_PUBLIC_URL` | `http://localhost:8080/` | Base URL of the UI, for links in alerts. |
| `LOOKOUT_ALERT_MAX_ATTEMPTS` | `6` | Attempts per alert delivery before it is marked dead. |
| `LOOKOUT_ALERT_TICK_SECS` | `5` | How often the worker looks for alerts to send. |
| `LOOKOUT_ALERT_TIMEOUT_SECS` | `10` | Per webhook request. |

### Secrets from files

Any secret variable `X` can be given as `X_FILE`, a path to a file holding the
value (a trailing newline is ignored). If both are set, the file wins and a
warning is logged. The secrets are `DATABASE_URL`, `LOOKOUT_SECRET_KEY` and
`LOOKOUT_SECRET_KEY_PREVIOUS`.

### SSRF guard

Watches may not reach loopback, private (RFC 1918), CGNAT, link-local,
unique-local, multicast, documentation, reserved or cloud metadata addresses,
over IPv4 or IPv6 (including IPv4-mapped, IPv4-compatible, NAT64 and 6to4
forms). The check runs on the address actually connected to, so DNS
rebinding cannot bypass it, and on every redirect. A host that resolves to a
mix of public and private addresses is refused. Use `LOOKOUT_SSRF_ALLOW` for
internal sites you mean to watch. Metadata endpoints such as
`169.254.169.254` are always blocked. Alert webhooks go through the same
guarded client.

## Development

```sh
cd backend
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

Database tests need a Postgres 17 server where the user can create
databases. Set `TEST_DATABASE_URL` (or `DATABASE_URL`). Each test creates its
own `lookout_test_<random>` database, migrates it and drops it afterwards, so
tests run in parallel. Without a URL those tests print a skip message and
pass; under CI (`CI` set) a missing URL fails them instead.

Test helpers live in `tests/support/`:

- `db.rs`: the per-test database harness (`test_db!()`).
- `fixture.rs`: a scripted HTTP server. Script a path with steps such as
  `Step::html`, `Step::status`, `Step::redirect`, `Step::gzip`,
  `Step::oversized`, `Step::latin1`, `Step::bad_charset`, `.delay(..)` and
  `.slow_body(..)`; requests walk through the steps and the last one repeats.

`tests/fixtures/defacement/` holds the synthetic clean and defaced page pairs
used by `tests/corpus.rs` to measure the defacement rules' false positive and
detection rates; see its README.

Migrations are in `migrations/` and run through `sqlx::migrate!`. Queries use
runtime `sqlx::query`/`query_as`, so building never needs a database.
