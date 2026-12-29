//! Globber claim-keeper (SPEC 5.1). Devnet and localnet only.
//!
//! It keeps every launch, order and recorded glob in memory, updated live over WebSocket (`feed.rs`), with a slow
//! full resync as a backstop (`state.rs`). If the live connection is down it polls until it's back. On every
//! change and every new slot it makes a pass (SPEC 14.5):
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
//! Usage: globber-keeper [--config PATH] [--once] [--dry-run] [--resync-secs N] [--ws URL] [--metrics-port N]
//!   --config       Solana CLI config to read the RPC URL and keypair from
//!                  (default ~/globber/keys/solana-cli.yml, the project's devnet config)
//!   --once         one full resync, one pass, then exit (no live connection)
//!   --dry-run      simulate every transaction and never send one
//!   --resync-secs  seconds between full resyncs while the live connection works (default 120)
//!   --ws           WebSocket URL (default: the config's websocket_url, else derived from the RPC URL)
//!   --metrics-port serve http://127.0.0.1:N/metrics (default 9464; 0 turns it off)

mod feed;
mod metrics;
mod state;

use feed::Msg;
use globber_keeper::*;
use metrics::{add, Kind, Metrics};
use solana_account_decoder_client_types::UiAccountEncoding;
use solana_commitment_config::{CommitmentConfig, CommitmentLevel};
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_rpc_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::{
    RpcAccountInfoConfig, RpcProgramAccountsConfig, RpcSendTransactionConfig, RpcSimulateTransactionConfig,
};
use solana_rpc_client_api::filter::{Memcmp, RpcFilterType};
use solana_signer::Signer;
use solana_transaction::Transaction;
use state::{claimed_orders, record_due, State};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Slots a closed glob may stay unrecorded (or the open glob may overrun its max) before an ALERT.
const ALERT_SLOTS: u64 = 10;
/// Slots (~1 minute) between repeats of the same ALERT for the same launch.
const ALERT_EVERY: u64 = 150;
/// Slots (~5 minutes) a claim that fails on its own is set aside before it's tried again. One bad order
/// (say its owner closed their token account) must not sink the other claims bundled with it, pass after pass.
const PARK_SLOTS: u64 = 750;
/// Slots to wait for a sent transaction to show up before sending it again. A duplicate fails harmlessly
/// (preflight, or on-chain at worst). Graduation is a big transaction, so it gets longer.
const RESEND_SLOTS: u64 = 8;
const RESEND_GRADUATE: u64 = 40;
/// Slots before trying again after a refusal or an RPC error.
const RETRY_SLOTS: u64 = 4;
/// Claim transactions per pass, so a big delivery never holds up recording the next glob.
const CLAIM_TXS_PER_PASS: usize = 8;

/// Pause between resyncs while the live connection is down.
const POLL_WHEN_DOWN: Duration = Duration::from_secs(2);
/// No new slot for this long means the connection is dead, even if it looks open.
const SILENT: Duration = Duration::from_secs(10);
/// Longest wait for the subscriptions to come up.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
/// How long an update the resync already found may still be in flight on the stream.
const IN_FLIGHT: Duration = Duration::from_secs(10);
const BLOCKHASH_AGE: Duration = Duration::from_secs(5);

enum Outcome {
    /// Sent (or, in a dry run, simulated fine).
    Sent,
    /// Normal: the glob is still open, or someone else got there first.
    Race(String),
    /// The program refused it.
    Refused(String),
    /// The RPC or network failed.
    Rpc,
}

struct Keeper {
    rpc: RpcClient,
    url: String,
    wallet: Keypair,
    raydium: Raydium,
    dry_run: bool,
    m: Arc<Metrics>,
    state: State,
    slot: u64,
    blockhash: Option<(solana_message::Hash, Instant)>,
    /// (what, launch or order) -> slot before which it isn't tried again.
    wait: HashMap<(Kind, Pubkey), u64>,
    /// Order account -> slot until which its claim is skipped.
    parked: HashMap<Pubkey, u64>,
    /// (kind of ALERT, launch) -> slot it was last raised.
    alerted: HashMap<(&'static str, Pubkey), u64>,
}

impl Keeper {
    /// RPC URLs can carry an API key, and errors can quote the URL.
    fn clean(&self, e: impl ToString) -> String {
        e.to_string().replace(self.url.trim_end_matches('/'), "<rpc>")
    }

