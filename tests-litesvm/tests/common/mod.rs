//! Test harness: drives the compiled `globber.so` in LiteSVM with hand-encoded Anchor instructions,
//! and keeps an independent model of what every vault must hold.

#![allow(dead_code)]

use globber_math::{buy_fee, buyer_fill, clear, seller_fill, ClearParams, Clearing, Curve};
use litesvm::LiteSVM;
use solana_account::Account;
use solana_address::Address;
use solana_clock::Clock;
use solana_hash::Hash;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::Message;
use solana_signer::Signer;
use solana_slot_hashes::SlotHashes;
use solana_transaction::Transaction;
use std::collections::BTreeMap;
use std::str::FromStr;

pub const SOL: u64 = 1_000_000_000;

pub fn addr(s: &str) -> Address {
    Address::from_str(s).unwrap()
}
pub fn program_id() -> Address {
    addr("BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7")
}
pub fn token_2022() -> Address {
    addr("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb")
}
pub fn ata_program() -> Address {
    addr("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL")
}
pub fn system_program() -> Address {
    addr("11111111111111111111111111111111")
}
pub fn slot_hashes_id() -> Address {
    addr("SysvarS1otHashes111111111111111111111111111")
}
pub fn loader_v3() -> Address {
    addr("BPFLoaderUpgradeab1e11111111111111111111111")
}
pub fn compute_budget() -> Address {
    addr("ComputeBudget111111111111111111111111111111")
}
pub fn spl_token() -> Address {
    addr("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA")
}
pub fn rent_sysvar() -> Address {
    addr("SysvarRent111111111111111111111111111111111")
}
pub fn native_mint() -> Address {
    addr("So11111111111111111111111111111111111111112")
}
// Raydium CPMM, mainnet addresses (the program is the real one, dumped from mainnet).
pub fn cpmm() -> Address {
    addr("CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C")
}
pub fn amm_config() -> Address {
    addr("D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2")
}
pub fn create_pool_fee_receiver() -> Address {
    addr("DNXgeM9EiiaAbaWvwjHj9fQQLAX5ZsfHyvmYUNRAdNC8")
}
pub fn cpmm_pda(seeds: &[&[u8]]) -> Address {
    Address::find_program_address(seeds, &cpmm()).0
}
fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

pub fn pda(seeds: &[&[u8]]) -> Address {
    Address::find_program_address(seeds, &program_id()).0
}
pub fn sha(data: &[&[u8]]) -> [u8; 32] {
    solana_sha256_hasher::hashv(data).to_bytes()
}
fn disc(name: &str) -> Vec<u8> {
    sha(&[format!("global:{name}").as_bytes()])[..8].to_vec()
}

// ───────────── borsh encoding helpers ─────────────
#[derive(Default)]
pub struct Enc(pub Vec<u8>);
impl Enc {
    pub fn u8(mut self, v: u8) -> Self { self.0.push(v); self }
    pub fn u16(mut self, v: u16) -> Self { self.0.extend(v.to_le_bytes()); self }
    pub fn u32(mut self, v: u32) -> Self { self.0.extend(v.to_le_bytes()); self }
    pub fn u64(mut self, v: u64) -> Self { self.0.extend(v.to_le_bytes()); self }
    pub fn key(mut self, k: &Address) -> Self { self.0.extend(k.as_ref()); self }
    pub fn str(mut self, s: &str) -> Self { self.0.extend((s.len() as u32).to_le_bytes()); self.0.extend(s.as_bytes()); self }
}

