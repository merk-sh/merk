# MERK Scoring Spec v0 (draft)

Status: **draft**. Not yet used for any committed root. Breaking changes are
expected until v0 is frozen.

Reference implementation: `crates/merk-core`.

---

## 1. Scope

A **record** describes one wallet address on one chain over one window
`[from_block, to_block]` (inclusive).

The ledger (§5) is always built from the wallet's **full history** up to
`to_block`, so cost basis is correct regardless of where the window starts.
Window metrics (realized PnL, volume, wins/losses, fill counts, drawdown)
count only events with `block ≥ from_block`. Unrealized PnL is a point-in-time
value at `to_block`.

v0 covers spot trading only: swaps and fills between ERC-20 tokens. Lending,
liquidity provision, perpetuals and options are out of scope; any token
movement they cause is treated as a plain transfer (§5.3).

## 2. Numbers

- All quantities, prices and values are **signed or unsigned integers with
  18 decimal places** (`1.0 = 10^18`).
- Token amounts are normalized from the token's `decimals()`:
  - `d ≤ 18`: `amount = raw × 10^(18 − d)`
  - `d > 18`: `amount = raw ÷ 10^(d − 18)`, truncated toward zero.
- Every multiplication followed by division (`a × b ÷ c`) MUST be computed
  with at least 256-bit intermediate precision and **truncated toward zero**.
- Implementations MUST NOT use floating point.

## 3. Prices

Prices are **declared inputs**: the exact price set used for an epoch is
committed alongside the records (§9), so anyone can recompute with the same
inputs.

A price point is `(token, timestamp, price)` where `price` is the USD value of
one whole token, 18 decimals.

**Lookup rule.** The price of `token` at time `t` is the price point with the
greatest `timestamp ≤ t`. If no such point exists, or it is older than
`MAX_PRICE_AGE = 3600` seconds, the token is **unpriced** at `t`.

**Quote set.** The spec version declares a set of quote assets. Quote assets
have a **fixed** price of exactly 1 USD at all times (a stated peg
assumption), are excluded from win/loss counting (§6.3) and from capital
deployed (§6.2), and are committed as price inputs with `timestamp = 0`.

**Chain inputs (v0, chain 4663).**

| Role | Token | Address |
|---|---|---|
| Quote | USDG | `0x5fc5360d0400a0fd4f2af552add042d716f1d168` |
| Bridge | WETH | `0x0bd7d308f8e1639fab988df18a8011f41eacad73` |

### 3.1 Price derivation (v0 source: `onchain-v0`)

v0 derives every price from the same on-chain fills it scores, so prices need
no external feed and anyone can reproduce them from chain data alone.

1. **Direct samples.** A fill with the quote asset on exactly one side, whose
   quote leg is at least `MIN_TRADE_USD = 10` USD, gives the other token a unit
   price `usd × 10^18 ÷ qty`.
2. **Bridged samples.** A fill with a bridge token on exactly one side and a
   non-quote, non-bridge token on the other gives a unit price by valuing the
   bridge leg at the bridge token's price (§3 lookup rule, using points derived
   from direct samples only), subject to the same minimum.
3. **Points.** For each token and each block in which it has a sample, the
   point's price is the **lower median** of all of that token's samples whose
   timestamp is within the trailing `PRICE_WINDOW = 600` seconds (inclusive),
   and its timestamp is the block timestamp. A point exists only if the window
   holds at least `MIN_SAMPLES = 3` samples from at least `MIN_WALLETS = 2`
   distinct wallets.

Samples come from every wallet's fills, not just the wallet being scored.

The median and the sample/wallet minimums mean that a single anomalous fill
(dust amounts, fee-on-transfer tokens, mis-attributed outputs) or one wallet
trading with itself cannot set a price. Tokens that trade too thinly to meet
the minimums are unpriced, and fills in them are flagged (§7).

## 4. Events

Records are computed from two normalized event types, decoded from logs and
receipts.

```
Fill     { wallet, block, timestamp, tx_index, log_index, venue,
           sold_token, sold_amount, bought_token, bought_amount }

Transfer { wallet, block, timestamp, tx_index, log_index,
           token, amount, direction ∈ {In, Out} }
```

