import { describe, expect, it } from "vitest";

import { evaluate, Flags, recordLeaf, verifyProof, type WalletRecord } from "../src/lib.js";

const E18 = 10n ** 18n;

// Same record as `sample_record()` in crates/merk-core/examples/test_vector.rs.
const record: WalletRecord = {
  spec_version: 0,
  chain_id: 4663,
  wallet: "0x" + "77".repeat(20),
  from_block: 1000,
  to_block: 2000,
  realized_pnl: (-1500n * E18).toString(),
  unrealized_pnl: (250n * E18).toString(),
  volume_usd: (90_000n * E18).toString(),
  untracked_proceeds: "0",
  max_drawdown_usd: (2000n * E18).toString(),
  max_drawdown_bps: 1250,
  wins: 12,
  losses: 7,
  fill_count: 19,
  unpriced_fills: 0,
  first_block: 900,
  last_block: 1990,
  flags: 0,
};

describe("cross-implementation vectors (Rust ↔ TypeScript)", () => {
  it("record leaf matches merk-core", () => {
    expect(recordLeaf(record)).toBe("0xc2a8c6ba61bbea43ad54c18d3c46fc9db9b6d474ca3b70dbac0573431bbf3d86");
  });

  it("merkle proof matches merk-core", () => {
    const root = "0xc5b5f2848534423e7700e44cd0315319fdfaa0cfb3c7f254ac43f4edd1940e2e";
    const leaf = "0x96fa880865e50094c64797d97cd30f7947e78edf56a134ee9323181ccb3ff6b0";
    const proof = [
      "0x8008212b0150eea74b49e41cb237affdd37af0c1aef3fb72b584b0f68de1be40",
      "0x54c05f25d171e41a7e58c1d73527204d3bc639870b95d17d77aba71cac9249af",
      "0xfe1fde2dfe294ab520adac2715445cc5860200a13e0ce717bd36320cbc734d87",
    ];
    expect(verifyProof(root, leaf, proof)).toBe(true);
    expect(verifyProof(root, leaf, proof.slice(1))).toBe(false);
  });
});

describe("claims", () => {
  it("evaluates comparisons", () => {
    expect(evaluate(record, { metric: "max_drawdown_bps", op: "lt", value: "1500" }).holds).toBe(true);
    expect(evaluate(record, { metric: "total_pnl", op: "gte", value: "0" }).holds).toBe(false);
    expect(evaluate(record, { metric: "win_rate_bps", op: "eq", value: "6315" }).holds).toBe(true);
  });

  it("rejects flagged records by default", () => {
    const r = { ...record, flags: Flags.PARTIAL };
    const res = evaluate(r, { metric: "fill_count", op: "gt", value: "0" });
    expect(res.holds).toBe(false);
    expect(res.reason).toMatch(/forbidden flags/);
  });

  it("treats undefined metrics as not holding", () => {
    const r = { ...record, max_drawdown_bps: null };
    expect(evaluate(r, { metric: "max_drawdown_bps", op: "lt", value: "1" }).holds).toBe(false);
  });
});
