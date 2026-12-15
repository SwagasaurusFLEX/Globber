//! `graduate` (SPEC 8.2) and `claim_vested` (SPEC 10).

use anchor_lang::prelude::*;
use anchor_lang::system_program;
use anchor_spl::associated_token::AssociatedToken;
use anchor_spl::token::{self, Token};
use anchor_spl::token_2022::{self, Token2022, TransferChecked};
use anchor_spl::token_interface::{Mint, TokenAccount};

use crate::errors::GlobberError;
use crate::logic::pay_from_vault;
use crate::raydium::{self, AMM_CONFIG, CPMM_PROGRAM, NATIVE_MINT, OBSERVATION_LEN, POOL_STATE_LEN, SPL_ACCOUNT_LEN, SPL_MINT_LEN};
use crate::state::*;

#[event]
pub struct Graduated {
    pub launch: Pubkey,
    pub amm_pool: Pubkey,
    pub raise: u64,
    pub pool_costs: u64,
    pub pool_quote_in: u64,
    pub pool_base_in: u64,
    pub lp_burned: u64,
    pub tokens_burned: u64,
    /// The graduation cut moved to the fee vault (SPEC 15.6).
    pub globber_cut: u64,
}

#[derive(Accounts)]
pub struct Graduate<'info> {
    /// Anyone. Fronts the rent of the temporary wSOL account and gets it back in the same instruction.
    #[account(mut)]
    pub payer: Signer<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(mut, address = launch.mint)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [QUOTE_VAULT_SEED, launch.key().as_ref()], bump = launch.quote_vault_bump)]
    pub quote_vault: Box<Account<'info, QuoteVault>>,
    #[account(mut, seeds = [BASE_VAULT_SEED, launch.key().as_ref()], bump)]
    pub base_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(mut, seeds = [POOL_VAULT_SEED, launch.key().as_ref()], bump)]
    pub pool_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    /// CHECK: system-owned PDA with no data; the Raydium pool creator. Seeds checked.
    #[account(mut, seeds = [POOL_AUTHORITY_SEED, launch.key().as_ref()], bump = launch.pool_authority_bump)]
    pub pool_authority: UncheckedAccount<'info>,
    /// CHECK: temporary wSOL account, created and closed here. Seeds checked.
    #[account(mut, seeds = [GRAD_WSOL_SEED, launch.key().as_ref()], bump)]
    pub grad_wsol: UncheckedAccount<'info>,
    /// CHECK: the wSOL mint.
    #[account(address = NATIVE_MINT)]
    pub native_mint: UncheckedAccount<'info>,
    /// CHECK: checked against the compiled-in AmmConfig address and owner in `read_amm_config`.
    #[account(address = AMM_CONFIG)]
    pub amm_config: UncheckedAccount<'info>,
    /// CHECK: Raydium's vault and LP-mint authority PDA (Raydium checks it).
    pub amm_authority: UncheckedAccount<'info>,
    /// CHECK: the pool-state account: this program's PDA, signed for in the CPI. Seeds checked.
    #[account(mut, seeds = [AMM_POOL_SEED, launch.key().as_ref()], bump)]
    pub amm_pool: UncheckedAccount<'info>,
    /// CHECK: Raydium LP mint PDA (Raydium checks the seeds).
    #[account(mut)]
    pub lp_mint: UncheckedAccount<'info>,
    /// CHECK: the pool authority's LP associated token account; address checked in the handler.
    #[account(mut)]
    pub lp_token: UncheckedAccount<'info>,
    /// CHECK: Raydium pool vault for token 0 (Raydium checks the seeds).
    #[account(mut)]
    pub token_0_vault: UncheckedAccount<'info>,
    /// CHECK: Raydium pool vault for token 1 (Raydium checks the seeds).
    #[account(mut)]
    pub token_1_vault: UncheckedAccount<'info>,
    /// CHECK: Raydium's create-fee receiver (Raydium checks the address).
    #[account(mut)]
    pub create_pool_fee: UncheckedAccount<'info>,
    /// CHECK: Raydium observation PDA (Raydium checks the seeds).
    #[account(mut)]
    pub observation: UncheckedAccount<'info>,
    pub spl_token_program: Program<'info, Token>,
    pub token_program: Program<'info, Token2022>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    /// CHECK: the rent sysvar, passed through to Raydium.
    #[account(address = anchor_lang::solana_program::rent::ID)]
    pub rent: UncheckedAccount<'info>,
    /// CHECK: the Raydium CPMM program (compiled-in address).
    #[account(address = CPMM_PROGRAM)]
    pub cpmm_program: UncheckedAccount<'info>,
    /// Receives the graduation cut (SPEC 15.6). Appended last so older account lists only grow.
    #[account(mut, seeds = [FEE_VAULT_SEED, launch.key().as_ref()], bump = launch.fee_vault_bump)]
    pub fee_vault: Box<Account<'info, FeeVault>>,
}

