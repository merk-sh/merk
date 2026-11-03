//! Epochs, per-wallet epoch summaries and window folding (spec §6).
//!
//! An **epoch** is a contiguous block range whose root is committed on chain.
//! A wallet's state is carried from epoch to epoch; each epoch in which the
//! wallet trades or holds a marked position produces one [`EpochSummary`].
//! Summaries carry running totals, so:
//!
//! - additive window metrics are differences of two summaries,
//! - drawdown over a window is a fold over that window's summaries,
//! - nothing ever needs the raw event history again.

use std::collections::BTreeSet;

use tiny_keccak::{Hasher, Keccak};

use crate::fixed::{mul_div, to_unsigned, value};
use crate::ledger::Ledger;
use crate::prices::PriceBook;
use crate::types::{flags, Address, CorporateAction, Direction, Event, Fill};
use crate::SPEC_VERSION;

/// Everything about a wallet that carries across epochs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WalletState {
    /// Positions and realized PnL.
    pub ledger: Ledger,
    /// Σ priced fill value.
    pub cum_volume_usd: u128,
    /// Winning closing disposals.
    pub cum_wins: u64,
    /// Losing closing disposals.
    pub cum_losses: u64,
    /// Fills, priced or not.
    pub cum_fills: u64,
    /// Fills skipped for missing prices.
    pub cum_unpriced_fills: u64,
    /// Valuation level (realized + unrealized) at the last epoch close.
    pub close_level: i128,
    /// All-time peak level.
    pub peak_level: i128,
    /// All-time max drawdown.
    pub max_drawdown: u128,
    /// All-time max capital deployed.
    pub max_capital: u128,
    /// First block with any event (0 if none yet).
    pub first_block: u64,
    /// Last block with any event.
    pub last_block: u64,
    /// Epoch of the wallet's latest summary.
    pub last_epoch: Option<u64>,
    /// Last block through which corporate actions have been applied.
    pub through_block: u64,
}

/// Inputs that define one epoch for one wallet.
#[derive(Clone, Debug)]
pub struct EpochParams {
    /// Chain ID.
    pub chain_id: u64,
    /// Wallet.
    pub wallet: Address,
    /// Epoch number.
    pub epoch: u64,
    /// Last block of the epoch.
    pub to_block: u64,
    /// Timestamp of the epoch close.
    pub close_timestamp: u64,
    /// Declared quote assets.
    pub quote: BTreeSet<Address>,
}

/// One wallet's committed summary of one epoch (spec §8).
///
/// `cum_*` and `all_*` fields are running totals through this epoch's close.
/// `open/close/high/low_level` and `intra_drawdown` describe the valuation
/// path inside this epoch only.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EpochSummary {
    /// Spec version used.
    pub spec_version: u16,
    /// Chain ID.
    pub chain_id: u64,
    /// Wallet.
    pub wallet: Address,
    /// Epoch number.
    pub epoch: u64,
    /// Epoch of this wallet's previous summary, if any.
    pub prev_epoch: Option<u64>,
    /// First block with any event for the wallet.
    pub first_block: u64,
    /// Last block with any event for the wallet.
    pub last_block: u64,
    /// Running realized PnL.
    pub cum_realized_pnl: i128,
    /// Running Σ fill value.
    pub cum_volume_usd: u128,
    /// Running proceeds from inventory with no cost basis.
    pub cum_untracked_proceeds: u128,
    /// Running wins.
    pub cum_wins: u64,
    /// Running losses.
    pub cum_losses: u64,
    /// Running fills.
    pub cum_fills: u64,
    /// Running unpriced fills.
    pub cum_unpriced_fills: u64,
    /// Unrealized PnL at close.
    pub unrealized_pnl: i128,
    /// Level at the start of the epoch (previous close).
    pub open_level: i128,
    /// Level at close.
    pub close_level: i128,
    /// Highest observed level in the epoch.
    pub high_level: i128,
    /// Lowest observed level in the epoch.
    pub low_level: i128,
    /// Max drawdown observed within the epoch alone.
    pub intra_drawdown: u128,
    /// Max capital deployed during the epoch.
    pub capital_max: u128,
    /// All-time peak level through close.
    pub all_peak_level: i128,
    /// All-time max drawdown through close.
    pub all_max_drawdown: u128,
    /// All-time max capital deployed through close.
    pub all_max_capital: u128,
    /// Cumulative record flags.
    pub flags: u32,
    /// Hash of the carried state at close (spec §9.1), linking epochs.
    pub state_hash: [u8; 32],
}

