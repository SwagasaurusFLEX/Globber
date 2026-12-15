//! Globber claim-keeper (SPEC 5.1). Devnet and localnet only.
//!
//! Every pass it (SPEC 14.5):
//!   1. records each launch's closed glob (`record_glob`), which also closes the open glob if it is due,
//!   2. raises an ALERT if a closed glob stays unrecorded, or the open glob overruns, by more than
//!      `ALERT_SLOTS` (orders still work then, but the open glob runs long),
//!   3. graduates any launch whose graduation glob has closed (`graduate`); if that keeps failing, raises an
//!      ALERT, and after `REOPEN_AFTER_SLOTS` (~1 day) reopens normal trading (`reopen_curve`),
//!   4. delivers every order in a recorded glob (`claim`, several per transaction; if a bundle is refused,
//!      one at a time, and a claim that fails on its own is set aside for `PARK_SLOTS`).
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
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

// ───────────── the keeper ─────────────

/// Slots a closed glob may stay unrecorded (or the open glob may overrun its max) before an ALERT.
const ALERT_SLOTS: u64 = 10;

/// Slots (~5 minutes) a claim that fails on its own is set aside before it's tried again. One bad order
/// (say its owner closed their token account) must not sink the other claims bundled with it, pass after pass.
const PARK_SLOTS: u64 = 750;

struct Keeper {
    rpc: RpcClient,
    wallet: Keypair,
    raydium: Raydium,
    /// Order account -> slot until which its claim is skipped.
    parked: RefCell<HashMap<Pubkey, u64>>,
    /// Launch -> slot of the last "graduate keeps failing" ALERT, so it's raised about once a minute, not every pass.
    grad_alerted: RefCell<HashMap<Pubkey, u64>>,
}