// ───────────── account decoding ─────────────
pub struct Cur<'a>(pub &'a [u8], pub usize);
impl<'a> Cur<'a> {
    pub fn new(d: &'a [u8]) -> Self { Cur(d, 8) }
    fn take(&mut self, n: usize) -> &'a [u8] { let s = &self.0[self.1..self.1 + n]; self.1 += n; s }
    pub fn u8(&mut self) -> u8 { self.take(1)[0] }
    pub fn u16(&mut self) -> u16 { u16::from_le_bytes(self.take(2).try_into().unwrap()) }
    pub fn u32(&mut self) -> u32 { u32::from_le_bytes(self.take(4).try_into().unwrap()) }
    pub fn u64(&mut self) -> u64 { u64::from_le_bytes(self.take(8).try_into().unwrap()) }
    pub fn u128(&mut self) -> u128 { u128::from_le_bytes(self.take(16).try_into().unwrap()) }
    pub fn key(&mut self) -> Address { Address::try_from(self.take(32)).unwrap() }
}

#[derive(Debug, Clone, Default)]
pub struct GlobAcc {
    pub glob_id: u64,
    pub open_slot: u64,
    pub close_slot: u64,
    pub buy_total: u64,
    pub sell_total: u64,
    pub buy_fee_total: u64,
    pub fee_refund_reserved: u64,
    pub order_count: u32,
    pub cap: u8,
    pub buy_eff: u64,
    pub sell_eff: u64,
    pub price_num: u128,
    pub price_den: u128,
    pub tokens_to_buyers: u64,
    pub quote_to_sellers: u64,
    /// Only for recorded globs.
    pub unclaimed_count: u32,
    pub recorder: Address,
}
fn parse_result(c: &mut Cur) -> GlobAcc {
    GlobAcc {
        glob_id: c.u64(),
        open_slot: c.u64(),
        close_slot: c.u64(),
        buy_total: c.u64(),
        sell_total: c.u64(),
        buy_fee_total: c.u64(),
        fee_refund_reserved: c.u64(),
        order_count: c.u32(),
        cap: c.u8(),
        buy_eff: c.u64(),
        sell_eff: c.u64(),
        price_num: c.u128(),
        price_den: c.u128(),
        tokens_to_buyers: c.u64(),
        quote_to_sellers: c.u64(),
        ..Default::default()
    }
}
pub fn parse_glob(d: &[u8]) -> GlobAcc {
    let mut c = Cur::new(d);
    c.key(); // launch
    let mut g = parse_result(&mut c);
    g.unclaimed_count = c.u32();
    g.recorder = c.key();
    g
}

#[derive(Debug, Clone)]
pub struct LaunchAcc {
    pub status: u8,
    pub fee_bps: u16,
    pub band_bps: u16,
    pub q0: u64,
    pub t0: u64,
    pub graduation_quote: u64,
    pub base_vault_amount: u64,
    pub pool_reserve_amount: u64,
    pub curve_quote: u64,
    pub curve_base: u64,
    pub open_live: bool,
    pub open_glob_id: u64,
    pub open_slot: u64,
    pub open_min_slots: u16,
    pub open_max_slots: u16,
    pub open_checked_to: u64,
    pub open_buy_total: u64,
    pub open_sell_total: u64,
    pub open_order_count: u32,
    pub pending_live: bool,
    pub pending: GlobAcc,
    pub fees_accrued: u64,
    pub fees_reserved: u64,
    pub creator_alloc: u64,
    pub graduated_slot: u64,
    pub creator_claimed: u64,
    pub amm_pool: Address,
    pub pool_quote_in: u64,
    pub pool_base_in: u64,
    pub pool_costs: u64,
    pub burned_at_graduation: u64,
}
pub fn parse_launch(d: &[u8]) -> LaunchAcc {
    let mut c = Cur::new(d);
    c.key(); c.key();
    let status = c.u8();
    let fee_bps = c.u16();
    let band_bps = c.u16();
    c.u16(); c.u16(); c.u64(); c.u64(); c.u64();
    let creator_alloc = c.u64();
    let q0 = c.u64();
    let t0 = c.u64();
    let graduation_quote = c.u64();
    let base_vault_amount = c.u64();
    let pool_reserve_amount = c.u64();
    c.u64(); c.u64();
    let curve_quote = c.u64();
    let curve_base = c.u64();
    let open_live = c.u8() == 1;
    let open_glob_id = c.u64();
    let open_slot = c.u64();
    let open_min_slots = c.u16();
    let open_max_slots = c.u16();
    c.u64(); // open_threshold
    let open_checked_to = c.u64();
    let open_buy_total = c.u64();
    let open_sell_total = c.u64();
    c.u64(); // open_buy_fee_total
    let open_order_count = c.u32();
    let pending_live = c.u8() == 1;
    let pending = parse_result(&mut c);
    c.u64(); // created_slot
    let graduated_slot = c.u64();
    let fees_accrued = c.u64();
    let fees_reserved = c.u64();
    let creator_claimed = c.u64();
    c.u8(); c.u8(); c.u8(); c.u8();
    let amm_pool = c.key();
    let pool_quote_in = c.u64();
    let pool_base_in = c.u64();
    let pool_costs = c.u64();
    let burned_at_graduation = c.u64();
    LaunchAcc {
        status, fee_bps, band_bps, q0, t0, graduation_quote, base_vault_amount, pool_reserve_amount, curve_quote, curve_base,
        open_live, open_glob_id, open_slot, open_min_slots, open_max_slots, open_checked_to, open_buy_total, open_sell_total,
        open_order_count, pending_live, pending, fees_accrued, fees_reserved, creator_alloc, graduated_slot, creator_claimed,
        amm_pool, pool_quote_in, pool_base_in, pool_costs, burned_at_graduation,
    }
}

/// (glob_id, nonce) of an Order account.
pub fn parse_order(d: &[u8]) -> (u64, u64) {
    let mut c = Cur::new(d);
    c.key();
    let g = c.u64();
    c.key();
    (g, c.u64())
}

// ───────────── the environment ─────────────

pub struct Cfg {
    pub fee_bps: u16,
    pub close_threshold: u64,
    pub opening_glob_slots: u16,
    pub min_order_quote: u64,
    pub opening_max_slots: u16,
    pub opening_threshold: u64,
}
impl Default for Cfg {
    fn default() -> Self {
        // u64::MAX thresholds = every eligible slot closes the glob, so tests know the close slot exactly:
        // the opening glob closes at open + 24, a normal glob at open + 1.
        Cfg {
            fee_bps: 50,
            close_threshold: u64::MAX,
            opening_glob_slots: 25,
            min_order_quote: 1_000_000,
            opening_max_slots: 150,
            opening_threshold: u64::MAX,
        }
    }
}

pub struct Env {
    pub svm: LiteSVM,
    pub admin: Keypair,
    pub ops: Address,
    pub creator: Keypair,
    pub users: Vec<Keypair>,
    pub mint: Address,
    pub launch: Address,
    /// Total supply in base units (6 decimals) for the next create_launch. Default 1B tokens.
    pub supply: u64,
}

pub enum Side {
    Buy,
    Sell,
}

impl Env {
    pub fn new(cfg: Cfg, n_users: usize) -> Env {
        Self::new_with(cfg, n_users, true)
    }

