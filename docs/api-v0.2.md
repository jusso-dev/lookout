# API additions in v0.2: watch options, retention, import and export

Request and response shapes for the endpoints added for Epics 14, 15 and 18,
for UI work. Behaviour is explained in [filters.md](filters.md),
[retention.md](retention.md) and [export-format.md](export-format.md).
Conventions follow [ADR 0001](adr/0001-api-conventions.md): JSON,
UUID ids, RFC 3339 UTC timestamps, and RFC 9457 `application/problem+json`
errors (`type`, `title`, `status`, `detail`, `request_id`, `code`, optional
`details`). Validation errors are 400 `validation_failed` with one message per
field in `details.fields`, ready to show next to the field. OpenAPI 3.1 is
available at `GET /api/v1/openapi.json` (`docs/openapi.json`) and interactive
docs at `GET /api/docs`.

## Watches

`GET /api/v1/watches`, `GET /api/v1/watches/{id}` and the create and update
responses carry these fields as well as the MVP ones:

```json
{
  "extract_mode": "html",
  "json_path": null,
  "ignore_text": [],
  "ignore_regex": [],
  "ignore_whitespace": false,
  "ignore_case": false,
  "trigger_rules": {"appears": ["x"]},
  "request": {"method": "GET", "user_agent": null, "timeout_secs": null,
              "header_names": ["authorization"], "body_set": false},
  "schedule": {"kind": "cron", "cron": "0 9 * * 1-5", "timezone": "UTC"},
  "retention_days": null,
  "retention_snapshots": null,
  "include_empty_checks": 0,
  "selector_warning": false,
  "tags": [{"id": "e3fd...", "name": "Prod", "colour": "#0F766E"}]
}
```

- `selector_warning` is true once the include selectors have matched
  nothing for three checks in a row; show it on the list and detail pages.
  `include_empty_checks` is the current run.
- `request` never contains header values or the body. Show a "set"
  indicator per name in `header_names` and for `body_set`. These two are
  response-only: do not send them back in POST or PATCH.
- `trigger_rules` and `schedule` are `{}` when unset.

`POST` and `PATCH /api/v1/watches[/{id}]` accept every field above except
the read-only ones (`include_empty_checks`, `selector_warning`, `tags`).
PATCH changes only the fields sent; `null` clears `json_path`,
`retention_days`, `retention_snapshots`, `schedule` and `request`.

| Field | Accepts |
| --- | --- |
| `include_selectors`, `exclude_selectors`, `ignore_selectors` | Up to 50 CSS or XPath selectors (`xpath:`, `/` or `(` prefix means XPath). |
| `extract_mode` | `html`, `text` or `json` |
| `json_path` | A JSONPath, only with `extract_mode: "json"` |
| `ignore_text` | Up to 20 strings, 1 to 500 characters |
| `ignore_regex` | Up to 20 patterns, 1 to 500 characters, linear-time syntax |
| `ignore_whitespace`, `ignore_case` | Booleans |
| `trigger_rules` | `{appears?: string[], disappears?: string[], regex?: string[], min_change_percent?: 0-100}` |
| `request` | `{method?: "GET"\|"HEAD"\|"POST", headers?: {name: string\|null}, body?: string\|null, user_agent?: string, timeout_secs?: 1-120}` |
| `schedule` | `{kind?: "interval"\|"cron", cron?: string, timezone?: string, active_hours?: {start: "HH:MM", end: "HH:MM", days?: [1-7]}}` |
| `retention_days` | 0 to 36500, `null` to inherit |
| `retention_snapshots` | 0 to 1000000, `null` to inherit |

Request headers: a `null` value keeps the stored value for that name (the
UI never has it); leaving `headers` out keeps all of them, and leaving
`body` out keeps the body. Omitting `request` keeps the whole object, but
sending it replaces `method`, `user_agent` and `timeout_secs`: any of those
left out go back to their defaults (GET, none, none). Moving a watch that
has stored header values or a body to another origin requires `request` in
the same PATCH (with values, not `null` placeholders, or `request: null`);
a watch without them can move with a URL-only PATCH and keeps its other
request settings. Active-hours times are stored zero-padded (`09:00`). Storing headers
or a body needs `LOOKOUT_SECRET_KEY`; without it the field error says so.

