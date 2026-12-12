-- Watch configuration (Epic 18), retention and storage (Epic 14) and
-- import/export (Epic 15). New tables hang off watches by foreign key where
-- they belong to one, so workspace scoping can be added through joins.

-- Storage accounting (#169): sizes are computed once on insert, and the
-- covering indexes let per-watch sums run as index-only scans. These come
-- first so the migration locks snapshots, changes and then watches, the same
-- order a previous-version worker's check uses, so the two never deadlock.
-- Adding the stored columns rewrites both tables.
ALTER TABLE snapshots
    ADD COLUMN size_bytes integer GENERATED ALWAYS AS
        (COALESCE(octet_length(body), 0) + COALESCE(octet_length(error), 0)) STORED;
ALTER TABLE changes
    ADD COLUMN size_bytes integer GENERATED ALWAYS AS (octet_length(diff)) STORED;

-- Extraction, ignore options, triggers, request options, schedules,
-- selector health and per-watch retention. The API validates every value;
-- the checks here only keep the shapes sane.
ALTER TABLE watches
    ADD COLUMN extract_mode         text NOT NULL DEFAULT 'html'
                                    CHECK (extract_mode IN ('html', 'text', 'json')),
    ADD COLUMN json_path            text NULL CHECK (char_length(json_path) <= 500),
    ADD COLUMN ignore_text          text[] NOT NULL DEFAULT '{}',
    ADD COLUMN ignore_regex         text[] NOT NULL DEFAULT '{}',
    ADD COLUMN ignore_whitespace    boolean NOT NULL DEFAULT false,
    ADD COLUMN ignore_case          boolean NOT NULL DEFAULT false,
    -- {appears, disappears, regex, min_change_percent}; empty alerts on every change.
    ADD COLUMN trigger_rules        jsonb NOT NULL DEFAULT '{}'
                                    CHECK (jsonb_typeof(trigger_rules) = 'object'),
    -- Non-secret request options: {method, user_agent, timeout_secs, header_names, body_set}.
    ADD COLUMN request              jsonb NOT NULL DEFAULT '{}'
                                    CHECK (jsonb_typeof(request) = 'object'),
    -- Header values and body, AES-256-GCM sealed with the watch id as
    -- associated data. Never returned by the API or exported.
    ADD COLUMN request_secret       bytea NULL,
    -- {kind, cron, timezone, active_hours}; empty means "every interval_secs".
    ADD COLUMN schedule             jsonb NOT NULL DEFAULT '{}'
                                    CHECK (jsonb_typeof(schedule) = 'object'),
    -- Checks in a row where the include selectors matched nothing.
    ADD COLUMN include_empty_checks integer NOT NULL DEFAULT 0 CHECK (include_empty_checks >= 0),
    -- The `updated_at` of the configuration the last completed comparison
    -- used. Cached validators are only sent while it still matches, so an
    -- edit made during a check is never answered with "not modified".
    ADD COLUMN compared_version     timestamptz NULL,
    -- Overrides of the global retention policy; NULL inherits, 0 disables that limit.
    ADD COLUMN retention_days       integer NULL CHECK (retention_days >= 0),
    ADD COLUMN retention_snapshots  integer NULL CHECK (retention_snapshots >= 0);

CREATE TABLE tags (
    id         uuid PRIMARY KEY,
    name       text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 50),
    colour     text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX tags_name_idx ON tags (lower(name));

CREATE TABLE watch_tags (
    watch_id uuid NOT NULL REFERENCES watches (id) ON DELETE CASCADE,
    tag_id   uuid NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (watch_id, tag_id)
);

CREATE INDEX watch_tags_tag_idx ON watch_tags (tag_id);

CREATE INDEX snapshots_watch_size_idx ON snapshots (watch_id) INCLUDE (size_bytes);
CREATE INDEX changes_watch_size_idx ON changes (watch_id) INCLUDE (size_bytes);

-- Pruning (#165, #166).
CREATE INDEX changes_from_snapshot_idx ON changes (from_snapshot_id);
CREATE INDEX snapshots_errors_idx ON snapshots (fetched_at) WHERE error IS NOT NULL;
CREATE INDEX alert_deliveries_finished_idx ON alert_deliveries (created_at)
    WHERE status IN ('sent', 'dead');

-- Instance settings set through the API, for example the retention policy.
CREATE TABLE settings (
    key        text PRIMARY KEY,
    value      jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Audit trail for destructive and bulk operations. Rows outlive the watch
-- they describe, so there is no foreign key. Auth (Epic 6) adds the actor.
CREATE TABLE audit_entries (
    id          uuid PRIMARY KEY,
    action      text NOT NULL,
    target_type text NOT NULL,
    target_id   uuid NULL,
    details     jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(details) = 'object'),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX audit_entries_created_idx ON audit_entries (created_at DESC, id DESC);

-- Import runs and their reports (#176), dry runs included.
CREATE TABLE import_jobs (
    id              uuid PRIMARY KEY,
    source          text NOT NULL CHECK (source IN ('lookout', 'changedetection', 'bulk')),
    dry_run         boolean NOT NULL,
    conflict_policy text NOT NULL CHECK (conflict_policy IN ('skip', 'rename', 'overwrite')),
    summary         jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(summary) = 'object'),
    -- {warnings: [...], items: [{kind, index, name, url, status, action, reasons, id}]}
    report          jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(report) = 'object'),
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX import_jobs_created_idx ON import_jobs (created_at DESC, id DESC);
