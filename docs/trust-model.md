# Trust model

We state exactly what you have to trust at each stage. We never claim more
than is built.

## Stage 0: signed records (current target)

| You trust | Why |
|---|---|
| Merk's operator key | Records are computed off-chain and signed by us |
| The scoring spec semantics | Metric definitions are human judgment |
| Robinhood Chain | Data is only as good as the chain |

**Mitigation:** the spec is public and versioned, every number links to the
transactions behind it, and committed roots let anyone check that published
records match the committed history. Anyone can recompute.

This is a signed-score model. We say so plainly.

## Stage 1: proven computation

Scoring runs as a deterministic program inside a zkVM
(`crates/merk-program`, built for SP1). A proof attests:

> The summary committed in epoch root R for wallet W is exactly what
> replaying W's committed events from its prior committed state produces,
> using R's committed header, prices and corporate actions.

Every input is committed as a leaf over a complete list (spec §9.1), so the
program cannot be fed a convenient subset. The same `verify_transition`
function runs natively (`merk-indexer audit` re-derives every summary of an
epoch this way) and in the guest. An on-chain verifier then lets contracts
gate on claims (e.g. "max drawdown < 15% over 90 days").

Not covered by a transition proof: that the committed events match the
chain (stage 2), and, for a wallet first seen in an epoch, that it had no
earlier summary (spec §10.1).

You no longer trust our computation. **You still trust that R is the right
data.** ZK over a self-trusted root inherits the root's trust.

ZK also enables selective disclosure: prove the claim, keep the trades private.

## Stage 2: challengeable data

Root proposers bond $MERK. Anyone can challenge a root with a fraud proof
against canonical chain data; a successful challenge slashes the proposer.

Final statement: **public program + bonded, challengeable data + ZK-proven
computation.**

## Always true

- Trust-minimization covers **correctness**, not **liveness**. If we stop
  posting roots, no new records are committed.
- Proofs inherit the chain's integrity, including its sequencer.
- Scoring-spec semantics are judgment calls. They are public and versioned so
  disagreements are explicit.
