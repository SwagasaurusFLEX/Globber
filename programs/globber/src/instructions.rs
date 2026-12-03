//! Instruction accounts and handlers (SPEC.md section 5).

use anchor_lang::prelude::*;
use anchor_lang::system_program;
use anchor_spl::associated_token::AssociatedToken;
use anchor_spl::token_2022::{self, spl_token_2022::instruction::AuthorityType, MintTo, SetAuthority, Token2022, TransferChecked};
use anchor_spl::token_2022_extensions::{token_metadata_initialize, TokenMetadataInitialize};
use anchor_spl::token_interface::{Mint, TokenAccount};
use globber_math::{buy_fee, buyer_fill, derive_launch, limit_ok, seller_fill, LaunchInput, LimitPrice, Side};

use crate::errors::GlobberError;
use crate::logic::{advance, clear_params, curve, pay_from_vault, release_fee_reserve, stored_clearing};
use crate::oracle::SLOT_HASHES_ID;
use crate::state::*;

const BPS: u64 = 10_000;
const MAX_NAME: usize = 32;
const MAX_SYMBOL: usize = 10;
const MAX_URI: usize = 200;

// ───────────────────────────── config ─────────────────────────────

fn validate_config(a: &ConfigArgs) -> Result<()> {
    require!(a.fee_bps <= 1_000, GlobberError::BadConfig);
    require!(a.min_multiple_bps > 10_000 && a.min_multiple_bps <= a.max_multiple_bps, GlobberError::BadConfig);
    require!(a.max_multiple_bps <= 1_000_000, GlobberError::BadConfig);
    require!(a.glob_min_slots >= 1 && a.glob_min_slots <= a.glob_max_slots && a.glob_max_slots <= 64, GlobberError::BadConfig);
    require!(a.opening_glob_slots >= a.glob_min_slots && a.opening_glob_slots <= 1_000, GlobberError::BadConfig);
    require!(a.close_threshold > 0, GlobberError::BadConfig);
    require!(a.max_creator_alloc_bps <= 5_000, GlobberError::BadConfig);
    require!(a.min_band_bps >= 1 && a.min_band_bps <= a.max_band_bps && a.max_band_bps <= 10_000, GlobberError::BadConfig);
    Ok(())
}

fn write_config(c: &mut Config, a: &ConfigArgs) {
    c.ops_account = a.ops_account;
    c.fee_bps = a.fee_bps;
    c.min_multiple_bps = a.min_multiple_bps;
    c.max_multiple_bps = a.max_multiple_bps;
    c.glob_min_slots = a.glob_min_slots;
    c.glob_max_slots = a.glob_max_slots;
    c.close_threshold = a.close_threshold;
    c.opening_glob_slots = a.opening_glob_slots;
    c.min_order_quote = a.min_order_quote;
    c.max_creator_alloc_bps = a.max_creator_alloc_bps;
    c.min_band_bps = a.min_band_bps;
    c.max_band_bps = a.max_band_bps;
}

#[derive(Accounts)]
pub struct InitializeConfig<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(init, payer = admin, space = 8 + Config::INIT_SPACE, seeds = [CONFIG_SEED], bump)]
    pub config: Account<'info, Config>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ GlobberError::NotUpgradeAuthority)]
    pub program: Program<'info, crate::program::Globber>,
    #[account(constraint = program_data.upgrade_authority_address == Some(admin.key()) @ GlobberError::NotUpgradeAuthority)]
    pub program_data: Account<'info, ProgramData>,
    pub system_program: Program<'info, System>,
}

pub fn initialize_config(ctx: Context<InitializeConfig>, args: ConfigArgs) -> Result<()> {
    validate_config(&args)?;
    let c = &mut ctx.accounts.config;
    c.admin = ctx.accounts.admin.key();
    c.bump = ctx.bumps.config;
    write_config(c, &args);
    Ok(())
}

#[derive(Accounts)]
pub struct UpdateConfig<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump, has_one = admin)]
    pub config: Account<'info, Config>,
}

