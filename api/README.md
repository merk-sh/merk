# @merk-sh/api

Read-only HTTP API over the database written by `merk-indexer`. Epoch
summaries, leaves and Merkle paths are served exactly as `merk-core` stored
them at scoring time; this service never rebuilds a tree.

## Endpoints

Windows are ranges of epochs (spec §6.5): `window=7d|30d|all` ending at
`epoch` (default latest), or explicit `from=A&to=B`. Default is `30d`.

| Route | Returns |
|---|---|
| `GET /health` | `{ ok, latest_epoch }` |
| `GET /v0/roots/latest`, `/v0/roots/:epoch` | `{ epoch, root, from_block, to_block, start_ts, end_ts, epoch_seconds, spec_version, leaf_count, commit_tx }` |
| `GET /v0/wallets/:wallet` | `{ wallet, from_epoch, to_epoch, window, all_time }` with window metrics folded from summaries |
| `GET /v0/wallets/:wallet/proof` | Window proof: the wallet's summaries in the window plus the one before it, each with leaf, Merkle path, root and the epoch's last block |
| `GET /v0/leaderboard` | `{ from_epoch, to_epoch, sort, offset, rows: [{ rank, wallet, window, all_time }] }` |

Leaderboard parameters: the window parameters, `sort` (`realized_pnl` or
`volume_usd`), `limit` (1 to 100, default 50), `offset`, `include_flagged`
(default `false`: rows flagged `PARTIAL` or `INVENTORY_DEFICIT` are left out).
Ranking uses the additive metric in SQL; each row's full window metrics are
folded with the same code verifiers use.

USD values are 18-decimal fixed-point integer strings. Responses carry
`access-control-allow-origin: *`.

## Run

```bash
cd ../mcp && npm install && npm run build   # shared record/proof code
cd ../api && npm install && npm run build
DATABASE_URL=postgres://… PORT=8080 npm start
```

## Hosted MCP

The MCP tools live in `@merk-sh/mcp` as `registerTools(server, { records })`,
and `Store` implements the `records` interface (`windowProof`) directly. A hosted MCP
endpoint is the same process mounting those tools on an HTTP transport, so
local and hosted MCP behave identically.

## Test

```bash
npm test                                  # parameter validation
DATABASE_URL=postgres://… npm test        # plus end-to-end checks on real epochs
```
