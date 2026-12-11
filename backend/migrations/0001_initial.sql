-- Watches, snapshots and changes (Epic 1).

CREATE TABLE watches (
    id                   uuid PRIMARY KEY,
    owner_id             uuid NULL,
    name                 text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    url                  text NOT NULL CHECK (char_length(url) <= 2048),
    interval_secs        integer NOT NULL CHECK (interval_secs >= 60),
    enabled              boolean NOT NULL DEFAULT true,
    -- Stored and validated as plain strings for now; CSS filtering arrives with #200.
    include_selectors    text[] NOT NULL DEFAULT '{}',
    exclude_selectors    text[] NOT NULL DEFAULT '{}',
    ignore_selectors     text[] NOT NULL DEFAULT '{}',
    last_checked_at      timestamptz NULL,
    next_check_at        timestamptz NOT NULL DEFAULT now(),
    last_changed_at      timestamptz NULL,
    lease_until          timestamptz NULL,
    consecutive_failures integer NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
    last_error           text NULL,
    created_at           timestamptz NOT NULL DEFAULT now(),
    updated_at           timestamptz NOT NULL DEFAULT now()
);

-- Scheduler: due, enabled watches in next_check_at order.
CREATE INDEX watches_due_idx ON watches (next_check_at) WHERE enabled;
CREATE INDEX watches_created_idx ON watches (created_at DESC, id DESC);

CREATE TABLE snapshots (
    id            uuid PRIMARY KEY,
    watch_id      uuid NOT NULL REFERENCES watches (id) ON DELETE CASCADE,
    fetched_at    timestamptz NOT NULL DEFAULT now(),
    status_code   integer NULL,
    final_url     text NULL,
    content_type  text NULL,
    -- SHA-256 of the normalised body; NULL when the fetch failed.
    content_hash  text NULL,
    -- Normalised text, never served by list endpoints.
    body          text NULL,
    truncated     boolean NOT NULL DEFAULT false,
    error         text NULL,
    duration_ms   integer NOT NULL DEFAULT 0,
    CHECK ((error IS NULL) = (content_hash IS NOT NULL)),
    CHECK ((content_hash IS NULL) = (body IS NULL))
);

CREATE INDEX snapshots_watch_fetched_idx ON snapshots (watch_id, fetched_at DESC, id DESC);

CREATE TABLE changes (
    id               uuid PRIMARY KEY,
    watch_id         uuid NOT NULL REFERENCES watches (id) ON DELETE CASCADE,
    from_snapshot_id uuid NOT NULL REFERENCES snapshots (id) ON DELETE CASCADE,
    to_snapshot_id   uuid NOT NULL REFERENCES snapshots (id) ON DELETE CASCADE,
    diff             text NOT NULL,
    added_lines      integer NOT NULL DEFAULT 0,
    removed_lines    integer NOT NULL DEFAULT 0,
    -- Defacement signals (Epic 4): [{rule_id, severity, message, details}].
    signals          jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(signals) = 'array'),
    severity         text NOT NULL DEFAULT 'none'
                     CHECK (severity IN ('none', 'low', 'medium', 'high', 'critical')),
    ai_summary       text NULL,
    ai_verdict       text NULL,
    created_at       timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX changes_watch_created_idx ON changes (watch_id, created_at DESC, id DESC);
CREATE INDEX changes_created_idx ON changes (created_at DESC, id DESC);
