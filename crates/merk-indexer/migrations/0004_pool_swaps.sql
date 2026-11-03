-- Pool-level execution per swap transaction: the price samples (spec §3.1).
CREATE TABLE IF NOT EXISTS pool_swaps (
    block          BIGINT   NOT NULL,
    tx_index       INTEGER  NOT NULL,
    log_index      INTEGER  NOT NULL,
    pool           BYTEA    NOT NULL,
    trader         BYTEA    NOT NULL,
    venue          SMALLINT NOT NULL,
    sold_token     BYTEA    NOT NULL,
    sold_amount    NUMERIC(78, 0) NOT NULL,
    bought_token   BYTEA    NOT NULL,
    bought_amount  NUMERIC(78, 0) NOT NULL,
    PRIMARY KEY (block, tx_index, pool)
);

INSERT INTO schema_migrations (version) VALUES (4) ON CONFLICT DO NOTHING;
