<!-- Thanks for contributing! Keep PRs focused: one change, one PR. -->

## What and why

<!-- What does this change and why? Link the issue it closes. -->

Closes #

## How it was tested

<!-- Commands you ran and what you checked. Screenshots for UI changes. -->

- [ ] `make test` (or the backend/frontend subset) passes locally
- [ ] New or changed behaviour has tests at the right layer ([docs/testing.md](../docs/testing.md))
- [ ] `make smoke` passes against `make up` if this touches Docker, compose or the API surface

## Checklist

- [ ] Docs updated where behaviour or configuration changed (README, `docs/`, `.env.example`)
- [ ] New environment variables are documented, use the `LOOKOUT_` prefix, and secrets accept a `_FILE` variant
- [ ] No secrets, real personal data or live malicious payloads in code, fixtures or logs
- [ ] Commit messages follow [Conventional Commits](https://www.conventionalcommits.org/)

## Database migrations

- [ ] No migration in this PR
- [ ] Migration added under `backend/migrations/`. It is forward-only, safe on a populated database, and notes below cover lock time, backfill and rollback

<!-- Migration notes (if any): -->

## Security impact

<!-- Does this change outbound requests (SSRF guard), authentication, input parsing, headers or dependencies? If yes, explain. Report vulnerabilities privately: see SECURITY.md. -->
