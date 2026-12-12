#!/usr/bin/env bash
# Smoke test a running Lookout stack through the web container.
#
#   scripts/smoke.sh [base-url]        default: http://localhost:${LOOKOUT_WEB_PORT:-8080}
#
# Checks: UI shell and SPA fallback, security headers, runtime config,
# api health through the proxy, and a watch create / read / delete round trip.
# Exits non-zero on the first failure. Needs curl and python3 (for JSON).
#
# Sign-in: with LOOKOUT_TOKEN=lk_... (Account > API tokens, editor or owner)
# the API calls use that token. SMOKE_SETUP=1 is for disposable stacks only
# (CI, `make e2e`): the script then completes first-run setup itself with a
# random throwaway owner, which you cannot sign in as afterwards. With
# SMOKE_TOKEN_FILE=<path> it also writes an API token there (mode 600) for
# later steps such as scripts/e2e-alerting.sh.
# Used by `make smoke` and .github/workflows/compose-smoke.yml.
set -euo pipefail

BASE_URL=${1:-${LOOKOUT_URL:-http://localhost:${LOOKOUT_WEB_PORT:-8080}}}
BASE_URL=${BASE_URL%/}
TIMEOUT=${SMOKE_TIMEOUT_SECS:-120}
# A public URL that the SSRF guard will accept. The watch is created disabled
# so the worker never fetches it during the smoke run.
WATCH_URL=${SMOKE_WATCH_URL:-https://example.com/}

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
: > "$tmp/cookies"
csrf=

pass() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }

# curl wrapper: writes body to $tmp/body, headers to $tmp/headers, prints status.
req() {
    local method=$1 path=$2 data=${3:-}
    local args=(-sS -o "$tmp/body" -D "$tmp/headers" -w '%{http_code}' -X "$method" --max-time 15
        -b "$tmp/cookies" -c "$tmp/cookies")
    if [[ -n $data ]]; then
        args+=(-H 'Content-Type: application/json' --data "$data")
    fi
    if [[ -n ${LOOKOUT_TOKEN:-} ]]; then
        args+=(-H "Authorization: Bearer $LOOKOUT_TOKEN")
    elif [[ -n ${csrf:-} ]]; then
        args+=(-H "X-CSRF-Token: $csrf")
    fi
    curl "${args[@]}" "$BASE_URL$path" || echo 000
}

header() { # header <name> -> value (case-insensitive, last occurrence)
    awk -v n="$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')" -F': ' '
        { k=tolower($1); sub(/\r$/, "", $0) }
        k==n { v=substr($0, length($1) + 3) }
        END { print v }' "$tmp/headers"
}

json() { # json <python expression on d> : reads $tmp/body
    python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$tmp/body" "$1"
}

# --- wait for the api behind the proxy -----------------------------------------
deadline=$((SECONDS + TIMEOUT))
until [[ $(req GET /healthz) == 200 ]]; do
    if (( SECONDS >= deadline )); then
        fail "GET /healthz did not return 200 within ${TIMEOUT}s (last body: $(head -c 300 "$tmp/body" 2>/dev/null))"
    fi
    sleep 2
done
[[ $(json 'd["status"]') == ok ]] || fail "/healthz status is not ok"
pass "GET /healthz via web proxy (version $(json 'd.get("version")'))"

# --- UI shell ------------------------------------------------------------------
code=$(req GET /)
[[ $code == 200 ]] || fail "GET / returned $code"
grep -q '<div id="root"' "$tmp/body" || fail "GET / did not return the SPA shell"
pass "GET / serves the UI"

code=$(req GET /watches/does-not-exist)
if [[ $code != 200 ]] || ! grep -q '<div id="root"' "$tmp/body"; then
    fail "SPA fallback for deep links returned $code"
fi
pass "SPA fallback for deep links"

# --- security headers (#88) ------------------------------------------------------
req GET / >/dev/null
csp=$(header content-security-policy)
[[ $csp == *"default-src 'self'"* ]] || fail "missing or weak Content-Security-Policy: '$csp'"
[[ $csp == *"frame-ancestors 'none'"* ]] || fail "CSP lacks frame-ancestors 'none'"
[[ $csp != *"unsafe-inline"* && $csp != *"unsafe-eval"* ]] || fail "CSP allows unsafe-inline/unsafe-eval"
[[ $(header x-content-type-options) == nosniff ]] || fail "missing X-Content-Type-Options: nosniff"
[[ -n $(header referrer-policy) ]] || fail "missing Referrer-Policy"
[[ $(header server) != *"/"* ]] || fail "Server header leaks a version: $(header server)"
pass "security headers present"

# --- runtime config ----------------------------------------------------------------
code=$(req GET /config.json)
[[ $code == 200 ]] || fail "GET /config.json returned $code"
api_base=$(json 'd["apiBaseUrl"]') || fail "/config.json is not valid JSON"
pass "GET /config.json (apiBaseUrl $api_base)"

# --- sign-in ---------------------------------------------------------------------------
code=$(req GET /api/v1/auth/session)
[[ $code == 200 ]] || fail "GET /api/v1/auth/session returned $code"
mode=$(json 'd["auth_mode"]')
if [[ -n ${LOOKOUT_TOKEN:-} ]]; then
    pass "auth mode $mode, using LOOKOUT_TOKEN"
elif [[ $mode == password ]]; then
    code=$(req GET /api/v1/watches)
    [[ $code == 401 && $(json 'd["code"]') == unauthenticated ]] \
        || fail "unauthenticated GET /api/v1/watches returned $code, want 401"
    pass "API requires sign-in"
    if [[ ${SMOKE_SETUP:-} != 1 ]]; then
        echo "smoke: sign-in checks passed. To check the API too, create the owner on the"
        echo "       setup page, then rerun with LOOKOUT_TOKEN=lk_... from Account > API tokens."
        exit 0
    fi
    [[ $(req GET /api/v1/auth/session >/dev/null; json 'd["setup_required"]') == True ]] \
        || fail "SMOKE_SETUP=1 needs a fresh stack; accounts already exist (use LOOKOUT_TOKEN)"
    password=$(python3 -c 'import secrets; print(secrets.token_urlsafe(24))')
    code=$(req POST /api/v1/auth/setup "{\"email\":\"smoke@example.com\",\"password\":\"$password\"}")
    [[ $code == 200 ]] || fail "POST /api/v1/auth/setup returned $code: $(head -c 300 "$tmp/body")"
    csrf=$(json 'd["csrf_token"]')
    [[ $(header set-cookie) == *HttpOnly* ]] || fail "session cookie is not HttpOnly"
    pass "first-run setup and sign-in"
    saved=$csrf csrf=wrong-token
    code=$(req POST /api/v1/watches "{\"url\":\"$WATCH_URL\",\"interval_secs\":3600}")
    csrf=$saved
    [[ $code == 403 && $(json 'd["code"]') == csrf_failed ]] \
        || fail "a cookie write with a wrong CSRF token returned $code, want 403 csrf_failed"
    pass "CSRF token required on cookie writes"
    if [[ -n ${SMOKE_PASSWORD_FILE:-} ]]; then
        (umask 077 && touch "$SMOKE_PASSWORD_FILE" && chmod 600 "$SMOKE_PASSWORD_FILE" \
            && printf '%s\n' "$password" > "$SMOKE_PASSWORD_FILE")
        pass "owner password written to $SMOKE_PASSWORD_FILE"
    fi
    if [[ -n ${SMOKE_TOKEN_FILE:-} ]]; then
        code=$(req POST /api/v1/tokens '{"name":"smoke","expires_in_days":1}')
        [[ $code == 201 ]] || fail "POST /api/v1/tokens returned $code: $(head -c 300 "$tmp/body")"
        # umask only covers new files; an existing file keeps its mode, so
        # make it private before the secret goes in.
        (umask 077 && touch "$SMOKE_TOKEN_FILE" && chmod 600 "$SMOKE_TOKEN_FILE" \
            && json 'd["secret"]' > "$SMOKE_TOKEN_FILE")
        pass "API token written to $SMOKE_TOKEN_FILE"
    fi
else
    pass "auth mode $mode"
fi

# --- watch round trip ----------------------------------------------------------------
code=$(req GET /api/v1/watches?limit=1)
[[ $code == 200 ]] || fail "GET /api/v1/watches returned $code: $(head -c 300 "$tmp/body")"
json 'd["total"]' >/dev/null || fail "watch list lacks total"
pass "GET /api/v1/watches"

name="smoke-$(date +%s)-$$"
code=$(req POST /api/v1/watches "{\"name\":\"$name\",\"url\":\"$WATCH_URL\",\"interval_secs\":3600,\"enabled\":false}")
[[ $code == 201 || $code == 200 ]] || fail "POST /api/v1/watches returned $code: $(head -c 300 "$tmp/body")"
id=$(json 'd["id"]')
[[ -n $id ]] || fail "created watch has no id"
pass "POST /api/v1/watches -> $id"

code=$(req GET "/api/v1/watches/$id")
[[ $code == 200 && $(json 'd["name"]') == "$name" ]] || fail "GET /api/v1/watches/$id returned $code"
pass "GET /api/v1/watches/$id"

code=$(req DELETE "/api/v1/watches/$id")
[[ $code == 204 || $code == 200 ]] || fail "DELETE /api/v1/watches/$id returned $code"
code=$(req GET "/api/v1/watches/$id")
[[ $code == 404 ]] || fail "deleted watch still returns $code"
[[ $(json 'd["code"]') != "" ]] || fail "404 body is not an RFC 9457 problem object"
pass "DELETE /api/v1/watches/$id"

echo "smoke: all checks passed against $BASE_URL"
