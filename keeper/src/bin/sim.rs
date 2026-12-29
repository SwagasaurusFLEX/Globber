//! Globber many-user simulation (deliverable 5). Localnet first; devnet only with --allow-devnet.
//!
//! Creates (or reuses) the config, creates one launch with a vested creator allocation, then has N
//! wallets trade it in random globs until it graduates. The claim-keeper (a separate process) settles,
//! delivers and graduates. At the end an independent model (the pure math crate, fed only with the
//! orders this simulation saw confirmed) must match the chain EXACTLY:
//!   - the final curve state,
//!   - every wallet's token balance,
//!   - the trading vault (only rounding dust left after graduation) and the fee vault,
//!   - the Raydium pool's two vaults, the burned LP, the fee sweep and the creator's vesting.
//!
//! Usage: sim [--config PATH] [--state DIR] [--users N] [--target-sol G] [--fund-sol F | --fund-milli M] [--seed S]
//!            [--max-buy-milli M]  (largest buy, in thousandths of a SOL; default 1000)
//!            [--slippage-bps B]   (default limit price: expected glob price +/- B; default 2500)
//!            [--deadline-slots D] (default deadline: the slot read + D; default 150)
//!            [--allow-devnet]
//!            [--config-only]      (write the config below, then stop: no launch, no trading)
//!
//! Like a real client (SPEC 14.4), every order carries a limit price and a deadline, never names a glob,
//! and passes the pending glob's account so it can record it if the keeper hasn't yet.
//! Wallets and the mint keypair are saved under --state so any SOL left in them can be recovered.

use globber_keeper::*;
use globber_math::{buy_fee, buyer_fill, clear, seller_fill, ClearParams, Curve};
use solana_commitment_config::CommitmentConfig;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::{read_keypair_file, Keypair};
use solana_pubkey::Pubkey;
use solana_rpc_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::RpcTransactionConfig;
use solana_signer::Signer;
use solana_transaction::Transaction;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const SOL: u64 = 1_000_000_000;
/// Charged by `create_launch` (program constant).
const LAUNCH_FEE: u64 = 100_000_000;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
}

fn load_or_create(path: &str) -> Keypair {
    if let Ok(k) = read_keypair_file(path) {
        return k;
    }
    let k = Keypair::new();
    let bytes: Vec<String> = k.to_bytes().iter().map(|b| b.to_string()).collect();
    std::fs::write(path, format!("[{}]", bytes.join(","))).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    k
}

fn transfer(from: &Pubkey, to: &Pubkey, lamports: u64) -> Instruction {
    let mut data = 2u32.to_le_bytes().to_vec();
    data.extend(lamports.to_le_bytes());
    Instruction::new_with_bytes(SYSTEM_PROGRAM, &data, vec![AccountMeta::new(*from, true), AccountMeta::new(*to, false)])
}

fn send(rpc: &RpcClient, payer: &Keypair, ixs: &[Instruction], extra: &[&Keypair]) -> Result<(), String> {
    let mut all = vec![compute_limit(400_000)];
    all.extend_from_slice(ixs);
    let mut signers: Vec<&Keypair> = vec![payer];
    signers.extend_from_slice(extra);
    let bh = rpc.get_latest_blockhash().map_err(|e| e.to_string())?;
    let tx = Transaction::new_signed_with_payer(&all, Some(&payer.pubkey()), &signers, bh);
    rpc.send_and_confirm_transaction(&tx).map(|_| ()).map_err(|e| e.to_string())
}

fn rent_free(rpc: &RpcClient, a: &Pubkey) -> u64 {
    let acc = rpc.get_account(a).unwrap();
    acc.lamports - rpc.get_minimum_balance_for_rent_exemption(acc.data.len()).unwrap()
}

/// One wallet's aggregated order in one glob, as the program stores it.
#[derive(Clone, Copy, Debug)]
struct ModelOrder {
    sell: bool,
    amount: u64,
    fee: u64,
}

