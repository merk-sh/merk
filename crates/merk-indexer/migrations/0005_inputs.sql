-- Complete committed inputs per epoch (spec §9.1). Spec v0 is a draft:
-- previously scored epochs are discarded and rescored.
DELETE FROM epoch_summaries;
DELETE FROM wallet_state;
DELETE FROM roots;
DELETE FROM price_points;

CREATE TABLE IF NOT EXISTS epoch_inputs (
    epoch          BIGINT PRIMARY KEY REFERENCES roots (epoch),
    header         JSONB NOT NULL,
    header_proof   BYTEA NOT NULL,
    prices         JSONB NOT NULL,   -- the complete committed price set
    prices_proof   BYTEA NOT NULL,
    actions        JSONB NOT NULL,   -- the complete committed corporate-action set
    actions_proof  BYTEA NOT NULL
);

ALTER TABLE epoch_summaries
    ADD COLUMN IF NOT EXISTS events_leaf  BYTEA NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS events_proof BYTEA NOT NULL DEFAULT '';
