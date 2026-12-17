# CLI (`lookoutctl`)

`lookoutctl` is Lookout's command-line client for managing watches, inspecting
changes, streaming live change events, and exporting or importing workspace
data from a terminal or CI job. It talks strictly to the public `/api/v1` REST
API.

## Installation

### Release binaries

Download the pre-built archive for your platform from the
[GitHub Releases](https://github.com/jusso-dev/lookout/releases) page
(`linux-amd64`, `linux-arm64`, `darwin-arm64`), verify its checksum against
`SHA256SUMS`, and extract `lookoutctl` into a directory on your `PATH`:

```bash
tar -xzf lookoutctl-<version>-linux-amd64.tar.gz
install -m 0755 lookoutctl /usr/local/bin/lookoutctl
lookoutctl --version
```

### Container image

A minimal distroless container image is published alongside the server images:

```bash
docker run --rm \
  -e LOOKOUT_URL=https://lookout.example.com \
  -e LOOKOUT_TOKEN="$LOOKOUT_TOKEN" \
  ghcr.io/jusso-dev/lookout-cli:edge watch list
```

### From source

```bash
cd backend
cargo build --release --locked --bin lookoutctl
```

## Configuration and authentication

Settings are resolved in order from highest to lowest precedence:

1. Command-line flags: `--url`, `--token`, `--output`, `--timeout`
2. Environment variables: `LOOKOUT_URL`, `LOOKOUT_TOKEN_FILE` (wins over
   `LOOKOUT_TOKEN`), `LOOKOUT_TOKEN`
3. Config file: `$XDG_CONFIG_HOME/lookoutctl/config.toml` or
   `~/.config/lookoutctl/config.toml` (override with `--config <path>`)

Example `~/.config/lookoutctl/config.toml`:

```toml
url = "https://lookout.example.com"
token = "lk_your_workspace_token"
output = "table"
timeout_secs = 30
```

> **Security:** On Unix systems, restrict any config file containing a token to
> mode `0600` (`chmod 600 ~/.config/lookoutctl/config.toml`). `lookoutctl`
> prints a warning to stderr if the file is readable by group or other users.
> In CI jobs, prefer `LOOKOUT_TOKEN_FILE` or `LOOKOUT_TOKEN`.

## Output formats

Every command accepts `-o` / `--output` with either:

- `table` (default): aligned human-readable columns.
- `json`: machine-readable JSON matching the `/api/v1` API contract (ideal for
  `jq` and scripts).

Errors from the API are decoded from RFC 9457 `application/problem+json`,
printed to stderr with their status, stable `code` and `request_id`, and exit
non-zero.

## Commands

### Watches

```bash
# List watches (use --all to follow cursor pagination through every page)
lookoutctl watch list
lookoutctl --output json watch list --enabled true --all

# Add a watch (pass --idempotency-key for safe retries in CI)
lookoutctl watch add https://example.com/status \
  --name "Status page" \
  --interval 300 \
  --include "main" \
  --idempotency-key "deploy-status-watch-v1"

# Show a single watch (including its current ETag)
lookoutctl watch get <watch-id>

# Queue an immediate check (HTTP 202)
lookoutctl watch check <watch-id>

# Delete a watch and its history
lookoutctl watch remove <watch-id>
```

### Changes

```bash
# List recent changes with optional filters
lookoutctl change list --severity high --reviewed false --limit 20

# Show full metadata and unified diff for one change
lookoutctl change show <change-id>
```

### Live change stream (SSE)

```bash
# Stream live workspace changes as they happen
lookoutctl events

# Filter to one watch or severity and resume from a previous sequence id
lookoutctl --output json events --watch <watch-id> --last-event-id 42 --max-events 10
```

### Export and import

```bash
# Stream a workspace export to a file (or stdout when --file is omitted)
lookoutctl export --include watches,channels,tags --file backup.json

# Preview an import without writing anything
lookoutctl import backup.json --dry-run

# Apply an import (conflict policies: skip, rename, overwrite)
lookoutctl import backup.json --conflict skip

# Import a changedetection.io export or backup zip
lookoutctl import url-watches.json --source changedetection --conflict rename
```
