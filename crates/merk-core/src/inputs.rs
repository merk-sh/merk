//! Committed epoch inputs (spec §9.1) and the shared epoch replay.
//!
//! An epoch tree commits **every** input a summary is computed from, each as
//! one leaf over a complete, canonically ordered list, so a verifier (or a
//! zkVM guest) can be sure it was given exactly the right inputs:
//!
//! | Leaf | Contents |
//! |---|---|
//! | header | epoch number, block range, times, chain, quote and bridge assets |
//! | price set | every price input of the epoch |
//! | action set | every declared corporate action |
//! | events | one per wallet: the events its summary was computed from |
//!
//! [`replay`] is the single code path from inputs to summary. The indexer
//! and the stage 1 program both call it.

use std::collections::BTreeSet;

use tiny_keccak::{Hasher, Keccak};

use crate::epoch::{advance, EpochParams, EpochSummary, WalletState};
use crate::fixed::value;
use crate::merkle::{leaf_type, Hash};
use crate::prices::PriceBook;
use crate::types::{Address, CorporateAction, Direction, Event, PricePoint};

/// Epoch metadata committed in the tree (spec §9.1).
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EpochHeader {
    /// Spec version.
    pub spec_version: u16,
    /// Chain ID.
    pub chain_id: u64,
    /// Epoch number.
    pub epoch: u64,
    /// First block (inclusive).
    pub from_block: u64,
    /// Last block (inclusive).
    pub to_block: u64,
    /// Start time (inclusive).
    pub start_ts: u64,
    /// End time (exclusive). The close is `end_ts − 1`.
    pub end_ts: u64,
    /// Quote assets, ascending.
    pub quote: Vec<Address>,
    /// Bridge assets, ascending.
    pub bridges: Vec<Address>,
}

impl EpochHeader {
    /// Close timestamp.
    pub fn close_timestamp(&self) -> u64 {
        self.end_ts - 1
    }

    /// Quote assets as a set.
    pub fn quote_set(&self) -> BTreeSet<Address> {
        self.quote.iter().copied().collect()
    }
}

fn leaf(tag: u8, body: impl FnOnce(&mut Keccak)) -> Hash {
    let mut h = Keccak::v256();
    h.update(&[0x00, tag]);
    body(&mut h);
    let mut out = [0u8; 32];
    h.finalize(&mut out);
    out
}

fn addresses(h: &mut Keccak, list: &[Address]) {
    h.update(&(list.len() as u32).to_be_bytes());
    for a in list {
        h.update(&a.0);
    }
}

/// Leaf of an epoch header.
pub fn header_leaf(e: &EpochHeader) -> Hash {
    leaf(leaf_type::HEADER, |h| {
        h.update(&e.spec_version.to_be_bytes());
        h.update(&e.chain_id.to_be_bytes());
        for v in [e.epoch, e.from_block, e.to_block, e.start_ts, e.end_ts] {
            h.update(&v.to_be_bytes());
        }
        addresses(h, &e.quote);
        addresses(h, &e.bridges);
    })
}

/// Canonical order of a price set: by (token, timestamp), duplicates removed.
pub fn canonical_prices(mut points: Vec<PricePoint>) -> Vec<PricePoint> {
    points.sort_by_key(|p| (p.token, p.timestamp, p.price));
    points.dedup_by_key(|p| (p.token, p.timestamp));
    points
}

/// Leaf over a complete price set, in canonical order.
pub fn price_set_leaf(points: &[PricePoint]) -> Hash {
    leaf(leaf_type::PRICE_SET, |h| {
        h.update(&(points.len() as u32).to_be_bytes());
        for p in points {
            h.update(&p.token.0);
            h.update(&p.timestamp.to_be_bytes());
            h.update(&p.price.to_be_bytes());
        }
    })
}

/// The price book an epoch's computation uses: exactly the committed price
/// set, plus the header's quote assets fixed at 1 USD.
pub fn price_book(header: &EpochHeader, committed: &[PricePoint]) -> PriceBook {
    header
        .quote
        .iter()
        .fold(PriceBook::new(committed.iter().copied()), |b, q| {
            b.with_fixed(*q, crate::SCALE)
        })
}

/// Canonical order of an action set: by (block, token).
pub fn canonical_actions(mut actions: Vec<CorporateAction>) -> Vec<CorporateAction> {
    actions.sort_by_key(|a| (a.block, a.token));
    actions.dedup_by_key(|a| (a.block, a.token));
    actions
}

