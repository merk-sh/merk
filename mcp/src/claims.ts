/**
 * Window proofs and claims (spec §6.5).
 *
 * Canonical claim form: claim(wallet, metric, op, value, from_epoch, to_epoch).
 * A WindowProof carries the wallet's summaries for the window plus the one
 * before it, each with its Merkle path and epoch root, so the claim can be
 * re-derived and checked without trusting whoever produced the proof.
 */
import { z } from "zod";

import { Address, EpochSummary, Flags, foldWindow, Hash, summaryLeaf, verifyProof, type WindowStats } from "./record.js";

export const ProvenSummary = z.object({
  summary: EpochSummary,
  leaf: Hash,
  proof: z.array(Hash),
  root: Hash,
  /** Last block of the summary's epoch. */
  to_block: z.number().int().nonnegative(),
});
export type ProvenSummary = z.infer<typeof ProvenSummary>;

export const WindowProof = z.object({
  wallet: Address,
  from_epoch: z.number().int().nonnegative(),
  to_epoch: z.number().int().nonnegative(),
  prior: ProvenSummary.nullable(),
  summaries: z.array(ProvenSummary),
});
export type WindowProof = z.infer<typeof WindowProof>;

export const Metric = z.enum([
  "realized_pnl",
  "unrealized_pnl",
  "volume_usd",
  "max_drawdown_usd",
  "max_drawdown_bps",
  "win_rate_bps",
  "fill_count",
  "active_epochs",
  "age_blocks",
]);
export type Metric = z.infer<typeof Metric>;

export const Op = z.enum(["lt", "lte", "gt", "gte", "eq"]);
export type Op = z.infer<typeof Op>;

export const Claim = z.object({
  metric: Metric,
  op: Op,
  /** Integer string in the metric's native units (USD fields: 18-decimal fixed point). */
  value: z.string().regex(/^-?\d+$/),
  /** Reject records carrying any of these flags. Defaults to PARTIAL | INVENTORY_DEFICIT. */
  forbid_flags: z.number().int().nonnegative().optional(),
});
export type Claim = z.infer<typeof Claim>;

export const DEFAULT_FORBIDDEN = Flags.PARTIAL | Flags.INVENTORY_DEFICIT;

export interface WindowCheck {
  valid: boolean;
  checks: Record<string, boolean>;
  stats: WindowStats | null;
  /** Last block of the window's final summary, for age. */
  to_block: number | null;
}

/** Recompute every leaf, check every path, and check the summaries chain. */
export function verifyWindow(p: WindowProof): WindowCheck {
  const items = [...(p.prior ? [p.prior] : []), ...p.summaries];
  const wallet = p.wallet.toLowerCase();
  const checks: Record<string, boolean> = {
    leaves_match_summaries: items.every((i) => summaryLeaf(i.summary) === i.leaf.toLowerCase()),
    proofs_reach_roots: items.every((i) => verifyProof(i.root, i.leaf, i.proof)),
    same_wallet: items.every((i) => i.summary.wallet.toLowerCase() === wallet),
    in_window: p.summaries.every((i) => i.summary.epoch >= p.from_epoch && i.summary.epoch <= p.to_epoch),
    prior_before_window: !p.prior || p.prior.summary.epoch < p.from_epoch,
    // Each summary names its predecessor, so none can be dropped in between.
    // Without a prior, the first summary must have no predecessor at all.
    chained: items.every((i, k) =>
      k === 0 ? p.prior !== null || i.summary.prev_epoch === null : i.summary.prev_epoch === items[k - 1]!.summary.epoch,
    ),
  };
  const valid = Object.values(checks).every(Boolean);
  const stats = foldWindow(p.from_epoch, p.to_epoch, p.prior?.summary ?? null, p.summaries.map((i) => i.summary));
  return { valid, checks, stats, to_block: p.summaries.at(-1)?.to_block ?? null };
}

/** The metric's value, or null if undefined for this window. */
export function metricValue(s: WindowStats, m: Metric, toBlock: number | null): bigint | null {
  switch (m) {
    case "realized_pnl":
      return BigInt(s.realized_pnl);
    case "unrealized_pnl":
      return BigInt(s.unrealized_pnl);
    case "volume_usd":
      return BigInt(s.volume_usd);
    case "max_drawdown_usd":
      return BigInt(s.max_drawdown_usd);
    case "max_drawdown_bps":
      return s.max_drawdown_bps === null ? null : BigInt(s.max_drawdown_bps);
    case "win_rate_bps": {
      const n = s.wins + s.losses;
      return n === 0 ? null : BigInt(Math.floor((s.wins * 10_000) / n));
    }
    case "fill_count":
      return BigInt(s.fill_count);
    case "active_epochs":
      return BigInt(s.active_epochs);
    case "age_blocks":
      return toBlock === null ? null : BigInt(Math.max(0, toBlock - s.first_block));
  }
}

export interface ClaimResult {
  holds: boolean;
  actual: string | null;
  reason?: string;
}

export function evaluate(s: WindowStats | null, c: Claim, toBlock: number | null = null): ClaimResult {
  if (!s) return { holds: false, actual: null, reason: "no summaries in window" };
  const forbidden = c.forbid_flags ?? DEFAULT_FORBIDDEN;
  if (s.flags & forbidden) {
    return { holds: false, actual: null, reason: `record has forbidden flags 0x${(s.flags & forbidden).toString(16)}` };
  }
  const v = metricValue(s, c.metric, toBlock);
  if (v === null) return { holds: false, actual: null, reason: `${c.metric} is undefined for this window` };
  const t = BigInt(c.value);
  const holds = { lt: v < t, lte: v <= t, gt: v > t, gte: v >= t, eq: v === t }[c.op];
  return { holds, actual: v.toString() };
}
