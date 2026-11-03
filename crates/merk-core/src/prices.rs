//! Declared price inputs and the lookup rule (spec §3).

use std::collections::BTreeMap;

use crate::fixed::{mul_div, value};
use crate::types::{Address, Fill, PricePoint};
use crate::SCALE;

/// Maximum age of a price point, in seconds.
pub const MAX_PRICE_AGE: u64 = 3600;

/// Price points indexed by token, sorted by timestamp.
#[derive(Clone, Debug, Default)]
pub struct PriceBook {
    series: BTreeMap<Address, Vec<(u64, u128)>>,
    fixed: BTreeMap<Address, u128>,
}

impl PriceBook {
    /// Build from an unordered set of price points. Later duplicates of the
    /// same `(token, timestamp)` are dropped.
    pub fn new(points: impl IntoIterator<Item = PricePoint>) -> Self {
        let mut series: BTreeMap<Address, Vec<(u64, u128)>> = BTreeMap::new();
        for p in points {
            series
                .entry(p.token)
                .or_default()
                .push((p.timestamp, p.price));
        }
        for v in series.values_mut() {
            v.sort_by_key(|&(t, _)| t);
            v.dedup_by_key(|&mut (t, _)| t);
        }
        PriceBook {
            series,
            fixed: BTreeMap::new(),
        }
    }

    /// Price of `token` at time `t`: the latest point at or before `t` and no
    /// older than [`MAX_PRICE_AGE`]. `None` means unpriced.
    pub fn price_at(&self, token: &Address, t: u64) -> Option<u128> {
        if let Some(&p) = self.fixed.get(token) {
            return Some(p);
        }
        let s = self.series.get(token)?;
        let idx = s.partition_point(|&(ts, _)| ts <= t);
        let (ts, price) = *s.get(idx.checked_sub(1)?)?;
        (t - ts <= MAX_PRICE_AGE).then_some(price)
    }

    /// Latest price of `token` at or before `t` with **no** age limit. Used
    /// only for valuing held inventory (spec §6.1), so a position keeps its
    /// last mark through quiet periods instead of dropping to cost.
    pub fn mark_at(&self, token: &Address, t: u64) -> Option<u128> {
        if let Some(&p) = self.fixed.get(token) {
            return Some(p);
        }
        let s = self.series.get(token)?;
        let idx = s.partition_point(|&(ts, _)| ts <= t);
        s.get(idx.checked_sub(1)?).map(|&(_, p)| p)
    }

    /// Declare a fixed price for `token` at all times (quote assets, spec §3).
    pub fn with_fixed(mut self, token: Address, price: u128) -> Self {
        self.fixed.insert(token, price);
        self
    }

    /// All inputs in canonical order: fixed prices first (as `timestamp = 0`),
    /// then series points by (token, timestamp).
    pub fn points(&self) -> impl Iterator<Item = PricePoint> + '_ {
        let fixed = self.fixed.iter().map(|(&token, &price)| PricePoint {
            token,
            timestamp: 0,
            price,
        });
        fixed.chain(self.series.iter().flat_map(|(token, s)| {
            s.iter().map(move |&(timestamp, price)| PricePoint {
                token: *token,
                timestamp,
                price,
            })
        }))
    }

    /// Number of series points (excluding fixed prices).
    pub fn len(&self) -> usize {
        self.series.values().map(Vec::len).sum()
    }

    /// True if there are no series points.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Smallest USD leg a fill needs to contribute to price derivation.
pub const MIN_TRADE_USD: u128 = 10 * SCALE;
/// Trailing window over which samples are pooled, in seconds.
pub const PRICE_WINDOW: u64 = 600;
/// Minimum samples in the window for a point to exist.
pub const MIN_SAMPLES: usize = 3;
/// Minimum distinct wallets among those samples.
pub const MIN_WALLETS: usize = 2;

/// One fill's implied unit price for one token.
#[derive(Clone, Copy, Debug)]
struct Sample {
    ts: u64,
    block: u64,
    wallet: Address,
    price: u128,
    /// True if the trader bought the priced token.
    buy: bool,
}

/// `(other token, its amount, the paired leg's amount, other token was bought)`
/// if `pair` is on exactly one side.
fn against(f: &Fill, pair: Address) -> Option<(Address, u128, u128, bool)> {
    if f.sold_token == pair && f.bought_token != pair {
        Some((f.bought_token, f.bought_amount, f.sold_amount, true))
    } else if f.bought_token == pair && f.sold_token != pair {
        Some((f.sold_token, f.sold_amount, f.bought_amount, false))
    } else {
        None
    }
}

