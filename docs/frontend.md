# Frontend

The web UI lives in `frontend/`: Vite, React 19, strict TypeScript, React Router (data mode) and TanStack Query. Styling is plain CSS with custom-property tokens. There is no CSS framework or component library.

## Commands

Run these from `frontend/` with Node 24 (`.nvmrc`) and the pnpm version pinned in `package.json` (`corepack enable` picks it up).

| Command | What it does |
| --- | --- |
| `pnpm install` | Install from the committed `pnpm-lock.yaml` |
| `pnpm dev` | Dev server on <http://localhost:5173>, proxying `/api` and `/healthz` to `http://localhost:8080` (override with `VITE_API_PROXY_TARGET`) |
| `pnpm lint` | ESLint (typed rules, jsx-a11y strict, react-hooks, unsafe-HTML ban) and `prettier --check` |
| `pnpm format` | Prettier write |
| `pnpm typecheck` | `tsc --noEmit` |
| `pnpm test` | Vitest, Testing Library, MSW and axe |
| `pnpm test:coverage` | Same, with V8 coverage (`coverage/lcov.info`, `coverage-summary.json`) and the floors in `vite.config.ts` |
| `pnpm build` | Typecheck, then a production build into `frontend/dist` (no source maps) |
| `pnpm build:e2e` | The same bundle in `--mode e2e`, with an in-browser MSW mock API, into `frontend/dist-e2e` |
| `pnpm test:e2e` | Build the e2e bundle and run Playwright (`e2e/`). First run: `pnpm exec playwright install chromium` |

CI runs the same steps in `.github/workflows/frontend.yml`.

## Layout

```
src/
  api/          client.ts (fetch wrapper), endpoints.ts, types.ts, queryClient.ts, keys.ts
  components/   base components (Button, Input, Select, Dialog, Toast, Table, ...)
  features/     watches/, changes/, channels/, diff/ (hooks, forms, panels, diff parser and viewer)
  i18n/         en-AU.ts message catalogue, t()/plural() helpers, Intl formatters
  mocks/        browser.ts: MSW worker for the e2e build only
  layout/       AppShell, RouteError, theme menu, offline banner
  pages/        one file per route, loaded lazily
  styles/       tokens.css, base.css, components.css
  test/         Vitest setup, MSW handlers, in-memory db, fixtures, axe helper
e2e/            Playwright specs: golden path, sign-in and CSRF, axe per route, viewports, preferences, large diff
```

## Runtime configuration

The app fetches `/config.json` before the first render, so one image runs in any environment. The nginx image writes this file from environment variables at start.

```json
{ "apiBaseUrl": "/api/v1", "aiEnabled": false, "authMode": "none", "version": "0.1.0" }
```

| Key | Default | Notes |
| --- | --- | --- |
| `apiBaseUrl` | `/api/v1` | Relative path or absolute `http(s)` URL. `apiBase` is accepted as an alias. Protocol-relative and non-HTTP values are rejected. |
| `aiEnabled` | `false` | Shows AI summary and verdict on changes when the API sends them. |
| `authMode` | `none` | Fallback only. The real mode comes from `GET /api/v1/auth/session`; the banner and footer warn when it is `none`. |
| `version` | `null` | Server version shown in the footer. |

If the file is missing, is not JSON, or takes longer than 3 seconds, the defaults are used. Each bad key falls back on its own. `VITE_API_BASE` overrides the default base in `pnpm dev` only.

## API client

`src/api/client.ts` is the single place that:

- builds URLs from the configured base,
- sends `Accept: application/json` and a fresh `X-Request-Id` (UUID) on every request,
- sends cookies same-origin only (no tokens in `localStorage` or URLs),
- keeps the CSRF token from `GET /auth/session` (and setup, sign-in and workspace switch) in memory and sends it as `X-CSRF-Token` on `POST`, `PUT`, `PATCH` and `DELETE`, refreshing it once if the API answers `403 csrf_failed`,
- reports `401 unauthenticated` to `App`, which refetches the session so `RequireAuth` sends the user to `/login?next=...`,
- turns every non-2xx response into an `ApiError` with `status`, `code`, `message`, `details` and `requestId`. The server's `X-Request-Id` is preferred when present. Error bodies follow the contract shape `{"error":{"code","message","details"}}`,
- turns network failures into `ApiError` with status `0` and code `network_error`,
- passes `AbortError` through untouched so cancelled queries are not reported as failures.

`ApiError.fieldErrors()` reads `details.fields.<name>` (or `details.<name>`) so forms can show server validation errors next to the right field.

### Query defaults

Set in `src/api/queryClient.ts`:

| Option | Value | Why |
| --- | --- | --- |
| `staleTime` | 15 s | Lists feel live without refetching on every render |
| `gcTime` | 5 min | Back navigation is instant |
| `retry` | up to 2, only network errors, 408, 429 and 5xx | 4xx will not change on retry |
| `refetchOnWindowFocus` | on | An operator returning to the tab sees current state |
| mutation `retry` | off | A repeated POST could apply twice |

