//! Shared client code for the keeper and the simulation: addresses, account parsers, instruction
//! builders and the cluster safety check. Field orders follow programs/globber/src/state.rs.

use solana_commitment_config::CommitmentConfig;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::{read_keypair_file, Keypair};
use solana_pubkey::Pubkey;
use solana_rpc_client::rpc_client::RpcClient;
use solana_signer::Signer;

pub const PROGRAM_ID: Pubkey = Pubkey::from_str_const("BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7");
pub const TOKEN_2022: Pubkey = Pubkey::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
pub const SPL_TOKEN: Pubkey = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const ATA_PROGRAM: Pubkey = Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
pub const SYSTEM_PROGRAM: Pubkey = Pubkey::from_str_const("11111111111111111111111111111111");
pub const SLOT_HASHES: Pubkey = Pubkey::from_str_const("SysvarS1otHashes111111111111111111111111111");
pub const RENT_SYSVAR: Pubkey = Pubkey::from_str_const("SysvarRent111111111111111111111111111111111");
pub const COMPUTE_BUDGET: Pubkey = Pubkey::from_str_const("ComputeBudget111111111111111111111111111111");
pub const NATIVE_MINT: Pubkey = Pubkey::from_str_const("So11111111111111111111111111111111111111112");

pub const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";

/// Claims per transaction. Each claim adds three new accounts (owner, order, owner's token account);
/// five fit comfortably under the 1232-byte transaction limit.
pub const CLAIMS_PER_TX: usize = 5;

/// Raydium CPMM addresses for the cluster (must match the program's build: `--features devnet`).
pub struct Raydium {
    pub program: Pubkey,
    pub amm_config: Pubkey,
    pub fee_receiver: Pubkey,
}

pub fn raydium_for(devnet: bool) -> Raydium {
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

pub fn sha(data: &[&[u8]]) -> [u8; 32] {
    solana_sha256_hasher::hashv(data).to_bytes()
}
pub fn ix_disc(name: &str) -> Vec<u8> {
    sha(&[format!("global:{name}").as_bytes()])[..8].to_vec()
}
pub fn acc_disc(name: &str) -> [u8; 8] {
    sha(&[format!("account:{name}").as_bytes()])[..8].try_into().unwrap()
}
pub fn pda(seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, &PROGRAM_ID).0
}
pub fn ata(owner: &Pubkey, token_program: &Pubkey, mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[owner.as_ref(), token_program.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}
pub fn compute_limit(units: u32) -> Instruction {
    let mut data = vec![2u8];
    data.extend(units.to_le_bytes());
    Instruction::new_with_bytes(COMPUTE_BUDGET, &data, vec![])
}

pub struct Cur<'a>(pub &'a [u8], pub usize);
impl<'a> Cur<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Cur(d, 8)
    }
    pub fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.0[self.1..self.1 + n];
        self.1 += n;
        s
    }
    pub fn skip(&mut self, n: usize) {
        self.1 += n;
    }
    pub fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    pub fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    pub fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    pub fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    pub fn key(&mut self) -> Pubkey {
        Pubkey::try_from(self.take(32)).unwrap()
    }
}

// ───────────── accounts (field order from programs/globber/src/state.rs) ─────────────