pub fn update_config(ctx: Context<UpdateConfig>, args: ConfigArgs) -> Result<()> {
    validate_config(&args)?;
    write_config(&mut ctx.accounts.config, &args);
    Ok(())
}

// ───────────────────────────── create_launch ─────────────────────────────

#[event]
pub struct LaunchCreated {
    pub launch: Pubkey,
    pub mint: Pubkey,
    pub creator: Pubkey,
    pub q0: u64,
    pub t0: u64,
    pub graduation_quote: u64,
    pub creator_alloc: u64,
    pub band_bps: u16,
    pub opening_glob_close_by: u64,
}

#[derive(Accounts)]
pub struct CreateLaunch<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(
        init,
        payer = creator,
        mint::decimals = DECIMALS,
        mint::authority = launch,
        mint::token_program = token_program,
        extensions::metadata_pointer::authority = launch,
        extensions::metadata_pointer::metadata_address = mint,
    )]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(init, payer = creator, space = 8 + Launch::INIT_SPACE, seeds = [LAUNCH_SEED, mint.key().as_ref()], bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(init, payer = creator, space = 8 + QuoteVault::INIT_SPACE, seeds = [QUOTE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub quote_vault: Box<Account<'info, QuoteVault>>,
    #[account(init, payer = creator, space = 8 + FeeVault::INIT_SPACE, seeds = [FEE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub fee_vault: Box<Account<'info, FeeVault>>,
    #[account(init, payer = creator, token::mint = mint, token::authority = launch, token::token_program = token_program,
        seeds = [BASE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    /// CHECK: system-owned PDA with no data that will create the Raydium pool at graduation. Seeds checked.
    #[account(seeds = [POOL_AUTHORITY_SEED, launch.key().as_ref()], bump)]
    pub pool_authority: UncheckedAccount<'info>,
    /// Pool reserve, owned by the pool authority so it can be deposited into Raydium directly.
    #[account(init, payer = creator, token::mint = mint, token::authority = pool_authority, token::token_program = token_program,
        seeds = [POOL_VAULT_SEED, launch.key().as_ref()], bump)]
    pub pool_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(init, payer = creator, token::mint = mint, token::authority = launch, token::token_program = token_program,
        seeds = [VESTING_VAULT_SEED, launch.key().as_ref()], bump)]
    pub vesting_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(init, payer = creator, space = 8 + Glob::INIT_SPACE,
        seeds = [GLOB_SEED, launch.key().as_ref(), &0u64.to_le_bytes()], bump)]
    pub glob: Box<Account<'info, Glob>>,
    pub token_program: Program<'info, Token2022>,
    pub system_program: Program<'info, System>,
}