pub fn graduate(ctx: Context<Graduate>) -> Result<()> {
    let a = &mut *ctx.accounts;
    require!(a.launch.status == LaunchStatus::Graduating, GlobberError::NotGraduating);
    require!(!a.launch.open_live, GlobberError::NotGraduating);
    let launch_key = a.launch.key();
    let mint_key = a.launch.mint;

    // 1. What the pool creation costs, paid from the raise (SPEC 8.2 step 2).
    let cfg = raydium::read_amm_config(&a.amm_config.to_account_info())?;
    require!(!cfg.disable_create_pool, GlobberError::AmmCreateDisabled);
    let rent = Rent::get()?;
    let costs = [
        cfg.create_pool_fee,
        rent.minimum_balance(POOL_STATE_LEN),
        rent.minimum_balance(OBSERVATION_LEN),
        rent.minimum_balance(SPL_MINT_LEN),    // LP mint
        rent.minimum_balance(SPL_ACCOUNT_LEN), // pool authority's LP token account
        rent.minimum_balance(SPL_ACCOUNT_LEN), // pool wSOL vault
        rent.minimum_balance(SPL_ACCOUNT_LEN), // pool coin vault (our mint needs no account extensions)
    ]
    .iter()
    .try_fold(0u64, |s, x| s.checked_add(*x))
    .ok_or(GlobberError::Overflow)?;
    let raise = a.launch.curve_quote.checked_sub(a.launch.q0).ok_or(GlobberError::Overflow)?;
    // The graduation cut (SPEC 15.6): the raise is pool target × (1 + cut), so the pool's share is
    // raise / (1 + cut), rounded up in the pool's favor; the rest is the cut.
    let pool_share = (raise as u128 * 10_000).div_ceil(10_000 + GRADUATION_CUT_BPS as u128) as u64;
    let cut = raise - pool_share;
    let quote_in = pool_share.checked_sub(costs).ok_or(GlobberError::RaiseTooSmall)?;
    require!(quote_in > 0, GlobberError::RaiseTooSmall);

    // 2. Tokens so the pool opens at the curve's final spot price (SPEC 8.2 step 3).
    let exact = quote_in as u128 * a.launch.curve_base as u128 / a.launch.curve_quote as u128;
    let base_in = (exact as u64).min(a.pool_vault.amount);
    require!(base_in > 0, GlobberError::RaiseTooSmall);

    let launch_seeds: &[&[u8]] = &[LAUNCH_SEED, mint_key.as_ref(), &[a.launch.bump]];
    let pa_bump = a.launch.pool_authority_bump;
    let pa_seeds: &[&[u8]] = &[POOL_AUTHORITY_SEED, launch_key.as_ref(), &[pa_bump]];
    let wsol_bump = ctx.bumps.grad_wsol;
    let wsol_seeds: &[&[u8]] = &[GRAD_WSOL_SEED, launch_key.as_ref(), &[wsol_bump]];
    let pool_bump = ctx.bumps.amm_pool;
    let pool_seeds: &[&[u8]] = &[AMM_POOL_SEED, launch_key.as_ref(), &[pool_bump]];

    // 3. Temporary wSOL account owned by the pool authority; the payer fronts its rent.
    //    Its address is predictable, so anyone can send lamports to it first, and create_account refuses
    //    an address that holds lamports: that would block graduation forever. So top up, allocate and
    //    assign instead (as record_pending does for globs). Any pre-funded lamports become part of the
    //    wSOL balance, stay behind when Raydium takes quote_in, and go to the payer when the account closes.
    {
        let wsol_info = a.grad_wsol.to_account_info();
        require!(
            *wsol_info.owner == system_program::ID && wsol_info.data_len() == 0,
            GlobberError::BadAmmAccount
        );
        let need = rent.minimum_balance(SPL_ACCOUNT_LEN);
        let have = wsol_info.lamports();
        if have < need {
            system_program::transfer(
                CpiContext::new(
                    a.system_program.key(),
                    system_program::Transfer { from: a.payer.to_account_info(), to: wsol_info.clone() },
                ),
                need - have,
            )?;
        }
        system_program::allocate(
            CpiContext::new_with_signer(
                a.system_program.key(),
                system_program::Allocate { account_to_allocate: wsol_info.clone() },
                &[wsol_seeds],
            ),
            SPL_ACCOUNT_LEN as u64,
        )?;
        system_program::assign(
            CpiContext::new_with_signer(
                a.system_program.key(),
                system_program::Assign { account_to_assign: wsol_info.clone() },
                &[wsol_seeds],
            ),
            &token::ID,
        )?;
    }
    token::initialize_account3(CpiContext::new(
        a.spl_token_program.key(),
        token::InitializeAccount3 {
            account: a.grad_wsol.to_account_info(),
            mint: a.native_mint.to_account_info(),
            authority: a.pool_authority.to_account_info(),
        },
    ))?;

    // 4. Move the raise out of the trading vault to the pool creator, which then wraps quote_in as wSOL
    //    and keeps `costs` for Raydium. A direct lamport move must be balanced within the next CPI's
    //    listed accounts, so the system transfer also lists the trading vault (the system program
    //    ignores extra accounts).
    pay_from_vault(&a.quote_vault.to_account_info(), &a.pool_authority.to_account_info(), pool_share)?;
    let mut transfer = anchor_lang::solana_program::system_instruction::transfer(a.pool_authority.key, a.grad_wsol.key, quote_in);
    transfer.accounts.push(AccountMeta::new(a.quote_vault.key(), false));
    anchor_lang::solana_program::program::invoke_signed(
        &transfer,
        &[a.pool_authority.to_account_info(), a.grad_wsol.to_account_info(), a.quote_vault.to_account_info()],
        &[pa_seeds],
    )?;
    token::sync_native(CpiContext::new(a.spl_token_program.key(), token::SyncNative { account: a.grad_wsol.to_account_info() }))?;

    // 5. Create the pool. Raydium requires token_0 < token_1 by key bytes.
    let native = a.native_mint.to_account_info();
    let coin = a.mint.to_account_info();
    let wsol = a.grad_wsol.to_account_info();
    let pool_tokens = a.pool_vault.to_account_info();
    let spl = a.spl_token_program.to_account_info();
    let t22 = a.token_program.to_account_info();
    let native_first = NATIVE_MINT.to_bytes() < mint_key.to_bytes();
    let (m0, m1, c0, c1, p0, p1, amt0, amt1) = if native_first {
        (&native, &coin, &wsol, &pool_tokens, &spl, &t22, quote_in, base_in)
    } else {
        (&coin, &native, &pool_tokens, &wsol, &t22, &spl, base_in, quote_in)
    };
    let pool_authority = a.pool_authority.to_account_info();
    raydium::initialize(
        raydium::InitializeAccounts {
            creator: &pool_authority,
            amm_config: &a.amm_config.to_account_info(),
            authority: &a.amm_authority.to_account_info(),
            pool_state: &a.amm_pool.to_account_info(),
            token_0_mint: m0,
            token_1_mint: m1,
            lp_mint: &a.lp_mint.to_account_info(),
            creator_token_0: c0,
            creator_token_1: c1,
            creator_lp_token: &a.lp_token.to_account_info(),
            token_0_vault: &a.token_0_vault.to_account_info(),
            token_1_vault: &a.token_1_vault.to_account_info(),
            create_pool_fee: &a.create_pool_fee.to_account_info(),
            observation_state: &a.observation.to_account_info(),
            token_program: &spl,
            token_0_program: p0,
            token_1_program: p1,
            associated_token_program: &a.associated_token_program.to_account_info(),
            system_program: &a.system_program.to_account_info(),
            rent: &a.rent.to_account_info(),
            cpmm_program: &a.cpmm_program.to_account_info(),
        },
        amt0,
        amt1,
        0, // open_time: Raydium sets it to now + 1
        &[pa_seeds, pool_seeds],
    )?;

    // 6. Burn every LP token (SPEC 8.1: LP burned, not Burn & Earn).
    let expected_lp_token = Pubkey::find_program_address(
        &[a.pool_authority.key.as_ref(), token::ID.as_ref(), a.lp_mint.key.as_ref()],
        &anchor_spl::associated_token::ID,
    )
    .0;
    require_keys_eq!(a.lp_token.key(), expected_lp_token, GlobberError::BadAmmAccount);
    let lp_amount = {
        let d = a.lp_token.try_borrow_data()?;
        require!(d.len() >= 72, GlobberError::BadAmmAccount);
        u64::from_le_bytes(d[64..72].try_into().unwrap())
    };
    token::burn(
        CpiContext::new_with_signer(
            a.spl_token_program.key(),
            token::Burn { mint: a.lp_mint.to_account_info(), from: a.lp_token.to_account_info(), authority: pool_authority.clone() },
            &[pa_seeds],
        ),
        lp_amount,
    )?;

    // 7. Close the temporary wSOL account (empty now) back to the payer.
    token::close_account(CpiContext::new_with_signer(
        a.spl_token_program.key(),
        token::CloseAccount { account: wsol.clone(), destination: a.payer.to_account_info(), authority: pool_authority.clone() },
        &[pa_seeds],
    ))?;

    // 8. Anything left with the pool creator (only if someone pre-funded one of Raydium's addresses)
    //    goes back to the trading vault.
    let leftover = pool_authority.lamports();
    if leftover > 0 {
        system_program::transfer(
            CpiContext::new_with_signer(
                a.system_program.key(),
                system_program::Transfer { from: pool_authority.clone(), to: a.quote_vault.to_account_info() },
                &[pa_seeds],
            ),
            leftover,
        )?;
    }

    // 9. Burn the unused pool reserve and the unsold curve-sale tokens (SPEC 8.2 step 5).
    //    base_vault started at t0 - floor(k0/C) and the curve has paid out t0 - curve_base net, so the
    //    unsold part is curve_base - floor(k0/C) = curve_base - (t0 - base_vault_amount). Everything
    //    else in base_vault is owed to holders of unclaimed orders.
    a.pool_vault.reload()?;
    let pool_left = a.pool_vault.amount;
    if pool_left > 0 {
        token_2022::burn(
            CpiContext::new_with_signer(
                a.token_program.key(),
                token_2022::Burn { mint: a.mint.to_account_info(), from: a.pool_vault.to_account_info(), authority: pool_authority.clone() },
                &[pa_seeds],
            ),
            pool_left,
        )?;
    }
    let virtual_only = a.launch.t0.checked_sub(a.launch.base_vault_amount).ok_or(GlobberError::Overflow)?;
    let unsold = a.launch.curve_base.checked_sub(virtual_only).ok_or(GlobberError::VaultShort)?;
    if unsold > 0 {
        token_2022::burn(
            CpiContext::new_with_signer(
                a.token_program.key(),
                token_2022::Burn { mint: a.mint.to_account_info(), from: a.base_vault.to_account_info(), authority: a.launch.to_account_info() },
                &[launch_seeds],
            ),
            unsold,
        )?;
    }

    // 10. The graduation cut (SPEC 15.6): the trading vault keeps it until here, after the last CPI, because a
    //     direct lamport move must balance before any CPI that doesn't list both accounts.
    pay_from_vault(&a.quote_vault.to_account_info(), &a.fee_vault.to_account_info(), cut)?;
    a.launch.fees_accrued = a.launch.fees_accrued.checked_add(cut).ok_or(GlobberError::Overflow)?;

    let l = &mut a.launch;
    l.status = LaunchStatus::Graduated;
    l.graduated_slot = Clock::get()?.slot;
    l.amm_pool = a.amm_pool.key();
    l.pool_quote_in = quote_in;
    l.pool_base_in = base_in;
    l.pool_costs = costs;
    l.burned_at_graduation = pool_left.checked_add(unsold).ok_or(GlobberError::Overflow)?;
    emit!(Graduated {
        launch: launch_key,
        amm_pool: l.amm_pool,
        raise,
        pool_costs: costs,
        pool_quote_in: quote_in,
        pool_base_in: base_in,
        lp_burned: lp_amount,
        tokens_burned: l.burned_at_graduation,
        globber_cut: cut,
    });
    Ok(())
}

