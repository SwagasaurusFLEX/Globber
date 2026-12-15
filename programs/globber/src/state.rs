//! On-chain accounts (SPEC.md sections 4 and 14).

use anchor_lang::prelude::*;

pub const CONFIG_SEED: &[u8] = b"config";
pub const LAUNCH_SEED: &[u8] = b"launch";
pub const GLOB_SEED: &[u8] = b"glob";
pub const ORDER_SEED: &[u8] = b"order";
pub const QUOTE_VAULT_SEED: &[u8] = b"quote_vault";
pub const FEE_VAULT_SEED: &[u8] = b"fee_vault";
pub const BASE_VAULT_SEED: &[u8] = b"base_vault";
pub const POOL_VAULT_SEED: &[u8] = b"pool_vault";
pub const VESTING_VAULT_SEED: &[u8] = b"vesting_vault";
/// System-owned PDA (no data) that acts as the Raydium pool creator at graduation: it owns the
/// pool-reserve tokens, pays Raydium's rents and create fee, and receives (then burns) the LP tokens.
pub const POOL_AUTHORITY_SEED: &[u8] = b"pool_authority";
/// Temporary wSOL account (owned by the pool authority) that carries the raise into the pool.
pub const GRAD_WSOL_SEED: &[u8] = b"grad_wsol";
/// The Raydium pool-state account is this program's PDA (not Raydium's canonical PDA), so nobody can
/// front-run graduation by creating the canonical pool first. Raydium accepts any signing address.
pub const AMM_POOL_SEED: &[u8] = b"amm_pool";

/// Token decimals for every Globber coin.
pub const DECIMALS: u8 = 6;

/// Minimum cliff on a creator allocation: nothing unlocks until 3 days after graduation.
/// Counted in slots (~400 ms target; real slots run a little slower, so this is 3 days or a bit more).
pub const MIN_VEST_CLIFF_SLOTS: u64 = 3 * 216_000;

/// Minimum graduation target: 7 SOL (in lamports). Below this the Raydium pool is so thin that a few tenths of a SOL
/// can double or crash the price after graduation, an easy pump-and-dump on followers (SPEC 15.4).
pub const MIN_GRADUATION_TARGET: u64 = 7_000_000_000;

/// Slots (~1 day) a launch may stay in Graduating before anyone can reopen normal trading (`reopen_curve`),
/// in case `graduate` keeps failing (Raydium disabled pool creation, changed its program, ...). SPEC 8.5.
pub const REOPEN_AFTER_SLOTS: u64 = 216_000;

/// Launch fee: 0.1 SOL (in lamports), paid by the creator at creation into the launch's fee vault and
/// counted as earned (`fees_accrued`), so `sweep_fees` sends it to ops like the buy fees (SPEC 15.5).
pub const LAUNCH_FEE: u64 = 100_000_000;

/// Graduation cut: 5% on top of the pool target (SPEC 15.6). The creator's graduation target is what the Raydium
/// pool gets (before Raydium's own costs); the curve raises target × (1 + 5%), and at graduation the extra goes to
/// the fee vault as earned fees, swept to ops. So the pool keeps the full target the creator chose.
pub const GRADUATION_CUT_BPS: u64 = 500;