/// Turn per-token samples into price points (spec §3.1 step 3).
fn points_from_samples(samples: BTreeMap<Address, Vec<Sample>>) -> Vec<PricePoint> {
    let mut out = Vec::new();
    for (token, mut s) in samples {
        s.sort_by_key(|x| (x.ts, x.block, x.wallet, x.price, x.buy));
        let mut lo = 0;
        let mut i = 0;
        while i < s.len() {
            // Last sample of this block.
            let block = s[i].block;
            let mut j = i;
            while j + 1 < s.len() && s[j + 1].block == block {
                j += 1;
            }
            let ts = s[j].ts;
            while s[lo].ts + PRICE_WINDOW < ts {
                lo += 1;
            }
            let window = &s[lo..=j];
            let wallets: std::collections::BTreeSet<_> = window.iter().map(|x| x.wallet).collect();
            let two_way = window.iter().any(|x| x.buy) && window.iter().any(|x| !x.buy);
            if window.len() >= MIN_SAMPLES && wallets.len() >= MIN_WALLETS && two_way {
                let mut prices: Vec<u128> = window.iter().map(|x| x.price).collect();
                prices.sort_unstable();
                out.push(PricePoint {
                    token,
                    timestamp: ts,
                    price: prices[(prices.len() - 1) / 2],
                });
            }
            i = j + 1;
        }
    }
    out
}

