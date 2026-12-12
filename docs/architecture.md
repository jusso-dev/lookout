# Architecture

Lookout watches web pages and records when they change. It flags changes that
look like defacement, and sends alerts. This page describes how the pieces fit together. The
decisions behind them are recorded as [ADRs](adr/).

## Components

```mermaid
flowchart LR
    user([Browser]) -->|HTTPS| proxy[Reverse proxy<br/>Caddy / Traefik]
    proxy --> web[web<br/>nginx: UI, /config.json]
    web -->|/api/, /healthz| api[api<br/>lookout serve]
    api --> db[(Postgres 17)]
    worker[worker<br/>lookout worker] --> db
    worker -->|guarded HTTP| sites([Watched sites])
    api -->|guarded HTTP, previews| sites
    worker -->|guarded HTTP, signed| hooks([Webhook receivers])
    api -.->|test alerts| hooks
```

The same diagram in plain text:

```text
 Browser ──HTTPS──▶ reverse proxy ──▶ web (nginx) ──/api/──▶ api (lookout serve) ──▶ Postgres
                                                                   ▲
 Watched sites ◀──guarded HTTP── worker (lookout worker) ──────────┘
 Webhook receivers ◀──signed POST── worker
```

| Component | Image | Role |
| --- | --- | --- |
| `api` | `lookout-backend`, `serve` | JSON API under `/api/v1`, health checks, filter previews and test alerts. Applies database migrations on start. |
| `worker` | `lookout-backend`, `worker` | Scheduler, page checks and the alert dispatcher. Never migrates. Scale it by running more copies. |
| `web` | `lookout-web` | nginx serving the React UI, `/config.json` rendered from env at start, security headers, and the proxy to `api`. The only published service. |
| `db` | `postgres:17` | All state. No other store, queue or cache. |

One Rust binary provides every backend role
([ADR 0002](adr/0002-single-binary.md)). Postgres is the only dependency
([ADR 0003](adr/0003-postgres-only.md)).

## A check, step by step

1. **Claim.** Every `LOOKOUT_WORKER_TICK_SECS` the worker claims up to
   `LOOKOUT_WORKER_BATCH` due watches with `FOR UPDATE SKIP LOCKED`, setting a
   lease. Workers never claim the same watch twice. A crashed worker's
   watches become due again when the lease runs out
   (`backend/src/db/watches.rs`).
2. **Fetch.** Through the guarded client (`backend/src/net/`), with bounded
   concurrency overall and per host, a timeout, a body size cap, a redirect
   limit and retries with backoff
   (`backend/src/fetch/`). Every connection and every redirect hop is checked
   by the SSRF guard ([ADR 0005](adr/0005-ssrf-guard.md)).
3. **Filter and normalise.** HTML is parsed with size and depth limits, the
   watch's CSS or XPath selectors are applied, the content is extracted as
   HTML, visible text or sorted JSON, and ignore text, regex, whitespace and
   case options run (`backend/src/pipeline.rs`, [filters.md](filters.md)).
   The text is then normalised and hashed (`backend/src/content.rs`).
4. **Compare.** If the hash differs from the last snapshot, a unified diff is
   produced and the defacement rules run over the old and new documents
   ([signals.md](signals.md)). Their signals set the change's severity.
5. **Record.** In one transaction: the snapshot, the change, its signals, and,
   if the watch's trigger rules pass, one `alert_deliveries` row per mapped
   channel whose threshold the change meets
   ([ADR 0004](adr/0004-transactional-outbox.md)). Failures update
   `consecutive_failures` and `last_error` on the watch instead. The next
   check is scheduled from the watch's interval or cron schedule and active
   hours.
6. **Alert.** The dispatcher in the worker claims due deliveries, signs them
   with the channel's secret (HMAC-SHA256) and posts them through the same
   guarded client, retrying with backoff ([alerting.md](alerting.md)).
7. **Prune.** Separately, the worker prunes old snapshots, reviewed changes,
   failed checks, deliveries and audit entries in small batches, never the
   baseline or evidence of unreviewed changes ([retention.md](retention.md)).

## Data

Migrations live in `backend/migrations/` and are applied by `lookout serve`
(or `lookout migrate`). They are forward-only
([releasing.md](releasing.md#rollback)).

| Table | Holds |
| --- | --- |
| `watches` | URL, interval, selectors, extraction, ignore and trigger options, request options (secret parts encrypted), schedule, retention overrides, lease, failure counters |
| `snapshots` | Each fetch: status, final URL, content hash, normalised text, errors |
| `changes` | A detected difference: diff, signals, severity, review state |
| `alert_channels` | Webhook config and encrypted secret |
| `watch_channels` | Which channels a watch alerts |
| `alert_deliveries` | The outbox: one row per change and channel, with attempts and status |
| `tags`, `watch_tags` | Named, coloured labels and which watches carry them |
| `settings` | Instance settings set through the API, for example the retention policy |
| `audit_entries` | Destructive and bulk operations: deletes, imports, prunes |
| `import_jobs` | Each import or dry run with its report |

## Cross-cutting concerns

- **Configuration** comes only from environment variables (secrets may be
  files). The [configuration reference](configuration.md) is generated from
  `backend/src/config_reference.rs`, and a test fails if it drifts from the
  code.
- **Security**: the SSRF guard on every outbound request, encrypted channel
  secrets, hardened containers and a strict CSP. See
  [threat-model.md](threat-model.md).
- **API conventions**: [ADR 0001](adr/0001-api-conventions.md).
- **Logs** are JSON lines with request ids; secrets are never logged.
- **Packaging and release**: multi-arch images, SBOMs, provenance and
  signatures. See [releasing.md](releasing.md).

## Decision records

| ADR | Decision |
| --- | --- |
| [0001](adr/0001-api-conventions.md) | API conventions: `/api/v1`, error envelope, cursor pagination |
| [0002](adr/0002-single-binary.md) | One backend binary with subcommands |
| [0003](adr/0003-postgres-only.md) | Postgres as the only stateful dependency |
| [0004](adr/0004-transactional-outbox.md) | Transactional outbox for alerts |
| [0005](adr/0005-ssrf-guard.md) | SSRF guard in the resolver and on every redirect |
| [0006](adr/0006-release-pipeline.md) | Release pipeline: native multi-arch builds, attestations and keyless signing |

New ADRs copy the format of an existing one: context, decision,
consequences. Number them in order and never rewrite an accepted ADR;
supersede it with a new one.
