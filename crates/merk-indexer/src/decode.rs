//! Venue-agnostic trade reconstruction from logs.
//!
//! Instead of parsing each venue's swap amounts, we net every ERC-20
//! `Transfer` in a transaction per `(address, token)`. A transaction that
//! contains at least one known swap event is a trade; for each address that
//! ends the transaction with exactly one token down and one token up, that is
//! one collapsed [`RawFill`] (spec §4). Multi-hop routes, aggregators and
//! hook-based pools all reduce to the same net deltas.
//!
//! Swap-event emitters (pools, pool managers) and addresses that net to zero
//! (routers) are excluded. Everything else is a [`RawTransfer`].
//!
//! Known v0 limitations: native ETH moves emit no logs and are invisible;
//! addresses with more than one token up or down in a swap transaction are
//! recorded as transfers.

use std::collections::BTreeMap;

use anyhow::Result;
use merk_core::{Address, Direction, EventKey};
use ruint::aliases::U256;

use crate::rpc::{quantity, Log};

/// `Transfer(address,address,uint256)`
pub const TOPIC_TRANSFER: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
/// Uniswap V2-style `Swap(address,uint256,uint256,uint256,uint256,address)`
pub const TOPIC_SWAP_V2: &str =
    "0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822";
/// Uniswap V3-style `Swap(address,address,int256,int256,uint160,uint128,int24)`
pub const TOPIC_SWAP_V3: &str =
    "0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67";
/// Uniswap V4 PoolManager `Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24)`
pub const TOPIC_SWAP_V4: &str =
    "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f";

/// Venue identifiers stored with each fill.
pub mod venue {
    pub const AMM_V2: u16 = 2;
    pub const AMM_V3: u16 = 3;
    pub const AMM_V4: u16 = 4;
}

/// Every topic0 the indexer subscribes to.
pub const TOPICS: [&str; 4] = [TOPIC_TRANSFER, TOPIC_SWAP_V2, TOPIC_SWAP_V3, TOPIC_SWAP_V4];

fn venue_of(topic0: &str) -> Option<u16> {
    match topic0 {
        TOPIC_SWAP_V2 => Some(venue::AMM_V2),
        TOPIC_SWAP_V3 => Some(venue::AMM_V3),
        TOPIC_SWAP_V4 => Some(venue::AMM_V4),
        _ => None,
    }
}

/// A collapsed swap with raw (un-normalized) amounts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFill {
    pub key: EventKey,
    pub tx_hash: String,
    pub wallet: Address,
    pub venue: u16,
    pub sold_token: Address,
    pub sold_amount: U256,
    pub bought_token: Address,
    pub bought_amount: U256,
}

/// A net non-trade movement with a raw amount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawTransfer {
    pub key: EventKey,
    pub tx_hash: String,
    pub wallet: Address,
    pub token: Address,
    pub amount: U256,
    pub direction: Direction,
}

/// One pool's net execution in a transaction: it received `sold_amount` of
/// `sold_token` and sent `bought_amount` of `bought_token` (named from the
/// trader's side). Pool-level rates are the price samples (spec §3.1):
/// unlike a wallet's net fill, they are unaffected by router fees, burns or
/// outputs redirected to other addresses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawPoolSwap {
    pub key: EventKey,
    pub pool: Address,
    /// The tx's trading wallet (lowest address among its fills).
    pub trader: Address,
    pub venue: u16,
    pub sold_token: Address,
    pub sold_amount: U256,
    pub bought_token: Address,
    pub bought_amount: U256,
}

/// Decoded output of one transaction.
#[derive(Clone, Debug, Default)]
pub struct Decoded {
    pub fills: Vec<RawFill>,
    pub transfers: Vec<RawTransfer>,
    pub pool_swaps: Vec<RawPoolSwap>,
}

fn topic_address(t: &str) -> Option<Address> {
    let h = t.trim_start_matches("0x");
    (h.len() == 64)
        .then(|| Address::from_hex(&h[24..]))
        .flatten()
}

