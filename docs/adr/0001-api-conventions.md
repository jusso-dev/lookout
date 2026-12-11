# ADR 0001: API conventions

- Status: accepted
- Date: 2026-12-11
- Issue: #118 (Epic #10)

## Context

The UI, scripts and a future CLI all talk to the same HTTP API. Settling the
shape of URLs, errors, pagination, ids and timestamps now avoids breaking
clients later. Nothing has shipped yet, so there are no old routes to keep.

## Decision

### Versioning

- Every API route lives under `/api/v1`. Health endpoints (`/healthz`,
  `/readyz`) stay unversioned because orchestrators, not API clients, call them.
- Within `v1` we only make additive changes: new endpoints, new optional
  request fields, new response fields. Clients must ignore unknown fields.
- A breaking change means `/api/v2`, with `v1` kept for at least one minor
  release and marked with `Deprecation` and `Sunset` headers (#128).
- No unversioned `/api/*` aliases: nothing used them.

### Requests and responses

- JSON in and out (`Content-Type: application/json`). Field names are
  `snake_case`.
- Request bodies reject unknown fields, so typos fail loudly instead of being
  ignored.
- `POST` that creates returns `201` with the resource and a `Location` header.
  `DELETE` returns `204`. Actions that only queue work (for example
  `POST /api/v1/watches/{id}/check`) return `202`.
- Review state is a sub-resource toggled with `POST` and `DELETE` on
  `/api/v1/changes/{id}/review`. Both are idempotent.

### Errors

Every non-2xx response has this body:

```json
{
  "error": {
    "code": "validation_failed",
    "message": "2 fields are invalid",
    "details": { "fields": { "url": "must be http or https" } }
  }
}
```

- `code` is a stable `snake_case` string clients may branch on. `message` is
  for humans and may change. `details` is optional.
- Validation failures use `400` with code `validation_failed` and one message
  per field in `details.fields`, keyed by the request field name.
- Other codes in use: `invalid_json`, `invalid_query`, `invalid_cursor`,
  `invalid_id` (400), `not_found` (404), `method_not_allowed` (405),
  `payload_too_large` (413), `unsupported_media_type` (415),
  `internal_error` (500). `409 conflict` is reserved for If-Match (#124).
- 5xx bodies never contain SQL, stack traces, connection strings or other
  internals. The detail goes to the log under the request id.
- Moving to RFC 9457 `application/problem+json` (#119) is a planned v0.2
  change; it will keep `code` as an extension member.

### Request ids

- Every response carries `X-Request-Id`. A client-supplied value is kept if
  it is 1 to 128 characters of `[A-Za-z0-9._-]`; otherwise the server makes a
  UUID. The same id is on every log line for the request.

### Pagination

- Append-only, time-ordered collections (changes, snapshots) use keyset
  pagination: `?limit=&cursor=`, response `{"items": [...], "next_cursor":
  string | null}`. Order is newest first on `(created_at, id)` or
  `(fetched_at, id)`. `next_cursor` is `null` on the last page.
- Cursors are opaque base64url strings. Clients must not build or parse them.
  A malformed cursor is `400 invalid_cursor`. A cursor stays valid when the
  row it points at is deleted.
- Watches are a small, editable set and use `?limit=&offset=`, response
  `{"items": [...], "total": n}`, newest first.
- `limit` defaults to 50 and is capped by `LOOKOUT_API_MAX_PAGE_SIZE`
  (default 200). `limit=0` or above the cap is a 400, not silently clamped.
- Filters are plain query parameters (`reviewed=true|false`, `watch_id=`). An
  empty value means "no filter".

### Ids and timestamps

- Ids are UUIDs (v4), serialised as lowercase hyphenated strings.
- Timestamps are RFC 3339 in UTC with a `Z` suffix, for example
  `2026-12-11T09:30:00.123456Z`. Scheduling uses database time (`now()`) so
  api, worker and Postgres agree.
- Durations are integers with the unit in the field name (`interval_secs`,
  `duration_ms`).

## Consequences

- The frontend and any client can rely on one error shape and one
  pagination shape per collection type.
- Keyset pagination keeps deep pages cheap and stable while new changes
  arrive, at the cost of no random page access. Watches keep offset paging
  because the UI shows totals and the set is small.
- OpenAPI generation (#121) will document these conventions per route.
