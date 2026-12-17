#!/usr/bin/env bash
# End-to-end integration test for `lookoutctl` against the Compose test stack (#126).
#
#   LOOKOUT_TOKEN=lk_... scripts/e2e-cli.sh [web-url] [echo-url]
#
# Runs `lookoutctl` via LOOKOUTCTL_BIN (a local binary) or LOOKOUTCTL_IMAGE
# (the built lookout-cli container image, e.g. ghcr.io/jusso-dev/lookout-cli:ci-...).
# Exercises: watch add (with Idempotency-Key), watch list (table + json),
# watch check, change list, change show, events (SSE Last-Event-ID resume),
# export, import (--dry-run + real), and watch remove.
set -euo pipefail

BASE_URL=${1:-http://localhost:${LOOKOUT_WEB_PORT:-8080}}
ECHO_URL=${2:-http://127.0.0.1:8090}
BASE_URL=${BASE_URL%/}
ECHO_URL=${ECHO_URL%/}

: "${LOOKOUT_TOKEN:?set LOOKOUT_TOKEN to an editor/owner API token}"

tmp=$(mktemp -d)
chmod 755 "$tmp"
watch_id=
watch_id_imported=
cleanup() {
    if [[ -n $watch_id ]]; then
        run_cli watch remove "$watch_id" >/dev/null 2>&1 || true
    fi
    if [[ -n $watch_id_imported ]]; then
        run_cli watch remove "$watch_id_imported" >/dev/null 2>&1 || true
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT

pass() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }

run_cli() {
    if [[ -n ${LOOKOUTCTL_IMAGE:-} ]]; then
        docker run --rm --network host \
            -e "LOOKOUT_URL=$BASE_URL" \
            -e "LOOKOUT_TOKEN=$LOOKOUT_TOKEN" \
            -v "$tmp:/work" \
            -w /work \
            "$LOOKOUTCTL_IMAGE" "$@"
    else
        local bin=${LOOKOUTCTL_BIN:-lookoutctl}
        LOOKOUT_URL="$BASE_URL" LOOKOUT_TOKEN="$LOOKOUT_TOKEN" "$bin" "$@"
    fi
}

json_field() {
    python3 -I -c 'import json,sys; d=json.loads(sys.stdin.read()); print(eval(sys.argv[1]))' "$1"
}

# 1. Seed a test page on webhook-echo.
page_name="cli-e2e-$(date +%s)-$$"
curl -fsS -X PUT -H 'Content-Type: text/html' \
    --data '<html><body><h1>CLI E2E v1</h1><p>Initial baseline content.</p></body></html>' \
    "$ECHO_URL/page/$page_name" >/dev/null
pass "seeded test page /page/$page_name"

# 2. watch add (with Idempotency-Key) and replay check.
idem_key="cli-e2e-add-$$"
add_out=$(run_cli --output json watch add "http://webhook-echo:8080/page/$page_name" \
    --name "CLI E2E Watch" --interval 3600 --idempotency-key "$idem_key")
watch_id=$(printf '%s' "$add_out" | json_field 'd["id"]')
[[ -n $watch_id ]] || fail "watch add returned no id: $add_out"

replay_out=$(run_cli --output json watch add "http://webhook-echo:8080/page/$page_name" \
    --name "CLI E2E Watch" --interval 3600 --idempotency-key "$idem_key")
replay_id=$(printf '%s' "$replay_out" | json_field 'd["id"]')
[[ $replay_id == "$watch_id" ]] || fail "idempotent replay returned different id ($replay_id vs $watch_id)"
pass "lookoutctl watch add + idempotency replay ($watch_id)"

# 3. watch list (table and json).
table_out=$(run_cli watch list --query "CLI E2E Watch")
[[ $table_out == *"CLI E2E Watch"* && $table_out == *"ID"* ]] || fail "table output missing watch: $table_out"
list_json=$(run_cli --output json watch list --query "CLI E2E Watch")
[[ $(printf '%s' "$list_json" | json_field 'len(d["items"])') -ge 1 ]] || fail "json watch list empty"
pass "lookoutctl watch list (table + json)"

# 4. Trigger initial baseline check and wait for last_checked_at.
run_cli watch check "$watch_id" >/dev/null
deadline=$((SECONDS + 30))
while true; do
    wjson=$(run_cli --output json watch get "$watch_id")
    checked=$(printf '%s' "$wjson" | json_field 'd.get("last_checked_at") or ""')
    if [[ -n $checked ]]; then
        break
    fi
    (( SECONDS < deadline )) || fail "baseline check did not finish in 30s"
    sleep 1
done
pass "baseline check completed"

# 5. Mutate page and trigger second check to produce a change.
curl -fsS -X PUT -H 'Content-Type: text/html' \
    --data '<html><body><h1>CLI E2E v2</h1><p>Updated content detected by lookoutctl.</p></body></html>' \
    "$ECHO_URL/page/$page_name" >/dev/null
run_cli watch check "$watch_id" >/dev/null

change_id=
deadline=$((SECONDS + 30))
while true; do
    cjson=$(run_cli --output json change list --watch "$watch_id")
    count=$(printf '%s' "$cjson" | json_field 'len(d["items"])')
    if [[ $count -ge 1 ]]; then
        change_id=$(printf '%s' "$cjson" | json_field 'd["items"][0]["id"]')
        break
    fi
    (( SECONDS < deadline )) || fail "change was not detected within 30s"
    sleep 1
done
pass "lookoutctl watch check + change list ($change_id)"

# 6. change show (table + json).
show_table=$(run_cli change show "$change_id")
[[ $show_table == *"CLI E2E v2"* ]] || fail "change show diff missing updated text: $show_table"
show_json=$(run_cli --output json change show "$change_id")
[[ $(printf '%s' "$show_json" | json_field 'd["id"]') == "$change_id" ]] || fail "change show json mismatch"
pass "lookoutctl change show (table + json)"

# 7. SSE events stream resume with --last-event-id 0 --max-events 1.
ev_out=$(run_cli --output json events --watch "$watch_id" --last-event-id 0 --max-events 1)
[[ $(printf '%s' "$ev_out" | json_field 'd["change"]["id"]') == "$change_id" ]] \
    || fail "SSE event stream did not deliver change $change_id: $ev_out"
pass "lookoutctl events (SSE Last-Event-ID resume)"

# 8. export, delete watch, dry-run import, real import, then clean up.
run_cli export --include watches > "$tmp/export.json"
chmod 644 "$tmp/export.json"
grep -q "CLI E2E Watch" "$tmp/export.json" || fail "export missing CLI E2E Watch"
pass "lookoutctl export"

run_cli watch remove "$watch_id" >/dev/null
watch_id=

import_path="$tmp/export.json"
if [[ -n ${LOOKOUTCTL_IMAGE:-} ]]; then
    import_path="/work/export.json"
fi
dry_out=$(run_cli --output json import "$import_path" --dry-run)
[[ $(printf '%s' "$dry_out" | json_field 'd["dry_run"]') == True ]] || fail "dry-run flag not honoured: $dry_out"
pass "lookoutctl import --dry-run"

imp_out=$(run_cli --output json import "$import_path" --conflict skip)
[[ $(printf '%s' "$imp_out" | json_field 'd["summary"]["created"]') -ge 1 ]] || fail "import did not recreate watch: $imp_out"
# Clean up the re-imported watch.
relist=$(run_cli --output json watch list --query "CLI E2E Watch")
watch_id_imported=$(printf '%s' "$relist" | json_field 'd["items"][0]["id"] if d["items"] else ""')
if [[ -n $watch_id_imported ]]; then
    run_cli watch remove "$watch_id_imported" >/dev/null
    watch_id_imported=
fi
pass "lookoutctl import + watch remove"

echo "e2e-cli: all lookoutctl checks passed against $BASE_URL"