/// One attempted order, for the instrumentation.
struct Rec {
    /// Slot of the state the client read before sending.
    state_slot: u64,
    open_live: bool,
    open_id: u64,
    /// Slots since the open glob opened, in that state.
    age: u64,
    send_ms: u64,
    stage: &'static str,
    code: String,
    landed_slot: Option<u64>,
    /// The glob the order actually joined (from its OrderPlaced event).
    joined: Option<u64>,
}

const ERROR_NAMES: [&str; 29] = [
    "NotUpgradeAuthority", "BadConfig", "BadLaunchParams", "MetadataTooLong", "NotCurvePhase", "StaleGlob",
    "PrevGlobRequired", "OrderTooSmall", "SideMismatch", "LimitExceeded", "GlobStillOpen", "GlobNotSettled",
    "WrongGlob", "BadSlotHashes", "Overflow", "MathError", "VaultShort", "NothingToSweep", "NotGraduating",
    "NotGraduated", "BadAmmAccount", "AmmCreateDisabled", "RaiseTooSmall", "NothingVested", "DeadlinePassed",
    "BadSystemProgram", "VestCliffTooShort", "BadBurnAmount", "GraduationTargetTooSmall",
];

/// Program error name from an RPC error string ("custom program error: 0x1775") or a
/// TransactionError debug string ("Custom(6005)"); otherwise the first 60 characters.
fn error_name(s: &str) -> String {
    let code = if let Some(i) = s.find("custom program error: 0x") {
        let h: String = s[i + 24..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        u32::from_str_radix(&h, 16).ok()
    } else if let Some(i) = s.find("Custom(") {
        s[i + 7..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
    } else {
        None
    };
    match code {
        Some(c) if (6000..6000 + ERROR_NAMES.len() as u32).contains(&c) => ERROR_NAMES[(c - 6000) as usize].to_string(),
        Some(c) => format!("code {c}"),
        None => s.chars().take(60).collect::<String>().replace(',', ";"),
    }
}

/// "Program data:" events of one transaction, as raw bytes.
fn tx_events(rpc: &RpcClient, sig: &str) -> Vec<Vec<u8>> {
    let cfg = RpcTransactionConfig {
        commitment: Some(CommitmentConfig::confirmed()),
        max_supported_transaction_version: Some(0),
        ..Default::default()
    };
    for _ in 0..10 {
        if let Ok(tx) = rpc.get_transaction_with_config(&sig.parse().unwrap(), cfg) {
            let logs: Option<Vec<String>> = tx.transaction.meta.map(|m| m.log_messages.into()).unwrap_or(None);
            return logs
                .unwrap_or_default()
                .iter()
                .filter_map(|l| l.strip_prefix("Program data: ").and_then(base64_decode))
                .collect();
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    vec![]
}

fn pct(v: &[u64], p: usize) -> u64 {
    if v.is_empty() {
        0
    } else {
        v[(v.len() * p / 100).min(v.len() - 1)]
    }
}

/// `globs`: glob id -> (open slot, close slot, orders).
fn report(recs: &[Rec], globs: &BTreeMap<u64, (u64, u64, u32)>, state: &str) {
    let path = format!("{state}/orders-instrumented.csv");
    let mut csv = String::from("state_slot,open_live,open_id,age,send_ms,stage,code,landed_slot,joined,close_slot\n");
    for r in recs {
        let close = r.joined.and_then(|g| globs.get(&g)).map(|x| x.1.to_string()).unwrap_or_default();
        csv += &format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            r.state_slot, r.open_live, r.open_id, r.age, r.send_ms, r.stage, r.code,
            r.landed_slot.map(|x| x.to_string()).unwrap_or_default(), r.joined.map(|x| x.to_string()).unwrap_or_default(), close
        );
    }
    std::fs::write(&path, csv).unwrap();

    let mut outcomes: BTreeMap<String, u32> = BTreeMap::new();
    for r in recs {
        *outcomes.entry(if r.stage == "landed" { "landed".into() } else { format!("{}: {}", r.stage, r.code) }).or_default() += 1;
    }
    println!("── order instrumentation ({} attempts; per-order rows in {path}) ──", recs.len());
    for (k, v) in &outcomes {
        println!("  {k:<32} {v:>4}  ({:.0}%)", 100.0 * *v as f64 / recs.len() as f64);
    }
    let timing = recs.iter().filter(|r| matches!(r.code.as_str(), "StaleGlob" | "WrongGlob" | "GlobStillOpen")).count();
    println!("  rejected for timing (stale/wrong glob): {timing}");
    let later = recs.iter().filter(|r| r.joined.is_some_and(|g| !r.open_live || g > r.open_id)).count();
    let landed = recs.iter().filter(|r| r.joined.is_some()).count();
    println!("  landed in a later glob than the one open when sent (v0.2 would have rejected these): {later} of {landed}");
    let mut lat: Vec<u64> = recs.iter().filter_map(|r| r.landed_slot.map(|s| s.saturating_sub(r.state_slot))).collect();
    lat.sort();
    println!("  slots from the state read to landing: median {} / p90 {} / max {}", pct(&lat, 50), pct(&lat, 90), lat.last().copied().unwrap_or(0));
    let mut fill: Vec<u64> = recs
        .iter()
        .filter_map(|r| Some(globs.get(&r.joined?)?.1.saturating_sub(r.landed_slot?)))
        .collect();
    fill.sort();
    println!(
        "  slots from landing to the glob's close (price final): median {} / p90 {} / max {}",
        pct(&fill, 50), pct(&fill, 90), fill.last().copied().unwrap_or(0)
    );
    let mut len: Vec<u64> = globs.iter().filter(|(g, _)| **g > 0).map(|(_, x)| x.1 + 1 - x.0).collect();
    len.sort();
    let mut size: Vec<u64> = globs.values().map(|x| x.2 as u64).collect();
    size.sort();
    if let Some(g0) = globs.get(&0) {
        println!("  opening glob: {} slots, {} orders", g0.1 + 1 - g0.0, g0.2);
    }
    println!(
        "  later globs: {} globs, length median {} / max {} slots; orders per glob median {} / max {}",
        len.len(), pct(&len, 50), len.last().copied().unwrap_or(0), pct(&size, 50), size.last().copied().unwrap_or(0)
    );
    let mut ms: Vec<u64> = recs.iter().map(|r| r.send_ms).collect();
    ms.sort();
    println!("  send round trip (incl. preflight): median {} ms / max {} ms", pct(&ms, 50), ms.last().copied().unwrap_or(0));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let num = |name: &str, d: u64| arg(name).map(|v| v.parse::<u64>().expect(name)).unwrap_or(d);
    let config = arg("--config").unwrap_or_else(default_config);
    let n_users = num("--users", 20) as usize;
    let target = num("--target-sol", 85) * SOL;
    let fund = num("--fund-milli", num("--fund-sol", 40) * 1000) * (SOL / 1000); // per-wallet funding
    // Buys are 0.05 SOL .. this; small enough that the launch spans many globs.
    let max_buy = num("--max-buy-milli", 1_000) * (SOL / 1000);
    let mut rng = Rng(num("--seed", 0x9e3779b97f4a7c15) | 1);
    let slippage_bps = num("--slippage-bps", 2_500);
    let deadline_slots = num("--deadline-slots", 150);

    let (rpc, wallet, devnet) = connect(&config);
    if devnet && !args.iter().any(|a| a == "--allow-devnet") {
        eprintln!("this is devnet: re-run with --allow-devnet once that has been agreed");
        std::process::exit(1);
    }
    let state = arg("--state").unwrap_or_else(|| {
        format!("{}/globber/keys/sim-{}", std::env::var("HOME").unwrap(), if devnet { "devnet" } else { "localnet" })
    });
    std::fs::create_dir_all(&state).unwrap();
    let raydium = raydium_for(devnet);

    // ── config (v0.4: the opening glob is min 150 slots (~60 s), then q = 1/60 per slot, max 400 (~2 min 40 s);
    //    creator allocation up to 50%; SPEC 14.8) ──
    let config_pda = pda(&[b"config"]);
    let params = |ops: Pubkey| ConfigParams {
        ops,
        fee_bps: 50,
        min_multiple_bps: 15_000,
        max_multiple_bps: 160_000, // 16x (David, 2026-12-12; was 600_000 = 60x by mistake before that)
        glob_min_slots: 2,
        glob_max_slots: 6,
        close_threshold: 1 << 63,
        opening_glob_slots: 150,
        min_order_quote: SOL / 100,
        max_creator_alloc_bps: 5_000,
        min_band_bps: 200,
        max_band_bps: 5_000,
        opening_max_slots: 400,
        opening_close_threshold: u64::MAX / 60,
    };
    let ops = match rpc.get_account(&config_pda) {
        Ok(a) => {
            let ops = Pubkey::try_from(&a.data[40..72]).unwrap();
            if a.data.len() < CONFIG_LEN {
                send(&rpc, &wallet, &[ix_migrate_config(&wallet.pubkey(), &params(ops))], &[]).expect("migrate_config");
                println!("config migrated to v0.3");
            } else {
                send(&rpc, &wallet, &[ix_update_config(&wallet.pubkey(), &params(ops))], &[]).expect("update_config");
            }
            ops
        }
        Err(_) => {
            let ops = load_or_create(&format!("{state}/ops.json")).pubkey();
            send(&rpc, &wallet, &[ix_initialize_config(&wallet.pubkey(), &params(ops))], &[]).expect("initialize_config");
            println!("config initialized; ops account {ops}");
            ops
        }
    };

    if args.iter().any(|a| a == "--config-only") {
        println!("config written (ops account {ops}); --config-only, stopping here");
        return;
    }

    // ── wallets ──
    let users: Vec<Keypair> = (0..n_users).map(|i| load_or_create(&format!("{state}/user-{i:02}.json"))).collect();
    for chunk in users.chunks(10) {
        let ixs: Vec<Instruction> = chunk
            .iter()
            .filter_map(|u| {
                let have = rpc.get_balance(&u.pubkey()).unwrap_or(0);
                (have < fund).then(|| transfer(&wallet.pubkey(), &u.pubkey(), fund - have))
            })
            .collect();
        if !ixs.is_empty() {
            send(&rpc, &wallet, &ixs, &[]).expect("funding wallets");
        }
    }
    println!("{n_users} wallets funded to {} SOL each (keys in {state})", fund as f64 / 1e9);

    // ── launch: 1B supply, 3x curve, 5% creator allocation (the minimum 3-day cliff, then 100 slots linear) ──
    let mint_kp = Keypair::new();
    let mint = mint_kp.pubkey();
    let launch = launch_pda(&mint);
    let lp = LaunchParams {
        name: "Glob Sim",
        symbol: "GSIM",
        uri: "https://example.com/gsim.json",
        total_supply: 1_000_000_000 * 1_000_000,
        graduation_target: target,
        price_multiple_bps: 30_000,
        creator_alloc_bps: 500,
        vest_cliff_slots: MIN_VEST_CLIFF_SLOTS,
        vest_duration_slots: 100,
        band_bps: 0,
    };
    send(&rpc, &wallet, &[ix_create_launch(&wallet.pubkey(), &mint, &lp)], &[&mint_kp]).expect("create_launch");
    std::fs::write(format!("{state}/last-launch.txt"), format!("mint {mint}\nlaunch {launch}\n")).unwrap();
    let l0 = parse_launch_full(&rpc.get_account(&launch).unwrap().data);
    println!("launch {launch} (mint {mint}); target {} SOL", target as f64 / 1e9);
    // Burn half the creator allocation during the curve (v0.4 burn_allocation).
    let burned = l0.creator_alloc / 2;
    send(&rpc, &wallet, &[ix_burn_allocation(&wallet.pubkey(), &launch, &mint, burned)], &[]).expect("burn_allocation");
    let alloc_left = l0.creator_alloc - burned;

    // ── trading ──
    let started = Instant::now();
    let params = ClearParams { graduation_quote: l0.graduation_quote, band_bps: l0.band_bps };
    // glob id -> orders (user, nonce, order)
    let mut book: BTreeMap<u64, Vec<(usize, u64, ModelOrder)>> = BTreeMap::new();
    let placed_disc = event_disc("OrderPlaced");
    let (mut sent, mut landed, mut rejected) = (0u32, 0u32, 0u32);
    let mut recs: Vec<Rec> = Vec::new();
    loop {
        let resp = rpc.get_account_with_commitment(&launch, CommitmentConfig::confirmed()).unwrap();
        let state_slot = resp.context.slot;
        let l = parse_launch_full(&resp.value.unwrap().data);
        if l.status != 0 {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(1800), "did not graduate within 30 minutes");
        // The glob whose result this order should record if it is pending when the order lands: the pending one,
        // else the open one (it is next to close), else the one this batch's first order will open.
        let record = Some(if l.pending_live {
            l.pending.glob_id
        } else if l.open_live {
            l.open_glob_id
        } else {
            l.open_glob_id + 1
        });
        let (ob, os) = if l.open_live { (l.open_buy_total, l.open_sell_total) } else { (0, 0) };
        let k = rng.range(1, 5) as usize;
        let mut picked: Vec<usize> = Vec::new();
        while picked.len() < k {
            let u = rng.range(0, n_users as u64 - 1) as usize;
            if !picked.contains(&u) {
                picked.push(u);
            }
        }
        let bh = rpc.get_latest_blockhash().unwrap();
        let mut inflight = Vec::new();
        for &u in &picked {
            let user = &users[u];
            let held = token_amount(&rpc, &ata(&user.pubkey(), &TOKEN_2022, &mint));
            let sell = held > 0 && rng.next() % 4 == 0;
            // Sells take 5-35% of a holding, so the launch trends toward graduation instead of a random walk.
            // Buys never exceed what the wallet can pay: amount + 0.5% fee, keeping 0.01 SOL back for rent
            // (order, glob, token account) and transaction fees. A wallet that can't afford the minimum sits out.
            let amount = if sell {
                rng.range(held / 20 + 1, held * 7 / 20 + 1)
            } else {
                let afford = rpc.get_balance(&user.pubkey()).unwrap_or(0).saturating_sub(SOL / 100) / 10_050 * 10_000;
                if afford < SOL / 100 {
                    continue;
                }
                rng.range((SOL / 20).min(afford), max_buy.min(afford))
            };
            // Default limit (SPEC 14.4): the glob's expected price with this order in it, +/- slippage.
            let curve_now = Curve { quote: l.curve_quote, base: l.curve_base };
            let c = if sell { clear(curve_now, params, ob, os + amount) } else { clear(curve_now, params, ob + amount, os) };
            let limit = c.ok().map(|c| {
                let p = c.price_num as f64 / c.price_den as f64;
                let f = if sell { 1.0 - slippage_bps as f64 / 1e4 } else { 1.0 + slippage_bps as f64 / 1e4 };
                const BASE: u64 = 1_000_000_000_000;
                ((p * f * BASE as f64).max(1.0) as u64, BASE)
            });
            let nonce = rng.next();
            let ix = ix_place(&user.pubkey(), &launch, &mint, nonce, sell, amount, limit, Some(state_slot + deadline_slots), record);
            let tx = Transaction::new_signed_with_payer(&[compute_limit(400_000), ix], Some(&user.pubkey()), &[user], bh);
            sent += 1;
            let t0 = Instant::now();
            let res = rpc.send_transaction(&tx);
            let mut r = Rec {
                state_slot,
                open_live: l.open_live,
                open_id: l.open_glob_id,
                age: state_slot.saturating_sub(l.open_slot),
                send_ms: t0.elapsed().as_millis() as u64,
                stage: "landed",
                code: String::new(),
                landed_slot: None,
                joined: None,
            };
            match res {
                Ok(sig) => inflight.push((sig, u, sell, amount, nonce, recs.len())),
                Err(e) => {
                    // preflight: limit, deadline, graduated, too small... not placed
                    rejected += 1;
                    r.stage = "preflight";
                    r.code = error_name(&e.to_string());
                }
            }
            recs.push(r);
        }
        // Wait for each to be confirmed or failed; record only orders that landed, in the glob they joined.
        let deadline = Instant::now() + Duration::from_secs(90);
        while !inflight.is_empty() {
            assert!(Instant::now() < deadline, "transactions neither confirmed nor failed within 90 s");
            let sigs: Vec<_> = inflight.iter().map(|x| x.0).collect();
            let statuses = rpc.get_signature_statuses(&sigs).unwrap().value;
            let mut still = Vec::new();
            for (x, st) in inflight.into_iter().zip(statuses) {
                match st {
                    Some(s) if s.satisfies_commitment(CommitmentConfig::confirmed()) => {
                        recs[x.5].landed_slot = Some(s.slot);
                        if s.err.is_none() {
                            landed += 1;
                            let gid = tx_events(&rpc, &x.0.to_string())
                                .iter()
                                .find(|e| e.len() >= 48 && e[..8] == placed_disc)
                                .map(|e| u64::from_le_bytes(e[40..48].try_into().unwrap()))
                                .expect("OrderPlaced event");
                            recs[x.5].joined = Some(gid);
                            let fee = if x.2 { 0 } else { buy_fee(x.3, l0.fee_bps) };
                            book.entry(gid).or_default().push((x.1, x.4, ModelOrder { sell: x.2, amount: x.3, fee }));
                        } else {
                            rejected += 1;
                            recs[x.5].stage = "onchain";
                            recs[x.5].code = error_name(&format!("{:?}", s.err));
                        }
                    }
                    _ => still.push(x),
                }
            }
            inflight = still;
            if !inflight.is_empty() {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        std::thread::sleep(Duration::from_millis(rng.range(100, 600)));
    }
    println!(
        "graduation glob reached after {:.0} s: {landed} orders landed in {} globs ({sent} sent, {rejected} rejected)",
        started.elapsed().as_secs_f64(),
        book.len()
    );

    // ── wait for the keeper: graduation and every delivery ──
    let wait_start = Instant::now();
    let lg = loop {
        let l = parse_launch_full(&rpc.get_account(&launch).unwrap().data);
        let open_orders = book
            .values()
            .flatten()
            .filter(|(u, n, _)| rpc.get_account(&order_pda(&launch, &users[*u].pubkey(), *n)).is_ok_and(|a| a.lamports > 0))
            .count();
        if l.status == 2 && open_orders == 0 {
            break l;
        }
        assert!(
            wait_start.elapsed() < Duration::from_secs(180),
            "keeper did not finish: status {}, {open_orders} orders undelivered (is the keeper running?)",
            l.status
        );
        std::thread::sleep(Duration::from_secs(1));
    };
    println!("keeper graduated the launch and delivered every order ({:.0} s after the last order)", wait_start.elapsed().as_secs_f64());

    // ── glob timings, from the GlobSettled events in the launch's history ──
    let settled_disc = event_disc("GlobSettled");
    let mut globs: BTreeMap<u64, (u64, u64, u32)> = BTreeMap::new();
    let mut sigs: Vec<String> = Vec::new();
    let mut before = None;
    loop {
        let cfg = solana_rpc_client::rpc_client::GetConfirmedSignaturesForAddress2Config {
            before,
            limit: Some(1000),
            commitment: Some(CommitmentConfig::confirmed()),
            ..Default::default()
        };
        let page = rpc.get_signatures_for_address_with_config(&launch, cfg).unwrap_or_default();
        if page.is_empty() {
            break;
        }
        before = page.last().and_then(|x| x.signature.parse().ok());
        sigs.extend(page.into_iter().filter(|x| x.err.is_none()).map(|x| x.signature));
    }
    for sig in &sigs {
        for e in tx_events(&rpc, sig) {
            if e.len() >= 68 && e[..8] == settled_disc {
                let g = |o: usize| u64::from_le_bytes(e[o..o + 8].try_into().unwrap());
                globs.insert(g(40), (g(48), g(56), u32::from_le_bytes(e[64..68].try_into().unwrap())));
            }
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    report(&recs, &globs, &state);

    // ── independent model ──
    let params = ClearParams { graduation_quote: l0.graduation_quote, band_bps: l0.band_bps };
    let mut curve = Curve { quote: l0.q0, base: l0.t0 };
    let mut tokens: BTreeMap<usize, i128> = BTreeMap::new();
    let (mut quote_dust, mut fees_charged, mut fees_refunded) = (0u64, 0u64, 0u64);
    let mut base_dust = 0i128;
    for os in book.values() {
        let b: u64 = os.iter().filter(|o| !o.2.sell).map(|o| o.2.amount).sum();
        let s: u64 = os.iter().filter(|o| o.2.sell).map(|o| o.2.amount).sum();
        let c = clear(curve, params, b, s).expect("clear");
        let (mut q_out, mut t_out) = (0u64, 0u64);
        for (u, _, o) in os {
            let t = tokens.entry(*u).or_default();
            if o.sell {
                let f = seller_fill(&c, o.amount, l0.fee_bps).unwrap();
                *t += f.base_refund as i128 - o.amount as i128;
                q_out += f.gross;
                t_out += f.base_refund;
                fees_charged += f.fee;
            } else {
                let f = buyer_fill(&c, o.amount, o.fee).unwrap();
                *t += f.tokens as i128;
                q_out += f.quote_refund;
                t_out += f.tokens;
                fees_charged += o.fee;
                fees_refunded += f.fee_refund;
            }
        }
        quote_dust += b - (c.curve_after.quote - c.curve_before.quote) - q_out;
        base_dust += s as i128 - (c.curve_after.base as i128 - c.curve_before.base as i128) - t_out as i128;
        curve = c.curve_after;
    }

    // ── exact checks ──
    let mut failures = 0;
    let mut check = |ok: bool, what: String| {
        println!("  [{}] {what}", if ok { "ok" } else { "FAIL" });
        if !ok {
            failures += 1;
        }
    };
    check((lg.curve_quote, lg.curve_base) == (curve.quote, curve.base), format!("final curve {:?} matches the model", (curve.quote, curve.base)));
    check(lg.curve_quote == lg.graduation_quote, "graduation glob landed exactly on the target".into());
    let mut wallets_ok = 0;
    for (u, t) in &tokens {
        let have = token_amount(&rpc, &ata(&users[*u].pubkey(), &TOKEN_2022, &mint)) as i128;
        if have == *t {
            wallets_ok += 1;
        } else {
            println!("    wallet {u}: chain {have}, model {t}");
        }
    }
    check(wallets_ok == tokens.len(), format!("{wallets_ok}/{} wallets hold exactly the modelled tokens", tokens.len()));
    let qv = pda(&[b"quote_vault", launch.as_ref()]);
    let fv = pda(&[b"fee_vault", launch.as_ref()]);
    check(rent_free(&rpc, &qv) == quote_dust, format!("trading vault holds only rounding dust ({quote_dust} lamports)"));
    // The graduation cut (SPEC 15.6): 5% on top of the pool's share, paid into the fee vault.
    let raise = lg.graduation_quote - lg.q0;
    let cut = raise - (raise as u128 * 10_000).div_ceil(10_500) as u64;
    let fee_expected = LAUNCH_FEE + fees_charged - fees_refunded + cut;
    check(rent_free(&rpc, &fv) == fee_expected, format!("fee vault = launch fee + fees charged - refunded + graduation cut = {fee_expected} lamports (chain {})", rent_free(&rpc, &fv)));
    check(lg.fees_reserved == 0 && lg.fees_accrued == fee_expected, format!("fee counters: all earned, none reserved (chain: {} earned, {} reserved)", lg.fees_accrued, lg.fees_reserved));
    let bv = pda(&[b"base_vault", launch.as_ref()]);
    check(token_amount(&rpc, &bv) as i128 == base_dust, format!("curve-sale vault holds only {base_dust} units of rounding dust"));
    check(
        lg.pool_quote_in + lg.pool_costs + cut == raise,
        format!("raise {} = pool {} + Raydium costs {} + graduation cut {}", raise, lg.pool_quote_in, lg.pool_costs, cut),
    );
    let rv = |m: &Pubkey| Pubkey::find_program_address(&[b"pool_vault", lg.amm_pool.as_ref(), m.as_ref()], &raydium.program).0;
    check(token_amount(&rpc, &rv(&NATIVE_MINT)) == lg.pool_quote_in, "Raydium SOL vault = pool_quote_in".into());
    check(token_amount(&rpc, &rv(&mint)) == lg.pool_base_in, "Raydium token vault = pool_base_in".into());
    let lp_mint = Pubkey::find_program_address(&[b"pool_lp_mint", lg.amm_pool.as_ref()], &raydium.program).0;
    let lp_supply = u64::from_le_bytes(rpc.get_account(&lp_mint).unwrap().data[36..44].try_into().unwrap());
    check(lp_supply == 0, "every LP token burned".into());

    // Fee sweep to ops.
    let ops0 = rpc.get_balance(&ops).unwrap_or(0);
    send(&rpc, &wallet, &[ix_sweep(&launch, &ops)], &[]).expect("sweep_fees");
    check(rpc.get_balance(&ops).unwrap() == ops0 + fee_expected && rent_free(&rpc, &fv) == 0, format!("sweep moved {fee_expected} lamports to ops"));

    // Creator allocation: half was burned at the start; the rest stays locked for the 3-day cliff
    // (claiming it can't be shown in a sim run; the LiteSVM tests cover the schedule).
    let vv = pda(&[b"vesting_vault", launch.as_ref()]);
    let claim = rpc.send_and_confirm_transaction(&Transaction::new_signed_with_payer(
        &[ix_claim_vested(&wallet.pubkey(), &launch, &mint)],
        Some(&wallet.pubkey()),
        &[&wallet],
        rpc.get_latest_blockhash().unwrap(),
    ));
    let refused = claim.as_ref().err().map(|e| error_name(&format!("{e:?}")) == "NothingVested").unwrap_or(false);
    check(
        token_amount(&rpc, &vv) == alloc_left && lg.creator_alloc == alloc_left && refused,
        format!("{burned} allocation burned; the other {alloc_left} is locked (claim refused in the cliff)"),
    );

    println!(
        "summary: {} wallets, {} globs with orders, {landed} orders ({} sell orders), raise {:.3} SOL -> pool {:.3} SOL + {:.1}M tokens, {} tokens burned",
        n_users,
        book.len(),
        book.values().flatten().filter(|o| o.2.sell).count(),
        raise as f64 / 1e9,
        lg.pool_quote_in as f64 / 1e9,
        lg.pool_base_in as f64 / 1e12,
        lg.burned_at_graduation
    );
    if failures > 0 {
        eprintln!("{failures} check(s) FAILED");
        std::process::exit(1);
    }
    println!("all checks passed");
}
