//! # merk-core
//!
//! Reference implementation of the Merk scoring spec (`scoring-spec/v0`).
//!
//! This crate is a pure function of its inputs: no networking, no clocks, no
//! randomness, no floating point. That keeps scoring reproducible by anyone
//! and lets the same code run unchanged inside a zkVM guest.
//!
//! ```text
//! state + epoch events + prices ──▶ ledger ──▶ EpochSummary ──▶ merkle leaf
//!                                                    │
//!                       summaries over epochs [a, b] ──▶ fold_window ──▶ WindowStats
//! ```

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod epoch;
pub mod fixed;
pub mod inputs;
pub mod ledger;
pub mod merkle;
pub mod prices;
pub mod types;

pub use epoch::{advance, fold_window, EpochParams, EpochSummary, WalletState, WindowStats};
pub use inputs::{replay, EpochHeader, ReplayError};
pub use ledger::Ledger;
pub use prices::PriceBook;
pub use types::*;

/// Scoring spec version implemented by this crate.
pub const SPEC_VERSION: u16 = 0;

/// Fixed-point scale: all amounts, prices and values carry 18 decimals.
pub const SCALE: u128 = 1_000_000_000_000_000_000;

/// Robinhood Chain mainnet chain ID.
pub const ROBINHOOD_CHAIN_ID: u64 = 4663;
