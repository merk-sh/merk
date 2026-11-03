//! Average-cost ledger with donation-proof accounting (spec §5).

use std::collections::{BTreeMap, BTreeSet};

use crate::fixed::{mul_div, value};
use crate::prices::PriceBook;
use crate::types::Address;

/// Holdings of one token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Position {
    /// Quantity acquired through fills (18 dp).
    pub tracked_qty: u128,
    /// USD cost basis of `tracked_qty` (18 dp).
    pub tracked_cost: u128,
    /// Quantity with no known cost basis (18 dp).
    pub untracked_qty: u128,
}

/// Result of disposing of a quantity of one token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removal {
    /// Quantity taken from tracked inventory.
    pub tracked_qty: u128,
    /// Cost basis removed with it.
    pub cost_out: u128,
    /// True if more was removed than was held.
    pub deficit: bool,
}

impl Position {
    /// Remove `q` proportionally from tracked and untracked inventory
    /// (spec §5.2 split).
    fn remove(&mut self, q: u128) -> Removal {
        let held_total = self.tracked_qty.saturating_add(self.untracked_qty);
        let held = q.min(held_total);
        let q_t = if held_total == 0 {
            0
        } else {
            mul_div(held, self.tracked_qty, held_total).unwrap_or(0)
        };
        let q_u = q - q_t;
        let cost_out = if q_t == 0 {
            0
        } else {
            mul_div(self.tracked_cost, q_t, self.tracked_qty).unwrap_or(self.tracked_cost)
        };
        self.tracked_qty -= q_t;
        self.tracked_cost -= cost_out;
        self.untracked_qty -= q_u.min(self.untracked_qty);
        Removal {
            tracked_qty: q_t,
            cost_out,
            deficit: q > held_total,
        }
    }
}

/// Outcome of applying one fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillOutcome {
    /// PnL realized on the tracked part, if any tracked inventory was sold.
    pub realized: Option<i128>,
    /// Proceeds attributed to untracked inventory.
    pub untracked_proceeds: u128,
}

/// Per-wallet ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Ledger {
    #[cfg_attr(feature = "serde", serde(with = "positions_as_list"))]
    positions: BTreeMap<Address, Position>,
    /// Accumulated realized PnL (USD 18 dp).
    pub realized_pnl: i128,
    /// Accumulated untracked proceeds (USD 18 dp).
    pub untracked_proceeds: u128,
    /// Set once any removal exceeded holdings.
    pub inventory_deficit: bool,
}

impl Ledger {
    /// Empty ledger.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current position in `token`.
    pub fn position(&self, token: &Address) -> Position {
        self.positions.get(token).copied().unwrap_or_default()
    }

    /// Apply a priced fill: sell `sold_amount` of `sold`, buy `bought_amount`
    /// of `bought`, worth `fill_value` USD (spec §5.2).
    pub fn apply_fill(
        &mut self,
        sold: Address,
        sold_amount: u128,
        bought: Address,
        bought_amount: u128,
        fill_value: u128,
    ) -> FillOutcome {
        let mut out = FillOutcome::default();

        if sold_amount > 0 {
            let r = self.positions.entry(sold).or_default().remove(sold_amount);
            self.inventory_deficit |= r.deficit;
            let proceeds_t = mul_div(fill_value, r.tracked_qty, sold_amount).unwrap_or(0);
            let untracked = fill_value - proceeds_t;
            if r.tracked_qty > 0 {
                let pnl = proceeds_t as i128 - r.cost_out as i128;
                self.realized_pnl = self.realized_pnl.saturating_add(pnl);
                out.realized = Some(pnl);
            }
            self.untracked_proceeds = self.untracked_proceeds.saturating_add(untracked);
            out.untracked_proceeds = untracked;
        }

        let p = self.positions.entry(bought).or_default();
        p.tracked_qty = p.tracked_qty.saturating_add(bought_amount);
        p.tracked_cost = p.tracked_cost.saturating_add(fill_value);
        out
    }

    /// Inbound transfer (spec §5.3). With a `cost` (the transfer's value at
    /// the committed mark) the inventory is tracked at that cost basis, so
    /// the transfer itself is never a gain or loss. Without one (the token is
    /// unpriced at that moment) it is untracked and can never produce PnL.
    pub fn transfer_in(&mut self, token: Address, amount: u128, cost: Option<u128>) {
        let p = self.positions.entry(token).or_default();
        match cost {
            Some(c) => {
                p.tracked_qty = p.tracked_qty.saturating_add(amount);
                p.tracked_cost = p.tracked_cost.saturating_add(c);
            }
            None => p.untracked_qty = p.untracked_qty.saturating_add(amount),
        }
    }

    /// Corporate action (spec §5.4): quantities scale by `num / den`, cost
    /// basis is unchanged.
    pub fn split(&mut self, token: Address, num: u64, den: u64) {
        if den == 0 {
            return;
        }
        if let Some(p) = self.positions.get_mut(&token) {
            p.tracked_qty = mul_div(p.tracked_qty, num as u128, den as u128).unwrap_or(u128::MAX);
            p.untracked_qty =
                mul_div(p.untracked_qty, num as u128, den as u128).unwrap_or(u128::MAX);
        }
    }

    /// Non-empty positions in canonical token order.
    pub fn positions(&self) -> impl Iterator<Item = (&Address, &Position)> {
        self.positions
            .iter()
            .filter(|(_, p)| **p != Position::default())
    }

    /// Rebuild a ledger from persisted parts.
    pub fn from_parts(
        positions: impl IntoIterator<Item = (Address, Position)>,
        realized_pnl: i128,
        untracked_proceeds: u128,
        inventory_deficit: bool,
    ) -> Self {
        Ledger {
            positions: positions.into_iter().collect(),
            realized_pnl,
            untracked_proceeds,
            inventory_deficit,
        }
    }

