# deploy

Container images and a compose stack for running Merk.

| Service | Image | What it does |
|---|---|---|
| `postgres` | `postgres:16` | Canonical indexed history |
| `backup` | `postgres:16` | Daily `pg_dump` into the `backups` volume, kept `BACKUP_KEEP_DAYS` days |
| `migrate` | `merk-indexer` | Applies schema migrations, then exits |
| `indexer` | `merk-indexer` | Follows the chain head (`tail`) |
| `scorer` | `merk-indexer` | Scores every completed one-hour epoch, checking every 5 minutes |
| `api` | `merk-api` | REST API on port 8080 |
| `committer` | `merk-api` | Posts epoch roots on-chain (profile `commit`) |

```bash
cp .env.example .env                       # set MERK_RPC_URL and POSTGRES_PASSWORD
docker compose --env-file .env -f deploy/docker-compose.yml up -d
docker compose --env-file .env -f deploy/docker-compose.yml run --rm indexer backfill --from 0
```

Secrets are split so each container gets only what it needs: `.env` holds
shared settings and the database password, and `.env.committer` holds the
committer key, which only the `committer` service receives.

Both images build from the repository root and are built in CI on every push.

## Backups and restore

The indexed history is the asset: a full backfill takes days on a public RPC.
The `backup` service writes a compressed dump every 24 hours to the `backups`
volume. That volume lives on the same host, so also copy dumps off-host
(object storage or another machine) on a schedule.

```bash
# list dumps
docker compose --env-file .env -f deploy/docker-compose.yml exec backup ls -lh /backups

# restore one into a fresh database (stop writers first)
docker compose --env-file .env -f deploy/docker-compose.yml stop indexer scorer committer api
docker compose --env-file .env -f deploy/docker-compose.yml exec backup \
  pg_restore --clean --if-exists -d merk /backups/merk-<timestamp>.dump
docker compose --env-file .env -f deploy/docker-compose.yml start indexer scorer committer api
```

Test a restore before you need one.

## Going live

1. **RPC.** An archive-capable endpoint for `MERK_RPC_URL`. The public RPC
   works for testing but rate-limits a full backfill.
2. **Contract.** Deploy `RootCommitment` with the committer address
   (`contracts/README.md`), set `MERK_COMMITMENT_ADDRESS` in `.env` and
   `MERK_COMMITTER_KEY` in `.env.committer`, and start the `commit` profile.
   Use a dedicated committer wallet holding only gas (one transaction per
   epoch), never funds.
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
