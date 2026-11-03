# @merk-sh/mcp

MCP server for MERK. Lets any agent fetch, prove and independently verify
performance claims about Robinhood Chain wallets.

## Tools

| Tool | Input | Returns |
|---|---|---|
| `get_record` | `wallet`, `epoch?` | The wallet's record for an epoch |
| `prove_claim` | `wallet`, `claim`, `epoch?` | Claim result + self-contained bundle (record, leaf, Merkle proof, root) |
| `verify_claim` | `claim`, `bundle` | Recomputes the leaf, checks the path to the root, optionally checks the root on-chain, re-evaluates the claim |

A claim is one comparison over one metric:

```json
{ "metric": "max_drawdown_bps", "op": "lt", "value": "1500" }
```

Metrics: `realized_pnl`, `unrealized_pnl`, `total_pnl`, `volume_usd`,
`max_drawdown_usd`, `max_drawdown_bps`, `win_rate_bps`, `fill_count`,
`age_blocks`. USD values are 18-decimal fixed-point integer strings. Records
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

`verify_claim` checks that the record is committed in an on-chain root. At
stage 0 the record itself is computed off-chain by MERK; see
[docs/trust-model.md](../docs/trust-model.md).

## API contract

```
GET /v0/records/:wallet[?epoch=N]
→ { epoch, root, record: WalletRecord, leaf, proof: bytes32[] }
```

## Develop

```bash
npm install
npm run build
npm test      # includes Rust ↔ TypeScript encoding vectors
```
