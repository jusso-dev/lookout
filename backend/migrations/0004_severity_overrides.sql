-- Per-watch severity overrides for defacement signals (#59): rule id to
-- severity, for example {"title_changed": "none", "new_iframe": "high"}.
-- The API validates rule ids and severities.

ALTER TABLE watches
    ADD COLUMN severity_overrides jsonb NOT NULL DEFAULT '{}'
        CHECK (jsonb_typeof(severity_overrides) = 'object');
