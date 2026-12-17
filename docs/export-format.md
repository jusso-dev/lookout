# Import and export

Lookout exports its configuration as one JSON document, `lookout-export`,
and imports it back, into the same instance or a new one. It also imports
changedetection.io backups and adds watches in bulk from a list, CSV or
OPML. The endpoints are described in [api-v0.2.md](api-v0.2.md#import-and-export).

## The export format

The JSON Schema is [export-format.schema.json](export-format.schema.json).

```json
{
  "format": "lookout-export",
  "schema_version": 1,
  "exported_at": "2026-12-12T09:00:00Z",
  "lookout_version": "0.2.0",
  "watches": [
    {
      "name": "Shop",
      "url": "https://shop.example/",
      "interval_secs": 900,
      "enabled": true,
      "include_selectors": ["#price"],
      "extract_mode": "text",
      "ignore_case": false,
      "ignore_whitespace": false,
      "trigger_rules": {"appears": ["In stock"]},
      "request": {"method": "GET", "header_names": ["cookie"], "body_set": false},
      "schedule": {"kind": "cron", "cron": "0 9 * * 1-5", "timezone": "UTC"},
      "tags": ["Shop"],
      "channels": ["Webhook to hooks.example"]
    }
  ],
  "channels": [
    {"name": "Webhook to hooks.example", "kind": "webhook",
     "config": {"url": "https://hooks.example/x"}, "min_severity": "none", "enabled": true}
  ],
  "tags": [{"name": "Shop", "colour": "#15803D"}],
  "settings": {"retention": {"days": 30, "snapshots": null, "errors_days": null,
                             "deliveries_days": null, "audit_days": null}},
  "history": []
}
```

- `watches` use the field names of the watch API (see
  [filters.md](filters.md)), minus run state such as `last_checked_at`.
  Empty lists, empty objects and nulls are left out. `tags` and `channels`
  are names, resolved on import.
- `history` is present only when asked for (`include=history`, or
  `LOOKOUT_EXPORT_INCLUDE_HISTORY_DEFAULT=true`). It holds change
  metadata and the diff, never snapshot bodies, oldest first. Imports keep
  it in the file but do not load it.

## Change history export (CSV and JSON)

For auditing and reporting, `GET /api/v1/changes/export` streams filtered
change history directly as CSV (`format=csv`, default) or JSON
(`format=json`), scoped to the caller's workspace.

Supported query parameters:

- `format`: `csv` (default) or `json`.
- `watch_id`: restrict to a single watch.
- `since`, `until`: inclusive RFC 3339 timestamp bounds on `detected_at`.
- `severity`: filter by severity (`none`, `low`, `medium`, `high`, `critical`).
- `reviewed`: `true` or `false`.
- `include_diff`: `true` (default) or `false` to omit unified diffs.

CSV cells starting with `=`, `+`, `-`, `@`, a tab or a carriage return are
prefixed with a single quote (`'`) to prevent spreadsheet formula injection.
- `schema_version` is bumped only for changes an older Lookout could not
  read. Lookout refuses files newer than it understands ("upgrade Lookout
  first"). Unknown top-level sections and unknown watch fields are
  ignored and listed in the import report, so an export from a newer
  minor version still imports.

### Secrets are never exported

An export holds one workspace: the caller's. Instance settings
(`settings`) are only included for an instance admin, and an import only
applies them for one. Treat an export as sensitive all the same: it holds
every watched URL in the workspace and each webhook channel's URL, and some webhook services put a token in the
URL itself.

Alert channel signing secrets, request header values and request bodies
stay out of every export, as do accounts, password hashes, sessions and
API tokens. After an import:

- Imported channels are created **disabled** and without a secret. Set a
  new secret with `PATCH /api/v1/channels/{id}`, then enable them.
- Watches that had headers list them in `request.header_names`; the
  report names each one to re-enter. A request body is flagged the same
  way (`body_set`). Overwriting an existing watch keeps its stored headers
  and body.

## Importing

`POST /api/v1/import` takes the file as the request body, up to
`LOOKOUT_MAX_IMPORT_BYTES` (50 MiB). The bundled web proxy accepts import
bodies up to 50 MiB; if you raise the limit, post larger files to the API
directly. Each import runs in one transaction with its report, and imports
of the same URL take turns, so each one sees the other's watch and applies
its own conflict policy (two `skip` imports create one watch; a `rename`
import still adds its copy).

Every watch is validated exactly as `POST /api/v1/watches` validates it,
and its URL is checked against the SSRF policy (private, loopback and
metadata addresses and `localhost` names are refused unless
`LOOKOUT_SSRF_ALLOW` permits them). One import request accepts up to
25,000 watches (and at most `LOOKOUT_MAX_IMPORT_BYTES`, default 50 MiB).

### Large instances (10,000+ watches)

A compact export of 10,000 watches is roughly 2–4 MiB, so instances up to
25,000 watches (and under `LOOKOUT_MAX_IMPORT_BYTES`, 50 MiB by default)
export and re-import in a single request.

For workspaces that exceed 25,000 watches or whose export body exceeds
`LOOKOUT_MAX_IMPORT_BYTES` (or the 50 MiB web proxy limit), export in
chunks using `GET /api/v1/export?offset=&limit=` (watches are ordered
deterministically by `id`) and import each chunk in order:

```bash
# 1. Export the first chunk together with channels, tags and settings (explicitly
#    excluding history so LOOKOUT_EXPORT_INCLUDE_HISTORY_DEFAULT=true cannot
#    bloat chunk-0 past the upload limit).
curl -fsS -H "Authorization: Bearer $TOKEN" \
  "$LOOKOUT_URL/api/v1/export?include=watches,channels,tags,settings&offset=0&limit=10000" -o chunk-0.json

# 2. Export subsequent watch chunks until `watches` has fewer than `limit` items.
curl -fsS -H "Authorization: Bearer $TOKEN" \
  "$LOOKOUT_URL/api/v1/export?include=watches&offset=10000&limit=10000" -o chunk-1.json
curl -fsS -H "Authorization: Bearer $TOKEN" \
  "$LOOKOUT_URL/api/v1/export?include=watches&offset=20000&limit=10000" -o chunk-2.json

# 3. Import each chunk in order; channels and tags created in chunk-0 are
#    reused by name when later chunks map watches to them. Stop immediately if
#    any chunk fails so later chunks are not posted without chunk-0's channels
#    and tags.
for f in chunk-*.json; do
  curl -fsS -X POST -H "Authorization: Bearer $TOKEN" \
    -H "Content-Type: application/json" --data-binary "@$f" \
    "$LOOKOUT_URL/api/v1/import" \
    || { echo "import failed at $f; fix the error and resume from $f" >&2; break; }
done
```

Keep the workspace idle — stop creating as well as deleting watches — between
chunked export requests so offsets do not shift across pages. Deleting a watch
between requests shifts later rows backward and can skip a watch; creating a
watch (whose random UUIDv4 `id` can sort before already-exported rows) shifts
later rows forward and can duplicate a watch across chunks (the default `skip`
import policy discards the duplicate, while `rename` imports it as a second
copy).

### Conflict policies

A watch conflicts when a watch with the same normalised URL exists, or an
earlier entry in the same file has the same URL. `conflict_policy`:

| Policy | Existing watch | Duplicate in the file |
| --- | --- | --- |
| `skip` (default) | Kept; the imported one is skipped. | Skipped. |
| `rename` | Kept; the imported one is created as "<name> (imported)". | Created, renamed. |
| `overwrite` | Its configuration is replaced; its history is kept. | Skipped. |

Channels and tags match by name: an existing one is reused, never changed.
A channel name used by more than one channel (in the file or on this
instance) is ambiguous: it is skipped and watches are not mapped to it, so
rename the channels and map those watches by hand. A watch's channel list
in the file replaces its mappings. Overwriting a watch with new timing
reschedules it, as a PATCH does. The retention setting is only replaced
with `overwrite`.

### Dry run and the report

`?dry_run=true` runs the whole import inside a transaction and rolls it
back, so the report is exactly what a real import would do. Every run is
stored with its report (`GET /api/v1/import/jobs`, `GET
/api/v1/import/jobs/{id}`, add `?download=true` for a file). Each item has:

| Field | Meaning |
| --- | --- |
| `kind` | `watch`, `channel`, `tag` or `settings` |
| `index` | Position in the file's list for that kind |
| `status` | `mapped`, `mapped_with_changes` or `skipped` |
| `action` | `create`, `overwrite` or `none` |
| `reasons` | Why it was skipped, or what changed on the way in |

Real imports are recorded in the audit trail with their counts.

## changedetection.io

`POST /api/v1/import/changedetection` takes `url-watches.json` or a backup
zip containing it. Only configuration is imported, not snapshot history.
Tested with synthetic files shaped like changedetection.io 0.45 to 0.50
backups.

| changedetection.io | Lookout |
| --- | --- |
| `url`, `title` | `url`, `name` |
| `paused` | `enabled: false` |
| `time_between_check` (or the global default when `time_between_check_use_default`) | `interval_secs`, raised to 60 s or lowered to one week with a note |
| `include_filters` (CSS, `xpath:`, `xpath1:`, `/...`) | `include_selectors` |
| `include_filters` `json:$.path` | `extract_mode: json`, `json_path` |
| `subtractive_selectors` | `exclude_selectors` |
| text comparison (default) | `extract_mode: text` |
| `ignore_text` (text or `/regex/flags`) | `ignore_regex`, removing the whole matching line as changedetection.io does |
| `trigger_text` | `trigger_rules.appears`, or `trigger_rules.regex` for `/regex/` lines |
| `text_should_not_be_present` | `trigger_rules.appears` |
| `method`, `body`, `headers` | `request` (`User-Agent` becomes `request.user_agent`; values are encrypted) |
| `time_schedule_limit` (same hours on every enabled day) | `schedule.active_hours` with its time zone |
| `tags` (ids resolved through `settings.application.tags`) or `tag` (comma separated) | tags, created if missing |

Reported as not carried over: browser steps, JavaScript (`fetch_backend`
other than plain requests, custom JS), notification URLs (map the watch to
an alert channel instead), conditions, extract text, "only unique lines",
jq filters and time limits with different hours per day. Watches using
another processor (restock or price detection) are skipped.

## Bulk add

`POST /api/v1/watches/bulk` with JSON
`{"format": "list" | "csv" | "opml", "content": "...", "interval_secs": 3600, "tags": ["..."]}`.

- `list`: one URL per line; blank lines and `#` comments are skipped.
- `csv`: a header row naming `url` (or `link`, `href`) and optionally
  `name`/`title`, `interval_secs`/`interval` and `tags`/`tag` (separated
  by `;` or `|`). Without a recognised header the first column is the URL.
- `opml`: every `<outline>` with `htmlUrl`, `url` or `xmlUrl`. Folders
  (outlines without a URL) become tags. DOCTYPEs are refused, so entities
  are never expanded; nesting is capped at 32.

Input is capped at 2 MiB and 5000 rows. URLs already watched are skipped.
`?dry_run=true` returns the preview report without creating anything.

## Archive safety

Zip uploads are never written to disk. Before anything is decompressed,
the central directory is checked and the archive refused if any entry:

- has an absolute path, a drive letter, a backslash, a NUL or a `..`
  component (path traversal), or repeats another entry's name;
- is nested more than 8 levels deep, is a symlink or is encrypted;
- declares more than 200 times its compressed size (over 1 MiB);
- takes the declared total past four times `LOOKOUT_MAX_IMPORT_BYTES`;
- or the archive has more than 1000 entries.

The one entry read is then decompressed through a reader capped at its
declared size and at the total budget, so an archive that lies about its
sizes still stops at the cap.
