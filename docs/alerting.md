# Alerting

Lookout sends an alert for each change to the channels mapped to the watch.
There are five channel kinds:

- **webhook**: the JSON `ChangeEvent` below, signed with HMAC-SHA256.
- **slack**: a short Block Kit message to a Slack incoming webhook.
- **teams**: an Adaptive Card message to a Microsoft Teams incoming webhook.
- **discord**: a Discord embed message with mentions disabled to a Discord incoming webhook.
- **email**: plain text and HTML through your own SMTP server.

Alerts can be throttled per watch and channel, with later changes rolled
into a digest (see [Throttling and digests](#throttling-and-digests)).

## How alerts flow

1. When a check records a change, the same database transaction inserts one
   row into the `alert_deliveries` outbox for each channel that is mapped to
   the watch, is enabled, and whose threshold the change meets. The
   threshold is the watch's `alert_min_severity` when set, otherwise the
   channel's `min_severity`. Either
   the change and its alerts are stored together or neither is, so a crash
   can never lose an alert.
2. `lookout worker` runs the dispatcher next to the check scheduler. Every
   `LOOKOUT_ALERT_TICK_SECS` it claims up to 10 due deliveries with
   `FOR UPDATE SKIP LOCKED`, so any number of workers can run side by side
   without sending the same delivery twice at once.
3. Each delivery is sent and its result recorded:
   - **2xx**: `sent`.
   - **Timeout, connection error, 5xx, 408 or 429**: `failed`, and tried
     again after 1 minute, 5 minutes, 30 minutes, 2 hours, then every 12
     hours, each with up to 10% random jitter, until
     `LOOKOUT_ALERT_MAX_ATTEMPTS` attempts (default 6) have been made.
   - **Any other status, an SSRF-blocked target or a redirect**: `dead`
     straight away, because retrying will not help.
   - Retries that run out also end as `dead`.
4. A claim pushes the delivery's `next_attempt_at` forward by a lease. If a
   worker dies after claiming, the delivery becomes due again when the lease
   runs out. That makes delivery **at least once**: a crash between sending
   and recording the result can repeat a delivery. Receivers should drop
   duplicates using `delivery_id`.

Deleting a channel deletes its mappings and any unsent deliveries. Disabling
a channel stops new deliveries; ones already queued are marked `dead` with
"channel was disabled".

Every attempt is logged with the delivery, change and channel ids, the
channel kind, the attempt number, the HTTP status, the latency and the
outcome. The payload, the signing secret and the webhook URL are never
logged.

## The `ChangeEvent` payload (schema 1)

Webhooks receive `POST` with `Content-Type: application/json` and this body:

```json
{
  "schema": 1,
  "delivery_id": "6f1c1f8e-3c1a-4f57-9a4e-0d6a3c2b9e11",
  "test": false,
  "change_id": "0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d",
  "watch_id": "9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d",
  "name": "Home page",
  "url": "https://example.com/",
  "detected_at": "2026-12-01T02:03:04Z",
  "severity": "high",
  "diff_excerpt": "-Welcome\n+Hacked by x\n",
  "signals": [
    {
      "rule_id": "defacement_phrase",
      "severity": "high",
      "message": "Page contains \"hacked by\"",
      "details": {},
      "compared_to": "previous"
    }
  ],
  "ai_summary": null,
  "ai_verdict": null,
  "change_url": "https://lookout.example/changes/0b7d4c1e-8f2a-4d6b-a1c3-5e9f7a2b4c6d",
  "digest": []
}
```

| Field | Type | Notes |
| --- | --- | --- |
| `schema` | integer | Always `1` for this format. Within schema 1 fields are only ever added, so ignore unknown fields. A breaking change gets a new number. |
| `delivery_id` | UUID | Stable for one (change, channel) pair. It is the same on every retry, so use it to drop duplicates. Also sent as `X-Lookout-Delivery`. |
| `test` | boolean | `true` only for "send test alert". The ids are then all zeros. |
| `change_id`, `watch_id` | UUID | |
| `name`, `url` | string | The watch's name and URL. Both come from the operator, but treat them as untrusted text. |
| `detected_at` | RFC 3339 UTC | When the change was recorded. |
| `severity` | string | `none`, `low`, `medium`, `high` or `critical`. |
| `diff_excerpt` | string | The start of the unified diff, without the `---`/`+++` file headers: at most 40 lines and about 2000 bytes. Ends with `[diff truncated]` if it was cut. This is **untrusted page content**: escape it before showing it in HTML, chat markup or a terminal. Snapshot bodies are never sent. |
| `signals` | array | Defacement signals `{rule_id, severity, message, details, compared_to}` (Epic 4). `compared_to` is `previous` or `baseline` (the watch's trusted snapshot). The array may be empty. |
| `ai_summary`, `ai_verdict` | null | Reserved; always null, for webhook, Slack, Teams, Discord and email alerts and digests. Alerts go out before AI analysis runs and never carry model output, so retries of the same delivery send the same payload. See [AI change analysis](ai.md). |
| `digest` | array | Earlier changes rolled into this alert by throttling, oldest first: `{change_id, detected_at, severity, change_url}`. Empty for an ordinary alert. |
| `change_url` | string | Link to the change in the Lookout UI, built from `LOOKOUT_PUBLIC_URL`. |

## Verifying webhooks

Each request carries:

| Header | Value |
| --- | --- |
| `X-Lookout-Timestamp` | Unix time in seconds when the request was signed. |
| `X-Lookout-Signature` | `v1=` followed by the lowercase hex HMAC-SHA256 of `"{timestamp}.{raw body}"`, keyed with the channel's signing secret. |
| `X-Lookout-Delivery` | The `delivery_id`. |

To verify a request:

1. Read the **raw** body bytes before parsing the JSON. Re-serialised JSON will
   not match the signature.
2. Reject the request if the timestamp is more than **5 minutes** from your
   clock, in either direction. This stops replays. Keep the receiver's clock
   in sync with NTP. Lookout signs each attempt when it is sent, so retries
   carry a fresh timestamp.
3. Compute `v1=` + hex(HMAC-SHA256(secret, timestamp + "." + body)) and compare
   it with the header in **constant time**.
4. Optionally, remember recent `delivery_id`s and ignore repeats.

The snippets below are the files in [`docs/webhooks/`](webhooks/). The
backend's test suite runs both of them against the shared vectors in
[`vectors.json`](webhooks/vectors.json), so they stay correct.

### Rust

```rust
// Verify a Lookout webhook in Rust. Uses `aws-lc-rs` (or `ring`, which has the
// same `hmac` API) and `hex`. Pass the raw header values and the raw body
// bytes, before any JSON parsing; `now` is the current Unix time in seconds.
use aws_lc_rs::hmac;

const TOLERANCE_SECS: u64 = 300;

pub fn verify_lookout_webhook(
    secret: &[u8],
    timestamp: &str,
    signature: &str,
    body: &[u8],
    now: i64,
) -> bool {
    let Ok(ts) = timestamp.parse::<i64>() else {
        return false;
    };
    if now.abs_diff(ts) > TOLERANCE_SECS {
        return false; // too old or too far in the future: possible replay
    }
    let Some(tag) = signature
        .strip_prefix("v1=")
        .and_then(|h| hex::decode(h).ok())
    else {
        return false;
    };
    let mut message = Vec::with_capacity(timestamp.len() + 1 + body.len());
    message.extend_from_slice(timestamp.as_bytes());
    message.push(b'.');
    message.extend_from_slice(body);
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    // Constant-time comparison.
    hmac::verify(&key, &message, &tag).is_ok()
}
```

### Node.js

```js
// Verify a Lookout webhook in Node.js (18+). Pass the raw header values and
// the raw body as a Buffer, before any JSON parsing.
import { createHmac, timingSafeEqual } from "node:crypto";

const TOLERANCE_SECS = 300;

export function verifyLookoutWebhook(
  secret,
  timestamp,
  signature,
  body,
  now = Math.floor(Date.now() / 1000),
) {
  if (!/^\d{1,15}$/.test(timestamp ?? "")) return false;
  if (Math.abs(now - Number(timestamp)) > TOLERANCE_SECS) return false; // possible replay
  const expected = Buffer.from(
    "v1=" + createHmac("sha256", secret).update(`${timestamp}.`).update(body).digest("hex"),
  );
  const given = Buffer.from(signature ?? "");
  // Constant-time comparison.
  return given.length === expected.length && timingSafeEqual(given, expected);
}
```

## Slack

Create an [incoming webhook](https://api.slack.com/messaging/webhooks) in
Slack and give its URL to a `slack` channel. The URL is the credential, so
it is stored encrypted like a webhook secret and never returned by the API;
the channel's `config` only shows its host.

The message is a header (severity and watch name), a section with the URL,
up to five signals and the digest count, a code block with the diff excerpt,
and a link to the change. Everything that comes from the page or the
operator is escaped for Slack mrkdwn (`&`, `<`, `>`), so `<!channel>` or a
link in a page cannot ping or redirect anyone; the header is a plain-text
block, which Slack never parses as markup. The header is cut to 150
characters and sections to 3000. The same SSRF guard and no-redirect rule as
webhooks apply.

## Microsoft Teams

Create an incoming webhook (or Power Automate Workflows webhook) in Microsoft
Teams and give its HTTPS URL to a `teams` channel. Because the URL contains
a credential token, it is stored encrypted like a Slack webhook URL and never
returned by the API; `config` only exposes `{"host": ...}`.

Lookout posts an Adaptive Card v1.4 payload (`application/vnd.microsoft.card.adaptive`)
containing a severity-coloured title, a `FactSet` (severity, URL, timestamp,
and optional digest count), up to five signals, a monospace diff excerpt block,
and an `Action.OpenUrl` button pointing to Lookout's `change_url`. Untrusted
page text is Markdown-escaped, code fences and `<at>` mentions are neutralised,
and all blocks are bounded well below Teams' 28 KB webhook limit. Golden
payload fixture: `backend/tests/fixtures/alerting/teams_adaptive_card.json`.

## Discord

Create an incoming webhook in a Discord channel and give its HTTPS URL to a
`discord` channel. The URL is stored encrypted and `config` only exposes
`{"host": ...}`.

Lookout posts a short plain fallback `content`, `"allowed_mentions": {"parse": []}`
(so page content can never ping `@everyone`, `@here`, users or roles), and a
single rich embed coloured by severity with fields for severity, URL and
optional digest count, up to five signals, a fenced `diff` excerpt, and
`embed.url` pointing to `change_url`. Untrusted text has Markdown syntax and
`@` mentions neutralised and is truncated to Discord's documented limits.
Golden payload fixture: `backend/tests/fixtures/alerting/discord_embed.json`.

## Email

Set the server once for the whole install:

| Variable | Notes |
| --- | --- |
| `LOOKOUT_SMTP_URL` | `smtps://user:pass@smtp.example.com:465` (TLS from the start) or `smtp://user:pass@smtp.example.com:587?tls=required` (STARTTLS that must succeed). A plain `smtp://host:25` is allowed only without credentials, for a relay on a trusted network. `tls=opportunistic` is refused because it can silently fall back to plain text. Also `LOOKOUT_SMTP_URL_FILE`. Percent-encode special characters in the password. |
| `LOOKOUT_SMTP_FROM` | Sender, for example `Lookout <lookout@example.com>`. Required with the URL. |

Certificates are always verified (rustls with the platform's trust store);
there is no setting to turn that off. Each SMTP command times out after
`LOOKOUT_ALERT_TIMEOUT_SECS`. Without `LOOKOUT_SMTP_URL`, creating an email
channel is refused and queued email deliveries retry until it is set.

An `email` channel has `to`: 1 to 20 addresses. Each message has a
plain-text and an HTML part; page text is HTML-escaped and line breaks in
names are collapsed, so a page cannot inject headers or markup. Only the
"Open in Lookout" link is a link. A permanent SMTP rejection (5xx) makes the
delivery `dead` with just the reply code in `last_error` (for example
`SMTP 550`); temporary ones (4xx, timeouts, TLS failures) retry. Bounces
that arrive later, after the server accepted the message, are not tracked.

To try it locally, run [Mailpit](https://mailpit.axllent.org/) and set
`LOOKOUT_SMTP_URL=smtp://127.0.0.1:1025` (no credentials, so plain text is
allowed). The backend tests use a small in-process SMTP sink instead.

## Throttling and digests

`LOOKOUT_ALERT_THROTTLE_SECS` (default 900, 0 turns it off) allows at most
one alert per watch and channel per window. The window opens when an alert
for that pair is let through. A change inside an open window is held as
`suppressed` until the window ends; then the **newest** held change is sent
with the others listed in its `digest`, and those become `digested` (with
`digest_id` pointing at the one that was sent). A busy site therefore gets
one alert, then at most one digest per window.

**Critical** changes are never held. The throttle and claim steps run
under a database advisory lock, so several workers cannot each let an alert
through for the same window.

## Channel secrets at rest

Signing secrets are encrypted before they are stored, with AES-256-GCM and a
fresh random nonce for each value. The key is `LOOKOUT_SECRET_KEY`: 32 random
bytes in base64. It can also be given as a file with `LOOKOUT_SECRET_KEY_FILE`.
The channel id is bound as associated data, so a ciphertext copied onto
another row will not decrypt. The key is never stored in the database.

- Generate a key with `openssl rand -base64 32`.
- With `LOOKOUT_ENV=production`, Lookout refuses to start if the key is
  missing or is a placeholder (every byte the same, for example all zeros).
- Outside production the key is optional. Without it, the channel endpoints
  that need it return `503 secret_key_missing`, and queued deliveries retry
  until a key is set.
- Secrets are write-only. The API only returns `secret_set: true/false`.
  Request bodies holding a secret are never logged. Error messages never
  include a secret.
- Back the key up separately from the database. Without it, stored secrets
  cannot be recovered and each channel needs a new secret.

### Rotating the key

1. Generate a new key.
2. Set `LOOKOUT_SECRET_KEY` to the new key and `LOOKOUT_SECRET_KEY_PREVIOUS`
   to the old one, on both the api and the worker.
3. Restart the api, then the worker. On start, `lookout serve` re-encrypts
   every channel secret with the new key in one transaction and logs
   `channel secrets re-encrypted`. Until then, both keys can decrypt.
4. Remove `LOOKOUT_SECRET_KEY_PREVIOUS` and restart again.

If a secret cannot be decrypted with either key, the api refuses to start and
nothing is changed.

## Webhook targets and the SSRF guard

Webhooks go through the same guarded HTTP client as page fetches
(`src/net/client.rs`). Loopback, private, link-local, unique-local and cloud
metadata addresses are refused when the URL is checked and again on every
resolved address. To send to an internal receiver, add it to
`LOOKOUT_SSRF_ALLOW`. Webhooks do **not** follow redirects, because a
redirected POST would arrive as a GET without its body. Configure the
receiver's final URL. A refused or redirecting target makes the delivery
`dead` straight away, with the reason in `last_error`.

## API

All routes are under `/api/v1` and use the error format from
[ADR 0001](adr/0001-api-conventions.md).

| Method and path | What it does |
| --- | --- |
| `GET /channels?limit&offset` | `{"items":[Channel],"total":n}` |
| `POST /channels` | Create a channel. Returns 201 with a `Location` header. |
| `GET /channels/{id}` | One channel. |
| `PATCH /channels/{id}` | Change `name`, `url`, `secret`, `min_severity` or `enabled`. `kind` cannot be changed. |
| `DELETE /channels/{id}` | 204. Also removes the channel's mappings and unsent deliveries. |
| `POST /channels/{id}/test` | Sends a test event now and returns `{"ok","status_code","error","delivery_id"}`. This works on disabled channels too. |
| `GET /watches/{id}/channels` | `{"channel_ids":[...]}` |
| `PUT /watches/{id}/channels` | Body `{"channel_ids":[...]}` replaces the mapping. Unknown ids give a 400 that lists them. |
| `GET /changes/{id}/deliveries` | `{"items":[Delivery]}`: status (`pending`, `sent`, `failed`, `dead`, `suppressed` or `digested`), attempts, `next_attempt_at`, `digest_id`, `last_status_code`, `last_error`, `sent_at`. |

Create body:

```json
{
  "kind": "webhook",
  "name": "Ops webhook",
  "url": "https://hooks.example.com/lookout",
  "secret": "at least 16 characters, no spaces",
  "min_severity": "none",
  "enabled": true
}
```

Fields by kind:

| Kind | Required | `config` in responses |
| --- | --- | --- |
| `webhook` | `url`, `secret` | `{"url": ...}` |
| `slack` | `url` (https; stored encrypted) | `{"host": ...}` |
| `teams` | `url` (https; stored encrypted) | `{"host": ...}` |
| `discord` | `url` (https; stored encrypted) | `{"host": ...}` |
| `email` | `to` (array of 1 to 20 addresses) | `{"to": [...]}` |

Fields that do not belong to the kind are rejected. If `name` is left out,
it defaults to "Webhook to <host>", "Slack", "Teams", "Discord" or
"Email to <first address>".
`min_severity` defaults to `none`, which alerts on every change. A watch's
`alert_min_severity` (set with `PATCH /watches/{id}`, `null` to clear)
replaces it for that watch. A Channel response contains `id`, `kind`,
`name`, `config`, `min_severity`, `enabled`, `secret_set`, `created_at` and
`updated_at`.

## Configuration

| Variable | Default | Notes |
| --- | --- | --- |
| `LOOKOUT_SECRET_KEY` | unset | 32 bytes, base64. Required in production. Also `LOOKOUT_SECRET_KEY_FILE`. |
| `LOOKOUT_SECRET_KEY_PREVIOUS` | unset | The old key during a rotation. Also `_FILE`. |
| `LOOKOUT_PUBLIC_URL` | `http://localhost:8080/` | Base URL of the UI, used for `change_url`. |
| `LOOKOUT_ALERT_MAX_ATTEMPTS` | `6` | Total attempts per delivery, from 1 to 20. |
| `LOOKOUT_ALERT_TICK_SECS` | `5` | How often the dispatcher looks for due deliveries. |
| `LOOKOUT_ALERT_TIMEOUT_SECS` | `10` | Per webhook request or SMTP command. |
| `LOOKOUT_ALERT_THROTTLE_SECS` | `900` | Throttle window per watch and channel; 0 turns throttling off. |
| `LOOKOUT_SMTP_URL`, `LOOKOUT_SMTP_FROM` | unset | See [Email](#email). |

Alert counters and the outbox depth are exported as metrics; see
[metrics.md](metrics.md). The single default channel from environment
variables (`LOOKOUT_ALERT_WEBHOOK_URL` and friends) is not built yet.
