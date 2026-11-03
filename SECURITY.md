# Security

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub: on this repository,
open **Security → Report a vulnerability**. Do not open a public issue for
anything that could put funds, keys or committed records at risk.

Include what you found, how to reproduce it, and the impact you expect. We
aim to acknowledge reports within three working days.

## Scope

In scope:

- `contracts/`: the on-chain root commitment and, later, verifier and
  staking contracts
- `crates/merk-core`: scoring, Merkle commitments and proof verification
- `crates/merk-indexer`, `api/`, `mcp/`: ingestion, serving and the MCP tools
- the scoring spec, where a flaw lets a record be inflated or forged

Especially valuable: any way to make a wallet's committed record show more
PnL, less drawdown or more history than its on-chain activity supports, or
to make a proof verify for a record that is not committed.

## Supported versions

Merk is pre-alpha. Only the `main` branch is supported.
