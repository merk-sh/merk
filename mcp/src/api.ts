/**
 * Client for the Merk REST API.
 *
 *   GET /v0/records/:wallet[?epoch=N]  → RecordWithProof
 *   GET /v0/roots/latest               → { epoch, root, from_block, to_block, spec_version }
 */
import { z } from "zod";

import { Address, Hash, WalletRecord } from "./record.js";

export const RecordWithProof = z.object({
  epoch: z.number().int().nonnegative(),
  root: Hash,
  record: WalletRecord,
  leaf: Hash,
  proof: z.array(Hash),
});
export type RecordWithProof = z.infer<typeof RecordWithProof>;

export class MerkApi {
  constructor(private readonly baseUrl: string) {}

  private async get<T>(path: string, schema: z.ZodType<T>): Promise<T> {
    const res = await fetch(new URL(path, this.baseUrl), { headers: { accept: "application/json" } });
    if (!res.ok) throw new Error(`Merk API ${res.status} for ${path}`);
    return schema.parse(await res.json());
  }

  record(wallet: string, epoch?: number): Promise<RecordWithProof> {
    Address.parse(wallet);
    const q = epoch === undefined ? "" : `?epoch=${epoch}`;
    return this.get(`/v0/records/${wallet.toLowerCase()}${q}`, RecordWithProof);
  }
}
