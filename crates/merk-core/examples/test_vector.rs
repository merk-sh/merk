//! Print a Merkle test vector for cross-implementation checks
//! (used by `contracts/test/RootCommitment.t.sol`).
//!
//! `cargo run -p merk-core --example test_vector`

use merk_core::merkle::{price_leaf, verify, Tree};
use merk_core::{Address, PricePoint, SCALE};

fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() {
    let leaves: Vec<_> = (1u8..=5)
        .map(|i| {
            price_leaf(&PricePoint {
                token: Address([i; 20]),
                timestamp: 1_700_000_000 + i as u64,
                price: i as u128 * SCALE,
            })
        })
        .collect();
    let tree = Tree::new(leaves.clone());
    println!("root   0x{}", hex(&tree.root()));
    let leaf = leaves[2];
    let proof = tree.proof(&leaf).unwrap();
    assert!(verify(&tree.root(), &leaf, &proof));
    println!("leaf   0x{}", hex(&leaf));
    for p in proof {
        println!("proof  0x{}", hex(&p));
    }

    let record = sample_record();
    println!("record 0x{}", hex(&merk_core::merkle::record_leaf(&record)));
}

/// Fixed record used by the TypeScript encoder tests (`mcp/test`).
fn sample_record() -> merk_core::WalletRecord {
    merk_core::WalletRecord {
        spec_version: 0,
        chain_id: 4663,
        wallet: Address([0x77; 20]),
        from_block: 1_000,
        to_block: 2_000,
        realized_pnl: -1_500 * SCALE as i128,
        unrealized_pnl: 250 * SCALE as i128,
        volume_usd: 90_000 * SCALE,
        untracked_proceeds: 0,
        max_drawdown_usd: 2_000 * SCALE,
        max_drawdown_bps: Some(1_250),
        wins: 12,
        losses: 7,
        fill_count: 19,
        unpriced_fills: 0,
        first_block: 900,
        last_block: 1_990,
        flags: 0,
    }
}
