# Watch filters

A watch can narrow what it compares with three lists of CSS selectors:

| Field | Effect |
| --- | --- |
| `include_selectors` | Compare only these regions. Empty means the whole page. |
| `exclude_selectors` | Remove these regions, with everything inside them. |
| `ignore_selectors` | Keep these elements but blank them: changes inside them never count, but an ignored element appearing or disappearing does. Use them for clocks, view counters and rotating ads. |

## Pipeline order

Each check runs these steps in order:

1. **Fetch** the page through the SSRF-guarded client.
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
7. **Serialise** back to HTML.
8. **Normalise**: trim each line, drop blank lines, use `\n` line endings.
9. **Hash** with SHA-256 and compare with the last good snapshot.

The stored snapshot body and the diff are the output of step 8, and the
[defacement rules](signals.md) run on it, so they only see what the watch
compares.

`GET /api/v1/snapshots/{id}/body` returns that stored body for the change
view. It is always `text/plain; charset=utf-8` with
`X-Content-Type-Options: nosniff`, `Cache-Control: no-store` and
`Content-Security-Policy: default-src 'none'; sandbox`, so even opening the
URL directly cannot run anything a defaced page contained. A snapshot from a
failed fetch has no body and returns 404.

Pages that are not HTML (JSON, plain text) and watches with no selectors
skip steps 2 to 7.

If a page cannot be parsed within the limits, or a stored selector no
longer parses, the check is recorded as an error (`could not apply filters:
...`) rather than comparing the unfiltered page. If the include selectors
match nothing, the compared text is empty and a warning is logged with the
selectors; use the preview to fix them.

Changing a watch's filters applies from its next check and never rewrites
stored snapshots or changes. The first check after a filter change usually
records a change, because the compared region is different.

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
