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

Scoring runs as a deterministic program inside a zkVM. Proofs attest that a
record is the correct output of the public program over data committed in
root R. An on-chain verifier lets contracts gate on claims
(e.g. "max drawdown < 15% over 90 days").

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