    /// Raise an ALERT, at most once every `ALERT_EVERY` slots for the same kind and launch.
    fn alert(&mut self, kind: &'static str, launch: Pubkey, text: String) {
        let slot = self.slot;
        if self.alerted.get(&(kind, launch)).is_none_or(|s| slot >= s + ALERT_EVERY) {
            self.alerted.insert((kind, launch), slot);
            add(&self.m.alerts);
            eprintln!("ALERT {launch}: {text}");
        }
    }

    fn ready(&self, kind: Kind, key: &Pubkey) -> bool {
        self.wait.get(&(kind, *key)).is_none_or(|s| self.slot >= *s)
    }
    fn hold(&mut self, kind: Kind, key: Pubkey, slots: u64) {
        self.wait.insert((kind, key), self.slot + slots);
    }
    /// How long to leave something alone after it was sent. A dry run changes nothing on-chain, so it would
    /// otherwise repeat the same simulation every few slots.
    fn after_send(&self, slots: u64) -> u64 {
        if self.dry_run { ALERT_EVERY } else { slots }
    }

    /// Accounts of one type, v0.3 size only (older accounts left on the cluster are skipped). `min_slot` makes a
    /// lagging RPC node refuse rather than answer with an older state.
    fn program_accounts(&self, name: &str, len: usize, min_slot: u64) -> Result<Vec<(Pubkey, Vec<u8>)>, String> {
        let config = RpcProgramAccountsConfig {
            filters: Some(vec![
                RpcFilterType::Memcmp(Memcmp::new_raw_bytes(0, acc_disc(name).to_vec())),
                RpcFilterType::DataSize(len as u64),
            ]),
            account_config: RpcAccountInfoConfig {
                encoding: Some(UiAccountEncoding::Base64),
                commitment: Some(CommitmentConfig::confirmed()),
                min_context_slot: Some(min_slot),
                ..Default::default()
            },
            ..Default::default()
        };
        let v = self
            .rpc
            .get_program_ui_accounts_with_config(&PROGRAM_ID, config)
            .map_err(|e| format!("getProgramAccounts({name}): {}", self.clean(e)))?;
        v.into_iter().map(|(k, a)| a.data.decode().map(|d| (k, d)).ok_or(format!("{name} {k}: undecodable"))).collect()
    }

    /// Reread everything. Returns the accounts it had to correct.
    fn resync(&mut self) -> Result<Vec<Pubkey>, String> {
        let res = (|| {
            let slot = self.rpc.get_slot().map_err(|e| format!("getSlot: {}", self.clean(e)))?;
            let mut all = self.program_accounts("Launch", LAUNCH_LEN, slot)?;
            all.extend(self.program_accounts("Order", ORDER_LEN, slot)?);
            all.extend(self.program_accounts("Glob", GLOB_LEN, slot)?);
            Ok((slot, all))
        })();
        match res {
            Ok((slot, all)) => {
                add(&self.m.resyncs);
                self.slot = self.slot.max(slot);
                if let Ok(b) = self.rpc.get_balance(&self.wallet.pubkey()) {
                    self.m.balance.store(b, Relaxed);
                }
                Ok(self.state.resync(&all, slot))
            }
            Err(e) => {
                add(&self.m.resync_failures);
                Err(e)
            }
        }
    }

    fn blockhash(&mut self) -> Result<solana_message::Hash, String> {
        if let Some((h, at)) = self.blockhash {
            if at.elapsed() < BLOCKHASH_AGE {
                return Ok(h);
            }
        }
        let h = self.rpc.get_latest_blockhash().map_err(|e| format!("blockhash: {}", self.clean(e)))?;
        self.blockhash = Some((h, Instant::now()));
        Ok(h)
    }

