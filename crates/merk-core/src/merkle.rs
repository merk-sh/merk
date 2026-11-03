//! Leaf encoding and Merkle tree (spec §9).
//!
//! - Leaf: `keccak256(0x00 ‖ type ‖ fields…)`
//! - Node: `keccak256(0x01 ‖ min(a, b) ‖ max(a, b))`
//! - Leaves sorted and deduplicated; an unpaired node is promoted unchanged.

use tiny_keccak::{Hasher, Keccak};

use crate::types::{PricePoint, WalletRecord};

/// A 32-byte hash.
pub type Hash = [u8; 32];

/// Root of an empty tree.
pub const EMPTY_ROOT: Hash = [0u8; 32];

const LEAF_PREFIX: u8 = 0x00;
const NODE_PREFIX: u8 = 0x01;

/// Leaf type tags.
pub mod leaf_type {
    /// A [`WalletRecord`](crate::WalletRecord).
    pub const RECORD: u8 = 0x01;
    /// A [`PricePoint`](crate::PricePoint).
    pub const PRICE: u8 = 0x02;
}

/// Undefined `u32` sentinel in leaf encoding.
pub const UNDEFINED_U32: u32 = u32::MAX;

fn keccak(parts: &[&[u8]]) -> Hash {
    let mut h = Keccak::v256();
    for p in parts {
        h.update(p);
    }
    let mut out = [0u8; 32];
    h.finalize(&mut out);
    out
}

/// Canonical byte encoding of a record (without prefix/type).
pub fn encode_record(r: &WalletRecord) -> Vec<u8> {
    let mut b = Vec::with_capacity(170);
    b.extend_from_slice(&r.spec_version.to_be_bytes());
    b.extend_from_slice(&r.chain_id.to_be_bytes());
    b.extend_from_slice(&r.wallet.0);
    b.extend_from_slice(&r.from_block.to_be_bytes());
    b.extend_from_slice(&r.to_block.to_be_bytes());
    b.extend_from_slice(&r.realized_pnl.to_be_bytes());
    b.extend_from_slice(&r.unrealized_pnl.to_be_bytes());
    b.extend_from_slice(&r.volume_usd.to_be_bytes());
    b.extend_from_slice(&r.untracked_proceeds.to_be_bytes());
    b.extend_from_slice(&r.max_drawdown_usd.to_be_bytes());
    b.extend_from_slice(&r.max_drawdown_bps.unwrap_or(UNDEFINED_U32).to_be_bytes());
    b.extend_from_slice(&r.wins.to_be_bytes());
    b.extend_from_slice(&r.losses.to_be_bytes());
    b.extend_from_slice(&r.fill_count.to_be_bytes());
    b.extend_from_slice(&r.unpriced_fills.to_be_bytes());
    b.extend_from_slice(&r.first_block.to_be_bytes());
    b.extend_from_slice(&r.last_block.to_be_bytes());
    b.extend_from_slice(&r.flags.to_be_bytes());
    b
}

/// Leaf hash of a record.
pub fn record_leaf(r: &WalletRecord) -> Hash {
    keccak(&[&[LEAF_PREFIX, leaf_type::RECORD], &encode_record(r)])
}

/// Leaf hash of a price point.
pub fn price_leaf(p: &PricePoint) -> Hash {
    keccak(&[
        &[LEAF_PREFIX, leaf_type::PRICE],
        &p.token.0,
        &p.timestamp.to_be_bytes(),
        &p.price.to_be_bytes(),
    ])
}

/// Hash two sibling nodes (order-independent).
pub fn hash_pair(a: &Hash, b: &Hash) -> Hash {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    keccak(&[&[NODE_PREFIX], lo, hi])
}

/// A built tree. Level 0 is the sorted leaves; the last level is the root.
#[derive(Clone, Debug)]
pub struct Tree {
    levels: Vec<Vec<Hash>>,
}

