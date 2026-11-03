/**
 * Read-only queries over the indexer's Postgres database.
 *
 * Summaries, leaves and Merkle paths are served exactly as merk-core stored
 * them at scoring time; this service never recomputes a tree. Window metrics
 * are folded from summaries with the same code verifiers use.
 */
import pg from "pg";
import {
  foldWindow,
  type EpochSummary,
  type ProvenSummary,
  type RecordSource,
  type WindowProof,
  type WindowSpec,
  type WindowStats,
} from "@merk-sh/mcp";

export interface Root {
  epoch: number;
  root: string;
  from_block: number;
  to_block: number;
  start_ts: number;
  end_ts: number;
  epoch_seconds: number;
  spec_version: number;
  leaf_count: number;
  commit_tx: string | null;
}

export const SORTS = ["realized_pnl", "volume_usd"] as const;
export type Sort = (typeof SORTS)[number];

export const WINDOW_SECONDS = { "7d": 7 * 86_400, "30d": 30 * 86_400 } as const;

/** Flags that exclude a record from default leaderboards (PARTIAL | INVENTORY_DEFICIT). */
const UNTRUSTED_FLAGS = 0b11;

export class NotFound extends Error {}

export interface AllTime {
  realized_pnl: string;
  volume_usd: string;
  max_drawdown_usd: string;
  first_block: number;
  age_blocks: number;
}

export interface WalletView {
  wallet: string;
  from_epoch: number;
  to_epoch: number;
  window: WindowStats | null;
  all_time: AllTime | null;
}

export interface LeaderboardQuery {
  window: WindowSpec;
  sort: Sort;
  limit: number;
  offset: number;
  includeFlagged: boolean;
}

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
    start_ts: Number(r.start_ts),
    end_ts: Number(r.end_ts),
    epoch_seconds: Number(r.epoch_seconds),
    spec_version: Number(r.spec_version),
    leaf_count: Number(r.leaf_count),
    commit_tx: hex(r.commit_tx as Buffer | null),
  };
}

function toProven(r: Record<string, unknown>): ProvenSummary {
  return {
    summary: r.summary as EpochSummary,
    leaf: hex(r.leaf as Buffer)!,
    proof: splitProof(r.proof as Buffer),
    root: hex(r.root as Buffer)!,
    to_block: Number(r.to_block),
  };
}

function allTime(last: ProvenSummary | undefined): AllTime | null {
  if (!last) return null;
  const s = last.summary;
  return {
    realized_pnl: s.cum_realized_pnl,
    volume_usd: s.cum_volume_usd,
    max_drawdown_usd: s.all_max_drawdown,
    first_block: s.first_block,
    age_blocks: Math.max(0, last.to_block - s.first_block),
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

  /** Resolve a window spec to epochs `[from, to]` (spec §6.5). */
  async resolve(w: WindowSpec): Promise<{ from: number; to: number }> {
    const end = w.to_epoch ?? w.epoch;
    const root = end === undefined ? await this.latestRoot() : await this.root(end);
    if (!root) throw new NotFound(end === undefined ? "no epochs committed yet" : `epoch ${end} not found`);
    const to = root.epoch;
    if (w.from_epoch !== undefined) {
      if (w.from_epoch > to) throw new RangeError("from_epoch is after to_epoch");
      return { from: w.from_epoch, to };
    }
    const name = w.window ?? "30d";
    if (name === "all") return { from: 0, to };
    const epochs = Math.ceil(WINDOW_SECONDS[name] / root.epoch_seconds);
    return { from: Math.max(0, to - epochs + 1), to };
  }

  async windowProof(wallet: string, w: WindowSpec): Promise<WindowProof> {
    const addr = Buffer.from(wallet.toLowerCase().slice(2), "hex");
    const { from, to } = await this.resolve(w);
    const select = `SELECT s.summary, s.leaf, s.proof, r.root, r.to_block
                    FROM epoch_summaries s JOIN roots r USING (epoch)
                    WHERE s.wallet = $1`;
    const [prior, window] = await Promise.all([
      this.pool.query(`${select} AND s.epoch < $2 ORDER BY s.epoch DESC LIMIT 1`, [addr, from]),
      this.pool.query(`${select} AND s.epoch BETWEEN $2 AND $3 ORDER BY s.epoch`, [addr, from, to]),
    ]);
    if (!prior.rows[0] && window.rows.length === 0) throw new NotFound(`no record for ${wallet}`);
    return {
      wallet: wallet.toLowerCase(),
      from_epoch: from,
      to_epoch: to,
      prior: prior.rows[0] ? toProven(prior.rows[0]) : null,
      summaries: window.rows.map(toProven),
    };
  }

  async wallet(wallet: string, w: WindowSpec): Promise<WalletView> {
    const p = await this.windowProof(wallet, w);
    return {
      wallet: p.wallet,
      from_epoch: p.from_epoch,
      to_epoch: p.to_epoch,
      window: foldWindow(p.from_epoch, p.to_epoch, p.prior?.summary ?? null, p.summaries.map((i) => i.summary)),
      all_time: allTime(p.summaries.at(-1) ?? p.prior ?? undefined),
    };
  }

  async leaderboard(q: LeaderboardQuery) {
    const { from, to } = await this.resolve(q.window);
    // Rank with SQL on the additive metric, then fold the page's rows.
    // `q.sort` is validated against SORTS before it reaches SQL.
    const col = q.sort === "realized_pnl" ? "cum_realized_pnl" : "cum_volume_usd";
    const { rows } = await this.pool.query(
      `WITH last AS (
         SELECT DISTINCT ON (wallet) wallet, ${col} AS v, flags
         FROM epoch_summaries WHERE epoch BETWEEN $1 AND $2
         ORDER BY wallet, epoch DESC),
       prior AS (
         SELECT DISTINCT ON (s.wallet) s.wallet, s.${col} AS v
         FROM epoch_summaries s JOIN last USING (wallet)
         WHERE s.epoch < $1 ORDER BY s.wallet, s.epoch DESC)
       SELECT '0x' || encode(last.wallet, 'hex') AS wallet, last.v - COALESCE(prior.v, 0) AS score
       FROM last LEFT JOIN prior USING (wallet)
       WHERE ($3::boolean OR last.flags & $4 = 0)
       ORDER BY score DESC, last.wallet ASC
       LIMIT $5 OFFSET $6`,
      [from, to, q.includeFlagged, UNTRUSTED_FLAGS, q.limit, q.offset],
    );
    const views = await Promise.all(
      rows.map((r) => this.wallet(r.wallet as string, { from_epoch: from, to_epoch: to })),
    );
    return {
      from_epoch: from,
      to_epoch: to,
      sort: q.sort,
      offset: q.offset,
      rows: views.map((v, i) => ({ rank: q.offset + i + 1, wallet: v.wallet, window: v.window, all_time: v.all_time })),
    };
  }
}