Example field errors (`Content-Type: application/problem+json`):

```json
{
  "type": "https://lookout.dev/problems/validation_failed",
  "title": "Validation failed",
  "status": 400,
  "detail": "2 fields are invalid",
  "request_id": "550e8400-e29b-41d4-a716-446655440000",
  "code": "validation_failed",
  "details": {
    "fields": {
      "ignore_regex": "\"(a\" is not a valid regular expression",
      "schedule": "cron must have five fields: minute hour day-of-month month day-of-week"
    }
  }
}
```

`GET /api/v1/watches` supports cursor pagination (`?limit=&cursor=`, returning
`next_cursor` alongside `total`; legacy `?offset=` is accepted only when
`cursor` is absent), filtering (`tag`, `enabled`, `q`, `selector_warning`),
and sorting (`sort=created_at|name|last_checked_at|next_check_at`,
`order=asc|desc`). `total` counts the filtered set.

`DELETE /api/v1/watches/{id}` is now a hard delete with an audit entry
(204). The delete dialog should say it removes the watch, all its
snapshots, changes and alert history, and cannot be undone.

## Schedule preview

`POST /api/v1/schedules/preview`

```json
{"schedule": {"kind": "cron", "cron": "0 9 * * 1-5", "timezone": "Australia/Sydney"},
 "interval_secs": 3600}
```

200:

```json
{
  "schedule": {"kind": "cron", "cron": "0 9 * * 1-5", "timezone": "Australia/Sydney"},
  "description": "At 09:00, on Monday, Tuesday, Wednesday, Thursday, and Friday.",
  "next_runs": ["2026-12-13T22:00:00Z", "2026-12-14T22:00:00Z", "2026-12-15T22:00:00Z",
                "2026-12-16T22:00:00Z", "2026-12-17T22:00:00Z"]
}
```

`next_runs` are UTC; format them in `schedule.timezone`. `description` is
null for interval schedules. Errors: 400 with `details.fields.schedule` or
`details.fields.interval_secs`.

## Tags

| Method and path | Body | Response |
| --- | --- | --- |
| `GET /api/v1/tags` | | 200 `{"items": [Tag], "next_cursor": string \| null, "palette": [{"name": "teal", "hex": "#0F766E"}, ...]}` |
| `POST /api/v1/tags` | `{"name": "Prod", "colour": "teal"}` (colour optional, a palette name or hex) | 201 `Tag`, 409 `tag_exists` |
| `PATCH /api/v1/tags/{id}` | `{"name"?, "colour"?}` | 200 `Tag`, 404, 409 `tag_exists` |
| `DELETE /api/v1/tags/{id}` | | 204 (watches keep running) |
| `PUT /api/v1/watches/{id}/tags` | `{"tag_ids": [uuid]}` (at most 20) | 200 `Watch`; 400 `details.fields.tag_ids` for unknown ids |

`Tag` is `{"id", "name", "colour", "created_at", "watch_count"}`. Every
palette colour has at least 4.5:1 contrast with white text. Names are
unique ignoring case.

## Retention and storage

`GET /api/v1/settings/retention`

```json
{
  "effective": {"days": 90, "snapshots": 200, "errors_days": 30, "deliveries_days": 90, "audit_days": 365},
  "overrides": {"days": null, "snapshots": null, "errors_days": null, "deliveries_days": null, "audit_days": null},
  "defaults":  {"days": 90, "snapshots": 200, "errors_days": 30, "deliveries_days": 90, "audit_days": 365},
  "last_prune": null
}
```

`PUT /api/v1/settings/retention` with an `overrides`-shaped object (`null`
or absent inherits the default, `0` means no limit) returns the same
shape. `last_prune` is the last real prune's report (below) or null.

`GET /api/v1/watches/{id}/retention`

