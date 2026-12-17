# Operations guide

Day-2 operations for a self-hosted Lookout deployment: routine health checks, upgrades, backups, restores, storage maintenance and troubleshooting.

For initial installation and reverse proxy setup, see the [self-hosting guide](self-hosting.md). For every environment variable, see the [configuration reference](configuration.md). For Prometheus metrics and Grafana dashboards, see [metrics](metrics.md).

## Routine checks and graceful shutdown

### Health endpoints

| Endpoint | Purpose | Reachable from |
| --- | --- | --- |
| `GET /healthz` | API liveness (`{"status":"ok","version":"..."}`) | `web` proxy (public) |
| `GET /readyz` | API readiness — returns `503` when Postgres is unreachable | `api` container health check (internal) |
| `GET /nginx-health` | Web container liveness | `web` container health check |
| `GET /metrics` | Prometheus metrics (when `LOOKOUT_METRICS_BIND` is set) | Metrics port only (see [metrics.md](metrics.md)) |

Quick status check on the host:

```bash
docker compose ps
docker compose logs --tail=100 api worker web
LOOKOUT_TOKEN=lk_... make smoke
```

### Graceful shutdown

On `SIGTERM` (`docker compose stop` or `docker compose down`), `api` stops accepting new connections and `worker` stops claiming new watches. Both wait up to `LOOKOUT_SHUTDOWN_GRACE_SECS` (default `25` seconds) for in-flight HTTP requests and running checks to finish. Any check still running at the deadline is cancelled and its lease is released immediately so another worker can pick it up without waiting for the lease timeout.

`docker-compose.yml` sets `stop_grace_period: 30s` on `api` and `worker` so Docker does not send `SIGKILL` before Lookout finishes draining. If you increase `LOOKOUT_SHUTDOWN_GRACE_SECS`, raise `stop_grace_period` to match (at least 5 seconds higher).

## Upgrades

### Before you upgrade

