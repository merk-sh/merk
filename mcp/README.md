# @merk-sh/mcp

MCP server for Merk. Lets any agent fetch, prove and independently verify
performance claims about Robinhood Chain wallets.

## Tools

| Tool | Input | Returns |
|---|---|---|
| `get_record` | `wallet`, window | Window metrics plus all-time drawdown and age |
| `prove_claim` | `wallet`, `claim`, window | Claim result and a self-contained window proof |
| `verify_claim` | `claim`, `proof` | Recomputes every summary leaf, checks every Merkle path and the `prev_epoch` chain, optionally checks each root on-chain, then re-derives the metrics and re-evaluates the claim |

A window is `window: "7d" | "30d" | "all"` (default `30d`, ending at `epoch`,
default latest) or explicit `from_epoch` and `to_epoch`. The canonical claim
is `claim(wallet, metric, op, value, from_epoch, to_epoch)`:

```json
{ "metric": "max_drawdown_bps", "op": "lt", "value": "1500" }
```

Metrics: `realized_pnl`, `unrealized_pnl`, `volume_usd`, `max_drawdown_usd`,
`max_drawdown_bps`, `win_rate_bps`, `fill_count`, `active_epochs`,
`age_blocks`. USD values are 18-decimal fixed-point integer strings. Windows
flagged `PARTIAL` or `INVENTORY_DEFICIT` fail claims unless `forbid_flags`
says otherwise.

## Install

```json
{
  "mcpServers": {
    "merk": {
      "command": "npx",
      "args": ["-y", "@merk-sh/mcp"],
      "env": {
        "MERK_RPC_URL": "https://rpc.mainnet.chain.robinhood.com",
        "MERK_COMMITMENT_ADDRESS": "0x…"
      }
    }
  }
}
```

| Env | Purpose |
|---|---|
| `MERK_API_URL` | REST API base. Default `https://api.merk.sh` |
| `MERK_RPC_URL` + `MERK_COMMITMENT_ADDRESS` | Read roots from the commitment contract instead of trusting the bundle's root |

## Trust

`verify_claim` checks that every summary in the proof is committed in its
epoch's root and that none was dropped between them. It cannot yet prove that
no later summary exists before the window's end (spec §10.1), and at stage 0
the summaries themselves are computed off-chain by Merk; see
[docs/trust-model.md](../docs/trust-model.md).

## API contract

```
GET /v0/wallets/:wallet/proof?window=30d   (or ?from=A&to=B)
→ { wallet, from_epoch, to_epoch,
    prior: ProvenSummary | null, summaries: ProvenSummary[] }
ProvenSummary = { summary: EpochSummary, leaf, proof: bytes32[], root, to_block }
```

## Develop

```bash
npm install
npm run build
npm test      # includes Rust ↔ TypeScript summary encoding vectors
```