pub fn create_launch(ctx: Context<CreateLaunch>, args: CreateLaunchArgs) -> Result<()> {
    let cfg = &ctx.accounts.config;
    require!(args.name.len() <= MAX_NAME && args.symbol.len() <= MAX_SYMBOL && args.uri.len() <= MAX_URI, GlobberError::MetadataTooLong);
    require!(args.total_supply >= 1_000_000 && args.total_supply <= 1_000_000_000_000_000_000, GlobberError::BadLaunchParams);
    require!(
        args.price_multiple_bps >= cfg.min_multiple_bps && args.price_multiple_bps <= cfg.max_multiple_bps,
        GlobberError::BadLaunchParams
    );
    require!(args.band_bps == 0 || (args.band_bps >= cfg.min_band_bps && args.band_bps <= cfg.max_band_bps), GlobberError::BadLaunchParams);
    require!(args.creator_alloc_bps <= cfg.max_creator_alloc_bps, GlobberError::BadLaunchParams);
    require!(args.creator_alloc_bps == 0 || args.vest_duration_slots > 0, GlobberError::BadLaunchParams);
    require!(args.graduation_target > 0, GlobberError::BadLaunchParams);

    let creator_alloc = (args.total_supply as u128 * args.creator_alloc_bps as u128 / BPS as u128) as u64;
    let d = derive_launch(LaunchInput {
        market_supply: args.total_supply - creator_alloc,
        graduation_target: args.graduation_target,
        price_multiple_bps: args.price_multiple_bps,
    })
    .map_err(GlobberError::from)?;

    let mint_key = ctx.accounts.mint.key();
    let launch_key = ctx.accounts.launch.key();
    let launch_bump = ctx.bumps.launch;
    let seeds: &[&[u8]] = &[LAUNCH_SEED, mint_key.as_ref(), &[launch_bump]];
    let signer = &[seeds];
    let tp = ctx.accounts.token_program.key();

    // Token-2022 metadata lives in the mint. Pre-fund the realloc it performs.
    let meta_len = 4 + 32 + 32 + 4 + args.name.len() + 4 + args.symbol.len() + 4 + args.uri.len() + 4;
    let mint_info = ctx.accounts.mint.to_account_info();
    let need = Rent::get()?.minimum_balance(mint_info.data_len() + meta_len);
    let extra = need.saturating_sub(mint_info.lamports());
    if extra > 0 {
        system_program::transfer(
            CpiContext::new(
                ctx.accounts.system_program.key(),
                system_program::Transfer { from: ctx.accounts.creator.to_account_info(), to: mint_info.clone() },
            ),
            extra,
        )?;
    }
    token_metadata_initialize(
        CpiContext::new_with_signer(
            tp,
            TokenMetadataInitialize {
                program_id: ctx.accounts.token_program.to_account_info(),
                metadata: mint_info.clone(),
                update_authority: ctx.accounts.launch.to_account_info(),
                mint_authority: ctx.accounts.launch.to_account_info(),
                mint: mint_info.clone(),
            },
            signer,
        ),
        args.name.clone(),
        args.symbol.clone(),
        args.uri.clone(),
    )?;

    // Mint the whole supply into the three vaults, then revoke the mint authority forever.
    for (vault, amount) in [
        (ctx.accounts.base_vault.to_account_info(), d.base_vault),
        (ctx.accounts.pool_vault.to_account_info(), d.pool_reserve),
        (ctx.accounts.vesting_vault.to_account_info(), creator_alloc),
    ] {
        if amount > 0 {
            token_2022::mint_to(
                CpiContext::new_with_signer(
                    tp,
                    MintTo { mint: mint_info.clone(), to: vault, authority: ctx.accounts.launch.to_account_info() },
                    signer,
                ),
                amount,
            )?;
        }
    }
    token_2022::set_authority(
        CpiContext::new_with_signer(
            tp,
            SetAuthority { current_authority: ctx.accounts.launch.to_account_info(), account_or_mint: mint_info.clone() },
            signer,
        ),
        AuthorityType::MintTokens,
        None,
    )?;

    let now = Clock::get()?.slot;
    let opening_max = cfg.opening_glob_slots + (cfg.glob_max_slots - cfg.glob_min_slots);
    let l = &mut ctx.accounts.launch;
    l.mint = mint_key;
    l.creator = ctx.accounts.creator.key();
    l.status = LaunchStatus::Curve;
    l.fee_bps = cfg.fee_bps;
    l.band_bps = args.band_bps;
    l.glob_min_slots = cfg.glob_min_slots;
    l.glob_max_slots = cfg.glob_max_slots;
    l.close_threshold = cfg.close_threshold;
    l.min_order_quote = cfg.min_order_quote;
    l.total_supply = args.total_supply;
    l.creator_alloc = creator_alloc;
    l.q0 = d.q0;
    l.t0 = d.t0;
    l.graduation_quote = d.graduation_quote;
    l.base_vault_amount = d.base_vault;
    l.pool_reserve_amount = d.pool_reserve;
    l.vest_cliff_slots = args.vest_cliff_slots;
    l.vest_duration_slots = args.vest_duration_slots;
    l.curve_quote = d.q0;
    l.curve_base = d.t0;
    l.current_glob_id = 0;
    l.current_open_slot = now;
    l.current_min_slots = cfg.opening_glob_slots;
    l.current_max_slots = opening_max;
    l.current_settled = false;
    l.created_slot = now;
    l.bump = launch_bump;
    l.quote_vault_bump = ctx.bumps.quote_vault;
    l.fee_vault_bump = ctx.bumps.fee_vault;
    l.pool_authority_bump = ctx.bumps.pool_authority;

    let g = &mut ctx.accounts.glob;
    g.launch = launch_key;
    g.glob_id = 0;
    g.open_slot = now;
    g.opener = ctx.accounts.creator.key();
    g.bump = ctx.bumps.glob;

    emit!(LaunchCreated {
        launch: launch_key,
        mint: mint_key,
        creator: l.creator,
        q0: d.q0,
        t0: d.t0,
        graduation_quote: d.graduation_quote,
        creator_alloc,
        band_bps: args.band_bps,
        opening_glob_close_by: now + opening_max as u64 - 1,
    });
    Ok(())
}

