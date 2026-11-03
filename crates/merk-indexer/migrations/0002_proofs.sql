-- Merkle paths are computed once at scoring time (by merk-core) and served
-- as stored, so there is a single authoritative tree implementation.
-- `proof` is the sibling path as concatenated 32-byte hashes, leaf to root.
ALTER TABLE wallet_records ADD COLUMN IF NOT EXISTS proof BYTEA NOT NULL DEFAULT '';

-- Sort/filter keys for leaderboards, derived from the record itself.
ALTER TABLE wallet_records
    ADD COLUMN IF NOT EXISTS realized_pnl NUMERIC(78, 0)
        GENERATED ALWAYS AS ((record->>'realized_pnl')::numeric) STORED,
    ADD COLUMN IF NOT EXISTS volume_usd NUMERIC(78, 0)
        GENERATED ALWAYS AS ((record->>'volume_usd')::numeric) STORED,
    ADD COLUMN IF NOT EXISTS flags INTEGER
        GENERATED ALWAYS AS ((record->>'flags')::integer) STORED;

CREATE INDEX IF NOT EXISTS wallet_records_rank ON wallet_records (epoch, realized_pnl DESC);
CREATE INDEX IF NOT EXISTS wallet_records_wallet ON wallet_records (wallet, epoch DESC);

INSERT INTO schema_migrations (version) VALUES (2) ON CONFLICT DO NOTHING;
