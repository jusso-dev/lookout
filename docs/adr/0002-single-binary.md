# ADR 0002: One backend binary with subcommands

- Status: accepted
- Date: 2026-12-12
- Issue: #159 (Epic #13), decided in #19

## Context

The backend has several roles: the HTTP API, the scheduler and checker, the
alert dispatcher, migrations and a container health check. They share the
configuration, the database layer, the guarded HTTP client and the domain
types. Self-hosters want few moving parts, and the images have no shell or
curl.

## Decision

Ship one Rust crate and one binary, `lookout`, with subcommands:

- `serve`: the API. Applies migrations on start.
- `worker`: scheduler, checks and alert dispatcher. Never migrates.
- `migrate`: apply migrations and exit. Idempotent.
- `healthcheck [--url]`: GET a URL and exit 0 on 2xx, for Docker `HEALTHCHECK`.
- `config --print-reference`: print the configuration reference.

The compose file runs the same image twice, as `api` and `worker`.

## Consequences

- One image to build, scan, sign and upgrade. The api and worker can never run
  mismatched versions of shared code from the same tag.
- Scaling is per role: run more `worker` containers. `SKIP LOCKED` claims make
  that safe without coordination.
- Only `serve` migrates, so the worker waits for a healthy api in compose. In
  other orchestrators, run `lookout migrate` as an init step.
- The binary carries code a role does not use. This costs a few megabytes, far
  below the 120 MB image budget.