    /// Send with preflight: if the program would reject it, the node says so and nothing is paid. Never waits
    /// for confirmation; the result arrives as an account update. In a dry run, only simulates.
    fn send(&mut self, kind: Kind, what: &str, ixs: &[Instruction], cu: u32) -> Outcome {
        let mut all = vec![compute_limit(cu)];
        all.extend_from_slice(ixs);
        let payer = self.wallet.pubkey();
        let res: Result<String, String> = if self.dry_run {
            // Unsigned: nothing that could be sent ever exists.
            let tx = Transaction::new_with_payer(&all, Some(&payer));
            let config = RpcSimulateTransactionConfig {
                sig_verify: false,
                replace_recent_blockhash: true,
                commitment: Some(CommitmentConfig::processed()),
                ..Default::default()
            };
            match self.rpc.simulate_transaction_with_config(&tx, config) {
                Ok(r) => match r.value.err {
                    None => Ok(format!("would send ({} compute units)", r.value.units_consumed.unwrap_or(0))),
                    Some(e) => Err(format!("simulation failed: {e:?}\n{}", r.value.logs.unwrap_or_default().join("\n"))),
                },
                Err(e) => Err(self.clean(e)),
            }
        } else {
            self.blockhash().and_then(|bh| {
                let tx = Transaction::new_signed_with_payer(&all, Some(&payer), &[&self.wallet], bh);
                let config = RpcSendTransactionConfig {
                    preflight_commitment: Some(CommitmentLevel::Processed),
                    ..Default::default()
                };
                self.rpc.send_transaction_with_config(&tx, config).map(|sig| format!("sent {sig}")).map_err(|e| self.clean(e))
            })
        };
        let i = kind as usize;
        match res {
            Ok(done) => {
                add(if self.dry_run { &self.m.simulated[i] } else { &self.m.sends[i] });
                println!("{what}: {done}");
                Outcome::Sent
            }
            Err(msg) if ["GlobStillOpen", "WrongGlob", "already been processed", "AlreadyProcessed"].iter().any(|r| msg.contains(r)) => {
                add(&self.m.races[i]);
                Outcome::Race(msg)
            }
            Err(msg) => {
                add(&self.m.failures[i]);
                if msg.contains("simulation failed") || msg.contains("Error processing Instruction") {
                    Outcome::Refused(msg)
                } else {
                    eprintln!("{what}: {}", msg.lines().next().unwrap_or(""));
                    Outcome::Rpc
                }
            }
        }
    }