/// Leaf over a complete corporate-action set, in canonical order.
pub fn action_set_leaf(actions: &[CorporateAction]) -> Hash {
    leaf(leaf_type::ACTION_SET, |h| {
        h.update(&(actions.len() as u32).to_be_bytes());
        for a in actions {
            h.update(&a.token.0);
            h.update(&a.block.to_be_bytes());
            h.update(&a.numerator.to_be_bytes());
            h.update(&a.denominator.to_be_bytes());
        }
    })
}

/// Canonical byte encoding of one event.
pub fn encode_event(e: &Event) -> Vec<u8> {
    let mut b = Vec::with_capacity(100);
    match e {
        Event::Fill(f) => {
            b.push(0x01);
            b.extend_from_slice(&f.key.block.to_be_bytes());
            b.extend_from_slice(&f.key.tx_index.to_be_bytes());
            b.extend_from_slice(&f.key.log_index.to_be_bytes());
            b.extend_from_slice(&f.timestamp.to_be_bytes());
            b.extend_from_slice(&f.venue.to_be_bytes());
            b.extend_from_slice(&f.sold_token.0);
            b.extend_from_slice(&f.sold_amount.to_be_bytes());
            b.extend_from_slice(&f.bought_token.0);
            b.extend_from_slice(&f.bought_amount.to_be_bytes());
        }
        Event::Transfer(t) => {
            b.push(0x02);
            b.extend_from_slice(&t.key.block.to_be_bytes());
            b.extend_from_slice(&t.key.tx_index.to_be_bytes());
            b.extend_from_slice(&t.key.log_index.to_be_bytes());
            b.extend_from_slice(&t.timestamp.to_be_bytes());
            b.extend_from_slice(&t.token.0);
            b.extend_from_slice(&t.amount.to_be_bytes());
            b.push(matches!(t.direction, Direction::Out) as u8);
        }
    }
    b
}

/// Canonical order of a wallet's events: by key, then encoding.
pub fn canonical_events(mut events: Vec<Event>) -> Vec<Event> {
    events.sort_by(|a, b| {
        a.key()
            .cmp(&b.key())
            .then_with(|| encode_event(a).cmp(&encode_event(b)))
    });
    events
}

/// Leaf over the events a wallet's summary was computed from.
pub fn events_leaf(wallet: &Address, epoch: u64, events: &[Event]) -> Hash {
    leaf(leaf_type::EVENTS, |h| {
        h.update(&wallet.0);
        h.update(&epoch.to_be_bytes());
        h.update(&(events.len() as u32).to_be_bytes());
        for e in events {
            h.update(&encode_event(e));
        }
    })
}

/// Why a replay was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// An event lies after the epoch's last block.
    EventAfterEpoch,
    /// A wallet with carried state was given events before the epoch.
    UnexpectedPrehistory,
    /// A new wallet's pre-history contains a fill (state begins at the first fill).
    FillInPrehistory,
}

