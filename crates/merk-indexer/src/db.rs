//! Postgres persistence.

use anyhow::{Context, Result};
use merk_core::{Address, Direction};
use tokio_postgres::{Client, NoTls, Transaction};

use crate::decode::Decoded;

const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_proofs.sql")),
    (3, include_str!("../migrations/0003_epochs.sql")),
    (4, include_str!("../migrations/0004_pool_swaps.sql")),
    (5, include_str!("../migrations/0005_inputs.sql")),
    (6, include_str!("../migrations/0006_indexed_ranges.sql")),
    (7, include_str!("../migrations/0007_summary_state.sql")),
];

/// Cursor key: last block fully indexed.
pub const CURSOR: &str = "last_indexed_block";

pub async fn connect(url: &str) -> Result<Client> {
    let (client, conn) = tokio_postgres::connect(url, NoTls)
        .await
        .context("connect to postgres")?;
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::error!(error = %e, "postgres connection closed");
        }
    });
    Ok(client)
}

/// Apply pending migrations in order. Each runs once, in its own transaction,
/// and is recorded in `schema_migrations`.
pub async fn migrate(db: &mut Client) -> Result<()> {
    db.batch_execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version INTEGER PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    )
    .await?;
    for (version, sql) in MIGRATIONS {
        let done = db
            .query_opt(
                "SELECT 1 FROM schema_migrations WHERE version = $1",
                &[version],
            )
            .await?
            .is_some();
        if done {
            continue;
        }
        let tx = db.transaction().await?;
        tx.batch_execute(sql)
            .await
            .with_context(|| format!("migration {version}"))?;
        tx.execute(
            "INSERT INTO schema_migrations (version) VALUES ($1) ON CONFLICT DO NOTHING",
            &[version],
        )
        .await?;
        tx.commit().await?;
        tracing::info!(version, "migration applied");
    }
    Ok(())
}

pub async fn cursor(db: &Client) -> Result<Option<u64>> {
    let row = db
        .query_opt("SELECT value FROM indexer_state WHERE key = $1", &[&CURSOR])
        .await?;
    Ok(row.map(|r| r.get::<_, i64>(0) as u64))
}

/// Advance the cursor. It never moves backwards, so backfilling an older
/// range does not disturb a running tail.
pub async fn set_cursor(tx: &Transaction<'_>, block: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO indexer_state (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = GREATEST(indexer_state.value, EXCLUDED.value)",
        &[&CURSOR, &(block as i64)],
    )
    .await?;
    Ok(())
}

/// Record `[from, to]` as indexed, merging with overlapping or adjacent ranges.
pub async fn add_indexed_range(tx: &Transaction<'_>, from: u64, to: u64) -> Result<()> {
    let (mut lo, mut hi) = (from as i64, to as i64);
    let rows = tx
        .query(
            "DELETE FROM indexed_ranges WHERE from_block <= $2 + 1 AND to_block >= $1 - 1
             RETURNING from_block, to_block",
            &[&lo, &hi],
        )
        .await?;
    for r in rows {
        lo = lo.min(r.get(0));
        hi = hi.max(r.get(1));
    }
    tx.execute(
        "INSERT INTO indexed_ranges (from_block, to_block) VALUES ($1, $2)",
        &[&lo, &hi],
    )
    .await?;
    Ok(())
}

/// The contiguous indexed range containing `block`, if any.
pub async fn indexed_range_containing(
    db: &impl tokio_postgres::GenericClient,
    block: u64,
) -> Result<Option<(u64, u64)>> {
    let row = db
        .query_opt(
            "SELECT from_block, to_block FROM indexed_ranges WHERE from_block <= $1 AND to_block >= $1",
            &[&(block as i64)],
        )
        .await?;
    Ok(row.map(|r| (r.get::<_, i64>(0) as u64, r.get::<_, i64>(1) as u64)))
}

pub async fn insert_block(
    tx: &Transaction<'_>,
    number: u64,
    hash: &[u8],
    timestamp: u64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO blocks (number, hash, timestamp) VALUES ($1, $2, $3)
         ON CONFLICT (number) DO NOTHING",
        &[&(number as i64), &hash, &(timestamp as i64)],
    )
    .await?;
    Ok(())
}

