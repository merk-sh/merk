-- Carried state after each summary, so any summary can be re-derived from
-- its prior (stage 1 proof inputs, audits).
ALTER TABLE epoch_summaries ADD COLUMN IF NOT EXISTS state JSONB;
