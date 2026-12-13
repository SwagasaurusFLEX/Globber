//! Instruction accounts and handlers (SPEC.md section 5).

use anchor_lang::prelude::*;
use anchor_lang::system_program;
use anchor_spl::associated_token::AssociatedToken;
use anchor_spl::token_2022::{self, spl_token_2022::instruction::AuthorityType, MintTo, SetAuthority, Token2022, TransferChecked};
use anchor_spl::token_2022_extensions::{token_metadata_initialize, TokenMetadataInitialize};
use anchor_spl::token_interface::{Mint, TokenAccount};
use globber_math::{buy_fee, buyer_fill, derive_launch, limit_ok, seller_fill, LaunchInput, LimitPrice, Side};

use crate::errors::GlobberError;
use crate::logic::{advance, clear_params, curve, open_next, pay_from_vault, record_pending, release_fee_reserve, stored_clearing};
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
    require!(a.opening_glob_slots >= a.glob_min_slots, GlobberError::BadConfig);
    // SlotHashes keeps 512 slots; the whole opening glob must stay within them.
    require!(a.opening_max_slots >= a.opening_glob_slots && a.opening_max_slots <= 400, GlobberError::BadConfig);
    require!(a.close_threshold > 0 && a.opening_close_threshold > 0, GlobberError::BadConfig);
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
    c.opening_max_slots = a.opening_max_slots;
    c.opening_close_threshold = a.opening_close_threshold;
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

/// One-time upgrade of a v0.2 config account (SPEC 14.8 added the opening-glob fields): resize it,
/// then write `args`. Admin only. A v0.2 account is too short to load as `Account<Config>`.
#[derive(Accounts)]
pub struct MigrateConfig<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    /// CHECK: owner, discriminator and admin are checked in the handler.
    #[account(mut, seeds = [CONFIG_SEED], bump)]
    pub config: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

pub fn migrate_config(ctx: Context<MigrateConfig>, args: ConfigArgs) -> Result<()> {
    validate_config(&args)?;
    let info = ctx.accounts.config.to_account_info();
    require_keys_eq!(*info.owner, crate::ID, GlobberError::BadConfig);
    {
        let d = info.try_borrow_data()?;
        require!(d.len() >= 40 && &d[..8] == Config::DISCRIMINATOR, GlobberError::BadConfig);
        require!(d[8..40] == ctx.accounts.admin.key().to_bytes(), GlobberError::NotUpgradeAuthority);
    }
    let space = 8 + Config::INIT_SPACE;
    if info.data_len() < space {
        let need = Rent::get()?.minimum_balance(space).saturating_sub(info.lamports());
        if need > 0 {
            system_program::transfer(
                CpiContext::new(
                    ctx.accounts.system_program.key(),
                    system_program::Transfer { from: ctx.accounts.admin.to_account_info(), to: info.clone() },
                ),
                need,
            )?;
        }
        info.resize(space)?;
    }
    let mut cfg = Config::try_deserialize(&mut &info.try_borrow_data()?[..])?;
    write_config(&mut cfg, &args);
    let mut data = info.try_borrow_mut_data()?;
    let mut w: &mut [u8] = &mut data[..];
    cfg.try_serialize(&mut w)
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
    require!(args.creator_alloc_bps == 0 || args.vest_cliff_slots >= MIN_VEST_CLIFF_SLOTS, GlobberError::VestCliffTooShort);
    require!(args.graduation_target >= MIN_GRADUATION_TARGET, GlobberError::GraduationTargetTooSmall);

    let creator_alloc = (args.total_supply as u128 * args.creator_alloc_bps as u128 / BPS as u128) as u64;
    // The curve raises the pool target plus the graduation cut (SPEC 15.6).
    let raise_target = u64::try_from(args.graduation_target as u128 * (10_000 + GRADUATION_CUT_BPS) as u128 / 10_000)
        .map_err(|_| GlobberError::Overflow)?;
    let d = derive_launch(LaunchInput {
        market_supply: args.total_supply - creator_alloc,
        graduation_target: raise_target,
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
    // The opening glob (SPEC 14.8): opens at creation, guaranteed minimum, then a random close.
    l.open_live = true;
    l.open_glob_id = 0;
    l.open_slot = now;
    l.open_min_slots = cfg.opening_glob_slots;
    l.open_max_slots = cfg.opening_max_slots;
    l.open_threshold = cfg.opening_close_threshold;
    l.created_slot = now;
    l.bump = launch_bump;
    l.quote_vault_bump = ctx.bumps.quote_vault;
    l.fee_vault_bump = ctx.bumps.fee_vault;
    l.pool_authority_bump = ctx.bumps.pool_authority;

    emit!(LaunchCreated {
        launch: launch_key,
        mint: mint_key,
        creator: l.creator,
        q0: d.q0,
        t0: d.t0,
        graduation_quote: d.graduation_quote,
        creator_alloc,
        band_bps: args.band_bps,
        opening_glob_close_by: now + cfg.opening_max_slots as u64 - 1,
    });

    // Launch fee (SPEC 15.5): earned at once, kept in the fee vault until swept to ops.
    system_program::transfer(
        CpiContext::new(
            ctx.accounts.system_program.key(),
            system_program::Transfer { from: ctx.accounts.creator.to_account_info(), to: ctx.accounts.fee_vault.to_account_info() },
        ),
        LAUNCH_FEE,
    )?;
    ctx.accounts.launch.fees_accrued = LAUNCH_FEE;
    Ok(())
}

// ───────────────────────────── place_order ─────────────────────────────

#[event]
pub struct OrderPlaced {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub owner: Pubkey,
    pub nonce: u64,
    pub side: OrderSide,
    pub amount: u64,
    pub fee: u64,
    pub glob_buy_total: u64,
    pub glob_sell_total: u64,
}

#[derive(Accounts)]
#[instruction(nonce: u64)]
pub struct PlaceOrder<'info> {
    #[account(mut)]
    pub user: Signer<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(address = launch.mint)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    /// One fresh account per order. Re-sending the same nonce fails here, so a retry can never
    /// place the same order twice (SPEC 14.6).
    #[account(init, payer = user, space = 8 + Order::INIT_SPACE,
        seeds = [ORDER_SEED, launch.key().as_ref(), user.key().as_ref(), &nonce.to_le_bytes()], bump)]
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
    /// CHECK: optional. The `Glob` PDA of the closed-but-unrecorded glob. If it is the right one, its
    /// result is recorded here and this user fronts the rent (refunded at the last claim). Anything
    /// else is ignored: it can never make the order fail (SPEC 14.4).
    pub record_glob: Option<UncheckedAccount<'info>>,
}