    pub fn new_with(cfg: Cfg, n_users: usize, init_config: bool) -> Env {
        let mut svm = LiteSVM::new();
        let so = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../target/deploy/globber.so"))
            .expect("build the program first: cargo build-sbf in programs/globber");
        svm.add_program(program_id(), &so).unwrap();
        // The real Raydium CPMM program and the accounts it reads, as snapshotted from mainnet.
        svm.add_program(cpmm(), &fixture("raydium_cpmm.so")).unwrap();
        for (a, owner, f) in [
            (amm_config(), cpmm(), "amm_config_0.bin"),
            (create_pool_fee_receiver(), spl_token(), "create_pool_fee_receiver.bin"),
            (native_mint(), spl_token(), "native_mint.bin"),
        ] {
            let data = fixture(f);
            let mut lamports = svm.minimum_balance_for_rent_exemption(data.len());
            if f == "create_pool_fee_receiver.bin" {
                // A native (wSOL) account: lamports must equal rent reserve + token amount.
                lamports += u64::from_le_bytes(data[64..72].try_into().unwrap());
            }
            svm.set_account(a, Account { lamports, data, owner, executable: false, rent_epoch: 0 }).unwrap();
        }
        let admin = Keypair::new();
        // LiteSVM deploys with no upgrade authority; set it to `admin` so initialize_config's check runs for real.
        let pd = Address::find_program_address(&[program_id().as_ref()], &loader_v3()).0;
        let mut acc = svm.get_account(&pd).unwrap();
        acc.data[12] = 1;
        acc.data[13..45].copy_from_slice(admin.pubkey().as_ref());
        svm.set_account(pd, acc).unwrap();

        let creator = Keypair::new();
        let users: Vec<Keypair> = (0..n_users).map(|_| Keypair::new()).collect();
        svm.airdrop(&admin.pubkey(), 100 * SOL).unwrap();
        svm.airdrop(&creator.pubkey(), 100 * SOL).unwrap();
        for u in &users {
            svm.airdrop(&u.pubkey(), 10_000 * SOL).unwrap();
        }
        let ops = Keypair::new().pubkey();
        let mut env = Env { svm, admin, ops, creator, users, mint: Address::default(), launch: Address::default(), supply: 1_000_000_000 * 1_000_000 };
        env.goto(1_000);
        if init_config {
            let ix = env.ix_initialize_config(&cfg);
            let admin = env.admin.insecure_clone();
            env.send(&[ix], &[&admin]).unwrap();
        }
        env
    }

    /// Move the clock to `slot` and give every recent slot a SlotHashes entry (newest first).
    pub fn goto(&mut self, slot: u64) {
        self.svm.warp_to_slot(slot);
        let lo = slot.saturating_sub(512);
        let entries: Vec<(u64, Hash)> = (lo..slot).rev().map(|s| (s, Hash::new_from_array(sha(&[b"slot", &s.to_le_bytes()])))).collect();
        self.svm.set_sysvar(&SlotHashes::new(&entries));
        self.svm.expire_blockhash();
    }
    pub fn slot(&self) -> u64 {
        self.svm.get_sysvar::<Clock>().slot
    }

    pub fn send(&mut self, ixs: &[Instruction], signers: &[&Keypair]) -> Result<(), String> {
        self.send_cu(ixs, signers).map(|_| ())
    }

