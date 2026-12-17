-- Password reset tokens (#83), OIDC auth states and linked identities (#84),
-- and audit log IP address & workspace filtering indexes (#85).

CREATE TABLE password_reset_tokens (
    id          uuid PRIMARY KEY,
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- Only the SHA-256 of the random reset token is stored.
    token_hash  bytea NOT NULL UNIQUE,
    expires_at  timestamptz NOT NULL,
    used_at     timestamptz NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX password_reset_tokens_user_idx
    ON password_reset_tokens (user_id, created_at DESC);
CREATE INDEX password_reset_tokens_expires_idx
    ON password_reset_tokens (expires_at);

-- Ephemeral PKCE/state/nonce records for in-flight OIDC sign-in redirects.
CREATE TABLE oidc_auth_states (
    state_hash    bytea PRIMARY KEY,
    binding_hash  bytea NOT NULL,
    nonce         text NOT NULL,
    pkce_verifier text NOT NULL,
    redirect_next text NOT NULL DEFAULT '/',
    expires_at    timestamptz NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX oidc_auth_states_expires_idx
    ON oidc_auth_states (expires_at);

-- Maps an OIDC (issuer, subject) pair to a Lookout user account.
CREATE TABLE oidc_identities (
    issuer     text NOT NULL,
    subject    text NOT NULL,
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (issuer, subject)
);

CREATE INDEX oidc_identities_user_idx
    ON oidc_identities (user_id);

-- Audit log IP address and workspace-scoped filtering indexes (#85).
ALTER TABLE audit_entries
    ADD COLUMN ip text NULL;

CREATE INDEX audit_entries_workspace_created_idx
    ON audit_entries (workspace_id, created_at DESC, id DESC);
CREATE INDEX audit_entries_workspace_action_idx
    ON audit_entries (workspace_id, action, created_at DESC, id DESC);
CREATE INDEX audit_entries_workspace_actor_idx
    ON audit_entries (workspace_id, actor_id, created_at DESC, id DESC);
