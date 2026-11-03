//! Record computation (spec §6–§7).

use std::collections::BTreeSet;

use crate::fixed::{mul_div, to_unsigned, value};
use crate::ledger::Ledger;
use crate::prices::PriceBook;
use crate::types::{flags, Address, Event, Fill, WalletRecord};
use crate::SPEC_VERSION;

/// Inputs that define one record besides the events and prices.
#[derive(Clone, Debug)]
pub struct ScoreParams {
    /// Chain ID.
    pub chain_id: u64,
    /// Wallet being scored.
    pub wallet: Address,
    /// Window start (inclusive).
    pub from_block: u64,
    /// Window end (inclusive).
    pub to_block: u64,
    /// Timestamp of `to_block`.
    pub to_timestamp: u64,
    /// Declared quote assets (spec §3).
    pub quote: BTreeSet<Address>,
    /// Extra observation points `(block, timestamp)`, e.g. the first block of
    /// each UTC day in the window (spec §6.2).
    pub marks: Vec<(u64, u64)>,
}

/// Running drawdown state.
#[derive(Default)]
struct Drawdown {
    started: bool,
    realized_start: i128,
    peak: i128,
    max_dd: u128,
    max_capital: u128,
}

impl Drawdown {
    fn start(&mut self, ledger: &Ledger, prices: &PriceBook, quote: &BTreeSet<Address>, t: u64) {
        self.started = true;
        self.realized_start = ledger.realized_pnl;
        self.peak = ledger
            .realized_pnl
            .saturating_add(ledger.unrealized_pnl(prices, t));
        self.max_capital = ledger.capital_deployed(quote);
    }

    fn observe(&mut self, ledger: &Ledger, prices: &PriceBook, quote: &BTreeSet<Address>, t: u64) {
        let x = ledger
            .realized_pnl
            .saturating_add(ledger.unrealized_pnl(prices, t));
        self.peak = self.peak.max(x);
        self.max_dd = self.max_dd.max(to_unsigned(self.peak.saturating_sub(x)));
        self.max_capital = self.max_capital.max(ledger.capital_deployed(quote));
    }
}

/// USD value of a fill (spec §5.1): a quote-asset leg if there is one,
/// otherwise the bought leg, otherwise the sold leg.
fn fill_value(f: &Fill, prices: &PriceBook, quote: &BTreeSet<Address>) -> Option<u128> {
    let leg = |token: &Address, amount: u128| {
        prices
            .price_at(token, f.timestamp)
            .and_then(|p| value(amount, p))
    };
    if quote.contains(&f.sold_token) {
        if let Some(v) = leg(&f.sold_token, f.sold_amount) {
            return Some(v);
        }
    }
    if quote.contains(&f.bought_token) {
        if let Some(v) = leg(&f.bought_token, f.bought_amount) {
            return Some(v);
        }
    }
    prices
        .price_at(&f.bought_token, f.timestamp)
        .and_then(|p| value(f.bought_amount, p))
        .or_else(|| {
            prices
                .price_at(&f.sold_token, f.timestamp)
                .and_then(|p| value(f.sold_amount, p))
        })
}

