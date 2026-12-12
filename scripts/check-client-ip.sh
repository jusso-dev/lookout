#!/usr/bin/env bash
# Two clients behind the same proxies get separate sign-in lockouts (#80).
#
#   scripts/check-client-ip.sh [web-url]
#
# Runs against a stack whose api trusts both web (default) and the address
# this script reaches web from (the `frontend` gateway), standing in for a
# TLS proxy: set LOOKOUT_TRUSTED_PROXIES=<web backend ip>,<gateway>. Sends
# failed sign-ins for client A until A's IP is locked, then checks client B
# is not. Needs curl and LOOKOUT_LOGIN_MAX_ATTEMPTS=1 (per-IP limit is 5).
set -euo pipefail

BASE_URL=${1:-http://localhost:${LOOKOUT_WEB_PORT:-8080}}
BASE_URL=${BASE_URL%/}
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }
pass() { printf 'ok    %s\n' "$*"; }

login() { # login <client-ip> <email> -> status
    curl -sS -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json' \
        -H "X-Forwarded-For: $1" \
        --data "{\"email\":\"$2\",\"password\":\"not-the-password\"}" \
        "$BASE_URL/api/v1/auth/login"
}

for i in 1 2 3 4 5; do
    code=$(login 198.51.100.1 "a$i-$RANDOM@example.com")
    [[ $code == 401 ]] || fail "client A failed sign-in $i returned $code, want 401"
done
code=$(login 198.51.100.1 "fresh-$RANDOM@example.com")
[[ $code == 429 ]] || fail "client A should be locked by IP, got $code"
pass "client A locked after repeated failures"
code=$(login 198.51.100.2 "fresh-$RANDOM@example.com")
[[ $code == 401 ]] || fail "client B shares A's lockout (got $code): the api is not seeing per-client IPs"
pass "client B, behind the same proxies, is not locked"
