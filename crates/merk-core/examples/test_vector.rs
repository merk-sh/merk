//! Print a Merkle test vector for cross-implementation checks
//! (used by `contracts/test/RootCommitment.t.sol`).
//!
//! `cargo run -p merk-core --example test_vector`

use merk_core::inputs::price_set_leaf;
use merk_core::merkle::{verify, Tree};
use merk_core::{Address, PricePoint, SCALE};

fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() {
    let leaves: Vec<_> = (1u8..=5)
        .map(|i| {
            price_set_leaf(&[PricePoint {
                token: Address([i; 20]),
                timestamp: 1_700_000_000 + i as u64,
                price: i as u128 * SCALE,
            }])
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

    let summary = sample_summary();
    println!(
        "summary 0x{}",
        hex(&merk_core::merkle::summary_leaf(&summary))
    );
}

/// Fixed summary used by the TypeScript encoder tests (`mcp/test`).
fn sample_summary() -> merk_core::EpochSummary {
    merk_core::EpochSummary {
        spec_version: 0,
        chain_id: 4663,
        wallet: Address([0x77; 20]),
        epoch: 42,
        prev_epoch: Some(40),
        first_block: 900,
        last_block: 1_990,
        cum_realized_pnl: -1_500 * SCALE as i128,
        cum_volume_usd: 90_000 * SCALE,
        cum_untracked_proceeds: 0,
        cum_wins: 12,
        cum_losses: 7,
        cum_fills: 19,
        cum_unpriced_fills: 0,
        unrealized_pnl: 250 * SCALE as i128,
        open_level: -1_000 * SCALE as i128,
        close_level: -1_250 * SCALE as i128,
        high_level: -900 * SCALE as i128,
        low_level: -1_400 * SCALE as i128,
        intra_drawdown: 500 * SCALE,
        capital_max: 16_000 * SCALE,
        all_peak_level: 800 * SCALE as i128,
        all_max_drawdown: 2_200 * SCALE,
        all_max_capital: 20_000 * SCALE,
        flags: 0,
        state_hash: [0xAB; 32],
    }
}
