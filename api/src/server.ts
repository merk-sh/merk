/**
 * HTTP routes.
 *
 *   GET /health
 *   GET /v0/roots/latest
 *   GET /v0/roots/:epoch
 *   GET /v0/wallets/:wallet[?window=7d|30d|all&epoch=B | ?from=A&to=B]
 *   GET /v0/wallets/:wallet/proof[same window parameters]
 *   GET /v0/leaderboard[?window=30d&epoch=B&sort=realized_pnl|volume_usd&limit=50&offset=0&include_flagged=false]
 *
 * Windows are ranges of epochs and default to 30d (spec §6.5–§6.6).
 */
import type { IncomingMessage, ServerResponse } from "node:http";

import type { WindowSpec } from "@merk-sh/mcp";

import { NotFound, SORTS, type Sort, type Store } from "./store.js";

export class HttpError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

const ADDRESS = /^0x[0-9a-fA-F]{40}$/;
const WINDOWS = ["7d", "30d", "all"] as const;
const MAX_LIMIT = 100;

function uint(v: string | null, name: string): number | undefined {
  if (v === null || v === "") return undefined;
  if (!/^\d+$/.test(v) || !Number.isSafeInteger(Number(v))) throw new HttpError(400, `${name} must be a non-negative integer`);
  return Number(v);
}

function bool(v: string | null, name: string): boolean {
  if (v === null || v === "" || v === "false" || v === "0") return false;
  if (v === "true" || v === "1") return true;
  throw new HttpError(400, `${name} must be true or false`);
}

function windowSpec(q: URLSearchParams): WindowSpec {
  const from = uint(q.get("from"), "from");
  const to = uint(q.get("to"), "to");
  if (from !== undefined || to !== undefined) {
    if (from === undefined) throw new HttpError(400, "from is required with to");
    if (q.get("window")) throw new HttpError(400, "use either window or from/to, not both");
    return { from_epoch: from, to_epoch: to };
  }
  const w = q.get("window") ?? "30d";
  if (!(WINDOWS as readonly string[]).includes(w)) throw new HttpError(400, `window must be one of ${WINDOWS.join(", ")}`);
  return { window: w as (typeof WINDOWS)[number], epoch: uint(q.get("epoch"), "epoch") };
}

function wallet(w: string): string {
  if (!ADDRESS.test(w)) throw new HttpError(400, "wallet must be a 0x-prefixed 20-byte hex address");
  return w.toLowerCase();
}

type Handler = (params: string[], q: URLSearchParams) => Promise<unknown>;

export function routes(store: Store): [RegExp, Handler][] {
  return [
    [
      /^\/health$/,
      async () => {
        const root = await store.latestRoot();
        return { ok: true, latest_epoch: root?.epoch ?? null };
      },
    ],
    [/^\/v0\/roots\/latest$/, async () => (await store.latestRoot()) ?? Promise.reject(new NotFound("no epochs committed yet"))],
    [
      /^\/v0\/roots\/(\d+)$/,
      async ([epoch]) => {
        const e = uint(epoch!, "epoch")!;
        return (await store.root(e)) ?? Promise.reject(new NotFound(`epoch ${e} not found`));
      },
    ],
    [/^\/v0\/wallets\/([^/]+)\/proof$/, async ([w], q) => store.windowProof(wallet(w!), windowSpec(q))],
    [/^\/v0\/wallets\/([^/]+)$/, async ([w], q) => store.wallet(wallet(w!), windowSpec(q))],
    [
      /^\/v0\/leaderboard$/,
      async (_, q) => {
        const sort = (q.get("sort") ?? "realized_pnl") as Sort;
        if (!SORTS.includes(sort)) throw new HttpError(400, `sort must be one of ${SORTS.join(", ")}`);
        const limit = uint(q.get("limit"), "limit") ?? 50;
        if (limit < 1 || limit > MAX_LIMIT) throw new HttpError(400, `limit must be between 1 and ${MAX_LIMIT}`);
        return store.leaderboard({
          window: windowSpec(q),
          sort,
          limit,
          offset: uint(q.get("offset"), "offset") ?? 0,
          includeFlagged: bool(q.get("include_flagged"), "include_flagged"),
        });
      },
    ],
  ];
}

function send(res: ServerResponse, status: number, body: unknown): void {
  res.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "access-control-allow-origin": "*",
    "cache-control": status === 200 ? "public, max-age=30" : "no-store",
  });
  res.end(JSON.stringify(body));
}

export function createHandler(store: Store) {
  const table = routes(store);
  return async (req: IncomingMessage, res: ServerResponse): Promise<void> => {
    try {
      if (req.method === "OPTIONS") {
        res.writeHead(204, {
          "access-control-allow-origin": "*",
          "access-control-allow-methods": "GET, OPTIONS",
          "access-control-allow-headers": "content-type",
        });
        return void res.end();
      }
      if (req.method !== "GET") throw new HttpError(405, "method not allowed");
      const url = new URL(req.url ?? "/", "http://localhost");
      for (const [pattern, handler] of table) {
        const m = pattern.exec(url.pathname);
        if (m) return send(res, 200, await handler(m.slice(1), url.searchParams));
      }
      throw new HttpError(404, "not found");
    } catch (e) {
      if (e instanceof HttpError) return send(res, e.status, { error: e.message });
      if (e instanceof NotFound) return send(res, 404, { error: e.message });
      if (e instanceof RangeError) return send(res, 400, { error: e.message });
      console.error(e);
      send(res, 500, { error: "internal error" });
    }
  };
}
