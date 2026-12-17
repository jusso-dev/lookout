# Threat model

This covers Lookout as shipped: the `lookout` api and worker, the web
container, Postgres, and the Docker Compose stack, run by one organisation on
infrastructure it controls. It is reviewed before each minor release and
whenever a change adds an outbound request, an input parser, a secret or a
trust boundary. Report vulnerabilities privately as described in
[SECURITY.md](https://github.com/jusso-dev/lookout/blob/main/SECURITY.md).

Status words: **in place** (shipped and tested), **partial** (some of the
control exists), **planned** (an open issue owns it).

## What Lookout does

Lookout fetches pages that an operator chooses, on a schedule, from the
operator's network. It stores snapshots and diffs, scores changes for signs of
defacement, and sends alerts to webhooks. Optional AI analysis (Epic 5) sends
diffs to a model provider. See [architecture.md](architecture.md).

## Assets

| Asset | Where | Why it matters |
| --- | --- | --- |
| Snapshots and diffs of watched pages | Postgres | May include content behind the operator's network edge, or personal data on watched pages. |
| Watch list | Postgres | Reveals what an organisation monitors, including internal hosts allowed through the SSRF allowlist. |
| Alert channel secrets (webhook signing keys, later SMTP passwords) | Postgres, encrypted with AES-256-GCM | Let an attacker forge or read alerts. |
| `LOOKOUT_SECRET_KEY` | Environment or `_FILE` | Decrypts every channel secret. |
| Database credentials (`DATABASE_URL`, `POSTGRES_PASSWORD`) | Environment or `_FILE`, `.env` | Full read and write access to all data. |
| Sessions, API tokens (Epic 6) | Postgres (hashed), browser cookie | Act as a user. |
| AI provider key and prompts (Epic 5) | Environment, outbound requests | Cost, and the data sent to a third party. |
| The operator's internal network | Around the host | Lookout makes outbound requests; it must not become a proxy into it. |
| Published images and releases | GHCR, GitHub Releases | Users run them; a tampered image compromises every install. |

## Trust boundaries

```text
 Internet / watched sites ──(1) HTTP fetches, redirects──▶ worker, api (preview)
 Browser (UI user) ──(2) HTTPS via reverse proxy──▶ web (nginx) ──(3)──▶ api
 api, worker ──(4)──▶ Postgres (internal network only)
 worker, api ──(5) webhooks, AI calls──▶ receivers, model providers
 GitHub Actions ──(6) build, sign──▶ GHCR ──▶ operators' hosts
```

1. **Fetched content is untrusted.** Every byte of a watched page, its
   headers and its redirects is attacker-controlled if the site is
   compromised, which is exactly when Lookout matters most.
2. **UI users and API clients.** Every `/api/v1` call needs a session
   cookie or an API token, and is limited to one workspace and the caller's
   role (docs/auth.md). With `LOOKOUT_AUTH_MODE=none` anyone who can reach
   the web port has full access, so the reverse proxy is the boundary.
3. **web to api.** nginx proxies `/api/` and `/healthz` only. The api is on
   an internal Docker network and not published.
4. **Postgres** is reachable only from api and worker on the internal
   `backend` network.
5. **Outbound to third parties.** Webhook receivers and AI providers see what
   Lookout sends them.
6. **Supply chain.** Dependencies, base images, GitHub Actions and the release
   pipeline.

## Threats and controls

### SSRF: using Lookout to reach internal services

A user (or a compromised watched site, via redirects or DNS rebinding) makes
Lookout request `169.254.169.254`, `localhost:5432`, the Docker host or
another internal service, and reads the answer through snapshots, previews or
error messages.

- **In place:** one guarded HTTP client for every outbound request
  (`backend/src/net/client.rs`). Addresses are checked after DNS resolution,
  on the address actually connected to, and again on every redirect. Loopback,
  private, link-local, unique-local, multicast, NAT64-wrapped and IPv4-mapped
  forms are refused; cloud metadata is refused even with
  `LOOKOUT_SSRF_ALLOW_PRIVATE`. Allowlist with `LOOKOUT_SSRF_ALLOW`. (#86)
- **In place:** webhooks use the same client and never follow redirects. (#43)
- **In place:** only `http` and `https` URLs, no credentials in URLs. (#22)
- **Planned:** the AI base URL through the same guard with an explicit
  opt-in for local models (#65), and the browser sidecar's sub-requests (#101).

### Stored XSS from snapshot content

A defaced page contains script. If the UI renders snapshot HTML, the script
runs in the operator's browser with their session.

- **In place:** the UI renders diffs, signals and errors as text through
  React, never as HTML, and never uses `dangerouslySetInnerHTML`.
- **In place:** a strict Content-Security-Policy from nginx (`script-src
  'self'`, no inline script, `object-src 'none'`, `frame-ancestors 'none'`),
  `X-Content-Type-Options: nosniff` and `Referrer-Policy`. (#88)
- **Planned:** the safe snapshot preview (#39) must render in a sandboxed
  iframe from a separate origin or as text, with scripts disabled. Treat
  any change there as security-sensitive.

### Token and session theft

- **In place:** channel secrets encrypted at rest with AES-256-GCM, bound to
  the channel id; never returned by the API (`secret_set` only) and never
  logged. Key rotation with `LOOKOUT_SECRET_KEY_PREVIOUS`. (#45)
- **In place:** secrets can come from files (`_FILE`), so they stay out of
  `docker inspect` output and the process environment. (#193)
- **In place:** production refuses to start with example database passwords
  or without a real secret key. (#194)
- **In place:** password sign-in (Argon2id), hashed session and API tokens,
  `HttpOnly`/`SameSite=Lax` session cookies (`Secure` on https), CSRF tokens
  on cookie writes, login lockout per account and per IP, owner, editor and
  viewer roles, and workspace scoping on every query with an isolation test
  that covers every route. `LOOKOUT_AUTH_MODE=none` is refused in production
  and on public binds unless acknowledged. (#74 to #81)
- **Partial:** the audit trail records watch deletes, imports and prunes with
  the workspace and acting user, but has no read API yet. (#85)

### AI data leakage

Diffs from internal pages, or personal data on watched pages, are sent to an
external model provider. A defaced page carries prompt-injection text that
steers the summary or verdict.

- **Planned:** AI is off by default; per-watch opt-in and daily budget (#70);
  redaction and a token budget before sending (#64); strict JSON schema output
  that cannot trigger actions (#67); prompt-injection tests (#69); a data
  handling page listing every field sent (#72). AI output is advisory and
  never suppresses a rule-based signal.

### Resource exhaustion

Huge, slow, deeply nested or compressed pages; thousands of watches on one
host; large API bodies; unbounded tables.

- **In place:** fetch timeout, body size cap with truncation, redirect limit,
  retries with backoff (#23, #27); HTML size, depth and node limits (#54);
  bounded worker and per-host concurrency (#28); 64 KiB API request bodies;
  page size caps on lists (#120); memory and CPU limits in compose.
- **Planned:** API rate limiting (#90), per-host politeness and robots.txt
  (#91), retention and pruning (Epic 14), metrics for queue lag (#89).

### Lookout as an abuse tool

Someone points Lookout at sites they do not own, at short intervals.

- **In place:** a 60 second minimum interval, an identifying user agent with a
  project URL, per-host concurrency limits.
- **Documented:** [acceptable-use.md](acceptable-use.md).
- **Planned:** per-host minimum gap and robots.txt (#91).

### Database compromise

- **In place:** Postgres is on an internal network and never published by the
  default compose file (checked in CI); passwords from `.env` with `make env`
  generating a random one; channel secrets stay encrypted even with a database
  dump.
- **Operator:** keep backups encrypted and off-host
  ([self-hosting](self-hosting.md#backups-and-restore)).

### Container escape and lateral movement

- **In place:** images run as uid 10001, read-only root filesystem, every
  capability dropped, `no-new-privileges`, tmpfs for `/tmp`, distroless
  backend runtime with no shell. CI fails if api, worker or web run as root
  or lose any of these settings (`scripts/check-hardening.sh`,
  `scripts/check-image.sh`). (#92)
- **Exceptions:** see [Container hardening exceptions](#container-hardening-exceptions).

### Information disclosure through errors and logs

- **In place:** a stable error envelope with no stack traces or SQL; database
  URLs never logged; secrets never in `Debug` output (tested). (#87, #95)
- **Partial:** response hygiene review across all handlers (#95).

### Supply chain

- **In place:** `cargo-deny` and `cargo-audit` for RustSec advisories, licences
  and sources; `pnpm audit`; CodeQL for Rust, TypeScript and workflows;
  Dependabot for every ecosystem; Actions pinned by commit SHA with
  least-privilege permissions; base images pinned by digest. (#132, #133)
- **In place:** Trivy image scan failing on fixable HIGH/CRITICAL; SPDX SBOM
  and SLSA provenance attestations; cosign keyless signatures; release assets
  with checksums and attestations. Verification steps in
  [releasing.md](releasing.md#verifying-a-release). (#135, #136, #137, #138)
- **Admin:** tag protection for `v*` and branch protection on `main`.

## Container hardening exceptions

| Service | Exception | Why | Mitigation |
| --- | --- | --- | --- |
| `db` | Starts as root, writable root filesystem, default capabilities | The official postgres image fixes ownership of the data volume as root, then drops to the `postgres` user. | Internal network only, never published, `no-new-privileges`, pinned digest. |
| `web` | The image build runs `apk upgrade` as root | Picks up Alpine fixes before upstream rebuilds the base image. | Runtime user is 10001; the root step exists only at build time. |
| `web-dev` (`dev` profile) | Root, writable bind mount, packages from the internet | Hot-reload development only. | Not in the default stack; bound to 127.0.0.1; documented as development only. |
| `caddy`, `traefik` examples | `NET_BIND_SERVICE` added | Binding ports 80 and 443. | All other capabilities dropped, read-only root, `no-new-privileges`. |
| `traefik` example | Read-only Docker socket | Label-based routing. | The socket is root-equivalent; the guide says so and offers the Caddy example instead. |
| `mailpit`, `webhook-echo` (tests) | Published on 127.0.0.1 | Tests read them from the host. | Test overlay and profile only. |

## Out of scope

- An attacker with root on the Docker host or control of the operator's
  reverse proxy.
- Denial of service against the operator's internet connection.
- Vulnerabilities in watched sites themselves.
