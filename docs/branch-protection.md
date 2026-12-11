# Repository settings for maintainers

These settings cannot be committed as files, so a repository admin must apply them in the GitHub UI (or with `gh api`). This page records what they should be. Nothing here is applied automatically.

Last reviewed: 2026-12-12.

## Branch protection for `main`

Settings → Rules → Rulesets → New branch ruleset (or Settings → Branches → Add rule).

- **Target:** the default branch (`main`).
- **Enforcement:** active. No bypass list, or only the repository admin for emergencies.
- **Restrict deletions:** on.
- **Block force pushes:** on.
- **Require linear history:** on (squash or rebase merges only).
- **Require a pull request before merging:** on.
  - Required approvals: 1.
  - Dismiss stale approvals when new commits are pushed: on.
  - Require review from code owners: on (see `.github/CODEOWNERS`).
  - Require conversation resolution before merging: on.
- **Require status checks to pass:** on, with "require branches to be up to date" on. Required checks (job names as they appear on a pull request):

  | Workflow | Check |
  | --- | --- |
  | `backend` | backend fmt, clippy and test job (name as defined in `.github/workflows/backend.yml`) |
  | `frontend` | frontend lint, typecheck, test and build job (name as defined in `.github/workflows/frontend.yml`) |
  | `compose-smoke` | `Compose smoke test` |
  | `ci-lint` | `Workflows, scripts and compose` |
  | `security` | `cargo-deny`, `cargo-audit`, `pnpm audit`, `Dependency review` |
  | `codeql` | `Analyze (rust)`, `Analyze (javascript-typescript)`, `Analyze (actions)` |

  Add a check only after it has run at least once on a pull request, or GitHub will not offer it.

- **Require signed commits:** optional. Recommended once all contributors have signing set up.

Note: the maintainer is currently the only code owner. With "require review from code owners" on, the maintainer's own pull requests need either a second reviewer or the admin bypass. Decide which before enabling.

## Merge settings

Settings → General → Pull Requests:

- Allow squash merging: on (default commit message: pull request title and description).
- Allow rebase merging: on.
- Allow merge commits: off (keeps history linear).
- Automatically delete head branches: on.
- Always suggest updating pull request branches: on.

## Actions

Settings → Actions → General:

- Actions permissions: allow actions from GitHub, verified creators, and these specifically: `pnpm/action-setup@*`, `taiki-e/install-action@*`. Or keep "allow all" and rely on SHA pinning, which `ci-lint` enforces.
- **Require actions to be pinned to a full-length commit SHA:** on, if available for the repository.
- Workflow permissions: **Read repository contents and packages permissions** (read-only `GITHUB_TOKEN` by default). Workflows request extra scopes per job.
- Allow GitHub Actions to create and approve pull requests: off.
- Fork pull request workflows: require approval for first-time contributors.
- Runners: GitHub-hosted only (`ubuntu-latest`). Do not add self-hosted or AWS CodeBuild runners.

## Code security

Settings → Code security (Advanced Security):

- **Private vulnerability reporting: enable.** `SECURITY.md` points reporters at it. It was **off** when this page was written.
- Dependency graph: on. Then set the repository variable `DEPENDENCY_REVIEW=true` (Settings → Secrets and variables → Actions → Variables) to turn on the `Dependency review` job in `security.yml`. It fails with "Forbidden" until the dependency graph is enabled, so it stays off until then.
- Dependabot alerts: on.
- Dependabot security updates: on.
- Grouped security updates: on.
- Dependabot version updates: configured by `.github/dependabot.yml`; nothing to click.
- Code scanning: **use the `codeql` workflow (advanced setup)**. Leave CodeQL "default setup" off, or the two will conflict.
- Secret scanning: on.
- Push protection: on.

## Packages

When the image publishing workflow lands (Epic 11): make `ghcr.io/jusso-dev/lookout-backend` and `ghcr.io/jusso-dev/lookout-web` public and link them to this repository, so the workflow's `GITHUB_TOKEN` can push to them.

## Applying with the GitHub CLI

For reference, some of the above can be applied with `gh` by an admin:

```bash
# Private vulnerability reporting
gh api -X PUT repos/jusso-dev/lookout/private-vulnerability-reporting

# Dependabot security updates (vulnerability alerts must be on first)
gh api -X PUT repos/jusso-dev/lookout/vulnerability-alerts
gh api -X PUT repos/jusso-dev/lookout/automated-security-fixes
```

Rulesets are easiest to create in the UI; export the result with `gh api repos/jusso-dev/lookout/rulesets` and keep a copy alongside this page if you want it versioned.
