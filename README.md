# Merk

[![ci](https://github.com/merk-sh/merk/actions/workflows/ci.yml/badge.svg)](https://github.com/merk-sh/merk/actions/workflows/ci.yml)

**Proof or it didn't happen.**

Merk turns an on-chain trading history into verifiable claims (realized PnL,
max drawdown, win rate, volume, solvency) that any person, protocol, or agent
can check in one call.

Target chain: **Robinhood Chain** (Arbitrum Orbit L2, chain ID `4663`).

> **Status: pre-alpha.** Nothing here is production-ready. Scores are not yet
> published. See [docs/trust-model.md](docs/trust-model.md) for exactly what is
> and is not trust-minimized at each stage, and the [dev log](docs/log.md) for
> what has shipped and what broke along the way.

## How it works

```
  chain (RPC)                Merk                                consumers
 ┌───────────┐   logs +   ┌──────────┐  positions  ┌─────────┐  records   ┌──────────┐
 │ blocks    │──receipts─▶│ indexer  │────────────▶│ scoring │──────────▶ │ API/MCP  │
 │ receipts  │            │ decoder  │             │ (core)  │            │          │
 └───────────┘            └──────────┘             └─────────┘            └──────────┘
                               │                        │
                               ▼                        ▼
                        canonical history  ──▶  Merkle root R  ──▶  RootCommitment.sol
```

1. **Index:** backfill and tail the chain; decode swaps, fills and transfers
   from logs and receipts; reconstruct per-wallet positions.
2. **Commit:** periodically compute a Merkle root over the canonical indexed
   history (and the price inputs used for marks) and post it on-chain.
3. **Serve:** expose records and claims through a REST API and an MCP server
   for agents.

Every metric is defined in the versioned [scoring spec](scoring-spec/). The
spec is the source of truth; the code is one implementation of it.

## Repository layout

| Path | What it is | Stack |
|---|---|---|
| [`scoring-spec/`](scoring-spec/) | Versioned metric definitions | Markdown |
| [`crates/merk-core/`](crates/merk-core/) | Deterministic scoring + Merkle commitments. No I/O, so it can run unchanged inside a zkVM | Rust |
| [`crates/merk-indexer/`](crates/merk-indexer/) | RPC ingestion, event decoding, Postgres persistence, epoch scoring and audit | Rust |
| [`crates/merk-program/`](crates/merk-program/) | Stage 1 statement: a summary is the correct replay of committed inputs. Native, and an SP1 guest | Rust |
| [`contracts/`](contracts/) | On-chain root commitment (verifier + staking later) | Solidity / Foundry |
| [`api/`](api/) | REST API: records with proofs, roots, leaderboards | TypeScript |
| [`mcp/`](mcp/) | MCP server: `get_record`, `prove_claim`, `verify_claim` | TypeScript |
| [`deploy/`](deploy/) | Dockerfiles and compose stack | Docker |
| [`docs/`](docs/) | Architecture and trust model | Markdown |

## Quick start

```bash
git clone --recurse-submodules https://github.com/merk-sh/merk && cd merk
cp .env.example .env   # set MERK_RPC_URL, POSTGRES_PASSWORD and DATABASE_URL

# Rust: core, indexer, stage 1 program
cargo test --workspace

# Contracts
(cd contracts && forge test)

# MCP server, then the API (which reuses its summary and proof code)
(cd mcp && npm install && npm run build)
(cd api && npm install && npm test)
```

The indexer needs an archive-capable RPC endpoint and a Postgres database
(both set in `.env`):

```bash
cargo run -p merk-indexer -- migrate
cargo run -p merk-indexer -- backfill --from 0
cargo run -p merk-indexer -- score --all  # summaries + Merkle root for each completed epoch
```

## Principles

- **Recomputable.** Spec, code and committed inputs are public. Anyone can
  re-derive any number.
- **Honest about trust.** Each stage states its assumptions plainly. We never
  claim trustlessness beyond what is built.
- **Never moves money.** Merk reads and attests. No custody, no pools, no vaults.

## License

[MIT](LICENSE)
