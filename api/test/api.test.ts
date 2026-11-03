import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { verifyWindow, WindowProof } from "@merk-sh/mcp";

import { createHandler } from "../src/server.js";
import { Store } from "../src/store.js";

async function serve(store: Store): Promise<{ server: Server; base: string }> {
  const server = createServer(createHandler(store));
  await new Promise<void>((r) => server.listen(0, r));
  return { server, base: `http://127.0.0.1:${(server.address() as AddressInfo).port}` };
}

const get = async (base: string, path: string) => {
  const res = await fetch(base + path);
  return { status: res.status, body: (await res.json()) as any };
};

const W = "0x" + "a".repeat(40);

describe("parameter validation (no database)", () => {
  // Validation must reject before any query runs.
  const store = new Proxy({} as Store, {
    get: () => () => Promise.reject(new Error("store should not be called")),
  });
  let ctx: { server: Server; base: string };
  beforeAll(async () => (ctx = await serve(store)));
  afterAll(() => ctx.server.close());

  it.each([
    ["/v0/wallets/0x1234", 400],
    [`/v0/wallets/${W}?window=1h`, 400],
    [`/v0/wallets/${W}/proof?to=5`, 400],
    [`/v0/wallets/${W}/proof?window=7d&from=1&to=2`, 400],
    ["/v0/leaderboard?sort=wins", 400],
    ["/v0/leaderboard?limit=1000", 400],
    ["/v0/leaderboard?include_flagged=maybe", 400],
    ["/nope", 404],
  ])("%s → %i", async (path, status) => {
    expect((await get(ctx.base, path)).status).toBe(status);
  });
});

const DB = process.env.DATABASE_URL;

describe.skipIf(!DB)("against an indexed database", () => {
  let store: Store;
  let ctx: { server: Server; base: string };
  beforeAll(async () => {
    store = Store.connect(DB!);
    ctx = await serve(store);
  });
  afterAll(async () => {
    ctx.server.close();
    await store.close();
  });

  it("serves health and the latest root", async () => {
    const h = await get(ctx.base, "/health");
    expect(h.body.ok).toBe(true);
    const r = await get(ctx.base, "/v0/roots/latest");
    expect(r.body.epoch).toBe(h.body.latest_epoch);
    expect(r.body.root).toMatch(/^0x[0-9a-f]{64}$/);
  });

  it("serves 30d leaderboards with all-time and age, sorted, unflagged", async () => {
    const { body } = await get(ctx.base, "/v0/leaderboard?limit=20");
    expect(body.rows.length).toBeGreaterThan(0);
    const pnl = body.rows.map((r: any) => BigInt(r.window.realized_pnl));
    for (let i = 1; i < pnl.length; i++) expect(pnl[i - 1] >= pnl[i]).toBe(true);
    for (const r of body.rows) {
      expect(r.window.flags & 0b11).toBe(0);
      expect(r.all_time.age_blocks).toBeGreaterThanOrEqual(0);
    }
  });

  it("serves window proofs that verify independently and match the leaderboard", async () => {
    const latest = (await get(ctx.base, "/v0/roots/latest")).body.epoch as number;
    const from = Math.max(0, latest - 2);
    const { body: board } = await get(ctx.base, `/v0/leaderboard?from=${from}&to=${latest}&limit=15&include_flagged=true`);
    for (const row of board.rows) {
      const { status, body } = await get(ctx.base, `/v0/wallets/${row.wallet}/proof?from=${from}&to=${latest}`);
      expect(status).toBe(200);
      const check = verifyWindow(WindowProof.parse(body));
      expect(check.checks).toEqual(Object.fromEntries(Object.keys(check.checks).map((k) => [k, true])));
      expect(check.stats).toEqual(row.window);
    }
  });

  it("404s on unknown wallets and epochs", async () => {
    expect((await get(ctx.base, "/v0/wallets/0x" + "0".repeat(40))).status).toBe(404);
    expect((await get(ctx.base, "/v0/roots/999999")).status).toBe(404);
  });
});
