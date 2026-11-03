/**
 * Epoch summaries, leaf encoding, Merkle verification and window folding.
 * Mirrors scoring-spec/v0 §6.5, §8–§9 and crates/merk-core (epoch.rs,
 * merkle.rs) byte for byte.
 */
import { keccak_256 } from "@noble/hashes/sha3.js";
import { z } from "zod";

const hex = (n: number) =>
  z.string().regex(new RegExp(`^0x[0-9a-fA-F]{${n * 2}}$`), `expected ${n}-byte hex`);
const int = z.string().regex(/^-?\d+$/, "expected integer string");
const uint = z.string().regex(/^\d+$/, "expected unsigned integer string");
const u64 = z.number().int().nonnegative();

export const Address = hex(20);
export const Hash = hex(32);

/** Monetary fields are 18-decimal fixed-point integers encoded as strings. */
export const EpochSummary = z.object({
  spec_version: z.number().int().min(0).max(0xffff),
  chain_id: u64,
  wallet: Address,
  epoch: u64,
  prev_epoch: u64.nullable(),
  first_block: u64,
  last_block: u64,
  cum_realized_pnl: int,
  cum_volume_usd: uint,
  cum_untracked_proceeds: uint,
  cum_wins: u64,
  cum_losses: u64,
  cum_fills: u64,
  cum_unpriced_fills: u64,
  unrealized_pnl: int,
  open_level: int,
  close_level: int,
  high_level: int,
  low_level: int,
  intra_drawdown: uint,
  capital_max: uint,
  all_peak_level: int,
  all_max_drawdown: uint,
  all_max_capital: uint,
  flags: u64,
  state_hash: Hash,
});
export type EpochSummary = z.infer<typeof EpochSummary>;

export const Flags = {
  PARTIAL: 1 << 0,
  INVENTORY_DEFICIT: 1 << 1,
  UNTRACKED_HEAVY: 1 << 2,
} as const;

const NONE_U64 = (1n << 64n) - 1n;

function be(value: bigint, bytes: number, signed = false): Uint8Array {
  const bits = BigInt(bytes * 8);
  let v = value;
  if (signed && v < 0n) v = (1n << bits) + v;
  if (v < 0n || v >= 1n << bits) throw new RangeError(`${value} does not fit in ${bytes} bytes`);
  const out = new Uint8Array(bytes);
  for (let i = bytes - 1; i >= 0; i--) {
    out[i] = Number(v & 0xffn);
    v >>= 8n;
  }
  return out;
}

