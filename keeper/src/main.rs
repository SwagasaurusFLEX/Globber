//! Globber claim-keeper (SPEC 5.1). Devnet and localnet only.
//!
//! Every pass it:
//!   1. settles any launch's current glob that has closed (`settle_glob`),
//!   2. graduates any launch whose graduation glob has settled (`graduate`),
//!   3. delivers every order in a settled glob (`claim`, several per transaction).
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

use solana_account_decoder_client_types::UiAccountEncoding;
use solana_commitment_config::CommitmentConfig;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::{read_keypair_file, Keypair};
use solana_pubkey::Pubkey;
use solana_rpc_client::rpc_client::RpcClient;
use solana_rpc_client_api::config::{RpcAccountInfoConfig, RpcProgramAccountsConfig};
use solana_rpc_client_api::filter::{Memcmp, RpcFilterType};
use solana_signer::Signer;
use solana_transaction::Transaction;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

const PROGRAM_ID: Pubkey = Pubkey::from_str_const("BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7");
const TOKEN_2022: Pubkey = Pubkey::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
const SPL_TOKEN: Pubkey = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const ATA_PROGRAM: Pubkey = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const SYSTEM_PROGRAM: Pubkey = Pubkey::from_str_const("11111111111111111111111111111111");
const SLOT_HASHES: Pubkey = Pubkey::from_str_const("SysvarS1otHashes111111111111111111111111111");
const RENT_SYSVAR: Pubkey = Pubkey::from_str_const("SysvarRent111111111111111111111111111111111");
const COMPUTE_BUDGET: Pubkey = Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
const NATIVE_MINT: Pubkey = Pubkey::from_str_const("So11111111111111111111111111111111111111112");

const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

/// Claims per transaction. Each claim adds three new accounts (owner, order, owner's token account);
/// five fit comfortably under the 1232-byte transaction limit.
const CLAIMS_PER_TX: usize = 5;

/// Raydium CPMM addresses for the cluster (must match the program's build: `--features devnet`).
struct Raydium {
    program: Pubkey,
    amm_config: Pubkey,
    fee_receiver: Pubkey,
}

fn raydium_for(devnet: bool) -> Raydium {
    if devnet {
        Raydium {
            program: Pubkey::from_str_const("DRaycpLY18LhpbydsBWbVJtxpNv9oXPgjRSfpF2bWpYb"),
            amm_config: Pubkey::from_str_const("5MxLgy9oPdTC3YgkiePHqr3EoCRD9uLVYRQS2ANAs7wy"),
            fee_receiver: Pubkey::from_str_const("3oE58BKVt8KuYkGxx8zBojugnymWmBiyafWgMrnb6eYy"),
        }
    } else {
        // Localnet with the mainnet Raydium program and accounts cloned in.
        Raydium {
            program: Pubkey::from_str_const("CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C"),
            amm_config: Pubkey::from_str_const("D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2"),
            fee_receiver: Pubkey::from_str_const("DNXgeM9EiiaAbaWvwjHj9fQQLAX5ZsfHyvmYUNRAdNC8"),
        }
    }
}

// ───────────── encoding helpers ─────────────

fn sha(data: &[&[u8]]) -> [u8; 32] {
    solana_sha256_hasher::hashv(data).to_bytes()
}
fn ix_disc(name: &str) -> Vec<u8> {
    sha(&[format!("global:{name}").as_bytes()])[..8].to_vec()
}
fn acc_disc(name: &str) -> [u8; 8] {
    sha(&[format!("account:{name}").as_bytes()])[..8].try_into().unwrap()
}
fn pda(seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, &PROGRAM_ID).0
}
fn ata(owner: &Pubkey, token_program: &Pubkey, mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[owner.as_ref(), token_program.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}
fn compute_limit(units: u32) -> Instruction {
    let mut data = vec![2u8];
    data.extend(units.to_le_bytes());
    Instruction::new_with_bytes(COMPUTE_BUDGET, &data, vec![])
}

struct Cur<'a>(&'a [u8], usize);
impl<'a> Cur<'a> {
    fn new(d: &'a [u8]) -> Self {
        Cur(d, 8)
    }
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.0[self.1..self.1 + n];
        self.1 += n;
        s
    }
    fn skip(&mut self, n: usize) {
        self.1 += n;
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn key(&mut self) -> Pubkey {
        Pubkey::try_from(self.take(32)).unwrap()
    }
}

