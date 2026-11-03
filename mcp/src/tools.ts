/**
 * Merk MCP tools, independent of transport and of where records come from.
 *
 * The stdio server (index.ts) wires these to the REST API over HTTP. A hosted
 * server can wire the same tools to its own database, so local and hosted
 * MCP behave identically.
 */
import type { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { z } from "zod";

import { RecordWithProof } from "./api.js";
import { onchainRoot } from "./chain.js";
import { Claim, evaluate } from "./claims.js";
import { Address, recordLeaf, verifyProof } from "./record.js";

/** Anything that can return a wallet's record with its Merkle proof. */
export interface RecordSource {
  record(wallet: string, epoch?: number): Promise<RecordWithProof>;
}

export interface ToolOptions {
  records: RecordSource;
  /** With `commitment`, verify_claim reads roots from chain. */
  rpcUrl?: string;
  commitment?: string;
}

export const TRUST_NOTE =
  "Stage 0: records are computed off-chain by Merk and roots are posted by a single committer key. " +
  "The Merkle proof shows the record is in the committed root; it does not yet prove the computation.";

const json = (value: unknown) => ({
  content: [{ type: "text" as const, text: JSON.stringify(value, null, 2) }],
});

export function registerTools(server: McpServer, opts: ToolOptions): void {
  const { records, rpcUrl, commitment } = opts;

  server.registerTool(
    "get_record",
    {
      title: "Get performance record",
      description:
        "Fetch a wallet's Merk performance record on Robinhood Chain: realized/unrealized PnL, " +
        "max drawdown, win rate, volume, activity and data-quality flags. USD values are " +
        "18-decimal fixed-point integer strings.",
      inputSchema: {
        wallet: Address.describe("0x-prefixed wallet address"),
        epoch: z.number().int().nonnegative().optional().describe("Epoch; defaults to the latest with a record"),
      },
    },
    async ({ wallet, epoch }) => {
      const r = await records.record(wallet, epoch);
      return json({ epoch: r.epoch, root: r.root, record: r.record });
    },
  );

  server.registerTool(
    "prove_claim",
    {
      title: "Prove a claim",
      description:
        "Evaluate a claim (metric, comparison, threshold) against a wallet's record and return a " +
        "self-contained bundle (record, leaf, Merkle proof, epoch, root) that anyone can check with " +
        "verify_claim. Example: { metric: 'max_drawdown_bps', op: 'lt', value: '1500' }.",
      inputSchema: {
        wallet: Address,
        claim: Claim,
        epoch: z.number().int().nonnegative().optional(),
      },
    },
    async ({ wallet, claim, epoch }) => {
      const r = await records.record(wallet, epoch);
      const leafOk = recordLeaf(r.record) === r.leaf.toLowerCase();
      const pathOk = verifyProof(r.root, r.leaf, r.proof);
      if (!leafOk || !pathOk) throw new Error("Record source returned an inconsistent proof; refusing to bundle");
      return json({ claim, result: evaluate(r.record, claim), bundle: r, trust: TRUST_NOTE });
    },
  );

  server.registerTool(
    "verify_claim",
    {
      title: "Verify a claim bundle",
      description:
        "Independently verify a bundle from prove_claim: recompute the leaf from the record, check " +
        "the Merkle path to the root, optionally confirm the root on-chain, and re-evaluate the claim.",
      inputSchema: { claim: Claim, bundle: RecordWithProof },
    },
    async ({ claim, bundle }) => {
      const leaf = recordLeaf(bundle.record);
      const checks: Record<string, boolean | string> = {
        leaf_matches_record: leaf === bundle.leaf.toLowerCase(),
        proof_reaches_root: verifyProof(bundle.root, leaf, bundle.proof),
      };
      if (rpcUrl && commitment) {
        const root = await onchainRoot(rpcUrl, commitment, bundle.epoch);
        checks.root_committed_onchain = root === bundle.root.toLowerCase();
      } else {
        checks.root_committed_onchain = "skipped (no RPC URL and commitment address configured)";
      }
      const result = evaluate(bundle.record, claim);
      const valid = Object.values(checks).every((v) => v !== false);
      return json({ valid, holds: valid && result.holds, result, checks, trust: TRUST_NOTE });
    },
  );
}