/// Global config (SPEC 3.1). Changing it never affects existing launches.
#[account]
#[derive(InitSpace)]
pub struct Config {
    pub admin: Pubkey,
    pub ops_account: Pubkey,
    pub fee_bps: u16,
    pub min_multiple_bps: u32,
    pub max_multiple_bps: u32,
    pub glob_min_slots: u16,
    pub glob_max_slots: u16,
    /// Close threshold: a slot closes the glob if its mixed hash (as u64) is below this. 2^63 = 1/2.
    pub close_threshold: u64,
    /// Opening glob: guaranteed minimum length, then a per-slot flip with its own threshold, up to its max.
    pub opening_glob_slots: u16,
    pub min_order_quote: u64,
    pub max_creator_alloc_bps: u16,
    pub min_band_bps: u16,
    pub max_band_bps: u16,
    pub bump: u8,
    pub opening_max_slots: u16,
    pub opening_close_threshold: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum LaunchStatus {
    Curve,
    Graduating,
    Graduated,
}

/// One launch per mint (SPEC 4.2).
#[account]
#[derive(InitSpace)]
pub struct Launch {
    pub mint: Pubkey,
    pub creator: Pubkey,
    pub status: LaunchStatus,
    // Parameters snapshotted from config and the creator at creation.
    pub fee_bps: u16,
    pub band_bps: u16,
    pub glob_min_slots: u16,
    pub glob_max_slots: u16,
    pub close_threshold: u64,
    pub min_order_quote: u64,
    pub total_supply: u64,
    pub creator_alloc: u64,
    pub q0: u64,
    pub t0: u64,
    pub graduation_quote: u64,
    pub base_vault_amount: u64,
    pub pool_reserve_amount: u64,
    pub vest_cliff_slots: u64,
    pub vest_duration_slots: u64,
    // Curve state.
    pub curve_quote: u64,
    pub curve_base: u64,
    // The open glob (SPEC 14.3). Its running totals live here, so placing an order never names a glob.
    /// True while a glob is open. False between a close and the next order (which opens the next glob).
    pub open_live: bool,
    /// Id of the open glob, or of the last one if none is open.
    pub open_glob_id: u64,
    pub open_slot: u64,
    pub open_min_slots: u16,
    pub open_max_slots: u16,
    pub open_threshold: u64,
    /// Every slot below this has already been checked and did not close the open glob (a cache).
    pub open_checked_to: u64,
    pub open_buy_total: u64,
    pub open_sell_total: u64,
    pub open_buy_fee_total: u64,
    pub open_order_count: u32,
    /// The glob that closed but whose result is not yet copied into its `Glob` account. At most one.
    pub pending_live: bool,
    pub pending: GlobResult,
    // Bookkeeping.
    pub created_slot: u64,
    /// While Graduating: the slot it last entered Graduating (starts `reopen_curve`'s 1-day timer).
    /// Once Graduated: the slot it graduated (starts the creator's lock). Zero before either.
    pub graduated_slot: u64,
    /// Fees earned and sweepable to ops. Held in the fee vault.
    pub fees_accrued: u64,
    /// Buy fees in the fee vault that may still be refunded (open glob, or unclaimed refunds of a
    /// capped glob). Invariant: fee vault balance above rent == fees_accrued + fees_reserved.
    pub fees_reserved: u64,
    pub creator_claimed: u64,
    pub bump: u8,
    pub quote_vault_bump: u8,
    pub fee_vault_bump: u8,
    // Graduation record (appended; set by `graduate`).
    pub pool_authority_bump: u8,
    /// Raydium CPMM pool-state address.
    pub amm_pool: Pubkey,
    /// Quote (lamports) and tokens deposited into the pool.
    pub pool_quote_in: u64,
    pub pool_base_in: u64,
    /// Raydium create fee plus rents paid from the raise.
    pub pool_costs: u64,
    /// Tokens burned at graduation (unused pool reserve + unsold curve tokens).
    pub burned_at_graduation: u64,
}

/// A closed glob's result (SPEC 14.3): computed at close, held in `Launch.pending`, then copied into
/// the glob's own `Glob` account for claims.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, Default, Debug, InitSpace)]
pub struct GlobResult {
    pub glob_id: u64,
    pub open_slot: u64,
    pub close_slot: u64,
    pub buy_total: u64,
    pub sell_total: u64,
    pub buy_fee_total: u64,
    /// Buy fees set aside at settlement for refunds on the unfilled part (capped globs only).
    pub fee_refund_reserved: u64,
    pub order_count: u32,
    /// 0 none, 1 band buys, 2 band sells, 3 graduation.
    pub cap: u8,
    pub buy_eff: u64,
    pub sell_eff: u64,
    pub price_num: u128,
    pub price_den: u128,
    pub tokens_to_buyers: u64,
    pub quote_to_sellers: u64,
}

/// A recorded glob (SPEC 14.3). Created by `record_glob` (or opportunistically by `place_order`),
/// deleted by its last claim, which refunds the rent to `recorder`.
#[account]
#[derive(InitSpace)]
pub struct Glob {
    pub launch: Pubkey,
    pub result: GlobResult,
    pub unclaimed_count: u32,
    pub recorder: Pubkey,
    pub bump: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum OrderSide {
    Buy,
    Sell,
}

/// One order (SPEC 14.3), keyed by a client-chosen nonce. Closed at claim; rent goes back to the owner.
#[account]
#[derive(InitSpace)]
pub struct Order {
    pub launch: Pubkey,
    /// The glob this order actually joined.
    pub glob_id: u64,
    pub owner: Pubkey,
    pub nonce: u64,
    pub side: OrderSide,
    /// Quote (net of fee) for buys, base for sells.
    pub amount: u64,
    /// Buy fee escrowed on top of `amount`.
    pub fee_paid: u64,
    pub bump: u8,
}

/// Native-SOL trading vault (SPEC 4.5, 9): a program-owned PDA holding lamports for curve
/// reserves, buy escrow, seller proceeds owed and buyer refunds owed. Never holds fees.
#[account]
#[derive(InitSpace)]
pub struct QuoteVault {}

/// Fee vault (SPEC 4.5): a separate program-owned PDA holding only fee lamports.
#[account]
#[derive(InitSpace)]
pub struct FeeVault {}

/// Limit price as a ratio: at most (buy) / at least (sell) `quote` per `base`.
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct LimitPriceArg {
    pub quote: u64,
    pub base: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug)]
pub struct ConfigArgs {
    pub ops_account: Pubkey,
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
    pub opening_max_slots: u16,
    pub opening_close_threshold: u64,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug)]
pub struct CreateLaunchArgs {
    pub name: String,
    pub symbol: String,
    pub uri: String,
    pub total_supply: u64,
    pub graduation_target: u64,
    pub price_multiple_bps: u32,
    pub creator_alloc_bps: u16,
    pub vest_cliff_slots: u64,
    pub vest_duration_slots: u64,
    pub band_bps: u16,
}