/// Slots (~1 minute) between repeated ALERTs for a launch whose graduation keeps failing.
const GRAD_ALERT_EVERY: u64 = 150;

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
        self.try_send(what, ixs, cu, confirm, true).is_ok()
    }

    /// As `send`; on failure returns the error, and whether the program itself refused it (preflight) as
    /// opposed to the RPC or network failing.
    fn try_send(&self, what: &str, ixs: &[Instruction], cu: u32, confirm: bool, log: bool) -> Result<(), (String, bool)> {
        let mut all = vec![compute_limit(cu)];
        all.extend_from_slice(ixs);
        let bh = match self.rpc.get_latest_blockhash() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{what}: blockhash: {e}");
                return Err((e.to_string(), false));
            }
        };
        let tx = Transaction::new_signed_with_payer(&all, Some(&self.wallet.pubkey()), &[&self.wallet], bh);
        let res = if confirm { self.rpc.send_and_confirm_transaction(&tx) } else { self.rpc.send_transaction(&tx) };
        match res {
            Ok(sig) => {
                println!("{what}: {} {sig}", if confirm { "ok" } else { "sent" });
                Ok(())
            }
            Err(e) => {
                let msg = e.to_string();
                // Expected races: the glob hasn't closed yet, or someone else got there first.
                if log && !msg.contains("GlobStillOpen") && !msg.contains("WrongGlob") && !msg.contains("AccountNotInitialized") {
                    eprintln!("{what}: {}", msg.lines().next().unwrap_or(""));
                }
                let refused = msg.contains("simulation failed") || msg.contains("Error processing Instruction");
                Err((msg, refused))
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
            // 3. Graduate once the graduation glob has closed. If graduate keeps failing (Raydium disabled pool
            //    creation, changed its program, ...), ALERT; after a day stuck, reopen normal trading (SPEC 8.5).
            if l.status == 1 && !l.open_live {
                let reopen_at = l.graduated_slot.saturating_add(REOPEN_AFTER_SLOTS);
                if slot >= reopen_at {
                    eprintln!("ALERT {key}: graduation failed for a day (since slot {}); reopening trading", l.graduated_slot);
                    if self.send(&format!("reopen_curve {key}"), &[ix_reopen_curve(key)], 50_000, true) {
                        self.grad_alerted.borrow_mut().remove(key);
                    }
                } else if let Err((msg, refused)) =
                    self.try_send(&format!("graduate {key}"), &[ix_graduate(&self.wallet.pubkey(), key, &l.mint, &self.raydium)], 400_000, true, false)
                {
                    let last = self.grad_alerted.borrow().get(key).copied();
                    if refused && last.is_none_or(|s| slot >= s + GRAD_ALERT_EVERY) {
                        let reason = msg.lines().find(|x| x.contains("Error Message") || x.contains("error")).unwrap_or("").trim();
                        eprintln!(
                            "ALERT {key}: graduate keeps failing ({} slots in Graduating; trading reopens at slot {reopen_at}): {reason}",
                            slot.saturating_sub(l.graduated_slot)
                        );
                        self.grad_alerted.borrow_mut().insert(*key, slot);
                    }
                }
            }
        }

        // 3. Deliver every order whose glob has settled.
        let orders: Vec<(Pubkey, OrderView)> =
            self.program_accounts("Order", ORDER_LEN).into_iter().map(|(k, d)| (k, parse_order(&d))).collect();
        self.parked.borrow_mut().retain(|_, until| *until > slot);
        let glob_keys: Vec<(Pubkey, u64)> = orders
            .iter()
            .map(|(_, o)| (o.launch, o.glob_id))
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
        let mut batch: BTreeMap<(Pubkey, u64), Vec<(Pubkey, Instruction)>> = BTreeMap::new();
        for (key, o) in &orders {
            if self.parked.borrow().contains_key(key) {
                continue;
            }
            let (Some(g), Some(l)) = (globs.get(&(o.launch, o.glob_id)), launches.get(&o.launch)) else { continue };
            batch
                .entry((o.launch, o.glob_id))
                .or_default()
                .push((*key, ix_claim(&self.wallet.pubkey(), &o.launch, &l.mint, o.glob_id, &o.owner, o.nonce, &g.recorder)));
        }
        for ((launch, gid), items) in batch {
            for chunk in items.chunks(CLAIMS_PER_TX) {
                let ixs: Vec<Instruction> = chunk.iter().map(|(_, ix)| ix.clone()).collect();
                let what = format!("claim {} order(s) {launch} glob {gid}", chunk.len());
                // If the program refuses the bundle, one claim in it is bad: deliver the rest one at a time,
                // and set aside any that fail alone. The keeper never creates token accounts for owners
                // (someone could close and reopen theirs to farm the keeper's rent).
                if let Err((msg, true)) = self.try_send(&what, &ixs, 1_000_000, false, true) {
                    if chunk.len() == 1 {
                        self.park(&chunk[0].0, slot, &msg);
                        continue;
                    }
                    for (key, ix) in chunk {
                        if let Err((msg, true)) = self.try_send(&format!("claim order {key}"), std::slice::from_ref(ix), 300_000, false, true) {
                            self.park(key, slot, &msg);
                        }
                    }
                }
            }
        }
    }

    fn park(&self, order: &Pubkey, slot: u64, why: &str) {
        let reason = why.lines().find(|l| l.contains("Error") || l.contains("error")).unwrap_or(why.lines().next().unwrap_or(""));
        eprintln!("claim for order {order} keeps failing, skipping it for {PARK_SLOTS} slots: {reason}");
        self.parked.borrow_mut().insert(*order, slot + PARK_SLOTS);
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
    let keeper = Keeper { rpc, wallet, raydium: raydium_for(devnet), parked: RefCell::new(HashMap::new()), grad_alerted: RefCell::new(HashMap::new()) };
    loop {
        keeper.pass();
        if once {
            break;
        }
        std::thread::sleep(Duration::from_millis(interval));
    }
}
