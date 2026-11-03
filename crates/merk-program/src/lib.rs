//! # merk-program
//!
//! The stage 1 statement (docs/trust-model.md), as a pure function:
//!
//! > The summary committed in epoch root `R` for wallet `W` is exactly what
//! > replaying `W`'s committed events from its prior committed state produces,
//! > using `R`'s committed header, prices and corporate actions.
//!
//! [`verify_transition`] checks every input against its Merkle path, runs the
//! same [`merk_core::replay`] the scorer runs, and checks the result is the
//! committed summary. It returns the public values a proof attests to. The
//! same function runs natively (tests, auditing) and inside a zkVM guest
//! (`guest/`), where a proof replaces re-running it.
//!
//! Not covered (spec §10): that the committed events match the chain (stage
//! 2), and, for a wallet first seen in this epoch, that it had no earlier
//! summary.

#![forbid(unsafe_code)]

use merk_core::epoch::{state_hash, WalletState};
use merk_core::inputs::{
    action_set_leaf, canonical_actions, canonical_events, canonical_prices, events_leaf,
    header_leaf, price_book, price_set_leaf,
};
use merk_core::merkle::{summary_leaf, verify, Hash};
use merk_core::{replay, Address, CorporateAction, EpochHeader, EpochSummary, Event, PricePoint};
use serde::{Deserialize, Serialize};

/// The wallet's previous committed summary and the state it pins.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Prior {
    /// Root of the epoch the prior summary belongs to.
    pub root: Hash,
    /// The prior summary.
    pub summary: EpochSummary,
    /// Its Merkle path in `root`.
    pub summary_proof: Vec<Hash>,
    /// Full carried state at that summary's close; must hash to `summary.state_hash`.
    pub state: WalletState,
}

/// Everything needed to check one wallet's summary for one epoch.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TransitionInput {
    /// Root of the epoch being checked.
    pub root: Hash,
    /// Committed header and its path.
    pub header: EpochHeader,
    pub header_proof: Vec<Hash>,
    /// Committed price set (canonical) and its path.
    pub prices: Vec<PricePoint>,
    pub prices_proof: Vec<Hash>,
    /// Committed corporate actions (canonical) and their path.
    pub actions: Vec<CorporateAction>,
    pub actions_proof: Vec<Hash>,
    /// The wallet.
    pub wallet: Address,
    /// The wallet's committed events (canonical) and their path.
    pub events: Vec<Event>,
    pub events_proof: Vec<Hash>,
    /// Prior summary, or None for a wallet first seen this epoch.
    pub prior: Option<Prior>,
    /// Path of the resulting summary's leaf in `root`.
    pub summary_proof: Vec<Hash>,
}

/// What a proof attests to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionOutput {
    pub root: Hash,
    pub epoch: u64,
    pub wallet: Address,
    pub summary_leaf: Hash,
    /// `(prior epoch, prior root)`, if the wallet had a prior summary.
    pub prior: Option<(u64, Hash)>,
}

impl TransitionOutput {
    /// Fixed 132-byte encoding for on-chain verification:
    /// `root ‖ epoch ‖ wallet ‖ summary_leaf ‖ prior_epoch ‖ prior_root`,
    /// with `prior_epoch = u64::MAX` and `prior_root = 0` when there is none.
    pub fn encode(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(132);
        b.extend_from_slice(&self.root);
        b.extend_from_slice(&self.epoch.to_be_bytes());
        b.extend_from_slice(&self.wallet.0);
        b.extend_from_slice(&self.summary_leaf);
        let (pe, pr) = self.prior.unwrap_or((u64::MAX, [0; 32]));
        b.extend_from_slice(&pe.to_be_bytes());
        b.extend_from_slice(&pr);
        b
    }
}

