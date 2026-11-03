#!/usr/bin/env node
/**
 * Merk MCP server (stdio).
 *
 * Tools:
 *   get_record   - a wallet's published performance record
 *   prove_claim  - a self-contained bundle proving a claim about a wallet
 *   verify_claim - check a bundle independently (leaf, Merkle path, root, claim)
 *
 * Env:
 *   MERK_API_URL              REST API base (default https://api.merk.sh)
 *   MERK_RPC_URL              optional; with MERK_COMMITMENT_ADDRESS, roots are
 *   MERK_COMMITMENT_ADDRESS   read from chain instead of trusted from the bundle
 */
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";

import { MerkApi, RecordWithProof } from "./api.js";
import { onchainRoot } from "./chain.js";
import { Claim, evaluate } from "./claims.js";
import { Address, recordLeaf, verifyProof } from "./record.js";

const API_URL = process.env.MERK_API_URL ?? "https://api.merk.sh";
const RPC_URL = process.env.MERK_RPC_URL;
const COMMITMENT = process.env.MERK_COMMITMENT_ADDRESS;

const TRUST_NOTE =
  "Stage 0: records are computed off-chain by Merk and roots are posted by a single committer key. " +
  "The Merkle proof shows the record is in the committed root; it does not yet prove the computation.";

const api = new MerkApi(API_URL);

const server = new McpServer({ name: "merk", version: "0.0.1" });

const json = (value: unknown) => ({
  content: [{ type: "text" as const, text: JSON.stringify(value, null, 2) }],
});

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
      epoch: z.number().int().nonnegative().optional().describe("Epoch; defaults to latest"),
    },
  },
  async ({ wallet, epoch }) => {
    const r = await api.record(wallet, epoch);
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
    const r = await api.record(wallet, epoch);
    const leafOk = recordLeaf(r.record) === r.leaf.toLowerCase();
    const pathOk = verifyProof(r.root, r.leaf, r.proof);
    if (!leafOk || !pathOk) throw new Error("API returned an inconsistent proof; refusing to bundle");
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
    if (RPC_URL && COMMITMENT) {
      const root = await onchainRoot(RPC_URL, COMMITMENT, bundle.epoch);
      checks.root_committed_onchain = root === bundle.root.toLowerCase();
    } else {
      checks.root_committed_onchain = "skipped (set MERK_RPC_URL and MERK_COMMITMENT_ADDRESS)";
    }
    const result = evaluate(bundle.record, claim);
    const valid = Object.values(checks).every((v) => v !== false);
    return json({ valid, holds: valid && result.holds, result, checks, trust: TRUST_NOTE });
  },
);

await server.connect(new StdioServerTransport());
