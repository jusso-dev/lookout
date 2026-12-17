# Maintainer and repository settings

Repository-level GitHub settings cannot be committed as configuration files, so this page records the live settings applied to `jusso-dev/lookout`, why each rule is configured the way it is, and how an administrator can inspect or re-apply them with the GitHub CLI (`gh`).

Last applied and reviewed: 2026-12-17.

## Branch protection on `main`

Applied to the default branch (`main`) via GitHub Branch Protection (`repos/jusso-dev/lookout/branches/main/protection`):

| Setting | Value | Rationale |
| --- | --- | --- |
| Require a pull request before merging | Enabled | Changes land through PRs with `.github/PULL_REQUEST_TEMPLATE.md` and CI checks |
| Required approving reviews | `0` (solo maintainer) | Prevents blocking solo maintenance; raise to `1` and enable code owner review once a second maintainer joins |
| Dismiss stale approvals on new pushes | Enabled | Reviews apply to the commit being merged |
| Require review from code owners (`.github/CODEOWNERS`) | Off while solo maintainer | `.github/CODEOWNERS` still assigns `@jusso-dev` automatically for visibility; enable enforcement when a second owner is added |
| Require conversation resolution before merging | Enabled | Ensures review feedback is addressed before merge |
| Require status checks to pass | Enabled (`strict: false`) | Blocks merges until core CI checks succeed without forcing redundant re-runs on unrelated PRs |
| Require linear history | Enabled | Squash and rebase merges only; keeps git history clean |
| Allow force pushes | Disabled | Protects history on `main` |
| Allow deletions | Disabled | Prevents accidental branch removal |
| Enforce rules for administrators (`enforce_admins`) | Disabled | Preserves emergency admin override while still surfacing required checks on every PR |

### Required status checks

Only workflows that run on **every** pull request (without `paths:` filters) are marked required, so documentation-only or backend-only PRs do not hang waiting for skipped jobs:

| Workflow | Required check |
| --- | --- |
| `backend.yml` | `fmt, clippy and tests` |
| `ci-lint.yml` | `Workflows, scripts and compose` |
| `compose-smoke.yml` | `Compose smoke test` |
| `security.yml` | `cargo-deny`, `cargo-audit`, `pnpm audit` |

Additional checks run automatically on PRs when relevant (`frontend.yml`, `codeql.yml`, `docs.yml`, `images.yml`) and must be green before merging. Once `docs.yml` has run on `main`, `Docs build, links and spellcheck` can also be added to the required contexts list.

### Code ownership and PR template

- **Code owners:** [`.github/CODEOWNERS`](https://github.com/jusso-dev/lookout/blob/main/.github/CODEOWNERS) assigns `@jusso-dev` by default and explicitly lists security-sensitive paths (`/.github/`, `/SECURITY.md`, `/backend/deny.toml`, `/backend/migrations/`).
- **Pull request template:** [`.github/PULL_REQUEST_TEMPLATE.md`](https://github.com/jusso-dev/lookout/blob/main/.github/PULL_REQUEST_TEMPLATE.md) asks every PR for:
  - issue linkage and summary of what changed and why
  - verification and tests (`make test`, `make smoke`, test layer coverage)
  - documentation and environment variable updates
  - forward-only database migration notes (lock time, backfill, rollback)
  - security impact review

## Merge settings

Applied under **Settings → General → Pull Requests**:

- **Allow squash merging:** enabled (default commit message from PR title and body)
- **Allow rebase merging:** enabled
- **Allow merge commits:** disabled (matches linear history requirement)
- **Automatically delete head branches:** enabled
- **Always suggest updating pull request branches:** enabled

## Actions

Recommended under **Settings → Actions → General**:

- **Workflow permissions:** read-only `GITHUB_TOKEN` by default (`contents: read`). Workflows declare least-privilege top-level `permissions:` blocks and request elevated scopes (`packages: write`, `id-token: write`, `attestations: write`, `pages: write`) only on the individual jobs that need them.
- **Action pinning:** all third-party actions in `.github/workflows/` are pinned to full 40-character commit SHAs, enforced by `ci-lint.yml`.
- **Allow GitHub Actions to create and approve pull requests:** disabled.
- **Fork pull request workflows:** require approval for first-time contributors.
- **Runners:** GitHub-hosted only (`ubuntu-latest` and `ubuntu-24.04-arm`). Never add self-hosted or AWS CodeBuild runners.

## Code security

Applied under **Settings → Code security**:

- **Private vulnerability reporting:** **enabled** (`SECURITY.md` directs researchers to GitHub private security advisories).
- **Secret scanning & push protection:** **enabled**.
- **Code scanning:** uses the custom `.github/workflows/codeql.yml` workflow (advanced setup). Keep GitHub's "default setup" disabled so the two do not conflict.
- **Dependabot version updates:** configured via [`.github/dependabot.yml`](https://github.com/jusso-dev/lookout/blob/main/.github/dependabot.yml) for Cargo, npm/pnpm, Docker, Compose and GitHub Actions.
- **Dependency graph & Dependency review:** once the dependency graph is enabled in repository settings, set the repository variable `DEPENDENCY_REVIEW=true` (Settings → Secrets and variables → Actions → Variables) to enable the `Dependency review` job in `security.yml`.

## Documentation site (GitHub Pages)

Applied under **Settings → Pages**:

- **Source:** GitHub Actions (`build_type: workflow`), deployed from `main` by `.github/workflows/docs.yml`.
- **HTTPS enforced:** enabled.
- **Published URL:** `https://jusso-dev.github.io/lookout/`.

## Packages and tags

- **Container packages (GHCR):** `ghcr.io/jusso-dev/lookout-backend` and `ghcr.io/jusso-dev/lookout-web` must be public and linked to `jusso-dev/lookout` so `GITHUB_TOKEN` retains push access and users can pull without authentication.
- **Tag protection:** for `v*` release tags, restrict creation to maintainers and block updates and deletions (see [releasing.md](releasing.md)).
- **Labels:** keep the `flaky` label available for quarantined tests (see [testing.md](testing.md#flaky-tests)).

## Inspecting and re-applying with `gh`

```bash
# Inspect live settings
gh api repos/jusso-dev/lookout/branches/main/protection
gh api repos/jusso-dev/lookout/private-vulnerability-reporting
gh api repos/jusso-dev/lookout/pages

# Enable private vulnerability reporting
gh api -X PUT repos/jusso-dev/lookout/private-vulnerability-reporting

# Apply merge settings
gh api -X PATCH repos/jusso-dev/lookout \
  -F allow_squash_merge=true \
  -F allow_rebase_merge=true \
  -F allow_merge_commit=false \
  -F delete_branch_on_merge=true \
  -F allow_update_branch=true

# Apply branch protection on main
gh api -X PUT repos/jusso-dev/lookout/branches/main/protection --input - <<'JSON'
{
  "required_status_checks": {
    "strict": false,
    "contexts": [
      "fmt, clippy and tests",
      "Workflows, scripts and compose",
      "Compose smoke test",
      "cargo-deny",
      "cargo-audit",
      "pnpm audit"
    ]
  },
  "enforce_admins": false,
  "required_pull_request_reviews": {
    "dismiss_stale_reviews": true,
    "require_code_owner_reviews": false,
    "required_approving_review_count": 0
  },
  "restrictions": null,
  "required_linear_history": true,
  "allow_force_pushes": false,
  "allow_deletions": false,
  "required_conversation_resolution": true
}
JSON

# Enable GitHub Pages from GitHub Actions
gh api -X POST repos/jusso-dev/lookout/pages -f build_type=workflow
```
