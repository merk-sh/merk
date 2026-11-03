# Architecture

Merk is a three-stage pipeline: **index → commit → serve**.

## 1. Index (`crates/merk-indexer`)

The indexer is the only component that talks to the chain.

- **Source of truth is RPC.** Canonical events come from `eth_getLogs` and
  transaction receipts. The decoder is designed to work from logs + receipts
  alone so it never depends on trace methods, which vary by provider.
- **Provider-agnostic.** The RPC URL is configuration. Any archive-capable
  endpoint works.
- **Backfill, then tail.** `backfill` walks a block range in chunks; `tail`
  follows the head with an N-confirmation buffer (`MERK_CONFIRMATIONS`) so
  reorgs on the sequencer never reach committed data.
- **Decoders are per venue.** Each venue (AMM pools, order books, bonding
  curves) implements a `Decoder` that turns raw logs into normalized
  `Fill`s and `Transfer`s. Multi-hop routes are collapsed into a single
  economic trade per transaction per wallet.

### Data flow

```
eth_getLogs(range) ──▶ RawLog ──▶ Decoder(venue) ──▶ Fill / Transfer
                                                        │
                                                        ▼
                                                Postgres (events, pool swaps)
                                                        │
                                                        ▼
               carried wallet state + one epoch ──▶ merk-core::advance ──▶ EpochSummary
                                                        │
                                                        ▼
                         summaries over epochs [a, b] ──▶ fold_window ──▶ window metrics
```

### Storage

Postgres holds the canonical history (`blocks`, `fills`, `transfers`,
`pool_swaps`), declared inputs (`price_points`, `corporate_actions`), carried
`wallet_state`, committed `epoch_summaries`, and `roots`.

### Scoring

Scoring is incremental: each run scores one fixed-length epoch from that
epoch's events plus carried state, never the full history. Epochs anchor
truth; windows (7d, 30d, all) are views folded from summaries. Schema: [`crates/merk-indexer/migrations`](../crates/merk-indexer/migrations).

The indexed history is the core asset. Daily backups are mandatory.

## 2. Commit (`crates/merk-core::merkle`, `contracts/`)

At each epoch:

1. Serialize every leaf (one per epoch summary, plus every price input and
   corporate action the epoch used) in canonical byte order.
2. Build a binary Merkle tree with domain-separated hashing (leaf vs. node
   prefixes, sorted pairs).
3. Post `(epoch, root, fromBlock, toBlock, specVersion)` to
   `RootCommitment.sol`.

Any record can then be proven against an on-chain root with a Merkle path.

Missed commitments are credibility events: the root job runs under a
dead-man's-switch monitor.

## 3. Serve (`api/`, `mcp/`)

- **REST API (`api/`):** records with Merkle proofs, roots, leaderboards.
  Proofs are computed once by `merk-core` at scoring time and stored, so
  there is one authoritative tree implementation.
- **MCP server:** `get_record`, `prove_claim`, `verify_claim`. The tools are
  transport-independent: the stdio package calls the REST API, and a hosted
  endpoint can mount the same tools in the API process.

Any frontend (leaderboard, explorer views) is a client of the API and lives
outside this repository. Every number it shows should link to the
transactions behind it.

## Why `merk-core` has no I/O

Scoring must be a pure function of committed inputs:

```
summary = advance(state, spec_version, epoch_events[wallet], prices)
```

Keeping `merk-core` free of networking, clocks, randomness and floating
point means the same code compiles into a zkVM guest in stage 1. A proof
then attests: *this record is the correct output of this public program
over data committed in root R.*

All monetary math uses fixed-point integers (`i128`, 18-decimal scale).
