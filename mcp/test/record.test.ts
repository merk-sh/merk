import { describe, expect, it } from "vitest";

import {
  evaluate,
  foldWindow,
  summaryLeaf,
  verifyProof,
  verifyWindow,
  type EpochSummary,
  type WindowProof,
} from "../src/lib.js";

const E18 = 10n ** 18n;
const s = (n: bigint) => (n * E18).toString();

// Same summary as `sample_summary()` in crates/merk-core/examples/test_vector.rs.
const sample: EpochSummary = {
  spec_version: 0,
  chain_id: 4663,
  wallet: "0x" + "77".repeat(20),
  epoch: 42,
  prev_epoch: 40,
  first_block: 900,
  last_block: 1990,
  cum_realized_pnl: s(-1500n),
  cum_volume_usd: s(90_000n),
  cum_untracked_proceeds: "0",
  cum_wins: 12,
  cum_losses: 7,
  cum_fills: 19,
  cum_unpriced_fills: 0,
  unrealized_pnl: s(250n),
  open_level: s(-1000n),
  close_level: s(-1250n),
  high_level: s(-900n),
  low_level: s(-1400n),
  intra_drawdown: s(500n),
  capital_max: s(16_000n),
  all_peak_level: s(800n),
  all_max_drawdown: s(2200n),
  all_max_capital: s(20_000n),
  flags: 0,
  state_hash: "0x" + "ab".repeat(32),
};

describe("cross-implementation vectors (Rust ↔ TypeScript)", () => {
  it("summary leaf matches merk-core", () => {
    expect(summaryLeaf(sample)).toBe("0xb75fe0c5f32a2f883add81e42eae6e417f10840e3d754b4f87c84b544212e7f1");
  });

  it("merkle proof matches merk-core", () => {
    const root = "0xa670aa0be7f67085950a80fab1e1a75a0b92a8e48c9ed90911a4ac18ba632350";
    const leaf = "0x8b1ee1fe558a710f2082c69143e46b930ca5b3307f4ef06163c48fb327111f2d";
    const proof = ["0x7e4c8b04744c33a7fb429925d6570391622611dca75ff372c090d069568f2946"];
    expect(verifyProof(root, leaf, proof)).toBe(true);
    expect(verifyProof(root, leaf, [])).toBe(false);
  });
});

/** A two-epoch path: buy, dip, recover. */
function summaries(): EpochSummary[] {
  const a: EpochSummary = {
    ...sample,
    epoch: 1,
    prev_epoch: null,
    cum_realized_pnl: "0",
    cum_volume_usd: s(1000n),
    cum_wins: 0,
    cum_losses: 0,
    cum_fills: 1,
    open_level: "0",
    close_level: s(-200n),
    high_level: "0",
    low_level: s(-200n),
    intra_drawdown: s(200n),
    capital_max: s(1000n),
  };
  const b: EpochSummary = {
    ...a,
    epoch: 3,
    prev_epoch: 1,
    cum_realized_pnl: s(150n),
    cum_volume_usd: s(2150n),
    cum_wins: 1,
    cum_fills: 2,
    open_level: s(-200n),
    close_level: s(150n),
    high_level: s(150n),
    low_level: s(-300n),
    intra_drawdown: s(100n),
  };
  return [a, b];
}

describe("window folding", () => {
  it("folds additive metrics and drawdown", () => {
    const w = foldWindow(0, 3, null, summaries())!;
    expect(w.realized_pnl).toBe(s(150n));
    expect(w.volume_usd).toBe(s(2150n));
    // peak 0 → low −300 across epochs: drawdown 300 on capital 1000.
    expect(w.max_drawdown_usd).toBe(s(300n));
    expect(w.max_drawdown_bps).toBe(3000);
    expect(w.active_epochs).toBe(2);
  });

  it("subtracts the prior summary", () => {
    const [a, b] = summaries();
    const w = foldWindow(2, 3, a!, [b!])!;
    expect(w.realized_pnl).toBe(s(150n));
    expect(w.volume_usd).toBe(s(1150n));
    expect(w.fill_count).toBe(1);
  });
});

function proofOf(prior: EpochSummary | null, window: EpochSummary[]): WindowProof {
  // Single-leaf trees: root = leaf, empty path.
  const item = (x: EpochSummary) => ({ summary: x, leaf: summaryLeaf(x), proof: [], root: summaryLeaf(x), to_block: 5000 });
  return { wallet: sample.wallet, from_epoch: 2, to_epoch: 3, prior: prior && item(prior), summaries: window.map(item) };
}

describe("window proofs and claims", () => {
  it("accepts a well-formed proof and evaluates the claim", () => {
    const [a, b] = summaries();
    const c = verifyWindow(proofOf(a!, [b!]));
    expect(c.valid).toBe(true);
    expect(evaluate(c.stats, { metric: "realized_pnl", op: "gte", value: s(100n) }).holds).toBe(true);
    expect(evaluate(c.stats, { metric: "age_blocks", op: "eq", value: "4100" }, c.to_block).holds).toBe(true);
  });

  it("rejects a dropped prior, a tampered summary and a broken chain", () => {
    const [a, b] = summaries();
    expect(verifyWindow(proofOf(null, [b!])).checks.chained).toBe(false);
    const tampered = proofOf(a!, [b!]);
    tampered.summaries[0]!.summary = { ...b!, cum_realized_pnl: s(9_999n) };
    expect(verifyWindow(tampered).checks.leaves_match_summaries).toBe(false);
    expect(verifyWindow(proofOf(a!, [{ ...b!, prev_epoch: 0 }])).checks.chained).toBe(false);
  });

  it("rejects flagged windows by default", () => {
    const [a, b] = summaries();
    const c = verifyWindow(proofOf(a!, [{ ...b!, flags: 2 }]));
    expect(evaluate(c.stats, { metric: "fill_count", op: "gt", value: "0" }).reason).toMatch(/forbidden flags/);
  });
});