impl EpochSummary {
    /// `cum_realized_pnl + unrealized_pnl`.
    pub fn total_pnl(&self) -> i128 {
        self.cum_realized_pnl.saturating_add(self.unrealized_pnl)
    }
}

/// USD value of a fill (spec §5.1): a quote-asset leg if there is one,
/// otherwise the lower of the two legs when both are priced, otherwise
/// whichever leg is priced.
pub fn fill_value(f: &Fill, prices: &PriceBook, quote: &BTreeSet<Address>) -> Option<u128> {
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
    // Neither leg is a quote asset: when both are priced take the lower
    // value, so one mispriced leg cannot inflate volume or gains.
    match (
        leg(&f.bought_token, f.bought_amount),
        leg(&f.sold_token, f.sold_amount),
    ) {
        (Some(b), Some(s)) => Some(b.min(s)),
        (b, s) => b.or(s),
    }
}

/// Canonical hash of carried state (spec §9.1).
pub fn state_hash(s: &WalletState) -> [u8; 32] {
    let mut h = Keccak::v256();
    h.update(&[0x00, 0x04]);
    for (token, p) in s.ledger.positions() {
        h.update(&token.0);
        h.update(&p.tracked_qty.to_be_bytes());
        h.update(&p.tracked_cost.to_be_bytes());
        h.update(&p.untracked_qty.to_be_bytes());
    }
    h.update(&s.ledger.realized_pnl.to_be_bytes());
    h.update(&s.ledger.untracked_proceeds.to_be_bytes());
    h.update(&[s.ledger.inventory_deficit as u8]);
    for v in [s.cum_volume_usd, s.max_drawdown, s.max_capital] {
        h.update(&v.to_be_bytes());
    }
    for v in [
        s.cum_wins,
        s.cum_losses,
        s.cum_fills,
        s.cum_unpriced_fills,
        s.first_block,
        s.last_block,
        s.through_block,
    ] {
        h.update(&v.to_be_bytes());
    }
    for v in [s.close_level, s.peak_level] {
        h.update(&v.to_be_bytes());
    }
    let mut out = [0u8; 32];
    h.finalize(&mut out);
    out
}

struct Path {
    high: i128,
    low: i128,
    peak: i128,
    intra: u128,
    capital: u128,
}

