# Lookout

Lookout will watch websites on a schedule and tell you when they change. It is aimed at defacement monitoring first: keep a baseline, flag changes that look like tampering (new script sources, a swapped page title, a page shrinking to a one-liner, "hacked by" text), and optionally ask an AI model to summarise the change and say whether it looks like defacement or normal churn.

It is inspired by [changedetection.io](https://github.com/dgtlmoon/changedetection.io).

**Status: planning.** There is no code yet. The work is broken into epics: see the [epic issues](https://github.com/jusso-dev/lookout/issues?q=is%3Aissue+label%3Aepic).

## Planned stack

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

## Be a good neighbour

Only watch sites you own or have permission to monitor, keep intervals sensible and respect each site's terms of use.

## Licence

MIT. See [LICENSE](LICENSE).
