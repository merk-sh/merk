//! Build stage 1 transition inputs from the database and check them.
//!
//! `audit` re-derives every committed summary of an epoch from committed
//! inputs alone, via `merk_program::verify_transition`, the exact statement a
//! zkVM proof attests to. The same input builder feeds the prover.

use std::collections::BTreeMap;

use anyhow::{bail, Context, Result};
use merk_core::inputs::canonical_events;
use merk_core::merkle::Hash;
use merk_core::{Address, CorporateAction, EpochHeader, EpochSummary, Event, PricePoint};
use merk_program::{verify_transition, Prior, TransitionInput};
use serde_json::Value;
use tokio_postgres::Client;

use crate::score::{
    addr, fill_row, i128s, state_from_json, transfer_row, u128s, u64n, Decimals, FILL_COLS,
    TRANSFER_COLS,
};

fn path(b: &[u8]) -> Vec<Hash> {
    b.chunks(32)
        .map(|c| c.try_into().expect("32-byte chunks"))
        .collect()
}

fn hash(b: &[u8]) -> Result<Hash> {
    b.try_into().context("expected 32 bytes")
}

fn hex_address(v: &Value) -> Result<Address> {
    Address::from_hex(v.as_str().context("address")?).context("address")
}

fn hex32(v: &Value) -> Result<Hash> {
    let s = v.as_str().context("hash")?.trim_start_matches("0x");
    hash(&hex::decode(s)?)
}

pub fn summary_from_json(v: &Value) -> Result<EpochSummary> {
    Ok(EpochSummary {
        spec_version: v["spec_version"].as_u64().context("spec_version")? as u16,
        chain_id: u64n(&v["chain_id"])?,
        wallet: hex_address(&v["wallet"])?,
        epoch: u64n(&v["epoch"])?,
        prev_epoch: v["prev_epoch"].as_u64(),
        first_block: u64n(&v["first_block"])?,
        last_block: u64n(&v["last_block"])?,
        cum_realized_pnl: i128s(&v["cum_realized_pnl"])?,
        cum_volume_usd: u128s(&v["cum_volume_usd"])?,
        cum_untracked_proceeds: u128s(&v["cum_untracked_proceeds"])?,
        cum_wins: u64n(&v["cum_wins"])?,
        cum_losses: u64n(&v["cum_losses"])?,
        cum_fills: u64n(&v["cum_fills"])?,
        cum_unpriced_fills: u64n(&v["cum_unpriced_fills"])?,
        unrealized_pnl: i128s(&v["unrealized_pnl"])?,
        open_level: i128s(&v["open_level"])?,
        close_level: i128s(&v["close_level"])?,
        high_level: i128s(&v["high_level"])?,
        low_level: i128s(&v["low_level"])?,
        intra_drawdown: u128s(&v["intra_drawdown"])?,
        capital_max: u128s(&v["capital_max"])?,
        all_peak_level: i128s(&v["all_peak_level"])?,
        all_max_drawdown: u128s(&v["all_max_drawdown"])?,
        all_max_capital: u128s(&v["all_max_capital"])?,
        flags: v["flags"].as_u64().context("flags")? as u32,
        state_hash: hex32(&v["state_hash"])?,
    })
}

fn header_from_json(v: &Value) -> Result<EpochHeader> {
    let list = |k: &str| -> Result<Vec<Address>> {
        v[k].as_array()
            .context("list")?
            .iter()
            .map(hex_address)
            .collect()
    };
    Ok(EpochHeader {
        spec_version: v["spec_version"].as_u64().context("spec_version")? as u16,
        chain_id: u64n(&v["chain_id"])?,
        epoch: u64n(&v["epoch"])?,
        from_block: u64n(&v["from_block"])?,
        to_block: u64n(&v["to_block"])?,
        start_ts: u64n(&v["start_ts"])?,
        end_ts: u64n(&v["end_ts"])?,
        quote: list("quote")?,
        bridges: list("bridges")?,
    })
}

/// Epoch-wide committed inputs, shared by every wallet's transition.
struct EpochInputs {
    root: Hash,
    header: EpochHeader,
    header_proof: Vec<Hash>,
    prices: Vec<PricePoint>,
    prices_proof: Vec<Hash>,
    actions: Vec<CorporateAction>,
    actions_proof: Vec<Hash>,
}

