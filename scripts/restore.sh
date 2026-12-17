#!/usr/bin/env bash
# Restore Lookout's PostgreSQL database from a pg_dump custom-format archive (#94).
#
#   scripts/restore.sh [options] <backup-file>
#
# Safety checks run before touching the database:
#   1. Verifies <backup-file> exists, is non-empty, matches <backup-file>.sha256
#      (when present), and parses cleanly with `pg_restore --list`.
#   2. Prompts for confirmation unless `--yes` is passed.
#   3. In Compose mode, stops `api` and `worker` so nothing writes during restore,
#      resets the `public` schema cleanly, runs `pg_restore --single-transaction`,
#      then starts `api` first (which applies any pending forward migrations when
#      restoring an older backup into a newer Lookout version) followed by the
#      rest of the stack.
#
# See docs/operations.md#restore for restoring into a newer version or onto a
# fresh host (including LOOKOUT_SECRET_KEY).
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: scripts/restore.sh [options] <backup-file>

Options:
  -y, --yes                  Do not prompt for confirmation
  -f, --compose-file <file>  Compose file (repeatable; passed to docker compose)
  --project-name <name>      Compose project name (default: COMPOSE_PROJECT_NAME)
  --service <name>           Compose Postgres service name (default: db)
  --database <name>          Database name override (default: POSTGRES_DB in container)
  --direct                   Use local psql/pg_restore against DATABASE_URL instead of Compose
  --no-stop                  Do not stop api and worker before restoring (Compose mode)
  --no-restart               Do not start api/worker/web after restoring (Compose mode)
  --no-checksum              Skip verifying <backup-file>.sha256 even if it exists
  -h, --help                 Show this help
EOF
}

DUMP_FILE=""
YES=0
COMPOSE_FILES=()
PROJECT_NAME="${COMPOSE_PROJECT_NAME:-}"
SERVICE="db"
DATABASE=""
DIRECT=0
STOP_SERVICES=1
RESTART_SERVICES=1
VERIFY_CHECKSUM=1

