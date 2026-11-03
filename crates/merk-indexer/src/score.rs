//! Epoch scoring: Postgres events → merk-core records → Merkle root.

use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Context, Result};
use merk_core::merkle::{price_leaf, record_leaf, Tree};
use merk_core::prices::derive_from_fills;
use merk_core::{
    fixed::normalize, score_wallet, Address, Direction, Event, EventKey, Fill, ScoreParams,
    Transfer, WalletRecord, SPEC_VERSION,
};
use ruint::aliases::U256;
use serde_json::{json, Value};
use tokio_postgres::Client;

/// Chain-specific inputs declared by the spec for Robinhood Chain (v0 §3).
pub struct ChainInputs {
    pub chain_id: u64,
    /// USD quote asset, fixed at 1 USD.
    pub quote: Address,
    /// Tokens used to bridge prices when no direct quote pair traded.
    pub bridges: Vec<Address>,
}

impl ChainInputs {
    pub fn robinhood() -> Self {
        ChainInputs {
            chain_id: merk_core::ROBINHOOD_CHAIN_ID,
            // USDG (Paxos), 6 decimals
            quote: Address::from_hex("0x5fc5360d0400a0fd4f2af552add042d716f1d168").unwrap(),
            // WETH
            bridges: vec![Address::from_hex("0x0bd7d308f8e1639fab988df18a8011f41eacad73").unwrap()],
        }
    }
}

/// Result of scoring one epoch.
pub struct EpochOutput {
    pub epoch: u64,
    pub root: [u8; 32],
    pub records: Vec<WalletRecord>,
    pub price_points: usize,
    pub skipped_events: usize,
}

fn addr(b: Vec<u8>) -> Result<Address> {
    Ok(Address(
        b.try_into()
            .map_err(|_| anyhow::anyhow!("bad address length"))?,
    ))
}

fn amount(raw: &str, decimals: Option<u8>) -> Option<u128> {
    normalize(U256::from_str_radix(raw, 10).ok()?, decimals?)
}

/// JSON form of a record, matching the MCP/API schema (big integers as strings).
pub fn record_json(r: &WalletRecord) -> Value {
    json!({
        "spec_version": r.spec_version,
        "chain_id": r.chain_id,
        "wallet": r.wallet.to_string(),
        "from_block": r.from_block,
        "to_block": r.to_block,
        "realized_pnl": r.realized_pnl.to_string(),
        "unrealized_pnl": r.unrealized_pnl.to_string(),
        "volume_usd": r.volume_usd.to_string(),
        "untracked_proceeds": r.untracked_proceeds.to_string(),
        "max_drawdown_usd": r.max_drawdown_usd.to_string(),
        "max_drawdown_bps": r.max_drawdown_bps,
        "wins": r.wins,
        "losses": r.losses,
        "fill_count": r.fill_count,
        "unpriced_fills": r.unpriced_fills,
        "first_block": r.first_block,
        "last_block": r.last_block,
        "flags": r.flags,
    })
}