    /// One pass over the in-memory state. Returns whether claims are left over for the next one.
    fn pass(&mut self) -> bool {
        add(&self.m.passes);
        let slot = self.slot;
        let payer = self.wallet.pubkey();
        self.parked.retain(|_, until| *until > slot);
        self.wait.retain(|_, until| *until > slot);
        self.alerted.retain(|_, at| *at + ALERT_EVERY > slot);

        let active: Vec<(Pubkey, LaunchFull)> =
            self.state.launches.iter().filter(|(_, l)| l.view.status <= 1).map(|(k, l)| (*k, l.view.clone())).collect();
        for (key, l) in &active {
            // 1. Record: the pending glob if there is one, else the open glob once it can have closed.
            if let Some(id) = record_due(l, slot).filter(|_| self.ready(Kind::Record, key)) {
                let what = format!("record {key} glob {id}");
                let wait = match self.send(Kind::Record, &what, &[ix_record(&payer, key, id)], 200_000) {
                    Outcome::Sent => self.after_send(RESEND_SLOTS),
                    Outcome::Race(m) if m.contains("GlobStillOpen") => 1,
                    Outcome::Race(_) | Outcome::Rpc => RETRY_SLOTS,
                    Outcome::Refused(m) => {
                        eprintln!("{what}: {}", reason(&m));
                        RETRY_SLOTS
                    }
                };
                self.hold(Kind::Record, *key, wait);
            }
            // 2. Alerts. Recording was attempted above in the same pass.
            if l.pending_live && slot > l.pending.close_slot + ALERT_SLOTS {
                let late = slot - l.pending.close_slot;
                self.alert("unrecorded", *key, format!("glob {} closed at slot {} and is still unrecorded at {slot} ({late} slots late)", l.pending.glob_id, l.pending.close_slot));
            } else if l.open_live && l.open_order_count > 0 && slot > l.open_slot + l.open_max_slots as u64 + ALERT_SLOTS {
                self.alert("overrun", *key, format!("glob {} (opened at {}) is past its max length at {slot}", l.open_glob_id, l.open_slot));
            }
            // 3. Graduate once the graduation glob has closed. If graduate keeps failing (Raydium disabled pool
            //    creation, changed its program, ...), ALERT; after a day stuck, reopen normal trading (SPEC 8.5).
            if l.status == 1 && !l.open_live {
                let reopen_at = l.graduated_slot.saturating_add(REOPEN_AFTER_SLOTS);
                if slot >= reopen_at {
                    self.alert("reopen", *key, format!("graduation failed for a day (since slot {}); reopening trading", l.graduated_slot));
                    if self.ready(Kind::Reopen, key) {
                        let what = format!("reopen_curve {key}");
                        let wait = match self.send(Kind::Reopen, &what, &[ix_reopen_curve(key)], 50_000) {
                            Outcome::Sent => self.after_send(RESEND_GRADUATE),
                            Outcome::Refused(m) => {
                                eprintln!("{what}: {}", reason(&m));
                                RETRY_SLOTS
                            }
                            _ => RETRY_SLOTS,
                        };
                        self.hold(Kind::Reopen, *key, wait);
                    }
                } else if self.ready(Kind::Graduate, key) {
                    let ix = ix_graduate(&payer, key, &l.mint, &self.raydium);
                    let wait = match self.send(Kind::Graduate, &format!("graduate {key}"), &[ix], 400_000) {
                        Outcome::Sent => self.after_send(RESEND_GRADUATE),
                        // Right after a graduation of our own (or someone else's), its update is still on the way.
                        Outcome::Refused(m) if m.contains("NotGraduating") => RETRY_SLOTS,
                        Outcome::Refused(m) => {
                            let stuck = slot.saturating_sub(l.graduated_slot);
                            self.alert("graduate", *key, format!("graduate keeps failing ({stuck} slots in Graduating; trading reopens at slot {reopen_at}): {}", reason(&m)));
                            RETRY_SLOTS
                        }
                        _ => RETRY_SLOTS,
                    };
                    self.hold(Kind::Graduate, *key, wait);
                }
            }
        }

        // 4. Deliver every order whose glob has settled.
        let mut batch: BTreeMap<(Pubkey, u64), Vec<(Pubkey, Instruction)>> = BTreeMap::new();
        for (key, o) in &self.state.orders {
            let o = &o.view;
            if self.parked.contains_key(key) || !self.ready(Kind::Claim, key) {
                continue;
            }
            let at = (o.launch, o.glob_id);
            let (Some(g), Some(l)) = (self.state.globs.get(&at), self.state.launches.get(&o.launch)) else { continue };
            batch.entry(at).or_default().push((*key, ix_claim(&payer, &o.launch, &l.view.mint, o.glob_id, &o.owner, o.nonce, &g.view.recorder)));
        }
        let chunks: Vec<((Pubkey, u64), &[(Pubkey, Instruction)])> =
            batch.iter().flat_map(|(at, items)| items.chunks(CLAIMS_PER_TX).map(move |c| (*at, c))).collect();
        for ((launch, gid), chunk) in chunks.iter().take(CLAIM_TXS_PER_PASS) {
            self.deliver(&format!("claim {} order(s) {launch} glob {gid}", chunk.len()), chunk);
        }

        self.m.slot.store(slot, Relaxed);
        self.m.last_pass.store(metrics::unix_now(), Relaxed);
        self.m.launches.store(self.state.launches.len() as u64, Relaxed);
        self.m.orders.store(self.state.orders.len() as u64, Relaxed);
        self.m.parked.store(self.parked.len() as u64, Relaxed);
        chunks.len() > CLAIM_TXS_PER_PASS
    }