fn word(data: &str, i: usize) -> Option<U256> {
    let h = data.trim_start_matches("0x");
    let s = h.get(i * 64..(i + 1) * 64)?;
    U256::from_str_radix(s, 16).ok()
}

#[derive(Default)]
struct Flow {
    inflow: U256,
    outflow: U256,
    first_log: u32,
}

/// Decode all logs of a single transaction (all logs must share a tx hash).
pub fn decode_tx(logs: &[Log]) -> Result<Decoded> {
    let mut out = Decoded::default();
    let Some(first) = logs.first() else {
        return Ok(out);
    };
    let block = quantity(&first.block_number)?;
    let tx_index = quantity(&first.transaction_index)? as u32;
    let tx_hash = first.transaction_hash.to_lowercase();

    let mut emitters = BTreeMap::new();
    let mut tx_venue = None;
    let mut flows: BTreeMap<(Address, Address), Flow> = BTreeMap::new();

    for log in logs.iter().filter(|l| !l.removed) {
        let Some(topic0) = log.topics.first().map(|t| t.to_lowercase()) else {
            continue;
        };
        let log_index = quantity(&log.log_index)? as u32;
        let Some(emitter) = Address::from_hex(&log.address) else {
            continue;
        };

        if let Some(v) = venue_of(&topic0) {
            emitters.entry(emitter).or_insert((v, log_index));
            tx_venue.get_or_insert(v);
            continue;
        }
        // ERC-20 Transfer has 3 topics (ERC-721 has 4: tokenId is indexed).
        if topic0 == TOPIC_TRANSFER && log.topics.len() == 3 {
            let (Some(from), Some(to), Some(amount)) = (
                topic_address(&log.topics[1]),
                topic_address(&log.topics[2]),
                word(&log.data, 0),
            ) else {
                continue;
            };
            if amount.is_zero() || from == to {
                continue;
            }
            for (addr, is_in) in [(from, false), (to, true)] {
                if addr == Address::default() {
                    continue; // mint/burn counterparty
                }
                let f = flows.entry((addr, emitter)).or_insert_with(|| Flow {
                    first_log: log_index,
                    ..Default::default()
                });
                f.first_log = f.first_log.min(log_index);
                if is_in {
                    f.inflow += amount;
                } else {
                    f.outflow += amount;
                }
            }
        }
    }

    // Net per (address, token).
    let mut per_addr: BTreeMap<Address, Vec<(Address, Direction, U256, u32)>> = BTreeMap::new();
    let mut per_pool: BTreeMap<Address, Vec<(Address, Direction, U256, u32)>> = BTreeMap::new();
    for ((addr, token), f) in flows {
        let (dir, amt) = if f.inflow > f.outflow {
            (Direction::In, f.inflow - f.outflow)
        } else if f.outflow > f.inflow {
            (Direction::Out, f.outflow - f.inflow)
        } else {
            continue;
        };
        let target = if emitters.contains_key(&addr) {
            &mut per_pool
        } else {
            &mut per_addr
        };
        target
            .entry(addr)
            .or_default()
            .push((token, dir, amt, f.first_log));
    }

    for (wallet, legs) in per_addr {
        let outs: Vec<_> = legs.iter().filter(|l| l.1 == Direction::Out).collect();
        let ins: Vec<_> = legs.iter().filter(|l| l.1 == Direction::In).collect();
        if let (Some(v), [sold], [bought]) = (tx_venue, outs.as_slice(), ins.as_slice()) {
            out.fills.push(RawFill {
                key: EventKey {
                    block,
                    tx_index,
                    log_index: sold.3.min(bought.3),
                },
                tx_hash: tx_hash.clone(),
                wallet,
                venue: v,
                sold_token: sold.0,
                sold_amount: sold.2,
                bought_token: bought.0,
                bought_amount: bought.2,
            });
            continue;
        }
        for (token, direction, amount, log_index) in legs {
            out.transfers.push(RawTransfer {
                key: EventKey {
                    block,
                    tx_index,
                    log_index,
                },
                tx_hash: tx_hash.clone(),
                wallet,
                token,
                amount,
                direction,
            });
        }
    }

    // Pool samples need a trader to attribute them to (spec §3.1 wallet minimum).
    if let Some(trader) = out.fills.iter().map(|f| f.wallet).min() {
        for (pool, legs) in per_pool {
            let ins: Vec<_> = legs.iter().filter(|l| l.1 == Direction::In).collect();
            let outs: Vec<_> = legs.iter().filter(|l| l.1 == Direction::Out).collect();
            let (&[received], &[sent]) = (ins.as_slice(), outs.as_slice()) else {
                continue;
            };
            let (venue, log_index) = emitters[&pool];
            out.pool_swaps.push(RawPoolSwap {
                key: EventKey {
                    block,
                    tx_index,
                    log_index,
                },
                pool,
                trader,
                venue,
                sold_token: received.0,
                sold_amount: received.2,
                bought_token: sent.0,
                bought_amount: sent.2,
            });
        }
    }
    Ok(out)
}