pub fn place_order(
    ctx: Context<PlaceOrder>,
    nonce: u64,
    side: OrderSide,
    amount: u64,
    limit: Option<LimitPriceArg>,
    deadline_slot: Option<u64>,
) -> Result<()> {
    let now = Clock::get()?.slot;
    // The user's own guard against landing late (SPEC 14.4). Checked before anything else.
    if let Some(d) = deadline_slot {
        require!(now <= d, GlobberError::DeadlinePassed);
    }
    require!(amount > 0, GlobberError::OrderTooSmall);
    let launch_key = ctx.accounts.launch.key();
    let program_id = *ctx.program_id;
    let slot_hashes = ctx.accounts.slot_hashes.to_account_info();
    let a = &mut *ctx.accounts;

    // 1. If the open glob's time is up, close it now. This order does not fail for timing, so the
    //    close persists (SPEC 14.1: no more "looks open but closed" globs).
    advance(&mut a.launch, &launch_key, &slot_hashes, now)?;
    // 2. Opportunistic recording; if that freed the pending slot, the open glob may close too.
    if let Some(rg) = a.record_glob.as_ref() {
        let rg = rg.to_account_info();
        let user = a.user.to_account_info();
        let sys = a.system_program.to_account_info();
        if record_pending(&mut a.launch, &launch_key, &rg, &user, &sys, &program_id, false)? {
            advance(&mut a.launch, &launch_key, &slot_hashes, now)?;
        }
    }
    require!(a.launch.status == LaunchStatus::Curve, GlobberError::NotCurvePhase);
    // 3. Join the open glob, or open the next one at this slot.
    if !a.launch.open_live {
        open_next(&mut a.launch, now)?;
    }
    let glob_id = a.launch.open_glob_id;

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
            a.launch.open_buy_total,
            a.launch.open_sell_total,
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
            a.launch.open_buy_total = a.launch.open_buy_total.checked_add(amount).ok_or(GlobberError::Overflow)?;
            a.launch.open_buy_fee_total = a.launch.open_buy_fee_total.checked_add(fee).ok_or(GlobberError::Overflow)?;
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
            a.launch.open_sell_total = a.launch.open_sell_total.checked_add(amount).ok_or(GlobberError::Overflow)?;
        }
    }
    require!(
        a.launch.open_buy_total <= globber_math::clear::MAX_GLOB_TOTAL
            && a.launch.open_sell_total <= globber_math::clear::MAX_GLOB_TOTAL,
        GlobberError::Overflow
    );
    a.launch.open_order_count = a.launch.open_order_count.checked_add(1).ok_or(GlobberError::Overflow)?;

    let o = &mut a.order;
    o.launch = launch_key;
    o.glob_id = glob_id;
    o.owner = a.user.key();
    o.nonce = nonce;
    o.side = side;
    o.amount = amount;
    o.fee_paid = fee;
    o.bump = ctx.bumps.order;

    emit!(OrderPlaced {
        launch: launch_key,
        glob_id,
        owner: a.user.key(),
        nonce,
        side,
        amount,
        fee,
        glob_buy_total: a.launch.open_buy_total,
        glob_sell_total: a.launch.open_sell_total,
    });
    Ok(())
}