/// Stored `(number, hash, timestamp)` for blocks in `[from, to]`.
pub async fn blocks_in(db: &Client, from: u64, to: u64) -> Result<Vec<(u64, String, u64)>> {
    let rows = db
        .query(
            "SELECT number, hash, timestamp FROM blocks WHERE number BETWEEN $1 AND $2 AND timestamp > 0",
            &[&(from as i64), &(to as i64)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let hash: Vec<u8> = r.get(1);
            (
                r.get::<_, i64>(0) as u64,
                format!("0x{}", hex::encode(hash)),
                r.get::<_, i64>(2) as u64,
            )
        })
        .collect())
}

pub async fn known_tokens(db: &Client) -> Result<std::collections::HashSet<Address>> {
    let rows = db.query("SELECT address FROM tokens", &[]).await?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let b: Vec<u8> = r.get(0);
            b.try_into().ok().map(Address)
        })
        .collect())
}

pub async fn insert_token(db: &Client, token: &Address, decimals: Option<u8>) -> Result<()> {
    db.execute(
        "INSERT INTO tokens (address, decimals) VALUES ($1, $2) ON CONFLICT (address) DO NOTHING",
        &[&token.0.as_slice(), &decimals.map(i16::from)],
    )
    .await?;
    Ok(())
}

fn tx_hash_bytes(h: &str) -> Vec<u8> {
    hex::decode(h.trim_start_matches("0x")).unwrap_or_default()
}

pub async fn insert_decoded(tx: &Transaction<'_>, d: &Decoded) -> Result<()> {
    let fill = tx
        .prepare(
            "INSERT INTO fills (block, tx_index, log_index, wallet, tx_hash, venue,
                                sold_token, sold_amount, bought_token, bought_amount)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::numeric, $9, $10::text::numeric)
             ON CONFLICT DO NOTHING",
        )
        .await?;
    for f in &d.fills {
        tx.execute(
            &fill,
            &[
                &(f.key.block as i64),
                &(f.key.tx_index as i32),
                &(f.key.log_index as i32),
                &f.wallet.0.as_slice(),
                &tx_hash_bytes(&f.tx_hash),
                &(f.venue as i16),
                &f.sold_token.0.as_slice(),
                &f.sold_amount.to_string(),
                &f.bought_token.0.as_slice(),
                &f.bought_amount.to_string(),
            ],
        )
        .await?;
    }

    let swap = tx
        .prepare(
            "INSERT INTO pool_swaps (block, tx_index, log_index, pool, trader, venue,
                                     sold_token, sold_amount, bought_token, bought_amount)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::numeric, $9, $10::text::numeric)
             ON CONFLICT DO NOTHING",
        )
        .await?;
    for p in &d.pool_swaps {
        tx.execute(
            &swap,
            &[
                &(p.key.block as i64),
                &(p.key.tx_index as i32),
                &(p.key.log_index as i32),
                &p.pool.0.as_slice(),
                &p.trader.0.as_slice(),
                &(p.venue as i16),
                &p.sold_token.0.as_slice(),
                &p.sold_amount.to_string(),
                &p.bought_token.0.as_slice(),
                &p.bought_amount.to_string(),
            ],
        )
        .await?;
    }

    let transfer = tx
        .prepare(
            "INSERT INTO transfers (block, tx_index, log_index, wallet, token, tx_hash, amount, direction)
             VALUES ($1, $2, $3, $4, $5, $6, $7::text::numeric, $8)
             ON CONFLICT DO NOTHING",
        )
        .await?;
    for t in &d.transfers {
        let dir: i16 = match t.direction {
            Direction::In => 0,
            Direction::Out => 1,
        };
        tx.execute(
            &transfer,
            &[
                &(t.key.block as i64),
                &(t.key.tx_index as i32),
                &(t.key.log_index as i32),
                &t.wallet.0.as_slice(),
                &t.token.0.as_slice(),
                &tx_hash_bytes(&t.tx_hash),
                &t.amount.to_string(),
                &dir,
            ],
        )
        .await?;
    }
    Ok(())
}
