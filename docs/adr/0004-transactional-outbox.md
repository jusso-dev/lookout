# ADR 0004: Transactional outbox for alerts

- Status: accepted
- Date: 2026-12-12
- Issue: #159 (Epic #13), decided in #42 and #44

## Context

When a check records a change, alerts must go out, even if the worker
crashes or the receiver is down. Sending the webhook inside the check makes
the check slow and loses the alert on a crash. Sending it after commit loses
it if the process dies in between.

## Decision

In the same transaction that stores a change, insert one row per eligible
channel into `alert_deliveries`. A dispatcher in `lookout worker` claims due
rows with `FOR UPDATE SKIP LOCKED`, pushes `next_attempt_at` forward by a
lease, sends, and records `sent`, `failed` (retry with backoff and jitter) or
`dead`. Details in [alerting.md](../alerting.md).

## Consequences

- A change and its alerts are stored together or not at all.
- Delivery is at least once: a crash between sending and recording repeats a
  delivery. Each payload carries a stable `delivery_id` so receivers can drop
  duplicates.
- Any number of workers can dispatch without double-sending at the same time.
- Delivery history is queryable (`GET /changes/{id}/deliveries`), which makes
  failures visible in the UI.