/// Group logs by transaction (preserving order) and decode each.
pub fn decode_logs(logs: &[Log]) -> Result<Decoded> {
    let mut by_tx: BTreeMap<(u64, u64), Vec<Log>> = BTreeMap::new();
    for l in logs {
        let k = (quantity(&l.block_number)?, quantity(&l.transaction_index)?);
        by_tx.entry(k).or_default().push(l.clone());
    }
    let mut out = Decoded::default();
    for logs in by_tx.values() {
        let d = decode_tx(logs)?;
        out.fills.extend(d.fills);
        out.transfers.extend(d.transfers);
        out.pool_swaps.extend(d.pool_swaps);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_keccak::{Hasher, Keccak};

    fn keccak_hex(sig: &str) -> String {
        let mut h = Keccak::v256();
        h.update(sig.as_bytes());
        let mut o = [0u8; 32];
        h.finalize(&mut o);
        format!("0x{}", hex::encode(o))
    }

    #[test]
    fn topic_constants_match_signatures() {
        assert_eq!(
            TOPIC_TRANSFER,
            keccak_hex("Transfer(address,address,uint256)")
        );
        assert_eq!(
            TOPIC_SWAP_V2,
            keccak_hex("Swap(address,uint256,uint256,uint256,uint256,address)")
        );
        assert_eq!(
            TOPIC_SWAP_V3,
            keccak_hex("Swap(address,address,int256,int256,uint160,uint128,int24)")
        );
        assert_eq!(
            TOPIC_SWAP_V4,
            keccak_hex("Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24)")
        );
    }

    fn addr_topic(b: u8) -> String {
        format!("0x{}{}", "0".repeat(24), hex::encode([b; 20]))
    }

    fn transfer(token: u8, from: u8, to: u8, amount: u64, log_index: u32) -> Log {
        Log {
            address: format!("0x{}", hex::encode([token; 20])),
            topics: vec![TOPIC_TRANSFER.into(), addr_topic(from), addr_topic(to)],
            data: format!("0x{amount:064x}"),
            block_number: "0x10".into(),
            transaction_hash: "0xabc".into(),
            transaction_index: "0x1".into(),
            log_index: format!("0x{log_index:x}"),
            removed: false,
            block_hash: None,
            block_timestamp: None,
        }
    }

    fn swap(pool: u8, topic: &str, log_index: u32) -> Log {
        Log {
            address: format!("0x{}", hex::encode([pool; 20])),
            topics: vec![topic.into()],
            data: "0x".into(),
            block_number: "0x10".into(),
            transaction_hash: "0xabc".into(),
            transaction_index: "0x1".into(),
            log_index: format!("0x{log_index:x}"),
            removed: false,
            block_hash: None,
            block_timestamp: None,
        }
    }

    const WALLET: u8 = 0x77;
    const ROUTER: u8 = 0x88;
    const POOL_A: u8 = 0xA1;
    const POOL_B: u8 = 0xB1;
    const USD: u8 = 0x01;
    const MID: u8 = 0x02;
    const NVDA: u8 = 0x03;

    #[test]
    fn multi_hop_collapses_to_one_fill() {
        // wallet → router: 100 USD; router → poolA; poolA → poolB: MID; poolB → wallet: 2 NVDA
        let logs = vec![
            transfer(USD, WALLET, ROUTER, 100, 0),
            transfer(USD, ROUTER, POOL_A, 100, 1),
            transfer(MID, POOL_A, POOL_B, 50, 2),
            swap(POOL_A, TOPIC_SWAP_V3, 3),
            transfer(NVDA, POOL_B, WALLET, 2, 4),
            swap(POOL_B, TOPIC_SWAP_V2, 5),
        ];
        let d = decode_tx(&logs).unwrap();
        assert_eq!(d.fills.len(), 1, "{d:?}");
        assert!(d.transfers.is_empty(), "{d:?}");
        let f = &d.fills[0];
        assert_eq!(f.wallet, Address([WALLET; 20]));
        assert_eq!(f.sold_token, Address([USD; 20]));
        assert_eq!(f.sold_amount, U256::from(100));
        assert_eq!(f.bought_token, Address([NVDA; 20]));
        assert_eq!(f.bought_amount, U256::from(2));
        assert_eq!(f.venue, venue::AMM_V3);
        assert_eq!(f.key.log_index, 0);

        // Each pool's own leg is a price sample, attributed to the trader.
        assert_eq!(d.pool_swaps.len(), 2, "{d:?}");
        let a = d
            .pool_swaps
            .iter()
            .find(|p| p.pool == Address([POOL_A; 20]))
            .unwrap();
        assert_eq!(
            (a.sold_token, a.sold_amount),
            (Address([USD; 20]), U256::from(100))
        );
        assert_eq!(
            (a.bought_token, a.bought_amount),
            (Address([MID; 20]), U256::from(50))
        );
        assert_eq!(a.trader, Address([WALLET; 20]));
    }

    #[test]
    fn diverted_output_still_prices_at_pool_rate() {
        // Router buys 1,000 TKN for 100 USD, burns 990, sends the wallet 10.
        let logs = vec![
            transfer(USD, WALLET, ROUTER, 100, 0),
            transfer(USD, ROUTER, POOL_A, 100, 1),
            transfer(NVDA, POOL_A, ROUTER, 1_000, 2),
            swap(POOL_A, TOPIC_SWAP_V2, 3),
            transfer(NVDA, ROUTER, 0x00, 990, 4),
            transfer(NVDA, ROUTER, WALLET, 10, 5),
        ];
        let d = decode_tx(&logs).unwrap();
        // The wallet's own fill is what it actually got…
        assert_eq!(d.fills[0].bought_amount, U256::from(10));
        // …but the price sample is the pool's 1,000 for 100.
        assert_eq!(d.pool_swaps[0].bought_amount, U256::from(1_000));
    }

    #[test]
    fn plain_transfer_is_not_a_fill() {
        let d = decode_tx(&[transfer(NVDA, 0x11, WALLET, 5, 0)]).unwrap();
        assert!(d.fills.is_empty());
        assert_eq!(d.transfers.len(), 2);
        let inbound = d
            .transfers
            .iter()
            .find(|t| t.wallet == Address([WALLET; 20]))
            .unwrap();
        assert_eq!(inbound.direction, Direction::In);
        assert_eq!(inbound.amount, U256::from(5));
    }

    #[test]
    fn mints_skip_zero_address() {
        let d = decode_tx(&[transfer(NVDA, 0x00, WALLET, 5, 0)]).unwrap();
        assert_eq!(d.transfers.len(), 1);
        assert_eq!(d.transfers[0].wallet, Address([WALLET; 20]));
    }
}