Queries pass TanStack's `signal` to the client, so leaving a page aborts its in-flight requests.

## Design tokens

All tokens are CSS custom properties in `src/styles/tokens.css`. Each colour uses `light-dark(<light>, <dark>)`. The theme follows `prefers-color-scheme`; the header's Theme menu (or Settings) sets `data-theme="light|dark"` on `<html>`, which flips `color-scheme` and so every colour at once. Only that preference is stored in `localStorage`.

| Group | Tokens |
| --- | --- |
| Surface | `--color-bg`, `--color-surface`, `--color-surface-2`, `--color-border`, `--color-border-strong` |
| Text | `--color-text`, `--color-text-muted` |
| Interactive | `--color-accent`, `--color-accent-hover`, `--color-on-accent`, `--color-focus` |
| Status | `--color-{danger,success,warning,info}` with `-bg` pairs, `--color-on-danger` |
| Diff | `--color-diff-{add,del}-{bg,text}`, `--color-diff-hunk-bg` |
| Spacing (4 px base) | `--space-1` 4px, `-2` 8px, `-3` 12px, `-4` 16px, `-5` 24px, `-6` 32px, `-7` 48px |
| Type | `--text-xs` 12px, `-sm` 13px, `-md` 14px (body), `-lg` 16px, `-xl` 20px, `-2xl` 24px; `--font-sans`, `--font-mono` |
| Shape | `--radius-sm` 3px, `-md` 5px, `-lg` 8px |
| Focus | `--focus-ring` (2px solid `--color-focus`), `--focus-offset` 2px |
| Controls | `--control-height` 32px, `--control-height-sm` 28px (every target is at least 24px) |
| Motion | `--duration-fast`, `--duration-normal`, both 0 under `prefers-reduced-motion` |

`src/theme/contrast.test.ts` reads `tokens.css` and checks every foreground and background pair the UI uses, in both themes: 4.5:1 for text and 3:1 for focus rings and control borders. Add a row there when you introduce a new pairing.

## Components

`src/components/` has Button, Link and ExternalLink, Input, Select, Checkbox, Switch, ListInput, Dialog and ConfirmDialog, Toast, Table, Badge, Tabs, Skeleton, EmptyState, ErrorState, ErrorSummary and PageHeader. Their tests in `components.test.tsx` cover props, keyboard behaviour, ARIA and an axe scan.

**Catalogue:** `/catalogue` (linked from Settings) renders every component and state from the real components with sample data, including the AI panel states and the diff viewer. It needs no extra tooling, is covered by a Vitest axe test and is checked by Playwright on every PR (axe, viewports, zoom), so it cannot rot. Add new components there.

Rules:

- Never render API text as HTML. `dangerouslySetInnerHTML`, `innerHTML`, `outerHTML`, `insertAdjacentHTML` and `document.write` fail lint.
- Select options must not use `""` as a value. Use a sentinel such as `all`.
- Dialogs always have a title. They use the native `<dialog>` element, so nothing locks `body` pointer events. The shell still clears a stuck `pointer-events: none` on every route change as a safety net.
- Status is never colour alone: badges carry text and diff lines carry `+` and `-` markers. AI verdicts are text labels ("Likely defacement") with an "AI-generated" badge.
- Links to watched sites use `ExternalLink` (`noopener noreferrer`, http(s) only).

## Forms

Forms validate on submit with rules that match the API. On failure:

1. each invalid field shows an inline error, linked with `aria-describedby` and marked `aria-invalid`;
2. an error summary above the form takes focus and links to each field;
3. server 400 `details` are mapped onto the same fields; other errors appear in the summary with the request id.

A ref guard stops a second submit while one is in flight, and the submit button is disabled and `aria-busy`.

Toasts render into two live regions that exist from first paint: `role=status` (polite) for success and `role=alert` (assertive) for errors. Errors stay until dismissed.

## Testing

- `src/test/server.ts` is an MSW server with handlers for every contract endpoint, backed by an in-memory `db` reset after each test. Unhandled requests fail the test.
- The mock API behaves like the real one for auth: `db.session` starts as the owner of the default workspace, protected routes answer `401 unauthenticated` when it is signed out (`db.session = signedOut()`), and the CSRF header of every unsafe request is recorded in `db.csrfSeen`. `renderApp` seeds the session query from `db.session`, so set it before rendering.
- `renderApp(path)` renders the real route tree. `renderWithProviders(ui)` renders one component inside all providers.
- `expectNoSeriousA11yViolations()` runs axe and fails on serious or critical violations. Colour contrast is off in jsdom (there is no layout); the token contrast test covers it.
- Layers: unit (`lib/`, `features/*/parse|validation`, `config`, `theme/contrast`), component (`components/`), API client (`api/client.test.ts`), and integration through the router (`pages/__tests__/`).

