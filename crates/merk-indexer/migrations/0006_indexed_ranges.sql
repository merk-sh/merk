-- Block ranges fully indexed, kept merged. Scoring an epoch requires the
-- history to be contiguous through its last block, because new wallets'
-- pre-history (spec §5.3) depends on it.
CREATE TABLE IF NOT EXISTS indexed_ranges (
    from_block BIGINT PRIMARY KEY,
    to_block   BIGINT NOT NULL CHECK (to_block >= from_block)
);