/// Why a transition was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// An input's leaf has no path to the epoch root.
    NotCommitted(&'static str),
    /// An input list is not in canonical order.
    NotCanonical(&'static str),
    /// The prior state does not hash to the prior summary's `state_hash`.
    PriorStateMismatch,
    /// The prior summary belongs to a different wallet or a later epoch.
    PriorMismatch,
    /// Replay rejected the inputs.
    Replay(merk_core::ReplayError),
    /// Replay produced no summary.
    NoSummary,
    /// The replayed summary is not the committed one.
    SummaryNotCommitted,
}

/// Check one wallet's epoch transition (see crate docs).
pub fn verify_transition(i: &TransitionInput) -> Result<TransitionOutput, Error> {
    let committed = |leaf: Hash, proof: &[Hash], what| {
        verify(&i.root, &leaf, proof)
            .then_some(())
            .ok_or(Error::NotCommitted(what))
    };

    committed(header_leaf(&i.header), &i.header_proof, "header")?;

    if canonical_prices(i.prices.clone()) != i.prices {
        return Err(Error::NotCanonical("prices"));
    }
    committed(price_set_leaf(&i.prices), &i.prices_proof, "prices")?;

    if canonical_actions(i.actions.clone()) != i.actions {
        return Err(Error::NotCanonical("actions"));
    }
    committed(action_set_leaf(&i.actions), &i.actions_proof, "actions")?;

    if canonical_events(i.events.clone()) != i.events {
        return Err(Error::NotCanonical("events"));
    }
    committed(
        events_leaf(&i.wallet, i.header.epoch, &i.events),
        &i.events_proof,
        "events",
    )?;

    let prior_state = match &i.prior {
        None => None,
        Some(p) => {
            if !verify(&p.root, &summary_leaf(&p.summary), &p.summary_proof) {
                return Err(Error::NotCommitted("prior summary"));
            }
            if p.summary.wallet != i.wallet || p.summary.epoch >= i.header.epoch {
                return Err(Error::PriorMismatch);
            }
            if state_hash(&p.state) != p.summary.state_hash {
                return Err(Error::PriorStateMismatch);
            }
            Some(p.state.clone())
        }
    };

    let book = price_book(&i.header, &i.prices);
    let (_, summary) = replay(
        prior_state,
        &i.header,
        i.wallet,
        &i.events,
        &book,
        &i.actions,
    )
    .map_err(Error::Replay)?;
    let summary = summary.ok_or(Error::NoSummary)?;
    let leaf = summary_leaf(&summary);
    if !verify(&i.root, &leaf, &i.summary_proof) {
        return Err(Error::SummaryNotCommitted);
    }

    Ok(TransitionOutput {
        root: i.root,
        epoch: i.header.epoch,
        wallet: i.wallet,
        summary_leaf: leaf,
        prior: i.prior.as_ref().map(|p| (p.summary.epoch, p.root)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use merk_core::merkle::Tree;
    use merk_core::types::{Direction, EventKey, Fill, Transfer};
    use merk_core::SCALE;

    const USD: Address = Address([0xAA; 20]);
    const TSLA: Address = Address([0x02; 20]);
    const W: Address = Address([0x77; 20]);

    fn header(epoch: u64) -> EpochHeader {
        EpochHeader {
            spec_version: 0,
            chain_id: 4663,
            epoch,
            from_block: epoch * 100,
            to_block: epoch * 100 + 99,
            start_ts: epoch * 3600,
            end_ts: (epoch + 1) * 3600,
            quote: vec![USD],
            bridges: vec![],
        }
    }

    fn fill(block: u64, ts: u64, sold: Address, qs: u128, bought: Address, qb: u128) -> Event {
        Event::Fill(Fill {
            key: EventKey {
                block,
                tx_index: 0,
                log_index: 1,
            },
            timestamp: ts,
            venue: 0,
            sold_token: sold,
            sold_amount: qs,
            bought_token: bought,
            bought_amount: qb,
        })
    }

    /// Score one epoch the way the indexer does and build its tree.
    struct Epoch {
        root: Hash,
        tree: Tree,
        header: EpochHeader,
        prices: Vec<PricePoint>,
        events: Vec<Event>,
        summary: EpochSummary,
        state: WalletState,
    }

    fn score(
        prior: Option<&Epoch>,
        epoch: u64,
        events: Vec<Event>,
        prices: Vec<PricePoint>,
    ) -> Epoch {
        let header = header(epoch);
        let prices = canonical_prices(prices);
        let events = canonical_events(events);
        let book = price_book(&header, &prices);
        let (state, summary) = replay(
            prior.map(|p| p.state.clone()),
            &header,
            W,
            &events,
            &book,
            &[],
        )
        .unwrap();
        let summary = summary.unwrap();
        let tree = Tree::new(vec![
            header_leaf(&header),
            price_set_leaf(&prices),
            action_set_leaf(&[]),
            events_leaf(&W, epoch, &events),
            summary_leaf(&summary),
            // another wallet's leaves, so paths are non-trivial
            summary_leaf(&EpochSummary {
                wallet: Address([1; 20]),
                ..summary.clone()
            }),
        ]);
        Epoch {
            root: tree.root(),
            tree,
            header,
            prices,
            events,
            summary,
            state,
        }
    }

    fn input(e: &Epoch, prior: Option<&Epoch>) -> TransitionInput {
        let p = |l: Hash| e.tree.proof(&l).unwrap();
        TransitionInput {
            root: e.root,
            header: e.header.clone(),
            header_proof: p(header_leaf(&e.header)),
            prices: e.prices.clone(),
            prices_proof: p(price_set_leaf(&e.prices)),
            actions: vec![],
            actions_proof: p(action_set_leaf(&[])),
            wallet: W,
            events: e.events.clone(),
            events_proof: p(events_leaf(&W, e.header.epoch, &e.events)),
            prior: prior.map(|q| Prior {
                root: q.root,
                summary: q.summary.clone(),
                summary_proof: q.tree.proof(&summary_leaf(&q.summary)).unwrap(),
                state: q.state.clone(),
            }),
            summary_proof: p(summary_leaf(&e.summary)),
        }
    }

    fn tsla(ts: u64, usd: u128) -> PricePoint {
        PricePoint {
            token: TSLA,
            timestamp: ts,
            price: usd * SCALE,
        }
    }

    fn two_epochs() -> (Epoch, Epoch) {
        let deposit = Event::Transfer(Transfer {
            key: EventKey {
                block: 5,
                tx_index: 0,
                log_index: 0,
            },
            timestamp: 5,
            token: USD,
            amount: 1_000 * SCALE,
            direction: Direction::In,
        });
        let e0 = score(
            None,
            0,
            vec![deposit, fill(10, 10, USD, 1_000 * SCALE, TSLA, 10 * SCALE)],
            vec![tsla(10, 100)],
        );
        let e1 = score(
            Some(&e0),
            1,
            vec![fill(150, 3700, TSLA, 4 * SCALE, USD, 480 * SCALE)],
            vec![tsla(3700, 120)],
        );
        (e0, e1)
    }

    #[test]
    fn honest_transitions_verify() {
        let (e0, e1) = two_epochs();
        let o0 = verify_transition(&input(&e0, None)).unwrap();
        assert_eq!(o0.prior, None);
        let o1 = verify_transition(&input(&e1, Some(&e0))).unwrap();
        assert_eq!(o1.prior, Some((0, e0.root)));
        assert_eq!(o1.summary_leaf, summary_leaf(&e1.summary));
        assert_eq!(o1.encode().len(), 132);
    }

    #[test]
    fn inputs_survive_serialization() {
        let (e0, e1) = two_epochs();
        let i = input(&e1, Some(&e0));
        let back: TransitionInput =
            serde_json::from_str(&serde_json::to_string(&i).unwrap()).unwrap();
        assert_eq!(verify_transition(&back), verify_transition(&i));
    }

    #[test]
    fn tampering_is_rejected() {
        let (e0, e1) = two_epochs();

        let mut i = input(&e1, Some(&e0));
        i.events.clear();
        assert_eq!(verify_transition(&i), Err(Error::NotCommitted("events")));

        let mut i = input(&e1, Some(&e0));
        i.prices[0].price *= 2;
        assert_eq!(verify_transition(&i), Err(Error::NotCommitted("prices")));

        let mut i = input(&e1, Some(&e0));
        i.prior.as_mut().unwrap().state.ledger.realized_pnl += 1;
        assert_eq!(verify_transition(&i), Err(Error::PriorStateMismatch));

        let mut i = input(&e1, Some(&e0));
        i.prior = None; // pretend the wallet is new: replay disagrees with the committed summary
        assert!(verify_transition(&i).is_err());

        let mut i = input(&e1, Some(&e0));
        i.header.to_block += 1;
        assert_eq!(verify_transition(&i), Err(Error::NotCommitted("header")));
    }

    #[test]
    fn wrong_committed_summary_is_caught() {
        // An operator commits a doctored summary next to honest inputs.
        let (e0, mut e1) = two_epochs();
        e1.summary.cum_realized_pnl *= 10;
        e1.tree = Tree::new(vec![
            header_leaf(&e1.header),
            price_set_leaf(&e1.prices),
            action_set_leaf(&[]),
            events_leaf(&W, 1, &e1.events),
            summary_leaf(&e1.summary),
        ]);
        e1.root = e1.tree.root();
        // Replay yields the honest summary, which is not in the root.
        let mut i = input(&e1, Some(&e0));
        i.summary_proof = vec![];
        assert_eq!(verify_transition(&i), Err(Error::SummaryNotCommitted));
    }
}
