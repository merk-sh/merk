//! Backfill and tail loops.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Duration;

use anyhow::{Context, Result};
use futures::StreamExt;
use merk_core::Address;
use tokio_postgres::Client;

use crate::{
    db, decode,
    rpc::{quantity, Rpc},
};

/// Provider errors meaning "ask for a smaller range".
fn is_too_large(e: &anyhow::Error) -> bool {
    let s = format!("{e:#}").to_lowercase();
    [
        "exceeds limit",
        "are allowed",
        "too many",
        "range",
        "response size",
    ]
    .iter()
    .any(|m| s.contains(m))
}

pub struct Ingest<'a> {
    pub rpc: &'a Rpc,
    pub db: &'a mut Client,
    pub chunk: u64,
    tokens: HashSet<Address>,
}

impl<'a> Ingest<'a> {
    pub async fn new(rpc: &'a Rpc, db: &'a mut Client, chunk: u64) -> Result<Self> {
        let tokens = db::known_tokens(db).await?;
        Ok(Ingest {
            rpc,
            db,
            chunk: chunk.max(1),
            tokens,
        })
    }

    /// Index `[from, to]` in chunks. Each chunk commits atomically with the
    /// cursor, so a crash resumes cleanly.
    ///
    /// The span adapts: it halves when the provider rejects a query as too
    /// large (result-count or block-span caps) and doubles back up to `chunk`
    /// after successes.
    pub async fn range(&mut self, from: u64, to: u64) -> Result<()> {
        let mut start = from;
        let mut span = self.chunk;
        while start <= to {
            let end = (start + span - 1).min(to);
            match self.chunk_once(start, end).await {
                Ok(()) => {
                    start = end + 1;
                    span = (span * 2).min(self.chunk);
                }
                Err(e) if span > 1 && is_too_large(&e) => {
                    span = (span / 2).max(1);
                    tracing::debug!(span, "query too large; shrinking span");
                }
                Err(e) => return Err(e).with_context(|| format!("blocks {start}..={end}")),
            }
        }
        Ok(())
    }

    async fn chunk_once(&mut self, from: u64, to: u64) -> Result<()> {
        let logs = self.rpc.get_logs(from, to, &decode::TOPICS).await?;
        let decoded = decode::decode_logs(&logs)?;

        // Block number → (hash, timestamp). Taken from the logs when the
        // provider includes them; otherwise fetched from block headers.
        // Some providers return `blockTimestamp: 0x0` for non-head blocks, so
        // zero is treated as missing.
        let mut blocks: BTreeMap<u64, Option<(String, u64)>> = BTreeMap::new();
        for l in &logs {
            let meta = match (&l.block_hash, &l.block_timestamp) {
                (Some(h), Some(t)) => Some((h.clone(), quantity(t)?)).filter(|m| m.1 > 0),
                _ => None,
            };
            let entry = blocks.entry(quantity(&l.block_number)?).or_insert(None);
            if entry.is_none() {
                *entry = meta;
            }
        }
        // Blocks already stored (e.g. when re-indexing) need no header call.
        for (number, hash, ts) in db::blocks_in(self.db, from, to).await? {
            blocks
                .entry(number)
                .and_modify(|m| *m = Some((hash.clone(), ts)));
        }
        let rpc = self.rpc;
        let headers: Vec<(u64, String, u64)> = futures::stream::iter(blocks)
            .map(|(number, meta)| async move {
                match meta {
                    Some((hash, ts)) => Ok((number, hash, ts)),
                    None => {
                        let h = rpc.block_header(number).await?;
                        Ok::<_, anyhow::Error>((number, h.hash, quantity(&h.timestamp)?))
                    }
                }
            })
            .buffer_unordered(16)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<_>>()?;

        let mut new_tokens = BTreeSet::new();
        for f in &decoded.fills {
            new_tokens.insert(f.sold_token);
            new_tokens.insert(f.bought_token);
        }
        for t in &decoded.transfers {
            new_tokens.insert(t.token);
        }
        for p in &decoded.pool_swaps {
            new_tokens.insert(p.sold_token);
            new_tokens.insert(p.bought_token);
        }
        new_tokens.retain(|t| !self.tokens.contains(t));
        let found: Vec<(Address, Option<u8>)> = futures::stream::iter(new_tokens)
            .map(|t| async move { (t, rpc.decimals(&t.to_string()).await) })
            .buffer_unordered(16)
            .collect()
            .await;
        for (token, decimals) in found {
            db::insert_token(self.db, &token, decimals).await?;
            self.tokens.insert(token);
        }

        let tx = self.db.transaction().await?;
        for (number, hash, ts) in &headers {
            let hash = hex::decode(hash.trim_start_matches("0x")).unwrap_or_default();
            anyhow::ensure!(*ts > 0, "block {number} has no timestamp");
            db::insert_block(&tx, *number, &hash, *ts).await?;
        }
        db::insert_decoded(&tx, &decoded).await?;
        db::set_cursor(&tx, to).await?;
        db::add_indexed_range(&tx, from, to).await?;
        tx.commit().await?;

        tracing::info!(
            from,
            to,
            logs = logs.len(),
            fills = decoded.fills.len(),
            transfers = decoded.transfers.len(),
            "indexed"
        );
        Ok(())
    }

    /// Follow the head, staying `confirmations` blocks behind it.
    pub async fn tail(&mut self, confirmations: u64, poll: Duration) -> Result<()> {
        loop {
            let head = self.rpc.block_number().await?;
            let safe = head.saturating_sub(confirmations);
            let next = db::cursor(self.db).await?.map_or(0, |c| c + 1);
            if next <= safe {
                self.range(next, safe).await?;
            } else {
                tokio::time::sleep(poll).await;
            }
        }
    }
}
