# Contributing to Lookout

Thanks for helping. This guide covers setting up a development environment, how the repository is laid out, and what a good pull request looks like.

By taking part you agree to the [code of conduct](CODE_OF_CONDUCT.md). Report security problems privately as described in [SECURITY.md](SECURITY.md), never in a public issue.

## Before you start

- Look for an existing issue. The roadmap is split into [epics](https://github.com/jusso-dev/lookout/issues?q=is%3Aissue+label%3Aepic), each with child tasks. Comment on a task before starting so work is not duplicated.
- For anything larger than a small fix, open or discuss an issue first.
- Only monitor sites you own or have permission to monitor, including while testing.

## Repository layout

| Path | What lives there |
| --- | --- |
| `backend/` | Rust crate `lookout`: one binary with `serve`, `worker`, `migrate` and `healthcheck` subcommands |
| `backend/migrations/` | SQL migrations (sqlx), applied by `lookout serve` and `lookout migrate` |
| `backend/tests/` | Integration tests (Postgres and HTTP fixtures) |
| `frontend/` | React, Vite and strict TypeScript UI, managed with pnpm |
| `frontend/nginx/` | nginx config, security headers and runtime `config.json` rendering for the web image |
| `docs/` | Documentation; ADRs in `docs/adr/NNNN-title.md` |
| `scripts/` | Helper scripts, including `smoke.sh` |
| `docker-compose.yml` | Full stack: `db`, `api`, `worker`, `web` |
| `.github/` | CI workflows, Dependabot, issue forms, CODEOWNERS |

## Development setup

You need git and either Docker or the native toolchains. The steps below are written for Linux and macOS. On Windows, use WSL 2.

### Option A: everything in Docker

Needs Docker Engine 24+ or Docker Desktop, with Compose v2.

```bash
git clone https://github.com/jusso-dev/lookout.git
cd lookout
make env        # writes .env with a random Postgres password
make up         # builds both images and waits until healthy
make smoke      # checks the running stack (sign-in only until you create an account)
open http://localhost:8080   # create the owner account on the setup page
```

`make logs` follows logs, `make down` stops the stack and keeps data, and `make clean` deletes the database volume after asking.

For hot reload, run `make dev` instead of `make up`. It adds the Vite dev server on <http://127.0.0.1:5173> (proxying `/api` to the api container), publishes the api on `127.0.0.1:8081`, and rebuilds the backend image when `backend/src` changes (`docker compose --watch`). Stop it with Ctrl-C.

The first backend build compiles every dependency and can take several minutes. Later builds reuse the cached dependency layer. On small machines, limit parallelism with `docker compose build --build-arg CARGO_BUILD_JOBS=2`.

### Option B: native toolchains (fast inner loop)

Prerequisites:

- Rust via [rustup](https://rustup.rs). `backend/rust-toolchain.toml` selects stable with rustfmt and clippy automatically.
- Node 24 (`frontend/.nvmrc`; `nvm use` or `fnm use` picks it up) and pnpm through Corepack: `corepack enable`. The pnpm version comes from `packageManager` in `frontend/package.json`.
- Postgres 17, either local or a throwaway container:

  ```bash
  docker run --rm -d --name lookout-dev-db -p 127.0.0.1:5432:5432 \
    -e POSTGRES_USER=lookout -e POSTGRES_PASSWORD=lookout-dev -e POSTGRES_DB=lookout \
    postgres:17
  ```

  The password above is for local development only. The backend refuses it when `LOOKOUT_ENV=production`.

Backend, in one terminal:

```bash
cd backend
export DATABASE_URL=postgres://lookout:lookout-dev@localhost:5432/lookout
export LOOKOUT_LOG_FORMAT=text
cargo run -- serve      # applies migrations, listens on 0.0.0.0:8080
cargo run -- worker     # in a second terminal
```

Frontend, in another:

```bash
cd frontend
pnpm install
pnpm dev                # Vite dev server; proxies /api and /healthz to localhost:8080
```

Open the URL Vite prints (usually <http://localhost:5173>).

## Running tests and linters

See [docs/testing.md](docs/testing.md) for which kind of test to write and where.

| Command | What it runs |
| --- | --- |
| `make test` | backend `cargo test --locked` and frontend `pnpm test` |
| `make lint` | rustfmt, clippy (`-D warnings`), eslint, prettier, tsc, actionlint, shellcheck, hadolint |
| `make test-env` then `make e2e` | the stack plus webhook echo and Mailpit, then the smoke and alerting end-to-end checks |
| `make audit` | `cargo deny check` and `pnpm audit --prod` |
| `make smoke` | `scripts/smoke.sh` against a running stack |

Backend integration tests read `DATABASE_URL` and create their own throwaway database per test, so any Postgres 17 that the user can create databases on will do.

CI runs the same checks on every pull request, on GitHub-hosted runners only.

## Pull requests

- Branch from `main` and keep one logical change per pull request.
- Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages and the pull request title, for example `feat(worker): retry 5xx with backoff` or `fix(web): keep filters on refresh`. The changelog is generated from them.
- Fill in the pull request template: tests, docs and migration notes.
- CI must be green. A code owner review is required before merge, and `main` uses linear history (squash or rebase).
- Update docs and `.env.example` in the same pull request when behaviour or configuration changes.
- Do not commit secrets, real personal data or live malicious payloads. Test secrets must be obviously fake.

## Common changes

### Adding a database migration

1. Create a file in `backend/migrations/` named `<YYYYMMDDHHMMSS>_<description>.sql`. With sqlx-cli installed: `cd backend && sqlx migrate add <description>`.
2. Migrations are forward-only and must be safe on a populated database: add columns as nullable or with a default, backfill in batches, and create large indexes `CONCURRENTLY` in their own migration where possible.
3. Never edit a migration that has been merged. Add a new one.
4. Use runtime queries (`sqlx::query` / `query_as` with `FromRow`), not the compile-time `query!` macros, so builds never need a database.
5. Add or extend an integration test that runs the migrations against a fresh database, and describe lock and backfill impact in the pull request.

### Adding a defacement signal rule

Signals (Epic 4) are pure functions over the previous and current normalised snapshot that return zero or more `{rule_id, severity, message, details}` records.

1. Add the rule next to the existing ones in the backend signals module, with a stable, snake_case `rule_id`.
2. Keep it deterministic and cheap: no network calls and no unbounded regexes.
3. Add unit tests with a clean/defaced pair and a routine-churn pair that must not fire. Put fixtures in `backend/tests/fixtures/` with provenance notes.
4. Document the rule, its severity and any configuration in `docs/`.

### Adding a notifier (alert channel)

Alerts (Epic 3) are delivered from an outbox, so a notifier only formats and sends.

1. Implement the notifier next to the existing webhook and email channels.
2. Every outbound HTTP request must go through the shared HTTP client constructor so the SSRF guard applies.
3. Secrets (tokens, passwords) come from env vars that also accept a `_FILE` variant, are encrypted at rest if stored, and are never logged.
4. Test success, retryable failure and permanent failure against the fixture HTTP server.

### Adding an AI provider

AI analysis (Epic 5) is optional, off by default and advisory only.

1. Implement the provider behind the existing provider trait. Prefer extending the OpenAI-compatible provider if the API is compatible.
2. Send only diffs and short excerpts, never request headers, cookies or full page bodies. Respect `LOOKOUT_AI_MAX_INPUT_CHARS`.
3. The base URL goes through the SSRF guard. Local models need the explicit `LOOKOUT_AI_ALLOW_PRIVATE_BASE_URL` opt-in.
4. Test against the mock AI provider, including timeouts and malformed output, and update the AI data handling docs.

### Adding an environment variable

Use the `LOOKOUT_` prefix, pick a safe default, and accept `<NAME>_FILE` if it holds a secret. Add it to `backend/src/config_reference.rs` and run `make config-reference` to regenerate [docs/configuration.md](docs/configuration.md); `cargo test` fails if a variable read by the code, the web render script or a compose file is missing from the reference, or if a documented default does not match the code. Add it to `.env.example` (placeholder only) if self-hosters are likely to set it.

### Writing an architecture decision record

For a decision that is hard to reverse (a new dependency, a storage or protocol choice, a security boundary), add `docs/adr/NNNN-short-title.md` in the format of the existing ones and link it from [docs/architecture.md](docs/architecture.md).

## Licence

By contributing, you agree that your contributions are licensed under the [MIT licence](LICENSE).
