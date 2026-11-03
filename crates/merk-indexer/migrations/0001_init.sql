-- Merk canonical history. Amounts are raw token units (NUMERIC(78,0) fits
-- uint256); normalization to 18 decimals happens in merk-core at scoring time.

CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    applied_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS indexer_state (
    key    TEXT PRIMARY KEY,
    value  BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS blocks (
    number     BIGINT PRIMARY KEY,
    hash       BYTEA  NOT NULL,
    timestamp  BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS tokens (
    address   BYTEA PRIMARY KEY,
    decimals  SMALLINT,          -- NULL: decimals() failed; token is unscorable
    symbol    TEXT
);

CREATE TABLE IF NOT EXISTS fills (
    block          BIGINT   NOT NULL,
    tx_index       INTEGER  NOT NULL,
    log_index      INTEGER  NOT NULL,
    wallet         BYTEA    NOT NULL,
    tx_hash        BYTEA    NOT NULL,
    venue          SMALLINT NOT NULL,
    sold_token     BYTEA    NOT NULL,
    sold_amount    NUMERIC(78, 0) NOT NULL,
    bought_token   BYTEA    NOT NULL,
    bought_amount  NUMERIC(78, 0) NOT NULL,
    PRIMARY KEY (block, tx_index, log_index, wallet)
);
CREATE INDEX IF NOT EXISTS fills_wallet ON fills (wallet, block);

CREATE TABLE IF NOT EXISTS transfers (
    block      BIGINT   NOT NULL,
    tx_index   INTEGER  NOT NULL,
    log_index  INTEGER  NOT NULL,
    wallet     BYTEA    NOT NULL,
    token      BYTEA    NOT NULL,
    tx_hash    BYTEA    NOT NULL,
    amount     NUMERIC(78, 0) NOT NULL,
    direction  SMALLINT NOT NULL,       -- 0 = in, 1 = out
    PRIMARY KEY (block, tx_index, log_index, wallet, token)
);
CREATE INDEX IF NOT EXISTS transfers_wallet ON transfers (wallet, block);

-- Declared price inputs (spec §3). USD per whole token, 18 decimals.
CREATE TABLE IF NOT EXISTS price_points (
    token      BYTEA  NOT NULL,
    timestamp  BIGINT NOT NULL,
    price      NUMERIC(78, 0) NOT NULL,
    source     TEXT   NOT NULL,
    PRIMARY KEY (token, timestamp)
);

-- Committed epochs (spec §9).
CREATE TABLE IF NOT EXISTS roots (
    epoch         BIGINT  PRIMARY KEY,
    root          BYTEA   NOT NULL,
    from_block    BIGINT  NOT NULL,
    to_block      BIGINT  NOT NULL,
    spec_version  INTEGER NOT NULL,
    leaf_count    BIGINT  NOT NULL,
    commit_tx     BYTEA,                -- NULL until posted on-chain
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS wallet_records (
    epoch    BIGINT NOT NULL REFERENCES roots (epoch),
    wallet   BYTEA  NOT NULL,
    leaf     BYTEA  NOT NULL,
    record   JSONB  NOT NULL,
    PRIMARY KEY (epoch, wallet)
);

INSERT INTO schema_migrations (version) VALUES (1) ON CONFLICT DO NOTHING;
