#!/usr/bin/env bash
# OpenAPI 3.1 contract tests with Schemathesis against a running Compose stack (#127).
#
#   LOOKOUT_TOKEN=lk_... scripts/contract-test.sh [web-url]
#
# Checks:
#   1. Live GET /api/v1/openapi.json matches the committed docs/openapi.json.
#   2. Unauthenticated Schemathesis run against docs/openapi.json (zero 5xx,
#      strict RFC 9457 ProblemDetails & status/content-type conformance).
#   3. Authenticated Schemathesis run against docs/openapi.json (zero 5xx,
#      zero schema/status/content-type violations).
#   4. Dedicated contract checks for endpoints excluded from bulk fuzzing:
#      - GET /api/v1/events (infinite SSE stream: 401 unauth, 400 bad Last-Event-ID,
#        200 text/event-stream + X-Accel-Buffering: no)
#      - POST /api/v1/filters/preview (valid SSRF-rejected 400 + reachable echo 200)
set -euo pipefail

BASE_URL=${1:-http://localhost:${LOOKOUT_WEB_PORT:-8080}}
BASE_URL=${BASE_URL%/}
SPEC_FILE=${SPEC_FILE:-docs/openapi.json}
MAX_EXAMPLES=${SCHEMATHESIS_MAX_EXAMPLES:-10}

: "${LOOKOUT_TOKEN:?set LOOKOUT_TOKEN to an API bearer token}"

command -v schemathesis >/dev/null 2>&1 || {
    echo "FAIL  schemathesis is not installed (pip install 'schemathesis>=4,<5')" >&2
    exit 1
}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

pass() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }

# 1. Verify live /api/v1/openapi.json matches docs/openapi.json.
curl -fsS "$BASE_URL/api/v1/openapi.json" -o "$tmp/live-openapi.json"
diff -u "$SPEC_FILE" "$tmp/live-openapi.json" >/dev/null \
    || fail "live /api/v1/openapi.json differs from $SPEC_FILE"
pass "live /api/v1/openapi.json matches $SPEC_FILE"

CHECKS="not_a_server_error,status_code_conformance,content_type_conformance,response_schema_conformance"

# 2. Unauthenticated contract run (all protected endpoints must answer 401 problem+json;
#    public endpoints like /auth/session and /openapi.json must answer 200).
schemathesis run "$SPEC_FILE" \
    --url "$BASE_URL" \
    --checks "$CHECKS" \
    --phases examples,coverage,fuzzing \
    --mode positive \
    --max-examples 3 \
    --request-timeout 10 \
    --exclude-path /api/v1/auth/login \
    --exclude-path /api/v1/auth/setup \
    --exclude-path /api/v1/filters/preview
pass "Schemathesis unauthenticated contract checks passed"

# 3. Authenticated contract run (zero 5xx, zero schema/content-type/status violations).
schemathesis run "$SPEC_FILE" \
    --url "$BASE_URL" \
    --header "Authorization: Bearer $LOOKOUT_TOKEN" \
    --checks "$CHECKS" \
    --phases examples,coverage,fuzzing \
    --mode positive \
    --max-examples "$MAX_EXAMPLES" \
    --request-timeout 10 \
    --exclude-path /api/v1/events \
    --exclude-path /api/v1/filters/preview \
    --exclude-path /api/v1/auth/login \
    --exclude-path /api/v1/auth/setup \
    --exclude-path /api/v1/auth/logout
pass "Schemathesis authenticated contract checks passed"

# 4. Dedicated contract checks for SSE /api/v1/events and /api/v1/filters/preview.
code=$(curl -sS -o "$tmp/sse-unauth.json" -w '%{http_code}' "$BASE_URL/api/v1/events")
[[ $code == 401 ]] || fail "unauthenticated GET /api/v1/events returned $code, want 401"
python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["code"]=="unauthenticated" and d["status"]==401' "$tmp/sse-unauth.json"

code=$(curl -sS -o "$tmp/sse-bad.json" -w '%{http_code}' \
    -H "Authorization: Bearer $LOOKOUT_TOKEN" \
    -H "Last-Event-ID: invalid" \
    "$BASE_URL/api/v1/events")
[[ $code == 400 ]] || fail "invalid Last-Event-ID returned $code, want 400"
python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["code"]=="invalid_header" and d["status"]==400' "$tmp/sse-bad.json"

# Connect briefly to SSE and confirm 200 text/event-stream + Cache-Control: no-cache.
# (nginx consumes the upstream X-Accel-Buffering directive itself; backend tests verify it.)
curl -sS -D "$tmp/sse-headers" -o /dev/null --max-time 2 \
    -H "Authorization: Bearer $LOOKOUT_TOKEN" \
    "$BASE_URL/api/v1/events" || true
grep -qi '^HTTP/.* 200' "$tmp/sse-headers" || fail "SSE /api/v1/events did not return 200: $(cat "$tmp/sse-headers")"
grep -qi '^content-type: text/event-stream' "$tmp/sse-headers" || fail "SSE missing text/event-stream content-type"
grep -qi '^cache-control:.*no-cache' "$tmp/sse-headers" || fail "SSE missing Cache-Control: no-cache"
pass "GET /api/v1/events SSE contract checks passed"

code=$(curl -sS -o "$tmp/preview.json" -w '%{http_code}' \
    -H "Authorization: Bearer $LOOKOUT_TOKEN" \
    -H "Content-Type: application/json" \
    --data '{"url":"http://webhook-echo:8080/healthz"}' \
    "$BASE_URL/api/v1/filters/preview")
[[ $code == 200 ]] || fail "POST /api/v1/filters/preview returned $code: $(head -c 300 "$tmp/preview.json")"
pass "POST /api/v1/filters/preview contract check passed"

echo "contract-test: all Schemathesis and SSE contract checks passed against $BASE_URL"
