//! Minimal, provider-agnostic Ethereum JSON-RPC client.
//!
//! Only standard `eth_*` methods are required. Trace/debug methods are never
//! used for canonical data.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

/// JSON-RPC client.
pub struct Rpc {
    url: String,
    http: reqwest::Client,
    next_id: AtomicU64,
}

/// A log as returned by `eth_getLogs`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Log {
    pub address: String,
    pub topics: Vec<String>,
    pub data: String,
    pub block_number: String,
    pub transaction_hash: String,
    pub transaction_index: String,
    pub log_index: String,
    #[serde(default)]
    pub removed: bool,
}

/// The subset of a block header we use.
#[derive(Clone, Debug, Deserialize)]
pub struct BlockHeader {
    pub number: String,
    pub hash: String,
    pub timestamp: String,
}

/// Parse a `0x`-prefixed hex quantity.
pub fn quantity(s: &str) -> Result<u64> {
    u64::from_str_radix(s.trim_start_matches("0x"), 16).with_context(|| format!("bad quantity {s}"))
}

impl Rpc {
    pub fn new(url: impl Into<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Rpc {
            url: url.into(),
            http,
            next_id: AtomicU64::new(1),
        })
    }

    /// Raw call. Retries transient transport errors with backoff.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let mut delay = Duration::from_millis(250);
        for attempt in 0..5 {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            match self.http.post(&self.url).json(&body).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.as_u16() == 429 || status.is_server_error() {
                        tracing::warn!(%method, %status, attempt, "rpc transient error");
                    } else {
                        let v: Value = resp.json().await?;
                        if let Some(err) = v.get("error") {
                            bail!("{method}: {err}");
                        }
                        return v
                            .get("result")
                            .cloned()
                            .ok_or_else(|| anyhow!("{method}: no result"));
                    }
                }
                Err(e) => tracing::warn!(%method, error = %e, attempt, "rpc transport error"),
            }
            tokio::time::sleep(delay).await;
            delay *= 2;
        }
        bail!("{method}: retries exhausted")
    }

    pub async fn chain_id(&self) -> Result<u64> {
        quantity(
            self.call("eth_chainId", json!([]))
                .await?
                .as_str()
                .unwrap_or_default(),
        )
    }

    pub async fn block_number(&self) -> Result<u64> {
        quantity(
            self.call("eth_blockNumber", json!([]))
                .await?
                .as_str()
                .unwrap_or_default(),
        )
    }

    pub async fn block_header(&self, number: u64) -> Result<BlockHeader> {
        let v = self
            .call(
                "eth_getBlockByNumber",
                json!([format!("0x{number:x}"), false]),
            )
            .await?;
        serde_json::from_value(v).context("decode block header")
    }

    /// `eth_getLogs` over `[from, to]` matching any of `topic0s`.
    pub async fn get_logs(&self, from: u64, to: u64, topic0s: &[&str]) -> Result<Vec<Log>> {
        let v = self
            .call(
                "eth_getLogs",
                json!([{
                    "fromBlock": format!("0x{from:x}"),
                    "toBlock": format!("0x{to:x}"),
                    "topics": [topic0s],
                }]),
            )
            .await?;
        serde_json::from_value(v).context("decode logs")
    }

    /// `eth_call` against the latest block.
    pub async fn eth_call(&self, to: &str, data: &str) -> Result<String> {
        let v = self
            .call("eth_call", json!([{ "to": to, "data": data }, "latest"]))
            .await?;
        Ok(v.as_str().unwrap_or_default().to_string())
    }

    /// ERC-20 `decimals()`, if the call succeeds and returns a sane value.
    pub async fn decimals(&self, token: &str) -> Option<u8> {
        let out = self.eth_call(token, "0x313ce567").await.ok()?;
        let hex = out.trim_start_matches("0x");
        if hex.len() < 64 {
            return None;
        }
        let d = u64::from_str_radix(&hex[48..64], 16).ok()?;
        (d <= 77).then_some(d as u8)
    }
}