- Events are processed in ascending `(block, tx_index, log_index)` order.
- **One fill per transaction per wallet.** Multi-hop routes are collapsed:
  `sold_token` is the token whose balance the wallet net-decreased and
  `bought_token` the one it net-increased. Intermediate hops are ignored.
- Token transfers that are legs of a fill MUST NOT also be emitted as
  `Transfer` events.
- Native ETH is represented as a pseudo-token address
  `0xEeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE`.

## 5. Ledger

The ledger holds, per token:

| Field | Meaning |
|---|---|
| `tracked_qty` | Quantity acquired through fills |
| `tracked_cost` | Total USD cost basis of `tracked_qty` (average-cost method) |
| `untracked_qty` | Quantity with no known cost basis |

### 5.1 Fill value

`fill_value` is the USD value of the fill at its timestamp, taken from the
first priced leg in this order:

1. a leg in a quote asset (so a fill against USDG is valued at exactly the
   USDG paid or received);
2. the `bought` leg;
3. the `sold` leg.

If no leg is priced the
fill is **unpriced**: it is skipped entirely, counted in `unpriced_fills`, and
the record is flagged `PARTIAL`.

### 5.2 Fill

For a priced fill selling `q` of token `S` and buying `b` of token `B`:

**Disposal of S.** Let `H = tracked_qty(S) + untracked_qty(S)`.

- If `q > H`, the excess `q − H` is treated as untracked and the record is
  flagged `INVENTORY_DEFICIT` (the wallet sold more than MERK saw it hold).
- Split the held part proportionally:
  `q_t = min(q, H) × tracked_qty ÷ H`, `q_u = q − q_t`.
- `proceeds_t = fill_value × q_t ÷ q`
- `cost_out = tracked_cost × q_t ÷ tracked_qty` (0 if `q_t = 0`)
- `realized_pnl += proceeds_t − cost_out`
- `untracked_proceeds += fill_value − proceeds_t`
- Reduce `tracked_qty` by `q_t`, `tracked_cost` by `cost_out`,
  `untracked_qty` by `min(q_u, untracked_qty)`.

**Acquisition of B.** `tracked_qty(B) += b`, `tracked_cost(B) += fill_value`.

Cost basis is always the market value paid, regardless of how the wallet
obtained the asset it paid with.

### 5.3 Transfers (donation-proof accounting)

- **In:** `untracked_qty += amount`. Inventory that arrives by transfer (deposits,
  airdrops, unsolicited "donations", bridged funds) **never produces realized
  PnL**. When sold, its proceeds go to `untracked_proceeds`.
- **Out:** remove `amount` proportionally from tracked and untracked, using the
  same split as §5.2. Removed tracked cost leaves the ledger with no PnL. An
  excess beyond holdings is ignored and flags `INVENTORY_DEFICIT`.

This makes it impossible to inflate a record by sending tokens to a wallet:
received inventory carries no cost basis and therefore no gain.

## 6. Metrics

### 6.1 PnL

- `realized_pnl`: accumulated per §5.2.
- `unrealized_pnl` at time `t`: Σ over priced tokens of
  `tracked_qty × price(t) − tracked_cost`. Unpriced tokens contribute 0.
- `total_pnl = realized_pnl + unrealized_pnl`.

Unrealized PnL is reported at `to_block`.

### 6.2 Max drawdown

Observation points are: every block in the window containing an event for the
wallet, the first block of each UTC day in the window, and `to_block`.

At each observation compute cumulative `realized_pnl + unrealized_pnl`.
`peak` starts at that value immediately before the window's first
observation (0 for a wallet with no prior history):

```
peak     = max(peak, total_pnl)
max_dd   = max(max_dd, peak − total_pnl)
```

`capital_deployed` at an observation is Σ `tracked_cost` over non-quote
tokens. `max_capital` is its maximum over all observations.

- `max_drawdown_usd = max_dd`
- `max_drawdown_bps = max_dd × 10000 ÷ max_capital`, **undefined** if
  `max_capital = 0`.

### 6.3 Win rate

A **closing disposal** is a priced fill with `q_t > 0` whose `sold_token` is
not in the quote set. It is a **win** if `proceeds_t − cost_out > 0`, a **loss**
if `< 0`, and neither if `= 0`.

