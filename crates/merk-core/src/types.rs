//! Normalized events and records (spec §4, §8).

use core::fmt;

/// A 20-byte EVM address.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Address(pub [u8; 20]);

impl Address {
    /// Pseudo-address used for native ETH (spec §4).
    pub const NATIVE: Address = Address([0xEE; 20]);

    /// Parse a `0x`-prefixed or bare 40-char hex string.
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix("0x").unwrap_or(s);
        if s.len() != 40 {
            return None;
        }
        let mut out = [0u8; 20];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Address(out))
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x")?;
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Canonical position of an event on chain. Events are processed in
/// ascending order of this key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct EventKey {
    /// Block number.
    pub block: u64,
    /// Transaction index within the block.
    pub tx_index: u32,
    /// Log index within the block.
    pub log_index: u32,
}

/// A collapsed swap: the wallet sold one token and bought another in one tx.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Fill {
    /// Ordering key.
    pub key: EventKey,
    /// Block timestamp (unix seconds).
    pub timestamp: u64,
    /// Venue identifier (decoder-assigned, informational).
    pub venue: u16,
    /// Token whose balance net-decreased.
    pub sold_token: Address,
    /// Normalized amount sold (18 dp).
    pub sold_amount: u128,
    /// Token whose balance net-increased.
    pub bought_token: Address,
    /// Normalized amount bought (18 dp).
    pub bought_amount: u128,
}

/// Transfer direction relative to the wallet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Direction {
    /// Tokens arrived at the wallet.
    In,
    /// Tokens left the wallet.
    Out,
}

/// A non-trade token movement.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Transfer {
    /// Ordering key.
    pub key: EventKey,
    /// Block timestamp (unix seconds).
    pub timestamp: u64,
    /// Token moved.
    pub token: Address,
    /// Normalized amount (18 dp).
    pub amount: u128,
    /// In or out.
    pub direction: Direction,
}

/// A wallet event.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Event {
    /// A swap.
    Fill(Fill),
    /// A plain transfer.
    Transfer(Transfer),
}

impl Event {
    /// Ordering key.
    pub fn key(&self) -> EventKey {
        match self {
            Event::Fill(f) => f.key,
            Event::Transfer(t) => t.key,
        }
    }

    /// Block timestamp.
    pub fn timestamp(&self) -> u64 {
        match self {
            Event::Fill(f) => f.timestamp,
            Event::Transfer(t) => t.timestamp,
        }
    }
}

/// A declared price input (spec §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PricePoint {
    /// Token priced.
    pub token: Address,
    /// Observation time (unix seconds).
    pub timestamp: u64,
    /// USD per whole token, 18 dp.
    pub price: u128,
}

/// Record flags (spec §7).
pub mod flags {
    /// At least one fill was unpriced.
    pub const PARTIAL: u32 = 1 << 0;
    /// The wallet disposed of more than Merk saw it hold.
    pub const INVENTORY_DEFICIT: u32 = 1 << 1;
    /// Untracked proceeds exceed half of volume.
    pub const UNTRACKED_HEAVY: u32 = 1 << 2;
}

/// A declared corporate action (spec §5.4): from `block` on, quantities of
/// `token` are multiplied by `numerator / denominator` (a 2-for-1 split is
/// 2/1). Cost basis is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct CorporateAction {
    /// Token affected.
    pub token: Address,
    /// Effective block; applied before any event in that block.
    pub block: u64,
    /// Ratio numerator.
    pub numerator: u64,
    /// Ratio denominator.
    pub denominator: u64,
}
