# Dev log

What shipped, what broke, and the evidence. Newest first.

---

## 2026-11-03: stage 1 statement, checked on mainnet data

**Shipped.** `merk-program`: given only committed inputs, it re-derives one
wallet's epoch summary and checks it is the committed one. An SP1 guest wraps
it; a separate CI workflow builds the guest.
([b77a7c8](https://github.com/merk-sh/merk/commit/b77a7c8),
[8f0161f](https://github.com/merk-sh/merk/commit/8f0161f))

**Checked.** `merk-indexer audit` re-derived all 3,318 summaries across five
test epochs of mainnet data from committed inputs alone, in under 8 seconds.
On a real wallet's input, dropping one event, doubling one price, inflating
the prior PnL or claiming the wallet was new were each rejected.

**Ran in the zkVM.** CI executes the SP1 guest (without proving) on a real
wallet's transition from epoch 0 to epoch 1, and requires its public values
to match the native run byte for byte. They do: 10.2 million instructions
for a transition with 1 event and 2,195 committed prices.

**Cost to fix later.** Nearly all of those instructions are hashing and
decoding the epoch's full price set, which every wallet's proof currently
carries (about 800 KB of input for a busy wallet). Committing prices so a
proof only needs the tokens it touches, without losing completeness, is the
first thing to change before proving at scale.

## 2026-11-03: ops hygiene

**Shipped.** The committer key now reaches only the committer container; the
Postgres password moved out of the compose file; daily database backups with
a documented restore; CI actions pinned to commit SHAs with a weekly run;
`SECURITY.md` with private vulnerability reporting.
([3a212d7](https://github.com/merk-sh/merk/commit/3a212d7))

## 2026-11-03: complete committed inputs

**Shipped.** Every epoch tree now commits the full set of inputs its
summaries were computed from: a header, the complete price set, the corporate
actions, and one events leaf per wallet. A summary is now a pure function of
committed data, which is what a stage 1 proof needs. Scorer and prover share
one replay function.
([b9dd79f](https://github.com/merk-sh/merk/commit/b9dd79f), [afc72f5](https://github.com/merk-sh/merk/commit/afc72f5), [ad8f417](https://github.com/merk-sh/merk/commit/ad8f417))

**Broke, then fixed.** Each epoch was recomputing price points from just
before its start using a truncated sample window, so the same token and time
could get two different prices in two epochs. Epochs now derive only their
own points and reuse earlier ones exactly as committed.

**Found.** Rescoring the same data twice gave different roots, but the code
wasn't at fault: a backfill was adding older history underneath, which
changes new wallets' pre-history. With the backfill paused, two full runs
give identical roots. Scoring now refuses an epoch unless history is indexed
contiguously from the chain's first block.

## 2026-11-03: track records, not snapshots

**Shipped.** Records are cumulative state carried across one-hour epochs.
Each epoch a wallet trades or holds a marked position produces one committed
summary; 7d, 30d and all-time windows are folds over summaries. Leaderboards
default to 30d and show all-time figures and age on every row. Scoring is
incremental: one epoch's events plus carried state, never full history.
([5508265](https://github.com/merk-sh/merk/commit/5508265), [6c51864](https://github.com/merk-sh/merk/commit/6c51864), [e1d8f3d](https://github.com/merk-sh/merk/commit/e1d8f3d),
[4030f97](https://github.com/merk-sh/merk/commit/4030f97))

**Checked.** Folding every wallet's summaries in TypeScript reproduces the
all-time values Rust tracked incrementally, for all 1,373 wallets in the test
epochs. The first run caught one real bug (capital held at an epoch's open
was missing from the all-time maximum), fixed in [3efbba4](https://github.com/merk-sh/merk/commit/3efbba4).

## 2026-11-03: prices that survive real data

**Broke.** On one hour of mainnet, a wallet showed $2.5 quintillion of
realized PnL. Then $234 trillion. Then $28 quadrillion. Three causes:

1. A single fill paying $50 for a near-zero token amount set a price on its
   own.
2. Wallet-level fills are bad price samples: routers take fees, burn tokens
   and send output elsewhere, so the wallet's net rate isn't the market's.
3. Some tokens only ever trade one way, paying out dust for real money.

**Fixed.** Prices are now the median of **pool-level** swap samples over 10
minutes, need at least 3 samples from 2 traders, and need both buys and
sells. Token-to-token fills are valued at the lower leg. Realized PnL in the
test epochs now ranges from −$5,002 to +$409.
([21ce03b](https://github.com/merk-sh/merk/commit/21ce03b), [d596061](https://github.com/merk-sh/merk/commit/d596061), [6ddfc3e](https://github.com/merk-sh/merk/commit/6ddfc3e),
[e3f8796](https://github.com/merk-sh/merk/commit/e3f8796))

**Also broke.** The public RPC returns `blockTimestamp: 0x0` in logs for
anything but the newest blocks, which silently zeroed most stored timestamps.
The indexer now treats zero as missing and fetches headers.
([8d715bb](https://github.com/merk-sh/merk/commit/8d715bb))

## 2026-11-03: API, committer, deploy

**Shipped.** REST API serving records with Merkle proofs; MCP tools
(`get_record`, `prove_claim`, `verify_claim`) that work over HTTP or from a
database; a root committer that posts epochs in order, never re-sends one,
and stops if the chain and database disagree; Docker images and a compose
stack.
([d1fa93f](https://github.com/merk-sh/merk/commit/d1fa93f), [382aa74](https://github.com/merk-sh/merk/commit/382aa74), [0c26741](https://github.com/merk-sh/merk/commit/0c26741),
[0611f32](https://github.com/merk-sh/merk/commit/0611f32))

**Rehearsed.** On a local fork of Robinhood Chain: deployed `RootCommitment`,
committed an epoch root, verified a real record's proof with the contract's
own `verify()`, and had `verify_claim` confirm the root on-chain. A forged
leaf and a tampered database root were both rejected.

## 2026-11-03: first records from mainnet

**Shipped.** Indexer, scoring and commitment end to end. One hour of mainnet
(36,000 blocks) gave 27,276 trades from 1,545 wallets, scored in under a
second. Hand-checked one wallet against its raw trades.
([e0a4811](https://github.com/merk-sh/merk/commit/e0a4811), [0a554d7](https://github.com/merk-sh/merk/commit/0a554d7))

## 2026-11-03: scaffold

**Shipped.** Scoring spec v0 draft, `merk-core` (deterministic scoring and
Merkle commitments, no I/O so it can run in a zkVM), the indexer, the
`RootCommitment` contract, the MCP server and CI. Rust, Solidity and
TypeScript share one test vector, so their encodings can't drift.
([4214d86](https://github.com/merk-sh/merk/commit/4214d86), [98269d3](https://github.com/merk-sh/merk/commit/98269d3), [5180b5f](https://github.com/merk-sh/merk/commit/5180b5f),
[d21c408](https://github.com/merk-sh/merk/commit/d21c408))
