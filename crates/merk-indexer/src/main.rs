//! `merk-indexer`: Robinhood Chain ingestion for MERK.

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
    /// Probe the RPC endpoint for the methods MERK depends on.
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
        /// Defaults to the next epoch.
        #[arg(long)]
        epoch: Option<u64>,
        /// Defaults to the previous epoch's to_block + 1.
        #[arg(long)]
        from: Option<u64>,
        /// Defaults to the indexer cursor.
        #[arg(long)]
        to: Option<u64>,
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

    if !matches!(cli.cmd, Cmd::Migrate | Cmd::Score { .. }) {
        let chain_id = rpc.chain_id().await?;
        if chain_id != cli.chain_id {
            bail!("RPC chain id {chain_id} != expected {}", cli.chain_id);
        }
    }

    match cli.cmd {
        Cmd::CheckRpc => check_rpc(&rpc, cli.chunk).await,
        Cmd::Migrate => db::migrate(&db::connect(&cli.database_url).await?).await,
        Cmd::Peek { blocks } => peek(&rpc, blocks).await,
        Cmd::Score { epoch, from, to } => {
            let mut db = db::connect(&cli.database_url).await?;
            let to = match to {
                Some(t) => t,
                None => db::cursor(&db)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("nothing indexed yet"))?,
            };
            let out = score::run_epoch(&mut db, &score::ChainInputs::robinhood(), epoch, from, to)
                .await?;
            print_epoch(&out);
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
    let usd = |v: i128| format!("{:.2}", v as f64 / SCALE as f64);
    println!(
        "epoch {}  root 0x{}  wallets {}  price points {}  skipped events {}",
        out.epoch,
        hex::encode(out.root),
        out.records.len(),
        out.price_points,
        out.skipped_events
    );
    let clean = out
        .records
        .iter()
        .filter(|r| r.flags & (flags::PARTIAL | flags::INVENTORY_DEFICIT) == 0)
        .count();
    println!("unflagged records {clean}");
    let mut top: Vec<_> = out.records.iter().collect();
    top.sort_by_key(|r| std::cmp::Reverse(r.realized_pnl));
    println!(
        "{:<44} {:>12} {:>12} {:>12} {:>7} {:>6} {:>5}",
        "wallet", "realized $", "unreal. $", "volume $", "dd", "w/l", "flags"
    );
    for r in top.iter().take(10) {
        println!(
            "{:<44} {:>12} {:>12} {:>12} {:>7} {:>6} {:>5}",
            r.wallet.to_string(),
            usd(r.realized_pnl),
            usd(r.unrealized_pnl),
            usd(r.volume_usd as i128),
            r.max_drawdown_bps
                .map_or("-".into(), |b| format!("{:.1}%", b as f64 / 100.0)),
            format!("{}/{}", r.wins, r.losses),
            r.flags
        );
    }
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
