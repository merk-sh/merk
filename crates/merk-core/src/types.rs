//! Normalized events and records (spec §4, §8).

use core::fmt;

/// A 20-byte EVM address.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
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
pub enum Direction {
    /// Tokens arrived at the wallet.
    In,
    /// Tokens left the wallet.
    Out,
}

/// A non-trade token movement.
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// The published record for one wallet over one window (spec §8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletRecord {
    /// Spec version used.
    pub spec_version: u16,
    /// Chain ID.
    pub chain_id: u64,
    /// Wallet address.
    pub wallet: Address,
    /// Window start (inclusive).
    pub from_block: u64,
    /// Window end (inclusive).
    pub to_block: u64,
    /// Realized PnL, USD 18 dp.
    pub realized_pnl: i128,
    /// Unrealized PnL at `to_block`, USD 18 dp.
    pub unrealized_pnl: i128,
    /// Σ fill value, USD 18 dp.
    pub volume_usd: u128,
    /// Proceeds from inventory with no cost basis, USD 18 dp.
    pub untracked_proceeds: u128,
    /// Max peak-to-trough drop in total PnL, USD 18 dp.
    pub max_drawdown_usd: u128,
    /// Max drawdown relative to peak capital deployed, basis points.
    pub max_drawdown_bps: Option<u32>,
    /// Winning closing disposals.
    pub wins: u32,
    /// Losing closing disposals.
    pub losses: u32,
    /// Number of fills (priced or not).
    pub fill_count: u32,
    /// Fills skipped for missing prices.
    pub unpriced_fills: u32,
    /// First block with any event for the wallet.
    pub first_block: u64,
    /// Last block with any event for the wallet.
    pub last_block: u64,
    /// Bitset of [`flags`].
    pub flags: u32,
}

impl WalletRecord {
    /// `realized_pnl + unrealized_pnl`.
    pub fn total_pnl(&self) -> i128 {
        self.realized_pnl.saturating_add(self.unrealized_pnl)
    }

    /// Win rate in basis points, if any wins or losses.
    pub fn win_rate_bps(&self) -> Option<u32> {
        let n = self.wins as u64 + self.losses as u64;
        (n > 0).then(|| (self.wins as u64 * 10_000 / n) as u32)
    }
}