// ───────────── accounts (field order from programs/globber/src/state.rs) ─────────────

struct LaunchView {
    mint: Pubkey,
    status: u8, // 0 Curve, 1 Graduating, 2 Graduated
    current_glob_id: u64,
    current_open_slot: u64,
    current_min_slots: u16,
    current_settled: bool,
}
fn parse_launch(d: &[u8]) -> LaunchView {
    let mut c = Cur::new(d);
    let mint = c.key();
    c.key(); // creator
    let status = c.u8();
    c.skip(2 + 2 + 2 + 2); // fee_bps, band_bps, glob_min, glob_max
    c.skip(8 * 13); // close_threshold .. curve_base
    let current_glob_id = c.u64();
    let current_open_slot = c.u64();
    let current_min_slots = c.u16();
    c.u16(); // current_max_slots
    let current_settled = c.u8() == 1;
    LaunchView { mint, status, current_glob_id, current_open_slot, current_min_slots, current_settled }
}

struct GlobView {
    settled: bool,
    opener: Pubkey,
}
fn parse_glob(d: &[u8]) -> GlobView {
    let mut c = Cur::new(d);
    c.key(); // launch
    c.skip(8 * 7); // glob_id .. fee_refund_reserved
    c.u32();
    c.u32();
    let settled = c.u8() == 1;
    c.u8(); // cap
    c.skip(8 * 2 + 16 * 2 + 8 * 2);
    let opener = c.key();
    GlobView { settled, opener }
}

struct OrderView {
    launch: Pubkey,
    glob_id: u64,
    owner: Pubkey,
}
fn parse_order(d: &[u8]) -> OrderView {
    let mut c = Cur::new(d);
    OrderView { launch: c.key(), glob_id: c.u64(), owner: c.key() }
}

// ───────────── instructions ─────────────

fn ix_settle(launch: &Pubkey, glob_id: u64) -> Instruction {
    let mut data = ix_disc("settle_glob");
    data.extend(glob_id.to_le_bytes());
    Instruction::new_with_bytes(PROGRAM_ID, &data, vec![
        AccountMeta::new(*launch, false),
        AccountMeta::new(pda(&[b"glob", launch.as_ref(), &glob_id.to_le_bytes()]), false),
        AccountMeta::new_readonly(SLOT_HASHES, false),
    ])
}

fn ix_claim(payer: &Pubkey, launch: &Pubkey, mint: &Pubkey, glob_id: u64, owner: &Pubkey, opener: &Pubkey) -> Instruction {
    let mut data = ix_disc("claim");
    data.extend(glob_id.to_le_bytes());
    let gid = glob_id.to_le_bytes();
    Instruction::new_with_bytes(PROGRAM_ID, &data, vec![
        AccountMeta::new_readonly(*payer, true),
        AccountMeta::new(*owner, false),
        AccountMeta::new(*launch, false),
        AccountMeta::new_readonly(*mint, false),
        AccountMeta::new(pda(&[b"glob", launch.as_ref(), &gid]), false),
        AccountMeta::new(pda(&[b"order", launch.as_ref(), &gid, owner.as_ref()]), false),
        AccountMeta::new(ata(owner, &TOKEN_2022, mint), false),
        AccountMeta::new(pda(&[b"base_vault", launch.as_ref()]), false),
        AccountMeta::new(pda(&[b"quote_vault", launch.as_ref()]), false),
        AccountMeta::new(pda(&[b"fee_vault", launch.as_ref()]), false),
        AccountMeta::new(*opener, false),
        AccountMeta::new_readonly(SLOT_HASHES, false),
        AccountMeta::new_readonly(TOKEN_2022, false),
    ])
}

