-- Allow Microsoft Teams and Discord alert channel kinds (#52).

ALTER TABLE alert_channels
    DROP CONSTRAINT IF EXISTS alert_channels_kind_check;

ALTER TABLE alert_channels
    ADD CONSTRAINT alert_channels_kind_check
    CHECK (kind IN ('webhook', 'slack', 'teams', 'discord', 'email'));