    /// True if any non-quote tracked position has a mark, i.e. the wallet's
    /// valuation can move with prices.
    pub fn is_exposed(&self, prices: &PriceBook, quote: &BTreeSet<Address>, t: u64) -> bool {
        self.positions().any(|(token, p)| {
            !quote.contains(token) && p.tracked_qty > 0 && prices.mark_at(token, t).is_some()
        })
    }

    /// Outbound transfer: removed at cost, no PnL (spec §5.3).
    pub fn transfer_out(&mut self, token: Address, amount: u128) {
        let r = self.positions.entry(token).or_default().remove(amount);
        self.inventory_deficit |= r.deficit;
    }

    /// Unrealized PnL at time `t`, valuing tracked inventory at the latest
    /// mark (spec §6.1). Tokens never marked contribute 0.
    pub fn unrealized_pnl(&self, prices: &PriceBook, t: u64) -> i128 {
        self.positions
            .iter()
            .filter_map(|(token, p)| {
                let price = prices.mark_at(token, t)?;
                let mv = value(p.tracked_qty, price)?;
                Some(mv as i128 - p.tracked_cost as i128)
            })
            .fold(0i128, i128::saturating_add)
    }

    /// Σ tracked cost over non-quote tokens (spec §6.2).
    pub fn capital_deployed(&self, quote: &BTreeSet<Address>) -> u128 {
        self.positions
            .iter()
            .filter(|(t, _)| !quote.contains(t))
            .map(|(_, p)| p.tracked_cost)
            .fold(0u128, u128::saturating_add)
    }
}

/// Positions serialize as a `[(token, position)]` list, so formats without
/// non-string map keys (JSON) work too.
#[cfg(feature = "serde")]
mod positions_as_list {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Position;
    use crate::types::Address;

    pub fn serialize<S: Serializer>(
        m: &BTreeMap<Address, Position>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        m.iter().collect::<Vec<_>>().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<Address, Position>, D::Error> {
        Ok(Vec::<(Address, Position)>::deserialize(d)?
            .into_iter()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SCALE;

    const USD: Address = Address([0xAA; 20]);
    const NVDA: Address = Address([0x01; 20]);

    #[test]
    fn round_trip_realizes_gain() {
        let mut l = Ledger::new();
        l.transfer_in(USD, 100 * SCALE, None);
        // buy 1 NVDA for $100
        l.apply_fill(USD, 100 * SCALE, NVDA, SCALE, 100 * SCALE);
        // sell it for $130
        let o = l.apply_fill(NVDA, SCALE, USD, 130 * SCALE, 130 * SCALE);
        assert_eq!(o.realized, Some(30 * SCALE as i128));
        assert_eq!(l.realized_pnl, 30 * SCALE as i128);
        assert_eq!(l.position(&NVDA), Position::default());
    }

    #[test]
    fn donations_never_create_pnl() {
        let mut l = Ledger::new();
        // someone sends the wallet 10 NVDA
        l.transfer_in(NVDA, 10 * SCALE, None);
        let o = l.apply_fill(NVDA, 10 * SCALE, USD, 1_000 * SCALE, 1_000 * SCALE);
        assert_eq!(o.realized, None);
        assert_eq!(l.realized_pnl, 0);
        assert_eq!(l.untracked_proceeds, 1_000 * SCALE);
    }

    #[test]
    fn mixed_inventory_splits_proportionally() {
        let mut l = Ledger::new();
        l.apply_fill(USD, 100 * SCALE, NVDA, SCALE, 100 * SCALE); // 1 tracked @ $100
        l.transfer_in(NVDA, SCALE, None); // 1 untracked
                                          // sell both for $300
        let o = l.apply_fill(NVDA, 2 * SCALE, USD, 300 * SCALE, 300 * SCALE);
        assert_eq!(o.realized, Some(50 * SCALE as i128)); // $150 − $100
        assert_eq!(o.untracked_proceeds, 150 * SCALE);
    }

    #[test]
    fn overselling_flags_deficit() {
        let mut l = Ledger::new();
        l.apply_fill(NVDA, SCALE, USD, 100 * SCALE, 100 * SCALE);
        assert!(l.inventory_deficit);
        assert_eq!(l.realized_pnl, 0);
        assert_eq!(l.untracked_proceeds, 100 * SCALE);
    }

    #[test]
    fn priced_transfer_in_is_tracked_at_mark() {
        let mut l = Ledger::new();
        l.transfer_in(NVDA, SCALE, Some(100 * SCALE)); // bridged in, worth $100
        let o = l.apply_fill(NVDA, SCALE, USD, 120 * SCALE, 120 * SCALE);
        assert_eq!(o.realized, Some(20 * SCALE as i128)); // only the move after arrival
        assert_eq!(l.untracked_proceeds, 0);
    }

    #[test]
    fn split_scales_quantity_not_cost() {
        let mut l = Ledger::new();
        l.apply_fill(USD, 100 * SCALE, NVDA, SCALE, 100 * SCALE);
        l.split(NVDA, 10, 1);
        let p = l.position(&NVDA);
        assert_eq!((p.tracked_qty, p.tracked_cost), (10 * SCALE, 100 * SCALE));
    }

    #[test]
    fn transfer_out_removes_at_cost() {
        let mut l = Ledger::new();
        l.apply_fill(USD, 200 * SCALE, NVDA, 2 * SCALE, 200 * SCALE);
        l.transfer_out(NVDA, SCALE);
        let p = l.position(&NVDA);
        assert_eq!(p.tracked_qty, SCALE);
        assert_eq!(p.tracked_cost, 100 * SCALE);
        assert_eq!(l.realized_pnl, 0);
    }
}
