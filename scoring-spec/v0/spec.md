# Merk Scoring Spec v0 (draft)

Status: **draft**. Not yet used for any published root. Breaking changes are
expected until v0 is frozen.

Reference implementation: `crates/merk-core`.

---

## 1. Model

Merk measures **track records**, not snapshots. Two ideas are kept apart:

- An **epoch** is *when truth is anchored*: a fixed, contiguous range of chain
  time whose Merkle root is committed on chain (§9).
- A **window** is *what question is asked of it*: a range of epochs
  `[a, b]` over which metrics are computed (§6.5).

A wallet's state is cumulative: it is carried from epoch to epoch and never
reset. Each epoch in which a wallet is active or exposed produces one
**epoch summary** (§8), the first-class committed object. Every window metric
is derived from summaries: additive metrics as the difference of two
summaries, drawdown as a fold over the window's summaries. Nothing ever needs
the raw event history again.

Why not per-window records? A one-hour record measures variance, not skill,
and invites gaming: make one good hour, screenshot it, never trade again.
Age, consistency and drawdown over time are the product.

v0 covers spot trading only: swaps between ERC-20 tokens. Lending, liquidity
provision, perpetuals and options are out of scope; any token movement they
cause is treated as a transfer (§5.3).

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

Prices are **declared inputs**: every price used by an epoch is committed in
that epoch's tree (§9), so anyone can recompute with the same inputs.

A price point is `(token, timestamp, price)` where `price` is the USD value of
one whole token, 18 decimals.

**Lookup rule.** For valuing trades and transfers, the price of `token` at
time `t` is the point with the greatest `timestamp ≤ t`. If none exists, or it
is older than `MAX_PRICE_AGE = 3600` seconds, the token is **unpriced** at `t`.

**Mark rule.** For valuing *held* inventory (§6.1), the mark of `token` at `t`
is the latest point with `timestamp ≤ t`, with **no** age limit. A quiet
position keeps its last mark rather than dropping to cost. Each epoch commits,
for every token a carried wallet holds, the latest point before the epoch.

**Quote set.** Quote assets have a **fixed** price of exactly 1 USD at all
times (a stated peg assumption), are excluded from win/loss counting (§6.3)
and from capital deployed (§6.2), and are committed with `timestamp = 0`.

**Chain inputs (v0, chain 4663).**

| Role | Token | Address |
|---|---|---|
| Quote | USDG | `0x5fc5360d0400a0fd4f2af552add042d716f1d168` |
| Bridge | WETH | `0x0bd7d308f8e1639fab988df18a8011f41eacad73` |

### 3.1 Price derivation (v0 source: `onchain-v0`)

v0 derives every price from on-chain swaps, so prices need no external feed
and anyone can reproduce them from chain data alone.

**Samples are pool-level.** For each swap transaction, each pool (an address
that emitted a recognized swap event) whose net transfers in that
transaction are exactly one token in and one token out yields one sample.
Pool-level rates are used because a wallet's own net fill is distorted by
router fees, burns and outputs sent to other addresses. Each sample is
attributed to the transaction's trader (the lowest address among the
transaction's fills); transactions with no fill yield no samples.

1. **Direct samples.** A sample with the quote asset on exactly one side,
   whose quote leg is at least `MIN_TRADE_USD = 10` USD, gives the other token
   a unit price `usd × 10^18 ÷ qty`.
2. **Bridged samples.** A sample with a bridge token on exactly one side and a
   non-quote, non-bridge token on the other gives a unit price by valuing the
   bridge leg at the bridge token's price (lookup rule, using points derived
   from direct samples only), subject to the same minimum.
3. **Points.** For each token and each block in which it has a sample, the
   point's price is the **lower median** of the token's samples within the
   trailing `PRICE_WINDOW = 600` seconds (inclusive), timestamped at the
   block. A point exists only if that window holds:
   - at least `MIN_SAMPLES = 3` samples,
   - from at least `MIN_WALLETS = 2` distinct traders,
   - including at least one **buy and one sell** of the token.

