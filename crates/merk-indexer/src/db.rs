//! Postgres persistence.

use anyhow::{Context, Result};
use merk_core::{Address, Direction};
use tokio_postgres::{Client, NoTls, Transaction};

use crate::decode::Decoded;

const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_proofs.sql")),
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

pub async fn migrate(db: &Client) -> Result<()> {
    for (version, sql) in MIGRATIONS {
        db.batch_execute(sql)
            .await
            .with_context(|| format!("migration {version}"))?;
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

pub async fn set_cursor(tx: &Transaction<'_>, block: u64) -> Result<()> {
    tx.execute(
        "INSERT INTO indexer_state (key, value) VALUES ($1, $2)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        &[&CURSOR, &(block as i64)],
    )
    .await?;
    Ok(())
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
