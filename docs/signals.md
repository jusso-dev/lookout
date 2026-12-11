# Defacement signals

Every change Lookout records is checked by a set of cheap, explainable rules.
Each rule that fires adds a signal to the change:

```json
{
  "rule_id": "new_script_src",
  "severity": "high",
  "message": "New script from evil.example (https://evil.example/x.js)",
  "details": { "hosts": ["evil.example"], "urls": ["https://evil.example/x.js"] }
}
```

The change also gets an overall `severity` (`none`, `low`, `medium`, `high`
or `critical`), worked out from its signals as described below. Both are
returned by `GET /api/v1/changes/{id}`; list endpoints show `severity` and
`signal_count`.

Rules run on the stored versions of the page: after the watch's filters are
applied (see [filters.md](filters.md)) and after normalisation. So a rule only
sees the parts of the page the watch compares.

These are heuristics. They make a defacement much more likely to stand out,
but they are not proof of one, and an attacker who knows the rules can avoid
them. Treat a quiet change as "nothing obvious", not "safe".

## Rules

| Rule id | Default severity | Fires when |
| --- | --- | --- |
| `title_changed` | low | The `<title>` text changed (ignoring case and whitespace), was added or was removed. |
| `new_script_src` | high | A `<script src>` loads from a third-party host the previous version did not load scripts from. `data:` and other non-http sources count as their scheme (`data:`). |
| `new_inline_script` | medium | The page has more inline `<script>` blocks than before and at least one contains code not seen before. JSON and other data blocks are skipped; digits are ignored when comparing, so counters and timestamps do not count as new code. |
| `new_iframe` | medium | An `<iframe>` or `<frame>` embeds a third-party host not embedded before. The message says when the frame is hidden (1 or 0 pixels, `hidden`, `display:none`). |
| `form_action_external` | high | A `<form action>` submits to a third-party host no form submitted to before. |
| `content_shrank` | medium | The page's visible text fell below `LOOKOUT_SHRINK_RATIO` (default 0.2) of its previous size, and the previous version had at least `LOOKOUT_MIN_BODY_FOR_SHRINK` (default 500) bytes of text. |
| `defacement_phrase` | high | A phrase from the phrase list appears in the visible text and did not appear before. |

`GET /api/v1/rules` lists the same ids, descriptions and default severities
for the UI.

### Hosts

Third-party means "not the page's own host or a subdomain of it". The page
host is the final URL after redirects; a leading `www.` is ignored, so
`static.example.com` is first-party for `www.example.com`, while
`example.com.evil.net` and `notexample.com` are not. Links are resolved
against the page's `<base href>` when it has one, so a hijacked base URL
shows up as new hosts.

Hosts are compared after IDNA normalisation, lowercased and without a
trailing dot. A look-alike host such as `exаmple.com` (with a Cyrillic `а`)
appears in its `xn--` form and never matches the real one.

Rules never fetch anything they find in the page.

### Phrases

The default list is [backend/src/signals/phrases.txt](../backend/src/signals/phrases.txt),
one phrase per line with `#` comments. Matching is on visible text only
(not scripts, styles or attributes), case-insensitive, whole words, and
ignores zero-width characters, soft hyphens and markup inside a word
(`hac<b>ked</b> by` matches `hacked by`). A phrase only fires when it is new,
so a news story that has always mentioned "hacked by" stays quiet.

Set `LOOKOUT_PHRASES_FILE` to a file in the same format to add phrases (for
other languages, say) without a rebuild. They are added to the defaults.

### Pages that are not HTML

Rules that need HTML (title, scripts, frames, forms) are skipped for JSON,
plain text and other content. `content_shrank` and `defacement_phrase` still
run on the raw text. HTML that is too large, too deep or has too many nodes
for the [parse limits](#parse-limits) is treated the same way.

## Severity and weights

Each signal's severity is the rule's default, unless the watch overrides it.
A change's severity comes from adding up the weight of each signal:

| Signal severity | Weight |
| --- | ---: |
| low | 1 |
| medium | 3 |
| high | 6 |
| critical | 10 |

| Total | Change severity |
| ---: | --- |
| 0 | none |
| 1 to 2 | low |
| 3 to 5 | medium |
| 6 to 9 | high |
| 10 or more | critical |

A change is never less severe than its worst signal. So a new third-party
script alone is `high`, but a new script plus a new external form action
(6 + 6) is `critical`, and two medium signals together (3 + 3) are `high`.

The weights live in `signals::weight` and `signals::overall_severity`; keep
this table in step with them. `GET /api/v1/rules` also returns the weights.

## Per-watch overrides

`severity_overrides` on a watch maps rule ids to severities:

```json
PATCH /api/v1/watches/{id}
{ "severity_overrides": { "title_changed": "none", "new_iframe": "high" } }
```

`none` turns the rule off for that watch. Unknown rule ids and severities
are rejected with a 400 and a message in
`error.details.fields.severity_overrides`. Overrides apply to future checks
only; stored changes keep the severity they were recorded with.

## Parse limits

Pages are parsed once per check with these limits (also used by the
filters). A page over a limit is not parsed: HTML rules are skipped, and if
the watch has filters the check is recorded as an error.

| Variable | Default | Notes |
| --- | --- | --- |
| `LOOKOUT_HTML_MAX_BYTES` | `8388608` | Larger bodies are not parsed. |
| `LOOKOUT_HTML_MAX_DEPTH` | `512` | Deepest element nesting. Parsing stops as soon as it is passed, so deeply nested input cannot make tree building slow. |
| `LOOKOUT_HTML_MAX_NODES` | `200000` | Most nodes (elements, text, comments) in one page. |
| `LOOKOUT_SHRINK_RATIO` | `0.2` | See `content_shrank`. Between 0 and 1. |
| `LOOKOUT_MIN_BODY_FOR_SHRINK` | `500` | See `content_shrank`. Bytes of visible text. |
| `LOOKOUT_PHRASES_FILE` | unset | Extra defacement phrases. |

## Measuring false positives

`backend/tests/fixtures/defacement` holds synthetic clean and defaced page
pairs. `cargo test --test corpus` runs every rule over them, fails if too
many clean pairs or too few defaced pairs are flagged, and checks the
committed [report](../backend/tests/fixtures/defacement/REPORT.md) is up to
date. CI adds the report to the job summary. See the corpus
[README](../backend/tests/fixtures/defacement/README.md) for how to update it.

## Adding a rule

1. Add a unit struct implementing `signals::Rule` in
   `backend/src/signals/rules.rs` and list it in `RULES`. The id is stored
   on changes, so never rename or reuse one.
2. Keep it pure: no I/O, no network, no clock. Use the shared parsed
   `Document`s rather than parsing again.
3. Write positive and negative unit tests, and a message that names the
   offending value in plain words.
4. Add a row to the rules table above, then update the corpus report and
   check the rates.