fn ix_graduate(payer: &Pubkey, launch: &Pubkey, mint: &Pubkey, r: &Raydium) -> Instruction {
    let rpda = |seeds: &[&[u8]]| Pubkey::find_program_address(seeds, &r.program).0;
    let pool_authority = pda(&[b"pool_authority", launch.as_ref()]);
    let amm_pool = pda(&[b"amm_pool", launch.as_ref()]);
    let lp_mint = rpda(&[b"pool_lp_mint", amm_pool.as_ref()]);
    let (m0, m1) = if NATIVE_MINT.as_ref() < mint.as_ref() { (NATIVE_MINT, *mint) } else { (*mint, NATIVE_MINT) };
    Instruction::new_with_bytes(PROGRAM_ID, &ix_disc("graduate"), vec![
        AccountMeta::new(*payer, true),
        AccountMeta::new(*launch, false),
        AccountMeta::new(*mint, false),
        AccountMeta::new(pda(&[b"quote_vault", launch.as_ref()]), false),
        AccountMeta::new(pda(&[b"base_vault", launch.as_ref()]), false),
        AccountMeta::new(pda(&[b"pool_vault", launch.as_ref()]), false),
        AccountMeta::new(pool_authority, false),
        AccountMeta::new(pda(&[b"grad_wsol", launch.as_ref()]), false),
        AccountMeta::new_readonly(NATIVE_MINT, false),
        AccountMeta::new_readonly(r.amm_config, false),
        AccountMeta::new_readonly(rpda(&[b"vault_and_lp_mint_auth_seed"]), false),
        AccountMeta::new(amm_pool, false),
        AccountMeta::new(lp_mint, false),
        AccountMeta::new(ata(&pool_authority, &SPL_TOKEN, &lp_mint), false),
        AccountMeta::new(rpda(&[b"pool_vault", amm_pool.as_ref(), m0.as_ref()]), false),
        AccountMeta::new(rpda(&[b"pool_vault", amm_pool.as_ref(), m1.as_ref()]), false),
        AccountMeta::new(r.fee_receiver, false),
        AccountMeta::new(rpda(&[b"observation", amm_pool.as_ref()]), false),
        AccountMeta::new_readonly(SPL_TOKEN, false),
        AccountMeta::new_readonly(TOKEN_2022, false),
        AccountMeta::new_readonly(ATA_PROGRAM, false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
        AccountMeta::new_readonly(RENT_SYSVAR, false),
        AccountMeta::new_readonly(r.program, false),
    ])
}

// ───────────── the keeper ─────────────

struct Keeper {
    rpc: RpcClient,
    wallet: Keypair,
    raydium: Raydium,
}

impl Keeper {
    fn program_accounts(&self, name: &str) -> Vec<(Pubkey, Vec<u8>)> {
        let config = RpcProgramAccountsConfig {
            filters: Some(vec![RpcFilterType::Memcmp(Memcmp::new_raw_bytes(0, acc_disc(name).to_vec()))]),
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
    fn send(&self, what: &str, ixs: &[Instruction], cu: u32) -> bool {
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
        match self.rpc.send_and_confirm_transaction(&tx) {
            Ok(sig) => {
                println!("{what}: ok {sig}");
                true
            }
            Err(e) => {
                let msg = e.to_string();
                // Expected races: the glob hasn't closed yet, or someone else got there first.
                if !msg.contains("GlobStillOpen") {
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
        let launches: BTreeMap<Pubkey, LaunchView> =
            self.program_accounts("Launch").into_iter().map(|(k, d)| (k, parse_launch(&d))).collect();

        // 1-2. Settle closed globs; graduate settled graduation globs.
        for (key, l) in &launches {
            if l.status <= 1 && !l.current_settled {
                // Closing is possible from slot open + min - 1; settlement needs a later slot.
                if slot >= l.current_open_slot + l.current_min_slots as u64 {
                    self.send(&format!("settle {key} glob {}", l.current_glob_id), &[ix_settle(key, l.current_glob_id)], 200_000);
                }
            } else if l.status == 1 && l.current_settled {
                self.send(&format!("graduate {key}"), &[ix_graduate(&self.wallet.pubkey(), key, &l.mint, &self.raydium)], 400_000);
            }
        }

        // 3. Deliver every order whose glob has settled.
        let orders: Vec<OrderView> = self.program_accounts("Order").into_iter().map(|(_, d)| parse_order(&d)).collect();
        let glob_keys: Vec<(Pubkey, u64)> = orders
            .iter()
            .map(|o| (o.launch, o.glob_id))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let mut globs: BTreeMap<(Pubkey, u64), GlobView> = BTreeMap::new();
        for chunk in glob_keys.chunks(100) {
            let addrs: Vec<Pubkey> = chunk.iter().map(|(l, g)| pda(&[b"glob", l.as_ref(), &g.to_le_bytes()])).collect();
            if let Ok(accs) = self.rpc.get_multiple_accounts(&addrs) {
                for (k, a) in chunk.iter().zip(accs) {
                    if let Some(a) = a {
                        globs.insert(*k, parse_glob(&a.data));
                    }
                }
            }
        }
        let mut batch: BTreeMap<(Pubkey, u64), Vec<Instruction>> = BTreeMap::new();
        for o in &orders {
            let (Some(g), Some(l)) = (globs.get(&(o.launch, o.glob_id)), launches.get(&o.launch)) else { continue };
            if !g.settled {
                continue;
            }
            batch
                .entry((o.launch, o.glob_id))
                .or_default()
                .push(ix_claim(&self.wallet.pubkey(), &o.launch, &l.mint, o.glob_id, &o.owner, &g.opener));
        }
        for ((launch, gid), ixs) in batch {
            for chunk in ixs.chunks(CLAIMS_PER_TX) {
                self.send(&format!("claim {} order(s) {launch} glob {gid}", chunk.len()), chunk, 1_000_000);
            }
        }
    }
}

/// Read `json_rpc_url` and `keypair_path` from a Solana CLI config file (a flat YAML map).
fn read_cli_config(path: &str) -> (String, String) {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("reading {path}: {e}"));
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(&format!("{name}:")).map(|v| v.trim().trim_matches(['"', '\'']).to_string()))
            .unwrap_or_else(|| panic!("{path} has no {name}"))
    };
    (field("json_rpc_url"), field("keypair_path"))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let home = std::env::var("HOME").expect("HOME");
    let config = arg("--config").unwrap_or(format!("{home}/globber/keys/solana-cli.yml"));
    let once = args.iter().any(|a| a == "--once");
    let interval = arg("--interval-ms").map(|v| v.parse().expect("--interval-ms")).unwrap_or(400u64);

    let (url, keypair_path) = read_cli_config(&config);
    let keypair_path = keypair_path.replace('~', &home);
    let wallet = read_keypair_file(&keypair_path).unwrap_or_else(|e| panic!("reading keypair {keypair_path}: {e}"));
    let rpc = RpcClient::new_with_commitment(url.clone(), CommitmentConfig::confirmed());

    // Ground rule: print the cluster and signer before any transaction; never touch mainnet.
    let genesis = rpc.get_genesis_hash().expect("getGenesisHash").to_string();
    println!("cluster: {url} (genesis {genesis})");
    println!("signer:  {}", wallet.pubkey());
    if genesis == MAINNET_GENESIS || url.contains("mainnet") {
        eprintln!("refusing to run against mainnet");
        std::process::exit(1);
    }
    let devnet = genesis == DEVNET_GENESIS;
    println!("balance: {} SOL", rpc.get_balance(&wallet.pubkey()).unwrap_or(0) as f64 / 1e9);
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