pub struct LaunchView {
    pub mint: Pubkey,
    pub status: u8, // 0 Curve, 1 Graduating, 2 Graduated
    pub current_glob_id: u64,
    pub current_open_slot: u64,
    pub current_min_slots: u16,
    pub current_settled: bool,
}
pub fn parse_launch(d: &[u8]) -> LaunchView {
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

pub struct GlobView {
    pub settled: bool,
    pub opener: Pubkey,
}
pub fn parse_glob(d: &[u8]) -> GlobView {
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

pub struct OrderView {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub owner: Pubkey,
}
pub fn parse_order(d: &[u8]) -> OrderView {
    let mut c = Cur::new(d);
    OrderView { launch: c.key(), glob_id: c.u64(), owner: c.key() }
}

// ───────────── instructions ─────────────

pub fn ix_settle(launch: &Pubkey, glob_id: u64) -> Instruction {
    let mut data = ix_disc("settle_glob");
    data.extend(glob_id.to_le_bytes());
    Instruction::new_with_bytes(PROGRAM_ID, &data, vec![
        AccountMeta::new(*launch, false),
        AccountMeta::new(pda(&[b"glob", launch.as_ref(), &glob_id.to_le_bytes()]), false),
        AccountMeta::new_readonly(SLOT_HASHES, false),
    ])
}

pub fn ix_claim(payer: &Pubkey, launch: &Pubkey, mint: &Pubkey, glob_id: u64, owner: &Pubkey, opener: &Pubkey) -> Instruction {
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

pub fn ix_graduate(payer: &Pubkey, launch: &Pubkey, mint: &Pubkey, r: &Raydium) -> Instruction {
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

/// Read `json_rpc_url` and `keypair_path` from a Solana CLI config file (a flat YAML map).
pub fn read_cli_config(path: &str) -> (String, String) {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("reading {path}: {e}"));
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(&format!("{name}:")).map(|v| v.trim().trim_matches(['"', '\'']).to_string()))
            .unwrap_or_else(|| panic!("{path} has no {name}"))
    };
    (field("json_rpc_url"), field("keypair_path"))
}


/// Connect using a Solana CLI config. Prints the cluster, signer and balance before anything else, and
/// exits if the cluster is mainnet (checked by genesis hash). Returns (client, wallet, is_devnet).
pub fn connect(config: &str) -> (RpcClient, Keypair, bool) {
    let home = std::env::var("HOME").expect("HOME");
    let (url, keypair_path) = read_cli_config(config);
    let keypair_path = keypair_path.replace('~', &home);
    let wallet = read_keypair_file(&keypair_path).unwrap_or_else(|e| panic!("reading keypair {keypair_path}: {e}"));
    let rpc = RpcClient::new_with_commitment(url.clone(), CommitmentConfig::confirmed());
    let genesis = rpc.get_genesis_hash().expect("getGenesisHash").to_string();
    println!("cluster: {url} (genesis {genesis})");
    println!("signer:  {}", wallet.pubkey());
    if genesis == MAINNET_GENESIS || url.contains("mainnet") {
        eprintln!("refusing to run against mainnet");
        std::process::exit(1);
    }
    println!("balance: {} SOL", rpc.get_balance(&wallet.pubkey()).unwrap_or(0) as f64 / 1e9);
    let devnet = genesis == DEVNET_GENESIS;
    (rpc, wallet, devnet)
}

pub fn default_config() -> String {
    format!("{}/globber/keys/solana-cli.yml", std::env::var("HOME").expect("HOME"))
}

// ───────────── more instructions (used by the simulation) ─────────────

pub const LOADER_V3: Pubkey = Pubkey::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");

pub struct Enc(pub Vec<u8>);
impl Enc {
    pub fn new(name: &str) -> Self {
        Enc(ix_disc(name))
    }
    pub fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    pub fn u16(mut self, v: u16) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn u32(mut self, v: u32) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn u64(mut self, v: u64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    pub fn key(mut self, k: &Pubkey) -> Self {
        self.0.extend(k.as_ref());
        self
    }
    pub fn str(mut self, s: &str) -> Self {
        self.0.extend((s.len() as u32).to_le_bytes());
        self.0.extend(s.as_bytes());
        self
    }
}

pub struct ConfigParams {
    pub ops: Pubkey,
    pub fee_bps: u16,
    pub min_multiple_bps: u32,
    pub max_multiple_bps: u32,
    pub glob_min_slots: u16,
    pub glob_max_slots: u16,
    pub close_threshold: u64,
    pub opening_glob_slots: u16,
    pub min_order_quote: u64,
    pub max_creator_alloc_bps: u16,
    pub min_band_bps: u16,
    pub max_band_bps: u16,
}

pub fn ix_initialize_config(admin: &Pubkey, p: &ConfigParams) -> Instruction {
    let data = Enc::new("initialize_config")
        .key(&p.ops)
        .u16(p.fee_bps)
        .u32(p.min_multiple_bps)
        .u32(p.max_multiple_bps)
        .u16(p.glob_min_slots)
        .u16(p.glob_max_slots)
        .u64(p.close_threshold)
        .u16(p.opening_glob_slots)
        .u64(p.min_order_quote)
        .u16(p.max_creator_alloc_bps)
        .u16(p.min_band_bps)
        .u16(p.max_band_bps)
        .0;
    let program_data = Pubkey::find_program_address(&[PROGRAM_ID.as_ref()], &LOADER_V3).0;
    Instruction::new_with_bytes(PROGRAM_ID, &data, vec![
        AccountMeta::new(*admin, true),
        AccountMeta::new(pda(&[b"config"]), false),
        AccountMeta::new_readonly(PROGRAM_ID, false),
        AccountMeta::new_readonly(program_data, false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
    ])
}

pub struct LaunchParams<'a> {
    pub name: &'a str,
    pub symbol: &'a str,
    pub uri: &'a str,
    pub total_supply: u64,
    pub graduation_target: u64,
    pub price_multiple_bps: u32,
    pub creator_alloc_bps: u16,
    pub vest_cliff_slots: u64,
    pub vest_duration_slots: u64,
    pub band_bps: u16,
}

pub fn launch_pda(mint: &Pubkey) -> Pubkey {
    pda(&[b"launch", mint.as_ref()])
}

pub fn ix_create_launch(creator: &Pubkey, mint: &Pubkey, p: &LaunchParams) -> Instruction {
    let launch = launch_pda(mint);
    let l = launch.as_ref();
    let data = Enc::new("create_launch")
        .str(p.name)
        .str(p.symbol)
        .str(p.uri)
        .u64(p.total_supply)
        .u64(p.graduation_target)
        .u32(p.price_multiple_bps)
        .u16(p.creator_alloc_bps)
        .u64(p.vest_cliff_slots)
        .u64(p.vest_duration_slots)
        .u16(p.band_bps)
        .0;
    Instruction::new_with_bytes(PROGRAM_ID, &data, vec![
        AccountMeta::new(*creator, true),
        AccountMeta::new_readonly(pda(&[b"config"]), false),
        AccountMeta::new(*mint, true),
        AccountMeta::new(launch, false),
        AccountMeta::new(pda(&[b"quote_vault", l]), false),
        AccountMeta::new(pda(&[b"fee_vault", l]), false),
        AccountMeta::new(pda(&[b"base_vault", l]), false),
        AccountMeta::new_readonly(pda(&[b"pool_authority", l]), false),
        AccountMeta::new(pda(&[b"pool_vault", l]), false),
        AccountMeta::new(pda(&[b"vesting_vault", l]), false),
        AccountMeta::new(pda(&[b"glob", l, &0u64.to_le_bytes()]), false),
        AccountMeta::new_readonly(TOKEN_2022, false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
    ])
}

/// `place_order`. `with_prev` passes glob `glob_id - 1` so this order can settle it first.
pub fn ix_place(user: &Pubkey, launch: &Pubkey, mint: &Pubkey, glob_id: u64, sell: bool, amount: u64, with_prev: bool) -> Instruction {
    let l = launch.as_ref();
    let gid = glob_id.to_le_bytes();
    let data = Enc::new("place_order").u64(glob_id).u8(sell as u8).u64(amount).u8(0).0;
    let prev = if with_prev {
        AccountMeta::new(pda(&[b"glob", l, &(glob_id - 1).to_le_bytes()]), false)
    } else {
        AccountMeta::new_readonly(PROGRAM_ID, false) // Anchor's "None" for an optional account
    };
    Instruction::new_with_bytes(PROGRAM_ID, &data, vec![
        AccountMeta::new(*user, true),
        AccountMeta::new(*launch, false),
        AccountMeta::new_readonly(*mint, false),
        AccountMeta::new(pda(&[b"glob", l, &gid]), false),
        prev,
        AccountMeta::new(pda(&[b"order", l, &gid, user.as_ref()]), false),
        AccountMeta::new(ata(user, &TOKEN_2022, mint), false),
        AccountMeta::new(pda(&[b"base_vault", l]), false),
        AccountMeta::new(pda(&[b"quote_vault", l]), false),
        AccountMeta::new(pda(&[b"fee_vault", l]), false),
        AccountMeta::new_readonly(SLOT_HASHES, false),
        AccountMeta::new_readonly(TOKEN_2022, false),
        AccountMeta::new_readonly(ATA_PROGRAM, false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
    ])
}

pub fn ix_sweep(launch: &Pubkey, ops: &Pubkey) -> Instruction {
    Instruction::new_with_bytes(PROGRAM_ID, &ix_disc("sweep_fees"), vec![
        AccountMeta::new_readonly(pda(&[b"config"]), false),
        AccountMeta::new(*launch, false),
        AccountMeta::new(pda(&[b"fee_vault", launch.as_ref()]), false),
        AccountMeta::new(*ops, false),
    ])
}

pub fn ix_claim_vested(creator: &Pubkey, launch: &Pubkey, mint: &Pubkey) -> Instruction {
    Instruction::new_with_bytes(PROGRAM_ID, &ix_disc("claim_vested"), vec![
        AccountMeta::new(*creator, true),
        AccountMeta::new(*launch, false),
        AccountMeta::new_readonly(*mint, false),
        AccountMeta::new(pda(&[b"vesting_vault", launch.as_ref()]), false),
        AccountMeta::new(ata(creator, &TOKEN_2022, mint), false),
        AccountMeta::new_readonly(TOKEN_2022, false),
        AccountMeta::new_readonly(ATA_PROGRAM, false),
        AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
    ])
}

/// Every Launch field the simulation checks.
#[derive(Debug, Clone)]
pub struct LaunchFull {
    pub status: u8,
    pub fee_bps: u16,
    pub band_bps: u16,
    pub creator_alloc: u64,
    pub q0: u64,
    pub t0: u64,
    pub graduation_quote: u64,
    pub base_vault_amount: u64,
    pub pool_reserve_amount: u64,
    pub curve_quote: u64,
    pub curve_base: u64,
    pub current_glob_id: u64,
    pub current_settled: bool,
    pub graduated_slot: u64,
    pub fees_accrued: u64,
    pub fees_reserved: u64,
    pub creator_claimed: u64,
    pub amm_pool: Pubkey,
    pub pool_quote_in: u64,
    pub pool_base_in: u64,
    pub pool_costs: u64,
    pub burned_at_graduation: u64,
}
pub fn parse_launch_full(d: &[u8]) -> LaunchFull {
    let mut c = Cur::new(d);
    c.key();
    c.key();
    let status = c.u8();
    let fee_bps = c.u16();
    let band_bps = c.u16();
    c.u16();
    c.u16();
    c.u64(); // close_threshold
    c.u64(); // min_order_quote
    c.u64(); // total_supply
    let creator_alloc = c.u64();
    let q0 = c.u64();
    let t0 = c.u64();
    let graduation_quote = c.u64();
    let base_vault_amount = c.u64();
    let pool_reserve_amount = c.u64();
    c.u64();
    c.u64();
    let curve_quote = c.u64();
    let curve_base = c.u64();
    let current_glob_id = c.u64();
    c.u64();
    c.u16();
    c.u16();
    let current_settled = c.u8() == 1;
    c.u64(); // created_slot
    let graduated_slot = c.u64();
    let fees_accrued = c.u64();
    let fees_reserved = c.u64();
    let creator_claimed = c.u64();
    c.skip(4); // bumps
    let amm_pool = c.key();
    LaunchFull {
        status, fee_bps, band_bps, creator_alloc, q0, t0, graduation_quote, base_vault_amount, pool_reserve_amount,
        curve_quote, curve_base, current_glob_id, current_settled, graduated_slot, fees_accrued, fees_reserved,
        creator_claimed, amm_pool, pool_quote_in: c.u64(), pool_base_in: c.u64(), pool_costs: c.u64(),
        burned_at_graduation: c.u64(),
    }
}

/// Token amount of an SPL / Token-2022 account (0 if missing).
pub fn token_amount(rpc: &RpcClient, account: &Pubkey) -> u64 {
    rpc.get_account(account).map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap())).unwrap_or(0)
}
