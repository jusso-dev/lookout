# Watch filters and options

This page covers what a watch compares and when it alerts: selectors (CSS
and XPath), extraction modes, ignore options, trigger conditions, request
options, schedules, tags and the selector health warning. The request and
response shapes for each endpoint are in [api-v0.2.md](api-v0.2.md).

A watch can narrow what it compares with three lists of selectors:

| Field | Effect |
| --- | --- |
| `include_selectors` | Compare only these regions. Empty means the whole page. |
| `exclude_selectors` | Remove these regions, with everything inside them. |
| `ignore_selectors` | Keep these elements but blank them: changes inside them never count, but an ignored element appearing or disappearing does. Use them for clocks, view counters and rotating ads. |

A selector that starts with `xpath:`, `/` or `(` is XPath 1.0; anything
else is CSS. See [XPath](#xpath).

## Pipeline order

Each check runs these steps in order:

1. **Fetch** the page through the SSRF-guarded client, with the watch's
   [request options](#request-options).
2. **Parse** it as HTML, with the [parse limits](signals.md#parse-limits).
3. **Match** every selector against the page as fetched, so the order of
   the lists does not matter and every selector sees the same page.
4. **Ignore**: each element matched by an ignore selector loses its
   attributes and content.
5. **Exclude**: each element matched by an exclude selector is removed.
6. **Include**: if there are include selectors, keep only the outermost
   matched elements that are still in the page, in document order, one per
   line. A region inside an excluded or ignored element is gone, so exclude
   and ignore win over include.
7. **Extract** with the watch's `extract_mode`: `html` serialises back to
   HTML, `text` keeps the visible text (no scripts or styles, one line per
   block), `json` parses the body instead (steps 2 to 6 are skipped),
   applies `json_path` and writes it back with sorted keys, `feed` parses
   RSS or Atom XML into canonical items keyed by id or link, and `pdf`
   extracts plain text from a PDF document within configured size, page and
   time limits.
8. **Ignore text**: remove every `ignore_text` string and every
   `ignore_regex` match.
9. **Whitespace and case**: `ignore_whitespace` collapses runs of spaces
   within each line; `ignore_case` lowercases everything.
10. **Normalise**: trim each line, drop blank lines, use `\n` line endings.
11. **Hash** with SHA-256 and compare with the last good snapshot.

The stored snapshot body and the diff are the output of step 10, and the
[defacement rules](signals.md) run on it, so they only see what the watch
compares.

`GET /api/v1/snapshots/{id}/body` returns that stored body for the change
view. It is always `text/plain; charset=utf-8` with
`X-Content-Type-Options: nosniff`, `Cache-Control: no-store` and
`Content-Security-Policy: default-src 'none'; sandbox`, so even opening the
URL directly cannot run anything a defaced page contained. A snapshot from a
failed fetch has no body and returns 404.

Pages that are not HTML (JSON, plain text) and watches with no selectors
skip steps 2 to 6.

If a page cannot be parsed within the limits, or a stored selector no
longer parses, the check is recorded as an error (`could not apply filters:
...`) rather than comparing the unfiltered page. If the include selectors
match nothing, the compared text is empty and a warning is logged with the
selectors; use the preview to fix them.

Changing a watch's filters or options applies from its next check and
never rewrites stored snapshots or changes. The first check after a change
usually records a change, because the compared text is different.

## Extraction modes

| `extract_mode` | Compares | Use for |
| --- | --- | --- |
| `html` (default) | The filtered markup. Attribute and tag changes count. | Defacement monitoring, where injected scripts and links matter. |
| `text` | The visible text only. | Content pages where markup churns (class names, tracking attributes). |
| `json` | The JSON body with keys sorted, optionally narrowed with `json_path` ([RFC 9535 JSONPath](https://www.rfc-editor.org/rfc/rfc9535)). A path matching one value compares that value; several become an array. | APIs. Key order never counts as a change. |
| `feed` | RSS 2.0, RSS 1.0 (RDF) and Atom 1.0 items keyed by stable id (`<guid>` / `<id>`), falling back to `<link>` and then a content hash when ids are absent. Raw XML formatting, feed-level timestamps and item reordering never count as changes. | News, release notes and changelog feeds. |
| `pdf` | Plain text extracted from `application/pdf` responses within `LOOKOUT_PDF_MAX_BYTES`, `LOOKOUT_PDF_MAX_PAGES` and `LOOKOUT_PDF_TIMEOUT_MS`. | Published PDF policies, schedules and reports. |

`json_path` is only accepted with `extract_mode: "json"`. `HEAD` requests
cannot be combined with `json`, `feed` or `pdf` modes. A body that cannot be
parsed for the chosen mode is recorded as a failed check (`could not extract
content: ...`).

## Ignore options

| Field | Effect |
| --- | --- |
| `ignore_text` | Exact strings removed from the compared text (at most 20, each up to 500 characters). Case-insensitive when `ignore_case` is set. |
| `ignore_regex` | Regular expressions whose matches are removed (at most 20, each up to 500 characters). `.` does not cross lines, so `.*Updated.*` blanks a whole line. Matches are removed line by line, and all ignore patterns of one check share a one-second budget, checked between lines and matches (so one very long search can run past it before it is noticed); going over it fails the check with a message saying so. `ignore_text` strings are matched across the whole text, so they may span lines. |
| `ignore_whitespace` | Collapse runs of spaces and tabs within each line. |
| `ignore_case` | Compare lowercased text. |

Regexes use the Rust [`regex`](https://docs.rs/regex) engine, which runs in
time linear in the input, so a pattern like `(a+)+$` cannot hang a check.
Look-around and back-references are not supported. Patterns are also capped
in compiled size, so a short pattern such as `\w{1000}\w{1000}` is
refused with "is too complex". No timeout is needed (the issue's
`LOOKOUT_REGEX_TIMEOUT_MS`): matching is linear and inputs are capped by
`LOOKOUT_MAX_BODY_BYTES`.

## XPath

XPath 1.0 runs on the HTML tree the page was parsed into (with the parse
limits), copied into an in-memory XML tree. No XML parser runs, so there is
no DTD processing, entity expansion or external resource loading, and
evaluation never touches the network.

- Selecting text (`//h1/text()`) or an attribute (`//a/@href`) selects the
  element that holds it.
- An expression must select nodes; `count(//p)` is refused at runtime.
- Paths inside predicates (`//a[.//b]`, `//a[count(//b) > 1]`) and the
  `following::`/`preceding::` axes are refused when saved: they scan the
  page once per candidate node, which is too slow on large pages.
- Namespace prefixes (`//svg:path`) are refused when saved. HTML elements
  have no prefix, so write `//svg/path` instead.

## Trigger conditions

A change is always recorded. Its alerts are only queued when the watch's
`trigger_rules` pass, evaluated on the compared text before and after, in
the same transaction that records the change. With no rules every change
alerts; with several, any one passing is enough.

| Rule | Alerts when |
| --- | --- |
| `appears: [text]` | Any string is in the new text and was not in the old (case-insensitive). |
| `disappears: [text]` | Any string was in the old text and is gone. |
| `regex: [pattern]` | Any added or removed line matches a pattern (same engine and limits as `ignore_regex`). |
| `min_change_percent: n` | At least `n`% of lines changed (changed lines over the longer version's line count). |

Examples:

```json
{"trigger_rules": {"appears": ["In stock"]}}
{"trigger_rules": {"disappears": ["All systems operational"]}}
{"trigger_rules": {"regex": ["(?i)hacked\\s+by"], "min_change_percent": 30}}
```

## Request options

`request` sets how the page is fetched:

```json
{
  "request": {
    "method": "POST",
    "headers": {"Authorization": "Bearer ...", "Accept": "application/json"},
    "body": "{\"query\": 1}",
    "user_agent": "ExampleBot/1.0",
    "timeout_secs": 30
  }
}
```

- `method`: `GET` (default), `HEAD` or `POST`, further limited by
  `LOOKOUT_ALLOWED_METHODS` and `LOOKOUT_ALLOW_POST_REQUESTS`. A body is
  only allowed with `POST`.
- Header values and the body may hold credentials. They are encrypted with
  `LOOKOUT_SECRET_KEY` (AES-256-GCM, bound to the watch id), never returned
  by the API and never exported. Setting them needs the key. Responses show
  only `header_names` and `body_set`.
- To keep a stored header while changing others, send its name with a
  `null` value. Leaving `headers` out keeps them all; `{}` removes them all.
  `body: null` removes the body.
- `Host`, `Content-Length`, `Connection`, `Transfer-Encoding` and other
  hop-by-hop headers cannot be set, nor can conditional headers
  (`If-None-Match`, `If-Modified-Since`, ...), which belong to Lookout's
  caching, or `User-Agent`, which has its own `user_agent` field. At most 20 headers of up to 4096 bytes
  each, and a body of up to 16 KiB.
- The SSRF guard applies as for any fetch, on the URL, every redirect and
  every resolved address. A request with custom headers or a body only
  follows redirects within the same origin (scheme, host and port); a
  redirect elsewhere fails the check with `redirect to another site
  refused`, so credentials never reach another site.
- `timeout_secs` can shorten the per-attempt fetch timeout but never
  lengthen it past `LOOKOUT_FETCH_TIMEOUT_SECS`.
- A POST is never retried after an error, and a 304 answer to it is
  recorded as a failed check rather than fetched again, because the server
  may already have acted on it. A same-origin 307 or 308 redirect is still
  followed, which resends the POST with its body to the new address, as
  HTTP requires.
- Changing a watch's URL to another origin (scheme, host or port) does not
  carry its stored header values or body over: send `request` again with
  the values (or `null` to clear it) in the same update.
- `HEAD` returns no body, so it cannot be combined with `extract_mode:
  "json"`.
- robots.txt rules are matched against the watch's own `user_agent` when it
  sets one.
- Narrowing `LOOKOUT_ALLOWED_METHODS` later also stops existing watches
  that use a removed method: their checks fail with a message saying so.
- If the key changes so the stored headers cannot be decrypted, checks fail
  with `request headers could not be decrypted` rather than fetching without
  them.

## Schedules

`schedule` decides when a watch runs; `{}` (the default) means every
`interval_secs`.

```json
{"schedule": {"kind": "cron", "cron": "0 9 * * 1-5", "timezone": "Australia/Sydney"}}
{"schedule": {"timezone": "Europe/London",
              "active_hours": {"start": "08:00", "end": "18:00", "days": [1, 2, 3, 4, 5]}}}
```

- `kind`: `interval` (default) or `cron`. Cron has five fields (minute,
  hour, day of month, month, day of week) and runs in the watch's time
  zone, so `0 9 * * *` stays at 09:00 local across daylight saving changes.
  For a fixed time of day, a time skipped by a spring-forward gap runs just
  after the gap and a time repeated by a fall-back runs once. Schedules
  with a wildcard or step in the minute or hour field (`*/30 1 * * *`) run
  by the wall clock instead: they skip slots inside a gap and run in both
  copies of a repeated hour.
- `timezone`: an IANA name. Saving fills in `LOOKOUT_DEFAULT_TZ` (UTC) when
  left out.
- A cron that can never match (`0 0 30 2 *`) is refused.
- `active_hours`: checks only run inside the window, on the listed ISO
  weekdays (1 = Monday). An end before the start runs past midnight. An
  interval watch outside the window waits for it to open; a cron watch
  runs at its next occurrence inside the window. A cron that never falls
  inside the window is refused.
- `POST /api/v1/schedules/preview` returns the next five runs and a
  readable summary for the editor.

## Tags

Tags group watches (`GET/POST /api/v1/tags`, `PATCH/DELETE
/api/v1/tags/{id}`). Assign with `PUT /api/v1/watches/{id}/tags` and filter
with `GET /api/v1/watches?tag={id}`. Names are unique ignoring case, up to
50 characters. Colours come from a fixed palette in which every colour has
at least 4.5:1 contrast with white text. Deleting a tag keeps its watches.

## Selector health

When the include selectors match nothing, the compared text is empty. Each
such check increments `include_empty_checks` on the watch; a check where
they match resets it, and so does saving new include selectors. At three in
a row the watch shows `selector_warning: true` and the worker logs a
warning, because a site redesign has probably broken the selector.

## Validation

Selectors are checked when a watch is created or updated. Each list holds at
most 50 selectors of at most 500 characters. Any CSS selector that the
`scraper` crate parses is accepted, except `:has()`, which is too slow on
large pages. An invalid selector gives a 400:

```json
{
  "error": {
    "code": "validation_failed",
    "message": "1 field is invalid",
    "details": {
      "fields": {
        "include_selectors": "\"div[\" is not a valid CSS selector (Unexpected EOL)"
      }
    }
  }
}
```

## Preview

`POST /api/v1/filters/preview` fetches a URL once and returns the text a
watch with these selectors would compare:

```json
POST /api/v1/filters/preview
{
  "url": "https://example.com/news",
  "include_selectors": ["main"],
  "exclude_selectors": [".ad"],
  "ignore_selectors": ["time"]
}
```

```json
200 OK
{
  "text": "News\nStory",
  "warnings": ["Include selector \"#missing\" matched nothing."],
  "matches": {
    "include_selectors": [1],
    "exclude_selectors": [1],
    "ignore_selectors": [1]
  },
  "final_url": "https://example.com/news",
  "status_code": 200
}
```

- `text` is the visible text (no scripts or styles), one line per block
  element, cut to 100,000 characters.
- `matches` gives the number of elements each selector matched, in the
  order sent.
- `warnings` covers selectors that matched nothing, a page that is not HTML
  (selectors do not apply), a body cut off at the size limit, and cut text.

The fetch uses the same SSRF guard, timeout, redirect cap and body cap as
the worker, with a single attempt. At most four previews run at once; more
get 429 `too_many_previews`.

| Status | Code | When |
| --- | --- | --- |
| 400 | `validation_failed` | Bad URL or selector, or the URL is blocked by the SSRF guard (`details.fields.url`). |
| 422 | `unprocessable_page` | The page is over the parse limits. |
| 429 | `too_many_previews` | Too many previews running. |
| 502 | `fetch_failed` | The fetch failed (timeout, HTTP error status, unsupported content type). |
