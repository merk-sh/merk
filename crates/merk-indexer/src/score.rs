//! Incremental epoch scoring (spec v0 §6).
//!
//! Each run scores exactly one epoch: the next `epoch_seconds` of chain time
//! after the last committed epoch. Only that epoch's events are loaded, plus
//! carried state for wallets that already have it. Nothing reloads the full
//! history.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{bail, ensure, Context, Result};
use merk_core::inputs::{
    action_set_leaf, canonical_actions, canonical_events, canonical_prices, events_leaf,
    header_leaf, price_book, price_set_leaf,
};
use merk_core::ledger::Position;
use merk_core::merkle::{summary_leaf, Tree};
use merk_core::prices::{derive_from_fills, PRICE_WINDOW};
use merk_core::{
    fixed::normalize, replay, Address, CorporateAction, Direction, EpochHeader, EpochSummary,
    Event, EventKey, Fill, Ledger, PricePoint, Transfer, WalletState, SPEC_VERSION,
};
use ruint::aliases::U256;
use serde_json::{json, Value};
use tokio_postgres::{Client, GenericClient, Row};

/// Canonical epoch length (spec v0 §6.1).
pub const EPOCH_SECONDS: u64 = 3600;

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
    pub from_block: u64,
    pub to_block: u64,
    pub start_ts: u64,
    pub summaries: Vec<EpochSummary>,
    pub new_wallets: usize,
    pub price_points: usize,
    pub skipped_events: usize,
}

pub(crate) fn addr(b: Vec<u8>) -> Result<Address> {
    Ok(Address(
        b.try_into()
            .map_err(|_| anyhow::anyhow!("bad address length"))?,
    ))
}

fn amount(raw: &str, decimals: Option<u8>) -> Option<u128> {
    normalize(U256::from_str_radix(raw, 10).ok()?, decimals?)
}

pub(crate) fn i128s(v: &Value) -> Result<i128> {
    v.as_str()
        .context("expected string")?
        .parse()
        .context("bad integer")
}
pub(crate) fn u128s(v: &Value) -> Result<u128> {
    v.as_str()
        .context("expected string")?
        .parse()
        .context("bad integer")
}
pub(crate) fn u64n(v: &Value) -> Result<u64> {
    v.as_u64().context("expected integer")
}

/// JSON form of a summary, matching the API/MCP schema (big integers as strings).
pub fn summary_json(s: &EpochSummary) -> Value {
    json!({
        "spec_version": s.spec_version,
        "chain_id": s.chain_id,
        "wallet": s.wallet.to_string(),
        "epoch": s.epoch,
        "prev_epoch": s.prev_epoch,
        "first_block": s.first_block,
        "last_block": s.last_block,
        "cum_realized_pnl": s.cum_realized_pnl.to_string(),
        "cum_volume_usd": s.cum_volume_usd.to_string(),
        "cum_untracked_proceeds": s.cum_untracked_proceeds.to_string(),
        "cum_wins": s.cum_wins,
        "cum_losses": s.cum_losses,
        "cum_fills": s.cum_fills,
        "cum_unpriced_fills": s.cum_unpriced_fills,
        "unrealized_pnl": s.unrealized_pnl.to_string(),
        "open_level": s.open_level.to_string(),
        "close_level": s.close_level.to_string(),
        "high_level": s.high_level.to_string(),
        "low_level": s.low_level.to_string(),
        "intra_drawdown": s.intra_drawdown.to_string(),
        "capital_max": s.capital_max.to_string(),
        "all_peak_level": s.all_peak_level.to_string(),
        "all_max_drawdown": s.all_max_drawdown.to_string(),
        "all_max_capital": s.all_max_capital.to_string(),
        "flags": s.flags,
        "state_hash": format!("0x{}", hex::encode(s.state_hash)),
    })
}

/// JSON form of an epoch header.
pub fn header_json(h: &EpochHeader) -> Value {
    json!({
        "spec_version": h.spec_version,
        "chain_id": h.chain_id,
        "epoch": h.epoch,
        "from_block": h.from_block,
        "to_block": h.to_block,
        "start_ts": h.start_ts,
        "end_ts": h.end_ts,
        "quote": h.quote.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
        "bridges": h.bridges.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
    })
}

