# Retention and storage

Lookout keeps snapshots, changes, failed checks, alert deliveries and audit
entries for a bounded time, so the database does not grow forever and
captured page content (which can hold personal information) does not stay
around longer than needed. For pages that show personal or authenticated
content, set a short retention on the watch.

## Policy

| Setting | Default | Applies to |
| --- | --- | --- |
| `days` | 90 (`LOOKOUT_RETENTION_DAYS`) | Successful snapshots and reviewed changes |
| `snapshots` | 200 (`LOOKOUT_RETENTION_SNAPSHOTS`) | Successful snapshots per watch |
| `errors_days` | 30 (`LOOKOUT_RETENTION_ERRORS_DAYS`) | Failed checks |
| `deliveries_days` | 90 (`LOOKOUT_RETENTION_DELIVERIES_DAYS`) | Sent and dead alert deliveries |
| `audit_days` | 365 (`LOOKOUT_RETENTION_AUDIT_DAYS`) | Audit entries |

`0` turns off that one limit. `days: 0` stops pruning by age, but the
snapshot count still applies; to keep every successful snapshot set both
`days` and `snapshots` to 0. Values resolve in this order, per field:

1. the watch's `retention_days` / `retention_snapshots` (set through
   `PATCH /api/v1/watches/{id}`, `null` to inherit);
2. the instance setting (`PUT /api/v1/settings/retention`, `null` to
   inherit);
3. the environment default.

`GET /api/v1/watches/{id}/retention` shows the resolved values, where each
came from and a plain-language summary.

## What is never pruned

- The latest successful snapshot of each watch: the baseline the next
  check compares against.
- Any snapshot a remaining change refers to.
- The trusted baseline a watch compares against.
- Unreviewed changes, so the evidence for something not yet looked at is
  kept however old it is.
- A reviewed change while one of its alert deliveries is still pending or
  retrying, or was sent within `deliveries_days`.
- A failed check that a change refers to (a status change such as a page
  that started answering 500).

A reviewed change is pruned once its newer snapshot is outside the policy;
its older snapshot then goes too unless another change needs it.

A snapshot is outside the policy when it is older than `days` or beyond the
newest `snapshots` for its watch.

## Pruning

The worker prunes every `LOOKOUT_PRUNE_INTERVAL_SECS` (an hour). Each kind
of row is deleted in batches of `LOOKOUT_PRUNE_BATCH` (500), each its own
short statement, so checks are never blocked for long; a check that runs
while pruning simply sees the rows that remain.

`POST /api/v1/admin/prune` runs a prune now; `?dry_run=true` counts what
would go without deleting anything. A real run logs the counts, bytes freed
and duration, stores them as `last_prune` (shown by `GET
/api/v1/settings/retention`) and writes an audit entry if anything was
removed. A first prune after making the policy stricter can remove a lot:
run a dry run first.

## Storage usage

`GET /api/v1/storage` returns totals, the ten largest watches and the size
of the whole database on disk. `GET /api/v1/watches/{id}/storage` returns
one watch. Sizes are the bytes of snapshot bodies, error messages and
diffs, kept in generated columns and summed through covering indexes, so
no body is read.

## Deleting a watch

`DELETE /api/v1/watches/{id}` is a hard delete: the watch and its
snapshots, changes, alert deliveries, channel mappings and tag mappings go
in one transaction. An audit entry records the watch name and the counts
removed. There is no undo. Screenshots and object storage arrive with
Epic 8 and will be removed by the same call.
