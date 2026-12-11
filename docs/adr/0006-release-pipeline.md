# ADR 0006: Release pipeline with native multi-arch builds, attestations and keyless signing

- Status: accepted
- Date: 2026-12-12
- Issue: #159, #134, #135, #136, #137, #138 (Epics #11, #13)

## Context

Self-hosters run Lookout on amd64 servers, Apple silicon and Raspberry Pis.
They should be able to check that an image came from this repository and
see what is inside it. Rust under QEMU is slow (often over an hour), and the
project must not depend on paid or self-hosted build infrastructure.

## Decision

- Build each architecture natively on GitHub-hosted runners (`ubuntu-latest`
  and `ubuntu-24.04-arm`). Push each by digest, then push one tagged manifest
  last, so a failed architecture never publishes a partial tag.
- Gate on Trivy (fixable HIGH/CRITICAL) before attesting and signing.
- Attest an SPDX SBOM (Syft) and SLSA build provenance with `actions/attest`,
  stored in GHCR next to the image. Sign the digest with cosign keyless
  signing (GitHub OIDC); no long-lived signing keys exist.
- Version from git tags (`vX.Y.Z`); changelog from Conventional Commits with
  git-cliff. Pre-releases never move `latest`.

## Consequences

- No secrets to manage for publishing or signing: `GITHUB_TOKEN` and OIDC only.
- Verification needs `cosign` or `gh`; [releasing.md](../releasing.md) gives
  the commands.
- Commit messages matter: squash-merge titles must follow Conventional Commits
  for the notes to group well.
- A Trivy finding in a base image can block a release until the base is
  updated or the finding is accepted in `.trivyignore` with a reason and
  review date.
