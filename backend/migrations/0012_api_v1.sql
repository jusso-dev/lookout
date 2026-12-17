-- Public REST API v1.0: idempotency keys (#124) and SSE change stream ordering (#125).

-- Idempotency keys for create endpoints (#124).
-- Scoped per caller (API token id, browser session id, or open workspace) with a
-- 24-hour expiry to prevent cross-tenant or cross-token replay.
CREATE TABLE idempotency_keys (
    scope_key    text NOT NULL,
    key          text NOT NULL,
    token_id     uuid NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    request_hash bytea NOT NULL,
    status_code  integer NULL,
    headers      jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(headers) = 'object'),
    response     jsonb NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL DEFAULT (now() + interval '24 hours'),
    PRIMARY KEY (scope_key, key)
);

CREATE INDEX idempotency_keys_expires_idx ON idempotency_keys (expires_at);
CREATE INDEX idempotency_keys_token_idx ON idempotency_keys (token_id) WHERE token_id IS NOT NULL;

-- Strictly monotonic event sequence on changes for SSE Last-Event-ID resume (#125).
ALTER TABLE changes ADD COLUMN seq bigserial NOT NULL;
CREATE UNIQUE INDEX changes_seq_idx ON changes (seq);

-- Notify API listeners immediately whenever a new change row commits (whether
-- inserted by the worker container or by tests).
CREATE OR REPLACE FUNCTION notify_change_inserted() RETURNS trigger AS $$
BEGIN
    PERFORM pg_notify('lookout_changes', NEW.seq::text);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER changes_notify_inserted
    AFTER INSERT ON changes
    FOR EACH ROW
    EXECUTE FUNCTION notify_change_inserted();
