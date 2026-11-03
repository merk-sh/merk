//! Declared price inputs and the lookup rule (spec §3).

use std::collections::BTreeMap;

use crate::types::{Address, PricePoint};

/// Maximum age of a price point, in seconds.
pub const MAX_PRICE_AGE: u64 = 3600;

/// Price points indexed by token, sorted by timestamp.
#[derive(Clone, Debug, Default)]
pub struct PriceBook {
    series: BTreeMap<Address, Vec<(u64, u128)>>,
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
        PriceBook { series }
    }

    /// Price of `token` at time `t`: the latest point at or before `t` and no
    /// older than [`MAX_PRICE_AGE`]. `None` means unpriced.
    pub fn price_at(&self, token: &Address, t: u64) -> Option<u128> {
        let s = self.series.get(token)?;
        let idx = s.partition_point(|&(ts, _)| ts <= t);
        let (ts, price) = *s.get(idx.checked_sub(1)?)?;
        (t - ts <= MAX_PRICE_AGE).then_some(price)
    }

    /// All points, in canonical (token, timestamp) order.
    pub fn points(&self) -> impl Iterator<Item = PricePoint> + '_ {
        self.series.iter().flat_map(|(token, s)| {
            s.iter().map(move |&(timestamp, price)| PricePoint {
                token: *token,
                timestamp,
                price,
            })
        })
    }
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
}
