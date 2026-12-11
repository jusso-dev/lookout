-- v0.2 engine: conditional requests (#29), trusted baseline (#60), script
-- allowlist (#61), robots.txt override and host politeness (#91), per-watch
-- alert threshold (#50) and alert throttling with digests (#49).

-- Validators from the response, sent back as If-None-Match / If-Modified-Since.
ALTER TABLE snapshots
    ADD COLUMN etag          text NULL CHECK (char_length(etag) <= 512),
    ADD COLUMN last_modified text NULL CHECK (char_length(last_modified) <= 128);

ALTER TABLE watches
    -- A known-good snapshot that every change is also compared against.
    ADD COLUMN baseline_snapshot_id uuid NULL REFERENCES snapshots (id) ON DELETE SET NULL,
    -- Script hosts (and their subdomains) that never fire new_script_src.
    ADD COLUMN script_allowlist     text[] NOT NULL DEFAULT '{}',
    -- Fetch even when robots.txt disallows the URL.
    ADD COLUMN ignore_robots        boolean NOT NULL DEFAULT false,
    -- Replaces each mapped channel's min_severity for this watch when set.
    ADD COLUMN alert_min_severity   text NULL
        CHECK (alert_min_severity IN ('none', 'low', 'medium', 'high', 'critical'));

-- Politeness state per origin (scheme://host:port), shared by all workers.
-- `next_request_at` is the earliest time the next request may start; workers
-- reserve slots by moving it forward atomically. robots.txt is cached here.
CREATE TABLE hosts (
    origin            text PRIMARY KEY CHECK (char_length(origin) <= 300),
    next_request_at   timestamptz NOT NULL DEFAULT now(),
    robots_txt        text NULL,
    -- HTTP status of the last robots.txt fetch.
    robots_status     integer NULL,
    robots_fetched_at timestamptz NULL
);

-- Throttling: a delivery inside an open window is `suppressed` until the
-- window ends; then the newest suppressed one per (watch, channel) is sent as
-- a digest and the rest become `digested`, pointing at it.
ALTER TABLE alert_deliveries DROP CONSTRAINT alert_deliveries_status_check;
ALTER TABLE alert_deliveries
    ADD CONSTRAINT alert_deliveries_status_check
        CHECK (status IN ('pending', 'sent', 'failed', 'dead', 'suppressed', 'digested')),
    ADD COLUMN digest_id uuid NULL REFERENCES alert_deliveries (id) ON DELETE SET NULL,
    -- When the delivery was let through (opens a throttle window).
    ADD COLUMN queued_at timestamptz NULL;

UPDATE alert_deliveries SET queued_at = created_at;

CREATE INDEX alert_deliveries_suppressed_idx ON alert_deliveries (next_attempt_at)
    WHERE status = 'suppressed';
CREATE INDEX alert_deliveries_digest_idx ON alert_deliveries (digest_id)
    WHERE digest_id IS NOT NULL;
