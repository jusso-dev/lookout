# Lookout

Lookout is a self-hosted website change and defacement monitor. It watches URLs on a schedule, stores normalised snapshots and diffs in PostgreSQL, flags suspicious changes with built-in defacement heuristics (and optional bring-your-own-key AI analysis), and sends alerts over webhooks and email.

> **Status:** Lookout is pre-1.0 and under active development. Read the release notes before upgrading and back up your database first.

## Where to start

- **Running Lookout:** start with the [Self-hosting guide](self-hosting.md), then review the [Configuration reference](configuration.md) and [Operations guide](operations.md).
- **Security and privacy:** read the [Threat model](threat-model.md), [Acceptable use and monitoring etiquette](acceptable-use.md) and the [Security policy](https://github.com/jusso-dev/lookout/blob/main/SECURITY.md) (private vulnerability reporting is enabled on GitHub).
- **Monitoring and alerts:** see [Watch filters and options](filters.md), [Defacement signals](signals.md), [Alerting](alerting.md) and [AI change analysis](ai.md).
- **API and CLI:** see the [API stability and deprecation policy](api-stability.md), [CLI (`lookoutctl`)](cli.md) and [ADR 0001: API conventions](adr/0001-api-conventions.md).
- **Contributing and releasing:** see [Architecture](architecture.md), [Testing strategy](testing.md), [Releasing Lookout](releasing.md), [Maintainer settings](maintainers.md) and [CONTRIBUTING.md](https://github.com/jusso-dev/lookout/blob/main/CONTRIBUTING.md).