    /// Send and return the compute units the transaction consumed.
    pub fn send_cu(&mut self, ixs: &[Instruction], signers: &[&Keypair]) -> Result<u64, String> {
        let mut all = vec![Instruction::new_with_bytes(compute_budget(), &Enc::default().u8(2).u32(1_400_000).0, vec![])];
        all.extend_from_slice(ixs);
        let msg = Message::new(&all, Some(&signers[0].pubkey()));
        let tx = Transaction::new(signers, msg, self.svm.latest_blockhash());
        let r = self.svm.send_transaction(tx);
        self.svm.expire_blockhash();
        r.map(|m| m.compute_units_consumed).map_err(|e| format!("{:?}\n{}", e.err, e.meta.logs.join("\n")))
    }

    pub fn lamports(&self, a: &Address) -> u64 {
        self.svm.get_account(a).map(|a| a.lamports).unwrap_or(0)
    }
    pub fn rent_free(&self, a: &Address) -> u64 {
        let acc = self.svm.get_account(a).unwrap();
        acc.lamports - self.svm.minimum_balance_for_rent_exemption(acc.data.len())
    }
    pub fn token_balance(&self, a: &Address) -> u64 {
        self.svm.get_account(a).map(|a| u64::from_le_bytes(a.data[64..72].try_into().unwrap())).unwrap_or(0)
    }
    pub fn launch_acc(&self) -> LaunchAcc {
        parse_launch(&self.svm.get_account(&self.launch).unwrap().data)
    }
    pub fn glob_acc(&self, id: u64) -> Option<GlobAcc> {
        self.svm.get_account(&self.glob(id)).filter(|a| a.lamports > 0 && a.data.len() > 8).map(|a| parse_glob(&a.data))
    }

    // PDAs
    pub fn config(&self) -> Address { pda(&[b"config"]) }
    pub fn quote_vault(&self) -> Address { pda(&[b"quote_vault", self.launch.as_ref()]) }
    pub fn fee_vault(&self) -> Address { pda(&[b"fee_vault", self.launch.as_ref()]) }
    pub fn base_vault(&self) -> Address { pda(&[b"base_vault", self.launch.as_ref()]) }
    pub fn pool_vault(&self) -> Address { pda(&[b"pool_vault", self.launch.as_ref()]) }
    pub fn vesting_vault(&self) -> Address { pda(&[b"vesting_vault", self.launch.as_ref()]) }
    pub fn glob(&self, id: u64) -> Address { pda(&[b"glob", self.launch.as_ref(), &id.to_le_bytes()]) }
    pub fn order(&self, owner: &Address, nonce: u64) -> Address {
        pda(&[b"order", self.launch.as_ref(), owner.as_ref(), &nonce.to_le_bytes()])
    }
    pub fn order_acc(&self, owner: &Address, nonce: u64) -> Option<(u64, u64)> {
        self.svm.get_account(&self.order(owner, nonce)).filter(|a| a.lamports > 0 && a.data.len() > 8).map(|a| parse_order(&a.data))
    }
    pub fn ata(&self, owner: &Address) -> Address {
        Address::find_program_address(&[owner.as_ref(), token_2022().as_ref(), self.mint.as_ref()], &ata_program()).0
    }
    pub fn pool_authority(&self) -> Address { pda(&[b"pool_authority", self.launch.as_ref()]) }
    pub fn grad_wsol(&self) -> Address { pda(&[b"grad_wsol", self.launch.as_ref()]) }
    pub fn amm_pool(&self) -> Address { pda(&[b"amm_pool", self.launch.as_ref()]) }
    pub fn lp_mint(&self) -> Address { cpmm_pda(&[b"pool_lp_mint", self.amm_pool().as_ref()]) }
    pub fn lp_token(&self) -> Address {
        Address::find_program_address(&[self.pool_authority().as_ref(), spl_token().as_ref(), self.lp_mint().as_ref()], &ata_program()).0
    }
    /// Raydium's pool vault for `mint`.
    pub fn amm_vault(&self, mint: &Address) -> Address { cpmm_pda(&[b"pool_vault", self.amm_pool().as_ref(), mint.as_ref()]) }
    pub fn observation(&self) -> Address { cpmm_pda(&[b"observation", self.amm_pool().as_ref()]) }
    pub fn amm_authority(&self) -> Address { cpmm_pda(&[b"vault_and_lp_mint_auth_seed"]) }
    /// (token_0 mint, token_1 mint) as Raydium orders them.
    pub fn sorted_mints(&self) -> (Address, Address) {
        if native_mint().as_ref() < self.mint.as_ref() { (native_mint(), self.mint) } else { (self.mint, native_mint()) }
    }
    pub fn mint_supply(&self) -> u64 {
        u64::from_le_bytes(self.svm.get_account(&self.mint).unwrap().data[36..44].try_into().unwrap())
    }
    pub fn spl_mint_supply(&self, mint: &Address) -> u64 {
        u64::from_le_bytes(self.svm.get_account(mint).unwrap().data[36..44].try_into().unwrap())
    }

