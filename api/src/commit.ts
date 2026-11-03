/**
 * Root committer: posts scored epochs to RootCommitment, in order.
 *
 *   node dist/commit.js            commit everything pending, then exit
 *   node dist/commit.js --watch    keep doing so every MERK_COMMIT_INTERVAL seconds
 *
 * Env:
 *   DATABASE_URL, MERK_RPC_URL, MERK_COMMITMENT_ADDRESS
 *   MERK_COMMITTER_KEY       0x-prefixed private key of the contract's committer
 *   MERK_CHAIN_ID            default 4663
 *   MERK_COMMIT_INTERVAL     default 300
 *   MERK_HEARTBEAT_URL       optional; pinged after every successful cycle
 *
 * Safety: an epoch the contract already has is never re-sent. If its on-chain
 * root differs from the database, the committer stops with an error rather
 * than continuing past a divergence.
 */
import pg from "pg";
import {
  createPublicClient,
  createWalletClient,
  defineChain,
  http,
  parseAbi,
  type Address,
  type Hex,
} from "viem";
import { privateKeyToAccount } from "viem/accounts";

const ABI = parseAbi([
  "function epochCount() view returns (uint64)",
  "function epochs(uint64) view returns ((bytes32 root, uint64 fromBlock, uint64 toBlock, uint16 specVersion, uint64 committedAt))",
  "function committer() view returns (address)",
  "function commit(uint64 epoch, bytes32 root, uint64 fromBlock, uint64 toBlock, uint16 specVersion)",
]);

function env(name: string): string {
  const v = process.env[name];
  if (!v) throw new Error(`${name} is required`);
  return v;
}

interface PendingRoot {
  epoch: bigint;
  root: Hex;
  from_block: bigint;
  to_block: bigint;
  spec_version: number;
  commit_tx: Hex | null;
}

export async function commitPending(): Promise<number> {
  const rpcUrl = env("MERK_RPC_URL");
  const address = env("MERK_COMMITMENT_ADDRESS") as Address;
  const account = privateKeyToAccount(env("MERK_COMMITTER_KEY") as Hex);
  const chain = defineChain({
    id: Number(process.env.MERK_CHAIN_ID ?? 4663),
    name: "Robinhood Chain",
    nativeCurrency: { name: "Ether", symbol: "ETH", decimals: 18 },
    rpcUrls: { default: { http: [rpcUrl] } },
  });
  const pub = createPublicClient({ chain, transport: http(rpcUrl) });
  const wallet = createWalletClient({ chain, account, transport: http(rpcUrl) });

  const onchainCommitter = await pub.readContract({ address, abi: ABI, functionName: "committer" });
  if (onchainCommitter.toLowerCase() !== account.address.toLowerCase()) {
    throw new Error(`key ${account.address} is not the contract's committer (${onchainCommitter})`);
  }

  const db = new pg.Client({ connectionString: env("DATABASE_URL") });
  await db.connect();
  try {
    const { rows } = await db.query(
      "SELECT epoch, root, from_block, to_block, spec_version, commit_tx FROM roots ORDER BY epoch",
    );
    const roots: PendingRoot[] = rows.map((r) => ({
      epoch: BigInt(r.epoch),
      root: ("0x" + (r.root as Buffer).toString("hex")) as Hex,
      from_block: BigInt(r.from_block),
      to_block: BigInt(r.to_block),
      spec_version: Number(r.spec_version),
      commit_tx: r.commit_tx ? (("0x" + (r.commit_tx as Buffer).toString("hex")) as Hex) : null,
    }));

    let count = await pub.readContract({ address, abi: ABI, functionName: "epochCount" });
    let sent = 0;

    for (const r of roots) {
      if (r.epoch < count) {
        const onchain = await pub.readContract({ address, abi: ABI, functionName: "epochs", args: [r.epoch] });
        if (onchain.root.toLowerCase() !== r.root.toLowerCase()) {
          throw new Error(`epoch ${r.epoch}: on-chain root ${onchain.root} != database root ${r.root}`);
        }
        continue;
      }
      if (r.epoch !== count) throw new Error(`gap: contract expects epoch ${count}, next scored epoch is ${r.epoch}`);

      const hash = await wallet.writeContract({
        address,
        abi: ABI,
        functionName: "commit",
        args: [r.epoch, r.root, r.from_block, r.to_block, r.spec_version],
      });
      const receipt = await pub.waitForTransactionReceipt({ hash });
      if (receipt.status !== "success") throw new Error(`epoch ${r.epoch}: commit tx ${hash} reverted`);
      await db.query("UPDATE roots SET commit_tx = $1 WHERE epoch = $2", [
        Buffer.from(hash.slice(2), "hex"),
        r.epoch.toString(),
      ]);
      console.log(`committed epoch ${r.epoch} root ${r.root} in ${hash} (block ${receipt.blockNumber})`);
      count += 1n;
      sent += 1;
    }
    return sent;
  } finally {
    await db.end();
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const watch = process.argv.includes("--watch");
  const interval = Number(process.env.MERK_COMMIT_INTERVAL ?? 300) * 1000;
  do {
    try {
      const n = await commitPending();
      if (n === 0) console.log("nothing to commit");
      // Dead-man's switch: a missed ping means roots stopped being posted.
      if (process.env.MERK_HEARTBEAT_URL) await fetch(process.env.MERK_HEARTBEAT_URL).catch(() => {});
    } catch (e) {
      console.error(e instanceof Error ? e.message : e);
      if (!watch) process.exit(1);
    }
    if (watch) await new Promise((r) => setTimeout(r, interval));
  } while (watch);
}