export function fromHex(s: string): Uint8Array {
  const h = s.startsWith("0x") ? s.slice(2) : s;
  const out = new Uint8Array(h.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(h.slice(2 * i, 2 * i + 2), 16);
  return out;
}

export function toHex(b: Uint8Array): string {
  return "0x" + Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
}

function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

/** Canonical encoding (spec §9.1), without the leaf prefix and type tag. */
export function encodeSummary(s: EpochSummary): Uint8Array {
  const B = BigInt;
  return concat([
    be(B(s.spec_version), 2),
    be(B(s.chain_id), 8),
    fromHex(s.wallet),
    be(B(s.epoch), 8),
    be(s.prev_epoch === null ? NONE_U64 : B(s.prev_epoch), 8),
    be(B(s.first_block), 8),
    be(B(s.last_block), 8),
    be(B(s.cum_realized_pnl), 16, true),
    be(B(s.cum_volume_usd), 16),
    be(B(s.cum_untracked_proceeds), 16),
    be(B(s.cum_wins), 8),
    be(B(s.cum_losses), 8),
    be(B(s.cum_fills), 8),
    be(B(s.cum_unpriced_fills), 8),
    be(B(s.unrealized_pnl), 16, true),
    be(B(s.open_level), 16, true),
    be(B(s.close_level), 16, true),
    be(B(s.high_level), 16, true),
    be(B(s.low_level), 16, true),
    be(B(s.intra_drawdown), 16),
    be(B(s.capital_max), 16),
    be(B(s.all_peak_level), 16, true),
    be(B(s.all_max_drawdown), 16),
    be(B(s.all_max_capital), 16),
    be(B(s.flags), 4),
    fromHex(s.state_hash),
  ]);
}

export function summaryLeaf(s: EpochSummary): string {
  return toHex(keccak_256(concat([new Uint8Array([0x00, 0x01]), encodeSummary(s)])));
}

function compare(a: Uint8Array, b: Uint8Array): number {
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return a[i]! - b[i]!;
  return 0;
}

/** keccak256(0x01 ‖ min(a, b) ‖ max(a, b)) */
export function hashPair(a: string, b: string): string {
  const [x, y] = [fromHex(a), fromHex(b)];
  const [lo, hi] = compare(x, y) <= 0 ? [x, y] : [y, x];
  return toHex(keccak_256(concat([new Uint8Array([0x01]), lo, hi])));
}

export function computeRoot(leaf: string, proof: string[]): string {
  return proof.reduce((node, sib) => hashPair(node, sib), leaf.toLowerCase());
}

export function verifyProof(root: string, leaf: string, proof: string[]): boolean {
  return computeRoot(leaf, proof) === root.toLowerCase();
}

// ---------------------------------------------------------------- windows

export interface WindowStats {
  from_epoch: number;
  to_epoch: number;
  realized_pnl: string;
  unrealized_pnl: string;
  volume_usd: string;
  untracked_proceeds: string;
  wins: number;
  losses: number;
  fill_count: number;
  unpriced_fills: number;
  max_drawdown_usd: string;
  max_drawdown_bps: number | null;
  max_capital: string;
  active_epochs: number;
  first_block: number;
  flags: number;
}

const max = (a: bigint, b: bigint) => (a > b ? a : b);

/**
 * Window metrics from summaries (spec §6.5). `prior` is the wallet's latest
 * summary before `fromEpoch`; `window` is every summary in
 * `[fromEpoch, toEpoch]`, ascending. Returns null if `window` is empty.
 */
export function foldWindow(
  fromEpoch: number,
  toEpoch: number,
  prior: EpochSummary | null,
  window: EpochSummary[],
): WindowStats | null {
  const last = window[window.length - 1];
  if (!last) return null;
  const B = BigInt;
  const base = (f: (s: EpochSummary) => string | number) => (prior ? B(f(prior)) : 0n);

  let peak = prior ? B(prior.close_level) : B(window[0]!.open_level);
  let dd = 0n;
  let capital = 0n;
  for (const s of window) {
    dd = max(max(dd, B(s.intra_drawdown)), max(0n, peak - B(s.low_level)));
    peak = max(peak, B(s.high_level));
    capital = max(capital, B(s.capital_max));
  }
  const bps = capital > 0n ? (dd * 10_000n) / capital : null;

  return {
    from_epoch: fromEpoch,
    to_epoch: toEpoch,
    realized_pnl: (B(last.cum_realized_pnl) - base((s) => s.cum_realized_pnl)).toString(),
    unrealized_pnl: last.unrealized_pnl,
    volume_usd: (B(last.cum_volume_usd) - base((s) => s.cum_volume_usd)).toString(),
    untracked_proceeds: (B(last.cum_untracked_proceeds) - base((s) => s.cum_untracked_proceeds)).toString(),
    wins: last.cum_wins - Number(base((s) => s.cum_wins)),
    losses: last.cum_losses - Number(base((s) => s.cum_losses)),
    fill_count: last.cum_fills - Number(base((s) => s.cum_fills)),
    unpriced_fills: last.cum_unpriced_fills - Number(base((s) => s.cum_unpriced_fills)),
    max_drawdown_usd: dd.toString(),
    max_drawdown_bps: bps === null ? null : Number(bps > 0xfffffffen ? 0xfffffffen : bps),
    max_capital: capital.toString(),
    active_epochs: window.length,
    first_block: last.first_block,
    flags: last.flags,
  };
}
