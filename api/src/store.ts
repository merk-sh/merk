/**
 * Read-only queries over the indexer's Postgres database.
 *
 * Records, leaves and proofs are served exactly as merk-core stored them at
 * scoring time; this service never recomputes a tree.
 */
import pg from "pg";
import type { RecordWithProof, RecordSource, WalletRecord } from "@merk-sh/mcp";

export interface Root {
  epoch: number;
  root: string;
  from_block: number;
  to_block: number;
  spec_version: number;
  leaf_count: number;
  commit_tx: string | null;
}

export const SORTS = ["realized_pnl", "volume_usd"] as const;
export type Sort = (typeof SORTS)[number];

export interface LeaderboardQuery {
  epoch?: number;
  sort: Sort;
  limit: number;
  offset: number;
  /** Include records flagged PARTIAL or INVENTORY_DEFICIT. */
  includeFlagged: boolean;
}

export interface Leaderboard {
  epoch: number;
  root: string;
  sort: Sort;
  offset: number;
  rows: { rank: number; record: WalletRecord }[];
}

/** Flags that exclude a record from default leaderboards (PARTIAL | INVENTORY_DEFICIT). */
const UNTRUSTED_FLAGS = 0b11;

const hex = (b: Buffer | null) => (b === null ? null : "0x" + b.toString("hex"));

function splitProof(b: Buffer): string[] {
  const out: string[] = [];
  for (let i = 0; i < b.length; i += 32) out.push("0x" + b.subarray(i, i + 32).toString("hex"));
  return out;
}

function toRoot(r: Record<string, unknown>): Root {
  return {
    epoch: Number(r.epoch),
    root: hex(r.root as Buffer)!,
    from_block: Number(r.from_block),
    to_block: Number(r.to_block),
    spec_version: Number(r.spec_version),
    leaf_count: Number(r.leaf_count),
    commit_tx: hex(r.commit_tx as Buffer | null),
  };
}

export class Store implements RecordSource {
  constructor(private readonly pool: pg.Pool) {}

  static connect(url: string): Store {
    return new Store(new pg.Pool({ connectionString: url, max: 10 }));
  }

  close(): Promise<void> {
    return this.pool.end();
  }

  async latestRoot(): Promise<Root | null> {
    const { rows } = await this.pool.query("SELECT * FROM roots ORDER BY epoch DESC LIMIT 1");
    return rows[0] ? toRoot(rows[0]) : null;
  }

  async root(epoch: number): Promise<Root | null> {
    const { rows } = await this.pool.query("SELECT * FROM roots WHERE epoch = $1", [epoch]);
    return rows[0] ? toRoot(rows[0]) : null;
  }

  /** The wallet's record in `epoch`, or in the latest epoch that has one. */
  async findRecord(wallet: string, epoch?: number): Promise<RecordWithProof | null> {
    const addr = Buffer.from(wallet.slice(2), "hex");
    const { rows } = await this.pool.query(
      `SELECT wr.epoch, r.root, wr.record, wr.leaf, wr.proof
       FROM wallet_records wr JOIN roots r USING (epoch)
       WHERE wr.wallet = $1 AND ($2::bigint IS NULL OR wr.epoch = $2)
       ORDER BY wr.epoch DESC LIMIT 1`,
      [addr, epoch ?? null],
    );
    const r = rows[0];
    if (!r) return null;
    return {
      epoch: Number(r.epoch),
      root: hex(r.root)!,
      record: r.record as WalletRecord,
      leaf: hex(r.leaf)!,
      proof: splitProof(r.proof),
    };
  }

  /** RecordSource for the MCP tools: throws when absent. */
  async record(wallet: string, epoch?: number): Promise<RecordWithProof> {
    const r = await this.findRecord(wallet.toLowerCase(), epoch);
    if (!r) throw new Error(`no record for ${wallet}${epoch === undefined ? "" : ` in epoch ${epoch}`}`);
    return r;
  }

  async leaderboard(q: LeaderboardQuery): Promise<Leaderboard | null> {
    const root = q.epoch === undefined ? await this.latestRoot() : await this.root(q.epoch);
    if (!root) return null;
    // `q.sort` is validated against SORTS before it reaches SQL.
    const { rows } = await this.pool.query(
      `SELECT record FROM wallet_records
       WHERE epoch = $1 AND ($2::boolean OR flags & $3 = 0)
       ORDER BY ${q.sort} DESC, wallet ASC
       LIMIT $4 OFFSET $5`,
      [root.epoch, q.includeFlagged, UNTRUSTED_FLAGS, q.limit, q.offset],
    );
    return {
      epoch: root.epoch,
      root: root.root,
      sort: q.sort,
      offset: q.offset,
      rows: rows.map((r, i) => ({ rank: q.offset + i + 1, record: r.record as WalletRecord })),
    };
  }
}
