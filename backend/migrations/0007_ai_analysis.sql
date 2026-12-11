-- AI change analysis (Epic 5). Advisory only: nothing here feeds severity
-- or alerting. `ai_summary` and `ai_verdict` already exist from 0001.

ALTER TABLE watches
    ADD COLUMN ai_enabled boolean NOT NULL DEFAULT false;

-- ai_status: NULL (not requested), pending (queued or running), done,
-- failed (provider error; ai_error says why), budget_exhausted.
ALTER TABLE changes
    ADD COLUMN ai_status          text NULL
        CHECK (ai_status IN ('pending', 'done', 'failed', 'budget_exhausted')),
    ADD COLUMN ai_confidence      real NULL CHECK (ai_confidence BETWEEN 0 AND 1),
    ADD COLUMN ai_reasons         jsonb NULL CHECK (jsonb_typeof(ai_reasons) = 'array'),
    ADD COLUMN ai_model           text NULL,
    ADD COLUMN ai_prompt_version  text NULL,
    ADD COLUMN ai_latency_ms      integer NULL,
    ADD COLUMN ai_tokens_in       integer NULL,
    ADD COLUMN ai_tokens_out      integer NULL,
    ADD COLUMN ai_error           text NULL,
    ADD COLUMN ai_analysed_at     timestamptz NULL,
    -- Queue bookkeeping: when a pending row may next be claimed (a claim
    -- pushes it forward by a lease) and which claim may write the result.
    ADD COLUMN ai_next_attempt_at timestamptz NULL,
    ADD COLUMN ai_claim           uuid NULL,
    ADD CONSTRAINT changes_ai_verdict_check
        CHECK (ai_verdict IN ('likely_defacement', 'benign_churn', 'uncertain'));

CREATE INDEX changes_ai_pending_idx ON changes (ai_next_attempt_at) WHERE ai_status = 'pending';

-- Instance-wide provider calls and tokens per UTC day, for the daily budget.
CREATE TABLE ai_usage (
    day    date PRIMARY KEY,
    calls  integer NOT NULL DEFAULT 0 CHECK (calls >= 0),
    tokens bigint NOT NULL DEFAULT 0 CHECK (tokens >= 0)
);