The median and the minimums mean that a single anomalous swap, one wallet
trading with itself, or a one-directional stream (a token whose transfers
don't reflect value, or a single bot pumping it) cannot set a price. Thinly
traded tokens are unpriced; fills in them are flagged (§7).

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
- Native ETH is represented as the pseudo-token address
  `0xEeeeEeeeEeEeeEeEeEeeEEEeeeeEeeeeeeeEEeE`. v0 decodes only ERC-20 logs, so
  native ETH movements are not yet observed.

## 5. Ledger

The ledger holds, per token:

| Field | Meaning |
|---|---|
| `tracked_qty` | Quantity with a known cost basis |
| `tracked_cost` | Total USD cost basis of `tracked_qty` (average-cost method) |
| `untracked_qty` | Quantity with no known cost basis |

### 5.1 Fill value

`fill_value` is the USD value of the fill at its timestamp:

1. if either leg is a quote asset, that leg (so a fill against USDG is valued
   at exactly the USDG paid or received);
2. otherwise, if both legs are priced, the **lower** of the two, so one
   mispriced leg cannot inflate volume or gains;
3. otherwise, whichever leg is priced.

If no leg is priced the fill is **unpriced**: it is skipped entirely and
counted in `cum_unpriced_fills`.

### 5.2 Fill

For a priced fill selling `q` of token `S` and buying `b` of token `B`:

**Disposal of S.** Let `H = tracked_qty(S) + untracked_qty(S)`.

- If `q > H`, the excess `q − H` is treated as untracked and the
  `INVENTORY_DEFICIT` flag is set (the wallet sold more than Merk saw it hold).
- Split the held part proportionally:
  `q_t = min(q, H) × tracked_qty ÷ H`, `q_u = q − q_t`.
- `proceeds_t = fill_value × q_t ÷ q`
- `cost_out = tracked_cost × q_t ÷ tracked_qty` (0 if `q_t = 0`)
- `realized_pnl += proceeds_t − cost_out`
- `untracked_proceeds += fill_value − proceeds_t`
- Reduce `tracked_qty` by `q_t`, `tracked_cost` by `cost_out`,
  `untracked_qty` by `min(q_u, untracked_qty)`.

**Acquisition of B.** `tracked_qty(B) += b`, `tracked_cost(B) += fill_value`.

### 5.3 External flows are never PnL

Any token entering or leaving the wallet outside a fill (bridges, airdrops,
donations, deposits, withdrawals, wallet-to-wallet moves) changes position
size and cost basis but **never produces a gain or loss by itself**.

- **In, priced:** if the token has a price at the transfer's timestamp (§3
  lookup rule), the amount is tracked with cost basis equal to its value at
  that price. Later price moves on it are real exposure and count.
- **In, unpriced:** the amount is untracked. It can never produce realized
  PnL; when sold, its proceeds go to `untracked_proceeds`.
- **Out:** the amount is removed proportionally from tracked and untracked
  inventory (same split as §5.2). Removed cost basis leaves with no PnL. An
  excess beyond holdings sets `INVENTORY_DEFICIT`.

Residual risk, stated plainly: a wallet that receives a token while its
committed price is low, then sells, books a gain. That is bounded by the §3.1
rules, which make a low committed price require two-way trading by several
traders; unpriced arrivals fall back to untracked.

**Pre-history.** A wallet's state begins at its first fill. When that happens,
all of its earlier transfers since genesis are applied first, in order and
under the same rules, so funds that arrived before the wallet first traded
carry the right cost basis.

### 5.4 Corporate actions

Splits and similar actions on tokenized equities change quantities without a
trade. They are **declared inputs**, committed in every epoch tree exactly
like prices:

```
CorporateAction { token, block, numerator, denominator }
```

From `block` on, both `tracked_qty` and `untracked_qty` of `token` are
multiplied by `numerator ÷ denominator` (a 2-for-1 split is `2/1`); cost basis
is unchanged. An action applies before any event in its block. Sources (issuer
notices, oracles) inform the table; the commitment is what testifies.

## 6. Epochs and metrics

### 6.1 Epochs

- Epoch length is `EPOCH_SECONDS = 3600`. Epoch `e` covers chain time
  `[genesis + e × 3600, genesis + (e + 1) × 3600)`.
- Its block range is contiguous with the previous epoch's and ends at the
  last block before the epoch's end time; the close time is the end minus one
  second.
- **Level** at time `t` is `realized_pnl + unrealized_pnl(t)`, where
  `unrealized_pnl = Σ tracked_qty × mark − tracked_cost` over tokens with a
  mark. Tokens never marked contribute 0.
- **Capital deployed** is `Σ tracked_cost` over non-quote tokens.

**Observations.** Within an epoch, the level is observed after each block
containing an event for the wallet, and at the epoch close.

**Emission.** A wallet produces a summary for an epoch if it has any event in
the epoch, or holds a marked non-quote tracked position at the close.
Otherwise its level cannot change and the epoch leaves no trace.

### 6.2 Summary path

For each summary: `open_level` is the previous close (0 for a new wallet);
`high_level` and `low_level` are the extremes over `open_level` and the
epoch's observations; `intra_drawdown` is the largest drop from a running
peak within the epoch, starting from `open_level`; `capital_max` is the
largest capital deployed observed. Running all-time values (`all_peak_level`,
`all_max_drawdown`, `all_max_capital`) are updated at every observation.

