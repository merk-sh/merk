/**
 * Claims: a single comparison over one record metric,
 * e.g. "max_drawdown_bps < 1500" or "realized_pnl >= 10000e18".
 */
import { z } from "zod";

import { Flags, type WalletRecord } from "./record.js";

export const Metric = z.enum([
  "realized_pnl",
  "unrealized_pnl",
  "total_pnl",
  "volume_usd",
  "max_drawdown_usd",
  "max_drawdown_bps",
  "win_rate_bps",
  "fill_count",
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

/** The metric's value, or null if undefined for this record. */
export function metricValue(r: WalletRecord, m: Metric): bigint | null {
  switch (m) {
    case "realized_pnl":
      return BigInt(r.realized_pnl);
    case "unrealized_pnl":
      return BigInt(r.unrealized_pnl);
    case "total_pnl":
      return BigInt(r.realized_pnl) + BigInt(r.unrealized_pnl);
    case "volume_usd":
      return BigInt(r.volume_usd);
    case "max_drawdown_usd":
      return BigInt(r.max_drawdown_usd);
    case "max_drawdown_bps":
      return r.max_drawdown_bps === null ? null : BigInt(r.max_drawdown_bps);
    case "win_rate_bps": {
      const n = r.wins + r.losses;
      return n === 0 ? null : BigInt(Math.floor((r.wins * 10_000) / n));
    }
    case "fill_count":
      return BigInt(r.fill_count);
    case "age_blocks":
      return BigInt(Math.max(0, r.to_block - r.first_block));
  }
}

export interface ClaimResult {
  holds: boolean;
  actual: string | null;
  reason?: string;
}

export function evaluate(r: WalletRecord, c: Claim): ClaimResult {
  const forbidden = c.forbid_flags ?? DEFAULT_FORBIDDEN;
  if (r.flags & forbidden) {
    return { holds: false, actual: null, reason: `record has forbidden flags 0x${(r.flags & forbidden).toString(16)}` };
  }
  const v = metricValue(r, c.metric);
  if (v === null) return { holds: false, actual: null, reason: `${c.metric} is undefined for this record` };
  const t = BigInt(c.value);
  const holds = { lt: v < t, lte: v <= t, gt: v > t, gte: v >= t, eq: v === t }[c.op];
  return { holds, actual: v.toString() };
}