/// Score every wallet that traded in `[from, to]` and persist the epoch.
pub async fn run_epoch(
    db: &mut Client,
    inputs: &ChainInputs,
    epoch: Option<u64>,
    from: Option<u64>,
    to: u64,
) -> Result<EpochOutput> {
    let last = db
        .query_opt(
            "SELECT epoch, to_block FROM roots ORDER BY epoch DESC LIMIT 1",
            &[],
        )
        .await?
        .map(|r| (r.get::<_, i64>(0) as u64, r.get::<_, i64>(1) as u64));
    let epoch = epoch.unwrap_or(last.map_or(0, |(e, _)| e + 1));
    let from = match (from, last) {
        (Some(f), _) => f,
        (None, Some((_, t))) => t + 1,
        (None, None) => db
            .query_one("SELECT COALESCE(MIN(number), 0) FROM blocks", &[])
            .await?
            .get::<_, i64>(0) as u64,
    };
    if to < from {
        bail!("empty range {from}..={to}");
    }

    let indexed: i64 = db
        .query_opt(
            "SELECT value FROM indexer_state WHERE key = 'last_indexed_block'",
            &[],
        )
        .await?
        .map_or(-1, |r| r.get(0));
    if (indexed as i128) < to as i128 {
        bail!("indexer has only reached block {indexed}; cannot score to {to}");
    }

    // Decimals.
    let decimals: HashMap<Address, Option<u8>> = db
        .query("SELECT address, decimals FROM tokens", &[])
        .await?
        .into_iter()
        .map(|r| Ok((addr(r.get(0))?, r.get::<_, Option<i16>>(1).map(|d| d as u8))))
        .collect::<Result<_>>()?;
    let dec = |a: &Address| decimals.get(a).copied().flatten();

    let mut skipped = 0usize;
    let mut by_wallet: BTreeMap<Address, Vec<Event>> = BTreeMap::new();
    let mut all_fills: Vec<(Address, Fill)> = Vec::new();

    let to_i = to as i64;
    for r in db
        .query(
            "SELECT f.block, f.tx_index, f.log_index, f.wallet, f.venue, f.sold_token, f.sold_amount::text,
                    f.bought_token, f.bought_amount::text, b.timestamp
             FROM fills f JOIN blocks b ON b.number = f.block
             WHERE f.block <= $1",
            &[&to_i],
        )
        .await
        .context("load fills")?
    {
        let sold_token = addr(r.get(5))?;
        let bought_token = addr(r.get(7))?;
        let (Some(sold_amount), Some(bought_amount)) = (
            amount(r.get::<_, &str>(6), dec(&sold_token)),
            amount(r.get::<_, &str>(8), dec(&bought_token)),
        ) else {
            skipped += 1;
            continue;
        };
        let fill = Fill {
            key: EventKey {
                block: r.get::<_, i64>(0) as u64,
                tx_index: r.get::<_, i32>(1) as u32,
                log_index: r.get::<_, i32>(2) as u32,
            },
            timestamp: r.get::<_, i64>(9) as u64,
            venue: r.get::<_, i16>(4) as u16,
            sold_token,
            sold_amount,
            bought_token,
            bought_amount,
        };
        let wallet = addr(r.get(3))?;
        all_fills.push((wallet, fill.clone()));
        by_wallet.entry(wallet).or_default().push(Event::Fill(fill));
    }

    for r in db
        .query(
            "SELECT t.block, t.tx_index, t.log_index, t.wallet, t.token, t.amount::text, t.direction, b.timestamp
             FROM transfers t JOIN blocks b ON b.number = t.block
             WHERE t.block <= $1",
            &[&to_i],
        )
        .await
        .context("load transfers")?
    {
        let wallet = addr(r.get(3))?;
        // Only wallets that trade need their transfer history.
        let Some(events) = by_wallet.get_mut(&wallet) else { continue };
        let token = addr(r.get(4))?;
        let Some(amount) = amount(r.get::<_, &str>(5), dec(&token)) else {
            skipped += 1;
            continue;
        };
        events.push(Event::Transfer(Transfer {
            key: EventKey {
                block: r.get::<_, i64>(0) as u64,
                tx_index: r.get::<_, i32>(1) as u32,
                log_index: r.get::<_, i32>(2) as u32,
            },
            timestamp: r.get::<_, i64>(7) as u64,
            token,
            amount,
            direction: if r.get::<_, i16>(6) == 0 { Direction::In } else { Direction::Out },
        }));
    }

    all_fills.sort_by_key(|(w, f)| (f.key, *w));
    let prices = derive_from_fills(&all_fills, inputs.quote, &inputs.bridges);

    // Observation marks: first indexed block of each UTC day in the window.
    let from_i = from as i64;
    let marks: Vec<(u64, u64)> = db
        .query(
            "SELECT MIN(number), MIN(timestamp) FROM blocks
             WHERE number BETWEEN $1 AND $2 GROUP BY timestamp / 86400",
            &[&from_i, &to_i],
        )
        .await?
        .iter()
        .map(|r| (r.get::<_, i64>(0) as u64, r.get::<_, i64>(1) as u64))
        .collect();
    let to_timestamp = db
        .query_one(
            "SELECT COALESCE(MAX(timestamp), 0) FROM blocks WHERE number <= $1",
            &[&to_i],
        )
        .await?
        .get::<_, i64>(0) as u64;

    let mut records = Vec::new();
    for (wallet, events) in &by_wallet {
        let traded_in_window = events
            .iter()
            .any(|e| matches!(e, Event::Fill(f) if f.key.block >= from && f.key.block <= to));
        if !traded_in_window {
            continue;
        }
        let params = ScoreParams {
            chain_id: inputs.chain_id,
            wallet: *wallet,
            from_block: from,
            to_block: to,
            to_timestamp,
            quote: [inputs.quote].into(),
            marks: marks.clone(),
        };
        records.push(score_wallet(&params, events, &prices));
    }

    let price_inputs: Vec<_> = prices.points().collect();
    let leaves: Vec<[u8; 32]> = records
        .iter()
        .map(record_leaf)
        .chain(price_inputs.iter().map(price_leaf))
        .collect();
    let tree = Tree::new(leaves);
    let root = tree.root();

    // Persist atomically.
    let tx = db.transaction().await?;
    let epoch_i = epoch as i64;
    tx.execute(
        "INSERT INTO roots (epoch, root, from_block, to_block, spec_version, leaf_count)
         VALUES ($1, $2, $3, $4, $5, $6)",
        &[
            &epoch_i,
            &root.as_slice(),
            &from_i,
            &to_i,
            &(SPEC_VERSION as i32),
            &(tree.len() as i64),
        ],
    )
    .await
    .context("insert root (epoch already scored?)")?;
    let ins = tx
        .prepare("INSERT INTO wallet_records (epoch, wallet, leaf, record, proof) VALUES ($1, $2, $3, $4, $5)")
        .await?;
    for r in &records {
        let leaf = record_leaf(r);
        let proof: Vec<u8> = tree
            .proof(&leaf)
            .context("record leaf missing from its own tree")?
            .concat();
        tx.execute(
            &ins,
            &[
                &epoch_i,
                &r.wallet.0.as_slice(),
                &leaf.as_slice(),
                &record_json(r),
                &proof,
            ],
        )
        .await?;
    }
    let ins = tx
        .prepare(
            "INSERT INTO price_points (token, timestamp, price, source) VALUES ($1, $2, $3::text::numeric, 'onchain-v0')
             ON CONFLICT DO NOTHING",
        )
        .await?;
    for p in &price_inputs {
        tx.execute(
            &ins,
            &[
                &p.token.0.as_slice(),
                &(p.timestamp as i64),
                &p.price.to_string(),
            ],
        )
        .await?;
    }
    tx.commit().await?;

    Ok(EpochOutput {
        epoch,
        root,
        records,
        price_points: price_inputs.len(),
        skipped_events: skipped,
    })
}