/// Replay one wallet through one epoch (spec §5.3, §6).
///
/// `prior` is the carried state (None for a wallet first seen this epoch).
/// `events` are canonical: for a new wallet they include its pre-history
/// transfers (blocks before `header.from_block`), applied first under the
/// §5.3 rules together with any corporate actions in that range.
pub fn replay(
    prior: Option<WalletState>,
    header: &EpochHeader,
    wallet: Address,
    events: &[Event],
    prices: &PriceBook,
    actions: &[CorporateAction],
) -> Result<(WalletState, Option<EpochSummary>), ReplayError> {
    if events.iter().any(|e| e.key().block > header.to_block) {
        return Err(ReplayError::EventAfterEpoch);
    }
    let (pre, inside): (Vec<&Event>, Vec<&Event>) = events
        .iter()
        .partition(|e| e.key().block < header.from_block);

    let mut state = match prior {
        Some(s) => {
            if !pre.is_empty() {
                return Err(ReplayError::UnexpectedPrehistory);
            }
            s
        }
        None => {
            let mut s = WalletState::default();
            let mut ai = 0;
            for e in &pre {
                let Event::Transfer(t) = e else {
                    return Err(ReplayError::FillInPrehistory);
                };
                while ai < actions.len() && actions[ai].block <= t.key.block {
                    s.ledger.split(
                        actions[ai].token,
                        actions[ai].numerator,
                        actions[ai].denominator,
                    );
                    ai += 1;
                }
                match t.direction {
                    Direction::In => {
                        let cost = prices
                            .price_at(&t.token, t.timestamp)
                            .and_then(|p| value(t.amount, p));
                        s.ledger.transfer_in(t.token, t.amount, cost);
                    }
                    Direction::Out => s.ledger.transfer_out(t.token, t.amount),
                }
                if s.first_block == 0 {
                    s.first_block = t.key.block;
                }
                s.last_block = t.key.block;
            }
            for a in actions[ai..].iter().filter(|a| a.block < header.from_block) {
                s.ledger.split(a.token, a.numerator, a.denominator);
            }
            s.through_block = header.from_block.saturating_sub(1);
            s
        }
    };

    let params = EpochParams {
        chain_id: header.chain_id,
        wallet,
        epoch: header.epoch,
        to_block: header.to_block,
        close_timestamp: header.close_timestamp(),
        quote: header.quote_set(),
    };
    let inside: Vec<Event> = inside.into_iter().cloned().collect();
    let summary = advance(&mut state, &params, &inside, prices, actions);
    Ok((state, summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{EventKey, Fill, Transfer};
    use crate::SCALE;

    const USD: Address = Address([0xAA; 20]);
    const TSLA: Address = Address([0x02; 20]);
    const W: Address = Address([0x77; 20]);

    fn header() -> EpochHeader {
        EpochHeader {
            spec_version: 0,
            chain_id: 4663,
            epoch: 0,
            from_block: 100,
            to_block: 199,
            start_ts: 3600,
            end_ts: 7200,
            quote: vec![USD],
            bridges: vec![],
        }
    }

    fn transfer(block: u64, token: Address, amount: u128) -> Event {
        Event::Transfer(Transfer {
            key: EventKey {
                block,
                tx_index: 0,
                log_index: 0,
            },
            timestamp: block * 10,
            token,
            amount,
            direction: Direction::In,
        })
    }

    fn fill(block: u64) -> Event {
        Event::Fill(Fill {
            key: EventKey {
                block,
                tx_index: 0,
                log_index: 1,
            },
            timestamp: block * 10,
            venue: 0,
            sold_token: USD,
            sold_amount: 100 * SCALE,
            bought_token: TSLA,
            bought_amount: SCALE,
        })
    }

    #[test]
    fn prehistory_is_applied_for_new_wallets_only() {
        let prices = PriceBook::default().with_fixed(USD, SCALE);
        let events = canonical_events(vec![fill(150), transfer(50, USD, 100 * SCALE)]);
        let (state, summary) = replay(None, &header(), W, &events, &prices, &[]).unwrap();
        assert_eq!(state.first_block, 50);
        assert!(
            !state.ledger.inventory_deficit,
            "deposit before the first fill funds it"
        );
        assert!(summary.is_some());

        let carried = Some(WalletState::default());
        assert_eq!(
            replay(carried, &header(), W, &events, &prices, &[]).unwrap_err(),
            ReplayError::UnexpectedPrehistory
        );
        let bad = canonical_events(vec![fill(50), fill(150)]);
        assert_eq!(
            replay(None, &header(), W, &bad, &prices, &[]).unwrap_err(),
            ReplayError::FillInPrehistory
        );
        let late = canonical_events(vec![fill(250)]);
        assert_eq!(
            replay(None, &header(), W, &late, &prices, &[]).unwrap_err(),
            ReplayError::EventAfterEpoch
        );
    }

    #[test]
    fn leaves_commit_to_every_input() {
        let a = canonical_events(vec![fill(150)]);
        let b = canonical_events(vec![fill(150), transfer(160, USD, 1)]);
        assert_ne!(events_leaf(&W, 0, &a), events_leaf(&W, 0, &b));
        assert_ne!(events_leaf(&W, 0, &a), events_leaf(&W, 1, &a));

        let p1 = [PricePoint {
            token: TSLA,
            timestamp: 10,
            price: 1,
        }];
        let p2 = [PricePoint {
            token: TSLA,
            timestamp: 10,
            price: 2,
        }];
        assert_ne!(price_set_leaf(&p1), price_set_leaf(&p2));
        assert_ne!(price_set_leaf(&p1), price_set_leaf(&[]));

        let mut h = header();
        let before = header_leaf(&h);
        h.to_block += 1;
        assert_ne!(before, header_leaf(&h));
    }
}
