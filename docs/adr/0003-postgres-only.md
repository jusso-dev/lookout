# ADR 0003: Postgres as the only stateful dependency

- Status: accepted
- Date: 2026-12-12
- Issue: #159 (Epic #13), decided in Epic #1

## Context

Lookout needs durable storage for watches, snapshots and changes, a job queue
for due checks, an outbox for alerts, and locking so several workers can run.
Each extra service (Redis, a message broker, object storage) is something a
self-hoster has to run, secure, back up and upgrade.

## Decision

Postgres 17 is the only stateful service.

- The schedule is a column (`next_check_at`) plus a lease (`lease_until`).
  Workers claim due rows with `SELECT ... FOR UPDATE SKIP LOCKED`.
- Alerts use a transactional outbox table ([ADR 0004](0004-transactional-outbox.md)).
- Snapshot text lives in Postgres. Screenshots (Epic 8) will use a storage
  abstraction with a local volume by default.
- Queries use runtime `sqlx::query`/`query_as`, not the compile-time macros,
  so building never needs a database.

## Consequences

- One `pg_dump` backs up everything; one restore rolls back an upgrade.
- Queue throughput is bounded by Postgres. A batch claim per tick handles
  thousands of watches; the 10,000-watch load test (#152) checks the limit.
- Snapshot storage grows inside the database, so retention (Epic 14) matters.
- Postgres major upgrades need a dump and restore
  ([self-hosting.md](../self-hosting.md#postgres-major-versions)).