// ───────────────────────────── place_order ─────────────────────────────

#[event]
pub struct OrderPlaced {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub owner: Pubkey,
    pub side: OrderSide,
    pub amount: u64,
    pub fee: u64,
    pub glob_buy_total: u64,
    pub glob_sell_total: u64,
}

#[derive(Accounts)]
#[instruction(glob_id: u64)]
pub struct PlaceOrder<'info> {
    #[account(mut)]
    pub user: Signer<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(address = launch.mint)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(init_if_needed, payer = user, space = 8 + Glob::INIT_SPACE,
        seeds = [GLOB_SEED, launch.key().as_ref(), &glob_id.to_le_bytes()], bump)]
    pub glob: Box<Account<'info, Glob>>,
    /// The previous glob (glob_id - 1), needed only when this order opens a new glob and the
    /// previous one still has to be settled.
    #[account(mut, seeds = [GLOB_SEED, launch.key().as_ref(), &glob_id.wrapping_sub(1).to_le_bytes()], bump = prev_glob.bump)]
    pub prev_glob: Option<Box<Account<'info, Glob>>>,
    #[account(init_if_needed, payer = user, space = 8 + Order::INIT_SPACE,
        seeds = [ORDER_SEED, launch.key().as_ref(), &glob_id.to_le_bytes(), user.key().as_ref()], bump)]
    pub order: Box<Account<'info, Order>>,
    #[account(init_if_needed, payer = user, associated_token::mint = mint, associated_token::authority = user,
        associated_token::token_program = token_program)]
    pub user_token: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [BASE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [QUOTE_VAULT_SEED, launch.key().as_ref()], bump = launch.quote_vault_bump)]
    pub quote_vault: Box<Account<'info, QuoteVault>>,
    #[account(mut, seeds = [FEE_VAULT_SEED, launch.key().as_ref()], bump = launch.fee_vault_bump)]
    pub fee_vault: Box<Account<'info, FeeVault>>,
    /// CHECK: address checked against the SlotHashes sysvar id.
    #[account(address = SLOT_HASHES_ID)]
    pub slot_hashes: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token2022>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

