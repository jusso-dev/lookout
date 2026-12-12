#!/usr/bin/env bash
# Alerting end-to-end check against the test stack (#147).
#
#   make test-env        # docker-compose.yml + docker-compose.test.yml
#   scripts/e2e-alerting.sh [web-url] [echo-url]
#
# Creates a webhook channel pointing at the webhook-echo service, sends a
# test alert through the api, then reads the request back from the echo
# server and verifies the HMAC signature. Needs curl, python3 and openssl,
# and LOOKOUT_SECRET_KEY set on the stack (alert channel secrets are encrypted).
# With sign-in on, set LOOKOUT_TOKEN to an API token with editor access
# (scripts/smoke.sh writes one to SMOKE_TOKEN_FILE on a fresh stack).
set -euo pipefail

BASE_URL=${1:-http://localhost:${LOOKOUT_WEB_PORT:-8080}}
ECHO_URL=${2:-http://127.0.0.1:8090}
BASE_URL=${BASE_URL%/}
ECHO_URL=${ECHO_URL%/}
SECRET="e2e-$(openssl rand -hex 16)"
auth=()
if [[ -n ${LOOKOUT_TOKEN:-} ]]; then
    auth=(-H "Authorization: Bearer $LOOKOUT_TOKEN")
fi

tmp=$(mktemp -d)
channel_id=
cleanup() {
    if [[ -n $channel_id ]]; then
        curl -fsS -o /dev/null ${auth[@]+"${auth[@]}"} -X DELETE "$BASE_URL/api/v1/channels/$channel_id" || true
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT

pass() { printf 'ok    %s\n' "$*"; }
fail() { printf 'FAIL  %s\n' "$*" >&2; exit 1; }
field() { python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$1" "$2"; }

curl -fsS -o /dev/null -X DELETE "$ECHO_URL/requests" || fail "webhook-echo is not reachable at $ECHO_URL"

body=$(python3 -I -c 'import json,sys; print(json.dumps({"kind":"webhook","name":"e2e echo","url":"http://webhook-echo:8080/hook","secret":sys.argv[1]}))' "$SECRET")
status=$(curl -sS -o "$tmp/channel" -w '%{http_code}' ${auth[@]+"${auth[@]}"} -H 'Content-Type: application/json' \
    --data "$body" "$BASE_URL/api/v1/channels")
[[ $status == 201 ]] || fail "POST /api/v1/channels returned $status: $(head -c 300 "$tmp/channel")"
channel_id=$(field "$tmp/channel" id)
pass "created channel $channel_id"

status=$(curl -sS -o "$tmp/test" -w '%{http_code}' ${auth[@]+"${auth[@]}"} -X POST "$BASE_URL/api/v1/channels/$channel_id/test")
[[ $status == 200 ]] || fail "POST /channels/{id}/test returned $status: $(head -c 300 "$tmp/test")"
[[ $(field "$tmp/test" ok) == True ]] || fail "test delivery failed: $(cat "$tmp/test")"
pass "test alert delivered (status $(field "$tmp/test" status_code))"

curl -fsS -o "$tmp/requests" "$ECHO_URL/requests"
python3 -I - "$tmp/requests" "$SECRET" <<'PY' || fail "webhook-echo did not receive a correctly signed request"
import hashlib, hmac, json, sys
requests = [r for r in json.load(open(sys.argv[1])) if r["path"] == "/hook"]
assert len(requests) == 1, f"expected 1 request to /hook, got {len(requests)}"
r = requests[0]
h = r["headers"]
assert r["method"] == "POST", r["method"]
assert h["content-type"].startswith("application/json"), h["content-type"]
ts = h["x-lookout-timestamp"]
expected = "v1=" + hmac.new(sys.argv[2].encode(), f"{ts}.{r['body']}".encode(), hashlib.sha256).hexdigest()
assert hmac.compare_digest(expected, h["x-lookout-signature"]), "signature mismatch"
event = json.loads(r["body"])
assert event["schema"] == 1 and event["test"] is True, event
assert event["delivery_id"] == h["x-lookout-delivery"], "delivery id header mismatch"
PY
pass "webhook received with a valid v1 signature"