**Granularity.** Drawdown is measured at observations. A spike and recovery
inside one epoch with no event for the wallet is captured only through the
close; when the wallet does trade, every trade block is observed.

### 6.3 Wins and losses

A **closing disposal** is a priced fill with `q_t > 0` whose `sold_token` is
not a quote asset. It is a win if `proceeds_t − cost_out > 0` and a loss if
`< 0`. `win_rate_bps = wins × 10000 ÷ (wins + losses)`.

### 6.4 Fees

v0 does not deduct gas. Venue fees are included implicitly, since amounts are
what the wallet actually paid and received.

### 6.5 Windows

A window is a range of epochs `[a, b]`. Windows always snap to epoch
boundaries; there are no timestamp windows. Standard windows ending at `b`:

| Window | Epochs |
|---|---|
| 7d | `[b − 167, b]` |
| 30d | `[b − 719, b]` |
| all | `[0, b]` |

Given `prior` = the wallet's latest summary before `a` (if any) and `W` = its
summaries in `[a, b]` in order (`last` = the final one):

- **Additive metrics** (realized PnL, volume, untracked proceeds, wins,
  losses, fills, unpriced fills): `last.cum_x − prior.cum_x` (0 if no prior).
- **Drawdown:** with `peak = prior.close_level` (or `W[0].open_level`) and
  `dd = 0`, for each `s` in `W`:
  `dd = max(dd, s.intra_drawdown, peak − s.low_level)`, then
  `peak = max(peak, s.high_level)`. `max_drawdown_bps = dd × 10000 ÷ max
  capital_max over W`. This fold is exact with respect to observations, and
  over `[0, b]` equals `last.all_max_drawdown`.
- **Unrealized PnL:** `last.unrealized_pnl`. **Age:** from `last.first_block`.

**Canonical claim form:** `claim(wallet, metric, op, value, a, b)`, checked
against the summaries above and the committed roots of the epochs they belong
to.

### 6.6 Leaderboards

The default leaderboard ranks by **30d** realized PnL; 7d and all-time are
alternatives. Every row also shows all-time figures and age, so recent luck
is visible against the full record. Rows flagged `PARTIAL` or
`INVENTORY_DEFICIT` are excluded by default.

## 7. Flags

| Bit | Flag | Meaning |
|---|---|---|
| 0 | `PARTIAL` | At least one fill was unpriced |
| 1 | `INVENTORY_DEFICIT` | The wallet disposed of more than Merk saw it hold |
| 2 | `UNTRACKED_HEAVY` | `untracked_proceeds > volume ÷ 2` |

Flags are cumulative and part of every summary leaf. Consumers SHOULD treat
flagged records with caution.

## 8. Epoch summary

```
EpochSummary {
  spec_version: u16, chain_id: u64, wallet: address,
  epoch: u64, prev_epoch: u64 | none,
  first_block: u64, last_block: u64,
  cum_realized_pnl: i128, cum_volume_usd: u128, cum_untracked_proceeds: u128,
  cum_wins: u64, cum_losses: u64, cum_fills: u64, cum_unpriced_fills: u64,
  unrealized_pnl: i128,
  open_level: i128, close_level: i128, high_level: i128, low_level: i128,
  intra_drawdown: u128, capital_max: u128,
  all_peak_level: i128, all_max_drawdown: u128, all_max_capital: u128,
  flags: u32,
  state_hash: bytes32
}
```

`prev_epoch` links each summary to the wallet's previous one. `state_hash`
commits to the full carried state at the close (§9.1), so the state that the
next epoch starts from is pinned.

## 9. Commitment

### 9.1 Encoding

All integers are fixed-width big-endian; signed integers are two's
complement; an absent `u64` is `0xFFFFFFFFFFFFFFFF`; lists are prefixed with
their length as a `u32`.

An epoch tree commits **every** input its summaries were computed from, each
as one leaf over a complete, canonically ordered list, so a verifier can be
sure it was given exactly the right inputs, not just inputs that exist:

```
header_leaf    = keccak256( 0x00 ‖ 0x06 ‖ spec_version(2) ‖ chain_id(8) ‖ epoch(8)
                            ‖ from_block(8) ‖ to_block(8) ‖ start_ts(8) ‖ end_ts(8)
                            ‖ quote[] (20 each) ‖ bridges[] (20 each) )
price_set_leaf = keccak256( 0x00 ‖ 0x02 ‖ count ‖ for each point by (token, timestamp):
                            token(20) ‖ timestamp(8) ‖ price(16) )
action_leaf    = keccak256( 0x00 ‖ 0x03 ‖ count ‖ for each action by (block, token):
                            token(20) ‖ block(8) ‖ numerator(8) ‖ denominator(8) )
events_leaf    = keccak256( 0x00 ‖ 0x05 ‖ wallet(20) ‖ epoch(8) ‖ count ‖ events in canonical order )
summary_leaf   = keccak256( 0x00 ‖ 0x01 ‖ fields of §8 in order, fixed width )
```

