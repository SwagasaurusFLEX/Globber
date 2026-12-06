//! Globber claim-keeper (SPEC 5.1). Devnet and localnet only.
//!
//! Every pass it (SPEC 14.5):
//!   1. records each launch's closed glob (`record_glob`), which also closes the open glob if it is due,
//!   2. raises an ALERT if a closed glob stays unrecorded, or the open glob overruns, by more than
//!      `ALERT_SLOTS` (orders still work then, but the open glob runs long),
//!   3. graduates any launch whose graduation glob has closed (`graduate`),
//!   4. delivers every order in a recorded glob (`claim`, several per transaction).
//!
//! It never holds user funds: `claim` pays only the order's owner, enforced on-chain. Its wallet only
//! pays transaction fees (and fronts ~0.002 SOL of rent during `graduate`, refunded in the same
//! transaction). A failed attempt is caught by the RPC node's preflight simulation and costs nothing.
//!
//! Usage: globber-keeper [--config PATH] [--once] [--interval-ms N]
//!   --config      Solana CLI config to read the RPC URL and keypair from
//!                 (default ~/globber/keys/solana-cli.yml, the project's devnet config)
//!   --once        run one pass and exit
//!   --interval-ms pause between passes (default 400)

use globber_keeper::*;
use solana_account_decoder_client_types::UiAccountEncoding;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_rpc_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::{RpcAccountInfoConfig, RpcProgramAccountsConfig};
use solana_rpc_client_api::filter::{Memcmp, RpcFilterType};
use solana_signer::Signer;
use solana_transaction::Transaction;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

// ───────────── the keeper ─────────────

/// Slots a closed glob may stay unrecorded (or the open glob may overrun its max) before an ALERT.
const ALERT_SLOTS: u64 = 10;

struct Keeper {
    rpc: RpcClient,
    wallet: Keypair,
    raydium: Raydium,
}

impl Keeper {
    /// Accounts of one type, v0.3 size only (older accounts left on the cluster are skipped).
    fn program_accounts(&self, name: &str, len: usize) -> Vec<(Pubkey, Vec<u8>)> {
        let config = RpcProgramAccountsConfig {
            filters: Some(vec![
                RpcFilterType::Memcmp(Memcmp::new_raw_bytes(0, acc_disc(name).to_vec())),
                RpcFilterType::DataSize(len as u64),
            ]),
            account_config: RpcAccountInfoConfig { encoding: Some(UiAccountEncoding::Base64), ..Default::default() },
            ..Default::default()
        };
        match self.rpc.get_program_ui_accounts_with_config(&PROGRAM_ID, config) {
            Ok(v) => v.into_iter().filter_map(|(k, a)| a.data.decode().map(|d| (k, d))).collect(),
            Err(e) => {
                eprintln!("getProgramAccounts({name}) failed: {e}");
                vec![]
            }
        }
    }