// ───────────────────────────── claim_vested ─────────────────────────────

#[derive(Accounts)]
pub struct ClaimVested<'info> {
    #[account(mut)]
    pub creator: Signer<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump, has_one = creator)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(address = launch.mint)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [VESTING_VAULT_SEED, launch.key().as_ref()], bump)]
    pub vesting_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    #[account(init_if_needed, payer = creator, associated_token::mint = mint, associated_token::authority = creator,
        associated_token::token_program = token_program)]
    pub creator_token: Box<InterfaceAccount<'info, TokenAccount>>,
    pub token_program: Program<'info, Token2022>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

/// Amount vested at `now`: nothing until graduation + cliff, then linear over `duration` slots.
pub fn vested_amount(alloc: u64, graduated_slot: u64, cliff: u64, duration: u64, now: u64) -> u64 {
    let start = graduated_slot.saturating_add(cliff);
    if now < start {
        return 0;
    }
    if duration == 0 {
        return alloc;
    }
    let elapsed = (now - start).min(duration);
    (alloc as u128 * elapsed as u128 / duration as u128) as u64
}

pub fn claim_vested(ctx: Context<ClaimVested>) -> Result<()> {
    let a = &mut *ctx.accounts;
    require!(a.launch.status == LaunchStatus::Graduated, GlobberError::NotGraduated);
    let now = Clock::get()?.slot;
    let l = &a.launch;
    let vested = vested_amount(l.creator_alloc, l.graduated_slot, l.vest_cliff_slots, l.vest_duration_slots, now);
    // After a burn (burn_allocation lowers creator_alloc), the vested amount can sit below what was
    // already claimed for a while: nothing is claimable until the schedule catches up.
    let claimable = vested.saturating_sub(l.creator_claimed);
    require!(claimable > 0, GlobberError::NothingVested);
    let mint_key = l.mint;
    let seeds: &[&[u8]] = &[LAUNCH_SEED, mint_key.as_ref(), &[l.bump]];
    token_2022::transfer_checked(
        CpiContext::new_with_signer(
            a.token_program.key(),
            TransferChecked {
                from: a.vesting_vault.to_account_info(),
                mint: a.mint.to_account_info(),
                to: a.creator_token.to_account_info(),
                authority: a.launch.to_account_info(),
            },
            &[seeds],
        ),
        claimable,
        DECIMALS,
    )?;
    a.launch.creator_claimed = vested;
    Ok(())
}

