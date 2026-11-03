# @merk-sh/api

Read-only HTTP API over the database written by `merk-indexer`. Records,
leaves and Merkle proofs are served exactly as `merk-core` stored them at
scoring time; this service never rebuilds a tree.

## Endpoints

| Route | Returns |
|---|---|
| `GET /health` | `{ ok, latest_epoch }` |
| `GET /v0/roots/latest` | Latest epoch: `{ epoch, root, from_block, to_block, spec_version, leaf_count, commit_tx }` |
| `GET /v0/roots/:epoch` | That epoch |
| `GET /v0/records/:wallet[?epoch=N]` | `{ epoch, root, record, leaf, proof }`. Without `epoch`, the latest epoch that has a record for the wallet |
| `GET /v0/leaderboard` | `{ epoch, root, sort, offset, rows: [{ rank, record }] }` |

Leaderboard parameters: `epoch` (default latest), `sort` (`realized_pnl` or
`volume_usd`), `limit` (1 to 100, default 50), `offset`, `include_flagged`
(default `false`: records flagged `PARTIAL` or `INVENTORY_DEFICIT` are left
out).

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
and `Store` implements the `records` interface directly. A hosted MCP
endpoint is the same process mounting those tools on an HTTP transport, so
local and hosted MCP behave identically.

## Test

```bash
npm test                                  # parameter validation
DATABASE_URL=postgres://… npm test        # plus end-to-end checks on real epochs
```
