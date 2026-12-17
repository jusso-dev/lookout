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

The UI listens on `127.0.0.1:8080` until you say otherwise. Open <http://localhost:8080> on the host (on a remote server, tunnel first: `ssh -L 8080:127.0.0.1:8080 <host>`) and create the owner account on the setup page. Until an account exists, whoever reaches the setup page first becomes the owner, so do this before exposing the port: then set `LOOKOUT_WEB_BIND=0.0.0.0` or put a reverse proxy in front. The same applies to an upgrade from a version without accounts: the first account created owns all existing watches. See [accounts and API tokens](auth.md) for roles, tokens and workspaces. Then check the stack:

```bash
make smoke              # sign-in checks; LOOKOUT_TOKEN=lk_... make smoke for the API too
docker compose ps       # every service should be running, and healthy where it has a check
docker compose logs -f api worker
```

With sign-in on (the default) `make smoke` checks the UI, headers and that the API refuses unauthenticated calls. With an API token (Account → API tokens, editor or owner) it also creates a disabled test watch for `https://example.com/` and deletes it again: `LOOKOUT_TOKEN=lk_... make smoke`. It never creates accounts unless `SMOKE_SETUP=1` is set, which is only for throwaway stacks such as CI.

### Running published images instead of building

Once releases are published, set `LOOKOUT_VERSION` in `.env` to a release tag (for example `0.1.0`) and run:

```bash
docker compose pull
docker compose up -d --no-build --wait
```

### Verifying published images

Release images for `linux/amd64` and `linux/arm64` are signed with cosign and carry SBOM and build provenance attestations. Check them before you run a new version:

```bash
cosign verify ghcr.io/jusso-dev/lookout-backend:0.2.0 \
  --certificate-identity-regexp '^https://github.com/jusso-dev/lookout/\.github/workflows/(images|release)\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
gh attestation verify oci://ghcr.io/jusso-dev/lookout-backend:0.2.0 --repo jusso-dev/lookout
```

Repeat for `lookout-web`. Tags: `X.Y.Z`, `X.Y`, `X` and `latest` for stable releases, `X.Y.Z-rc.N` for pre-releases (never `latest`) and `edge` for `main`. See [releasing.md](releasing.md).

## Configuration

Settings live in `.env`, which compose reads automatically. The most common ones:

| Variable | Default | Purpose |
| --- | --- | --- |
| `POSTGRES_PASSWORD` | none (required) | Database password, used by `db` and in `DATABASE_URL` for `api` and `worker` |
| `POSTGRES_USER`, `POSTGRES_DB` | `lookout` | Database user and name |
| `LOOKOUT_ENV` | `development` | Set `production` on real deployments: startup then fails if the database password is a known default or example value, or if `LOOKOUT_SECRET_KEY` is missing |
| `LOOKOUT_SECRET_KEY` | empty | 32-byte base64 key that encrypts alert channel secrets (`openssl rand -base64 32`). Required in production; back it up |
| `LOOKOUT_WEB_PORT` | `8080` | Host port for the UI |
| `LOOKOUT_WEB_BIND` | `127.0.0.1` | Host interface for the UI. Keep it until the owner account exists; then `0.0.0.0`, or keep `127.0.0.1` behind a local reverse proxy |
| `LOOKOUT_PUBLIC_URL` | `http://localhost:8080` | External URL, used in alert links |
| `LOOKOUT_CORS_ORIGIN` | empty | Only when another site calls the API from a browser with an API token. The Lookout UI itself must be served from the same origin as the api (the bundled `web` container does this): session cookies are not sent cross-origin, so a UI on another origin cannot sign in |
| `LOOKOUT_AUTH_MODE` | `password` | `password` (accounts) or `none` (no sign-in; see below) |
| `LOOKOUT_ALLOW_INSECURE` | `false` | Required to run `none` in compose or in production. Never set it on an instance reachable from an untrusted network |
| `LOOKOUT_SESSION_TTL_HOURS` | `168` | How long a sign-in lasts |
| `LOOKOUT_COOKIE_SECURE` | `true` when `LOOKOUT_PUBLIC_URL` is https | `Secure` flag on the session cookie |
| `LOOKOUT_LOGIN_MAX_ATTEMPTS`, `LOOKOUT_LOGIN_LOCKOUT_MINUTES` | `10`, `15` | Sign-in lockout |
| `LOOKOUT_LOG_FORMAT` | `json` | `json` or `text` |
| `LOOKOUT_AI_PROVIDER` | `none` | `none`, `openai-compatible` or `mock` (tests and demos). Optional AI summaries and verdicts; see [AI change analysis](ai.md) for the other `LOOKOUT_AI_*` variables and exactly what is sent |
| `RUST_LOG` | `info` | Log filter for api and worker |
| `LOOKOUT_VERSION` | `edge` | Image tag |

