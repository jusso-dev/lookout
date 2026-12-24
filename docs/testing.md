# Testing strategy

This page sets one testing approach for Lookout: which kind of test to write, where it goes, what it may depend on, and which gates CI enforces. Each epic's testing plan builds on this page.

## Principles

- **Test behaviour, not implementation.** Assert on outputs, stored rows, HTTP responses and rendered UI, not on private helpers.
- **Deterministic by default.** No test touches the public internet. Network access is limited to local fixture servers. Time comes from an injected clock, not `sleep`.
- **Cheap to write.** Shared harnesses (Postgres, fixture HTTP server, mock AI provider) mean a new test is a few lines.
- **Fast feedback first.** Most tests are unit tests that run in milliseconds. Slower layers cover what unit tests cannot.
- **Hostile input is normal input.** Fetched pages, diffs and AI output are untrusted. Parsers and signals get property tests and fuzzing.

## The pyramid

| Layer | What it covers | Depends on | Where | Runs |
| --- | --- | --- | --- | --- |
| Unit | Pure functions: normalise, hash, diff, signal rules, config parsing, SSRF address classification, UI components and hooks | Nothing external | Rust: `#[cfg(test)] mod tests` beside the code. Frontend: `*.test.ts(x)` beside the code | Every PR |
| Integration | Code against real Postgres and real HTTP: migrations, claim queries, repositories, API handlers, fetcher against scripted responses | Postgres 17, fixture HTTP server | `backend/tests/*.rs` | Every PR |
| Contract | The HTTP API matches the published OpenAPI spec and the frontend's MSW handlers | Running api (in-process) | `backend/tests/contract_*.rs`; frontend MSW handlers typed from the spec | Every PR, once the spec lands (Epic 10) |
| End to end | The whole stack through the browser: create a watch, detect a change, see it in the UI, alert delivered | Docker Compose stack, Playwright + axe | `frontend/e2e/` (MSW mock API) and `frontend/e2e-compose/` (live Docker Compose) | Every PR (`frontend.yml` and `compose-smoke.yml`) |

When to use which:

- If it can be a unit test, make it one. Pull logic out of handlers and SQL so it can be tested without I/O.
- Use an integration test when the behaviour lives in SQL (locking, `SKIP LOCKED`, constraints, migrations) or in HTTP semantics (redirects, timeouts, compression, charsets).
- Use a contract test when a change alters a request or response shape.
- Use an end-to-end test only for user journeys that cross services. Keep the e2e suite small: one golden path plus critical error states.

## Backend (Rust)