- The **price set** is every non-quote price point the epoch used: points it
  derived inside its own time range, points committed by earlier epochs in the
  trailing `MAX_PRICE_AGE`, the latest committed mark of every token a carried
  wallet holds, and the points needed to value new wallets' pre-history. Quote
  assets are fixed by the header and are not listed. Each epoch derives only
  points inside its own time range; earlier points are reused exactly as
  committed.
- **Events** are canonical: ascending `(block, tx_index, log_index)`, ties
  broken by encoding. A fill encodes as `0x01 ‖ block(8) ‖ tx_index(4) ‖
  log_index(4) ‖ timestamp(8) ‖ venue(2) ‖ sold_token(20) ‖ sold_amount(16) ‖
  bought_token(20) ‖ bought_amount(16)`; a transfer as `0x02 ‖ block(8) ‖
  tx_index(4) ‖ log_index(4) ‖ timestamp(8) ‖ token(20) ‖ amount(16) ‖
  direction(1, 0 = in)`. On a wallet's first epoch the list includes its
  pre-history (§5.3).

```
state_hash   = keccak256( 0x00 ‖ 0x04 ‖ for each non-empty position by token:
                            token(20) ‖ tracked_qty(16) ‖ tracked_cost(16) ‖ untracked_qty(16)
                          ‖ realized_pnl(16) ‖ untracked_proceeds(16) ‖ inventory_deficit(1)
                          ‖ cum_volume(16) ‖ max_drawdown(16) ‖ max_capital(16)
                          ‖ cum_wins(8) ‖ cum_losses(8) ‖ cum_fills(8) ‖ cum_unpriced(8)
                          ‖ first_block(8) ‖ last_block(8) ‖ through_block(8)
                          ‖ close_level(16) ‖ peak_level(16) )
```

With these, a summary is a pure function of committed data: the prior
summary's carried state (pinned by its `state_hash`), the wallet's events
leaf, the price set, the action set and the header.

### 9.2 Tree

- An epoch's leaves are its header, price set and action set, plus one summary
  leaf and one events leaf per wallet with a summary. Leaves are sorted
  ascending by hash and deduplicated.
- Internal node: `keccak256( 0x01 ‖ min(a, b) ‖ max(a, b) )`.
- A node without a sibling at its level is promoted unchanged.
- The root of an empty tree is `bytes32(0)`.

The `0x00` / `0x01` prefixes separate leaves from nodes, so no internal node
can be passed off as a leaf.

### 9.3 On-chain

Each epoch posts `(epoch, root, from_block, to_block, spec_version)` to the
commitment contract. Epochs are sequential and their block ranges contiguous.
A summary is committed for an epoch iff its leaf has a Merkle path to that
epoch's root.

### 9.4 History requirement

Pre-history (§5.3) depends on the indexed history before an epoch, so an
epoch MUST NOT be scored unless the history is indexed contiguously from the
chain's first block through the epoch's last block. Scored otherwise, a new
wallet's record would silently miss earlier deposits.

## 10. Known limitations and open questions

1. **Window completeness.** A window proof shows each presented summary is
   committed, and `prev_epoch` links show none were skipped *between* them.
   It cannot yet show that no later summary exists before `b`, because the
   hash-sorted tree does not support non-membership proofs. In stage 0 this
   is covered by the operator trust that already applies; stage 1 needs
   key-sorted trees (or a per-wallet index leaf) to make omissions provable.
2. **Wallet linkage.** v0 is one wallet, one record, with no clustering. An
   operator can retire a bad wallet and start fresh. Age and cumulative
   volume are the partial defense; clustering is future work, deliberately
   not shipped as a heuristic that would be gamed publicly.
3. **Fees.** Gas is not deducted (§6.4). Measuring it needs one receipt per
   transaction.
4. **Native ETH.** Not yet observed (§4).
5. **Collusion in pricing.** Two or more colluding traders can still satisfy
   the §3.1 minimums for a token nobody else trades. Pool-liquidity
   thresholds are a candidate fix.
6. **Return basis.** Drawdown is relative to max capital deployed. A
   time-weighted (unitized NAV) return would be comparable across wallets of
   different sizes.
7. **Rounding.** Truncation toward zero is not symmetric for negative values;
   confirm this is acceptable.
