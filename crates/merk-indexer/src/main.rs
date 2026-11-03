//! `merk-indexer`: Robinhood Chain ingestion for Merk.

mod audit;
mod db;
mod decode;
mod ingest;
mod rpc;
mod score;

use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use serde_json::json;

use crate::rpc::Rpc;

#[derive(Parser)]
#[command(name = "merk-indexer", version, about)]
struct Cli {
    /// Archive-capable JSON-RPC endpoint.
    #[arg(
        long,
        env = "MERK_RPC_URL",
        default_value = "https://rpc.mainnet.chain.robinhood.com"
    )]
    rpc_url: String,

    /// Expected chain ID; startup fails on mismatch.
    #[arg(long, env = "MERK_CHAIN_ID", default_value_t = merk_core::ROBINHOOD_CHAIN_ID)]
    chain_id: u64,

    /// Postgres connection string.
    #[arg(long, env = "DATABASE_URL", default_value = "")]
    database_url: String,

    /// Max block span per eth_getLogs request.
    #[arg(long, env = "MERK_LOG_CHUNK", default_value_t = 500)]
    chunk: u64,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Probe the RPC endpoint for the methods Merk depends on.
    CheckRpc,
    /// Apply database migrations.
    Migrate,
    /// Decode the most recent blocks and print a summary (no database).
    Peek {
        #[arg(long, default_value_t = 100)]
        blocks: u64,
    },
    /// Index a fixed block range.
    Backfill {
        #[arg(long, default_value_t = 0)]
        from: u64,
        /// Defaults to head − confirmations.
        #[arg(long)]
        to: Option<u64>,
        #[arg(long, env = "MERK_CONFIRMATIONS", default_value_t = 12)]
        confirmations: u64,
    },
    /// Score an epoch from indexed data and store its records and root.
    Score {
        /// Score every completed epoch, not just the next one.
        #[arg(long)]
        all: bool,
        /// Epoch length. The spec fixes 3600; other values are for testing.
        #[arg(long, env = "MERK_EPOCH_SECONDS", default_value_t = score::EPOCH_SECONDS)]
        epoch_seconds: u64,
        /// Start of epoch 0 (unix seconds). Defaults to the first full period
        /// after the earliest indexed block.
        #[arg(long)]
        genesis_ts: Option<u64>,
        /// Score even if history is not indexed from the chain's first block.
        /// Records of wallets with earlier activity will be incomplete.
        #[arg(long)]
        allow_partial_history: bool,
    },
    /// Re-derive every committed summary from committed inputs alone, using
    /// the stage 1 statement (merk-program). Defaults to all epochs.
    Audit {
        #[arg(long)]
        epoch: Option<u64>,
        /// Write the transition inputs (prover input) for this wallet as JSON.
        #[arg(long)]
        dump_wallet: Option<String>,
    },
    /// Resume from the cursor and follow the head.
    Tail {
        #[arg(long, env = "MERK_CONFIRMATIONS", default_value_t = 12)]
        confirmations: u64,
        #[arg(long, default_value_t = 2)]
        poll_secs: u64,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let cli = Cli::parse();
    let rpc = Rpc::new(&cli.rpc_url)?;

    if !matches!(
        cli.cmd,
        Cmd::Migrate | Cmd::Score { .. } | Cmd::Audit { .. }
    ) {
        let chain_id = rpc.chain_id().await?;
        if chain_id != cli.chain_id {
            bail!("RPC chain id {chain_id} != expected {}", cli.chain_id);
        }
    }

    match cli.cmd {
        Cmd::CheckRpc => check_rpc(&rpc, cli.chunk).await,
        Cmd::Migrate => db::migrate(&mut db::connect(&cli.database_url).await?).await,
        Cmd::Peek { blocks } => peek(&rpc, blocks).await,
        Cmd::Audit { epoch, dump_wallet } => {
            let db = db::connect(&cli.database_url).await?;
            let epochs: Vec<u64> = match epoch {
                Some(e) => vec![e],
                None => db
                    .query("SELECT epoch FROM roots ORDER BY epoch", &[])
                    .await?
                    .iter()
                    .map(|r| r.get::<_, i64>(0) as u64)
                    .collect(),
            };
            let mut failed = 0;
            for e in epochs {
                if let Some(w) = &dump_wallet {
                    let w = w.to_lowercase();
                    let inputs = audit::transition_inputs(&db, e).await?;
                    if let Some(i) = inputs.iter().find(|i| i.wallet.to_string() == w) {
                        println!("{}", serde_json::to_string(i)?);
                    }
                    continue;
                }
                let (n, failures) = audit::audit_epoch(&db, e).await?;
                println!(
                    "epoch {e:>3}: {n} summaries re-derived, {} failed",
                    failures.len()
                );
                for (w, err) in failures.iter().take(5) {
                    println!("  {w}: {err}");
                }
                failed += failures.len();
            }
            if failed > 0 {
                bail!("{failed} summaries could not be re-derived from committed inputs");
            }
            Ok(())
        }
        Cmd::Score {
            all,
            epoch_seconds,
            genesis_ts,
            allow_partial_history,
        } => {
            let mut db = db::connect(&cli.database_url).await?;
            let inputs = score::ChainInputs::robinhood();
            loop {
                match score::run_epoch(
                    &mut db,
                    &inputs,
                    epoch_seconds,
                    genesis_ts,
                    allow_partial_history,
                )
                .await
                {
                    Ok(out) => print_epoch(&out),
                    Err(e) if all && e.to_string().contains("not fully indexed") => break,
                    Err(e) => return Err(e),
                }
                if !all {
                    break;
                }
            }
            Ok(())
        }
        Cmd::Backfill {
            from,
            to,
            confirmations,
        } => {
            let to = match to {
                Some(t) => t,
                None => rpc.block_number().await?.saturating_sub(confirmations),
            };
            let mut db = db::connect(&cli.database_url).await?;
            ingest::Ingest::new(&rpc, &mut db, cli.chunk)
                .await?
                .range(from, to)
                .await
        }
        Cmd::Tail {
            confirmations,
            poll_secs,
        } => {
            let mut db = db::connect(&cli.database_url).await?;
            ingest::Ingest::new(&rpc, &mut db, cli.chunk)
                .await?
                .tail(confirmations, Duration::from_secs(poll_secs))
                .await
        }
    }
}