pub fn place_order(ctx: Context<PlaceOrder>, glob_id: u64, side: OrderSide, amount: u64, limit: Option<LimitPriceArg>) -> Result<()> {
    let now = Clock::get()?.slot;
    let launch_key = ctx.accounts.launch.key();
    let slot_hashes = ctx.accounts.slot_hashes.to_account_info();
    let a = &mut *ctx.accounts;
    require!(a.launch.status == LaunchStatus::Curve, GlobberError::NotCurvePhase);
    require!(amount > 0, GlobberError::OrderTooSmall);
    let cur = a.launch.current_glob_id;

    if glob_id == cur {
        // Joining the open glob. If it has in fact closed, settle it and reject this stale order
        // (the whole transaction rolls back; the client retries with glob_id + 1).
        let settled = advance(&mut a.launch, &launch_key, &mut a.glob, &slot_hashes, now)?;
        require!(!settled, GlobberError::StaleGlob);
    } else if glob_id == cur.checked_add(1).ok_or(GlobberError::Overflow)? {
        // Opening the next glob: the current one must be closed and settled first.
        if !a.launch.current_settled {
            let prev = a.prev_glob.as_mut().ok_or(GlobberError::PrevGlobRequired)?;
            let settled = advance(&mut a.launch, &launch_key, prev, &slot_hashes, now)?;
            require!(settled, GlobberError::StaleGlob);
        }
        // Settling may have graduated the launch: no new globs then.
        require!(a.launch.status == LaunchStatus::Curve, GlobberError::NotCurvePhase);
        require!(a.glob.launch == Pubkey::default(), GlobberError::WrongGlob);
        a.glob.launch = launch_key;
        a.glob.glob_id = glob_id;
        a.glob.open_slot = now;
        a.glob.opener = a.user.key();
        a.glob.bump = ctx.bumps.glob;
        a.launch.current_glob_id = glob_id;
        a.launch.current_open_slot = now;
        a.launch.current_min_slots = a.launch.glob_min_slots;
        a.launch.current_max_slots = a.launch.glob_max_slots;
        a.launch.current_settled = false;
    } else {
        return err!(GlobberError::StaleGlob);
    }

    // Minimum size and limit price (SPEC 6.8), evaluated against the glob's current totals.
    let math_curve = curve(&a.launch);
    match side {
        OrderSide::Buy => require!(amount >= a.launch.min_order_quote, GlobberError::OrderTooSmall),
        OrderSide::Sell => {
            let value = amount as u128 * math_curve.quote as u128 / math_curve.base as u128;
            require!(value >= a.launch.min_order_quote as u128, GlobberError::OrderTooSmall);
        }
    }
    if let Some(l) = limit {
        let msides = if side == OrderSide::Buy { Side::Buy } else { Side::Sell };
        let ok = limit_ok(
            math_curve,
            clear_params(&a.launch),
            a.glob.buy_total,
            a.glob.sell_total,
            msides,
            amount,
            LimitPrice { quote: l.quote, base: l.base },
        )
        .map_err(GlobberError::from)?;
        require!(ok, GlobberError::LimitExceeded);
    }

    // Escrow.
    let mut fee = 0;
    match side {
        OrderSide::Buy => {
            // The order amount goes to the trading vault; the fee goes straight to the fee vault.
            fee = buy_fee(amount, a.launch.fee_bps);
            system_program::transfer(
                CpiContext::new(
                    a.system_program.key(),
                    system_program::Transfer { from: a.user.to_account_info(), to: a.quote_vault.to_account_info() },
                ),
                amount,
            )?;
            if fee > 0 {
                system_program::transfer(
                    CpiContext::new(
                        a.system_program.key(),
                        system_program::Transfer { from: a.user.to_account_info(), to: a.fee_vault.to_account_info() },
                    ),
                    fee,
                )?;
            }
            // Reserved until settlement decides how much of it is earned (SPEC 6.10).
            a.launch.fees_reserved = a.launch.fees_reserved.checked_add(fee).ok_or(GlobberError::Overflow)?;
            a.glob.buy_total = a.glob.buy_total.checked_add(amount).ok_or(GlobberError::Overflow)?;
            a.glob.buy_fee_total = a.glob.buy_fee_total.checked_add(fee).ok_or(GlobberError::Overflow)?;
        }
        OrderSide::Sell => {
            token_2022::transfer_checked(
                CpiContext::new(
                    a.token_program.key(),
                    TransferChecked {
                        from: a.user_token.to_account_info(),
                        mint: a.mint.to_account_info(),
                        to: a.base_vault.to_account_info(),
                        authority: a.user.to_account_info(),
                    },
                ),
                amount,
                DECIMALS,
            )?;
            a.glob.sell_total = a.glob.sell_total.checked_add(amount).ok_or(GlobberError::Overflow)?;
        }
    }
    require!(
        a.glob.buy_total <= globber_math::clear::MAX_GLOB_TOTAL && a.glob.sell_total <= globber_math::clear::MAX_GLOB_TOTAL,
        GlobberError::Overflow
    );

    // Create or top up the order.
    let o = &mut a.order;
    if o.owner == Pubkey::default() {
        o.launch = launch_key;
        o.glob_id = glob_id;
        o.owner = a.user.key();
        o.side = side;
        o.bump = ctx.bumps.order;
        a.glob.order_count = a.glob.order_count.checked_add(1).ok_or(GlobberError::Overflow)?;
        a.glob.unclaimed_count = a.glob.unclaimed_count.checked_add(1).ok_or(GlobberError::Overflow)?;
    } else {
        require!(o.side == side, GlobberError::SideMismatch);
    }
    o.amount = o.amount.checked_add(amount).ok_or(GlobberError::Overflow)?;
    o.fee_paid = o.fee_paid.checked_add(fee).ok_or(GlobberError::Overflow)?;

    emit!(OrderPlaced {
        launch: launch_key,
        glob_id,
        owner: a.user.key(),
        side,
        amount,
        fee,
        glob_buy_total: a.glob.buy_total,
        glob_sell_total: a.glob.sell_total,
    });
    Ok(())
}