/// Advance `state` through one epoch.
///
/// `events` are the wallet's events inside the epoch (any order).
/// `actions` are the corporate actions declared for the chain (any order);
/// those with an effective block in the epoch are applied before any event in
/// the same block.
///
/// Returns a summary if the wallet traded or moved tokens in the epoch, or
/// holds a marked non-quote position at close. Otherwise the epoch leaves no
/// trace and `state` is unchanged.
pub fn advance(
    state: &mut WalletState,
    p: &EpochParams,
    events: &[Event],
    prices: &PriceBook,
    actions: &[CorporateAction],
) -> Option<EpochSummary> {
    let quote = &p.quote;
    let mut events: Vec<&Event> = events.iter().collect();
    events.sort_by_key(|e| e.key());
    let mut actions: Vec<&CorporateAction> = actions
        .iter()
        .filter(|a| a.block > state.through_block && a.block <= p.to_block)
        .collect();
    actions.sort_by_key(|a| (a.block, a.token));

    if events.is_empty() && !state.ledger.is_exposed(prices, quote, p.close_timestamp) {
        return None;
    }

    let open = state.close_level;
    let level = |s: &WalletState, t: u64| {
        s.ledger
            .realized_pnl
            .saturating_add(s.ledger.unrealized_pnl(prices, t))
    };
    let mut path = Path {
        high: open,
        low: open,
        peak: open,
        intra: 0,
        capital: state.ledger.capital_deployed(quote),
    };
    // Capital held at the open counts toward the all-time maximum too, so a
    // window fold over every epoch always equals the all-time values.
    state.max_capital = state.max_capital.max(path.capital);
    let observe = |s: &mut WalletState, path: &mut Path, t: u64| {
        let x = level(s, t);
        path.high = path.high.max(x);
        path.low = path.low.min(x);
        path.peak = path.peak.max(x);
        path.intra = path.intra.max(to_unsigned(path.peak.saturating_sub(x)));
        let cap = s.ledger.capital_deployed(quote);
        path.capital = path.capital.max(cap);
        s.peak_level = s.peak_level.max(x);
        s.max_drawdown = s
            .max_drawdown
            .max(to_unsigned(s.peak_level.saturating_sub(x)));
        s.max_capital = s.max_capital.max(cap);
    };

    let mut ai = 0;
    let mut i = 0;
    while i < events.len() {
        let block = events[i].key().block;
        let ts = events[i].timestamp();
        while ai < actions.len() && actions[ai].block <= block {
            state.ledger.split(
                actions[ai].token,
                actions[ai].numerator,
                actions[ai].denominator,
            );
            ai += 1;
        }
        while i < events.len() && events[i].key().block == block {
            apply_event(state, events[i], prices, quote);
            i += 1;
        }
        if state.first_block == 0 {
            state.first_block = block;
        }
        state.last_block = state.last_block.max(block);
        observe(state, &mut path, ts);
    }
    for a in &actions[ai..] {
        state.ledger.split(a.token, a.numerator, a.denominator);
    }
    observe(state, &mut path, p.close_timestamp);

    state.through_block = p.to_block;
    let close = level(state, p.close_timestamp);
    state.close_level = close;
    let prev_epoch = state.last_epoch;
    state.last_epoch = Some(p.epoch);

    let mut f = 0;
    if state.cum_unpriced_fills > 0 {
        f |= flags::PARTIAL;
    }
    if state.ledger.inventory_deficit {
        f |= flags::INVENTORY_DEFICIT;
    }
    if state.ledger.untracked_proceeds > state.cum_volume_usd / 2 {
        f |= flags::UNTRACKED_HEAVY;
    }

    Some(EpochSummary {
        spec_version: SPEC_VERSION,
        chain_id: p.chain_id,
        wallet: p.wallet,
        epoch: p.epoch,
        prev_epoch,
        first_block: state.first_block,
        last_block: state.last_block,
        cum_realized_pnl: state.ledger.realized_pnl,
        cum_volume_usd: state.cum_volume_usd,
        cum_untracked_proceeds: state.ledger.untracked_proceeds,
        cum_wins: state.cum_wins,
        cum_losses: state.cum_losses,
        cum_fills: state.cum_fills,
        cum_unpriced_fills: state.cum_unpriced_fills,
        unrealized_pnl: state.ledger.unrealized_pnl(prices, p.close_timestamp),
        open_level: open,
        close_level: close,
        high_level: path.high,
        low_level: path.low,
        intra_drawdown: path.intra,
        capital_max: path.capital,
        all_peak_level: state.peak_level,
        all_max_drawdown: state.max_drawdown,
        all_max_capital: state.max_capital,
        flags: f,
        state_hash: state_hash(state),
    })
}

fn apply_event(state: &mut WalletState, e: &Event, prices: &PriceBook, quote: &BTreeSet<Address>) {
    match e {
        Event::Fill(f) => {
            state.cum_fills += 1;
            let Some(v) = fill_value(f, prices, quote) else {
                state.cum_unpriced_fills += 1;
                return;
            };
            let o = state.ledger.apply_fill(
                f.sold_token,
                f.sold_amount,
                f.bought_token,
                f.bought_amount,
                v,
            );
            state.cum_volume_usd = state.cum_volume_usd.saturating_add(v);
            if let Some(pnl) = o.realized {
                if !quote.contains(&f.sold_token) {
                    match pnl.signum() {
                        1 => state.cum_wins += 1,
                        -1 => state.cum_losses += 1,
                        _ => {}
                    }
                }
            }
        }
        Event::Transfer(t) => match t.direction {
            Direction::In => {
                let cost = prices
                    .price_at(&t.token, t.timestamp)
                    .and_then(|p| value(t.amount, p));
                state.ledger.transfer_in(t.token, t.amount, cost);
            }
            Direction::Out => state.ledger.transfer_out(t.token, t.amount),
        },
    }
}

