#!/usr/bin/env bash
# Prepare a release PR (#138): set the version everywhere and update
# CHANGELOG.md.
#
#   scripts/release-prep.sh 0.2.0        # or 0.2.0-rc.1
#
# Then commit as "chore(release): v0.2.0", open a PR, merge it, and tag the
# merge commit: git tag -s v0.2.0 -m v0.2.0 && git push origin v0.2.0
# Needs git-cliff (https://git-cliff.org) and cargo. See docs/releasing.md.
set -euo pipefail

version=${1:?usage: scripts/release-prep.sh <version>}
version=${version#v}
if ! [[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$ ]]; then
    echo "error: $version is not MAJOR.MINOR.PATCH[-PRERELEASE]" >&2
    exit 1
fi
cd "$(git rev-parse --show-toplevel)"

# backend/Cargo.toml and lookoutctl crate: the first `version =` is the package version.
for manifest in backend/Cargo.toml backend/crates/lookoutctl/Cargo.toml; do
    awk -v v="$version" '!done && /^version = "/ { $0 = "version = \"" v "\""; done = 1 } { print }' \
        "$manifest" > "${manifest}.tmp" && mv "${manifest}.tmp" "$manifest"
done
(cd backend && cargo update --workspace --quiet)

# frontend/package.json
python3 -I - "$version" <<'PY'
import json, sys
path = "frontend/package.json"
with open(path) as f:
    data = json.load(f)
data["version"] = sys.argv[1]
with open(path, "w") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
PY

# deploy/helm/lookout/Chart.yaml
awk -v v="$version" '
  /^version:/ { $0 = "version: " v }
  /^appVersion:/ { $0 = "appVersion: \"" v "\"" }
  { print }
' deploy/helm/lookout/Chart.yaml > deploy/helm/lookout/Chart.yaml.tmp \
  && mv deploy/helm/lookout/Chart.yaml.tmp deploy/helm/lookout/Chart.yaml

git cliff --tag "v$version" -o CHANGELOG.md

echo "Set version $version in backend/Cargo.toml, backend/Cargo.lock, frontend/package.json and deploy/helm/lookout/Chart.yaml; updated CHANGELOG.md."
echo "Next: review the diff, commit \"chore(release): v$version\", open a PR, merge, then tag the merge commit."