    // Instructions
    pub fn ix_initialize_config(&self, cfg: &Cfg) -> Instruction {
        let pd = Address::find_program_address(&[program_id().as_ref()], &loader_v3()).0;
        let data = Enc(disc("initialize_config"))
            .key(&self.ops).u16(cfg.fee_bps).u32(15_000).u32(60_000).u16(2).u16(6)
            .u64(cfg.close_threshold).u16(cfg.opening_glob_slots).u64(cfg.min_order_quote).u16(1_000).u16(200).u16(5_000)
            .u16(cfg.opening_max_slots).u64(cfg.opening_threshold).0;
        Instruction::new_with_bytes(program_id(), &data, vec![
            AccountMeta::new(self.admin.pubkey(), true),
            AccountMeta::new(self.config(), false),
            AccountMeta::new_readonly(program_id(), false),
            AccountMeta::new_readonly(pd, false),
            AccountMeta::new_readonly(system_program(), false),
        ])
    }

    /// Create a launch (N = 1B tokens at 6 decimals, G = `target`, M = 3x, no creator allocation).
    pub fn create_launch(&mut self, target: u64, band_bps: u16) -> Result<(), String> {
        self.create_launch_vesting(target, band_bps, 0, 0, 0)
    }

    pub fn create_launch_vesting(&mut self, target: u64, band_bps: u16, alloc_bps: u16, cliff: u64, duration: u64) -> Result<(), String> {
        let mint = Keypair::new();
        self.mint = mint.pubkey();
        self.launch = pda(&[b"launch", self.mint.as_ref()]);
        let data = Enc(disc("create_launch"))
            .str("Glob Test").str("GLOB").str("https://example.com/glob.json")
            .u64(self.supply).u64(target).u32(30_000).u16(alloc_bps).u64(cliff).u64(duration).u16(band_bps).0;
        let ix = Instruction::new_with_bytes(program_id(), &data, vec![
            AccountMeta::new(self.creator.pubkey(), true),
            AccountMeta::new_readonly(self.config(), false),
            AccountMeta::new(self.mint, true),
            AccountMeta::new(self.launch, false),
            AccountMeta::new(self.quote_vault(), false),
            AccountMeta::new(self.fee_vault(), false),
            AccountMeta::new(self.base_vault(), false),
            AccountMeta::new_readonly(self.pool_authority(), false),
            AccountMeta::new(self.pool_vault(), false),
            AccountMeta::new(self.vesting_vault(), false),
            AccountMeta::new_readonly(token_2022(), false),
            AccountMeta::new_readonly(system_program(), false),
        ]);
        let creator = self.creator.insecure_clone();
        self.send(&[ix], &[&creator, &mint])
    }

    /// `record`: pass glob `record`'s PDA so the order records it if it is the pending one.
    pub fn ix_place(&self, user: &Address, nonce: u64, side: &Side, amount: u64, limit: Option<(u64, u64)>, deadline: Option<u64>, record: Option<u64>) -> Instruction {
        let mut e = Enc(disc("place_order")).u64(nonce).u8(matches!(side, Side::Sell) as u8).u64(amount);
        e = match limit {
            None => e.u8(0),
            Some((q, b)) => e.u8(1).u64(q).u64(b),
        };
        e = match deadline {
            None => e.u8(0),
            Some(d) => e.u8(1).u64(d),
        };
        let rec = match record {
            Some(g) => AccountMeta::new(self.glob(g), false),
            None => AccountMeta::new_readonly(program_id(), false), // Anchor's "None" for an optional account
        };
        Instruction::new_with_bytes(program_id(), &e.0, vec![
            AccountMeta::new(*user, true),
            AccountMeta::new(self.launch, false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new(self.order(user, nonce), false),
            AccountMeta::new(self.ata(user), false),
            AccountMeta::new(self.base_vault(), false),
            AccountMeta::new(self.quote_vault(), false),
            AccountMeta::new(self.fee_vault(), false),
            AccountMeta::new_readonly(slot_hashes_id(), false),
            AccountMeta::new_readonly(token_2022(), false),
            AccountMeta::new_readonly(ata_program(), false),
            AccountMeta::new_readonly(system_program(), false),
            rec,
        ])
    }

    pub fn ix_record(&self, payer: &Address, glob_id: u64) -> Instruction {
        Instruction::new_with_bytes(program_id(), &Enc(disc("record_glob")).u64(glob_id).0, vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(self.launch, false),
            AccountMeta::new(self.glob(glob_id), false),
            AccountMeta::new_readonly(slot_hashes_id(), false),
            AccountMeta::new_readonly(system_program(), false),
        ])
    }