- **Commands:** `cargo test --locked` from `backend/` (or `make test-backend`). CI also runs `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, and Rust coverage reporting (`cargo llvm-cov`).
- **Coverage locally:** install `llvm-tools-preview` (`rustup component add llvm-tools-preview`) and `cargo-llvm-cov`, then run from `backend/` with `DATABASE_URL` set:
  ```bash
  mkdir -p coverage
  cargo llvm-cov --locked --lcov --output-path coverage/lcov.info
  cargo llvm-cov report --summary-only
  ```
  CI runs the same pass in `backend.yml` (`coverage` job), writes the totals table to the job summary, and uploads `backend-coverage` (`lcov.info` and `coverage-summary.json`). Reporting is advisory for v0.2 and v0.3; a minimum floor will be agreed and enforced after two releases (#149).
- **Naming:** test functions describe behaviour: `claim_returns_each_due_watch_once`, `redirect_to_private_address_is_blocked`.
- **Database tests:** read `DATABASE_URL`, create a uniquely named throwaway database per test, run migrations into it and drop it afterwards. Tests never share rows, so they can run in parallel. Locally, point `DATABASE_URL` at the compose `db` (publish it temporarily) or any Postgres 17; CI uses a `postgres:17` service container.
- **Queries:** use runtime `sqlx::query` / `query_as`, never the compile-time macros, so building and unit testing need no database.
- **HTTP fixtures:** a small in-process axum (or wiremock) server serves scripted sequences: content A then B, 5xx then 200, redirect chains (including to private addresses), slow responses, oversized bodies, gzip and bad charsets. Bind to `127.0.0.1:0` and read the assigned port to avoid collisions.
- **Clock:** scheduling code takes a clock or uses database time (`now()`), so tests move time forward instead of sleeping.
- **Property tests (proptest):** normalise and diff invariants, for example "normalising twice equals normalising once" and "applying a diff to A yields B".
- **Fuzzing (cargo-fuzz):** `backend/fuzz/` defines `html_parse`, `html_filter`, and `signals_evaluate` targets with committed synthetic seed corpora in `backend/fuzz/corpus/` (#151). `.github/workflows/fuzz.yml` runs them weekly in an isolated read-only job with no secrets and files an issue if a crash is found or a target fails to build. Locally from `backend/`: `cargo +nightly fuzz run <target> -- -max_total_time=60`.
- **Load testing:** `backend/examples/load_test.rs` (`make load-test`) schedules 10,000 watches against PostgreSQL 17 and an in-process fixture server and verifies queue lag stays within target (#152). See [load-testing.md](load-testing.md) for methodology and recorded results.

## Frontend (TypeScript)

- **Commands:** `pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm test:coverage`, `pnpm build` and `pnpm test:e2e` from `frontend/`.
- **Tools:** Vitest with jsdom, Testing Library (query by role and label, as a user would), MSW for API responses, and axe for accessibility checks in component tests.
- **Naming and layout:** `Component.test.tsx` beside `Component.tsx`. Shared test utilities live in `src/test/`.
- **States:** every screen has tests for loading, empty, error and populated states. Every page test runs an axe check.
- **API mocks:** MSW handlers follow the API contract (envelope `{"items": [...], "total": n}` or `next_cursor`, and the `{"error": {...}}` error shape).

## End to end and packaging

- **Compose smoke** (`.github/workflows/compose-smoke.yml`, `make smoke`): builds both images, starts the stack with `docker compose up --wait`, and runs `scripts/smoke.sh`, which checks the UI shell, SPA fallback, security headers, `/config.json`, `/healthz` through the proxy, that the API refuses unauthenticated calls and checks CSRF, and a watch create, read and delete round trip. CI sets `SMOKE_SETUP=1` so the script creates a throwaway owner and an API token, which the alerting check then uses. It also checks the web container runs read-only as uid 10001, and that only `web` publishes a port.
- **Playwright** (`frontend/e2e/`, the `e2e` job in `frontend.yml`): the UI golden path, axe on every route in both themes, 360/768/1280 px and 200 percent zoom reflow, reduced motion, forced colours and a 5,000-line diff, against the production bundle with an in-browser MSW mock API. Traces and screenshots are uploaded on failure. See [frontend.md](frontend.md#end-to-end-tests).
- **Full-stack e2e** (`frontend/e2e-compose/`, `pnpm test:e2e:compose`, run on every PR in `compose-smoke.yml`): the golden path against `docker-compose.test.yml` (db, fixture server in `webhook-echo`, Mailpit, webhook echo) — creating webhook and email channels, detecting a routine clean change and a critical defacement, verifying real alerts arrive at both `webhook-echo` and Mailpit, checking axe accessibility, and verifying offline `/api/docs`. Traces and screenshots are uploaded on failure.

## Fixtures and test data

- Backend fixtures live in `backend/tests/fixtures/`, e2e fixtures in `e2e/fixtures/`, each with a `README.md` giving provenance and licence.
- AI prompt regression eval fixtures live in `backend/tests/fixtures/ai/eval/cases.json`. Structural validation and a mock-provider dry run execute in default `cargo test`; live model evals (`cargo run --example ai_eval` / `cargo test --test ai_eval -- --ignored` / `make ai-eval`) are excluded from default CI to avoid API cost and are run on demand.
- Defacement samples are synthetic or sanitised. No live malicious payloads, no real personal data.
- Test secrets are obviously fake (`test-only-not-a-secret`) and never reused elsewhere.

## Quality gates

| Gate | Where | Status |
| --- | --- | --- |
| fmt, clippy `-D warnings`, `cargo test --locked` | `backend.yml` | Required |
| eslint, prettier, tsc, Vitest with axe, build | `frontend.yml` | Required |
| Playwright with axe (mock API) | `frontend.yml` `e2e` job | Required once branch protection lists it |
| Compose smoke + full-stack Playwright with axe | `compose-smoke.yml` | Required |
| actionlint, SHA-pinned actions, shellcheck | `ci-lint.yml` | Required |
| cargo-deny, cargo-audit, pnpm audit, dependency review | `security.yml` | Required |
| CodeQL | `codeql.yml` | Required |
| Frontend coverage (Vitest v8): statements 88, branches 80, functions 83, lines 90 | `frontend.yml` (floors in `vite.config.ts`, totals in the job summary, report artefact) | Enforced |
| Backend coverage (`cargo llvm-cov`) | `backend.yml` `coverage` job (totals in the job summary, `lcov.info` report artefact) | Advisory for v0.2 and v0.3; floor enforced after two releases (#149) |
| Scheduled fuzzing (`cargo-fuzz`) | `fuzz.yml` (weekly + `workflow_dispatch`, isolated job without secrets; crashes open an issue) | Scheduled (#151) |

## Flaky tests

A test that sometimes passes and sometimes fails, with no code change, is a
bug in the test or in the code. Do not retry it until it passes, and do not
add automatic retries in CI.

### When you see one

1. Rerun the failed job once to confirm it is intermittent. If it fails the
   same way twice, it is probably a real failure: treat it as one.
2. Search for an open issue labelled `flaky` that names the test. If there is
   one, add a comment with the run link. If not, open one:
   - title: `flaky: <test name>`
   - labels: `flaky`, `testing`, and `backend` or `frontend`
   - body: the failing run link, the error output, how often you have seen
     it, and any pattern (one architecture, under load, time of day)
   - an **owner** (assignee): whoever wrote or last changed the test, or the
     person who found it if that is unclear
   - a **deadline**: two weeks from today, as a due date in the body

### Quarantine

Quarantine a test only when it is failing other people's pull requests. Do
it in the same pull request that opens the issue, so the reason is never
lost:

- Rust: `#[ignore = "flaky: #<issue>, owner @<login>, until YYYY-MM-DD"]`
- Vitest: `it.skip("... (flaky: #<issue>, until YYYY-MM-DD)", ...)`