`win_rate_bps = wins × 10000 ÷ (wins + losses)`, undefined if no wins or losses.

### 6.4 Activity

- `volume_usd`: Σ `fill_value` over priced fills.
- `fill_count`: number of fills, priced or not.
- `first_block`, `last_block`: of any event for the wallet (all time, not
  just the window).

## 7. Flags

| Bit | Flag | Meaning |
|---|---|---|
| 0 | `PARTIAL` | At least one fill was unpriced |
| 1 | `INVENTORY_DEFICIT` | The wallet disposed of more than MERK saw it hold |
| 2 | `UNTRACKED_HEAVY` | `untracked_proceeds > volume_usd ÷ 2` |

Consumers SHOULD treat flagged records with caution. Flags are part of the
committed leaf.

## 8. Record

```
WalletRecord {
  spec_version: u16, chain_id: u64, wallet: address,
  from_block: u64, to_block: u64,
  realized_pnl: i128, unrealized_pnl: i128,
  volume_usd: u128, untracked_proceeds: u128,
  max_drawdown_usd: u128, max_drawdown_bps: u32 | undefined,
  wins: u32, losses: u32, fill_count: u32, unpriced_fills: u32,
  first_block: u64, last_block: u64,
  flags: u32
}
```

## 9. Commitment

### 9.1 Leaf encoding

All integers are fixed-width big-endian; signed integers are two's complement;
"undefined" `u32` values are encoded as `0xFFFFFFFF`.

```
record_leaf = keccak256( 0x00 ‖ 0x01 ‖ spec_version(2) ‖ chain_id(8) ‖ wallet(20)
                         ‖ from_block(8) ‖ to_block(8)
                         ‖ realized_pnl(16) ‖ unrealized_pnl(16)
                         ‖ volume_usd(16) ‖ untracked_proceeds(16)
                         ‖ max_drawdown_usd(16) ‖ max_drawdown_bps(4)
                         ‖ wins(4) ‖ losses(4) ‖ fill_count(4) ‖ unpriced_fills(4)
                         ‖ first_block(8) ‖ last_block(8) ‖ flags(4) )

price_leaf  = keccak256( 0x00 ‖ 0x02 ‖ token(20) ‖ timestamp(8) ‖ price(16) )
```

### 9.2 Tree

- Leaves are sorted ascending by hash and deduplicated.
- Internal node: `keccak256( 0x01 ‖ min(a, b) ‖ max(a, b) )`.
- A node without a sibling at its level is promoted unchanged.
- The root of an empty tree is `bytes32(0)`.

The `0x00` / `0x01` prefixes separate leaves from nodes, so no internal node
can be passed off as a leaf.

### 9.3 On-chain

Each epoch posts `(epoch, root, from_block, to_block, spec_version)` to the
commitment contract. A record is valid for an epoch iff its leaf has a Merkle
path to that epoch's root.

## 10. Open questions (must be resolved before v0 is frozen)

1. **Bridging.** Bridged-in funds are untracked (§5.3) and bridged-out funds
   leave at cost. Is that sufficient, or does cross-chain PnL need a separate
   rule?
2. **Corporate actions.** Splits and dividends on tokenized equities change
   quantities without a trade. Proposal: declared corporate-action inputs that
   rescale `tracked_qty` without changing `tracked_cost`.
3. **Fees.** Gas is excluded in v0. Venue fees are implicitly included via
   amounts received.
4. **Return basis.** v0 drawdown is on cumulative PnL relative to peak capital
   deployed. A time-weighted (unitized NAV) return would be robust to flows and
   comparable across wallets.
5. **Agent classification.** Which wallets are labelled agents, and on what
   evidence.
6. **Wallet linkage.** One operator can split activity across wallets to hide
   losers. v0 scores per wallet only.
7. **Price manipulation.** Two colluding wallets can still meet the §3.1
   minimums for a token nobody else trades. Options: higher wallet minimums,
   pool-liquidity thresholds, or excluding a wallet's own fills when pricing
   its holdings.
8. **Rounding.** Truncation favors neither side on average but is not
   symmetric for negative values; confirm this is acceptable.
