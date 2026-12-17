#!/usr/bin/env bash
# Check a locally built Lookout image against the image contract (#92, #197, #199).
#
#   scripts/check-image.sh <backend|web|cli> <image-ref> <amd64|arm64> <budget-mb>
#
# - architecture matches
# - runs as uid 10001, never root
# - size is within the budget
# - starts on this architecture with a read-only root filesystem, every
#   capability dropped and no-new-privileges (the compose settings)
# - backend only: no shell in the runtime image
# Writes a row to $GITHUB_STEP_SUMMARY when set. BUILD_STARTED (epoch
# seconds) adds the build time to the report.
set -euo pipefail

kind=${1:?kind (backend|web|cli)}
ref=${2:?image ref}
arch=${3:?arch}
budget_mb=${4:?budget in MB}

fail() { printf '::error::%s: %s\n' "$ref" "$*" >&2; exit 1; }
ok() { printf 'ok    %s\n' "$*"; }

inspect() { docker image inspect --format "$1" "$ref"; }

# --- static checks ----------------------------------------------------------------
actual_arch=$(inspect '{{.Architecture}}')
[[ $actual_arch == "$arch" ]] || fail "architecture is $actual_arch, expected $arch"
ok "architecture $actual_arch"

user=$(inspect '{{.Config.User}}')
case $user in
    "" | 0 | 0:* | root | root:*) fail "runs as root (USER '${user}')" ;;
    10001:10001 | 10001) ok "runs as $user" ;;
    *) fail "runs as '$user', the image contract says 10001:10001" ;;
esac

bytes=$(inspect '{{.Size}}')
size_mb=$(( (bytes + 1048575) / 1048576 ))
(( size_mb <= budget_mb )) || fail "size ${size_mb} MB is over the ${budget_mb} MB budget"
ok "size ${size_mb} MB (budget ${budget_mb} MB)"

# --- runtime checks -------------------------------------------------------------
hardening=(--read-only --cap-drop ALL --security-opt no-new-privileges:true --tmpfs "/tmp:size=16m,mode=1777")

case $kind in
    backend)
        version=$(docker run --rm "${hardening[@]}" "$ref" --version)
        [[ $version == lookout\ * ]] || fail "unexpected --version output: $version"
        ok "starts: $version"
        docker run --rm "${hardening[@]}" "$ref" config --print-reference > /dev/null
        ok "config --print-reference"
        if docker run --rm --entrypoint /bin/sh "$ref" -c true > /dev/null 2>&1; then
            fail "runtime image has a shell (/bin/sh); it should be distroless"
        fi
        ok "no shell in runtime image"
        ;;
    cli)
        version=$(docker run --rm "${hardening[@]}" "$ref" --version)
        [[ $version == lookoutctl\ * ]] || fail "unexpected --version output: $version"
        ok "starts: $version"
        if docker run --rm --entrypoint /bin/sh "$ref" -c true > /dev/null 2>&1; then
            fail "cli image has a shell (/bin/sh); it should be distroless"
        fi
        ok "no shell in cli image"
        ;;
    web)
        name="lookout-check-$$"
        trap 'docker rm -f "$name" > /dev/null 2>&1 || true' EXIT
        docker run -d --name "$name" "${hardening[@]}" \
            -e LOOKOUT_WEB_API_UPSTREAM=http://127.0.0.1:9 "$ref" > /dev/null
        for _ in $(seq 1 30); do
            if docker exec "$name" wget -q -O /dev/null http://127.0.0.1:8080/nginx-health 2> /dev/null; then
                break
            fi
            sleep 1
        done
        docker exec "$name" wget -q -O /dev/null http://127.0.0.1:8080/nginx-health \
            || { docker logs "$name" >&2; fail "nginx did not become healthy"; }
        docker exec "$name" wget -q -O - http://127.0.0.1:8080/config.json | grep -q '"apiBaseUrl"' \
            || fail "/config.json missing apiBaseUrl"
        [[ $(docker exec "$name" id -u) == 10001 ]] || fail "process is not uid 10001"
        ok "starts read-only with all capabilities dropped, serves /config.json"
        ;;
    *) fail "unknown kind $kind" ;;
esac

# --- report ---------------------------------------------------------------------------
if [[ -n ${GITHUB_STEP_SUMMARY:-} ]]; then
    build=""
    if [[ -n ${BUILD_STARTED:-} ]]; then
        build="$(( $(date +%s) - BUILD_STARTED ))s"
    fi
    {
        echo "| Image | Arch | Size | Budget | Build time | User |"
        echo "| --- | --- | --- | --- | --- | --- |"
        echo "| lookout-$kind | $arch | ${size_mb} MB | ${budget_mb} MB | ${build:-n/a} | $user |"
    } >> "$GITHUB_STEP_SUMMARY"
fi
