-- Reviewed state per change (#38).

ALTER TABLE changes
    ADD COLUMN reviewed_at timestamptz NULL,
    ADD COLUMN reviewed_by uuid NULL;

-- The review queue lists unreviewed changes newest first.
CREATE INDEX changes_unreviewed_idx ON changes (created_at DESC, id DESC) WHERE reviewed_at IS NULL;