    pub fn ix_claim(&self, payer: &Address, owner: &Address, nonce: u64, glob_id: u64, recorder: &Address) -> Instruction {
        Instruction::new_with_bytes(program_id(), &disc("claim"), vec![
            AccountMeta::new_readonly(*payer, true),
            AccountMeta::new(*owner, false),
            AccountMeta::new(self.launch, false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new(self.order(owner, nonce), false),
            AccountMeta::new(self.glob(glob_id), false),
            AccountMeta::new(self.ata(owner), false),
            AccountMeta::new(self.base_vault(), false),
            AccountMeta::new(self.quote_vault(), false),
            AccountMeta::new(self.fee_vault(), false),
            AccountMeta::new(*recorder, false),
            AccountMeta::new_readonly(token_2022(), false),
        ])
    }

    pub fn ix_graduate(&self, payer: &Address) -> Instruction {
        let (m0, m1) = self.sorted_mints();
        Instruction::new_with_bytes(program_id(), &disc("graduate"), vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(self.launch, false),
            AccountMeta::new(self.mint, false),
            AccountMeta::new(self.quote_vault(), false),
            AccountMeta::new(self.base_vault(), false),
            AccountMeta::new(self.pool_vault(), false),
            AccountMeta::new(self.pool_authority(), false),
            AccountMeta::new(self.grad_wsol(), false),
            AccountMeta::new_readonly(native_mint(), false),
            AccountMeta::new_readonly(amm_config(), false),
            AccountMeta::new_readonly(self.amm_authority(), false),
            AccountMeta::new(self.amm_pool(), false),
            AccountMeta::new(self.lp_mint(), false),
            AccountMeta::new(self.lp_token(), false),
            AccountMeta::new(self.amm_vault(&m0), false),
            AccountMeta::new(self.amm_vault(&m1), false),
            AccountMeta::new(create_pool_fee_receiver(), false),
            AccountMeta::new(self.observation(), false),
            AccountMeta::new_readonly(spl_token(), false),
            AccountMeta::new_readonly(token_2022(), false),
            AccountMeta::new_readonly(ata_program(), false),
            AccountMeta::new_readonly(system_program(), false),
            AccountMeta::new_readonly(rent_sysvar(), false),
            AccountMeta::new_readonly(cpmm(), false),
            AccountMeta::new(self.fee_vault(), false),
        ])
    }

    pub fn ix_burn_allocation(&self, creator: &Address, amount: u64) -> Instruction {
        Instruction::new_with_bytes(program_id(), &Enc(disc("burn_allocation")).u64(amount).0, vec![
            AccountMeta::new_readonly(*creator, true),
            AccountMeta::new(self.launch, false),
            AccountMeta::new(self.mint, false),
            AccountMeta::new(self.vesting_vault(), false),
            AccountMeta::new_readonly(token_2022(), false),
        ])
    }