fn print_epoch(out: &score::EpochOutput) {
    use merk_core::{flags, SCALE};
    let clean = out
        .summaries
        .iter()
        .filter(|s| s.flags & (flags::PARTIAL | flags::INVENTORY_DEFICIT) == 0)
        .count();
    let realized: i128 = out.summaries.iter().map(|s| s.cum_realized_pnl).sum();
    println!(
        "epoch {:>3}  t0 {}  blocks {}..={}  root 0x{}…  summaries {:>5} ({} unflagged, {} new)  prices {}  skipped {}  Σ cum realized ${:.0}",
        out.epoch,
        out.start_ts,
        out.from_block,
        out.to_block,
        &hex::encode(out.root)[..12],
        out.summaries.len(),
        clean,
        out.new_wallets,
        out.price_points,
        out.skipped_events,
        realized as f64 / SCALE as f64,
    );
}

async fn peek(rpc: &Rpc, blocks: u64) -> Result<()> {
    let head = rpc.block_number().await?;
    let from = head.saturating_sub(blocks.saturating_sub(1));
    let logs = rpc.get_logs(from, head, &decode::TOPICS).await?;
    let d = decode::decode_logs(&logs)?;
    let wallets: std::collections::BTreeSet<_> = d.fills.iter().map(|f| f.wallet).collect();
    println!("blocks {from}..={head}: {} logs", logs.len());
    println!(
        "fills {}  transfers {}  trading wallets {}",
        d.fills.len(),
        d.transfers.len(),
        wallets.len()
    );
    for f in d.fills.iter().take(5) {
        println!(
            "  {} tx {} venue v{}: sold {} of {} for {} of {}",
            f.wallet,
            f.tx_hash,
            f.venue,
            f.sold_amount,
            f.sold_token,
            f.bought_amount,
            f.bought_token
        );
    }
    Ok(())
}

/// Report which methods the endpoint supports and how wide `eth_getLogs`
/// ranges can be.
async fn check_rpc(rpc: &Rpc, chunk: u64) -> Result<()> {
    let head = rpc.block_number().await?;
    println!("chain id      ok   {}", rpc.chain_id().await?);
    println!("head          ok   {head}");

    let probe = |name: &'static str, ok: bool, detail: String| {
        println!("{name:<13} {:<4} {detail}", if ok { "ok" } else { "FAIL" });
    };

    match rpc.block_header(1).await {
        Ok(_) => probe("archive", true, "block 1 header readable".into()),
        Err(e) => probe("archive", false, e.to_string()),
    }

    for span in [10, 100, chunk] {
        let from = head.saturating_sub(span);
        let t = Instant::now();
        match rpc.get_logs(from, head, &decode::TOPICS).await {
            Ok(l) => probe(
                "eth_getLogs",
                true,
                format!("{span} blocks → {} logs in {:?}", l.len(), t.elapsed()),
            ),
            Err(e) => probe("eth_getLogs", false, format!("{span} blocks: {e}")),
        }
    }

    let tag = format!("0x{head:x}");
    for (name, method, params) in [
        ("receipts", "eth_getBlockReceipts", json!([tag])),
        (
            "trace",
            "debug_traceBlockByNumber",
            json!([tag, {"tracer": "callTracer"}]),
        ),
    ] {
        match rpc.call(method, params).await {
            Ok(_) => probe(name, true, method.into()),
            Err(e) => probe(name, false, format!("{method}: {e} (optional)")),
        }
    }
    Ok(())
}
