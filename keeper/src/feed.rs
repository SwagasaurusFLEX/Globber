//! Live updates over one WebSocket: the program's accounts, its logs, and slots. The client sends keep-alives,
//! and the constant slot updates mean a dead connection always shows up as silence. When a connection (a
//! "generation") ends, the keeper starts a new one and does a full resync, so nothing in between is lost.

use globber_keeper::PROGRAM_ID;
use solana_account_decoder_client_types::UiAccountEncoding;
use solana_commitment_config::CommitmentConfig;
use solana_pubkey::Pubkey;
use solana_pubsub_client::nonblocking::pubsub_client::{PubsubClient, PubsubClientError};
use solana_rpc_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::{
    RpcAccountInfoConfig, RpcProgramAccountsConfig, RpcTransactionLogsConfig, RpcTransactionLogsFilter,
};
use std::future::poll_fn;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::task::Poll;
use std::thread;
use std::time::Duration;

pub enum Msg {
    Up(u64),
    Down(u64, String),
    Slot(u64, u64),
    Account(Pubkey, Vec<u8>, u64),
    /// Logs of a successful transaction.
    Logs(Vec<String>, u64),
}

/// WebSocket URL for an RPC URL: same host, and the next port if there is an explicit one (Solana's convention).
pub fn ws_url(rpc: &str) -> String {
    let url = rpc.replacen("http", "ws", 1);
    let Some((scheme, rest)) = url.split_once("://") else { return url };
    let (host, path) = rest.find(['/', '?']).map_or((rest, ""), |i| rest.split_at(i));
    match host.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?))) {
        Some((h, p)) => format!("{scheme}://{h}:{}{path}", p.saturating_add(1)),
        None => url,
    }
}

/// Subscribe in the background after `wait`. Sends `Up(gen)` once all three are live, `Down(gen, why)` when the
/// connection ends. `current` holds the generation in use; an older one finishes by itself.
pub fn start(url: String, gen: u64, current: Arc<AtomicU64>, tx: Sender<Msg>, wait: Duration) {
    thread::spawn(move || {
        thread::sleep(wait);
        // The WebSocket client is async. This RPC client makes no calls; it only lends its runtime, which saves
        // depending on tokio directly.
        let host = RpcClient::new(url.clone());
        let why = match host.runtime().block_on(listen(&url, gen, &current, &tx)) {
            Ok(()) => "connection closed".to_string(),
            Err(e) => e.to_string(),
        };
        let _ = tx.send(Msg::Down(gen, why));
    });
}

async fn listen(url: &str, gen: u64, current: &AtomicU64, tx: &Sender<Msg>) -> Result<(), PubsubClientError> {
    let confirmed = Some(CommitmentConfig::confirmed());
    let client = PubsubClient::new(url).await?;
    let config = RpcProgramAccountsConfig {
        account_config: RpcAccountInfoConfig {
            encoding: Some(UiAccountEncoding::Base64),
            commitment: confirmed,
            ..Default::default()
        },
        ..Default::default()
    };
    let (mut accounts, _a) = client.program_subscribe(&PROGRAM_ID, Some(config)).await?;
    let filter = RpcTransactionLogsFilter::Mentions(vec![PROGRAM_ID.to_string()]);
    let (mut logs, _l) = client.logs_subscribe(filter, RpcTransactionLogsConfig { commitment: confirmed }).await?;
    let (mut slots, _s) = client.slot_subscribe().await?;
    let _ = tx.send(Msg::Up(gen));

    while current.load(Ordering::Relaxed) == gen {
        // Whichever has something next; slots last, so a new slot is seen after the changes that came with it.
        let msg = poll_fn(|cx| {
            if let Poll::Ready(m) = accounts.as_mut().poll_next(cx) {
                return Poll::Ready(m.map(|m| {
                    Some(Msg::Account(m.value.pubkey.parse().ok()?, m.value.account.data.decode()?, m.context.slot))
                }));
            }
            if let Poll::Ready(m) = logs.as_mut().poll_next(cx) {
                return Poll::Ready(m.map(|m| m.value.err.is_none().then_some(Msg::Logs(m.value.logs, m.context.slot))));
            }
            slots.as_mut().poll_next(cx).map(|m| m.map(|m| Some(Msg::Slot(gen, m.slot))))
        })
        .await;
        match msg {
            None => break, // the connection ended
            Some(None) => {}
            Some(Some(m)) => {
                if tx.send(m).is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ws_url;

    #[test]
    fn websocket_urls() {
        assert_eq!(ws_url("https://api.devnet.solana.com"), "wss://api.devnet.solana.com");
        assert_eq!(ws_url("http://127.0.0.1:8899"), "ws://127.0.0.1:8900");
        assert_eq!(ws_url("https://rpc.example.com/?api-key=a:1"), "wss://rpc.example.com/?api-key=a:1");
        assert_eq!(ws_url("https://rpc.example.com:8899/k"), "wss://rpc.example.com:8900/k");
    }
}