impl Tree {
    /// Build from leaves in any order.
    pub fn new(mut leaves: Vec<Hash>) -> Self {
        leaves.sort_unstable();
        leaves.dedup();
        let mut levels = vec![leaves];
        while levels.last().is_some_and(|l| l.len() > 1) {
            let prev = levels.last().unwrap();
            let next = prev
                .chunks(2)
                .map(|c| {
                    if c.len() == 2 {
                        hash_pair(&c[0], &c[1])
                    } else {
                        c[0]
                    }
                })
                .collect();
            levels.push(next);
        }
        Tree { levels }
    }

    /// Root hash ([`EMPTY_ROOT`] if no leaves).
    pub fn root(&self) -> Hash {
        self.levels
            .last()
            .and_then(|l| l.first())
            .copied()
            .unwrap_or(EMPTY_ROOT)
    }

    /// Number of distinct leaves.
    pub fn len(&self) -> usize {
        self.levels[0].len()
    }

    /// True if the tree has no leaves.
    pub fn is_empty(&self) -> bool {
        self.levels[0].is_empty()
    }

    /// Sibling path from `leaf` to the root, or `None` if absent.
    pub fn proof(&self, leaf: &Hash) -> Option<Vec<Hash>> {
        let mut idx = self.levels[0].binary_search(leaf).ok()?;
        let mut path = Vec::new();
        for level in &self.levels[..self.levels.len() - 1] {
            let sib = idx ^ 1;
            if sib < level.len() {
                path.push(level[sib]);
            }
            idx /= 2;
        }
        Some(path)
    }
}

/// Verify that `leaf` is in the tree with `root` via `proof`.
pub fn verify(root: &Hash, leaf: &Hash, proof: &[Hash]) -> bool {
    let computed = proof.iter().fold(*leaf, |acc, sib| hash_pair(&acc, sib));
    &computed == root
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(i: u8) -> Hash {
        keccak(&[&[LEAF_PREFIX, 0xFF, i]])
    }

    #[test]
    fn empty_and_single() {
        assert_eq!(Tree::new(vec![]).root(), EMPTY_ROOT);
        let l = leaf(1);
        let t = Tree::new(vec![l]);
        assert_eq!(t.root(), l);
        assert!(verify(&t.root(), &l, &t.proof(&l).unwrap()));
    }

    #[test]
    fn every_leaf_proves_for_many_sizes() {
        for n in 1..=33u8 {
            let leaves: Vec<Hash> = (0..n).map(leaf).collect();
            let t = Tree::new(leaves.clone());
            for l in &leaves {
                let p = t.proof(l).unwrap();
                assert!(verify(&t.root(), l, &p), "n={n}");
            }
            assert!(t.proof(&leaf(200)).is_none());
        }
    }

    #[test]
    fn root_is_order_independent() {
        let a: Vec<Hash> = (0..10).map(leaf).collect();
        let mut b = a.clone();
        b.reverse();
        assert_eq!(Tree::new(a).root(), Tree::new(b).root());
    }

    #[test]
    fn tampered_proof_fails() {
        let leaves: Vec<Hash> = (0..8).map(leaf).collect();
        let t = Tree::new(leaves.clone());
        let mut p = t.proof(&leaves[3]).unwrap();
        p[0][0] ^= 1;
        assert!(!verify(&t.root(), &leaves[3], &p));
    }

    #[test]
    fn record_encoding_is_fixed_width() {
        let r = WalletRecord {
            spec_version: 0,
            chain_id: 4663,
            wallet: crate::Address([0x11; 20]),
            from_block: 0,
            to_block: 0,
            realized_pnl: -1,
            unrealized_pnl: 0,
            volume_usd: 0,
            untracked_proceeds: 0,
            max_drawdown_usd: 0,
            max_drawdown_bps: None,
            wins: 0,
            losses: 0,
            fill_count: 0,
            unpriced_fills: 0,
            first_block: 0,
            last_block: 0,
            flags: 0,
        };
        let e = encode_record(&r);
        assert_eq!(e.len(), 2 + 8 + 20 + 8 + 8 + 16 * 5 + 4 * 5 + 8 + 8 + 4);
        // realized_pnl = −1 is all 0xFF in two's complement.
        assert_eq!(&e[46..62], &[0xFF; 16]);
    }
}