/// Derive price points from on-chain fills (spec §3.1).
///
/// `fills` pairs each fill with the wallet that made it.
///
/// 1. **Direct samples:** a fill against `quote` (fixed at 1 USD) whose quote
///    leg is at least [`MIN_TRADE_USD`] gives the other token's unit price.
/// 2. **Bridged samples:** a fill against a `bridges` token gives a unit price
///    by valuing the bridge leg at the bridge token's direct price.
/// 3. **Points:** for each token and each block with a sample, the price is
///    the lower median of all samples in the trailing [`PRICE_WINDOW`],
///    provided there are at least [`MIN_SAMPLES`] samples from at least
///    [`MIN_WALLETS`] distinct wallets, including at least one buy and one
///    sell of the token.
///
/// The returned book has `quote` fixed at 1 USD.
pub fn derive_from_fills(
    fills: &[(Address, Fill)],
    quote: Address,
    bridges: &[Address],
) -> PriceBook {
    let mut direct: BTreeMap<Address, Vec<Sample>> = BTreeMap::new();
    for (wallet, f) in fills {
        let Some((token, qty, usd, buy)) = against(f, quote) else {
            continue;
        };
        if usd < MIN_TRADE_USD || qty == 0 {
            continue;
        }
        if let Some(price) = mul_div(usd, SCALE, qty) {
            direct.entry(token).or_default().push(Sample {
                ts: f.timestamp,
                block: f.key.block,
                wallet: *wallet,
                price,
                buy,
            });
        }
    }

    // Bridge tokens are priced from direct samples only.
    let bridge_samples: BTreeMap<Address, Vec<Sample>> = direct
        .iter()
        .filter(|(t, _)| bridges.contains(t))
        .map(|(t, s)| (*t, s.clone()))
        .collect();
    let bridge_book = PriceBook::new(points_from_samples(bridge_samples));

    let mut all = direct;
    for (wallet, f) in fills {
        for &b in bridges {
            let Some((token, qty, b_amt, buy)) = against(f, b) else {
                continue;
            };
            if token == quote || bridges.contains(&token) || qty == 0 {
                continue;
            }
            let Some(usd) = bridge_book
                .price_at(&b, f.timestamp)
                .and_then(|p| value(b_amt, p))
            else {
                continue;
            };
            if usd < MIN_TRADE_USD {
                continue;
            }
            if let Some(price) = mul_div(usd, SCALE, qty) {
                all.entry(token).or_default().push(Sample {
                    ts: f.timestamp,
                    block: f.key.block,
                    wallet: *wallet,
                    price,
                    buy,
                });
            }
        }
    }

    PriceBook::new(points_from_samples(all)).with_fixed(quote, SCALE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok() -> Address {
        Address([1; 20])
    }

    #[test]
    fn lookup_rule() {
        let book = PriceBook::new([
            PricePoint {
                token: tok(),
                timestamp: 100,
                price: 5,
            },
            PricePoint {
                token: tok(),
                timestamp: 200,
                price: 7,
            },
        ]);
        assert_eq!(book.price_at(&tok(), 99), None);
        assert_eq!(book.price_at(&tok(), 100), Some(5));
        assert_eq!(book.price_at(&tok(), 199), Some(5));
        assert_eq!(book.price_at(&tok(), 200), Some(7));
        assert_eq!(book.price_at(&tok(), 200 + MAX_PRICE_AGE), Some(7));
        assert_eq!(book.price_at(&tok(), 201 + MAX_PRICE_AGE), None);
        assert_eq!(book.price_at(&Address([2; 20]), 150), None);
    }

    use crate::types::EventKey;

    const USD: Address = Address([0xAA; 20]);
    const WETH: Address = Address([0xEE; 20]);
    const TSLA: Address = Address([0x02; 20]);
    const MEME: Address = Address([0x03; 20]);
    const A: Address = Address([0x51; 20]);
    const B: Address = Address([0x52; 20]);

    fn fill(block: u64, sold: Address, qs: u128, bought: Address, qb: u128) -> Fill {
        Fill {
            key: EventKey {
                block,
                tx_index: 0,
                log_index: 0,
            },
            timestamp: block,
            venue: 0,
            sold_token: sold,
            sold_amount: qs,
            bought_token: bought,
            bought_amount: qb,
        }
    }

    #[test]
    fn median_resists_a_dust_fill() {
        let fills = [
            (A, fill(1, USD, 100 * SCALE, TSLA, SCALE)),
            (B, fill(2, TSLA, SCALE, USD, 102 * SCALE)),
            // $50 for 214,780 wei of TSLA: absurd implied price
            (A, fill(3, USD, 50 * SCALE, TSLA, 214_780)),
        ];
        let book = derive_from_fills(&fills, USD, &[]);
        assert_eq!(book.price_at(&TSLA, 3), Some(102 * SCALE));
        assert_eq!(book.price_at(&USD, 999_999), Some(SCALE));
    }

    #[test]
    fn one_way_streams_are_unpriced() {
        // Many wallets only ever buy, at an absurd implied price: no point.
        let fills = [
            (A, fill(1, USD, 266 * SCALE, TSLA, 8_500_000)),
            (B, fill(2, USD, 266 * SCALE, TSLA, 5_200_000)),
            (A, fill(3, USD, 266 * SCALE, TSLA, 7_300_000)),
        ];
        assert_eq!(derive_from_fills(&fills, USD, &[]).price_at(&TSLA, 3), None);
    }

    #[test]
    fn needs_samples_and_wallets() {
        // three fills, one wallet: no price
        let one_wallet = [
            (A, fill(1, USD, 100 * SCALE, TSLA, SCALE)),
            (A, fill(2, USD, 100 * SCALE, TSLA, SCALE)),
            (A, fill(3, USD, 100 * SCALE, TSLA, SCALE)),
        ];
        assert_eq!(
            derive_from_fills(&one_wallet, USD, &[]).price_at(&TSLA, 3),
            None
        );
        // two fills: no price
        let two = [
            (A, fill(1, USD, 100 * SCALE, TSLA, SCALE)),
            (B, fill(2, USD, 100 * SCALE, TSLA, SCALE)),
        ];
        assert_eq!(derive_from_fills(&two, USD, &[]).price_at(&TSLA, 2), None);
        // dust is ignored entirely
        let dust = [
            (A, fill(1, USD, SCALE, TSLA, SCALE)),
            (B, fill(2, USD, SCALE, TSLA, SCALE)),
            (A, fill(3, USD, SCALE, TSLA, SCALE)),
        ];
        assert_eq!(derive_from_fills(&dust, USD, &[]).price_at(&TSLA, 3), None);
    }

    #[test]
    fn window_expires_old_samples() {
        let fills = [
            (A, fill(1, USD, 100 * SCALE, TSLA, SCALE)),
            (B, fill(2, TSLA, SCALE, USD, 100 * SCALE)),
            (A, fill(3, USD, 100 * SCALE, TSLA, SCALE)),
            // far later: only one sample in window, no new point
            (
                B,
                fill(3 + PRICE_WINDOW + 10, USD, 200 * SCALE, TSLA, SCALE),
            ),
        ];
        let book = derive_from_fills(&fills, USD, &[]);
        assert_eq!(book.price_at(&TSLA, 3), Some(100 * SCALE));
        assert_eq!(
            book.price_at(&TSLA, 3 + PRICE_WINDOW + 10),
            Some(100 * SCALE)
        );
    }

    #[test]
    fn bridges_through_weth() {
        let fills = [
            (A, fill(1, USD, 3_000 * SCALE, WETH, SCALE)),
            (B, fill(2, USD, 3_000 * SCALE, WETH, SCALE)),
            (A, fill(3, USD, 3_000 * SCALE, WETH, SCALE)),
            (B, fill(4, WETH, SCALE, USD, 3_000 * SCALE)),
            (A, fill(5, WETH, SCALE / 100, MEME, 1_000 * SCALE)),
            (B, fill(6, WETH, SCALE / 100, MEME, 1_000 * SCALE)),
            (A, fill(7, MEME, 1_000 * SCALE, WETH, SCALE / 100)),
        ];
        let book = derive_from_fills(&fills, USD, &[WETH]);
        assert_eq!(book.price_at(&WETH, 4), Some(3_000 * SCALE));
        assert_eq!(book.price_at(&MEME, 7), Some(3 * SCALE / 100));
    }
}
