# Visual and screenshot comparison

Lookout can optionally render watched pages in a headless Chromium sidecar,
capture full-page PNG screenshots, compute pixel differences and a highlighted
diff image, and emit the `visual_change` defacement signal when visual changes
exceed a watch's threshold.

Plain HTTP fetch remains the default for every watch. The browser sidecar is
opt-in and runs only when you enable the `browser` Compose profile.

## Enabling the browser sidecar

Start Lookout with the `browser` profile and point the worker at the sidecar:

```sh
LOOKOUT_BROWSER_URL=http://browser:3000 docker compose --profile browser up -d --build
```

Without `--profile browser`, the `browser` container does not start and uses no
RAM or CPU.

### Configuration

All visual comparison settings are documented in the
[configuration reference](configuration.md):

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOOKOUT_BROWSER_URL` | unset (off) | Base URL of the browser sidecar (for example `http://browser:3000`). |
| `LOOKOUT_BROWSER_TIMEOUT_SECS` | `30` | Timeout in seconds for each `/render` call from the worker. |
| `LOOKOUT_BROWSER_CONCURRENCY` | `2` | Maximum concurrent browser renders per worker process. |
| `LOOKOUT_SCREENSHOT_DIR` | unset | Local directory used when `LOOKOUT_OBJECT_STORE=local` (Compose mounts a dedicated `screenshots` volume at `/data/screenshots`). |

When `LOOKOUT_OBJECT_STORE=s3`, screenshots and diff images are stored in the
configured S3 bucket under the `screenshots/` prefix alongside offloaded
snapshot bodies.

## Per-watch visual settings

Open a watch's **Visual** tab (or `POST` / `PATCH /api/v1/watches`) to configure:

- **Render mode (`render_mode`)**: `http` (default) or `browser`.
- **Viewport (`viewport_width`, `viewport_height`)**: presets from Mobile
  (`390 × 844`) to Full HD (`1920 × 1080`), or custom dimensions between
  `320 × 240` and `3840 × 2160`.
- **Wait strategy (`wait_until`)**: `networkidle` (default), `load`, or
  `domcontentloaded`.
- **Visual change threshold (`visual_threshold_pct`)**: percentage of pixels
  (`0`–`100`, default `1.0`) that must differ before the `visual_change` signal
  fires.
- **Mask selectors (`mask_selectors`)**: CSS selectors painted over cleanly
  before the screenshot is taken (for example carousels, clocks, or ad slots)
  without shifting layout. XPath selectors are rejected; invalid CSS selectors
  return a validation error rather than being silently ignored.

The rendered HTML from Chromium is extracted before visual masking and fed into
Lookout's normal extraction, normalisation, hashing, and text-diff pipeline.
Both the text diff and the visual comparison are shown together on the change
detail page.

## Security and SSRF protection

Headless browsers expand the attack surface because untrusted page scripts and
markup can issue sub-requests. Lookout isolates the sidecar in three layers:

1. **Every sub-request is checked against the SSRF guard**: Chromium runs
   behind an in-process loopback HTTP/CONNECT proxy that validates the resolved
   IP addresses of every navigation, HTTP redirect hop, image, stylesheet,
   script, `iframe`, `fetch()`, and XHR against the same private, loopback,
   link-local, and cloud metadata CIDR rules as the Rust worker
   ([ADR 0005](adr/0005-ssrf-guard.md)). The proxy dials the verified IP
   directly to prevent DNS rebinding, and cloud metadata addresses are always
   blocked.
2. **Per-render isolated context**: each render uses a fresh incognito browser
   context with downloads disabled, zero permissions granted, and service
   workers blocked, then closes the context immediately.
3. **Container isolation**: the `browser` service runs as non-root UID `10001`,
   drops all Linux capabilities, sets `no-new-privileges:true`, publishes no
   host ports, shares no volumes with `api`, `worker`, or `db`, and enforces
   CPU and memory limits (`cpus: "1.0"`, `memory: 1G`, `shm_size: 256mb`).

## Fallback and degraded mode

If a watch is set to `render_mode = "browser"` and the browser sidecar is
disabled, unreachable, returns `5xx`, or times out, the worker automatically
falls back to plain HTTP fetch so monitoring continues uninterrupted:

- The check still records a snapshot, text diff, and HTML defacement signals.
- The snapshot records `render_mode: "http"` and `render_fallback_reason`, and
  the watch exposes `last_render_fallback_reason`.
- Both the watch detail page and the change detail page display a warning
  banner (`Browser unavailable, used plain fetch.`) with the reason.
- When the sidecar recovers on a subsequent check, the fallback reason clears
  automatically.

SSRF blocks and invalid mask selectors are security or configuration errors and
do **not** fall back to plain HTTP.

## Screenshot storage and retention

Screenshots (`GET /api/v1/snapshots/{id}/screenshot`) and highlighted diff
images (`GET /api/v1/changes/{id}/visual-diff`) are stored with random object
keys through Lookout's `ObjectStore` abstraction (local volume or S3) and
served only to authenticated members of the owning workspace (`Viewer` role or
higher) with `X-Content-Type-Options: nosniff`.

When snapshots, changes, or watches are deleted — either manually or by the
scheduled retention pruner ([retention and storage](retention.md)) — their
associated screenshots and visual diff images are removed too. Failed object
deletions are queued in `pending_object_deletes` and retried automatically.