// ───────────────────────────── burn_allocation ─────────────────────────────

#[event]
pub struct AllocationBurned {
    pub launch: Pubkey,
    pub amount: u64,
    /// Allocation left (claimed + still locked) after this burn.
    pub creator_alloc: u64,
}

#[derive(Accounts)]
pub struct BurnAllocation<'info> {
    pub creator: Signer<'info>,
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump, has_one = creator)]
    pub launch: Box<Account<'info, Launch>>,
    #[account(mut, address = launch.mint)]
    pub mint: Box<InterfaceAccount<'info, Mint>>,
    #[account(mut, seeds = [VESTING_VAULT_SEED, launch.key().as_ref()], bump)]
    pub vesting_vault: Box<InterfaceAccount<'info, TokenAccount>>,
    pub token_program: Program<'info, Token2022>,
}

/// Creator: permanently burn `amount` of the creator allocation that is still in the vesting vault
/// (locked or vested-but-unclaimed). Any phase. Lowers the allocation, so the vesting schedule now
/// runs over what is left; the mint's supply drops by `amount`.
pub fn burn_allocation(ctx: Context<BurnAllocation>, amount: u64) -> Result<()> {
    let a = &mut *ctx.accounts;
    let left = a.launch.creator_alloc.checked_sub(a.launch.creator_claimed).ok_or(GlobberError::Overflow)?;
    require!(amount > 0 && amount <= left, GlobberError::BadBurnAmount);
    let mint_key = a.launch.mint;
    let seeds: &[&[u8]] = &[LAUNCH_SEED, mint_key.as_ref(), &[a.launch.bump]];
    token_2022::burn(
        CpiContext::new_with_signer(
            a.token_program.key(),
            token_2022::Burn { mint: a.mint.to_account_info(), from: a.vesting_vault.to_account_info(), authority: a.launch.to_account_info() },
            &[seeds],
        ),
        amount,
    )?;
    a.launch.creator_alloc -= amount;
    emit!(AllocationBurned { launch: a.launch.key(), amount, creator_alloc: a.launch.creator_alloc });
    Ok(())
}