Run a quarantined test by hand while you fix it: `cargo test -- --ignored
<name>`, or remove the `.skip` locally.
Never quarantine a security test (SSRF guard, secret redaction, signature
verification, isolation): fix it or revert the change that broke it.

### Weekly review

Every Monday the maintainer on duty reviews the open `flaky` issues
(<https://github.com/jusso-dev/lookout/issues?q=is%3Aopen+label%3Aflaky>):

- Past its deadline: the owner fixes it this week, or the test is deleted and
  replaced with a better one. A quarantined test does not live past two
  deadlines.
- No owner: assign one.
- Fixed: remove the quarantine marker and close the issue with the fix's
  pull request.

`grep -rn 'flaky:' backend frontend/src` lists every quarantined test. The
release checklist ([releasing.md](releasing.md#release-checklist)) checks that
none is overdue.

### Writing tests that do not flake

- No sleeps for timing: inject a clock or poll for a condition with a timeout.
- No shared state between tests: integration tests create their own database.
- No real network: use the fixture server, or the webhook echo service in
  `docker-compose.test.yml`.
- Bind fixture servers to port 0 and read the port back.
- Make ordering explicit: sort results before comparing.

## Test stack (#147)

`docker-compose.test.yml` adds the services that end-to-end tests deliver to:

| Service | Address inside the stack | From the host | Use |
| --- | --- | --- | --- |
| `webhook-echo` | `http://webhook-echo:8080/` | `http://127.0.0.1:8090/` | Records every request; `GET /requests` reads them back, `DELETE /requests` clears them. Also serves scripted pages (`PUT`/`GET /page/<name>`) and fixtures (`PUT`/`GET`/`DELETE /fixture/<name>`, `DELETE /fixtures`). Source: `scripts/webhook-echo.py`. |
| `mailpit` | SMTP `mailpit:1025` | UI and API on `http://127.0.0.1:8025/` | Catches email (SMTP notifier, #48). |
| `db` | `db:5432` | `127.0.0.1:55432` | Postgres for `cargo test` |

The overlay allows the api and worker to reach `webhook-echo` and `mailpit`
through `LOOKOUT_SSRF_ALLOW`. One command brings everything up:

```bash
make env            # once: .env with a random password
make test-env       # build and start the stack with the test services
make e2e            # smoke test plus the alerting end-to-end check
make test-env-down  # stop it and delete its volumes
```

`make e2e` runs `scripts/smoke.sh` and `scripts/e2e-alerting.sh`, which
creates a webhook channel pointing at `webhook-echo`, sends a test alert and
verifies the HMAC signature on what arrived. The compose-smoke workflow runs
the same steps on every pull request.

## Running everything locally

```bash
make lint          # all linters
make test          # backend and frontend tests (DATABASE_URL needed for backend integration tests)
make up && make smoke   # full stack and smoke test
```
