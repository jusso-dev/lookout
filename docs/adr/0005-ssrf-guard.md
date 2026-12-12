# ADR 0005: SSRF guard in the resolver and on every redirect

- Status: accepted
- Date: 2026-12-12
- Issue: #159 (Epic #13), decided in #86

## Context

Lookout fetches URLs that users type, follows redirects chosen by remote
sites, and posts to webhook URLs. Without a guard it can be used to reach
cloud metadata endpoints, the database, the Docker host or other internal
services. Checking the host name before the request is not enough: DNS can
return a different address on the second lookup (rebinding), and a public
page can redirect to a private one.

## Decision

All outbound HTTP goes through one constructor, `GuardedClient`
(`backend/src/net/client.rs`):

- A custom DNS resolver checks every resolved address, and the connection uses
  only the addresses that passed. There is no separate earlier lookup to race.
- Literal IP hosts are checked before connecting.
- Redirects are followed by the client one hop at a time, and each hop is
  checked the same way. Webhooks follow none.
- Blocked: loopback, private, carrier-grade NAT, link-local, unique-local,
  multicast, documentation and reserved ranges, in IPv4 and IPv6, including
  IPv4-mapped, IPv4-compatible and NAT64 forms.
- Cloud metadata addresses are always blocked.
- Operators allow specific CIDRs or host names with `LOOKOUT_SSRF_ALLOW`, or
  all private ranges with `LOOKOUT_SSRF_ALLOW_PRIVATE`.

## Consequences

- Monitoring internal sites needs an explicit allowlist entry, which surprises
  some users. The UI and docs explain the "blocked" error.
- New outbound features (AI providers, the browser sidecar, SMTP) must use the
  guarded client or an equivalent check. Code review enforces it, and the
  threat model tracks each one.
