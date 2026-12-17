# Releasing Lookout

Lookout follows [Semantic Versioning](https://semver.org/). The git tag is
the source of truth: `vMAJOR.MINOR.PATCH` for stable releases and
`vMAJOR.MINOR.PATCH-rc.N` (or `-beta.N`, `-alpha.N`) for pre-releases.

## What CI publishes

| Trigger | Images (`ghcr.io/jusso-dev/lookout-backend`, `lookout-web`) | GitHub Release |
| --- | --- | --- |
| Push to `main` | `edge`, `sha-<short>` | none |
| Tag `v1.2.3` | `1.2.3`, `1.2`, `1`, `latest` | stable, marked latest |
| Tag `v0.4.1` | `0.4.1`, `0.4`, `latest` (no bare `0` tag while in 0.x) | stable, marked latest |
| Tag `v1.3.0-rc.1` | `1.3.0-rc.1` only | pre-release, never latest |
| Pull request | built and checked on both architectures, not pushed | none |

Every published image is a `linux/amd64` + `linux/arm64` manifest. For each
one, [`images.yml`](../.github/workflows/images.yml):

1. builds each architecture natively (`ubuntu-latest`, `ubuntu-24.04-arm`),
   checks it against the image contract (uid 10001, size budget, starts
   read-only with all capabilities dropped; see `scripts/check-image.sh`),
   and pushes it by digest
2. pushes the tagged multi-arch manifest last, so a failed architecture never
   leaves a half-published tag
3. scans the manifest with Trivy, failing on fixable HIGH or CRITICAL findings
   and uploading SARIF to code scanning
4. generates an SPDX JSON SBOM per architecture with Syft and attests both,
   attests SLSA build provenance,
   and signs the digest with cosign (keyless, GitHub OIDC)

[`release.yml`](../.github/workflows/release.yml) runs on version tags. It
checks the tag against `backend/Cargo.toml`, `frontend/package.json` and
`deploy/helm/lookout/Chart.yaml`, calls `images.yml` and `chart-release.yml`,
and creates the GitHub Release with:

- notes from [git-cliff](https://git-cliff.org) (`cliff.toml`, Conventional Commits)
- SPDX JSON SBOMs per image and architecture, for example
  `lookout-backend-<version>-linux-arm64.spdx.json`
- `lookout-compose-<version>.tar.gz`: `docker-compose.yml` and an
  `.env.example` with `LOOKOUT_VERSION` set, plus `IMAGES.txt` with digests
- `lookout-images-<version>.txt`: the image and Helm chart OCI references with digests
- `SHA256SUMS` for all of the above, with a provenance attestation
- a signed Helm chart OCI artefact at `oci://ghcr.io/jusso-dev/charts/lookout:<version>`

Re-running a release job for the same tag is safe: it updates the notes and
replaces the assets.

Image size budgets (Epic 17): backend under 120 MB, web under 60 MB. The
build fails above them, and each build reports size and build time in the job
summary.

## Release checklist

Copy this into the release PR description.

### Before tagging

- [ ] `main` is green: backend, frontend, compose-smoke, security, codeql,
      images.
- [ ] No open issue labelled `flaky` is older than its deadline, and each
      quarantined test has been reviewed ([testing.md](testing.md#flaky-tests)).
- [ ] Code scanning has no open HIGH or CRITICAL Trivy alert for `edge`.
      Accepted risks in `backend/deny.toml` and `.trivyignore` have not passed
      their review dates.
- [ ] **Migrations:** list every new file in `backend/migrations/` since the
      last release in the release PR. For each, note lock time and backfill
      size on a large database, and confirm it is safe for a running worker
      on the previous version (the api migrates before the new worker starts).
      Migrations are forward-only; see [rollback](#rollback).
- [ ] New or changed environment variables are in
      `backend/src/config_reference.rs`, and `docs/configuration.md` is
      regenerated (CI fails otherwise).
- [ ] Breaking changes (API, config, compose) are in commits marked `!` or
      with a `BREAKING CHANGE:` footer, so the notes call them out, and the
      upgrade steps are in the release notes.
- [ ] Optional dry run: Actions, **release**, Run workflow, version
      `X.Y.Z`, dry run ticked. Read the rendered notes in the job summary.
- [ ] For a new minor or major version, cut `vX.Y.0-rc.1` first and run
      the [verification](#verifying-a-release) and the self-hosting guide on a
      clean machine against it.

### Release PR

1. `scripts/release-prep.sh X.Y.Z` sets the version in `backend/Cargo.toml`,
   `backend/Cargo.lock`, `frontend/package.json` and
   `deploy/helm/lookout/Chart.yaml` and regenerates `CHANGELOG.md`.
2. Commit as `chore(release): vX.Y.Z`, open a PR with the checklist, merge.

### Tag

```bash
git switch main && git pull --ff-only
git tag -s vX.Y.Z -m "vX.Y.Z"     # signed tag; -a if you have no signing key
git push origin vX.Y.Z
```

Watch the **release** workflow. It fails without publishing if the tag does
not match the versions in the release PR.

### After the workflow

- [ ] **Image tags:** `docker buildx imagetools inspect ghcr.io/jusso-dev/lookout-backend:X.Y.Z`
      lists `linux/amd64` and `linux/arm64`; same for `lookout-web`. For a
      stable release, `latest` points at the same digest. For a pre-release,
      it does not.
- [ ] **Signature and attestations** verify (commands below).
- [ ] **SBOM** assets are attached and `SHA256SUMS` verifies:
      `sha256sum --check SHA256SUMS` in a directory with the downloaded assets.
- [ ] Compose from the release works on a clean machine:
      extract `lookout-compose-X.Y.Z.tar.gz`, `cp .env.example .env`, set
      `POSTGRES_PASSWORD`, `docker compose pull && docker compose up -d --wait`,
      then `scripts/smoke.sh`.
- [ ] **Announcement:** edit the GitHub Release to add highlights and upgrade
      notes above the generated list, and link it from the relevant issues and
      discussions. Mention any migration that takes noticeable time.
- [ ] Close the milestone and move open issues on.

## Verifying a release

Images are signed with cosign keyless signing. The certificate identity is the
workflow that built them:

```bash
cosign verify ghcr.io/jusso-dev/lookout-backend:X.Y.Z \
  --certificate-identity-regexp '^https://github.com/jusso-dev/lookout/\.github/workflows/(images|release)\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

Build provenance and the SBOM are GitHub attestations, also stored in GHCR:

```bash
gh attestation verify oci://ghcr.io/jusso-dev/lookout-backend:X.Y.Z --repo jusso-dev/lookout
# The SBOM attestation's predicate type follows the SPDX version Syft
# writes (`jq -r .spdxVersion` on the asset), for example:
gh attestation verify oci://ghcr.io/jusso-dev/lookout-backend:X.Y.Z --repo jusso-dev/lookout \
  --predicate-type "https://spdx.dev/Document/v$(jq -r '.spdxVersion | sub("SPDX-"; "")' lookout-backend-X.Y.Z-linux-amd64.spdx.json)"
```

The SBOMs themselves are the `lookout-backend-X.Y.Z-linux-amd64.spdx.json`
and `-linux-arm64.spdx.json` release assets (SPDX JSON, generated by Syft),
one per architecture. Release assets have a provenance attestation
too: `gh attestation verify lookout-compose-X.Y.Z.tar.gz --repo jusso-dev/lookout`.

The Helm chart OCI artefact (`oci://ghcr.io/jusso-dev/charts/lookout:X.Y.Z`) is
signed with keyless cosign and carries a GitHub build provenance attestation:

```bash
cosign verify ghcr.io/jusso-dev/charts/lookout:X.Y.Z \
  --certificate-identity-regexp '^https://github.com/jusso-dev/lookout/\.github/workflows/(chart-release|release)\.yml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
gh attestation verify oci://ghcr.io/jusso-dev/charts/lookout:X.Y.Z --repo jusso-dev/lookout
```

For a pre-release, run these against `X.Y.Z-rc.N` before tagging the final
version (#137 asks that `cosign verify` is proven on a pre-release).

## Rollback

**Migrations are forward-only.** `lookout serve` applies new migrations on
start, and there are no down migrations. Older code is not guaranteed to work
against a newer schema, and reversing a migration that dropped or rewrote data
cannot bring the data back. A rollback is therefore a restore, not a
downgrade.

If a release is bad:

1. **If no migration ran** (the release added none, or the api never started):
   set `LOOKOUT_VERSION` back to the previous version and
   `docker compose up -d --wait`. Done.
2. **If migrations ran:**
   1. `docker compose stop api worker` so nothing writes.
   2. Restore the backup taken before the upgrade
      ([self-hosting](self-hosting.md#backups-and-restore)). Changes recorded
      since the upgrade are lost; export anything you need first.
   3. Set `LOOKOUT_VERSION` to the previous version and
      `docker compose up -d --wait`.
3. **Fix forward when you can.** For most bugs a patch release (`vX.Y.Z+1`) is
   faster and loses nothing. Prefer it when the data is fine.

For maintainers, a bad published release:

- Do not delete or move a stable tag that people may have pulled. Publish a
  fixed patch release, which takes `latest`.
- Mark the bad GitHub Release clearly in its notes (and as a pre-release if it
  must stop being "latest" before the fix is ready).
- If an image must be withdrawn for security reasons, delete that version in
  the GHCR package settings and say so in the release notes and a security
  advisory.

## Repository settings an admin must set

These cannot be committed; see also [branch-protection.md](branch-protection.md).

- **Packages:** after the first push from `main`, open each package
  (`lookout-backend`, `lookout-web`), set visibility to public and link it
  to the repository so `GITHUB_TOKEN` keeps write access.
- **Tag protection:** a ruleset for `v*` tags that only maintainers can
  create, and that blocks updates and deletion.
- **Labels:** create a `flaky` label (see [testing.md](testing.md#flaky-tests)).
- Code scanning is needed for Trivy SARIF uploads (already on for CodeQL).
