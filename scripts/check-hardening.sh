#!/usr/bin/env bash
# Check that running compose services are hardened (#92):
#   scripts/check-hardening.sh <service>...
#
# For each service's container: not running as root (image or override),
# read-only root filesystem, every capability dropped, no-new-privileges,
# not privileged, and the main process really runs as a non-zero uid.
# Run from the repository root with the stack up (`make up`).
set -euo pipefail

COMPOSE=${COMPOSE:-docker compose}
status=0

err() { printf '::error::%s: %s\n' "$1" "$2" >&2; status=1; }

for svc in "$@"; do
    # shellcheck disable=SC2086 # COMPOSE may hold several words
    id=$($COMPOSE ps -q "$svc")
    [[ -n $id ]] || { err "$svc" "no running container"; continue; }

    read -r user readonly privileged < <(docker inspect -f \
        '{{if .Config.User}}{{.Config.User}}{{else}}root{{end}} {{.HostConfig.ReadonlyRootfs}} {{.HostConfig.Privileged}}' "$id")
    caps=$(docker inspect -f '{{json .HostConfig.CapDrop}}' "$id")
    secopt=$(docker inspect -f '{{json .HostConfig.SecurityOpt}}' "$id")
    pid=$(docker inspect -f '{{.State.Pid}}' "$id")

    case $user in
        root | 0 | 0:*) err "$svc" "configured user is root" ;;
    esac
    [[ $readonly == true ]] || err "$svc" "root filesystem is writable (set read_only: true)"
    [[ $privileged == false ]] || err "$svc" "runs privileged"
    [[ $caps == *'"ALL"'* ]] || err "$svc" "capabilities not dropped (cap_drop: [ALL]), got $caps"
    [[ $secopt == *no-new-privileges* ]] || err "$svc" "no-new-privileges not set, got $secopt"
    # The real uid of PID 1 inside the container, read from the host.
    if [[ -r /proc/$pid/status ]]; then
        uid=$(awk '/^Uid:/ { print $2 }' "/proc/$pid/status")
        [[ $uid != 0 ]] || err "$svc" "process runs as uid 0"
    else
        uid="?"
    fi
    printf 'ok    %-8s user=%s uid=%s read_only=%s cap_drop=%s\n' "$svc" "$user" "$uid" "$readonly" "$caps"
done

exit "$status"