while [[ $# -gt 0 ]]; do
    case "$1" in
        -y|--yes)
            YES=1
            shift
            ;;
        -f|--compose-file)
            [[ $# -ge 2 ]] || { echo "error: $1 requires an argument" >&2; exit 2; }
            COMPOSE_FILES+=(-f "$2")
            shift 2
            ;;
        --project-name)
            [[ $# -ge 2 ]] || { echo "error: $1 requires an argument" >&2; exit 2; }
            PROJECT_NAME=$2
            shift 2
            ;;
        --service)
            [[ $# -ge 2 ]] || { echo "error: $1 requires an argument" >&2; exit 2; }
            SERVICE=$2
            shift 2
            ;;
        --database)
            [[ $# -ge 2 ]] || { echo "error: $1 requires an argument" >&2; exit 2; }
            DATABASE=$2
            shift 2
            ;;
        --direct)
            DIRECT=1
            shift
            ;;
        --no-stop)
            STOP_SERVICES=0
            shift
            ;;
        --no-restart)
            RESTART_SERVICES=0
            shift
            ;;
        --no-checksum)
            VERIFY_CHECKSUM=0
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            echo "error: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            if [[ -n $DUMP_FILE ]]; then
                echo "error: unexpected argument: $1" >&2
                exit 2
            fi
            DUMP_FILE=$1
            shift
            ;;
    esac
done

if [[ -z $DUMP_FILE ]]; then
    echo "error: backup file path is required" >&2
    usage >&2
    exit 2
fi

if [[ ! -f $DUMP_FILE || ! -s $DUMP_FILE ]]; then
    echo "error: backup file does not exist or is empty: $DUMP_FILE" >&2
    exit 1
fi

compose_cmd() {
    local args=(docker compose)
    if [[ -n $PROJECT_NAME ]]; then
        args+=(-p "$PROJECT_NAME")
    fi
    if [[ ${#COMPOSE_FILES[@]} -gt 0 ]]; then
        args+=("${COMPOSE_FILES[@]}")
    fi
    "${args[@]}" "$@"
}

verify_checksum() {
    local file=$1
    local sum_file="${file}.sha256"
    if [[ $VERIFY_CHECKSUM -eq 1 && -f $sum_file ]]; then
        local dir
        dir=$(dirname "$file")
        if command -v sha256sum >/dev/null 2>&1; then
            (cd "$dir" && sha256sum --check --strict "$(basename "$sum_file")")
        else
            (cd "$dir" && shasum -a 256 -c "$(basename "$sum_file")")
        fi
        echo "restore: checksum verified (${sum_file})"
    fi
}

verify_checksum "$DUMP_FILE"

if [[ $DIRECT -eq 1 ]]; then
    [[ -n ${DATABASE_URL:-} ]] || { echo "error: DATABASE_URL must be set when using --direct" >&2; exit 1; }
    command -v pg_restore >/dev/null 2>&1 || { echo "error: pg_restore not found in PATH" >&2; exit 1; }
    command -v psql >/dev/null 2>&1 || { echo "error: psql not found in PATH" >&2; exit 1; }
    pg_restore --list "$DUMP_FILE" >/dev/null
else
    # Ensure db is running before validating with its matching pg_restore binary.
    compose_cmd up -d --wait "$SERVICE"
    compose_cmd exec -T "$SERVICE" pg_restore --list < "$DUMP_FILE" >/dev/null
fi
echo "restore: archive validated with pg_restore --list"

if [[ $YES -ne 1 ]]; then
    printf 'This will REPLACE the Lookout database with %s. Type "yes" to continue: ' "$DUMP_FILE"
    read -r answer
    if [[ $answer != yes ]]; then
        echo "restore: aborted"
        exit 1
    fi
fi

if [[ $DIRECT -eq 1 ]]; then
    psql "$DATABASE_URL" -v ON_ERROR_STOP=1 <<'SQL'
SELECT pg_terminate_backend(pid)
FROM pg_stat_activity
WHERE datname = current_database()
  AND pid <> pg_backend_pid();
DROP SCHEMA IF EXISTS public CASCADE;
CREATE SCHEMA public;
GRANT ALL ON SCHEMA public TO CURRENT_USER;
SQL
    pg_restore --no-owner --no-acl --single-transaction --exit-on-error --dbname="$DATABASE_URL" "$DUMP_FILE"
    echo "restore: database restored via DATABASE_URL"
    echo "restore: start lookout (or run 'lookout migrate') to apply any newer migrations."
    exit 0
fi

if [[ $STOP_SERVICES -eq 1 ]]; then
    echo "restore: stopping api and worker..."
    compose_cmd stop api worker >/dev/null 2>&1 || true
fi

echo "restore: resetting public schema and restoring archive..."
# shellcheck disable=SC2016 # variables expand inside the db container
compose_cmd exec -T -e "RESTORE_DB_OVERRIDE=${DATABASE}" "$SERVICE" \
    sh -eu -c '
        db_name="${RESTORE_DB_OVERRIDE:-$POSTGRES_DB}"
        psql -U "$POSTGRES_USER" -d "$db_name" -v ON_ERROR_STOP=1 <<SQL
SELECT pg_terminate_backend(pid)
FROM pg_stat_activity
WHERE datname = current_database()
  AND pid <> pg_backend_pid();
DROP SCHEMA IF EXISTS public CASCADE;
CREATE SCHEMA public;
GRANT ALL ON SCHEMA public TO CURRENT_USER;
SQL
    '

# shellcheck disable=SC2016 # variables expand inside the db container
compose_cmd exec -T -e "RESTORE_DB_OVERRIDE=${DATABASE}" "$SERVICE" \
    sh -eu -c '
        db_name="${RESTORE_DB_OVERRIDE:-$POSTGRES_DB}"
        exec pg_restore -U "$POSTGRES_USER" -d "$db_name" --no-owner --no-acl --single-transaction --exit-on-error
    ' < "$DUMP_FILE"

echo "restore: database restored successfully"

if [[ $RESTART_SERVICES -eq 1 ]]; then
    echo "restore: starting api (applies any pending forward migrations)..."
    compose_cmd up -d --no-build --wait --wait-timeout 180 api
    echo "restore: starting worker and web..."
    compose_cmd up -d --no-build --wait --wait-timeout 180
    echo "restore: stack is healthy"
fi