// ───────────── reopen_curve (SPEC 8.5) ─────────────

#[event]
pub struct CurveReopened {
    pub launch: Pubkey,
    /// When it entered Graduating, and when trading reopened.
    pub graduating_slot: u64,
    pub slot: u64,
}

#[derive(Accounts)]
pub struct ReopenCurve<'info> {
    #[account(mut, seeds = [LAUNCH_SEED, launch.mint.as_ref()], bump = launch.bump)]
    pub launch: Box<Account<'info, Launch>>,
}

/// Permissionless escape hatch: a launch stuck in Graduating for `REOPEN_AFTER_SLOTS` (graduate keeps failing)
/// goes back to normal curve trading. Nothing else changes: the curve, vaults, fees and unclaimed orders are as
/// they were. Buys that reach the target again send it back to Graduating, which restarts the timer.
pub fn reopen_curve(ctx: Context<ReopenCurve>) -> Result<()> {
    let l = &mut ctx.accounts.launch;
    require!(l.status == LaunchStatus::Graduating, GlobberError::NotGraduating);
    let now = Clock::get()?.slot;
    let due = l.graduated_slot.checked_add(REOPEN_AFTER_SLOTS).ok_or(GlobberError::Overflow)?;
    require!(now >= due, GlobberError::ReopenTooEarly);
    l.status = LaunchStatus::Curve;
    emit!(CurveReopened { launch: l.key(), graduating_slot: l.graduated_slot, slot: now });
    l.graduated_slot = 0;
    Ok(())
}
