/**
 * Merk MCP tools, independent of transport and of where records come from.
 *
 * The stdio server (index.ts) wires these to the REST API over HTTP. A hosted
 * server can wire the same tools to its own database, so local and hosted
 * MCP behave identically.
 */
import type { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";

import { WindowSpec } from "./api.js";
import { onchainRoot } from "./chain.js";
import { Claim, evaluate, verifyWindow, WindowProof } from "./claims.js";
import { Address } from "./record.js";

/** Anything that can return a wallet's window proof. */
export interface RecordSource {
  windowProof(wallet: string, w: WindowSpec): Promise<WindowProof>;
}

export interface ToolOptions {
  records: RecordSource;
  /** With `commitment`, verify_claim reads roots from chain. */
  rpcUrl?: string;
  commitment?: string;
}

export const TRUST_NOTE =
  "Stage 0: summaries are computed off-chain by Merk and roots are posted by a single committer key. " +
  "Merkle proofs show each summary is in a committed root, and prev_epoch links show none were dropped " +
  "between them; the computation itself is not yet proven.";

const json = (value: unknown) => ({
  content: [{ type: "text" as const, text: JSON.stringify(value, null, 2) }],
});

const windowShape = {
  window: WindowSpec.shape.window.describe("7d, 30d (default) or all; ends at `epoch` (default latest)"),
  epoch: WindowSpec.shape.epoch,
  from_epoch: WindowSpec.shape.from_epoch.describe("Explicit window start; use with to_epoch"),
  to_epoch: WindowSpec.shape.to_epoch,
};

export function registerTools(server: McpServer, opts: ToolOptions): void {
  const { records, rpcUrl, commitment } = opts;

  server.registerTool(
    "get_record",
    {
      title: "Get performance record",
      description:
        "A wallet's Merk track record on Robinhood Chain for a window of epochs (7d, 30d or all): " +
        "realized/unrealized PnL, max drawdown, win rate, volume, active epochs and data-quality flags, " +
        "plus all-time drawdown and age. USD values are 18-decimal fixed-point integer strings.",
      inputSchema: { wallet: Address.describe("0x-prefixed wallet address"), ...windowShape },
    },
    async ({ wallet, ...w }) => {
      const p = await records.windowProof(wallet, w);
      const { stats, to_block } = verifyWindow(p);
      const last = p.summaries.at(-1)?.summary;
      return json({
        wallet: p.wallet,
        from_epoch: p.from_epoch,
        to_epoch: p.to_epoch,
        window: stats,
        all_time: last && {
          realized_pnl: last.cum_realized_pnl,
          volume_usd: last.cum_volume_usd,
          max_drawdown_usd: last.all_max_drawdown,
          first_block: last.first_block,
          age_blocks: to_block === null ? null : to_block - last.first_block,
        },
      });
    },
  );

  server.registerTool(
    "prove_claim",
    {
      title: "Prove a claim",
      description:
        "Evaluate a claim (metric, comparison, threshold) over a window of epochs and return a " +
        "self-contained window proof that anyone can check with verify_claim. Example: " +
        "{ metric: 'max_drawdown_bps', op: 'lt', value: '1500' } over window '30d'.",
      inputSchema: { wallet: Address, claim: Claim, ...windowShape },
    },
    async ({ wallet, claim, ...w }) => {
      const p = await records.windowProof(wallet, w);
      const check = verifyWindow(p);
      if (!check.valid) throw new Error(`Record source returned an inconsistent proof: ${JSON.stringify(check.checks)}`);
      return json({ claim, result: evaluate(check.stats, claim, check.to_block), proof: p, trust: TRUST_NOTE });
    },
  );

  server.registerTool(
    "verify_claim",
    {
      title: "Verify a claim",
      description:
        "Independently verify a window proof from prove_claim: recompute every summary leaf, check " +
        "every Merkle path and the prev_epoch chain, optionally confirm each root on-chain, then " +
        "re-derive the window metrics and re-evaluate the claim.",
      inputSchema: { claim: Claim, proof: WindowProof },
    },
    async ({ claim, proof }) => {
      const check = verifyWindow(proof);
      const checks: Record<string, boolean | string> = { ...check.checks };
      if (rpcUrl && commitment) {
        const items = [...(proof.prior ? [proof.prior] : []), ...proof.summaries];
        const onchain = await Promise.all(items.map((i) => onchainRoot(rpcUrl, commitment, i.summary.epoch)));
        checks.roots_committed_onchain = items.every((i, k) => onchain[k] === i.root.toLowerCase());
      } else {
        checks.roots_committed_onchain = "skipped (no RPC URL and commitment address configured)";
      }
      const result = evaluate(check.stats, claim, check.to_block);
      const valid = Object.values(checks).every((v) => v !== false);
      return json({ valid, holds: valid && result.holds, result, checks, trust: TRUST_NOTE });
    },
  );
}
