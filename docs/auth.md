# Accounts, API tokens and workspaces

Lookout has password sign-in, API tokens and workspaces. A workspace is the tenancy boundary: every watch and alert channel belongs to one, and everything under them (snapshots, changes, mappings, deliveries) goes with it. People see only the workspaces they are members of.

## First run

With `LOOKOUT_AUTH_MODE=password` (the default), the first visit to the UI shows a setup page that creates the owner account. Setup works only while no account exists; after that `POST /api/v1/auth/setup` answers `409 setup_complete`.

Upgrading an install from before accounts existed: migration `0008` moves every existing watch and channel into the `Default` workspace, and the account created at setup owns it.

## Roles

| Action | Viewer | Editor | Owner |
| --- | --- | --- | --- |
| Read watches, changes, snapshots and their bodies, channels, deliveries, tags, storage, import reports, rules, members, AI status, retention settings | yes | yes | yes |
| Export the workspace | yes | yes | yes |
| Manage your own password, sessions and API tokens | yes | yes | yes |
| Create, change and delete watches, channels and tags; baselines; check now; bulk add and import; filter and schedule previews; re-run AI analysis | | yes | yes |
| Mark changes reviewed | | yes | yes |
| Add members, change roles, remove members; create workspaces; view workspace audit log | | | yes |
| Change instance retention settings; prune now; import instance settings; see the database size | | | instance admin |

An **instance admin** is an owner of the `Default` workspace: the account created at first-run setup, and anyone that owner makes an owner there. Retention settings, pruning and the AI daily budget apply to the whole instance, so only an instance admin may change them; everyone can read them. The `hosts` table (per-site request pacing and the robots.txt cache) is deliberately shared too, since it is about being polite to watched sites, and holds no workspace data. The worker, pruning, digests and the AI runner work across every workspace, but a change only alerts channels in its own workspace, and channels can only be mapped to watches in the same workspace.

The matrix is enforced in one place, `access::POLICY` in `backend/src/api/access.rs`, which maps every `/api/v1` route and method to a minimum role. A route without an entry is refused, and `tests/auth.rs` fails if a route has no workspace isolation test entry.

A workspace always keeps at least one owner: demoting or removing the last one answers `409 last_owner`. Role changes and removals apply to live sessions and tokens at once. Removing someone ends their sessions in that workspace and revokes their tokens for it.

## Sign-in and sessions

- Passwords are hashed with Argon2id (m = 19 MiB, t = 2, p = 1, 16-byte random salt; the OWASP minimum) and must be at least 12 characters.
- Signing in sets the `lookout_session` cookie: `HttpOnly`, `SameSite=Lax`, `Path=/`, and `Secure` when `LOOKOUT_PUBLIC_URL` is https (override with `LOOKOUT_COOKIE_SECURE`). The cookie holds 256 random bits; the database stores only its SHA-256.
- Sessions last `LOOKOUT_SESSION_TTL_HOURS` (default 168, one week). Signing in replaces any session the browser already had. Changing your password signs out your other sessions. Account → Signed-in sessions lists them.
- Wrong passwords, unknown emails and disabled accounts all get `401 invalid_credentials` with the same message and roughly the same timing.

### Lockout

Failed sign-ins are counted per email address (stored hashed) and per client IP. After `LOOKOUT_LOGIN_MAX_ATTEMPTS` failures (default 10) within `LOOKOUT_LOGIN_LOCKOUT_MINUTES` (default 15), the address is locked for that long and sign-in answers `429 too_many_attempts`, whether or not the account exists. An IP is locked after five times as many failures, so one office behind NAT is not locked out by one person. A successful sign-in clears the account's counter.

The client IP is found the same way as for rate limiting: the TCP peer, or, when the peer is in `LOOKOUT_TRUSTED_PROXIES`, the right-most `X-Forwarded-For` hop that is not itself a trusted proxy. Behind the bundled `web` container set `LOOKOUT_TRUSTED_PROXIES` (see [self-hosting](self-hosting.md)); otherwise every client shares the proxy's address and the per-IP limit applies to all of them together. The per-account limit works either way.

### Locked out, or forgot the password

When SMTP is configured (`LOOKOUT_SMTP_URL` and `LOOKOUT_SMTP_FROM`), visitors can request a single-use password reset link from **Forgot password?** on the sign-in page (`POST /api/v1/auth/password-reset/request`). Requests are rate-limited per email address and per IP, and always answer `202 Accepted` with the same message so callers cannot tell whether an email address exists. Only the SHA-256 hash of the 256-bit reset token is stored. Completing the reset (`POST /api/v1/auth/password-reset/confirm`) consumes the token, signs out every active session and lifts any sign-in lockout. Tokens expire after `LOOKOUT_PASSWORD_RESET_TTL_MINUTES` (default 60 minutes).