    pub fn ix_claim_vested(&self, creator: &Address) -> Instruction {
        Instruction::new_with_bytes(program_id(), &disc("claim_vested"), vec![
            AccountMeta::new(*creator, true),
            AccountMeta::new(self.launch, false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new(self.vesting_vault(), false),
            AccountMeta::new(self.ata(creator), false),
            AccountMeta::new_readonly(token_2022(), false),
            AccountMeta::new_readonly(ata_program(), false),
            AccountMeta::new_readonly(system_program(), false),
        ])
    }

    /// Raydium `swap_base_input`: sell `amount_in` of the coin from `user`'s token account into a fresh
    /// wSOL account `out` (created here). Proves the graduated pool is a working Raydium pool.
    pub fn raydium_sell(&mut self, user: &Keypair, amount_in: u64) -> Result<u64, String> {
        let out = Keypair::new();
        let rent = self.svm.minimum_balance_for_rent_exemption(165);
        let mut create = Enc::default().u32(0).u64(rent).u64(165).0;
        create.extend(spl_token().as_ref());
        let create = Instruction::new_with_bytes(system_program(), &create, vec![
            AccountMeta::new(user.pubkey(), true),
            AccountMeta::new(out.pubkey(), true),
        ]);
        let init = Instruction::new_with_bytes(spl_token(), &Enc::default().u8(18).key(&user.pubkey()).0, vec![
            AccountMeta::new(out.pubkey(), false),
            AccountMeta::new_readonly(native_mint(), false),
        ]);
        let mut data = sha(&[b"global:swap_base_input"])[..8].to_vec();
        data.extend(amount_in.to_le_bytes());
        data.extend(1u64.to_le_bytes());
        let swap = Instruction::new_with_bytes(cpmm(), &data, vec![
            AccountMeta::new_readonly(user.pubkey(), true),
            AccountMeta::new_readonly(self.amm_authority(), false),
            AccountMeta::new_readonly(amm_config(), false),
            AccountMeta::new(self.amm_pool(), false),
            AccountMeta::new(self.ata(&user.pubkey()), false),
            AccountMeta::new(out.pubkey(), false),
            AccountMeta::new(self.amm_vault(&self.mint), false),
            AccountMeta::new(self.amm_vault(&native_mint()), false),
            AccountMeta::new_readonly(token_2022(), false),
            AccountMeta::new_readonly(spl_token(), false),
            AccountMeta::new_readonly(self.mint, false),
            AccountMeta::new_readonly(native_mint(), false),
            AccountMeta::new(self.observation(), false),
        ]);
        self.send(&[create, init, swap], &[user, &out])?;
        Ok(self.token_balance(&out.pubkey()))
    }

    /// Advance the unix clock (Raydium pools open at creation time + 1 second).
    pub fn add_seconds(&mut self, s: i64) {
        let mut c = self.svm.get_sysvar::<Clock>();
        c.unix_timestamp += s;
        self.svm.set_sysvar(&c);
    }

    pub fn ix_reopen_curve(&self) -> Instruction {
        Instruction::new_with_bytes(program_id(), &disc("reopen_curve"), vec![AccountMeta::new(self.launch, false)])
    }

    /// Simulate Raydium turning pool creation off (or back on) in the AMM config graduation uses.
    pub fn set_raydium_create_disabled(&mut self, disabled: bool) {
        let mut a = self.svm.get_account(&amm_config()).unwrap();
        a.data[9] = disabled as u8; // AmmConfig.disable_create_pool
        self.svm.set_account(amm_config(), a).unwrap();
    }

    pub fn ix_sweep(&self) -> Instruction {
        Instruction::new_with_bytes(program_id(), &disc("sweep_fees"), vec![
            AccountMeta::new_readonly(self.config(), false),
            AccountMeta::new(self.launch, false),
            AccountMeta::new(self.fee_vault(), false),
            AccountMeta::new(self.ops, false),
        ])
    }
}

// ───────────── independent model of what every vault must hold ─────────────

#[derive(Clone, Copy, Debug)]
pub struct ModelOrder {
    pub user: usize,
    pub nonce: u64,
    pub buy: bool,
    pub amount: u64,
    pub fee: u64,
}

/// The program's graduation cut on top of the pool target (state.rs GRADUATION_CUT_BPS): 5%.
pub const GRADUATION_CUT_BPS: u64 = 500;
/// The raise a launch needs for a pool target (create_launch's formula).
pub fn raise_for(target: u64) -> u64 { (target as u128 * (10_000 + GRADUATION_CUT_BPS) as u128 / 10_000) as u64 }
/// The graduation cut out of a raise (graduate's formula): raise minus the pool's share, rounded in the pool's favor.
pub fn cut_of(raise: u64) -> u64 { raise - (raise as u128 * 10_000).div_ceil((10_000 + GRADUATION_CUT_BPS) as u128) as u64 }

/// The program's launch fee (state.rs LAUNCH_FEE): 0.1 SOL into the fee vault at creation, earned at once.
pub const LAUNCH_FEE: u64 = 100_000_000;

/// state.rs REOPEN_AFTER_SLOTS: a day stuck in Graduating before reopen_curve is allowed.
pub const REOPEN_AFTER_SLOTS: u64 = 216_000;

/// Tracks expected balances using the pure math crate, independently of the program's own counters.
#[derive(Default)]
pub struct Model {
    pub q0: u64,
    pub curve: Option<Curve>,
    pub params: Option<ClearParams>,
    pub fee_bps: u16,
    /// Open (unsettled) glob's orders, by glob id.
    pub open: BTreeMap<u64, Vec<ModelOrder>>,
    /// Settled globs: clearing + orders not yet claimed.
    pub settled: BTreeMap<u64, (Clearing, Vec<ModelOrder>)>,
    /// Rounding dust that permanently stays in the trading vault (in the pool's favor).
    pub quote_dust: u64,
    pub base_dust: u64,
    pub fees_charged: u64,
    pub fees_refunded: u64,
    pub fees_swept: u64,
    pub base_vault_initial: u64,
    pub sells_escrowed: u64,
    pub base_paid_out: u64,
    /// Set by `graduate`: the curve's real reserves have left for the pool.
    pub graduated: bool,
    pub base_burned: u64,
}

impl Model {
    pub fn place(&mut self, glob_id: u64, user: usize, nonce: u64, buy: bool, amount: u64) {
        let fee = if buy { buy_fee(amount, self.fee_bps) } else { 0 };
        self.fees_charged += fee;
        if !buy {
            self.sells_escrowed += amount;
        }
        self.open.entry(glob_id).or_default().push(ModelOrder { user, nonce, buy, amount, fee });
    }