/// JSON form of a committed price set: `[token, timestamp, price]` rows.
pub fn prices_json(points: &[PricePoint]) -> Value {
    Value::Array(
        points
            .iter()
            .map(|p| json!([p.token.to_string(), p.timestamp, p.price.to_string()]))
            .collect(),
    )
}

/// JSON form of a committed action set: `[token, block, numerator, denominator]` rows.
pub fn actions_json(actions: &[CorporateAction]) -> Value {
    Value::Array(
        actions
            .iter()
            .map(|a| json!([a.token.to_string(), a.block, a.numerator, a.denominator]))
            .collect(),
    )
}

/// Persisted form of carried state.
pub fn state_json(s: &WalletState) -> Value {
    let positions: Vec<Value> = s
        .ledger
        .positions()
        .map(|(t, p)| {
            json!([
                t.to_string(),
                p.tracked_qty.to_string(),
                p.tracked_cost.to_string(),
                p.untracked_qty.to_string()
            ])
        })
        .collect();
    json!({
        "positions": positions,
        "realized_pnl": s.ledger.realized_pnl.to_string(),
        "untracked_proceeds": s.ledger.untracked_proceeds.to_string(),
        "inventory_deficit": s.ledger.inventory_deficit,
        "cum_volume_usd": s.cum_volume_usd.to_string(),
        "cum_wins": s.cum_wins,
        "cum_losses": s.cum_losses,
        "cum_fills": s.cum_fills,
        "cum_unpriced_fills": s.cum_unpriced_fills,
        "close_level": s.close_level.to_string(),
        "peak_level": s.peak_level.to_string(),
        "max_drawdown": s.max_drawdown.to_string(),
        "max_capital": s.max_capital.to_string(),
        "first_block": s.first_block,
        "last_block": s.last_block,
        "last_epoch": s.last_epoch,
        "through_block": s.through_block,
    })
}

pub fn state_from_json(v: &Value) -> Result<WalletState> {
    let mut positions = Vec::new();
    for p in v["positions"].as_array().context("positions")? {
        let token = Address::from_hex(p[0].as_str().context("token")?).context("token")?;
        positions.push((
            token,
            Position {
                tracked_qty: u128s(&p[1])?,
                tracked_cost: u128s(&p[2])?,
                untracked_qty: u128s(&p[3])?,
            },
        ));
    }
    Ok(WalletState {
        ledger: Ledger::from_parts(
            positions,
            i128s(&v["realized_pnl"])?,
            u128s(&v["untracked_proceeds"])?,
            v["inventory_deficit"]
                .as_bool()
                .context("inventory_deficit")?,
        ),
        cum_volume_usd: u128s(&v["cum_volume_usd"])?,
        cum_wins: u64n(&v["cum_wins"])?,
        cum_losses: u64n(&v["cum_losses"])?,
        cum_fills: u64n(&v["cum_fills"])?,
        cum_unpriced_fills: u64n(&v["cum_unpriced_fills"])?,
        close_level: i128s(&v["close_level"])?,
        peak_level: i128s(&v["peak_level"])?,
        max_drawdown: u128s(&v["max_drawdown"])?,
        max_capital: u128s(&v["max_capital"])?,
        first_block: u64n(&v["first_block"])?,
        last_block: u64n(&v["last_block"])?,
        last_epoch: v["last_epoch"].as_u64(),
        through_block: u64n(&v["through_block"])?,
    })
}

pub(crate) struct Decimals(HashMap<Address, Option<u8>>);

impl Decimals {
    pub(crate) async fn load(db: &impl GenericClient) -> Result<Self> {
        let rows = db
            .query("SELECT address, decimals FROM tokens", &[])
            .await?;
        let mut m = HashMap::new();
        for r in rows {
            m.insert(addr(r.get(0))?, r.get::<_, Option<i16>>(1).map(|d| d as u8));
        }
        Ok(Decimals(m))
    }
    fn get(&self, a: &Address) -> Option<u8> {
        self.0.get(a).copied().flatten()
    }
}

pub(crate) const FILL_COLS: &str =
    "f.block, f.tx_index, f.log_index, f.wallet, f.venue, f.sold_token, \
     f.sold_amount::text, f.bought_token, f.bought_amount::text, b.timestamp";