    /// Send with preflight: if the program would reject it, the node says so and nothing is paid.
    /// `confirm = false` (records and claims) doesn't wait for confirmation, so one slow confirmation never
    /// holds up the next glob. A duplicate from the next pass fails harmlessly (preflight, or on-chain at worst).
    fn send(&self, what: &str, ixs: &[Instruction], cu: u32, confirm: bool) -> bool {
        let mut all = vec![compute_limit(cu)];
        all.extend_from_slice(ixs);
        let bh = match self.rpc.get_latest_blockhash() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{what}: blockhash: {e}");
                return false;
            }
        };
        let tx = Transaction::new_signed_with_payer(&all, Some(&self.wallet.pubkey()), &[&self.wallet], bh);
        let res = if confirm { self.rpc.send_and_confirm_transaction(&tx) } else { self.rpc.send_transaction(&tx) };
        match res {
            Ok(sig) => {
                println!("{what}: {} {sig}", if confirm { "ok" } else { "sent" });
                true
            }
            Err(e) => {
                let msg = e.to_string();
                // Expected races: the glob hasn't closed yet, or someone else got there first.
                if !msg.contains("GlobStillOpen") && !msg.contains("WrongGlob") && !msg.contains("AccountNotInitialized") {
                    eprintln!("{what}: {}", msg.lines().next().unwrap_or(""));
                }
                false
            }
        }
    }

    fn pass(&self) {
        let slot = match self.rpc.get_slot() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("getSlot: {e}");
                return;
            }
        };
        let launches: BTreeMap<Pubkey, LaunchFull> =
            self.program_accounts("Launch", LAUNCH_LEN).into_iter().map(|(k, d)| (k, parse_launch_full(&d))).collect();

        for (key, l) in &launches {
            if l.status > 1 {
                continue;
            }
            // 1. Record: the pending glob if there is one, else the open glob once it can have closed.
            if l.pending_live {
                self.send(&format!("record {key} glob {}", l.pending.glob_id), &[ix_record(&self.wallet.pubkey(), key, l.pending.glob_id)], 200_000, false);
            } else if l.open_live && slot >= l.open_slot + l.open_min_slots as u64 {
                self.send(&format!("record {key} glob {}", l.open_glob_id), &[ix_record(&self.wallet.pubkey(), key, l.open_glob_id)], 200_000, false);
            }
            // 2. Alerts: the state read at the start of this pass was already overdue (the keeper or the RPC is
            //    slow). Recording was attempted above in the same pass.
            if l.pending_live && slot > l.pending.close_slot + ALERT_SLOTS {
                eprintln!(
                    "ALERT {key}: found glob {} closed at slot {} still unrecorded at {slot} ({} slots late); recording now",
                    l.pending.glob_id, l.pending.close_slot, slot - l.pending.close_slot
                );
            } else if l.open_live && slot > l.open_slot + l.open_max_slots as u64 + ALERT_SLOTS {
                eprintln!(
                    "ALERT {key}: found glob {} (opened at {}) past its max length at {slot}; recording now",
                    l.open_glob_id, l.open_slot
                );
            }
            // 3. Graduate once the graduation glob has closed.
            if l.status == 1 && !l.open_live {
                self.send(&format!("graduate {key}"), &[ix_graduate(&self.wallet.pubkey(), key, &l.mint, &self.raydium)], 400_000, true);
            }
        }

        // 3. Deliver every order whose glob has settled.
        let orders: Vec<OrderView> = self.program_accounts("Order", ORDER_LEN).into_iter().map(|(_, d)| parse_order(&d)).collect();
        let glob_keys: Vec<(Pubkey, u64)> = orders
            .iter()
            .map(|o| (o.launch, o.glob_id))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        // A glob's account exists only once it is recorded.
        let mut globs: BTreeMap<(Pubkey, u64), GlobView> = BTreeMap::new();
        for chunk in glob_keys.chunks(100) {
            let addrs: Vec<Pubkey> = chunk.iter().map(|(l, g)| pda(&[b"glob", l.as_ref(), &g.to_le_bytes()])).collect();
            if let Ok(accs) = self.rpc.get_multiple_accounts(&addrs) {
                for (k, a) in chunk.iter().zip(accs) {
                    if let Some(a) = a.filter(|a| a.data.len() == GLOB_LEN) {
                        globs.insert(*k, parse_glob(&a.data));
                    }
                }
            }
        }
        let mut batch: BTreeMap<(Pubkey, u64), Vec<Instruction>> = BTreeMap::new();
        for o in &orders {
            let (Some(g), Some(l)) = (globs.get(&(o.launch, o.glob_id)), launches.get(&o.launch)) else { continue };
            batch
                .entry((o.launch, o.glob_id))
                .or_default()
                .push(ix_claim(&self.wallet.pubkey(), &o.launch, &l.mint, o.glob_id, &o.owner, o.nonce, &g.recorder));
        }
        for ((launch, gid), ixs) in batch {
            for chunk in ixs.chunks(CLAIMS_PER_TX) {
                self.send(&format!("claim {} order(s) {launch} glob {gid}", chunk.len()), chunk, 1_000_000, false);
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let config = arg("--config").unwrap_or_else(default_config);
    let once = args.iter().any(|a| a == "--once");
    let interval = arg("--interval-ms").map(|v| v.parse().expect("--interval-ms")).unwrap_or(400u64);
    let (rpc, wallet, devnet) = connect(&config);
    println!("program: {PROGRAM_ID}; Raydium: {}", if devnet { "devnet" } else { "mainnet IDs (localnet clone)" });
    let keeper = Keeper { rpc, wallet, raydium: raydium_for(devnet) };
    loop {
        keeper.pass();
        if once {
            break;
        }
        std::thread::sleep(Duration::from_millis(interval));
    }
}
