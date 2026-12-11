#!/bin/sh
# Render the nginx config and the runtime /config.json from environment
# variables. Run by the nginx image entrypoint before nginx starts.
#
# Everything is written under /tmp so the root filesystem can be read-only.
# Values are validated against a strict character set instead of escaped, so
# a bad value fails the container start with a clear message rather than
# producing broken JSON or nginx config.
set -eu

ME=lookout-render
TEMPLATE_DIR=${LOOKOUT_WEB_TEMPLATE_DIR:-/etc/lookout/templates}
OUT=${LOOKOUT_WEB_OUTPUT_DIR:-/tmp/nginx}

log() { echo "$ME: $*"; }
fail() { echo "$ME: error: $*" >&2; exit 1; }

# --- inputs and defaults ----------------------------------------------------
api_base_url=${LOOKOUT_WEB_API_BASE_URL:-/api/v1}
ai_enabled=${LOOKOUT_WEB_AI_ENABLED:-false}
auth_mode=${LOOKOUT_WEB_AUTH_MODE:-none}
LOOKOUT_WEB_API_UPSTREAM=${LOOKOUT_WEB_API_UPSTREAM:-http://api:8080}
csp_extra=${LOOKOUT_WEB_CSP_CONNECT_SRC:-}

# --- validation ---------------------------------------------------------------
# URL-ish values: no quotes, spaces, semicolons, braces or backslashes.
url_chars_ok() {
    case "$1" in
        *[!A-Za-z0-9:/._~%@+=,\[\]-]*) return 1 ;;
        *) return 0 ;;
    esac
}

case "$api_base_url" in
    //*) fail "LOOKOUT_WEB_API_BASE_URL must not be protocol-relative" ;;
    /*|http://*|https://*) ;;
    *) fail "LOOKOUT_WEB_API_BASE_URL must start with /, http:// or https://" ;;
esac
url_chars_ok "$api_base_url" || fail "LOOKOUT_WEB_API_BASE_URL contains invalid characters"

case "$ai_enabled" in
    true|false) ;;
    *) fail "LOOKOUT_WEB_AI_ENABLED must be true or false" ;;
esac

case "$auth_mode" in
    none|password|oidc) ;;
    *) fail "LOOKOUT_WEB_AUTH_MODE must be none, password or oidc" ;;
esac

case "$LOOKOUT_WEB_API_UPSTREAM" in
    http://*|https://*) ;;
    *) fail "LOOKOUT_WEB_API_UPSTREAM must start with http:// or https://" ;;
esac
url_chars_ok "$LOOKOUT_WEB_API_UPSTREAM" || fail "LOOKOUT_WEB_API_UPSTREAM contains invalid characters"

# Extra CSP connect-src sources, space separated (for an API on another origin).
LOOKOUT_WEB_CSP_CONNECT_SRC=
for src in $csp_extra; do
    url_chars_ok "$src" || fail "LOOKOUT_WEB_CSP_CONNECT_SRC contains invalid characters"
    LOOKOUT_WEB_CSP_CONNECT_SRC="$LOOKOUT_WEB_CSP_CONNECT_SRC $src"
done

# Resolver for the api upstream: explicit value, else the first nameserver
# in /etc/resolv.conf (Docker's embedded DNS in compose).
if [ -z "${NGINX_RESOLVER:-}" ]; then
    NGINX_RESOLVER=$(awk '$1 == "nameserver" { if ($2 ~ ":") print "[" $2 "]"; else print $2; exit }' /etc/resolv.conf 2>/dev/null || true)
fi
[ -n "${NGINX_RESOLVER:-}" ] || NGINX_RESOLVER=127.0.0.11
case "$NGINX_RESOLVER" in
    *[!A-Za-z0-9:.\[\]\ -]*) fail "NGINX_RESOLVER contains invalid characters" ;;
esac

export LOOKOUT_WEB_API_UPSTREAM LOOKOUT_WEB_CSP_CONNECT_SRC NGINX_RESOLVER

# --- render ---------------------------------------------------------------------
mkdir -p "$OUT/conf.d" "$OUT/html"

# Only our own variables are substituted, so nginx's $uri etc. survive.
# shellcheck disable=SC2016 # literal list of names for envsubst
vars='${LOOKOUT_WEB_API_UPSTREAM} ${LOOKOUT_WEB_CSP_CONNECT_SRC} ${NGINX_RESOLVER}'
envsubst "$vars" < "$TEMPLATE_DIR/default.conf.template" > "$OUT/conf.d/default.conf"
envsubst "$vars" < "$TEMPLATE_DIR/security-headers.inc.template" > "$OUT/conf.d/security-headers.inc"

# Validated values above need no JSON escaping.
printf '{"apiBaseUrl":"%s","aiEnabled":%s,"authMode":"%s"}\n' \
    "$api_base_url" "$ai_enabled" "$auth_mode" > "$OUT/html/config.json"

log "rendered nginx config (api upstream $LOOKOUT_WEB_API_UPSTREAM) and config.json (apiBaseUrl $api_base_url)"