pub(crate) const TRANSFER_COLS: &str =
    "t.block, t.tx_index, t.log_index, t.wallet, t.token, t.amount::text, \
     t.direction, b.timestamp";

fn key(r: &Row) -> EventKey {
    EventKey {
        block: r.get::<_, i64>(0) as u64,
        tx_index: r.get::<_, i32>(1) as u32,
        log_index: r.get::<_, i32>(2) as u32,
    }
}

/// `(wallet, fill)` or None if a token's decimals are unknown.
pub(crate) fn fill_row(r: &Row, dec: &Decimals) -> Result<Option<(Address, Fill)>> {
    let sold_token = addr(r.get(5))?;
    let bought_token = addr(r.get(7))?;
    let (Some(sold_amount), Some(bought_amount)) = (
        amount(r.get::<_, &str>(6), dec.get(&sold_token)),
        amount(r.get::<_, &str>(8), dec.get(&bought_token)),
    ) else {
        return Ok(None);
    };
    Ok(Some((
        addr(r.get(3))?,
        Fill {
            key: key(r),
            timestamp: r.get::<_, i64>(9) as u64,
            venue: r.get::<_, i16>(4) as u16,
            sold_token,
            sold_amount,
            bought_token,
            bought_amount,
        },
    )))
}

pub(crate) fn transfer_row(r: &Row, dec: &Decimals) -> Result<Option<(Address, Transfer)>> {
    let token = addr(r.get(4))?;
    let Some(amount) = amount(r.get::<_, &str>(5), dec.get(&token)) else {
        return Ok(None);
    };
    Ok(Some((
        addr(r.get(3))?,
        Transfer {
            key: key(r),
            timestamp: r.get::<_, i64>(7) as u64,
            token,
            amount,
            direction: if r.get::<_, i16>(6) == 0 {
                Direction::In
            } else {
                Direction::Out
            },
        },
    )))
}

