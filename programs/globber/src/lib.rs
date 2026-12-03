//! Globber: a Solana token launchpad whose bonding-curve phase runs as frequent batch auctions
//! ("globs"). Same glob, same price. See SPEC.md.
//!
//! Instructions: config, create_launch, place_order, settle_glob, claim, sweep_fees (deliverable 3),
//! graduate into Raydium CPMM and claim_vested (deliverable 4).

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

    /// Create the mint, metadata, vaults and launch. Opens the opening glob. No order (SPEC 10).
    pub fn create_launch(ctx: Context<CreateLaunch>, args: CreateLaunchArgs) -> Result<()> {
        instructions::create_launch(ctx, args)
    }

    /// Escrow a buy (quote) or sell (base) into glob `glob_id` (SPEC 5).
    pub fn place_order(
        ctx: Context<PlaceOrder>,
        glob_id: u64,
        side: OrderSide,
        amount: u64,
        limit: Option<LimitPriceArg>,
    ) -> Result<()> {
        instructions::place_order(ctx, glob_id, side, amount, limit)
    }

    /// Permissionless: settle the current glob if it has closed.
    pub fn settle_glob(ctx: Context<SettleGlob>, glob_id: u64) -> Result<()> {
        instructions::settle_glob(ctx, glob_id)
    }

    /// Permissionless: deliver an order's fill and refunds to its owner (SPEC 5.1).
    pub fn claim(ctx: Context<Claim>, glob_id: u64) -> Result<()> {
        instructions::claim(ctx, glob_id)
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
}