## Internationalisation

All user-facing UI copy lives in `src/i18n/en-AU.ts` (Australian English first, `#117`). Components, pages, validation rules, and API client fallbacks look up strings with `t(key, params)` and `plural(count, singularKey, pluralKey)` from `src/i18n/index.ts`.

- **Dates, numbers and plurals:** every date, relative time, count, percentage, and byte size uses the standard browser `Intl` APIs (`Intl.DateTimeFormat`, `Intl.RelativeTimeFormat`, `Intl.NumberFormat`) with the browser's active locale by default (`src/i18n/index.ts` and `src/lib/format.ts`). `plural()` selects singular/plural keys using `Intl.PluralRules` for the matched catalogue's locale so plural grammar always matches the rendered message text.
- **Catalogue integrity:** `src/i18n/i18n.test.ts` checks that every referenced key exists in `en-AU`, every key in `en-AU` is used (no orphan strings), and no source file calls `.toLocaleString()` directly.
- **Adding a locale:** add a new file typed as `MessageCatalogue` (e.g. `src/i18n/fr-FR.ts`) and register it in `CATALOGUES` in `src/i18n/en-AU.ts`; `resolveCatalogue()` matches exact locale tags, language prefixes, and falls back to `en-AU`.

## Responsive behaviour

The layout works from 360 px wide. Tables stack into labelled rows below 720 px. The diff scrolls sideways inside its own focusable region, so the page never does. Long URLs and names wrap. Playwright checks every route at 360, 768 and 1280 px and at 200 percent zoom (a 640 px viewport at device scale 2) for horizontal page scroll.

## Change view

- **Diff:** inline or side by side, chosen with a radio group and remembered per browser (`localStorage` key `lookout.diffMode`). Unchanged runs longer than 10 lines collapse with "Show N unchanged lines". Above 400 rows the table is windowed: only the rows in view (plus 40 either side) are in the DOM, with spacer rows sized from measured row heights, so a 5,000-line diff scrolls smoothly. "Draw every line" renders everything (for browser find). A warning shows above 20,000 lines.
- **Signals:** plain labels with the reason text from the API.
- **AI analysis:** shown only when `aiEnabled` is true in `/config.json`. Reads the optional `ai_summary`, `ai_verdict`, `ai_confidence`, `ai_reasons`, `ai_status`, `ai_model` and `ai_error` fields, and handles the done, pending ("Analysing..."), failed (with retry via `POST /changes/{id}/analyse`), budget exhausted, skipped and off states. Output is labelled "AI-generated" and advisory.
- **Snapshots:** loaded on request from `GET /api/v1/snapshots/{id}/body` (`text/plain`, `nosniff`, `Content-Security-Policy: default-src 'none'; sandbox`). The text view is a `<pre>`. The rendered view is an `<iframe sandbox="" srcdoc>` whose document starts with a CSP meta tag (`default-src 'none'`), so scripts, forms, frames and network loads are all blocked. Snapshot bodies are the normalised text Lookout compared, so the rendered view is approximate.
- **Ignore a region:** a dialog suggests a selector from the first changed line, previews it with `POST /filters/preview`, and PATCHes the watch's `ignore_selectors`; the API validates the selector. It applies from the next check.
- **Alerts:** the delivery log from `GET /changes/{id}/deliveries`, with status, attempts, last HTTP status and error.

## Channels

`/channels` lists webhook channels with their minimum severity and state, and adds, edits, tests and deletes them. Secrets are write-only: the form shows "set" with a "Replace secret" action and never a value, offers a generated 64-character hex secret, and only sends `secret` when it is set or replaced. "Send test" shows the receiver's status code or error. Each watch page has a channel picker (`PUT /watches/{id}/channels`).

## End-to-end tests

`frontend/e2e/` runs with Playwright (Chromium) against the production bundle built in e2e mode, where `src/mocks/browser.ts` starts an MSW service worker with the same handlers and in-memory db as Vitest. No backend or Docker is needed. The mock db survives reloads within a test through `sessionStorage`, and `window.__lookoutMock` lets a spec add data (for example, a change "found" by the worker) or sign the session out (`m.db.session = m.signedOut()`).

- `golden-path.spec.ts`: add a watch with a filter preview, open its change, read the diff, mark it reviewed, pause and delete; the change view (side by side, AI, sandboxed snapshot, alerts); and channels.
- `a11y.spec.ts`: axe (WCAG 2.2 A and AA tags, serious and critical fail) on every route in light and dark themes, viewport and zoom reflow, keyboard checks, reduced motion and forced colours.
- `large-diff.spec.ts`: a 5,000-line diff keeps under 300 rows in the DOM in both layouts and the 95th percentile frame time while scrolling end to end stays under 100 ms.

CI uploads traces and screenshots when a run fails. A full-stack run against compose (real API, fixture server, webhook echo, Mailpit) is still to come.
