# Lookout

Lookout will watch websites on a schedule and tell you when they change. It is aimed at defacement monitoring first: keep a baseline, flag changes that look like tampering (new script sources, a swapped page title, a page shrinking to a one-liner, "hacked by" text), and optionally ask an AI model to summarise the change and say whether it looks like defacement or normal churn.

It is inspired by [changedetection.io](https://github.com/dgtlmoon/changedetection.io).

**Status: early development.** The first backend, UI and packaging are landing now; nothing is released and things will break between versions. Do not rely on it for production monitoring yet. See the [roadmap](#roadmap) for the epics and milestones.

## Quick start

Needs Docker with Compose v2.

```bash
git clone https://github.com/jusso-dev/lookout.git
cd lookout
make env                              # .env with a random Postgres password
docker compose up -d --build --wait   # or: make up
make smoke                            # optional check of the running stack
```

Then open <http://localhost:8080> and create the owner account. Do that before exposing the port beyond localhost: until an account exists, whoever opens the page first becomes the owner. See [accounts and API tokens](docs/auth.md). Only the web UI is published; Postgres and the API stay on an internal network.

## Documentation

Browse the [published documentation site](https://jusso-dev.github.io/lookout/), or read the files directly in this repository:

- [Self-hosting guide](docs/self-hosting.md): install, configuration, TLS, upgrades, backups, uninstall
- [Operations guide](docs/operations.md): day-2 checks, upgrades, scripted backups and restores, troubleshooting
- [Configuration reference](docs/configuration.md): every environment variable, generated from the code
- [Watch filters and options](docs/filters.md), [retention and storage](docs/retention.md), [import and export](docs/export-format.md)
- [AI change analysis and data handling](docs/ai.md)
- [Architecture](docs/architecture.md) and [decision records](docs/adr/)
- [Threat model](docs/threat-model.md)
- [Releasing and verifying images](docs/releasing.md): tags, signatures, SBOMs, rollback
- [Maintainer and repository settings](docs/maintainers.md): branch protection, CI checks, security settings
- [Accessibility statement and checklist](docs/accessibility.md): WCAG 2.2 AA target, known gaps and feedback
- [Acceptable use and monitoring etiquette](docs/acceptable-use.md)
- [Contributing](CONTRIBUTING.md): development setup and pull request conventions
- [Testing strategy](docs/testing.md)
- [Security policy](SECURITY.md): report vulnerabilities privately
- [Code of conduct](CODE_OF_CONDUCT.md)

## Roadmap

The plan is tracked in GitHub issues. There are 18 epics and 192 child tasks. Each task has a priority label (p0, p1, p2) and sits in one milestone:

- [MVP](https://github.com/jusso-dev/lookout/milestone/1): 64 tasks. Watch, detect, store, show, alert, and run in Docker.
- [v0.2](https://github.com/jusso-dev/lookout/milestone/2): 88 tasks. Hardening, AI analysis, accounts, API spec, retention and import.
- [v1.0](https://github.com/jusso-dev/lookout/milestone/3): 40 tasks. Documentation, optional extras and long-tail features.

Task counts per milestone for each epic:

| Epic | Title | MVP | v0.2 | v1.0 |
| --- | --- | --- | --- | --- |
| [#1](https://github.com/jusso-dev/lookout/issues/1) | Core watch engine (fetch, hash, snapshots, schedules, retries) | 9 | 3 | 0 |
| [#2](https://github.com/jusso-dev/lookout/issues/2) | Change history and diff UI | 6 | 4 | 0 |
| [#3](https://github.com/jusso-dev/lookout/issues/3) | Alerting (webhook, email, Slack-ready webhook) | 6 | 5 | 1 |
| [#4](https://github.com/jusso-dev/lookout/issues/4) | Defacement signals without AI (baselines and heuristics) | 6 | 4 | 0 |
| [#5](https://github.com/jusso-dev/lookout/issues/5) | AI change analysis (provider-agnostic, BYO key) | 0 | 9 | 2 |
| [#6](https://github.com/jusso-dev/lookout/issues/6) | Auth, multi-user and API tokens | 0 | 9 | 3 |
| [#7](https://github.com/jusso-dev/lookout/issues/7) | Hardening and operations | 3 | 6 | 1 |
| [#8](https://github.com/jusso-dev/lookout/issues/8) | Visual and screenshot comparison (optional browser sidecar) | 0 | 0 | 9 |
| [#9](https://github.com/jusso-dev/lookout/issues/9) | Frontend app shell and design system | 10 | 2 | 1 |
| [#10](https://github.com/jusso-dev/lookout/issues/10) | Public REST API, OpenAPI spec and CLI | 1 | 5 | 5 |
| [#11](https://github.com/jusso-dev/lookout/issues/11) | CI/CD and release (GitHub Actions, GHCR, SBOM, signing, semver) | 6 | 6 | 0 |
| [#12](https://github.com/jusso-dev/lookout/issues/12) | Testing strategy and fixtures | 4 | 6 | 2 |
| [#13](https://github.com/jusso-dev/lookout/issues/13) | Documentation (self-hosting, configuration reference, contributing, security policy) | 4 | 3 | 3 |
| [#14](https://github.com/jusso-dev/lookout/issues/14) | Data retention and storage management | 0 | 6 | 2 |
| [#15](https://github.com/jusso-dev/lookout/issues/15) | Import and export (including changedetection.io import) | 0 | 8 | 1 |
| [#16](https://github.com/jusso-dev/lookout/issues/16) | Helm chart and Kubernetes deployment (optional) | 0 | 0 | 8 |
| [#17](https://github.com/jusso-dev/lookout/issues/17) | Container images and Docker Compose packaging | 7 | 4 | 0 |
| [#18](https://github.com/jusso-dev/lookout/issues/18) | Watch configuration and content filters | 2 | 8 | 2 |

All epics: [label:epic](https://github.com/jusso-dev/lookout/issues?q=is%3Aissue+label%3Aepic). Each epic links its tasks in a checklist.

## Stack

| Part | Tech |
| --- | --- |
| API and scheduler/worker | Rust (axum, tokio, sqlx, reqwest) |
| UI | React with Vite and TypeScript |
| Data | Postgres |
| Packaging | Multi-stage Docker images and a Docker Compose file (api, worker, web, db) |
| AI analysis | Optional, provider-agnostic, bring your own API key |

## Planned features

- Watch URLs on a configurable interval and store snapshots, hashes and diffs
- Change history and a diff viewer in the UI
- Alerts by webhook (Slack-ready) and email
- Defacement heuristics that work without AI
- Optional AI: summarise what changed, classify likely defacement against benign churn, suggest CSS selectors to ignore
- Multi-user accounts and API tokens
- Optional screenshot comparison using a headless browser sidecar

## AI ground rules

- Off by default. Bring your own key, read from the environment and never logged.
- Only diffs and short excerpts get sent, never request headers, cookies or full page bodies.
- AI output is advisory. Heuristics still drive alerts, so a model outage or a wrong answer cannot hide a real defacement.

The exact fields sent to the provider, the redaction rules and local model setup are in [docs/ai.md](docs/ai.md).

## Be a good neighbour

Only watch sites you own or have permission to monitor, keep intervals sensible and respect each site's terms of use. See [acceptable use and monitoring etiquette](docs/acceptable-use.md).

## Licence

MIT. See [LICENSE](LICENSE).
