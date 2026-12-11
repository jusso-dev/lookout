-- Alert channels, watch-channel mappings and the delivery outbox (Epic 3).

CREATE TABLE alert_channels (
    id                uuid PRIMARY KEY,
    owner_id          uuid NULL,
    -- Only webhook is implemented so far; slack and email arrive in v0.2.
    kind              text NOT NULL CHECK (kind IN ('webhook', 'slack', 'email')),
    name              text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    -- Non-secret settings, for example {"url": "..."} for a webhook.
    config            jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(config) = 'object'),
    -- AES-256-GCM, keyed by LOOKOUT_SECRET_KEY; never returned by the API.
    secret_ciphertext bytea NULL,
    min_severity      text NOT NULL DEFAULT 'none'
                      CHECK (min_severity IN ('none', 'low', 'medium', 'high', 'critical')),
    enabled           boolean NOT NULL DEFAULT true,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX alert_channels_created_idx ON alert_channels (created_at DESC, id DESC);

CREATE TABLE watch_channels (
    watch_id   uuid NOT NULL REFERENCES watches (id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES alert_channels (id) ON DELETE CASCADE,
    PRIMARY KEY (watch_id, channel_id)
);

CREATE INDEX watch_channels_channel_idx ON watch_channels (channel_id);

-- Outbox: one row per (change, channel), written in the same transaction as
-- the change. `pending` has not been tried, `failed` will be retried,
-- `dead` gave up. A claim pushes `next_attempt_at` forward by a lease, so a
-- worker that dies mid-send releases the row when the lease runs out.
CREATE TABLE alert_deliveries (
    id               uuid PRIMARY KEY,
    change_id        uuid NOT NULL REFERENCES changes (id) ON DELETE CASCADE,
    channel_id       uuid NOT NULL REFERENCES alert_channels (id) ON DELETE CASCADE,
    status           text NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending', 'sent', 'failed', 'dead')),
    attempts         integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at  timestamptz NOT NULL DEFAULT now(),
    last_status_code integer NULL,
    last_error       text NULL,
    created_at       timestamptz NOT NULL DEFAULT now(),
    sent_at          timestamptz NULL,
    UNIQUE (change_id, channel_id)
);

-- Dispatcher: due, unfinished deliveries in order.
CREATE INDEX alert_deliveries_due_idx ON alert_deliveries (next_attempt_at, created_at)
    WHERE status IN ('pending', 'failed');
CREATE INDEX alert_deliveries_channel_idx ON alert_deliveries (channel_id);
CREATE INDEX alert_deliveries_created_idx ON alert_deliveries (created_at DESC, id DESC);

-- Enqueueing looks up the change a new snapshot produced.
CREATE INDEX changes_to_snapshot_idx ON changes (to_snapshot_id);
