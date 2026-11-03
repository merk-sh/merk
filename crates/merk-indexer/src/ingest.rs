//! Backfill and tail loops.

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use anyhow::{Context, Result};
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

        let mut blocks = BTreeSet::new();
        for l in &logs {
            blocks.insert(quantity(&l.block_number)?);
        }
        let mut headers = Vec::with_capacity(blocks.len());
        for b in &blocks {
            headers.push(self.rpc.block_header(*b).await?);
        }

        let mut new_tokens = BTreeSet::new();
        for f in &decoded.fills {
            new_tokens.insert(f.sold_token);
            new_tokens.insert(f.bought_token);
        }
        for t in &decoded.transfers {
            new_tokens.insert(t.token);
        }
        new_tokens.retain(|t| !self.tokens.contains(t));
        for token in new_tokens {
            let decimals = self.rpc.decimals(&token.to_string()).await;
            db::insert_token(self.db, &token, decimals).await?;
            self.tokens.insert(token);
        }

        let tx = self.db.transaction().await?;
        for h in &headers {
            let hash = hex::decode(h.hash.trim_start_matches("0x")).unwrap_or_default();
            db::insert_block(&tx, quantity(&h.number)?, &hash, quantity(&h.timestamp)?).await?;
        }
        db::insert_decoded(&tx, &decoded).await?;
        db::set_cursor(&tx, to).await?;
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