/// Metrics for one wallet over an epoch window `[from_epoch, to_epoch]`
/// (spec §6.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowStats {
    /// First epoch of the window.
    pub from_epoch: u64,
    /// Last epoch of the window.
    pub to_epoch: u64,
    /// Realized PnL inside the window.
    pub realized_pnl: i128,
    /// Unrealized PnL at the last summary's close.
    pub unrealized_pnl: i128,
    /// Fill value inside the window.
    pub volume_usd: u128,
    /// Untracked proceeds inside the window.
    pub untracked_proceeds: u128,
    /// Wins inside the window.
    pub wins: u64,
    /// Losses inside the window.
    pub losses: u64,
    /// Fills inside the window.
    pub fill_count: u64,
    /// Unpriced fills inside the window.
    pub unpriced_fills: u64,
    /// Max drawdown inside the window (USD).
    pub max_drawdown_usd: u128,
    /// Max drawdown relative to max capital deployed in the window.
    pub max_drawdown_bps: Option<u32>,
    /// Max capital deployed in the window.
    pub max_capital: u128,
    /// Epochs in the window with a summary.
    pub active_epochs: u64,
    /// First block of any event for the wallet (all time).
    pub first_block: u64,
    /// Flags as of the last summary.
    pub flags: u32,
}

impl WindowStats {
    /// Win rate in basis points.
    pub fn win_rate_bps(&self) -> Option<u32> {
        let n = self.wins + self.losses;
        (n > 0).then(|| (self.wins * 10_000 / n) as u32)
    }
}

