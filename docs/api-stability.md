# API stability and deprecation policy

Lookout exposes a versioned public HTTP API under `/api/v1`, documented by the
machine-readable OpenAPI 3.1 contract at `GET /api/v1/openapi.json` (checked
into `docs/openapi.json` and verified by Schemathesis contract tests in CI).
This policy defines what stays stable within a major API version, how
deprecations are signalled, and the timelines operators and integrators can
rely on.

See [ADR 0001: API conventions](adr/0001-api-conventions.md) for the wire
conventions (errors, pagination, identifiers and timestamps).

## Versioning model

- **URL prefix:** Every public API route lives under `/api/v1`. Health checks
  (`/healthz`, `/readyz`) stay unversioned because orchestrators call them.
- **Additive evolution within `v1`:** Once Lookout reaches `v1.0.0`, `/api/v1`
  receives only backwards-compatible changes.
- **Breaking changes require a new prefix:** Any incompatible change is shipped
  under a new major API version (`/api/v2`) while `/api/v1` continues running
  during the overlap window.
- **Pre-1.0 releases (`0.x`):** While Lookout is `0.x`, minor releases may
  adjust endpoints as features mature. Deprecation notices are still published
  in the release notes whenever practical.

## Non-breaking vs breaking changes

### Non-breaking (additive) changes

These may ship in any minor or patch release under `/api/v1`:

- Adding a new endpoint or HTTP method on an existing path.
- Adding a new optional request body field, query parameter or request header.
- Adding a new field to a JSON response object (clients must ignore unknown
  response fields).
- Adding a new response header (such as `ETag`, `Deprecation` or `Sunset`).
- Adding a new enum member or RFC 9457 `code` value that existing clients can
  handle via a fallback branch.
- Relaxing a validation limit (for example, allowing longer names or larger
  page sizes).
- Adding a new SSE event type on `/api/v1/events`.

### Breaking changes

These require a new API major version (`/api/v2`) and follow the deprecation
lifecycle below:

- Removing or renaming an endpoint, HTTP method, response field, query
  parameter or error `code`.
- Changing the JSON type or semantics of an existing request or response field.
- Making a previously optional request field or header required.
- Tightening validation rules in a way that rejects previously valid payloads
  (except emergency security fixes).
- Changing the error envelope away from RFC 9457 `application/problem+json`.

## Deprecation headers

When an endpoint, query parameter or API version is deprecated, Lookout signals
it directly on HTTP responses using standard headers:

| Header | Specification | Purpose | Example |
| --- | --- | --- | --- |
| `Deprecation` | RFC 9745 | Marks the resource as deprecated and gives the Unix timestamp (`@<seconds>`) when deprecation began. | `Deprecation: @1797465600` |
| `Sunset` | RFC 8594 | Gives the HTTP-date (`IMF-fixdate` in GMT) on or after which the resource may be removed. | `Sunset: Thu, 01 Jul 2027 00:00:00 GMT` |
| `Link` | RFC 8288 | Points clients to migration notes (`rel="deprecation"` or `rel="sunset"`) and, when applicable, the replacement path (`rel="successor-version"`). | `Link: <https://jusso-dev.github.io/lookout/api-stability.html>; rel="sunset"` |

Clients should log or alert whenever a response includes a `Deprecation` or
`Sunset` header so integrations migrate well ahead of removal.

## Deprecation lifecycle and timelines

1. **Announcement:** The deprecation is recorded in `CHANGELOG.md`, the GitHub
   Release notes, the OpenAPI 3.1 operation description (`deprecated: true`)
   and this documentation site.
2. **Headers live:** Affected endpoints begin emitting `Deprecation`, `Sunset`
   and `Link` headers in the first release that deprecates them.
3. **Minimum overlap window:** Deprecated endpoints and API versions remain
   functional for **at least one minor release** of overlap (and, for stable
   `v1.x` releases, at least **90 calendar days** from the release carrying the
   `Deprecation` and `Sunset` headers) before removal.
4. **Removal:** After the `Sunset` date and overlap release have passed, the
   deprecated endpoint or major version is removed in the next scheduled
   release and documented under breaking changes in `CHANGELOG.md`.

### Security exceptions

If a critical vulnerability (for example an authentication bypass, SSRF bypass
or secret disclosure) cannot be mitigated without changing API behaviour, the
fix may ship immediately in a security patch release. The change is called out
in the security advisory and `CHANGELOG.md`.

## Contract guarantees

### Errors (RFC 9457)

All non-2xx API responses use `Content-Type: application/problem+json` with
`type`, `title`, `status`, `detail`, `request_id`, `code` and optional
`details`. Branch on `code` and `status`, not on the human-readable `detail`
prose, which may be refined over time.

### Concurrency and idempotency

- Mutable resources (watches, alert channels and tags) return a strong `ETag`
  header on read and write responses.
- Send `If-Match: "<etag>"` on `PATCH` updates to prevent lost updates. A
  mismatch returns `412 Precondition Failed` (`code: "precondition_failed"`).
- Send `Idempotency-Key` (1 to 255 printable ASCII characters) on create
  endpoints (`POST /watches`, `POST /channels`, `POST /tags`,
  `POST /workspaces`) to make retries safe. Keys are scoped to the calling API
  token or session and retained for 24 hours. Replaying a key with the same
  payload returns the original response with `Idempotency-Replayed: true`;
  reusing a key with a different payload returns `409 Conflict`
  (`code: "idempotency_conflict"`).

### Pagination cursors

List endpoints use opaque keyset cursors (`?limit=&cursor=`, returning
`next_cursor`). Cursors are integrity-checked and bound to the active sort
order; clients must treat them as opaque strings and never construct or parse
them.

### Live change feed (SSE)

`GET /api/v1/events` streams `event: change` frames as `text/event-stream` for
the caller's workspace, with monotonic integer `id:` values for
`Last-Event-ID` resume, periodic `: heartbeat` comments, `X-Accel-Buffering: no`,
and a per-token connection limit (`LOOKOUT_SSE_MAX_CONNECTIONS_PER_TOKEN`,
returning `429 too_many_streams` when exceeded).

### OpenAPI and CLI (`lookoutctl`)

- `docs/openapi.json` is generated from code and drift-checked on every pull
  request.
- Contract tests with Schemathesis run in CI against the full Docker Compose
  stack and block merge on schema violations or 5xx errors.
- `lookoutctl` follows Lookout's SemVer releases; `--output json` matches the
  `/api/v1` JSON shapes, while `--output table` is formatted for human reading
  and column widths may change between releases.
