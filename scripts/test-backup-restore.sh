#!/usr/bin/env bash
# End-to-end backup and restore verification against a running Lookout Compose
# stack (#94).
#
#   LOOKOUT_TOKEN=lk_... scripts/test-backup-restore.sh [base-url]
#
# Verifies two end-to-end flows:
#   1. Full backup -> destructive wipe -> restore on the live stack, confirming
#      fixture watch data survives intact and post-backup mutations disappear.
#   2. Upgrade-restore on an isolated fixture database: applies an older subset
#      of migrations, seeds fixture rows, backs up, wipes, restores with
#      scripts/restore.sh, then runs `lookout migrate` to apply the newer
#      migrations and verifies all migrations and fixture rows are intact.
#
# Intended for CI and disposable test stacks (NEVER run against production).
set -euo pipefail

BASE_URL=${1:-${LOOKOUT_URL:-http://localhost:${LOOKOUT_WEB_PORT:-8080}}}
BASE_URL=${BASE_URL%/}
COMPOSE_FILES=(-f docker-compose.yml -f docker-compose.test.yml)

[[ -n ${LOOKOUT_TOKEN:-} ]] || { echo "error: LOOKOUT_TOKEN must be set" >&2; exit 1; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

pass() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }

req() {
    local method=$1 path=$2 data=${3:-}
    local args=(-sS -o "$tmp/body" -w '%{http_code}' -X "$method" --max-time 15
        -H "Authorization: Bearer $LOOKOUT_TOKEN")
    if [[ -n $data ]]; then
        args+=(-H 'Content-Type: application/json' --data "$data")
    fi
    curl "${args[@]}" "$BASE_URL$path" || echo 000
}

json() {
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$tmp/body" "$1"
}

# --- 1. Full backup -> wipe -> restore on the live stack ----------------------
fixture_name="backup-fixture-$(date +%s)-$$"
code=$(req POST /api/v1/watches "{\"name\":\"$fixture_name\",\"url\":\"https://example.com/backup-fixture\",\"interval_secs\":3600,\"enabled\":false}")
[[ $code == 201 || $code == 200 ]] || fail "create fixture watch returned $code: $(head -c 300 "$tmp/body")"
fixture_id=$(json 'd["id"]')
pass "created fixture watch $fixture_id"

dump_file="$tmp/lookout-fixture.dump"
scripts/backup.sh "${COMPOSE_FILES[@]}" --output "$dump_file"
[[ -s $dump_file ]] || fail "backup file missing or empty"
[[ -f "${dump_file}.sha256" ]] || fail "checksum file missing"
pass "scripts/backup.sh created and verified $dump_file"

# Create a decoy watch after the backup; it must disappear after restore.
code=$(req POST /api/v1/watches '{"name":"post-backup-decoy","url":"https://example.com/decoy","interval_secs":3600,"enabled":false}')
[[ $code == 201 || $code == 200 ]] || fail "create decoy watch returned $code"
decoy_id=$(json 'd["id"]')
pass "created post-backup decoy watch $decoy_id"

# Simulate total database loss by dropping the public schema before restore.
docker compose "${COMPOSE_FILES[@]}" stop api worker >/dev/null
docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
    'psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -v ON_ERROR_STOP=1 -c "DROP SCHEMA public CASCADE; CREATE SCHEMA public;"' >/dev/null
pass "simulated database wipe"

# Restore with scripts/restore.sh (verifies checksum, archive, restores, restarts stack).
scripts/restore.sh "${COMPOSE_FILES[@]}" --yes "$dump_file"
pass "scripts/restore.sh restored stack and waited for health"

# Verify fixture watch survived and decoy watch is gone.
code=$(req GET "/api/v1/watches/$fixture_id")
[[ $code == 200 && $(json 'd["name"]') == "$fixture_name" ]] \
    || fail "fixture watch missing after restore (HTTP $code)"
pass "fixture watch $fixture_id intact after restore"

code=$(req GET "/api/v1/watches/$decoy_id")
[[ $code == 404 ]] || fail "decoy watch $decoy_id still present after restore (HTTP $code)"
pass "post-backup decoy watch gone after restore"

# Clean up the fixture watch so subsequent tests see a tidy stack.
code=$(req DELETE "/api/v1/watches/$fixture_id")
[[ $code == 204 || $code == 200 ]] || fail "delete fixture watch returned $code"

# --- 2. Restoring an older schema backup into the current version -------------
upgrade_db="lookout_upgrade_restore_test"
cleanup_upgrade_db() {
    docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
        "psql -U \"\$POSTGRES_USER\" -d postgres -v ON_ERROR_STOP=1 -c \"DROP DATABASE IF EXISTS ${upgrade_db} WITH (FORCE);\"" \
        >/dev/null 2>&1 || true
}
trap 'cleanup_upgrade_db; rm -rf "$tmp"' EXIT

cleanup_upgrade_db
docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
    "psql -U \"\$POSTGRES_USER\" -d postgres -v ON_ERROR_STOP=1 -c \"CREATE DATABASE ${upgrade_db};\"" >/dev/null

# Apply all migrations except the newest one to simulate a backup taken on an older release.
mapfile -t all_migrations < <(find backend/migrations -maxdepth 1 -name '*.sql' | sort)
total_migrations=${#all_migrations[@]}
(( total_migrations >= 2 )) || fail "expected at least 2 migrations under backend/migrations/"
older_count=$((total_migrations - 1))

docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c "
    psql -U \"\$POSTGRES_USER\" -d \"$upgrade_db\" -v ON_ERROR_STOP=1 <<'SQL'
CREATE TABLE _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMPTZ NOT NULL DEFAULT now(),
    success BOOLEAN NOT NULL,
    checksum BYTEA NOT NULL,
    execution_time BIGINT NOT NULL
);
SQL
" >/dev/null

for ((i = 0; i < older_count; i++)); do
    mig_file=${all_migrations[$i]}
    mig_base=$(basename "$mig_file" .sql)
    mig_ver=$((10#${mig_base%%_*}))
    mig_desc=${mig_base#*_}
    mig_desc=${mig_desc//_/ }
    # Compute sha384 checksum matching sqlx::migrate!() so sqlx treats these as already applied.
    mig_sha384=$(python3 -c 'import hashlib,sys; print(hashlib.sha384(open(sys.argv[1],"rb").read()).hexdigest())' "$mig_file")
    docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
        "psql -U \"\$POSTGRES_USER\" -d \"$upgrade_db\" -v ON_ERROR_STOP=1" < "$mig_file" >/dev/null
    docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
        "psql -U \"\$POSTGRES_USER\" -d \"$upgrade_db\" -v ON_ERROR_STOP=1 -c \"INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES (${mig_ver}, '${mig_desc}', true, decode('${mig_sha384}', 'hex'), 1);\"" \
        >/dev/null
done

# Seed a fixture watch on the older schema.
docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
    "psql -U \"\$POSTGRES_USER\" -d \"$upgrade_db\" -v ON_ERROR_STOP=1 -c \"INSERT INTO watches (id, name, url, interval_secs, enabled, workspace_id) SELECT '11111111-1111-4111-8111-111111111111', 'upgrade-fixture', 'https://example.com/upgrade', 3600, false, id FROM workspaces LIMIT 1;\"" \
    >/dev/null
pass "seeded older-schema fixture database (${older_count}/${total_migrations} migrations)"

upgrade_dump="$tmp/older-schema.dump"
scripts/backup.sh "${COMPOSE_FILES[@]}" --database "$upgrade_db" --output "$upgrade_dump"
pass "backed up older-schema fixture database"

# Restore into the isolated fixture DB without stopping the live stack.
scripts/restore.sh "${COMPOSE_FILES[@]}" --database "$upgrade_db" --no-stop --no-restart --yes "$upgrade_dump"
pass "restored older-schema backup into isolated database"

# Run the current Lookout binary's `migrate` subcommand against the restored older DB.
db_url=$(docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
    'printf "postgres://%s:%s@db:5432/%s" "$POSTGRES_USER" "$POSTGRES_PASSWORD" "'"$upgrade_db"'"')
docker compose "${COMPOSE_FILES[@]}" run --rm --no-deps -e "DATABASE_URL=$db_url" api migrate
pass "lookout migrate upgraded restored older-schema database to latest schema"

applied_count=$(docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
    "psql -U \"\$POSTGRES_USER\" -d \"$upgrade_db\" -tAc \"SELECT count(*) FROM _sqlx_migrations WHERE success = true;\"")
[[ $applied_count == "$total_migrations" ]] \
    || fail "expected $total_migrations applied migrations after upgrade, got $applied_count"

watch_count=$(docker compose "${COMPOSE_FILES[@]}" exec -T db sh -eu -c \
    "psql -U \"\$POSTGRES_USER\" -d \"$upgrade_db\" -tAc \"SELECT count(*) FROM watches WHERE name = 'upgrade-fixture';\"")
[[ $watch_count == 1 ]] \
    || fail "expected upgrade-fixture watch to survive upgrade-restore, got $watch_count"
pass "verified ${applied_count}/${total_migrations} migrations applied and fixture data intact"

echo "backup-restore: all checks passed"
