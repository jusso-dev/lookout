-- Visual and screenshot comparison (Epic 8: #96-#104).

-- 1. Watches: browser render configuration and last degraded/fallback reason.
ALTER TABLE watches
    ADD COLUMN render_mode text NOT NULL DEFAULT 'http'
        CHECK (render_mode IN ('http', 'browser')),
    ADD COLUMN viewport_width integer NOT NULL DEFAULT 1280
        CHECK (viewport_width BETWEEN 320 AND 3840),
    ADD COLUMN viewport_height integer NOT NULL DEFAULT 800
        CHECK (viewport_height BETWEEN 240 AND 2160),
    ADD COLUMN wait_until text NOT NULL DEFAULT 'networkidle'
        CHECK (wait_until IN ('load', 'domcontentloaded', 'networkidle')),
    ADD COLUMN visual_threshold_pct real NOT NULL DEFAULT 1.0
        CHECK (visual_threshold_pct >= 0.0 AND visual_threshold_pct <= 100.0),
    ADD COLUMN mask_selectors text[] NOT NULL DEFAULT '{}',
    ADD COLUMN last_render_fallback_reason text NULL
        CHECK (char_length(last_render_fallback_reason) <= 512);

-- 2. Snapshots: render mode actually used, screenshot object reference and
--    optional fallback reason when browser rendering degraded to plain HTTP.
ALTER TABLE snapshots
    ADD COLUMN render_mode text NOT NULL DEFAULT 'http'
        CHECK (render_mode IN ('http', 'browser')),
    ADD COLUMN screenshot_ref text NULL
        CHECK (char_length(screenshot_ref) <= 512),
    ADD COLUMN screenshot_bytes integer NOT NULL DEFAULT 0
        CHECK (screenshot_bytes >= 0),
    ADD COLUMN render_fallback_reason text NULL
        CHECK (char_length(render_fallback_reason) <= 512);

DROP INDEX snapshots_watch_size_idx;
ALTER TABLE snapshots DROP COLUMN size_bytes;
ALTER TABLE snapshots
    ADD COLUMN size_bytes integer GENERATED ALWAYS AS (
        COALESCE(octet_length(body), 0)
        + COALESCE(octet_length(body_compressed), 0)
        + body_ref_bytes
        + screenshot_bytes
        + COALESCE(octet_length(error), 0)
    ) STORED;
CREATE INDEX snapshots_watch_size_idx ON snapshots (watch_id) INCLUDE (size_bytes);

-- 3. Changes: visual diff object reference and percentage of changed pixels.
ALTER TABLE changes
    ADD COLUMN visual_diff_ref text NULL
        CHECK (char_length(visual_diff_ref) <= 512),
    ADD COLUMN visual_diff_bytes integer NOT NULL DEFAULT 0
        CHECK (visual_diff_bytes >= 0),
    ADD COLUMN visual_change_pct real NULL
        CHECK (visual_change_pct IS NULL OR (visual_change_pct >= 0.0 AND visual_change_pct <= 100.0));

DROP INDEX changes_watch_size_idx;
ALTER TABLE changes DROP COLUMN size_bytes;
ALTER TABLE changes
    ADD COLUMN size_bytes integer GENERATED ALWAYS AS (
        COALESCE(octet_length(diff), 0)
        + COALESCE(octet_length(diff_compressed), 0)
        + visual_diff_bytes
    ) STORED;
CREATE INDEX changes_watch_size_idx ON changes (watch_id) INCLUDE (size_bytes);
