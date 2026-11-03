/**
 * Client for the Merk REST API.
 *
 *   GET /v0/wallets/:wallet/proof?window=30d[&epoch=B]   → WindowProof
 *   GET /v0/wallets/:wallet/proof?from=A&to=B            → WindowProof
 *   GET /v0/roots/latest                                 → latest epoch root
 */
import { z } from "zod";

import { WindowProof } from "./claims.js";
import { Address } from "./record.js";

export const WindowName = z.enum(["7d", "30d", "all"]);
export type WindowName = z.infer<typeof WindowName>;

/** A named window ending at `epoch` (default latest), or explicit epochs. */
export const WindowSpec = z.object({
  window: WindowName.optional(),
  epoch: z.number().int().nonnegative().optional(),
  from_epoch: z.number().int().nonnegative().optional(),
  to_epoch: z.number().int().nonnegative().optional(),
});
export type WindowSpec = z.infer<typeof WindowSpec>;

export function windowQuery(w: WindowSpec): string {
  const q = new URLSearchParams();
  if (w.from_epoch !== undefined || w.to_epoch !== undefined) {
    if (w.from_epoch !== undefined) q.set("from", String(w.from_epoch));
    if (w.to_epoch !== undefined) q.set("to", String(w.to_epoch));
  } else {
    q.set("window", w.window ?? "30d");
    if (w.epoch !== undefined) q.set("epoch", String(w.epoch));
  }
  return q.toString();
}

export class MerkApi {
  constructor(private readonly baseUrl: string) {}

  private async get<T>(path: string, schema: z.ZodType<T>): Promise<T> {
    const res = await fetch(new URL(path, this.baseUrl), { headers: { accept: "application/json" } });
    if (!res.ok) throw new Error(`Merk API ${res.status} for ${path}`);
    return schema.parse(await res.json());
  }

  windowProof(wallet: string, w: WindowSpec): Promise<WindowProof> {
    Address.parse(wallet);
    return this.get(`/v0/wallets/${wallet.toLowerCase()}/proof?${windowQuery(w)}`, WindowProof);
  }
}
