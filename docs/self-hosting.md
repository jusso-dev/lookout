# Self-hosting Lookout

This guide takes you from nothing to a running Lookout instance with Docker Compose, then covers TLS, configuration, upgrades, backups and removal.

> **Status:** Lookout is pre-release. Expect breaking changes between versions until 1.0, and read the release notes before upgrading.

Only monitor sites you own or have permission to monitor, and keep intervals sensible.

## What gets installed

| Service | Image | Role | Published |
| --- | --- | --- | --- |
| `web` | `ghcr.io/jusso-dev/lookout-web` | nginx serving the UI; proxies `/api/` and `/healthz` to `api` | Yes, port 8080 |
| `api` | `ghcr.io/jusso-dev/lookout-backend` (`serve`) | REST API; applies database migrations on start | No |
| `worker` | `ghcr.io/jusso-dev/lookout-backend` (`worker`) | Fetches watched pages on schedule, stores snapshots, detects changes | No |
| `db` | `postgres:17` | Data, in the `pgdata` volume | No |

Only `web` is reachable from outside. `db` and `api` sit on an internal network. Containers run as non-root, with a read-only root filesystem, all capabilities dropped and `no-new-privileges`.

## Prerequisites

- A Linux host (amd64 or arm64), or macOS / Windows with Docker Desktop. On Windows, use WSL 2 and clone inside the WSL filesystem.
- Docker Engine 24 or later with the Compose v2 plugin (`docker compose version`).
- 1 GB of free RAM for running. Building the backend from source needs about 2 GB and several minutes; see [low-memory hosts](#low-memory-hosts).
- Outbound HTTPS from the host, so the worker can reach the sites you watch.
- `git`, `make` and `curl` are handy but optional.

## Install

```bash
git clone https://github.com/jusso-dev/lookout.git
cd lookout
make env
```

`make env` copies `.env.example` to `.env` with a random 48-character hex `POSTGRES_PASSWORD`, readable only by you. Without `make`:

```bash
cp .env.example .env
chmod 600 .env
# then set POSTGRES_PASSWORD in .env, for example to the output of:
openssl rand -hex 24
```

Use letters and digits only for the password (or percent-encode it), because it is embedded in a connection URL.

## First run

```bash
docker compose up -d --build --wait
```

This builds both images, starts Postgres, waits for it to be healthy, starts the api (which applies migrations), then the worker and web. `--wait` returns once every service with a health check is healthy.

Open <http://localhost:8080> (or `http://<host>:8080`) and create the owner account on the setup page. See [accounts and API tokens](auth.md) for roles, tokens and workspaces. Then check the stack:

```bash
make smoke              # or: scripts/smoke.sh http://localhost:8080
docker compose ps       # every service should be running, and healthy where it has a check
docker compose logs -f api worker
```

`make smoke` creates a disabled test watch for `https://example.com/` and deletes it again. With sign-in on (the default) it needs an API token: create one under Account → API tokens and run `LOOKOUT_TOKEN=lk_... make smoke`.

### Running published images instead of building

Once releases are published, set `LOOKOUT_VERSION` in `.env` to a release tag (for example `0.1.0`) and run:

```bash
docker compose pull
docker compose up -d --no-build --wait
```

## Configuration

Settings live in `.env`, which compose reads automatically. The most common ones:

| Variable | Default | Purpose |
| --- | --- | --- |
| `POSTGRES_PASSWORD` | none (required) | Database password, used by `db` and in `DATABASE_URL` for `api` and `worker` |
| `POSTGRES_USER`, `POSTGRES_DB` | `lookout` | Database user and name |
| `LOOKOUT_ENV` | `development` | Set `production` on real deployments: startup then fails if the database password is a known default or example value, or if `LOOKOUT_SECRET_KEY` is missing |
| `LOOKOUT_SECRET_KEY` | empty | 32-byte base64 key that encrypts alert channel secrets (`openssl rand -base64 32`). Required in production; back it up |
| `LOOKOUT_WEB_PORT` | `8080` | Host port for the UI |
| `LOOKOUT_WEB_BIND` | `0.0.0.0` | Host interface for the UI; set `127.0.0.1` behind a local reverse proxy |
| `LOOKOUT_PUBLIC_URL` | `http://localhost:8080` | External URL, used in alert links |
| `LOOKOUT_CORS_ORIGIN` | empty | Only when the UI is served from a different origin than the api |
| `LOOKOUT_AUTH_MODE` | `password` | `password` (accounts) or `none` (no sign-in; see below) |
| `LOOKOUT_ALLOW_INSECURE` | `false` | Required to run `none` in compose or in production. Never set it on an instance reachable from an untrusted network |
| `LOOKOUT_SESSION_TTL_HOURS` | `168` | How long a sign-in lasts |
| `LOOKOUT_COOKIE_SECURE` | `true` when `LOOKOUT_PUBLIC_URL` is https | `Secure` flag on the session cookie |
| `LOOKOUT_LOGIN_MAX_ATTEMPTS`, `LOOKOUT_LOGIN_LOCKOUT_MINUTES` | `10`, `15` | Sign-in lockout |
| `LOOKOUT_LOG_FORMAT` | `json` | `json` or `text` |
| `RUST_LOG` | `info` | Log filter for api and worker |
| `LOOKOUT_VERSION` | `edge` | Image tag |

The web container renders `/config.json` and its nginx config from these at start:

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOOKOUT_WEB_API_BASE_URL` | `/api/v1` | API base URL the UI calls. Keep the default unless the api is on another origin |
| `LOOKOUT_WEB_API_UPSTREAM` | `http://api:8080` | Where nginx proxies `/api/` and `/healthz` |
| `LOOKOUT_WEB_AUTH_MODE` | `password` | Fallback only: the UI reads the real mode from the api (`GET /api/v1/auth/session`) |
| `LOOKOUT_WEB_AI_ENABLED` | `false` | Shows AI features in the UI |
| `LOOKOUT_WEB_CSP_CONNECT_SRC` | empty | Extra `connect-src` origins (space separated) for an api on another origin |
| `NGINX_RESOLVER` | from `/etc/resolv.conf` | DNS server nginx uses to find the api |

Invalid values stop the web container with a clear error in `docker compose logs web`.

Further worker and api tuning variables (`LOOKOUT_WORKER_*`, `LOOKOUT_FETCH_*`, `LOOKOUT_SSRF_*` and more) are described in the epics and will move to a generated configuration reference (#158). To set one, add it to the `environment` of `api` and `worker` in a `docker-compose.override.yml`.

### Secrets as files

Any secret variable can be given as a file instead: set `<NAME>_FILE` to a path inside the container. The file wins if both are set. With Docker secrets:

```yaml
# docker-compose.override.yml
services:
  api:
    environment:
      DATABASE_URL: ""
      DATABASE_URL_FILE: /run/secrets/database_url
    secrets: [database_url]
  worker:
    environment:
      DATABASE_URL: ""
      DATABASE_URL_FILE: /run/secrets/database_url
    secrets: [database_url]
secrets:
  database_url:
    file: ./secrets/database_url   # chmod 600, not committed
```

## TLS with a reverse proxy

Do not expose Lookout to the internet over plain HTTP. Put a reverse proxy in front that terminates TLS, and bind `web` to localhost so only the proxy can reach it:

```bash
# .env
LOOKOUT_ENV=production
LOOKOUT_SECRET_KEY=<output of: openssl rand -base64 32>
LOOKOUT_WEB_BIND=127.0.0.1
LOOKOUT_PUBLIC_URL=https://lookout.example.com
```

With `LOOKOUT_PUBLIC_URL` on https the session cookie is marked `Secure`. Keep `LOOKOUT_AUTH_MODE=password`: in production the api refuses to start with `none` unless `LOOKOUT_ALLOW_INSECURE=true` is set, and `none` must never be reachable from the internet. Extra layers at the proxy (a VPN, an IP allow list or SSO forward-auth) are still a good idea.

### Caddy on the host

```caddyfile
lookout.example.com {
    encode zstd gzip
    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1   # do not buffer server-sent events
    }
}
```

Caddy obtains and renews certificates automatically.

### Traefik or another proxy

Point it at `http://127.0.0.1:8080` (or join it to the compose project's `frontend` network and target `web:8080`). Make sure it:

- forwards `Host`, `X-Forwarded-For` and `X-Forwarded-Proto` (the bundled `web` container sets `X-Real-IP` for the api's sign-in lockout)
- does not buffer responses on `/api/` (live updates use server-sent events)
- sets HSTS (`Strict-Transport-Security`), since Lookout's own nginx cannot know it is behind TLS

A full Caddy and Traefik example with a `docker-compose.override.example.yml` is planned (#196).

## Upgrades

1. Read the release notes for breaking changes and manual steps.
2. [Back up](#backups-and-restore) the database.
3. Update and restart:

   ```bash
   git pull                       # or set LOOKOUT_VERSION to the new tag
   docker compose up -d --build --wait    # or: docker compose pull && docker compose up -d --no-build --wait
   ```

The api applies migrations on start. Migrations are forward-only, so to roll back you restore the backup taken in step 2 and run the old version.

### Postgres major versions

The compose file pins Postgres 17. A data directory from one major version cannot be opened by another, so Dependabot does not propose major Postgres bumps. To move to a new major version: back up with `pg_dump`, stop the stack, remove the `pgdata` volume, change the image, start `db`, and restore. Patch updates (17.x) need no special steps.

## Backups and restore

Back up with `pg_dump` from the running `db` container:

```bash
docker compose exec -T db sh -c 'pg_dump -U "$POSTGRES_USER" -d "$POSTGRES_DB" --format=custom' \
  > "lookout-$(date +%Y%m%d-%H%M%S).dump"
```

Store backups off the host and test a restore now and then. To restore into a fresh stack:

```bash
docker compose up -d --wait db
docker compose exec -T db sh -c 'pg_restore -U "$POSTGRES_USER" -d "$POSTGRES_DB" --clean --if-exists --no-owner' \
  < lookout-YYYYMMDD-HHMMSS.dump
docker compose up -d --wait
```

Snapshots can grow large. Retention settings arrive with Epic 14. A scripted backup tool is planned (#94).

## Low-memory hosts

Building the Rust backend is the heaviest step. On hosts with under 2 GB of RAM (for example a Raspberry Pi):

- limit build parallelism: `docker compose build --build-arg CARGO_BUILD_JOBS=1`
- or build elsewhere and use published images (see [running published images](#running-published-images-instead-of-building))

Running needs far less: the compose file caps `api` and `worker` at 512 MB each and `web` at 128 MB. Adjust `deploy.resources.limits` in an override if needed.

## Troubleshooting

| Symptom | Likely cause and fix |
| --- | --- |
| `required variable POSTGRES_PASSWORD is missing a value` | No `.env`, or `POSTGRES_PASSWORD` is empty. Run `make env`. |
| `bind: address already in use` | Something else uses port 8080. Set `LOOKOUT_WEB_PORT` in `.env`. |
| `api` restarts with a password authentication error | `POSTGRES_PASSWORD` was changed after the volume was created. Postgres keeps the original password. Change it back, or change it inside Postgres with `ALTER USER`. |
| `api` refuses to start mentioning `LOOKOUT_ENV=production` | The database password is a known default, or `LOOKOUT_SECRET_KEY` is missing or a placeholder. Set strong values. |
| UI loads but says the API is unreachable | Check `docker compose ps` and `docker compose logs api`. The UI is designed to keep working while the api restarts. |
| `web` exits with `lookout-render: error: ...` | An invalid `LOOKOUT_WEB_*` value. The message names it. |
| Watches stay in error with a "blocked" message | The SSRF guard refuses private, loopback and metadata addresses by design. Allow specific ranges with `LOOKOUT_SSRF_ALLOW` only if you really mean to monitor internal sites. |

## Uninstall

```bash
docker compose down             # stop and remove containers and networks; keeps data
docker compose down --volumes   # also DELETES the database volume and all Lookout data
docker image rm ghcr.io/jusso-dev/lookout-backend:edge ghcr.io/jusso-dev/lookout-web:edge
```

Then delete the cloned directory, including `.env`.
