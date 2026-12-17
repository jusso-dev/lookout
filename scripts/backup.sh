#!/usr/bin/env bash
# Back up Lookout's PostgreSQL database using pg_dump custom format (#94).
#
#   scripts/backup.sh [options] [output-file]
#
# By default, runs pg_dump inside the Docker Compose `db` service and writes a
# compressed custom-format archive to ./backups/lookout-YYYYMMDD-HHMMSS.dump
# (mode 600), along with a .sha256 checksum, and verifies the archive with
# `pg_restore --list`.
#
# Use `--direct` (with DATABASE_URL set) to back up an external Postgres server
# with a local `pg_dump` binary instead of Docker Compose.
#
# Note: this backs up the database only. Also back up LOOKOUT_SECRET_KEY (which
# encrypts alert channel secrets) and your reverse proxy certificate volumes
# separately. See docs/operations.md#backups.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: scripts/backup.sh [options] [output-file]

Options:
  -o, --output <path>        Destination file, or "-" for stdout
                             (default: ./backups/lookout-YYYYMMDD-HHMMSS.dump)
  -f, --compose-file <file>  Compose file (repeatable; passed to docker compose)
  --project-name <name>      Compose project name (default: COMPOSE_PROJECT_NAME)
  --service <name>           Compose Postgres service name (default: db)
  --database <name>          Database name override (default: POSTGRES_DB in container)
  --direct                   Use local pg_dump against DATABASE_URL instead of Compose
  --keep <N>                 After writing a file, delete older lookout-*.dump files
                             in the same directory, keeping the newest N
  --no-verify                Skip `pg_restore --list` verification
  --no-checksum              Skip writing <output>.sha256
  -h, --help                 Show this help
EOF
}

OUTPUT=""
COMPOSE_FILES=()
PROJECT_NAME="${COMPOSE_PROJECT_NAME:-}"
SERVICE="db"
DATABASE=""
DIRECT=0
KEEP=""
VERIFY=1
CHECKSUM=1

while [[ $# -gt 0 ]]; do
    case "$1" in
        -o|--output)
            [[ $# -ge 2 ]] || { echo "error: $1 requires an argument" >&2; exit 2; }
            OUTPUT=$2
            shift 2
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
        --keep)
            [[ $# -ge 2 ]] || { echo "error: $1 requires an argument" >&2; exit 2; }
            KEEP=$2
            if ! [[ $KEEP =~ ^[1-9][0-9]*$ ]]; then
                echo "error: --keep must be a positive integer" >&2
                exit 2
            fi
            shift 2
            ;;
        --no-verify)
            VERIFY=0
            shift
            ;;
        --no-checksum)
            CHECKSUM=0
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
            if [[ -n $OUTPUT ]]; then
                echo "error: unexpected argument: $1" >&2
                exit 2
            fi
            OUTPUT=$1
            shift
            ;;
    esac
done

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

sha256_write() {
    local file=$1
    local dir base
    dir=$(dirname "$file")
    base=$(basename "$file")
    if command -v sha256sum >/dev/null 2>&1; then
        (cd "$dir" && sha256sum -- "$base") > "${file}.sha256"
    else
        (cd "$dir" && shasum -a 256 -- "$base") > "${file}.sha256"
    fi
    chmod 600 "${file}.sha256"
}

run_dump() {
    if [[ $DIRECT -eq 1 ]]; then
        [[ -n ${DATABASE_URL:-} ]] || { echo "error: DATABASE_URL must be set when using --direct" >&2; exit 1; }
        command -v pg_dump >/dev/null 2>&1 || { echo "error: pg_dump not found in PATH" >&2; exit 1; }
        pg_dump --format=custom --no-owner --no-acl --dbname="$DATABASE_URL"
    else
        # shellcheck disable=SC2016 # variables expand inside the db container
        compose_cmd exec -T -e "BACKUP_DB_OVERRIDE=${DATABASE}" "$SERVICE" \
            sh -eu -c 'db_name="${BACKUP_DB_OVERRIDE:-$POSTGRES_DB}"; exec pg_dump -U "$POSTGRES_USER" -d "$db_name" --format=custom --no-owner --no-acl'
    fi
}

verify_dump() {
    local file=$1
    if [[ $DIRECT -eq 1 ]]; then
        command -v pg_restore >/dev/null 2>&1 || { echo "error: pg_restore not found in PATH" >&2; exit 1; }
        pg_restore --list "$file" >/dev/null
    else
        compose_cmd exec -T "$SERVICE" pg_restore --list < "$file" >/dev/null
    fi
}

if [[ $OUTPUT == "-" ]]; then
    run_dump
    exit 0
fi

if [[ -z $OUTPUT ]]; then
    OUTPUT="./backups/lookout-$(date -u +%Y%m%d-%H%M%SZ).dump"
fi

out_dir=$(dirname "$OUTPUT")
mkdir -p "$out_dir"

tmp_file=$(mktemp "${OUTPUT}.tmp.XXXXXX")
cleanup() {
    rm -f "$tmp_file"
}
trap cleanup EXIT

chmod 600 "$tmp_file"
run_dump > "$tmp_file"

if [[ ! -s $tmp_file ]]; then
    echo "error: backup archive is empty" >&2
    exit 1
fi

if [[ $VERIFY -eq 1 ]]; then
    verify_dump "$tmp_file"
fi

mv "$tmp_file" "$OUTPUT"
chmod 600 "$OUTPUT"

if [[ $CHECKSUM -eq 1 ]]; then
    sha256_write "$OUTPUT"
fi

if [[ -n $KEEP ]]; then
    # Keep the newest $KEEP lookout-*.dump files in $out_dir (UTC timestamps sort chronologically).
    mapfile -t old_files < <(
        find "$out_dir" -maxdepth 1 -type f -name 'lookout-*.dump' \
            | sort -r \
            | tail -n "+$((KEEP + 1))"
    )
    for old in "${old_files[@]}"; do
        [[ -n $old && -f $old ]] || continue
        rm -f "$old" "${old}.sha256"
    done
fi

size=$(wc -c < "$OUTPUT" | tr -d ' ')
echo "backup: wrote $OUTPUT (${size} bytes, mode 600)"
if [[ $CHECKSUM -eq 1 ]]; then
    echo "backup: wrote ${OUTPUT}.sha256"
fi
echo "backup: reminder — also back up LOOKOUT_SECRET_KEY (and any TLS proxy certificate volumes) separately."