    pub fn settle(&mut self, glob_id: u64) -> Option<Clearing> {
        let orders = self.open.remove(&glob_id)?;
        let b: u64 = orders.iter().filter(|o| o.buy).map(|o| o.amount).sum();
        let s: u64 = orders.iter().filter(|o| !o.buy).map(|o| o.amount).sum();
        if b == 0 && s == 0 {
            return None;
        }
        let c = clear(self.curve.unwrap(), self.params.unwrap(), b, s).unwrap();
        // Dust = what the glob brought in minus everything it will ever pay out or keep in reserves.
        let (mut q_out, mut t_out) = (0u64, 0u64);
        for o in &orders {
            if o.buy {
                let f = buyer_fill(&c, o.amount, o.fee).unwrap();
                q_out += f.quote_refund;
                t_out += f.tokens;
            } else {
                let f = seller_fill(&c, o.amount, self.fee_bps).unwrap();
                q_out += f.gross;
                t_out += f.base_refund;
            }
        }
        let curve_gain_q = c.curve_after.quote as i128 - c.curve_before.quote as i128;
        let curve_gain_t = c.curve_after.base as i128 - c.curve_before.base as i128;
        self.quote_dust += (b as i128 - curve_gain_q - q_out as i128) as u64;
        self.base_dust += (s as i128 - curve_gain_t - t_out as i128) as u64;
        self.curve = Some(c.curve_after);
        self.settled.insert(glob_id, (c, orders));
        Some(c)
    }

    /// Returns (tokens, lamports to owner) the owner should receive.
    pub fn claim(&mut self, glob_id: u64, nonce: u64) -> (u64, u64) {
        let fee_bps = self.fee_bps;
        let (c, orders) = self.settled.get_mut(&glob_id).unwrap();
        let i = orders.iter().position(|o| o.nonce == nonce).unwrap();
        let o = orders.remove(i);
        let r = if o.buy {
            let f = buyer_fill(c, o.amount, o.fee).unwrap();
            self.fees_refunded += f.fee_refund;
            self.base_paid_out += f.tokens;
            (f.tokens, f.quote_refund + f.fee_refund)
        } else {
            let f = seller_fill(c, o.amount, fee_bps).unwrap();
            self.fees_charged += f.fee;
            self.base_paid_out += f.base_refund;
            (f.base_refund, f.quote_net)
        };
        if orders.is_empty() {
            self.settled.remove(&glob_id);
        }
        r
    }

    /// Exact lamports (above rent) the trading vault must hold:
    /// curve real reserves + open buy escrow + seller proceeds owed + buyer refunds owed + rounding dust.
    pub fn expected_trading_vault(&self) -> u64 {
        let reserves = if self.graduated { 0 } else { self.curve.unwrap().quote - self.q0 };
        let escrow: u64 = self.open.values().flatten().filter(|o| o.buy).map(|o| o.amount).sum();
        let mut owed = 0u64;
        for (c, orders) in self.settled.values() {
            for o in orders {
                owed += if o.buy {
                    buyer_fill(c, o.amount, o.fee).unwrap().quote_refund
                } else {
                    seller_fill(c, o.amount, self.fee_bps).unwrap().gross
                };
            }
        }
        reserves + escrow + owed + self.quote_dust
    }

    /// Exact lamports (above rent) the fee vault must hold: fees charged - refunded - swept.
    pub fn expected_fee_vault(&self) -> u64 {
        self.fees_charged - self.fees_refunded - self.fees_swept
    }

    /// Exact tokens the curve-sale vault must hold.
    pub fn expected_base_vault(&self) -> u64 {
        self.base_vault_initial + self.sells_escrowed - self.base_paid_out - self.base_burned
    }
}

/// Assert both vault invariants (and the base vault) exactly. Call after every step.
pub fn assert_vaults(env: &Env, m: &Model, step: &str) {
    let tv = env.rent_free(&env.quote_vault());
    assert_eq!(tv, m.expected_trading_vault(), "trading vault mismatch after {step}");
    let fv = env.rent_free(&env.fee_vault());
    assert_eq!(fv, m.expected_fee_vault(), "fee vault mismatch after {step}");
    let l = env.launch_acc();
    assert_eq!(fv, l.fees_accrued + l.fees_reserved, "fee counters disagree with fee vault after {step}");
    assert_eq!(env.token_balance(&env.base_vault()), m.expected_base_vault(), "base vault mismatch after {step}");
    let mc = m.curve.unwrap();
    assert_eq!((l.curve_quote, l.curve_base), (mc.quote, mc.base), "curve mismatch after {step}");
}