When SMTP is configured with TLS (`smtps://` or `smtp://...?tls=required`), the sign-in page shows a **Forgot password?** link (`/forgot-password`). Plaintext `smtp://` relays do not send password reset links unless `LOOKOUT_PASSWORD_RESET_ALLOW_INSECURE_SMTP=true` is also set explicitly (for a trusted local relay only).

When SMTP is not configured, an owner can add you again or an operator on the server can run:

```bash
docker compose exec -T api lookout admin reset-password --email you@example.com <<< 'a new long password'
```

(`lookout reset-password --email ...` is also accepted.) It reads the new password from stdin (so it stays out of shell history and process lists when piped from a file), signs the user out everywhere, lifts any lockout and records an audit entry.

## OpenID Connect (OIDC) sign-in

Lookout supports OpenID Connect using the Authorisation Code flow with PKCE (`S256`), provider discovery (`/.well-known/openid-configuration`) and JWKS signature verification (RS256/384/512, PS256/384/512, ES256/384 and EdDSA). It works with providers such as Microsoft Entra ID, Google, Authentik, Dex and Keycloak.

- **OIDC-only mode:** set `LOOKOUT_AUTH_MODE=oidc`, `LOOKOUT_OIDC_ISSUER` (must be HTTPS) and `LOOKOUT_OIDC_CLIENT_ID` (plus `LOOKOUT_OIDC_CLIENT_SECRET` or `_FILE` for confidential clients). Confidential clients authenticate with `client_secret_basic` by default; set `LOOKOUT_OIDC_TOKEN_AUTH_METHOD=client_secret_post` if your provider requires form-body credentials. Password sign-in and first-run setup are disabled; the sign-in page shows only the SSO button.
- **Hybrid mode:** keep `LOOKOUT_AUTH_MODE=password` and also set `LOOKOUT_OIDC_ISSUER` and `LOOKOUT_OIDC_CLIENT_ID`. Both email/password sign-in and OIDC sign-in are available on the sign-in page.
- Register `{LOOKOUT_PUBLIC_URL}api/v1/auth/oidc/callback` as the redirect URI at your identity provider.
- Lookout binds the OAuth `state` parameter to an `HttpOnly`, `SameSite=Lax` cookie (`lookout_oidc_state`) to prevent login CSRF, requires HTTPS for the issuer and all discovered endpoints, validates `nonce`, `iss`, `aud`/`azp`, `exp` and `nbf`, and requires an explicitly verified `email` claim (`email_verified: true`, falling back to the `userinfo` endpoint if omitted from the ID token) before mapping or linking a Lookout user.
- Set `LOOKOUT_OIDC_ALLOW_SIGNUP=true` to create new accounts automatically on first sign-in (just-in-time provisioning). The first user created on an empty instance becomes `owner` of the `Default` workspace; subsequent new users receive `LOOKOUT_OIDC_DEFAULT_ROLE` (default `viewer`). When `LOOKOUT_OIDC_ALLOW_SIGNUP=false` (the default), only pre-existing accounts may sign in.

## CSRF

Cookie-authenticated `POST`, `PUT`, `PATCH` and `DELETE` requests need an `X-CSRF-Token` header equal to the token returned by `GET /api/v1/auth/session` (and by setup, sign-in and workspace switch). It is random per session and compared in constant time. Requests with a Bearer token are exempt. A missing or wrong token gets `403 csrf_failed`. `SameSite=Lax` on the cookie is the first line of defence; the token is the second.

## API tokens

Account → API tokens creates a token for scripts and CI. It is shown once, in full, at creation (`lk_` followed by 43 base64url characters, 256 bits). Lookout stores its SHA-256 and the first 11 characters as a prefix so you can tell tokens apart. Send it as:

```bash
curl -H "Authorization: Bearer lk_..." https://lookout.example.com/api/v1/watches
```

A token belongs to one workspace and one user. Tokens are for automation, so they cannot create tokens, change a password, create workspaces or add, change or remove members: those answer `403 session_required` and need a signed-in browser session (`access::SESSION_ONLY`). Its access is the lower of the role chosen at creation and the user's current role. Tokens can expire (30, 90 or 365 days, or never) and can be revoked; revoked and expired tokens get `401`. The list shows when each was last used.

## Workspaces

An owner can create more workspaces from Account. A person who belongs to several switches between them from the header; the switch applies to that browser session. A token stays in the workspace it was created in.

