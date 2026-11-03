/**
 * WalletRecord, leaf encoding and Merkle verification.
 * Mirrors scoring-spec/v0 §8–§9 and crates/merk-core/src/merkle.rs byte for byte.
 */
import { keccak_256 } from "@noble/hashes/sha3.js";
import { z } from "zod";

const hex = (n: number) =>
  z.string().regex(new RegExp(`^0x[0-9a-fA-F]{${n * 2}}$`), `expected ${n}-byte hex`);
const intString = z.string().regex(/^-?\d+$/, "expected integer string");
const uintString = z.string().regex(/^\d+$/, "expected unsigned integer string");

export const Address = hex(20);
export const Hash = hex(32);

/** Monetary fields are 18-decimal fixed-point integers encoded as strings. */
export const WalletRecord = z.object({
  spec_version: z.number().int().min(0).max(0xffff),
  chain_id: z.number().int().nonnegative(),
  wallet: Address,
  from_block: z.number().int().nonnegative(),
  to_block: z.number().int().nonnegative(),
  realized_pnl: intString,
  unrealized_pnl: intString,
  volume_usd: uintString,
  untracked_proceeds: uintString,
  max_drawdown_usd: uintString,
  max_drawdown_bps: z.number().int().nonnegative().nullable(),
  wins: z.number().int().nonnegative(),
  losses: z.number().int().nonnegative(),
  fill_count: z.number().int().nonnegative(),
  unpriced_fills: z.number().int().nonnegative(),
  first_block: z.number().int().nonnegative(),
  last_block: z.number().int().nonnegative(),
  flags: z.number().int().nonnegative(),
});
export type WalletRecord = z.infer<typeof WalletRecord>;

export const Flags = {
  PARTIAL: 1 << 0,
  INVENTORY_DEFICIT: 1 << 1,
  UNTRACKED_HEAVY: 1 << 2,
} as const;

const UNDEFINED_U32 = 0xffffffff;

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
export function encodeRecord(r: WalletRecord): Uint8Array {
  return concat([
    be(BigInt(r.spec_version), 2),
    be(BigInt(r.chain_id), 8),
    fromHex(r.wallet),
    be(BigInt(r.from_block), 8),
    be(BigInt(r.to_block), 8),
    be(BigInt(r.realized_pnl), 16, true),
    be(BigInt(r.unrealized_pnl), 16, true),
    be(BigInt(r.volume_usd), 16),
    be(BigInt(r.untracked_proceeds), 16),
    be(BigInt(r.max_drawdown_usd), 16),
    be(BigInt(r.max_drawdown_bps ?? UNDEFINED_U32), 4),
    be(BigInt(r.wins), 4),
    be(BigInt(r.losses), 4),
    be(BigInt(r.fill_count), 4),
    be(BigInt(r.unpriced_fills), 4),
    be(BigInt(r.first_block), 8),
    be(BigInt(r.last_block), 8),
    be(BigInt(r.flags), 4),
  ]);
}

export function recordLeaf(r: WalletRecord): string {
  return toHex(keccak_256(concat([new Uint8Array([0x00, 0x01]), encodeRecord(r)])));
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
