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
  release and marked with `Deprecation`, `Sunset` and `Link` headers. See the
  [API stability and deprecation policy](../api-stability.md).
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

Every non-2xx API response uses RFC 9457 `Content-Type: application/problem+json`:

```json
{
  "type": "https://lookout.dev/problems/validation_failed",
  "title": "Validation failed",
  "status": 400,
  "detail": "2 fields are invalid",
  "request_id": "550e8400-e29b-41d4-a716-446655440000",
  "code": "validation_failed",
  "details": { "fields": { "url": "must be http or https" } }
}
```

- `type` is `https://lookout.dev/problems/<code>`.
- `title` is a short, human-readable summary of the problem type.
- `status` echoes the HTTP status code.
- `detail` is a human-readable explanation for this occurrence and may change.
- `request_id` echoes the `X-Request-Id` response header on every error response
  (including 404, 405, 429, auth/CSRF failures, extractor rejections and panics).
- `code` is a stable `snake_case` extension member clients may branch on.
- `details` is optional and omitted when absent. Validation failures use `400`
  with code `validation_failed` and one message per field in `details.fields`,
  keyed by the request field name.
- Stable codes in use: `validation_failed`, `invalid_json`, `invalid_query`,
  `invalid_cursor`, `invalid_id`, `invalid_body`, `auth_disabled`,
  `not_a_session` (400), `unauthenticated`, `invalid_credentials` (401),
  `forbidden`, `csrf_failed`, `session_required`, `no_workspace` (403),
  `not_found` (404), `method_not_allowed` (405), `tag_exists`, `setup_complete`,
  `password_changed`, `already_member`, `last_owner`, `ai_disabled`,
  `ai_disabled_for_watch` (409), `payload_too_large` (413),
  `unsupported_media_type` (415), `invalid_import`, `unprocessable_page` (422),
  `rate_limited`, `too_many_attempts`, `too_many_previews` (429),
  `internal_error` (500), `fetch_failed` (502), `secret_key_missing` (503).
- 5xx bodies never contain SQL, stack traces, connection strings or other
  internals. The detail goes to the log under the request id.

### Request ids

- Every response carries `X-Request-Id`. A client-supplied value is kept if
  it is 1 to 128 characters of `[A-Za-z0-9._-]`; otherwise the server makes a
  UUID. The same id is on every log line for the request and in `request_id`
  on every `application/problem+json` error body.

### Pagination, filtering and sorting

- Every list endpoint (`/watches`, `/changes`, `/watches/{id}/changes`,
  `/watches/{id}/snapshots`, `/channels`, `/tags`, `/import/jobs`,
  `/changes/{id}/deliveries`, `/tokens`, `/members`, `/me/sessions`) supports
  opaque keyset cursor pagination: `?limit=&cursor=`, returning
  `"next_cursor": string | null` (`null` on the last page).
- Cursors are integrity-checked opaque base64url strings bound to the active
  sort field and direction. Clients must not build or parse them. A malformed,
  tampered or mismatched-sort cursor returns `400 invalid_cursor`. A cursor
  stays valid when the row it points at is deleted.
- `/watches` and `/channels` also include `total` and accept legacy `?offset=`
  when `cursor` is absent; sending both `cursor` and `offset` returns
  `400 invalid_query`.
- `limit` defaults to 50 and is capped by `LOOKOUT_API_MAX_PAGE_SIZE`
  (default 200). `limit=0` or above the cap is `400 invalid_query`, not
  silently clamped.
- Filters and sort parameters are plain query parameters (`tag`, `enabled`,
  `q`, `selector_warning`, `reviewed`, `watch_id`, `severity`, `since`,
  `until`, `sort`, `order=asc|desc`). An empty value means "no filter" or the
  default sort; invalid values return `400 invalid_query`.

### OpenAPI and interactive documentation

- The public `/api/v1/*` contract is generated as OpenAPI 3.1 (`docs/openapi.json`)
  and served at `GET /api/v1/openapi.json` alongside a self-contained, offline
  interactive explorer at `GET /api/docs`. Both are controlled by
  `LOOKOUT_API_DOCS_ENABLED` (default `true`; `false` returns `404`).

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