    /// Claim one bundle. If the program refuses it, one claim in it is bad (or already delivered): drop the
    /// delivered ones, send the rest one at a time, and set aside any that fail alone. The keeper never creates
    /// token accounts for owners (someone could close and reopen theirs to farm the keeper's rent).
    fn deliver(&mut self, what: &str, chunk: &[(Pubkey, Instruction)]) {
        let ixs: Vec<Instruction> = chunk.iter().map(|(_, ix)| ix.clone()).collect();
        let wait = match self.send(Kind::Claim, what, &ixs, 1_000_000) {
            Outcome::Sent => self.after_send(RESEND_SLOTS),
            Outcome::Race(_) | Outcome::Rpc => RETRY_SLOTS,
            Outcome::Refused(first) => {
                let keys: Vec<Pubkey> = chunk.iter().map(|(k, _)| *k).collect();
                let Ok(found) = self.rpc.get_multiple_accounts_with_commitment(&keys, CommitmentConfig::processed()) else {
                    keys.iter().for_each(|k| self.hold(Kind::Claim, *k, RETRY_SLOTS));
                    return;
                };
                for ((key, ix), acc) in chunk.iter().zip(found.value) {
                    if acc.is_none() {
                        // Delivered already. Not removed from the state here (that's the event's or the resync's
                        // job): this answer is from a block that isn't confirmed yet.
                        self.hold(Kind::Claim, *key, RESEND_SLOTS);
                    } else if chunk.len() == 1 {
                        self.park(key, &first);
                    } else {
                        match self.send(Kind::Claim, &format!("claim order {key}"), std::slice::from_ref(ix), 300_000) {
                            Outcome::Sent => self.hold(Kind::Claim, *key, self.after_send(RESEND_SLOTS)),
                            Outcome::Refused(m) => self.park(key, &m),
                            _ => self.hold(Kind::Claim, *key, RETRY_SLOTS),
                        }
                    }
                }
                return;
            }
        };
        chunk.iter().for_each(|(k, _)| self.hold(Kind::Claim, *k, wait));
    }

    fn park(&mut self, order: &Pubkey, why: &str) {
        eprintln!("claim for order {order} fails, skipping it for {PARK_SLOTS} slots: {}", reason(why));
        self.parked.insert(*order, self.slot + PARK_SLOTS);
    }
}

/// The most useful line of a refusal.
fn reason(msg: &str) -> &str {
    msg.lines().find(|x| x.contains("Error Message")).or_else(|| msg.lines().find(|x| x.to_lowercase().contains("error"))).or_else(|| msg.lines().next()).unwrap_or("").trim()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut config, mut ws, mut resync_secs, mut port) = (default_config(), None, 120u64, 9464u16);
    let (mut once, mut dry_run) = (false, false);
    let mut it = args.iter();
    // Unknown flags stop it: a mistyped --dry-run must not run for real.
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().unwrap_or_else(|| usage(&format!("{a} needs a value")));
        match a.as_str() {
            "--config" => config = value(),
            "--ws" => ws = Some(value()),
            "--resync-secs" => resync_secs = value().parse().ok().filter(|n| *n > 0).unwrap_or_else(|| usage("--resync-secs: a number above 0")),
            "--metrics-port" => port = value().parse().unwrap_or_else(|_| usage("--metrics-port: a port number")),
            "--once" => once = true,
            "--dry-run" => dry_run = true,
            _ => usage(&format!("unknown option {a}")),
        }
    }
    let (url, _) = read_cli_config(&config);
    let (rpc, wallet, devnet) = connect(&config);
    println!("program: {PROGRAM_ID}; Raydium: {}", if devnet { "devnet" } else { "mainnet IDs (localnet clone)" });
    if dry_run {
        println!("DRY RUN: simulating only, nothing will be sent");
    }
    let m = Arc::new(Metrics::default());
    let mut k = Keeper {
        rpc, url: url.clone(), wallet, raydium: raydium_for(devnet), dry_run, m: m.clone(), state: State::default(), slot: 0,
        blockhash: None, wait: HashMap::new(), parked: HashMap::new(), alerted: HashMap::new(),
    };
    if once {
        if let Err(e) = k.resync() {
            eprintln!("{e}");
            std::process::exit(1);
        }
        println!("{} launches, {} undelivered orders, {} recorded globs", k.state.launches.len(), k.state.orders.len(), k.state.globs.len());
        while k.pass() {}
        return;
    }
    if port != 0 {
        metrics::serve(port, m);
    }
    let ws = ws.or_else(|| cli_websocket_url(&config)).unwrap_or_else(|| feed::ws_url(&url));
    run(k, ws, Duration::from_secs(resync_secs));
}

fn usage(why: &str) -> ! {
    eprintln!("{why}\nusage: globber-keeper [--config PATH] [--once] [--dry-run] [--resync-secs N] [--ws URL] [--metrics-port N]");
    std::process::exit(2);
}

