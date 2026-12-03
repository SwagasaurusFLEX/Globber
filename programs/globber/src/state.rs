//! On-chain accounts (SPEC.md section 4).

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

/// Token decimals for every Globber coin.
pub const DECIMALS: u8 = 6;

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
    pub opening_glob_slots: u16,
    pub min_order_quote: u64,
    pub max_creator_alloc_bps: u16,
    pub min_band_bps: u16,
    pub max_band_bps: u16,
    pub bump: u8,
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
    // Current glob.
    pub current_glob_id: u64,
    pub current_open_slot: u64,
    pub current_min_slots: u16,
    pub current_max_slots: u16,
    pub current_settled: bool,
    // Bookkeeping.
    pub created_slot: u64,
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
}

/// One glob (SPEC 4.3). Closed when its last order is claimed; rent goes back to `opener`.
#[account]
#[derive(InitSpace)]
pub struct Glob {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub open_slot: u64,
    /// Slot the glob closed at, recorded at settlement.
    pub close_slot: u64,
    pub buy_total: u64,
    pub sell_total: u64,
    pub buy_fee_total: u64,
    /// Buy fees set aside at settlement for refunds on the unfilled part (capped globs only).
    pub fee_refund_reserved: u64,
    pub order_count: u32,
    pub unclaimed_count: u32,
    pub settled: bool,
    /// 0 none, 1 band buys, 2 band sells, 3 graduation.
    pub cap: u8,
    pub buy_eff: u64,
    pub sell_eff: u64,
    pub price_num: u128,
    pub price_den: u128,
    pub tokens_to_buyers: u64,
    pub quote_to_sellers: u64,
    pub opener: Pubkey,
    pub bump: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum OrderSide {
    Buy,
    Sell,
}

/// One order per user per glob (SPEC 4.4). Closed at claim; rent goes back to the owner.
#[account]
#[derive(InitSpace)]
pub struct Order {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub owner: Pubkey,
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