async fn epoch_inputs(db: &Client, epoch: u64) -> Result<EpochInputs> {
    let r = db
        .query_opt(
            "SELECT r.root, i.header, i.header_proof, i.prices, i.prices_proof, i.actions, i.actions_proof
             FROM epoch_inputs i JOIN roots r USING (epoch) WHERE epoch = $1",
            &[&(epoch as i64)],
        )
        .await?
        .with_context(|| format!("epoch {epoch} has no committed inputs"))?;
    let prices = r
        .get::<_, Value>(3)
        .as_array()
        .context("prices")?
        .iter()
        .map(|p| {
            Ok(PricePoint {
                token: hex_address(&p[0])?,
                timestamp: u64n(&p[1])?,
                price: u128s(&p[2])?,
            })
        })
        .collect::<Result<_>>()?;
    let actions = r
        .get::<_, Value>(5)
        .as_array()
        .context("actions")?
        .iter()
        .map(|a| {
            Ok(CorporateAction {
                token: hex_address(&a[0])?,
                block: u64n(&a[1])?,
                numerator: u64n(&a[2])?,
                denominator: u64n(&a[3])?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(EpochInputs {
        root: hash(r.get::<_, &[u8]>(0))?,
        header: header_from_json(&r.get(1))?,
        header_proof: path(r.get(2)),
        prices,
        prices_proof: path(r.get(4)),
        actions,
        actions_proof: path(r.get(6)),
    })
}

/// Build the transition input for every wallet with a summary in `epoch`.
pub async fn transition_inputs(db: &Client, epoch: u64) -> Result<Vec<TransitionInput>> {
    let e = epoch_inputs(db, epoch).await?;
    let dec = Decimals::load(db).await?;
    let (from, to) = (e.header.from_block as i64, e.header.to_block as i64);

    // Events in the epoch, per wallet, exactly as the scorer loads them.
    let mut events: BTreeMap<Address, Vec<Event>> = BTreeMap::new();
    for r in db
        .query(
            &format!("SELECT {FILL_COLS} FROM fills f JOIN blocks b ON b.number = f.block WHERE f.block BETWEEN $1 AND $2"),
            &[&from, &to],
        )
        .await?
    {
        if let Some((w, f)) = fill_row(&r, &dec)? {
            events.entry(w).or_default().push(Event::Fill(f));
        }
    }
    for r in db
        .query(
            &format!(
                "SELECT {TRANSFER_COLS} FROM transfers t JOIN blocks b ON b.number = t.block WHERE t.block BETWEEN $1 AND $2"
            ),
            &[&from, &to],
        )
        .await?
    {
        if let Some((w, t)) = transfer_row(&r, &dec)? {
            events.entry(w).or_default().push(Event::Transfer(t));
        }
    }

    let rows = db
        .query(
            "SELECT s.wallet, s.summary, s.proof, s.events_proof, p.summary, p.proof, p.state, pr.root
             FROM epoch_summaries s
             LEFT JOIN epoch_summaries p
                    ON p.wallet = s.wallet AND p.epoch = (s.summary->>'prev_epoch')::bigint
             LEFT JOIN roots pr ON pr.epoch = p.epoch
             WHERE s.epoch = $1 ORDER BY s.wallet",
            &[&(epoch as i64)],
        )
        .await?;

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let wallet = addr(r.get(0))?;
        let summary = summary_from_json(&r.get(1))?;
        let mut ev = events.get(&wallet).cloned().unwrap_or_default();
        let prior = match summary.prev_epoch {
            None => {
                // First epoch for this wallet: its committed events include pre-history.
                for t in db
                    .query(
                        &format!(
                            "SELECT {TRANSFER_COLS} FROM transfers t JOIN blocks b ON b.number = t.block
                             WHERE t.wallet = $1 AND t.block < $2"
                        ),
                        &[&wallet.0.as_slice(), &from],
                    )
                    .await?
                {
                    if let Some((_, t)) = transfer_row(&t, &dec)? {
                        ev.push(Event::Transfer(t));
                    }
                }
                None
            }
            Some(pe) => {
                let Some(state) = r.get::<_, Option<Value>>(6) else {
                    bail!("{wallet}: prior summary in epoch {pe} has no stored state");
                };
                Some(Prior {
                    root: hash(r.get::<_, &[u8]>(7))?,
                    summary: summary_from_json(&r.get(4))?,
                    summary_proof: path(r.get(5)),
                    state: state_from_json(&state)?,
                })
            }
        };
        out.push(TransitionInput {
            root: e.root,
            header: e.header.clone(),
            header_proof: e.header_proof.clone(),
            prices: e.prices.clone(),
            prices_proof: e.prices_proof.clone(),
            actions: e.actions.clone(),
            actions_proof: e.actions_proof.clone(),
            wallet,
            events: canonical_events(ev),
            events_proof: path(r.get(3)),
            prior,
            summary_proof: path(r.get(2)),
        });
    }
    Ok(out)
}

/// Re-derive every summary in `epoch` from committed inputs.
pub async fn audit_epoch(db: &Client, epoch: u64) -> Result<(usize, Vec<(Address, String)>)> {
    let inputs = transition_inputs(db, epoch).await?;
    let failures: Vec<(Address, String)> = inputs
        .iter()
        .filter_map(|i| {
            verify_transition(i)
                .err()
                .map(|e| (i.wallet, format!("{e:?}")))
        })
        .collect();
    Ok((inputs.len(), failures))
}