fn run(mut k: Keeper, ws: String, resync_every: Duration) -> ! {
    let (tx, rx) = channel();
    let current = Arc::new(AtomicU64::new(1));
    let (mut gen, mut up, mut tries) = (1u64, false, 0u32);
    let mut since = Instant::now(); // when this generation was started, or its last slot arrived
    feed::start(ws.clone(), gen, current.clone(), tx.clone(), Duration::ZERO);
    let mut next_resync = Instant::now();
    // Accounts a resync corrected -> when. The stream should still deliver each one; if it doesn't, it's broken.
    let mut missing: HashMap<Pubkey, Instant> = HashMap::new();
    // The last generation whose catch-up resync is done.
    let mut caught_up = 0u64;
    let mut more = false;
    loop {
        // Take everything that has arrived.
        let mut fresh = more;
        let mut broken: Option<String> = None;
        let wait = if more { Duration::ZERO } else { Duration::from_millis(500) };
        let mut msg = rx.recv_timeout(wait);
        loop {
            match msg {
                Ok(Msg::Up(g)) if g == gen => {
                    (up, since) = (true, Instant::now());
                    k.m.stream_up.store(1, Relaxed);
                    println!("live: subscribed to accounts, logs and slots");
                    // Subscribed first, reread second: nothing can fall in between.
                    next_resync = Instant::now();
                    missing.clear();
                }
                Ok(Msg::Down(g, why)) if g == gen => broken = Some(why),
                Ok(Msg::Slot(g, s)) if g == gen => {
                    (since, tries) = (Instant::now(), 0);
                    if s > k.slot {
                        k.slot = s;
                        fresh = true;
                    }
                }
                Ok(Msg::Account(key, data, slot)) => {
                    missing.remove(&key);
                    fresh |= k.state.apply(key, &data, slot);
                }
                Ok(Msg::Logs(logs, slot)) => {
                    for order in claimed_orders(&logs) {
                        missing.remove(&order);
                        k.state.claimed(order, slot);
                    }
                }
                Ok(_) => {} // an older generation
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => unreachable!("tx is held here"),
            }
            msg = rx.try_recv().map_err(|_| RecvTimeoutError::Timeout);
        }

        // Is the live connection healthy?
        if broken.is_none() {
            let lost = missing.values().filter(|at| at.elapsed() > IN_FLIGHT).count();
            if up && since.elapsed() > SILENT {
                broken = Some(format!("no new slot for {} s", SILENT.as_secs()));
            } else if !up && since.elapsed() > CONNECT_LIMIT + backoff(tries) {
                broken = Some("subscribing took too long".into());
            } else if up && lost > 0 {
                k.m.missed_updates.fetch_add(lost as u64, Relaxed);
                broken = Some(format!("the stream missed {lost} account update(s)"));
            }
        }
        if let Some(why) = broken {
            tries += 1;
            gen += 1;
            current.store(gen, Relaxed);
            (up, since) = (false, Instant::now());
            missing.clear();
            k.m.stream_up.store(0, Relaxed);
            add(&k.m.reconnects);
            eprintln!("live connection: {}; polling, retrying in {} s", why.replace(ws.trim_end_matches('/'), "<ws>"), backoff(tries).as_secs());
            feed::start(ws.clone(), gen, current.clone(), tx.clone(), backoff(tries));
            next_resync = Instant::now();
        }

        // The backstop. While the live connection is down, this is the only source of news.
        if Instant::now() >= next_resync {
            let first = k.m.resyncs.load(Relaxed) == 0;
            match k.resync() {
                Ok(fixed) => {
                    if first {
                        println!("{} launches, {} undelivered orders, {} recorded globs", k.state.launches.len(), k.state.orders.len(), k.state.globs.len());
                    }
                    // Only judge the stream on a routine resync, not the one that catches up after (re)connecting.
                    if up && caught_up == gen {
                        missing.extend(fixed.into_iter().map(|key| (key, Instant::now())));
                    } else if up {
                        caught_up = gen;
                    }
                    next_resync = Instant::now() + if up { resync_every } else { POLL_WHEN_DOWN };
                }
                Err(e) => {
                    eprintln!("resync: {e}");
                    next_resync = Instant::now() + POLL_WHEN_DOWN;
                }
            }
            fresh = true;
        }
        more = fresh && k.slot > 0 && k.pass();
    }
}

/// 1, 2, 4 ... 30 seconds.
fn backoff(tries: u32) -> Duration {
    Duration::from_secs((1u64 << tries.saturating_sub(1).min(5)).min(30))
}