/// Fold a wallet's summaries into window metrics.
///
/// `prior` is the wallet's latest summary before `from_epoch` (None if there
/// is none). `window` is every summary with epoch in `[from_epoch, to_epoch]`,
/// in ascending order. Returns None if `window` is empty.
pub fn fold_window(
    from_epoch: u64,
    to_epoch: u64,
    prior: Option<&EpochSummary>,
    window: &[EpochSummary],
) -> Option<WindowStats> {
    let last = window.last()?;
    let base = |f: fn(&EpochSummary) -> u128| prior.map_or(0, f);
    let base_u = |f: fn(&EpochSummary) -> u64| prior.map_or(0, f);

    let mut peak = prior.map_or(window[0].open_level, |p| p.close_level);
    let mut dd = 0u128;
    let mut capital = 0u128;
    for s in window {
        dd = dd
            .max(s.intra_drawdown)
            .max(to_unsigned(peak.saturating_sub(s.low_level)));
        peak = peak.max(s.high_level);
        capital = capital.max(s.capital_max);
    }

    Some(WindowStats {
        from_epoch,
        to_epoch,
        realized_pnl: last
            .cum_realized_pnl
            .saturating_sub(prior.map_or(0, |p| p.cum_realized_pnl)),
        unrealized_pnl: last.unrealized_pnl,
        volume_usd: last
            .cum_volume_usd
            .saturating_sub(base(|p| p.cum_volume_usd)),
        untracked_proceeds: last
            .cum_untracked_proceeds
            .saturating_sub(base(|p| p.cum_untracked_proceeds)),
        wins: last.cum_wins - base_u(|p| p.cum_wins),
        losses: last.cum_losses - base_u(|p| p.cum_losses),
        fill_count: last.cum_fills - base_u(|p| p.cum_fills),
        unpriced_fills: last.cum_unpriced_fills - base_u(|p| p.cum_unpriced_fills),
        max_drawdown_usd: dd,
        max_drawdown_bps: (capital > 0)
            .then(|| mul_div(dd, 10_000, capital).map(|x| x.min(u32::MAX as u128 - 1) as u32))
            .flatten(),
        max_capital: capital,
        active_epochs: window.len() as u64,
        first_block: last.first_block,
        flags: last.flags,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{EventKey, PricePoint, Transfer};
    use crate::SCALE;

    const USD: Address = Address([0xAA; 20]);
    const TSLA: Address = Address([0x02; 20]);
    const WALLET: Address = Address([0x77; 20]);
    const H: u64 = 3600;

    fn fill(block: u64, ts: u64, sold: Address, qs: u128, bought: Address, qb: u128) -> Event {
        Event::Fill(Fill {
            key: EventKey {
                block,
                tx_index: 0,
                log_index: 0,
            },
            timestamp: ts,
            venue: 0,
            sold_token: sold,
            sold_amount: qs,
            bought_token: bought,
            bought_amount: qb,
        })
    }

    fn params(epoch: u64) -> EpochParams {
        EpochParams {
            chain_id: crate::ROBINHOOD_CHAIN_ID,
            wallet: WALLET,
            epoch,
            to_block: (epoch + 1) * 100 - 1,
            close_timestamp: (epoch + 1) * H - 1,
            quote: [USD].into(),
        }
    }

    fn tsla(ts: u64, usd: u128) -> PricePoint {
        PricePoint {
            token: TSLA,
            timestamp: ts,
            price: usd * SCALE,
        }
    }

    /// Run epochs 0..n with the given events and prices.
    fn run(n: u64, events: &[Event], prices: &PriceBook) -> Vec<EpochSummary> {
        let mut st = WalletState::default();
        (0..n)
            .filter_map(|e| {
                let ev: Vec<Event> = events
                    .iter()
                    .filter(|x| x.key().block / 100 == e)
                    .cloned()
                    .collect();
                advance(&mut st, &params(e), &ev, prices, &[])
            })
            .collect()
    }

    #[test]
    fn running_totals_and_levels() {
        // epoch 0: buy 10 TSLA @100; epoch 1: price 80; epoch 2: sell all @120
        let events = [
            fill(10, 10, USD, 1_000 * SCALE, TSLA, 10 * SCALE),
            fill(210, 2 * H + 10, TSLA, 10 * SCALE, USD, 1_200 * SCALE),
        ];
        let prices = PriceBook::new([tsla(10, 100), tsla(H + 10, 80), tsla(2 * H + 10, 120)])
            .with_fixed(USD, SCALE);
        let s = run(3, &events, &prices);
        assert_eq!(s.len(), 3, "epoch 1 has no trades but an exposed position");
        assert_eq!(s[1].prev_epoch, Some(0));
        assert_eq!(s[1].close_level, -200 * SCALE as i128);
        assert_eq!(s[2].cum_realized_pnl, 200 * SCALE as i128);
        assert_eq!(s[2].all_max_drawdown, 200 * SCALE);
        assert_eq!(s[2].cum_wins, 1);
    }

    #[test]
    fn flat_wallets_leave_no_summary() {
        let events = [
            fill(10, 10, USD, 100 * SCALE, TSLA, SCALE),
            fill(20, 20, TSLA, SCALE, USD, 110 * SCALE),
        ];
        let prices = PriceBook::new([tsla(10, 100)]).with_fixed(USD, SCALE);
        let s = run(5, &events, &prices);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn window_fold_matches_direct_computation() {
        // A path with a drawdown spanning epochs and one inside an epoch.
        let events = [
            fill(10, 10, USD, 1_000 * SCALE, TSLA, 10 * SCALE), // e0 buy @100
            fill(150, H + 100, USD, 500 * SCALE, TSLA, 5 * SCALE), // e1 buy @100
            fill(250, 2 * H + 100, TSLA, 5 * SCALE, USD, 600 * SCALE), // e2 sell 5 @120
            fill(350, 3 * H + 100, TSLA, 10 * SCALE, USD, 900 * SCALE), // e3 sell 10 @90
        ];
        let prices = PriceBook::new([
            tsla(10, 100),
            tsla(H + 50, 70), // e1 dips before the buy
            tsla(H + 100, 100),
            tsla(2 * H + 100, 120),
            tsla(3 * H + 100, 90),
        ])
        .with_fixed(USD, SCALE);
        let s = run(4, &events, &prices);

        let all = fold_window(0, 3, None, &s).unwrap();
        assert_eq!(all.realized_pnl, s[3].cum_realized_pnl);
        assert_eq!(
            all.max_drawdown_usd, s[3].all_max_drawdown,
            "full-window fold equals all-time"
        );

        let w = fold_window(2, 3, Some(&s[1]), &s[2..]).unwrap();
        assert_eq!(
            w.realized_pnl,
            s[3].cum_realized_pnl - s[1].cum_realized_pnl
        );
        assert_eq!(w.fill_count, 2);
        assert_eq!(w.wins + w.losses, 2);
    }

    #[test]
    fn transfer_in_at_mark_then_gain_is_real() {
        let events = [
            Event::Transfer(Transfer {
                key: EventKey {
                    block: 10,
                    tx_index: 0,
                    log_index: 0,
                },
                timestamp: 10,
                token: TSLA,
                amount: SCALE,
                direction: Direction::In,
            }),
            fill(20, 20, TSLA, SCALE, USD, 130 * SCALE),
        ];
        let prices = PriceBook::new([tsla(10, 100), tsla(20, 130)]).with_fixed(USD, SCALE);
        let s = run(1, &events, &prices);
        assert_eq!(s[0].cum_realized_pnl, 30 * SCALE as i128);
        assert_eq!(s[0].cum_untracked_proceeds, 0);
    }

    #[test]
    fn corporate_action_rescales_holdings() {
        let events = [fill(10, 10, USD, 100 * SCALE, TSLA, SCALE)];
        // 2-for-1 split in epoch 1; post-split price halves, so valuation is flat.
        let prices = PriceBook::new([tsla(10, 100), tsla(H + 10, 50)]).with_fixed(USD, SCALE);
        let actions = [CorporateAction {
            token: TSLA,
            block: 105,
            numerator: 2,
            denominator: 1,
        }];
        let mut st = WalletState::default();
        advance(&mut st, &params(0), &events, &prices, &actions).unwrap();
        let s1 = advance(&mut st, &params(1), &[], &prices, &actions).unwrap();
        assert_eq!(st.ledger.position(&TSLA).tracked_qty, 2 * SCALE);
        assert_eq!(s1.close_level, 0);
        assert_eq!(s1.intra_drawdown, 0);
    }

    /// Tiny deterministic PRNG for property tests.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn fold_equals_all_time_on_random_paths() {
        for seed in 1..200u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let epochs = 2 + rng.next() % 8;
            let mut events = Vec::new();
            let mut points = Vec::new();
            let mut held = 0u128;
            for e in 0..epochs {
                for k in 0..(rng.next() % 4) {
                    let block = e * 100 + 10 + k * 10;
                    let ts = e * H + 10 + k * 10;
                    let px = 50 + (rng.next() % 100) as u128;
                    points.push(tsla(ts, px));
                    if held == 0 || rng.next() % 2 == 0 {
                        let q = 1 + (rng.next() % 5) as u128;
                        events.push(fill(block, ts, USD, q * px * SCALE, TSLA, q * SCALE));
                        held += q;
                    } else {
                        let q = 1 + (rng.next() % held as u64) as u128;
                        events.push(fill(block, ts, TSLA, q * SCALE, USD, q * px * SCALE));
                        held -= q;
                    }
                }
                // a price move between trades, so held positions drift
                points.push(tsla(e * H + 50, 50 + (rng.next() % 100) as u128));
            }
            let prices = PriceBook::new(points).with_fixed(USD, SCALE);
            let s = run(epochs, &events, &prices);
            if s.is_empty() {
                continue;
            }
            let last = s.last().unwrap();
            let w = fold_window(0, epochs - 1, None, &s).unwrap();
            assert_eq!(w.max_drawdown_usd, last.all_max_drawdown, "seed {seed}");
            assert_eq!(w.realized_pnl, last.cum_realized_pnl, "seed {seed}");
            assert_eq!(w.max_capital, last.all_max_capital, "seed {seed}");
            // Every summary chains to the previous one.
            for pair in s.windows(2) {
                assert_eq!(pair[1].prev_epoch, Some(pair[0].epoch));
                assert_eq!(pair[1].open_level, pair[0].close_level);
            }
        }
    }

    #[test]
    fn capital_at_open_counts_all_time() {
        // Carried in with $1,000 deployed (e.g. pre-history at mark), sold in the epoch.
        let mut st = WalletState::default();
        st.ledger.transfer_in(TSLA, 10 * SCALE, Some(1_000 * SCALE));
        let prices = PriceBook::new([tsla(10, 100)]).with_fixed(USD, SCALE);
        let ev = [fill(10, 10, TSLA, 10 * SCALE, USD, 1_000 * SCALE)];
        let s = advance(&mut st, &params(0), &ev, &prices, &[]).unwrap();
        assert_eq!(s.capital_max, 1_000 * SCALE);
        assert_eq!(s.all_max_capital, s.capital_max);
    }

    #[test]
    fn state_hash_changes_with_state() {
        let mut a = WalletState::default();
        let h0 = state_hash(&a);
        a.cum_fills = 1;
        assert_ne!(h0, state_hash(&a));
    }
}
