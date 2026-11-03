/**
 * Read committed roots directly from the RootCommitment contract, so
 * verification does not depend on the Merk API.
 */
import { keccak_256 } from "@noble/hashes/sha3.js";

import { toHex } from "./record.js";

const SELECTOR = toHex(keccak_256(new TextEncoder().encode("epochs(uint64)")).slice(0, 4));

export async function onchainRoot(rpcUrl: string, contract: string, epoch: number): Promise<string | null> {
  const data = SELECTOR + BigInt(epoch).toString(16).padStart(64, "0");
  const res = await fetch(rpcUrl, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "eth_call", params: [{ to: contract, data }, "latest"] }),
  });
  const body = (await res.json()) as { result?: string; error?: unknown };
  if (!body.result || body.result === "0x") return null; // reverted: unknown epoch
  return "0x" + body.result.slice(2, 66).toLowerCase();
}