/// Compute the record for `params.wallet` from its full event history.
///
/// The ledger is built from every event up to `to_block` so cost basis is
/// correct; window metrics (realized PnL, volume, wins, drawdown) count only
/// events with `block >= from_block`. Events need not be pre-sorted.
pub fn score_wallet(params: &ScoreParams, events: &[Event], prices: &PriceBook) -> WalletRecord {
    let mut events: Vec<&Event> = events.iter().collect();
    events.sort_by_key(|e| e.key());

    let (from, to) = (params.from_block, params.to_block);
    let mut marks: Vec<(u64, u64)> = params
        .marks
        .iter()
        .copied()
        .filter(|&(b, _)| b >= from && b <= to)
        .chain(std::iter::once((to, params.to_timestamp)))
        .collect();
    marks.sort();
    marks.dedup_by_key(|m| m.0);

    let quote = &params.quote;
    let mut ledger = Ledger::new();
    let mut dd = Drawdown::default();
    let mut mi = 0;

    let mut rec = WalletRecord {
        spec_version: SPEC_VERSION,
        chain_id: params.chain_id,
        wallet: params.wallet,
        from_block: from,
        to_block: to,
        realized_pnl: 0,
        unrealized_pnl: 0,
        volume_usd: 0,
        untracked_proceeds: 0,
        max_drawdown_usd: 0,
        max_drawdown_bps: None,
        wins: 0,
        losses: 0,
        fill_count: 0,
        unpriced_fills: 0,
        first_block: events.first().map_or(0, |e| e.key().block),
        last_block: events.last().map_or(0, |e| e.key().block),
        flags: 0,
    };

    let mut i = 0;
    while i < events.len() {
        let block = events[i].key().block;
        if block > to {
            break;
        }
        let ts = events[i].timestamp();
        let in_window = block >= from;

        // Marks strictly before this block.
        while mi < marks.len() && marks[mi].0 < block {
            if !dd.started {
                dd.start(&ledger, prices, quote, marks[mi].1);
            } else {
                dd.observe(&ledger, prices, quote, marks[mi].1);
            }
            mi += 1;
        }
        if in_window && !dd.started {
            dd.start(&ledger, prices, quote, ts);
        }

        while i < events.len() && events[i].key().block == block {
            match events[i] {
                Event::Fill(f) => {
                    if in_window {
                        rec.fill_count += 1;
                    }
                    match fill_value(f, prices, quote) {
                        None => {
                            if in_window {
                                rec.unpriced_fills += 1;
                            }
                        }
                        Some(v) => {
                            let o = ledger.apply_fill(
                                f.sold_token,
                                f.sold_amount,
                                f.bought_token,
                                f.bought_amount,
                                v,
                            );
                            if in_window {
                                rec.volume_usd = rec.volume_usd.saturating_add(v);
                                rec.untracked_proceeds =
                                    rec.untracked_proceeds.saturating_add(o.untracked_proceeds);
                                if let Some(pnl) = o.realized {
                                    if !quote.contains(&f.sold_token) {
                                        match pnl.signum() {
                                            1 => rec.wins += 1,
                                            -1 => rec.losses += 1,
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Event::Transfer(t) => match t.direction {
                    crate::types::Direction::In => ledger.transfer_in(t.token, t.amount),
                    crate::types::Direction::Out => ledger.transfer_out(t.token, t.amount),
                },
            }
            i += 1;
        }

        if in_window {
            dd.observe(&ledger, prices, quote, ts);
        }
        while mi < marks.len() && marks[mi].0 <= block {
            mi += 1;
        }
    }

    for &(_, t) in &marks[mi..] {
        if !dd.started {
            dd.start(&ledger, prices, quote, t);
        } else {
            dd.observe(&ledger, prices, quote, t);
        }
    }

    rec.realized_pnl = ledger.realized_pnl.saturating_sub(dd.realized_start);
    rec.unrealized_pnl = ledger.unrealized_pnl(prices, params.to_timestamp);
    rec.max_drawdown_usd = dd.max_dd;
    rec.max_drawdown_bps = (dd.max_capital > 0)
        .then(|| {
            mul_div(dd.max_dd, 10_000, dd.max_capital).map(|x| x.min(u32::MAX as u128 - 1) as u32)
        })
        .flatten();

    if rec.unpriced_fills > 0 {
        rec.flags |= flags::PARTIAL;
    }
    if ledger.inventory_deficit {
        rec.flags |= flags::INVENTORY_DEFICIT;
    }
    if rec.untracked_proceeds > rec.volume_usd / 2 {
        rec.flags |= flags::UNTRACKED_HEAVY;
    }
    rec
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Direction, EventKey, PricePoint, Transfer};
    use crate::SCALE;

    const USD: Address = Address([0xAA; 20]);
    const TSLA: Address = Address([0x02; 20]);
    const WALLET: Address = Address([0x77; 20]);

    fn key(block: u64) -> EventKey {
        EventKey {
            block,
            tx_index: 0,
            log_index: 0,
        }
    }

    fn fill(block: u64, sold: Address, qs: u128, bought: Address, qb: u128) -> Event {
        Event::Fill(Fill {
            key: key(block),
            timestamp: block * 10,
            venue: 0,
            sold_token: sold,
            sold_amount: qs,
            bought_token: bought,
            bought_amount: qb,
        })
    }

    fn price(token: Address, block: u64, usd: u128) -> PricePoint {
        PricePoint {
            token,
            timestamp: block * 10,
            price: usd * SCALE,
        }
    }

    fn params(from: u64, to: u64) -> ScoreParams {
        ScoreParams {
            chain_id: crate::ROBINHOOD_CHAIN_ID,
            wallet: WALLET,
            from_block: from,
            to_block: to,
            to_timestamp: to * 10,
            quote: [USD].into(),
            marks: vec![],
        }
    }

    #[test]
    fn scores_a_simple_history() {
        let events = vec![
            Event::Transfer(Transfer {
                key: key(1),
                timestamp: 10,
                token: USD,
                amount: 1_000 * SCALE,
                direction: Direction::In,
            }),
            // buy 10 TSLA @ $100
            fill(2, USD, 1_000 * SCALE, TSLA, 10 * SCALE),
            // sell 5 @ $80 (loss $100)
            fill(3, TSLA, 5 * SCALE, USD, 400 * SCALE),
            // sell 5 @ $120 (win $100)
            fill(4, TSLA, 5 * SCALE, USD, 600 * SCALE),
        ];
        let prices = PriceBook::new([
            price(USD, 1, 1),
            price(USD, 2, 1),
            price(USD, 3, 1),
            price(USD, 4, 1),
            price(TSLA, 2, 100),
            price(TSLA, 3, 80),
            price(TSLA, 4, 120),
        ]);
        let r = score_wallet(&params(0, 4), &events, &prices);

        assert_eq!(r.realized_pnl, 0);
        assert_eq!(r.unrealized_pnl, 0);
        assert_eq!(r.wins, 1);
        assert_eq!(r.losses, 1);
        assert_eq!(r.fill_count, 3);
        assert_eq!(r.volume_usd, 2_000 * SCALE);
        // At block 3: realized −100, 5 TSLA @ 80 vs cost 500 → −100. Total −200.
        assert_eq!(r.max_drawdown_usd, 200 * SCALE);
        // Peak capital deployed was $1,000 → 2,000 bps.
        assert_eq!(r.max_drawdown_bps, Some(2_000));
        assert_eq!(r.flags & flags::PARTIAL, 0);
        assert_eq!((r.first_block, r.last_block), (1, 4));
    }

    #[test]
    fn unpriced_fills_flag_partial() {
        let events = vec![fill(1, USD, SCALE, TSLA, SCALE)];
        let r = score_wallet(&params(0, 1), &events, &PriceBook::default());
        assert_eq!(r.unpriced_fills, 1);
        assert_ne!(r.flags & flags::PARTIAL, 0);
    }

    #[test]
    fn window_counts_only_inside_events() {
        let events = vec![
            fill(1, USD, 100 * SCALE, TSLA, SCALE),
            fill(5, TSLA, SCALE, USD, 150 * SCALE),
        ];
        let prices = PriceBook::new([price(TSLA, 1, 100), price(USD, 5, 1)]);
        let r = score_wallet(&params(3, 5), &events, &prices);
        // Cost basis from block 1 is used; gain realized inside the window.
        assert_eq!(r.realized_pnl, 50 * SCALE as i128);
        assert_eq!(r.fill_count, 1);
        assert_eq!(r.wins, 1);
    }

    #[test]
    fn quote_leg_sets_cost_basis() {
        // Market says TSLA is $110, but the wallet paid exactly $100 USD.
        let events = vec![
            fill(1, USD, 100 * SCALE, TSLA, SCALE),
            fill(2, TSLA, SCALE, USD, 130 * SCALE),
        ];
        let prices =
            PriceBook::new([price(TSLA, 1, 110), price(TSLA, 2, 130)]).with_fixed(USD, SCALE);
        let r = score_wallet(&params(0, 2), &events, &prices);
        assert_eq!(r.realized_pnl, 30 * SCALE as i128);
        assert_eq!(r.volume_usd, 230 * SCALE);
    }

    #[test]
    fn is_order_independent() {
        let a = fill(1, USD, 100 * SCALE, TSLA, SCALE);
        let b = fill(2, TSLA, SCALE, USD, 90 * SCALE);
        let prices = PriceBook::new([price(TSLA, 1, 100), price(USD, 2, 1)]);
        let r1 = score_wallet(&params(0, 2), &[a.clone(), b.clone()], &prices);
        let r2 = score_wallet(&params(0, 2), &[b, a], &prices);
        assert_eq!(r1, r2);
    }
}