The web container renders `/config.json` and its nginx config from these at start:

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOOKOUT_WEB_API_BASE_URL` | `/api/v1` | API base URL the UI calls. Keep the default: with sign-in on, the api must be on the same origin as the UI |
| `LOOKOUT_WEB_API_UPSTREAM` | `http://api:8080` | Where nginx proxies `/api/` and `/healthz` |
| `LOOKOUT_WEB_AUTH_MODE` | `password` | Fallback only: the UI reads the real mode from the api (`GET /api/v1/auth/session`) |
| `LOOKOUT_WEB_AI_ENABLED` | `false` | Shows AI features in the UI |
| `LOOKOUT_WEB_CSP_CONNECT_SRC` | empty | Extra `connect-src` origins (space separated) for an api on another origin |
| `NGINX_RESOLVER` | from `/etc/resolv.conf` | DNS server nginx uses to find the api |

Invalid values stop the web container with a clear error in `docker compose logs web`.

Operations settings added in v0.2 (set them on `api` and `worker`):

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOOKOUT_SHUTDOWN_GRACE_SECS` | `25` | On SIGTERM the api stops accepting connections and the worker stops claiming watches; open requests and running checks get this long to finish. Checks still running after it are cut short and their claims released, so they run again straight away rather than after the lease. The compose file gives both containers a `stop_grace_period` of 30s so Docker does not kill them first. |
| `LOOKOUT_RATE_LIMIT_PER_MIN` | `600` | API requests per minute per client IP, and per bearer token when one is sent. Over the limit the api answers `429 rate_limited` with `Retry-After`. 0 turns it off. Health checks are never limited. |
| `LOOKOUT_TRUSTED_PROXIES` | web's `backend` address in compose (`172.31.250.10`); empty outside compose | CIDRs or addresses whose `X-Forwarded-For` is believed. Only entries appended by trusted proxies are used, so a client cannot spoof its address. Empty means the TCP peer is the client. |
| `LOOKOUT_BACKEND_SUBNET`, `LOOKOUT_WEB_BACKEND_IP` | `172.31.250.0/24`, `172.31.250.10` | The compose `backend` network and web's fixed address on it. Change both if the subnet clashes with one on the host. |
| `LOOKOUT_MAX_REQUEST_BYTES` | `65536` | Largest request body; bigger ones get `413 payload_too_large`. |
| `LOOKOUT_HOST_MIN_GAP_MS` | `1000` | Minimum time between requests to one site (scheme, host and port), shared by all workers through the database. |
| `LOOKOUT_RESPECT_ROBOTS` | `true` | Honour robots.txt. A watch with `ignore_robots: true` overrides it, for sites you run yourself. |
| `LOOKOUT_METRICS_BIND`, `LOOKOUT_METRICS_TOKEN` | off | Prometheus endpoint on its own port; see [metrics.md](metrics.md). |

Every API request reaches the api from web's nginx over the compose
`backend` network, so the api must trust web's address **on `backend`**
(not the `frontend` network). Compose pins web to `172.31.250.10` there and
sets `LOOKOUT_TRUSTED_PROXIES` to it by default, so each browser gets its
own rate limit and sign-in lockout. If you set `LOOKOUT_TRUSTED_PROXIES`
yourself, keep web's address in it.

With a TLS proxy in front, the hops are: browser, TLS proxy, web (nginx),
api. nginx appends the address it sees, which is the TLS proxy's. For the
api to see the browser, the TLS proxy must also set `X-Forwarded-For`, and
its address as web sees it must be trusted too. For a proxy on the host
that is the `frontend` network gateway (`docker network inspect
lookout_frontend`, often `172.18.0.1`):
`LOOKOUT_TRUSTED_PROXIES=172.31.250.10,172.18.0.1`. Without it, everyone
behind the proxy shares one per-IP limit; the per-account lockout still
works.

### Being polite to watched sites

Lookout identifies itself with the user agent
`Lookout/<version> (+https://github.com/jusso-dev/lookout)`, which
`LOOKOUT_USER_AGENT` overrides. robots.txt is matched on the product token,
the part before the first `/` (`lookout` by default), falling back to the
`*` group, following RFC 9309 (longest match wins; `*` and `$` work).

robots.txt is fetched once per site and cached for a day. A missing file
(4xx) allows everything. A file that cannot be read (5xx, timeout) also
allows everything and is asked for again after an hour, so a monitor does
not go quiet exactly when a site is failing. A URL that robots.txt
disallows is recorded as a failed check, "disallowed by robots.txt"; set
`ignore_robots` on the watch to monitor it anyway.

Requests to one site are spaced at least `LOOKOUT_HOST_MIN_GAP_MS` apart
across all workers, and at most `LOOKOUT_PER_HOST_CONCURRENCY` (default 2)
run at once in each worker, out of `LOOKOUT_WORKER_CONCURRENCY` (default 8)
in total; the worker logs these limits when it starts. When the last fetch
had an `ETag` or `Last-Modified`, Lookout sends `If-None-Match` and
`If-Modified-Since`, so an unchanged page costs the site a `304` and no
body. A `304` whose `ETag` does not match the one sent is not trusted and
the page is fetched again in full; after a watch is edited, the next fetch
is a full one.

Every other variable (worker tuning, fetch limits, the SSRF allowlist and more) is in the [configuration reference](configuration.md), which is generated from the code. To set one, add it to the `environment` of `api` and `worker` in a `docker-compose.override.yml`.

### Optional services (profiles)

| Command | Adds |
| --- | --- |
| `docker compose --profile mail-test up -d` | Mailpit: catches outgoing email. UI on `http://127.0.0.1:8025`, SMTP at `mailpit:1025`. |
| `make dev` | Development: the Vite dev server with hot reload on `http://127.0.0.1:5173`, the api on `127.0.0.1:8081`, and backend rebuilds on change. See [CONTRIBUTING.md](https://github.com/jusso-dev/lookout/blob/main/CONTRIBUTING.md#option-a-everything-in-docker). Never use it in production. |
| `make test-env` | The test services (webhook echo, Mailpit). See [testing.md](testing.md#test-stack-147). |

A `browser` profile (headless browser for visual checks) arrives with Epic 8.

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

### Caddy or Traefik in compose (automatic HTTPS)

Two ready-made overlays put a proxy in the stack, obtain Let's Encrypt
certificates, redirect HTTP to HTTPS, set HSTS and stream server-sent events
without buffering. `web` is then no longer published; only the proxy listens
on ports 80 and 443. Point the DNS name at the host first, and make sure ports
80 and 443 are reachable for the ACME challenge.

```bash
# .env
LOOKOUT_DOMAIN=lookout.example.com
LOOKOUT_ACME_EMAIL=ops@example.com
LOOKOUT_PUBLIC_URL=https://lookout.example.com
```

Caddy (recommended: no Docker socket needed):

```bash
docker compose -f docker-compose.yml -f deploy/caddy/docker-compose.caddy.yml up -d --wait
```

Traefik:

```bash
docker compose -f docker-compose.yml -f deploy/traefik/docker-compose.traefik.yml up -d --wait
```

The Traefik example reads routing labels through a read-only Docker socket.
Access to that socket is equivalent to root on the host, so keep Traefik's
dashboard off. Use Caddy if that is not acceptable.

To avoid typing `-f` every time, set `COMPOSE_FILE` in `.env`, for example
`COMPOSE_FILE=docker-compose.yml:deploy/caddy/docker-compose.caddy.yml`.
Both overlays have commented basic authentication you should enable until
Lookout has accounts. Back up the `caddy-data` or `traefik-letsencrypt` volume
with the database so certificates survive a rebuild. Proxy configuration is
in [`deploy/caddy/Caddyfile`](../deploy/caddy/Caddyfile) and
[`deploy/traefik/docker-compose.traefik.yml`](../deploy/traefik/docker-compose.traefik.yml).

### Caddy on the host

```caddyfile
lookout.example.com {
    encode zstd gzip
    header Strict-Transport-Security "max-age=31536000; includeSubDomains"
    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1   # do not buffer server-sent events
    }
}
```

Caddy obtains and renews certificates automatically.

### Another proxy

Point it at `http://127.0.0.1:8080` (or join it to the compose project's `frontend` network and target `web:8080`). Make sure it:

- forwards `Host`, `X-Forwarded-For` and `X-Forwarded-Proto`
- does not buffer responses on `/api/` and has no short response timeout there (live updates use server-sent events)
- sets HSTS (`Strict-Transport-Security`), since Lookout's own nginx cannot know it is behind TLS

## Upgrades

1. Read the release notes for breaking changes and manual steps.
2. [Back up](#backups-and-restore) the database.
3. **Upgrading to the first version with accounts (v0.2) only:** existing watches and channels move into the `Default` workspace, and the first account created owns them. An `.env` copied from an older example may still say `LOOKOUT_WEB_BIND=0.0.0.0`, which the new loopback default does not override. So first make the UI private: set `LOOKOUT_WEB_BIND=127.0.0.1` in `.env`, and take any public reverse proxy in front of Lookout offline or restrict it to your own address.
4. Update and restart:

   ```bash
   git pull                       # or set LOOKOUT_VERSION to the new tag
   docker compose up -d --build --wait    # or: docker compose pull && docker compose up -d --no-build --wait
   ```

5. **v0.2 only:** create the owner on the setup page from the host, or through `ssh -L 8080:127.0.0.1:8080 <host>`. Only then restore the public bind or the reverse proxy.

The api applies migrations on start. Migrations are forward-only, so to roll back you restore the backup taken in step 2 and run the old version.

### Postgres major versions

The compose file pins Postgres 17. A data directory from one major version cannot be opened by another, so Dependabot does not propose major Postgres bumps. To move to a new major version: back up with `pg_dump`, stop the stack, remove the `pgdata` volume, change the image, start `db`, and restore. Patch updates (17.x) need no special steps.

## Backups and restore

Use [`scripts/backup.sh`](https://github.com/jusso-dev/lookout/blob/main/scripts/backup.sh) and [`scripts/restore.sh`](https://github.com/jusso-dev/lookout/blob/main/scripts/restore.sh) (or `make backup` / `make restore FILE=...`) for verified `pg_dump` custom-format backups with SHA-256 checksums:

```bash
scripts/backup.sh
# writes ./backups/lookout-YYYYMMDD-HHMMSSZ.dump (mode 600) + .sha256

scripts/restore.sh backups/lookout-YYYYMMDD-HHMMSSZ.dump
```

For scheduled containerised backups (`deploy/backup/docker-compose.backup.yml`), backing up `LOOKOUT_SECRET_KEY`, restoring onto a fresh host, and restoring an older backup into a newer Lookout version, see the [operations guide](operations.md#backups). For snapshot pruning and storage limits, see [retention and storage](retention.md).

## Low-memory hosts

Building the Rust backend is the heaviest step. On hosts with under 2 GB of RAM (for example a Raspberry Pi):

- limit build parallelism: `docker compose build --build-arg CARGO_BUILD_JOBS=1`
- or build elsewhere and use published images (see [running published images](#running-published-images-instead-of-building))

Running needs far less: the compose file caps `api` and `worker` at 512 MB each and `web` at 128 MB. Adjust `deploy.resources.limits` in an override if needed.

## Troubleshooting

Common install-time issues are below; for day-2 errors (lockouts, migrations, restore failures, SSE buffering, worker queue lag), see the full troubleshooting table in [operations.md](operations.md#troubleshooting).

| Symptom | Likely cause and fix |
| --- | --- |
| `required variable POSTGRES_PASSWORD is missing a value` | No `.env`, or `POSTGRES_PASSWORD` is empty. Run `make env`. |
| `bind: address already in use` | Something else uses port 8080. Set `LOOKOUT_WEB_PORT` in `.env`. |
| `api` restarts with a password authentication error | `POSTGRES_PASSWORD` was changed after the volume was created. Postgres keeps the original password. Change it back, or change it inside Postgres with `ALTER USER`. |
| `api` refuses to start mentioning `LOOKOUT_ENV=production` | The database password is a known default, or `LOOKOUT_SECRET_KEY` is missing or a placeholder. Set strong values. |
| UI loads but says the API is unreachable | Check `docker compose ps` and `docker compose logs api`. The UI is designed to keep working while the api restarts. |
| `web` exits with `lookout-render: error: ...` | An invalid `LOOKOUT_WEB_*` value. The message names it. |
| Watches stay in error with a "blocked" message | The SSRF guard refuses private, loopback and metadata addresses by design. Allow specific ranges with `LOOKOUT_SSRF_ALLOW` only if you really mean to monitor internal sites. |

## Kubernetes (optional Helm chart)

Docker Compose is the primary supported path. If you run Kubernetes, an optional Helm chart is available in [`deploy/helm/lookout`](https://github.com/jusso-dev/lookout/blob/main/deploy/helm/lookout/README.md) and published on releases as a signed OCI artefact at `oci://ghcr.io/jusso-dev/charts/lookout`. It supports external Postgres via existing Kubernetes Secrets, `restricted` Pod Security Standards, deny-by-default `NetworkPolicy` rules (including worker egress isolation), SSE-friendly Ingress and TLS, Prometheus `ServiceMonitor` and `PrometheusRule` resources, and worker `HPA` and `PodDisruptionBudget` manifests.

## Uninstall

```bash
docker compose down             # stop and remove containers and networks; keeps data
docker compose down --volumes   # also DELETES the database volume and all Lookout data
docker image rm ghcr.io/jusso-dev/lookout-backend:edge ghcr.io/jusso-dev/lookout-web:edge
```

Then delete the cloned directory, including `.env`.