/// Score the next epoch and persist summaries, state and root atomically.
///
/// `epoch_seconds` other than [`EPOCH_SECONDS`] is for testing only.
pub async fn run_epoch(
    db: &mut Client,
    inputs: &ChainInputs,
    epoch_seconds: u64,
    genesis_ts: Option<u64>,
    allow_partial_history: bool,
) -> Result<EpochOutput> {
    ensure!(epoch_seconds > 0, "epoch_seconds must be positive");
    let quote: BTreeSet<Address> = [inputs.quote].into();

    // ---- epoch bounds ------------------------------------------------------
    let last = db
        .query_opt(
            "SELECT epoch, to_block, end_ts, epoch_seconds FROM roots ORDER BY epoch DESC LIMIT 1",
            &[],
        )
        .await?;
    let (epoch, start_ts, from_block) = match last {
        Some(r) => {
            ensure!(
                r.get::<_, i32>(3) as u64 == epoch_seconds,
                "epoch length differs from previous epochs ({}s)",
                r.get::<_, i32>(3)
            );
            (
                r.get::<_, i64>(0) as u64 + 1,
                r.get::<_, i64>(2) as u64,
                r.get::<_, i64>(1) as u64 + 1,
            )
        }
        None => {
            let min_ts = db
                .query_one("SELECT MIN(timestamp) FROM blocks", &[])
                .await?
                .get::<_, Option<i64>>(0)
                .context("nothing indexed yet")? as u64;
            // First full period after the earliest indexed block.
            let start = genesis_ts.unwrap_or(min_ts.div_ceil(epoch_seconds) * epoch_seconds);
            let from = db
                .query_one(
                    "SELECT MIN(number) FROM blocks WHERE timestamp >= $1",
                    &[&(start as i64)],
                )
                .await?
                .get::<_, Option<i64>>(0)
                .context("no blocks after genesis")? as u64;
            (0, start, from)
        }
    };
    let end_ts = start_ts + epoch_seconds;
    let close_ts = end_ts - 1;
    // The epoch is complete once some indexed block is at or past its end.
    let next_block = db
        .query_one(
            "SELECT MIN(number) FROM blocks WHERE number >= $1 AND timestamp >= $2",
            &[&(from_block as i64), &(end_ts as i64)],
        )
        .await?
        .get::<_, Option<i64>>(0);
    let Some(next_block) = next_block else {
        bail!("epoch {epoch} ({start_ts}..{end_ts}) is not fully indexed yet");
    };
    let to_block = next_block as u64 - 1;
    ensure!(
        to_block >= from_block,
        "empty block range for epoch {epoch}"
    );
    let (from_i, to_i) = (from_block as i64, to_block as i64);

    // New wallets' pre-history (spec §5.3) is only correct if history is
    // indexed contiguously from the chain's first block through this epoch.
    if !allow_partial_history {
        match crate::db::indexed_range_containing(&*db, to_block).await? {
            Some((lo, _)) if lo <= 1 => {}
            Some((lo, _)) => bail!(
                "history is indexed only from block {lo}; backfill from block 0 before scoring \
                 (or pass --allow-partial-history for development)"
            ),
            None => bail!(
                "epoch {epoch} is not fully indexed yet (block {to_block} not in an indexed range)"
            ),
        }
    }

    let dec = Decimals::load(db).await?;
    let mut skipped = 0usize;

    // ---- this epoch's fills -------------------------------------------------
    let mut epoch_fills: BTreeMap<Address, Vec<Event>> = BTreeMap::new();
    for r in db
        .query(
            &format!(
                "SELECT {FILL_COLS} FROM fills f JOIN blocks b ON b.number = f.block
                 WHERE f.block BETWEEN $1 AND $2"
            ),
            &[&from_i, &to_i],
        )
        .await
        .context("load fills")?
    {
        match fill_row(&r, &dec)? {
            Some((wallet, fill)) => epoch_fills
                .entry(wallet)
                .or_default()
                .push(Event::Fill(fill)),
            None => skipped += 1,
        }
    }

    // ---- prices: pool-level samples from the trailing window (spec §3.1) ---
    let mut samples = Vec::new();
    for r in db
        .query(
            "SELECT p.block, p.tx_index, p.log_index, p.trader, p.venue, p.sold_token, p.sold_amount::text,
                    p.bought_token, p.bought_amount::text, b.timestamp
             FROM pool_swaps p JOIN blocks b ON b.number = p.block
             WHERE p.block <= $1 AND b.timestamp >= $2",
            &[&to_i, &((start_ts.saturating_sub(PRICE_WINDOW)) as i64)],
        )
        .await
        .context("load pool swaps")?
    {
        if let Some(sample) = fill_row(&r, &dec)? {
            samples.push(sample);
        }
    }
    samples.sort_by_key(|(w, f)| (f.key, *w));
    let derived = derive_from_fills(&samples, inputs.quote, &inputs.bridges);

    // ---- this epoch's transfers ---------------------------------------------
    let mut epoch_transfers: BTreeMap<Address, Vec<Event>> = BTreeMap::new();
    for r in db
        .query(
            &format!(
                "SELECT {TRANSFER_COLS} FROM transfers t JOIN blocks b ON b.number = t.block
                 WHERE t.block BETWEEN $1 AND $2"
            ),
            &[&from_i, &to_i],
        )
        .await
        .context("load transfers")?
    {
        match transfer_row(&r, &dec)? {
            Some((w, t)) => epoch_transfers
                .entry(w)
                .or_default()
                .push(Event::Transfer(t)),
            None => skipped += 1,
        }
    }

    // ---- wallets: carried state for anyone exposed or touched -------------
    let touched: Vec<Vec<u8>> = epoch_fills
        .keys()
        .chain(epoch_transfers.keys())
        .map(|a| a.0.to_vec())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut states: BTreeMap<Address, WalletState> = BTreeMap::new();
    for r in db
        .query(
            "SELECT wallet, state FROM wallet_state WHERE exposed OR wallet = ANY($1)",
            &[&touched],
        )
        .await?
    {
        states.insert(addr(r.get(0))?, state_from_json(&r.get(1))?);
    }
    // A wallet's state begins at its first fill (spec §5.3).
    let new_wallets: Vec<Address> = epoch_fills
        .keys()
        .filter(|w| !states.contains_key(w))
        .copied()
        .collect();

    let mut epoch_events = epoch_fills;
    for (w, mut t) in epoch_transfers {
        if states.contains_key(&w) || epoch_events.contains_key(&w) {
            epoch_events.entry(w).or_default().append(&mut t);
        }
    }

    // Carried marks: latest committed price before this epoch for every
    // token a carried wallet holds, so quiet positions keep their valuation.
    let held: BTreeSet<Address> = states
        .values()
        .flat_map(|s| s.ledger.positions().map(|(t, _)| *t).collect::<Vec<_>>())
        .collect();
    // This epoch derives only points inside its own time range; earlier
    // points are taken exactly as earlier epochs committed them.
    let own: Vec<PricePoint> = derived
        .points()
        .filter(|p| p.timestamp >= start_ts && p.timestamp < end_ts)
        .collect();
    let mut book_points = own.clone();
    // Committed points from the trailing lookup window (spec §3 lookup rule).
    for r in db
        .query(
            "SELECT token, timestamp, price::text FROM price_points
             WHERE timestamp >= $1 AND timestamp < $2",
            &[
                &((start_ts.saturating_sub(merk_core::prices::MAX_PRICE_AGE)) as i64),
                &(start_ts as i64),
            ],
        )
        .await?
    {
        book_points.push(PricePoint {
            token: addr(r.get(0))?,
            timestamp: r.get::<_, i64>(1) as u64,
            price: r.get::<_, &str>(2).parse()?,
        });
    }
    let held_v: Vec<Vec<u8>> = held.iter().map(|a| a.0.to_vec()).collect();
    for r in db
        .query(
            "SELECT DISTINCT ON (token) token, timestamp, price::text FROM price_points
             WHERE token = ANY($1) AND timestamp < $2 AND timestamp > 0
             ORDER BY token, timestamp DESC",
            &[&held_v, &(start_ts as i64)],
        )
        .await?
    {
        book_points.push(PricePoint {
            token: addr(r.get(0))?,
            timestamp: r.get::<_, i64>(1) as u64,
            price: r.get::<_, &str>(2).parse()?,
        });
    }

    // ---- new wallets: pre-history transfers (spec §5.3) --------------------
    let mut prehistory: BTreeMap<Address, Vec<Event>> = BTreeMap::new();
    if !new_wallets.is_empty() {
        let nw: Vec<Vec<u8>> = new_wallets.iter().map(|a| a.0.to_vec()).collect();
        for r in db
            .query(
                &format!(
                    "SELECT {TRANSFER_COLS} FROM transfers t JOIN blocks b ON b.number = t.block
                     WHERE t.wallet = ANY($1) AND t.block < $2"
                ),
                &[&nw, &from_i],
            )
            .await?
        {
            match transfer_row(&r, &dec)? {
                Some((w, t)) => prehistory.entry(w).or_default().push(Event::Transfer(t)),
                None => skipped += 1,
            }
        }
        // Prices for pre-history transfers become committed inputs too.
        let tokens: Vec<Vec<u8>> = prehistory
            .values()
            .flatten()
            .filter_map(|e| match e {
                Event::Transfer(t) => Some(t.token.0.to_vec()),
                Event::Fill(_) => None,
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if !tokens.is_empty() {
            for r in db
                .query(
                    "SELECT token, timestamp, price::text FROM price_points
                     WHERE token = ANY($1) AND timestamp > 0 AND timestamp < $2",
                    &[&tokens, &(start_ts as i64)],
                )
                .await?
            {
                book_points.push(PricePoint {
                    token: addr(r.get(0))?,
                    timestamp: r.get::<_, i64>(1) as u64,
                    price: r.get::<_, &str>(2).parse()?,
                });
            }
        }
    }

    let actions = canonical_actions(
        db.query(
            "SELECT token, block, numerator, denominator FROM corporate_actions",
            &[],
        )
        .await?
        .iter()
        .map(|r| {
            Ok(CorporateAction {
                token: addr(r.get(0))?,
                block: r.get::<_, i64>(1) as u64,
                numerator: r.get::<_, i64>(2) as u64,
                denominator: r.get::<_, i64>(3) as u64,
            })
        })
        .collect::<Result<_>>()?,
    );

    // ---- committed inputs (spec §9.1) --------------------------------------
    let header = EpochHeader {
        spec_version: SPEC_VERSION,
        chain_id: inputs.chain_id,
        epoch,
        from_block,
        to_block,
        start_ts,
        end_ts,
        quote: vec![inputs.quote],
        bridges: inputs.bridges.clone(),
    };
    let price_set = canonical_prices(book_points);
    // The book is rebuilt from exactly the committed set, as a verifier would.
    let book = price_book(&header, &price_set);

    // ---- replay every wallet -----------------------------------------------
    for w in &new_wallets {
        states.insert(*w, WalletState::default());
    }
    let mut results: Vec<(EpochSummary, [u8; 32])> = Vec::new();
    for (wallet, state) in states.iter_mut() {
        let mut events = epoch_events.remove(wallet).unwrap_or_default();
        let is_new = new_wallets.binary_search(wallet).is_ok();
        if is_new {
            events.extend(prehistory.remove(wallet).unwrap_or_default());
        }
        let events = canonical_events(events);
        let prior = (!is_new).then(|| state.clone());
        let (next, summary) = replay(prior, &header, *wallet, &events, &book, &actions)
            .map_err(|e| anyhow::anyhow!("replay {wallet}: {e:?}"))?;
        if let Some(s) = summary {
            results.push((s, events_leaf(wallet, epoch, &events)));
            *state = next;
        }
    }

    // ---- commit ------------------------------------------------------------
    let header_l = header_leaf(&header);
    let prices_l = price_set_leaf(&price_set);
    let actions_l = action_set_leaf(&actions);
    let leaves: Vec<[u8; 32]> = [header_l, prices_l, actions_l]
        .into_iter()
        .chain(results.iter().flat_map(|(s, ev)| [summary_leaf(s), *ev]))
        .collect();
    let tree = Tree::new(leaves);
    let root = tree.root();
    let path = |leaf: &[u8; 32]| -> Result<Vec<u8>> {
        Ok(tree
            .proof(leaf)
            .context("leaf missing from its own tree")?
            .concat())
    };

    let tx = db.transaction().await?;
    tx.execute(
        "INSERT INTO roots (epoch, root, from_block, to_block, spec_version, leaf_count, start_ts, end_ts, epoch_seconds)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        &[
            &(epoch as i64),
            &root.as_slice(),
            &from_i,
            &to_i,
            &(SPEC_VERSION as i32),
            &(tree.len() as i64),
            &(start_ts as i64),
            &(end_ts as i64),
            &(epoch_seconds as i32),
        ],
    )
    .await
    .context("insert root")?;
    tx.execute(
        "INSERT INTO epoch_inputs (epoch, header, header_proof, prices, prices_proof, actions, actions_proof)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        &[
            &(epoch as i64),
            &header_json(&header),
            &path(&header_l)?,
            &prices_json(&price_set),
            &path(&prices_l)?,
            &actions_json(&actions),
            &path(&actions_l)?,
        ],
    )
    .await?;
    let ins = tx
        .prepare(
            "INSERT INTO epoch_summaries (epoch, wallet, leaf, proof, summary, events_leaf, events_proof, state)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .await?;
    for (s, ev) in &results {
        let leaf = summary_leaf(s);
        tx.execute(
            &ins,
            &[
                &(epoch as i64),
                &s.wallet.0.as_slice(),
                &leaf.as_slice(),
                &path(&leaf)?,
                &summary_json(s),
                &ev.as_slice(),
                &path(ev)?,
                &state_json(&states[&s.wallet]),
            ],
        )
        .await?;
    }
    let ins = tx
        .prepare(
            "INSERT INTO wallet_state (wallet, last_epoch, exposed, state) VALUES ($1, $2, $3, $4)
             ON CONFLICT (wallet) DO UPDATE SET last_epoch = EXCLUDED.last_epoch,
                 exposed = EXCLUDED.exposed, state = EXCLUDED.state",
        )
        .await?;
    for (s, _) in &results {
        let state = &states[&s.wallet];
        let exposed = state.ledger.is_exposed(&book, &quote, close_ts);
        tx.execute(
            &ins,
            &[
                &s.wallet.0.as_slice(),
                &state.last_epoch.map(|e| e as i64),
                &exposed,
                &state_json(state),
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
    for p in &own {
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

    let summaries: Vec<EpochSummary> = results.into_iter().map(|(s, _)| s).collect();
    Ok(EpochOutput {
        epoch,
        root,
        from_block,
        to_block,
        start_ts,
        summaries,
        new_wallets: new_wallets.len(),
        price_points: price_set.len(),
        skipped_events: skipped,
    })
}