// ───────────────────────────── settle_glob ─────────────────────────────

#[derive(Accounts)]
#[instruction(glob_id: u64)]
pub struct SettleGlob<'info> {
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(mut, seeds = [GLOB_SEED, launch.key().as_ref(), &glob_id.to_le_bytes()], bump = glob.bump)]
    pub glob: Box<Account<'info, Glob>>,
    /// CHECK: address checked against the SlotHashes sysvar id.
    #[account(address = SLOT_HASHES_ID)]
    pub slot_hashes: UncheckedAccount<'info>,
}

pub fn settle_glob(ctx: Context<SettleGlob>, glob_id: u64) -> Result<()> {
    let now = Clock::get()?.slot;
    let launch_key = ctx.accounts.launch.key();
    let slot_hashes = ctx.accounts.slot_hashes.to_account_info();
    let a = &mut *ctx.accounts;
    require!(glob_id == a.launch.current_glob_id, GlobberError::WrongGlob);
    require!(!a.glob.settled, GlobberError::WrongGlob);
    let settled = advance(&mut a.launch, &launch_key, &mut a.glob, &slot_hashes, now)?;
    require!(settled, GlobberError::GlobStillOpen);
    Ok(())
}

// ───────────────────────────── claim ─────────────────────────────

#[event]
pub struct Claimed {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub owner: Pubkey,
    pub tokens: u64,
    pub quote: u64,
    pub base_refund: u64,
}

#[derive(Accounts)]
#[instruction(glob_id: u64)]
pub struct Claim<'info> {
    /// Anyone may deliver (normally the claim-keeper). Funds only ever go to `owner`.
    pub payer: Signer<'info>,
    /// CHECK: must be the order's owner (checked by `has_one`); receives lamports and the order's rent.
    #[account(mut)]
    pub owner: UncheckedAccount<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(address = launch.mint)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [GLOB_SEED, launch.key().as_ref(), &glob_id.to_le_bytes()], bump = glob.bump)]
    pub glob: Box<Account<'info, Glob>>,
    #[account(mut, close = owner, has_one = owner,
        seeds = [ORDER_SEED, launch.key().as_ref(), &glob_id.to_le_bytes(), owner.key().as_ref()], bump = order.bump)]
    pub order: Box<Account<'info, Order>>,
    #[account(mut, associated_token::mint = mint, associated_token::authority = owner, associated_token::token_program = token_program)]
    pub owner_token: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [BASE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [QUOTE_VAULT_SEED, launch.key().as_ref()], bump = launch.quote_vault_bump)]
    pub quote_vault: Box<Account<'info, QuoteVault>>,
    #[account(mut, seeds = [FEE_VAULT_SEED, launch.key().as_ref()], bump = launch.fee_vault_bump)]
    pub fee_vault: Box<Account<'info, FeeVault>>,
    /// CHECK: receives the glob's rent when its last order is claimed.
    #[account(mut, address = glob.opener)]
    pub opener: UncheckedAccount<'info>,
    /// CHECK: address checked against the SlotHashes sysvar id.
    #[account(address = SLOT_HASHES_ID)]
    pub slot_hashes: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token2022>,
}