1. Read the [GitHub Release notes](https://github.com/jusso-dev/lookout/releases) for breaking changes, new environment variables and migration notes.
2. Back up the database with [`scripts/backup.sh`](https://github.com/jusso-dev/lookout/blob/main/scripts/backup.sh) (see [Backups](#backups) below).
3. Confirm you have a copy of `LOOKOUT_SECRET_KEY` (stored in `.env` or your secret file) backed up safely off the host.
4. Optional: verify the new release images with `cosign verify` and `gh attestation verify` (see [releasing.md](releasing.md#verifying-a-release)).

### Standard Compose upgrade

When running published images, update `LOOKOUT_VERSION` in `.env` to the target tag (for example `0.2.0`), then pull and recreate:

```bash
docker compose pull
docker compose up -d --no-build --wait
```

When building from a git checkout instead:

```bash
git fetch origin
git checkout vX.Y.Z
docker compose up -d --build --wait
```

Verify the stack after the upgrade:

```bash
docker compose ps
docker compose logs --tail=50 api worker
LOOKOUT_TOKEN=lk_... make smoke
```

### Forward-only migrations and multi-version upgrades

`api` (`lookout serve`) applies pending SQL migrations automatically before serving traffic. `worker` never runs migrations and waits for `api` to become healthy (`depends_on: api: condition: service_healthy`).

- **Skipping versions:** migrations are numbered and applied in order, so upgrading across several minor versions applies every intermediate migration automatically. Read the release notes for every version you skip in case a manual configuration change is required.
- **Standalone migration step:** if you prefer to run migrations explicitly before restarting `api`, stop `api` and `worker`, run `docker compose run --rm --no-deps api migrate`, and then start the stack.
- **Upgrading to v0.2 (first release with accounts):** set `LOOKOUT_WEB_BIND=127.0.0.1` and pause any public reverse proxy before restarting, create the owner account over localhost or SSH tunnel, and only then re-expose the UI (see [self-hosting.md](self-hosting.md#upgrades)).

### Upgrading PostgreSQL

- **Patch releases (17.x to 17.y):** safe in place. Pull the updated image and run `docker compose up -d --wait db`.
- **Major versions (for example Postgres 17 to 18):** Postgres cannot open a data directory from a different major version. Follow this sequence:

  ```bash
  # 1. Take a verified logical backup while the old Postgres is running
  scripts/backup.sh backups/pre-pg-upgrade.dump

  # 2. Stop the stack and remove the old data volume
  docker compose down
  docker volume rm lookout_pgdata

  # 3. Update the postgres image tag in docker-compose.yml (or override)
  # 4. Start the new Postgres and restore
  docker compose up -d --wait db
  scripts/restore.sh --yes backups/pre-pg-upgrade.dump
  ```

### Rollback

Migrations are **forward-only** (there are no down migrations). Older binaries are not guaranteed to work against a newer schema.

1. **If no migration ran** (the new release added no migrations, or `api` never started): set `LOOKOUT_VERSION` back to the previous tag and run `docker compose up -d --no-build --wait`.
2. **If migrations ran:**
   1. Stop writers: `docker compose stop api worker`.
   2. Set `LOOKOUT_VERSION` back to the previous tag in `.env`.
   3. Restore the pre-upgrade backup: `scripts/restore.sh --yes backups/lookout-YYYYMMDD-HHMMSSZ.dump`.
   4. Confirm health with `docker compose ps` and `make smoke`.

Any checks or edits made after the backup are lost when rolling back. Where data is intact, prefer fixing forward with a patch release.

## Backups

### What to back up

| Asset | How it is backed up | Why it matters |
| --- | --- | --- |
| PostgreSQL database (`pgdata`) | `scripts/backup.sh` (`pg_dump --format=custom`) | All watches, snapshots, diffs, changes, alerts, users and workspaces |
| `LOOKOUT_SECRET_KEY` | Your password manager or secrets vault (store separately from DB dumps) | Required to decrypt alert channel secrets stored in the database |
| `.env` and any `docker-compose.override.yml` | Secrets vault / encrypted config backup | Configuration, reverse proxy domain and tuning |
| Reverse proxy certificate volume (`caddy-data` or `traefik-letsencrypt`) | Volume archive or off-host sync | Avoids hitting Let's Encrypt rate limits on rebuild |

Store database dumps and `LOOKOUT_SECRET_KEY` **separately** so an attacker who steals a backup archive cannot decrypt alert credentials.

### Manual backup

```bash
# Default: writes ./backups/lookout-YYYYMMDD-HHMMSSZ.dump (mode 600) + .sha256
# and verifies the archive with `pg_restore --list`.
scripts/backup.sh
# or via Makefile:
make backup

# Custom path and retain the newest 14 dumps:
scripts/backup.sh --output /mnt/backups/lookout-$(date -u +%Y%m%d).dump --keep 14

# Stream directly to stdout (for piping into gpg, restic or rclone):
scripts/backup.sh --output - | gpg --encrypt -r ops@example.com > lookout.dump.gpg

# External Postgres (without Docker Compose):
DATABASE_URL="postgres://..." scripts/backup.sh --direct --output ./backups/lookout.dump
```

### Automated backups with Docker Compose

An optional Compose overlay in [`deploy/backup/docker-compose.backup.yml`](https://github.com/jusso-dev/lookout/blob/main/deploy/backup/docker-compose.backup.yml) runs a hardened `backup` container pinned to the same Postgres 17 image as `db`:

```bash
docker compose -f docker-compose.yml -f deploy/backup/docker-compose.backup.yml up -d
```

Configuration via `.env`:

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOOKOUT_BACKUP_DIR` | `./backups` | Host directory where `.dump` and `.sha256` files are written |
| `LOOKOUT_BACKUP_INTERVAL_SECS` | `86400` | Seconds between backups (24 hours) |
| `LOOKOUT_BACKUP_KEEP` | `14` | Number of newest dumps to keep |

You can also schedule `scripts/backup.sh --keep 14` with a host cron job or systemd timer and copy `./backups/` off the host with `rclone`, `restic` or `borg`.

### Verifying backups

`scripts/backup.sh` and the `backup` Compose service both verify every dump with `pg_restore --list` and generate a `.sha256` checksum. Periodically test an actual restore into a disposable stack or test database — a backup that has never been restored is untested.

## Restore

### Standard restore (Compose)

```bash
scripts/restore.sh backups/lookout-YYYYMMDD-HHMMSSZ.dump
# or via Makefile:
make restore FILE=backups/lookout-YYYYMMDD-HHMMSSZ.dump
```

What `scripts/restore.sh` does, in order:

1. Verifies the `.sha256` checksum if `<file>.sha256` exists alongside the dump.
2. Validates the archive table of contents with `pg_restore --list` before stopping anything.
3. Prompts for confirmation (pass `--yes` for non-interactive runs).
4. Stops `api` and `worker` so no writes race the restore.
5. Terminates lingering connections, resets the `public` schema, and restores the archive in a single transaction (`--single-transaction --exit-on-error`).
6. Starts `api` first (applying any pending forward migrations) and waits until healthy, then starts `worker` and `web`.

For an external Postgres instance:

```bash
DATABASE_URL="postgres://..." scripts/restore.sh --direct --yes backups/lookout.dump
```

### Restoring onto a fresh host

1. Install Lookout and copy `.env` (or recreate it with `make env`, then set the **original** `LOOKOUT_SECRET_KEY` and `LOOKOUT_PUBLIC_URL`).
2. Start only Postgres: `docker compose up -d --wait db`.
3. Run `scripts/restore.sh --yes /path/to/lookout-YYYYMMDD-HHMMSSZ.dump`.
4. Confirm `make smoke` passes and sign in with your existing owner account.

If `LOOKOUT_SECRET_KEY` does not match the key used when the backup was taken, encrypted alert channel secrets (webhook URLs, SMTP passwords) cannot be decrypted until the original key is restored or the channels are re-saved.

### Restoring into a newer version of Lookout

Restoring a backup taken on an **older** version of Lookout into a **newer** version is supported and tested in CI:

1. Stop `api` and `worker` (handled automatically by `scripts/restore.sh`).
2. Restore the older dump into Postgres.
3. Start the newer `api` container (or run `docker compose run --rm --no-deps api migrate`). `lookout` reads `_sqlx_migrations` from the restored database and applies every newer migration in order before starting `worker`.
4. Check `docker compose logs api` to confirm migrations completed cleanly, and review the release notes for any new required environment variables.

The reverse — restoring a backup from a **newer** version into an **older** version of Lookout — is **not supported**, because migrations are forward-only and newer schema changes may be incompatible with older binaries. Always match or exceed the Lookout version that produced the dump.

## Storage and maintenance

- **Snapshot retention:** configure per-watch and global retention policies so snapshots and diffs do not grow without bound (see [retention.md](retention.md)).
- **Database size check:**

  ```bash
  docker compose exec -T db sh -c 'psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -c "
    SELECT relname AS table,
           pg_size_pretty(pg_total_relation_size(relid)) AS total_size
    FROM pg_catalog.pg_statio_user_tables
    ORDER BY pg_total_relation_size(relid) DESC;
  "'
  ```

- **Log rotation:** `docker-compose.yml` configures the `json-file` driver with `max-size: 10m` and `max-file: 3` per container.
- **Reclaiming space after large prunes:** PostgreSQL autovacuum reuses freed tuples automatically. If disk space must be returned to the OS after pruning gigabytes of old snapshots, stop `api` and `worker` and run `VACUUM FULL snapshots;` (note this takes an exclusive lock and temporarily needs free space equal to the table size).

## Troubleshooting

| Symptom | Likely cause | Diagnosis and fix |
| --- | --- | --- |
| `required variable POSTGRES_PASSWORD is missing a value` | `.env` does not exist or `POSTGRES_PASSWORD` is blank. | Run `make env`, or copy `.env.example` to `.env` and set `POSTGRES_PASSWORD` (`openssl rand -hex 24`). |
| `bind: address already in use` on port `8080` | Another process is listening on port `8080`. | Set `LOOKOUT_WEB_PORT` to a free port in `.env` and run `docker compose up -d`. |
| `api` restarts with `password authentication failed for user` | `POSTGRES_PASSWORD` in `.env` was changed after `pgdata` was initialised. | Restore the original password in `.env`, or update the Postgres role password inside `db` (`ALTER USER lookout WITH PASSWORD '...';`). Avoid URL-reserved characters (`@ : / ? # %`) or percent-encode them. |
| `api` exits refusing to start under `LOOKOUT_ENV=production` | `POSTGRES_PASSWORD` is a known placeholder, `LOOKOUT_SECRET_KEY` is empty/placeholder, or `LOOKOUT_AUTH_MODE=none` without `LOOKOUT_ALLOW_INSECURE=true`. | Check `docker compose logs api` for the exact field, generate strong values (`openssl rand -hex 24` and `openssl rand -base64 32`), and restart. |
| `web` exits with `lookout-render: error: ...` | Invalid `LOOKOUT_WEB_*` environment variable value. | Read `docker compose logs web`; the error names the offending variable. |
| UI loads, but shows API unreachable or `502 Bad Gateway` | `api` is still starting, failed migrations, or crashed. | Run `docker compose ps` and `docker compose logs --tail=100 api`. Check `GET /readyz` inside `api` and verify `db` is healthy. |
| Owner account is locked out or password forgotten | Too many failed sign-in attempts (temporary lockout) or lost password. | Wait `LOOKOUT_LOGIN_LOCKOUT_MINUTES` (default 15), or reset immediately from the host: `docker compose exec api /usr/local/bin/lookout reset-password --email owner@example.com` (reads the new password from stdin, clears sessions and lifts the lockout). |
| Sign-in succeeds, then every request immediately signs out | `LOOKOUT_PUBLIC_URL` starts with `https://` (setting `Secure` on session cookies) while accessing the UI over plain `http://`, or UI and API are on different origins. | Serve Lookout behind HTTPS matching `LOOKOUT_PUBLIC_URL`, or set `LOOKOUT_PUBLIC_URL=http://localhost:8080` for local-only HTTP testing. Keep `LOOKOUT_WEB_API_BASE_URL=/api/v1` so cookies are same-origin. |
| Everyone behind a reverse proxy shares one rate limit or sign-in lockout | `LOOKOUT_TRUSTED_PROXIES` does not include the reverse proxy's IP as seen by `web`. | Inspect the `frontend` network gateway (`docker network inspect lookout_frontend`) and add it alongside `172.31.250.10` in `LOOKOUT_TRUSTED_PROXIES`. Ensure the proxy sets `X-Forwarded-For`. |
| Watches fail with `blocked: private address` or SSRF error | The SSRF guard blocks loopback, RFC 1918 private, link-local, unique-local and cloud metadata addresses by design. | Expected for internal targets. If you intentionally monitor internal services, allowlist specific CIDRs or hosts via `LOOKOUT_SSRF_ALLOW` (cloud metadata endpoints remain blocked). See [threat-model.md](threat-model.md). |
| Watches fail with `disallowed by robots.txt` | Target site's `robots.txt` disallows the Lookout user agent and `LOOKOUT_RESPECT_ROBOTS=true`. | Confirm you have permission to monitor the site ([acceptable-use.md](acceptable-use.md)), then enable `ignore_robots` on that specific watch if authorised. |
| Watches never run (queue lag grows) | `worker` container is stopped, OOM-killed or stuck on slow hosts. | Run `docker compose ps worker` and `docker compose logs --tail=100 worker`. Check `lookout_queue_lag_seconds` in [metrics.md](metrics.md) and memory limits (`deploy.resources.limits.memory`). |
| Alert webhooks or emails fail after restore | `LOOKOUT_SECRET_KEY` differs from the key active when the backup was created, or webhook target is blocked by SSRF guard. | Restore the original `LOOKOUT_SECRET_KEY` and restart `api`/`worker` (or re-save the channel credentials in the UI). Check alert delivery errors in the UI and `docker compose logs worker`. |
| Live updates stall behind a reverse proxy | Proxy is buffering Server-Sent Events or closing idle connections early. | Disable response buffering for `/api/` (for Caddy: `flush_interval -1`; for nginx: `proxy_buffering off; proxy_read_timeout 3600s;`). |
| `scripts/restore.sh` fails checksum or `pg_restore --list` | Corrupted, truncated or wrong-format dump file (for example plain SQL instead of custom format). | Re-download the dump and compare with `<file>.sha256`. Plain-SQL dumps must be restored with `psql`, not `pg_restore`. |
| `docker compose up` fails with subnet overlap (`172.31.250.0/24`) | The default `backend` subnet clashes with an existing network on the host. | Set both `LOOKOUT_BACKEND_SUBNET` and `LOOKOUT_WEB_BACKEND_IP` in `.env` (and update `LOOKOUT_TRUSTED_PROXIES` if overridden). |
| `docker compose build` runs out of memory on a small host | Parallel Rust compilation exceeds host RAM. | Run `docker compose build --build-arg CARGO_BUILD_JOBS=1`, or pull published GHCR images instead of building locally. |