// ───────────────────────────── record_glob ─────────────────────────────

#[derive(Accounts)]
pub struct RecordGlob<'info> {
    /// Anyone (normally the claim-keeper). Fronts the `Glob` rent; refunded at its last claim.
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    /// CHECK: the `Glob` PDA for `glob_id`, checked and created in `record_pending`.
    #[account(mut)]
    pub glob: UncheckedAccount<'info>,
    /// CHECK: address checked against the SlotHashes sysvar id.
    #[account(address = SLOT_HASHES_ID)]
    pub slot_hashes: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

/// Permissionless: close the open glob if its time is up, and copy the closed glob's result into its
/// own `Glob` account so its orders can be delivered.
pub fn record_glob(ctx: Context<RecordGlob>, glob_id: u64) -> Result<()> {
    let now = Clock::get()?.slot;
    let launch_key = ctx.accounts.launch.key();
    let program_id = *ctx.program_id;
    let slot_hashes = ctx.accounts.slot_hashes.to_account_info();
    let a = &mut *ctx.accounts;
    advance(&mut a.launch, &launch_key, &slot_hashes, now)?;
    if !(a.launch.pending_live && a.launch.pending.glob_id == glob_id) {
        if a.launch.open_live && a.launch.open_glob_id == glob_id {
            return err!(GlobberError::GlobStillOpen);
        }
        return err!(GlobberError::WrongGlob);
    }
    let glob = a.glob.to_account_info();
    let payer = a.payer.to_account_info();
    let sys = a.system_program.to_account_info();
    record_pending(&mut a.launch, &launch_key, &glob, &payer, &sys, &program_id, true)?;
    // The open glob may have run past its close while the slot was occupied.
    advance(&mut a.launch, &launch_key, &slot_hashes, now)
}

// ───────────────────────────── claim ─────────────────────────────

#[event]
pub struct Claimed {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub owner: Pubkey,
    pub nonce: u64,
    pub tokens: u64,
    pub quote: u64,
    pub base_refund: u64,
}

#[derive(Accounts)]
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
    #[account(mut, close = owner, has_one = owner, has_one = launch,
        seeds = [ORDER_SEED, launch.key().as_ref(), owner.key().as_ref(), &order.nonce.to_le_bytes()], bump = order.bump)]
    pub order: Box<Account<'info, Order>>,
    /// Exists only once the order's glob is recorded.
    #[account(mut, has_one = launch, seeds = [GLOB_SEED, launch.key().as_ref(), &order.glob_id.to_le_bytes()], bump = glob.bump)]
    pub glob: Box<Account<'info, Glob>>,
    #[account(mut, associated_token::mint = mint, associated_token::authority = owner, associated_token::token_program = token_program)]
    pub owner_token: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [BASE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [QUOTE_VAULT_SEED, launch.key().as_ref()], bump = launch.quote_vault_bump)]
    pub quote_vault: Box<Account<'info, QuoteVault>>,
    #[account(mut, seeds = [FEE_VAULT_SEED, launch.key().as_ref()], bump = launch.fee_vault_bump)]
    pub fee_vault: Box<Account<'info, FeeVault>>,
    /// CHECK: receives the glob's rent when its last order is claimed.
    #[account(mut, address = glob.recorder)]
    pub recorder: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token2022>,
}

pub fn claim(ctx: Context<Claim>) -> Result<()> {
    let launch_key = ctx.accounts.launch.key();
    let a = &mut *ctx.accounts;
    let c = stored_clearing(&a.launch, &a.glob.result);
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
            a.glob.result.fee_refund_reserved =
                a.glob.result.fee_refund_reserved.checked_sub(f.fee_refund).ok_or(GlobberError::Overflow)?;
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

    emit!(Claimed {
        launch: launch_key,
        glob_id: a.order.glob_id,
        owner: a.order.owner,
        nonce: a.order.nonce,
        tokens,
        quote: lamports,
        base_refund
    });

    a.glob.unclaimed_count = a.glob.unclaimed_count.checked_sub(1).ok_or(GlobberError::Overflow)?;
    if a.glob.unclaimed_count == 0 {
        release_fee_reserve(&mut a.launch, &mut a.glob)?;
        a.glob.close(a.recorder.to_account_info())?;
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