```json
{
  "days": {"value": 90, "source": "default"},
  "snapshots": {"value": 10, "source": "watch"},
  "errors_days": {"value": 30, "source": "settings"},
  "summary": "Keeps successful snapshots for 90 days and at most 10 snapshots; failed checks for 30 days. The latest snapshot and snapshots behind unreviewed changes are always kept."
}
```

`POST /api/v1/admin/prune?dry_run=true` (omit `dry_run` to prune now)

```json
{"dry_run": true, "changes": 12, "snapshots": 40, "error_snapshots": 3,
 "deliveries": 0, "audit_entries": 0, "bytes": 1843200,
 "started_at": "2026-12-11T22:50:15.927410Z", "duration_ms": 4}
```

`GET /api/v1/storage`

```json
{
  "total": {"snapshots": 120, "snapshot_bytes": 5242880, "changes": 30,
            "change_bytes": 81920, "deliveries": 12, "total_bytes": 5324800},
  "database_bytes": 8705715,
  "top_watches": [{"watch_id": "ce34...", "name": "example.com", "url": "https://example.com/",
                   "snapshots": 50, "snapshot_bytes": 2048000, "changes": 9,
                   "change_bytes": 20480, "deliveries": 4, "total_bytes": 2068480}]
}
```

`GET /api/v1/watches/{id}/storage` returns one `top_watches`-shaped object
(404 for an unknown watch).

## Import and export

`GET /api/v1/export?include=watches,channels,tags,settings,history`
streams a `lookout-export` document (`Content-Disposition: attachment`).
`include` defaults to everything except `history`. 400 `invalid_query` for
an unknown section.

Uploads take the raw file as the request body (any content type), up to
`LOOKOUT_MAX_IMPORT_BYTES`:

- `POST /api/v1/import?dry_run=true&conflict_policy=skip|rename|overwrite`
  with a Lookout export.
- `POST /api/v1/import/changedetection?dry_run=true&conflict_policy=...`
  with `url-watches.json` or a changedetection.io backup zip.

Bulk add takes JSON:

- `POST /api/v1/watches/bulk?dry_run=true` with
  `{"format": "list"|"csv"|"opml", "content": "...", "interval_secs": 3600, "tags": ["..."]}`.

All three return an import report: 200 for a dry run, 201 otherwise.

```json
{
  "id": "231c...",
  "source": "bulk",
  "dry_run": true,
  "conflict_policy": "skip",
  "created_at": "2026-12-11T22:50:15.937137Z",
  "summary": {"total": 2, "mapped": 1, "mapped_with_changes": 0, "skipped": 1,
              "created": 1, "overwritten": 0},
  "report": {
    "warnings": [],
    "items": [
      {"kind": "watch", "index": 0, "name": "https://a.example/", "url": "https://a.example/",
       "status": "mapped", "action": "create", "reasons": []},
      {"kind": "watch", "index": 1, "name": "entry 2", "status": "skipped",
       "action": "none", "reasons": ["url: must be http or https"]}
    ]
  }
}
```

- `kind`: `watch`, `channel`, `tag`, `settings`. `status`: `mapped`,
  `mapped_with_changes`, `skipped`. `action`: `create`, `overwrite`, `none`.
- `id` is the created or updated row (real imports only; absent for dry
  runs and skips).
- `report.warnings` are file-level notes (unknown sections, history not
  imported).

Errors for the whole file: 413 `payload_too_large`, 422 `invalid_import`
(not JSON, not a Lookout export, a newer `schema_version`, a bad or unsafe
archive, OPML with a DOCTYPE; the message names the problem), 400
`invalid_query` for a bad `conflict_policy` or `dry_run`, 400
`validation_failed` for bad bulk fields.

`GET /api/v1/import/jobs` lists import runs without items, cursor-paginated
(`?limit=&cursor=`):
`{"items": [{"id", "source", "dry_run", "conflict_policy", "created_at", "summary"}], "next_cursor": string | null}`.
`GET /api/v1/import/jobs/{id}` returns the full report; add
`?download=true` for an attachment.
