# Changelog

## v0 (draft)

- Epochs anchor truth, windows are views: cumulative records carried
  across fixed one-hour epochs, one committed summary per wallet per epoch,
  windows `[a, b]` snapped to epochs, 30d default leaderboard.
- External flows are never PnL: priced inbound transfers tracked at the
  committed price, unpriced ones untracked; pre-history applied at first fill.
- Corporate actions as committed declared inputs.
- Prices from pool-level swap samples; points need two-way markets;
  token-to-token fills valued at the lower leg.
- Known limitations stated: window completeness, wallet linkage, fees.

- Initial definitions: events, average-cost ledger, untracked inventory,
  realized/unrealized PnL, max drawdown, win rate, volume, age.
- Open questions listed in v0 §10.
