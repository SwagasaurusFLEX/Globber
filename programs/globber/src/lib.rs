//! Globber: a Solana token launchpad whose bonding-curve phase runs as frequent batch auctions
//! ("globs"). Same glob, same price. See SPEC.md.
//!
//! Instructions: config, create_launch, place_order, record_glob, claim, sweep_fees (deliverable 3, v0.3),
//! graduate into Raydium CPMM, claim_vested (deliverable 4) and burn_allocation.

use anchor_lang::prelude::*;

pub mod errors;
pub mod graduate;
pub mod instructions;
pub mod logic;
pub mod oracle;
pub mod raydium;
pub mod state;

use graduate::*;
use instructions::*;
use state::{ConfigArgs, CreateLaunchArgs, LimitPriceArg, OrderSide};

declare_id!("BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7");

#[program]
pub mod globber {
    use super::*;

    /// One-time setup by the program's upgrade authority (SPEC 3.1).
    pub fn initialize_config(ctx: Context<InitializeConfig>, args: ConfigArgs) -> Result<()> {
        instructions::initialize_config(ctx, args)
    }

    /// Admin changes config for future launches only.
    pub fn update_config(ctx: Context<UpdateConfig>, args: ConfigArgs) -> Result<()> {
        instructions::update_config(ctx, args)
    }

    /// Admin: resize a v0.2 config account and write the v0.3 fields (one-time, SPEC 14.8).
    pub fn migrate_config(ctx: Context<MigrateConfig>, args: ConfigArgs) -> Result<()> {
        instructions::migrate_config(ctx, args)
    }

    /// Create the mint, metadata, vaults and launch. Opens the opening glob. No order (SPEC 10).
    pub fn create_launch(ctx: Context<CreateLaunch>, args: CreateLaunchArgs) -> Result<()> {
        instructions::create_launch(ctx, args)
    }

    /// Escrow a buy (quote) or sell (base). The order joins whatever glob is open when it lands
    /// (SPEC 14). `nonce` makes retries safe; `limit` and `deadline_slot` are the user's guards.
    pub fn place_order(
        ctx: Context<PlaceOrder>,
        nonce: u64,
        side: OrderSide,
        amount: u64,
        limit: Option<LimitPriceArg>,
        deadline_slot: Option<u64>,
    ) -> Result<()> {
        instructions::place_order(ctx, nonce, side, amount, limit, deadline_slot)
    }

    /// Permissionless: close the open glob if due and record the closed glob's result (SPEC 14.5).
    pub fn record_glob(ctx: Context<RecordGlob>, glob_id: u64) -> Result<()> {
        instructions::record_glob(ctx, glob_id)
    }

    /// Permissionless: deliver an order's fill and refunds to its owner (SPEC 5.1).
    pub fn claim(ctx: Context<Claim>) -> Result<()> {
        instructions::claim(ctx)
    }

    /// Permissionless: move accrued fees to the ops account.
    pub fn sweep_fees(ctx: Context<SweepFees>) -> Result<()> {
        instructions::sweep_fees(ctx)
    }

    /// Permissionless: once the graduation glob has settled, create the Raydium CPMM pool from the
    /// raise, burn the LP tokens and the unused tokens (SPEC 8.2).
    pub fn graduate(ctx: Context<Graduate>) -> Result<()> {
        graduate::graduate(ctx)
    }

    /// Creator: claim the vested part of the creator allocation (SPEC 10).
    pub fn claim_vested(ctx: Context<ClaimVested>) -> Result<()> {
        graduate::claim_vested(ctx)
    }

    /// Creator: permanently burn part or all of the creator allocation still in the vesting vault.
    /// A launch stuck in Graduating for a day (graduate keeps failing) reopens normal trading. Anyone can call it.
    pub fn reopen_curve(ctx: Context<ReopenCurve>) -> Result<()> {
        graduate::reopen_curve(ctx)
    }

    pub fn burn_allocation(ctx: Context<BurnAllocation>, amount: u64) -> Result<()> {
        graduate::burn_allocation(ctx, amount)
    }
}
