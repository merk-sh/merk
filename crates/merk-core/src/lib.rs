//! # merk-core
//!
//! Reference implementation of the Merk scoring spec (`scoring-spec/v0`).
//!
//! This crate is a pure function of its inputs: no networking, no clocks, no
//! randomness, no floating point. That keeps scoring reproducible by anyone
//! and lets the same code run unchanged inside a zkVM guest.
//!
//! ```text
//! events + prices ──▶ ledger ──▶ metrics ──▶ WalletRecord ──▶ merkle leaf
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod fixed;
pub mod ledger;
pub mod merkle;
pub mod metrics;
pub mod prices;
pub mod types;

pub use ledger::Ledger;
pub use metrics::{score_wallet, ScoreParams};
pub use prices::PriceBook;
pub use types::*;

/// Scoring spec version implemented by this crate.
pub const SPEC_VERSION: u16 = 0;

/// Fixed-point scale: all amounts, prices and values carry 18 decimals.
pub const SCALE: u128 = 1_000_000_000_000_000_000;

/// Robinhood Chain mainnet chain ID.
pub const ROBINHOOD_CHAIN_ID: u64 = 4663;
