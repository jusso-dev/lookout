-- Zstd compression (#168), object storage offload (#171), and RSS/Atom + PDF
-- extract modes (#210, #211).

-- 1. Snapshots: transparent zstd compression and object-store offload.
--    Existing rows stay `body_encoding = 'plain'` and are compressed lazily.
ALTER TABLE snapshots
    ADD COLUMN body_encoding   text NOT NULL DEFAULT 'plain'
                               CHECK (body_encoding IN ('plain', 'zstd')),
    ADD COLUMN body_compressed bytea NULL,
    ADD COLUMN body_ref        text NULL CHECK (char_length(body_ref) <= 512),
    ADD COLUMN body_ref_bytes  integer NOT NULL DEFAULT 0 CHECK (body_ref_bytes >= 0);

-- Drop the original `(content_hash IS NULL) = (body IS NULL)` check so
-- compressed and offloaded rows can store their payload outside `body`.
DO $$
DECLARE
    c record;
BEGIN
    FOR c IN
        SELECT conname
        FROM pg_constraint
        WHERE conrelid = 'snapshots'::regclass
          AND contype = 'c'
          AND pg_get_constraintdef(oid) LIKE '%content_hash%'
          AND pg_get_constraintdef(oid) LIKE '%body%'
    LOOP
        EXECUTE format('ALTER TABLE snapshots DROP CONSTRAINT %I', c.conname);
    END LOOP;
END $$;

ALTER TABLE snapshots
    ADD CONSTRAINT snapshots_body_storage_check CHECK (
        (content_hash IS NULL
            AND body IS NULL
            AND body_compressed IS NULL
            AND body_ref IS NULL
            AND body_ref_bytes = 0)
        OR (content_hash IS NOT NULL
            AND body_ref IS NOT NULL
            AND body IS NULL
            AND body_compressed IS NULL)
        OR (content_hash IS NOT NULL
            AND body_ref IS NULL
            AND body_encoding = 'plain'
            AND body IS NOT NULL
            AND body_compressed IS NULL
            AND body_ref_bytes = 0)
        OR (content_hash IS NOT NULL
            AND body_ref IS NULL
            AND body_encoding = 'zstd'
            AND body IS NULL
            AND body_compressed IS NOT NULL
            AND body_ref_bytes = 0)
    );

DROP INDEX snapshots_watch_size_idx;
ALTER TABLE snapshots DROP COLUMN size_bytes;
ALTER TABLE snapshots
    ADD COLUMN size_bytes integer GENERATED ALWAYS AS (
        COALESCE(octet_length(body), 0)
        + COALESCE(octet_length(body_compressed), 0)
        + body_ref_bytes
        + COALESCE(octet_length(error), 0)
    ) STORED;
CREATE INDEX snapshots_watch_size_idx ON snapshots (watch_id) INCLUDE (size_bytes);

-- Lets lazy background compression find uncompressed rows without a full scan.
CREATE INDEX snapshots_plain_body_idx ON snapshots (id)
    WHERE body_encoding = 'plain' AND body IS NOT NULL AND body_ref IS NULL;

-- 2. Changes: transparent zstd compression for diffs.
--    Existing rows stay `diff_encoding = 'plain'` and are compressed lazily.
ALTER TABLE changes
    ADD COLUMN diff_encoding   text NOT NULL DEFAULT 'plain'
                               CHECK (diff_encoding IN ('plain', 'zstd')),
    ADD COLUMN diff_compressed bytea NULL;

ALTER TABLE changes ALTER COLUMN diff DROP NOT NULL;

ALTER TABLE changes
    ADD CONSTRAINT changes_diff_storage_check CHECK (
        (diff_encoding = 'plain' AND diff IS NOT NULL AND diff_compressed IS NULL)
        OR (diff_encoding = 'zstd' AND diff IS NULL AND diff_compressed IS NOT NULL)
    );

DROP INDEX changes_watch_size_idx;
ALTER TABLE changes DROP COLUMN size_bytes;
ALTER TABLE changes
    ADD COLUMN size_bytes integer GENERATED ALWAYS AS (
        COALESCE(octet_length(diff), 0) + COALESCE(octet_length(diff_compressed), 0)
    ) STORED;
CREATE INDEX changes_watch_size_idx ON changes (watch_id) INCLUDE (size_bytes);

CREATE INDEX changes_plain_diff_idx ON changes (id)
    WHERE diff_encoding = 'plain' AND diff IS NOT NULL;

-- 3. Retry queue for object-store deletions when the backend is temporarily
--    unreachable during retention pruning or watch hard-delete.
CREATE TABLE pending_object_deletes (
    key        text PRIMARY KEY CHECK (char_length(key) BETWEEN 1 AND 512),
    attempts   integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    last_error text NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- 4. Watches: add RSS/Atom feed mode (#210) and PDF text extraction mode (#211).
DO $$
DECLARE
    c record;
BEGIN
    FOR c IN
        SELECT conname
        FROM pg_constraint
        WHERE conrelid = 'watches'::regclass
          AND contype = 'c'
          AND pg_get_constraintdef(oid) LIKE '%extract_mode%'
    LOOP
        EXECUTE format('ALTER TABLE watches DROP CONSTRAINT %I', c.conname);
    END LOOP;
END $$;

ALTER TABLE watches
    ADD CONSTRAINT watches_extract_mode_check
        CHECK (extract_mode IN ('html', 'text', 'json', 'feed', 'pdf'));
