-- Epoch summaries replace per-window records (spec v0 §6, §8).
-- Spec v0 is a draft: previously scored epochs are discarded and rescored.

DROP TABLE IF EXISTS wallet_records;
DELETE FROM roots;
DELETE FROM price_points;

ALTER TABLE roots
    ADD COLUMN IF NOT EXISTS start_ts BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS end_ts BIGINT NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS epoch_seconds INTEGER NOT NULL DEFAULT 3600;

CREATE TABLE IF NOT EXISTS epoch_summaries (
    epoch      BIGINT NOT NULL REFERENCES roots (epoch),
    wallet     BYTEA  NOT NULL,
    leaf       BYTEA  NOT NULL,
    proof      BYTEA  NOT NULL,        -- sibling path, concatenated 32-byte hashes
    summary    JSONB  NOT NULL,
    cum_realized_pnl NUMERIC(78, 0) GENERATED ALWAYS AS ((summary->>'cum_realized_pnl')::numeric) STORED,
    cum_volume_usd   NUMERIC(78, 0) GENERATED ALWAYS AS ((summary->>'cum_volume_usd')::numeric) STORED,
    flags            INTEGER        GENERATED ALWAYS AS ((summary->>'flags')::integer) STORED,
    PRIMARY KEY (epoch, wallet)
);
CREATE INDEX IF NOT EXISTS epoch_summaries_wallet ON epoch_summaries (wallet, epoch DESC);

-- State carried between epochs, so scoring never reloads full history.
CREATE TABLE IF NOT EXISTS wallet_state (
    wallet      BYTEA PRIMARY KEY,
    last_epoch  BIGINT,
    exposed     BOOLEAN NOT NULL,     -- holds a marked non-quote position
    state       JSONB NOT NULL
);
CREATE INDEX IF NOT EXISTS wallet_state_exposed ON wallet_state (exposed) WHERE exposed;

-- Declared corporate actions (spec §5.4), committed in every epoch tree.
CREATE TABLE IF NOT EXISTS corporate_actions (
    token        BYTEA  NOT NULL,
    block        BIGINT NOT NULL,
    numerator    BIGINT NOT NULL CHECK (numerator > 0),
    denominator  BIGINT NOT NULL CHECK (denominator > 0),
    source       TEXT   NOT NULL,
    PRIMARY KEY (token, block)
);

CREATE INDEX IF NOT EXISTS blocks_timestamp ON blocks (timestamp);

INSERT INTO schema_migrations (version) VALUES (3) ON CONFLICT DO NOTHING;