## Turning authentication off

`LOOKOUT_AUTH_MODE=none` disables sign-in. Every request then acts as owner of the `Default` workspace. Use it only on localhost or a network where everyone may change everything:

- The api logs a warning at start and the UI shows a red banner on every page.
- The api refuses to start in `none` mode when `LOOKOUT_BIND` is not a loopback address, or when `LOOKOUT_ENV=production`, unless `LOOKOUT_ALLOW_INSECURE=true` is also set. In compose the api binds `0.0.0.0` inside its container, so `none` there needs the acknowledgement.

## Settings

| Variable | Default | Purpose |
| --- | --- | --- |
| `LOOKOUT_AUTH_MODE` | `password` | `password`, `oidc` or `none` |
| `LOOKOUT_ALLOW_INSECURE` | `false` | Allow `none` on a non-loopback bind or in production |
| `LOOKOUT_SESSION_TTL_HOURS` | `168` | Session lifetime (1 to 8760) |
| `LOOKOUT_COOKIE_SECURE` | `true` when `LOOKOUT_PUBLIC_URL` is https | `Secure` flag on the session cookie |
| `LOOKOUT_LOGIN_MAX_ATTEMPTS` | `10` | Failed sign-ins per account before lockout |
| `LOOKOUT_LOGIN_LOCKOUT_MINUTES` | `15` | Counting window and lockout length |
| `LOOKOUT_PASSWORD_RESET_TTL_MINUTES` | `60` | Lifetime of an emailed password reset link (5 to 1440) |
| `LOOKOUT_PASSWORD_RESET_ALLOW_INSECURE_SMTP` | `false` | Allow sending password reset links over plaintext `smtp://` (trusted local relay only) |
| `LOOKOUT_OIDC_ISSUER` | unset | OpenID Connect HTTPS issuer URL |
| `LOOKOUT_OIDC_CLIENT_ID` | unset | OIDC client ID |
| `LOOKOUT_OIDC_CLIENT_SECRET` | unset | Optional OIDC client secret (also `_FILE`) |
| `LOOKOUT_OIDC_TOKEN_AUTH_METHOD` | `client_secret_basic` | Confidential client token auth (`client_secret_basic` or `client_secret_post`) |
| `LOOKOUT_OIDC_SCOPES` | `openid email profile` | Space-separated OIDC scopes |
| `LOOKOUT_OIDC_ALLOW_SIGNUP` | `false` | Create accounts automatically on first OIDC sign-in |
| `LOOKOUT_OIDC_DEFAULT_ROLE` | `viewer` | Default workspace role for OIDC-provisioned users |
| `LOOKOUT_OIDC_PROVIDER_NAME` | `OIDC` | Label on the sign-in button |
| `LOOKOUT_TRUSTED_PROXIES` | empty | Shared with rate limiting: whose `X-Forwarded-For` is believed |

## Endpoints

All under `/api/v1`. Public: `GET /auth/session`, `POST /auth/setup`, `POST /auth/login`, `POST /auth/password-reset/request`, `POST /auth/password-reset/confirm`, `GET /auth/oidc/start`, `GET /auth/oidc/callback`. Everything else needs a session or token: `POST /auth/logout`, `GET /me`, `POST /me/password`, `GET /me/sessions`, `DELETE /me/sessions/{id}`, `POST /me/workspace`, `POST /workspaces`, `GET|POST /tokens`, `DELETE /tokens/{id}`, `GET|POST /members`, `PATCH|DELETE /members/{user_id}`, `GET /audit`. Without credentials the API answers `401 unauthenticated`; with too low a role, `403 forbidden`. Objects in another workspace are `404`, the same as objects that do not exist.

## Audit log and logging

Sign-ins, failed sign-ins, OIDC logins, sign-outs, password changes and resets, API token creation and revocation, workspace creation, member changes, watch and channel changes, imports, retention setting updates and prune runs are recorded in `audit_entries` with the acting user, workspace, client IP and structured details (never passwords, tokens, session cookies or page content).

Workspace owners can browse and filter the audit log in the UI (**Account → Audit log**) or query `GET /api/v1/audit` (filterable by `action`, `actor_id`, `target_type`, `target_id`, `since`, `until`, with cursor pagination). Non-default workspace owners see only their workspace's entries; instance admins (owners of the `Default` workspace) also see instance-wide events such as scheduled pruning. Audit entries are pruned automatically according to the `audit_days` retention setting (`LOOKOUT_RETENTION_AUDIT_DAYS`, default 365 days; `0` keeps them forever).
