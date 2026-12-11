-- Users, workspaces, memberships, sessions and API tokens (Epic 6).
-- Existing watches and channels move into a default workspace.

CREATE EXTENSION IF NOT EXISTS citext;

CREATE TABLE workspaces (
    id         uuid PRIMARY KEY,
    name       text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Fixed id so `LOOKOUT_AUTH_MODE=none` and the backfill agree on it.
INSERT INTO workspaces (id, name) VALUES ('00000000-0000-0000-0000-000000000001', 'Default');

CREATE TABLE users (
    id            uuid PRIMARY KEY,
    email         citext NOT NULL UNIQUE CHECK (char_length(email) BETWEEN 3 AND 254),
    -- Argon2id PHC string.
    password_hash text NOT NULL,
    display_name  text NOT NULL DEFAULT '' CHECK (char_length(display_name) <= 200),
    disabled_at   timestamptz NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE memberships (
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    role         text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, workspace_id)
);

CREATE INDEX memberships_workspace_idx ON memberships (workspace_id);

-- The cookie holds a random secret; only its SHA-256 is stored.
CREATE TABLE sessions (
    id           uuid PRIMARY KEY,
    token_hash   bytea NOT NULL UNIQUE,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- The workspace this session is working in.
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    csrf_token   text NOT NULL,
    ip           text NULL,
    user_agent   text NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL
);

CREATE INDEX sessions_user_idx ON sessions (user_id);

CREATE TABLE api_tokens (
    id           uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 100),
    -- First characters of the token, shown so people can tell tokens apart.
    prefix       text NOT NULL,
    token_hash   bytea NOT NULL UNIQUE,
    -- Upper bound on what the token may do; the member's role still applies.
    role         text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    last_used_at timestamptz NULL,
    expires_at   timestamptz NULL,
    revoked_at   timestamptz NULL,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX api_tokens_owner_idx ON api_tokens (workspace_id, user_id, created_at DESC);

-- Failed sign-ins per hashed email and per client IP.
CREATE TABLE login_throttle (
    key          text PRIMARY KEY,
    failures     integer NOT NULL DEFAULT 0,
    window_start timestamptz NOT NULL DEFAULT now(),
    locked_until timestamptz NULL
);

-- Tenancy: watches and channels belong to a workspace. Snapshots, changes,
-- mappings and deliveries hang off them by foreign key.
ALTER TABLE watches ADD COLUMN workspace_id uuid REFERENCES workspaces (id) ON DELETE CASCADE;
UPDATE watches SET workspace_id = '00000000-0000-0000-0000-000000000001';
ALTER TABLE watches ALTER COLUMN workspace_id SET NOT NULL, DROP COLUMN owner_id;
CREATE INDEX watches_workspace_created_idx ON watches (workspace_id, created_at DESC, id DESC);

ALTER TABLE alert_channels ADD COLUMN workspace_id uuid REFERENCES workspaces (id) ON DELETE CASCADE;
UPDATE alert_channels SET workspace_id = '00000000-0000-0000-0000-000000000001';
ALTER TABLE alert_channels ALTER COLUMN workspace_id SET NOT NULL, DROP COLUMN owner_id;
CREATE INDEX alert_channels_workspace_created_idx
    ON alert_channels (workspace_id, created_at DESC, id DESC);

ALTER TABLE changes
    ADD CONSTRAINT changes_reviewed_by_fkey
    FOREIGN KEY (reviewed_by) REFERENCES users (id) ON DELETE SET NULL;