pub fn claim(ctx: Context<Claim>, glob_id: u64) -> Result<()> {
    let now = Clock::get()?.slot;
    let launch_key = ctx.accounts.launch.key();
    let slot_hashes = ctx.accounts.slot_hashes.to_account_info();
    let a = &mut *ctx.accounts;
    if !a.glob.settled && glob_id == a.launch.current_glob_id {
        advance(&mut a.launch, &launch_key, &mut a.glob, &slot_hashes, now)?;
    }
    require!(a.glob.settled, GlobberError::GlobNotSettled);

    let c = stored_clearing(&a.launch, &a.glob);
    let mint_key = a.launch.mint;
    let seeds: &[&[u8]] = &[LAUNCH_SEED, mint_key.as_ref(), &[a.launch.bump]];
    let signer = &[seeds];
    let quote_vault = a.quote_vault.to_account_info();
    let fee_vault = a.fee_vault.to_account_info();
    let owner = a.owner.to_account_info();
    let (tokens, lamports, base_refund) = match a.order.side {
        OrderSide::Buy => {
            let f = buyer_fill(&c, a.order.amount, a.order.fee_paid).map_err(GlobberError::from)?;
            // Unfilled quote comes from the trading vault, its unearned fee from the fee vault.
            pay_from_vault(&quote_vault, &owner, f.quote_refund)?;
            pay_from_vault(&fee_vault, &owner, f.fee_refund)?;
            a.glob.fee_refund_reserved = a.glob.fee_refund_reserved.checked_sub(f.fee_refund).ok_or(GlobberError::Overflow)?;
            a.launch.fees_reserved = a.launch.fees_reserved.checked_sub(f.fee_refund).ok_or(GlobberError::Overflow)?;
            (f.tokens, f.quote_refund + f.fee_refund, 0)
        }
        OrderSide::Sell => {
            let f = seller_fill(&c, a.order.amount, a.launch.fee_bps).map_err(GlobberError::from)?;
            // Seller fee is charged now: it moves from the trading vault into the fee vault.
            pay_from_vault(&quote_vault, &owner, f.quote_net)?;
            pay_from_vault(&quote_vault, &fee_vault, f.fee)?;
            a.launch.fees_accrued = a.launch.fees_accrued.checked_add(f.fee).ok_or(GlobberError::Overflow)?;
            (0, f.quote_net, f.base_refund)
        }
    };
    let token_out = tokens.checked_add(base_refund).ok_or(GlobberError::Overflow)?;
    if token_out > 0 {
        token_2022::transfer_checked(
            CpiContext::new_with_signer(
                a.token_program.key(),
                TransferChecked {
                    from: a.base_vault.to_account_info(),
                    mint: a.mint.to_account_info(),
                    to: a.owner_token.to_account_info(),
                    authority: a.launch.to_account_info(),
                },
                signer,
            ),
            token_out,
            DECIMALS,
        )?;
    }

    emit!(Claimed { launch: launch_key, glob_id, owner: a.order.owner, tokens, quote: lamports, base_refund });

    a.glob.unclaimed_count = a.glob.unclaimed_count.checked_sub(1).ok_or(GlobberError::Overflow)?;
    if a.glob.unclaimed_count == 0 {
        release_fee_reserve(&mut a.launch, &mut a.glob)?;
        a.glob.close(a.opener.to_account_info())?;
    }
    Ok(())
}

// ───────────────────────────── sweep_fees ─────────────────────────────

#[derive(Accounts)]
pub struct SweepFees<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(mut, seeds = [FEE_VAULT_SEED, launch.key().as_ref()], bump = launch.fee_vault_bump)]
    pub fee_vault: Box<Account<'info, FeeVault>>,
    /// CHECK: must be the configured ops account.
    #[account(mut, address = config.ops_account)]
    pub ops_account: UncheckedAccount<'info>,
}

/// Moves the fee vault's balance to ops, except buy fees that may still be refunded
/// (`fees_reserved`). The trading vault is never touched.
pub fn sweep_fees(ctx: Context<SweepFees>) -> Result<()> {
    let amount = ctx.accounts.launch.fees_accrued;
    require!(amount > 0, GlobberError::NothingToSweep);
    ctx.accounts.launch.fees_accrued = 0;
    pay_from_vault(&ctx.accounts.fee_vault.to_account_info(), &ctx.accounts.ops_account.to_account_info(), amount)
}
