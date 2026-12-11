# Security policy

Lookout fetches arbitrary URLs on a schedule, so it is a natural target for SSRF and for abuse as a scanner. We take reports seriously and would much rather hear about a problem privately than read about it in public.

## Reporting a vulnerability

**Please do not open a public issue, discussion or pull request for a security problem.**

Report it privately through GitHub: **[Report a vulnerability](https://github.com/jusso-dev/lookout/security/advisories/new)** (Security tab, "Report a vulnerability"). This opens a private security advisory that only the maintainers can see.

Please include:

- what the issue is and its impact (what an attacker can do, and from where)
- the affected version, image tag or commit
- steps to reproduce or a proof of concept, ideally against a local compose stack
- any suggested fix or mitigation

If you cannot use GitHub's private reporting, open a public issue that says only "please contact me about a security issue" with no details, and a maintainer will arrange a private channel.

## What to expect

| Step | Target |
| --- | --- |
| Acknowledge your report | within 3 business days |
| Initial assessment and severity | within 10 business days |
| Fix for critical and high severity | within 30 days of confirmation |
| Fix for medium and low severity | in a normal release, typically within 90 days |

We will keep you updated, credit you in the advisory and release notes unless you ask us not to, and agree a disclosure date with you. Lookout is maintained by volunteers, so these are good-faith targets rather than guarantees. We will tell you if we expect to miss one.

## Supported versions

Lookout is pre-1.0 and under active development.

| Version | Supported |
| --- | --- |
| Latest release | Yes |
| `main` / `edge` images | Yes, best effort |
| Older releases | No. Please upgrade. |

Once 1.0 ships, the latest minor release of the current major version gets security fixes.

## Scope

In scope:

- The `lookout` backend (API, worker, migrations) and the web UI in this repository
- The container images and `docker-compose.yml` as shipped, including the nginx configuration
- Bypasses of the SSRF guard (private, loopback, link-local and cloud metadata addresses, DNS rebinding, redirects)
- Injection, authentication and authorisation flaws, secret leakage in logs, responses or images
- Stored or reflected XSS through fetched page content, diffs or AI output

Out of scope:

- Sites you monitor with Lookout (report problems with those sites to their owners)
- Vulnerabilities in dependencies with no demonstrated impact on Lookout (report upstream; we track them through Dependabot and `cargo-deny`)
- Deployments that ignore the documentation, for example publishing the api or Postgres to the internet, or running without TLS on an untrusted network
- Denial of service through sheer request volume, and findings from automated scanners without a working proof of concept
- Social engineering of maintainers

## Safe harbour

We will not pursue or support legal action against anyone who, in good faith:

- tests only against their own installation of Lookout, not against other people's instances or the sites they monitor
- avoids privacy violations, data destruction and service disruption
- does not use Lookout to probe networks or sites they are not authorised to test
- gives us reasonable time to fix the issue before disclosing it publicly

If you are unsure whether something is in scope or allowed, ask in your private report first.

## Dependency policy

Dependencies are scanned on every pull request, on `main` and daily:

- `cargo-deny` (`backend/deny.toml`): RustSec advisories, licence allow list, banned crates (OpenSSL is banned in favour of rustls) and allowed sources
- `cargo-audit`: RustSec advisories, as a second opinion
- `pnpm audit --prod`: frontend production dependencies
- GitHub dependency review on pull requests, CodeQL for Rust, TypeScript and workflows, and Dependabot for cargo, npm, GitHub Actions, Dockerfiles and compose

**Accepting a risk.** Sometimes an advisory has no fix yet, or does not affect how Lookout uses the crate. To accept it:

1. Add the advisory ID to `[advisories] ignore` in `backend/deny.toml` with a `reason` that says why Lookout is not affected (or why the risk is acceptable), who owns it, and a review date no more than six months out. `cargo-audit` picks up the same IDs automatically.
2. For npm, prefer an override or upgrade. If that is impossible, document the advisory and reasoning in the pull request and in this file below.
3. The pull request needs a code owner's review and must reference the advisory.
4. Remove the entry as soon as a fixed version is available.

Licence exceptions (`[licenses] exceptions` in `backend/deny.toml`):

| Crates | Licence | Reason |
| --- | --- | --- |
| `cssparser`, `cssparser-macros`, `dtoa-short`, `selectors` | MPL-2.0 | Servo's CSS crates, pulled in by `scraper` for HTML parsing. MPL-2.0 is file-level copyleft: Lookout uses them unmodified, which is compatible with MIT and with shipping them in images. Any modified MPL file would have to be published. |

Currently accepted risks:

| Advisory | Crate | Reason | Review by |
| --- | --- | --- | --- |
| RUSTSEC-2026-0543 | `chrono` (unmaintained) | No maintained release exists and `sqlx` 0.9 depends on it. Lookout uses it only for timestamp handling, not parsing untrusted input formats. | 2027-03-31 |
