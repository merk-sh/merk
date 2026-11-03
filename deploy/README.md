# deploy

Container images and a compose stack for running Merk.

| Service | Image | What it does |
|---|---|---|
| `postgres` | `postgres:16` | Canonical indexed history. Back it up daily. |
| `migrate` | `merk-indexer` | Applies schema migrations, then exits |
| `indexer` | `merk-indexer` | Follows the chain head (`tail`) |
| `scorer` | `merk-indexer` | Scores every completed one-hour epoch, checking every 5 minutes |
| `api` | `merk-api` | REST API on port 8080 |
| `committer` | `merk-api` | Posts epoch roots on-chain (profile `commit`) |

```bash
cp .env.example .env                       # set MERK_RPC_URL
docker compose -f deploy/docker-compose.yml up -d
docker compose -f deploy/docker-compose.yml run --rm indexer backfill --from <block>
```

Both images build from the repository root and are built in CI on every push.

## Going live

1. **RPC.** An archive-capable endpoint for `MERK_RPC_URL`. The public RPC
   works for testing but rate-limits a full backfill.
2. **Contract.** Deploy `RootCommitment` with the committer address
   (`contracts/README.md`), then set `MERK_COMMITMENT_ADDRESS` and
   `MERK_COMMITTER_KEY` and start the `commit` profile. The committer only
   needs gas for one transaction per epoch.
3. **Monitoring.** Point `MERK_HEARTBEAT_URL` at a dead-man's-switch check.
   The committer pings it after every successful cycle; a missed ping means
   roots stopped being posted.
4. **Hostnames.** `api.merk.sh` → the `api` service. `mcp.merk.sh` → the same
   service once the hosted MCP route is mounted (the tools already accept a
   database-backed record source).

## Rehearsal on a local fork

The full on-chain path can be exercised without spending gas:

```bash
anvil --fork-url https://rpc.mainnet.chain.robinhood.com --chain-id 4663
# deploy RootCommitment to http://127.0.0.1:8545 with an anvil test key,
# then run the committer against it
MERK_RPC_URL=http://127.0.0.1:8545 MERK_COMMITMENT_ADDRESS=0x… \
  MERK_COMMITTER_KEY=0x… npm --prefix api run commit
```
