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
//!            [--allow-devnet]
//! Wallets and the mint keypair are saved under --state so any SOL left in them can be recovered.

use globber_keeper::*;
use globber_math::{buy_fee, buyer_fill, clear, seller_fill, ClearParams, Curve};
use solana_commitment_config::CommitmentConfig;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::{read_keypair_file, Keypair};
use solana_pubkey::Pubkey;
use solana_rpc_client::rpc_client::RpcClient;
use solana_signer::Signer;
use solana_transaction::Transaction;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const SOL: u64 = 1_000_000_000;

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

    // ── config ──
    let config_pda = pda(&[b"config"]);
    let ops = match rpc.get_account(&config_pda) {
        Ok(a) => Pubkey::try_from(&a.data[40..72]).unwrap(),
        Err(_) => {
            let ops = load_or_create(&format!("{state}/ops.json")).pubkey();
            let p = ConfigParams {
                ops,
                fee_bps: 50,
                min_multiple_bps: 15_000,
                max_multiple_bps: 600_000,
                glob_min_slots: 2,
                glob_max_slots: 6,
                close_threshold: 1 << 63,
                opening_glob_slots: 25,
                min_order_quote: SOL / 100,
                max_creator_alloc_bps: 1_000,
                min_band_bps: 200,
                max_band_bps: 5_000,
            };
            send(&rpc, &wallet, &[ix_initialize_config(&wallet.pubkey(), &p)], &[]).expect("initialize_config");
            println!("config initialized; ops account {ops}");
            ops
        }
    };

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

    // ── launch: 1B supply, 3x curve, 5% creator allocation (cliff 20 slots, then 100 slots linear) ──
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
        vest_cliff_slots: 20,
        vest_duration_slots: 100,
        band_bps: 0,
    };
    send(&rpc, &wallet, &[ix_create_launch(&wallet.pubkey(), &mint, &lp)], &[&mint_kp]).expect("create_launch");
    std::fs::write(format!("{state}/last-launch.txt"), format!("mint {mint}\nlaunch {launch}\n")).unwrap();
    let l0 = parse_launch_full(&rpc.get_account(&launch).unwrap().data);
    println!("launch {launch} (mint {mint}); target {} SOL", target as f64 / 1e9);

    // ── trading ──
    let started = Instant::now();
    let mut book: BTreeMap<u64, BTreeMap<usize, ModelOrder>> = BTreeMap::new();
    let (mut sent, mut landed, mut rejected) = (0u32, 0u32, 0u32);
    loop {
        let l = parse_launch_full(&rpc.get_account(&launch).unwrap().data);
        if l.status != 0 {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(1800), "did not graduate within 30 minutes");
        // Target the open glob, or the next one if the open one has settled (or turns out closed).
        let gid = if l.current_settled { l.current_glob_id + 1 } else { l.current_glob_id };
        let with_prev = gid > l.current_glob_id && !l.current_settled;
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
            let existing = book.get(&gid).and_then(|g| g.get(&u)).map(|o| o.sell);
            let sell = match existing {
                Some(s) => s,
                None => held > 0 && rng.next() % 4 == 0,
            };
            if sell && held == 0 {
                continue;
            }
            // Sells take 5-35% of a holding, so the launch trends toward graduation instead of a random walk.
            let amount = if sell { rng.range(held / 20 + 1, held * 7 / 20 + 1) } else { rng.range(SOL / 20, max_buy) };
            let ix = ix_place(&user.pubkey(), &launch, &mint, gid, sell, amount, with_prev);
            let tx = Transaction::new_signed_with_payer(&[compute_limit(400_000), ix], Some(&user.pubkey()), &[user], bh);
            sent += 1;
            match rpc.send_transaction(&tx) {
                Ok(sig) => inflight.push((sig, u, sell, amount)),
                Err(_) => rejected += 1, // preflight: stale glob, graduated, too small... not placed
            }
        }
        // Wait for each to be confirmed or failed; record only orders that landed.
        let deadline = Instant::now() + Duration::from_secs(60);
        while !inflight.is_empty() {
            assert!(Instant::now() < deadline, "transactions neither confirmed nor failed within 60 s");
            let sigs: Vec<_> = inflight.iter().map(|x| x.0).collect();
            let statuses = rpc.get_signature_statuses(&sigs).unwrap().value;
            let mut still = Vec::new();
            for (x, st) in inflight.into_iter().zip(statuses) {
                match st {
                    Some(s) if s.satisfies_commitment(CommitmentConfig::confirmed()) => {
                        if s.err.is_none() {
                            landed += 1;
                            let fee = if x.2 { 0 } else { buy_fee(x.3, l0.fee_bps) };
                            let o = book.entry(gid).or_default().entry(x.1).or_insert(ModelOrder { sell: x.2, amount: 0, fee: 0 });
                            o.amount += x.3;
                            o.fee += fee;
                        } else {
                            rejected += 1;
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
        "graduation glob reached after {:.0} s: {landed} orders landed in {} globs ({sent} sent, {rejected} rejected as stale or late)",
        started.elapsed().as_secs_f64(),
        book.len()
    );

    // ── wait for the keeper: graduation and every delivery ──
    let order_disc = sha(&[b"account:Order"]);
    let wait_start = Instant::now();
    let lg = loop {
        let l = parse_launch_full(&rpc.get_account(&launch).unwrap().data);
        let open_orders = book
            .iter()
            .flat_map(|(g, os)| os.keys().map(move |u| (*g, *u)))
            .filter(|(g, u)| {
                let o = pda(&[b"order", launch.as_ref(), &g.to_le_bytes(), users[*u].pubkey().as_ref()]);
                rpc.get_account(&o).map(|a| a.data.len() >= 8 && a.data[..8] == order_disc[..8]).unwrap_or(false)
            })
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

    // ── independent model ──
    let params = ClearParams { graduation_quote: l0.graduation_quote, band_bps: l0.band_bps };
    let mut curve = Curve { quote: l0.q0, base: l0.t0 };
    let mut tokens: BTreeMap<usize, i128> = BTreeMap::new();
    let (mut quote_dust, mut fees_charged, mut fees_refunded) = (0u64, 0u64, 0u64);
    let mut base_dust = 0i128;
    for os in book.values() {
        let b: u64 = os.values().filter(|o| !o.sell).map(|o| o.amount).sum();
        let s: u64 = os.values().filter(|o| o.sell).map(|o| o.amount).sum();
        let c = clear(curve, params, b, s).expect("clear");
        let (mut q_out, mut t_out) = (0u64, 0u64);
        for (u, o) in os {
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
    let fee_expected = fees_charged - fees_refunded;
    check(rent_free(&rpc, &fv) == fee_expected, format!("fee vault = fees charged - refunded = {fee_expected} lamports"));
    check(lg.fees_reserved == 0 && lg.fees_accrued == fee_expected, "fee counters: all earned, none reserved".into());
    let bv = pda(&[b"base_vault", launch.as_ref()]);
    check(token_amount(&rpc, &bv) as i128 == base_dust, format!("curve-sale vault holds only {base_dust} units of rounding dust"));
    let raise = lg.graduation_quote - lg.q0;
    check(lg.pool_quote_in + lg.pool_costs == raise, format!("raise {} = pool {} + Raydium costs {}", raise, lg.pool_quote_in, lg.pool_costs));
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

    // Creator vesting: fully vested at graduated_slot + 20 + 100.
    let end = lg.graduated_slot + 20 + 100;
    while rpc.get_slot().unwrap() <= end {
        std::thread::sleep(Duration::from_millis(400));
    }
    send(&rpc, &wallet, &[ix_claim_vested(&wallet.pubkey(), &launch, &mint)], &[]).expect("claim_vested");
    check(token_amount(&rpc, &ata(&wallet.pubkey(), &TOKEN_2022, &mint)) == l0.creator_alloc, format!("creator claimed the full {} allocation", l0.creator_alloc));

    println!(
        "summary: {} wallets, {} globs with orders, {landed} orders ({} sell orders), raise {:.3} SOL -> pool {:.3} SOL + {:.1}M tokens, {} tokens burned",
        n_users,
        book.len(),
        book.values().flat_map(|g| g.values()).filter(|o| o.sell).count(),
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
