//! Shared logic (SPEC 5 and 14): closing the open glob inside `Launch`, recording closed globs into
//! their own `Glob` accounts, and lamport moves out of the vaults.

use anchor_lang::prelude::*;
use anchor_lang::system_program;
use globber_math::{buy_fees_earned, clear, Cap, ClearParams, Curve};

use crate::errors::GlobberError;
use crate::oracle::closed_at;
use crate::state::{Glob, GlobResult, Launch, LaunchStatus, GLOB_SEED};

pub fn clear_params(launch: &Launch) -> ClearParams {
    ClearParams { graduation_quote: launch.graduation_quote, band_bps: launch.band_bps }
}

pub fn curve(launch: &Launch) -> Curve {
    Curve { quote: launch.curve_quote, base: launch.curve_base }
}

#[event]
pub struct GlobSettled {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub open_slot: u64,
    pub close_slot: u64,
    pub order_count: u32,
    pub buy_total: u64,
    pub sell_total: u64,
    pub buy_eff: u64,
    pub sell_eff: u64,
    pub price_num: u128,
    pub price_den: u128,
    pub curve_quote: u64,
    pub curve_base: u64,
    pub graduates: bool,
}

#[event]
pub struct GlobRecorded {
    pub launch: Pubkey,
    pub glob_id: u64,
    pub recorder: Pubkey,
}

/// If the open glob has closed, settle it in `Launch`: the curve moves and the price is final.
/// Its result goes into `pending`. If `pending` is still occupied (not recorded yet), the glob can't
/// settle and simply stays open (SPEC 14.4). Never fails because of timing.
pub fn advance(launch: &mut Launch, launch_key: &Pubkey, slot_hashes: &AccountInfo, now: u64) -> Result<()> {
    if !launch.open_live || launch.pending_live {
        return Ok(());
    }
    let closed = closed_at(
        slot_hashes,
        launch_key,
        launch.open_glob_id,
        launch.open_slot,
        launch.open_min_slots,
        launch.open_max_slots,
        launch.open_threshold,
        launch.open_checked_to,
        now,
    )?;
    let Some(close_slot) = closed else {
        launch.open_checked_to = launch.open_checked_to.max(now);
        return Ok(());
    };
    settle_open(launch, launch_key, close_slot)
}

fn settle_open(launch: &mut Launch, launch_key: &Pubkey, close_slot: u64) -> Result<()> {
    let (b, s) = (launch.open_buy_total, launch.open_sell_total);
    launch.open_live = false;
    // An empty glob (only possible for the opening glob) closes with nothing to record.
    if launch.open_order_count == 0 {
        return Ok(());
    }
    let c = clear(curve(launch), clear_params(launch), b, s).map_err(GlobberError::from)?;
    let earned = buy_fees_earned(&c, launch.open_buy_fee_total);
    launch.pending = GlobResult {
        glob_id: launch.open_glob_id,
        open_slot: launch.open_slot,
        close_slot,
        buy_total: b,
        sell_total: s,
        buy_fee_total: launch.open_buy_fee_total,
        fee_refund_reserved: launch.open_buy_fee_total - earned,
        order_count: launch.open_order_count,
        cap: match c.cap {
            Cap::None => 0,
            Cap::BandBuys => 1,
            Cap::BandSells => 2,
            Cap::Graduation => 3,
        },
        buy_eff: c.buy_eff,
        sell_eff: c.sell_eff,
        price_num: c.price_num,
        price_den: c.price_den,
        tokens_to_buyers: c.tokens_to_buyers,
        quote_to_sellers: c.quote_to_sellers,
    };
    launch.pending_live = true;
    launch.curve_quote = c.curve_after.quote;
    launch.curve_base = c.curve_after.base;
    // Buy fees: the filled share becomes earned; the rest stays reserved for refunds (SPEC 6.10).
    launch.fees_reserved = launch.fees_reserved.checked_sub(earned).ok_or(GlobberError::Overflow)?;
    launch.fees_accrued = launch.fees_accrued.checked_add(earned).ok_or(GlobberError::Overflow)?;
    if c.graduates() {
        launch.status = LaunchStatus::Graduating;
        launch.graduated_slot = Clock::get()?.slot; // every time: restarts reopen_curve's timer
    }
    emit!(GlobSettled {
        launch: *launch_key,
        glob_id: launch.open_glob_id,
        open_slot: launch.open_slot,
        close_slot,
        order_count: launch.open_order_count,
        buy_total: b,
        sell_total: s,
        buy_eff: c.buy_eff,
        sell_eff: c.sell_eff,
        price_num: c.price_num,
        price_den: c.price_den,
        curve_quote: c.curve_after.quote,
        curve_base: c.curve_after.base,
        graduates: c.graduates(),
    });
    Ok(())
}

/// Open the next glob at `now` with the normal length rule.
pub fn open_next(launch: &mut Launch, now: u64) -> Result<()> {
    launch.open_glob_id = launch.open_glob_id.checked_add(1).ok_or(GlobberError::Overflow)?;
    launch.open_live = true;
    launch.open_slot = now;
    launch.open_min_slots = launch.glob_min_slots;
    launch.open_max_slots = launch.glob_max_slots;
    launch.open_threshold = launch.close_threshold;
    launch.open_checked_to = 0;
    launch.open_buy_total = 0;
    launch.open_sell_total = 0;
    launch.open_buy_fee_total = 0;
    launch.open_order_count = 0;
    Ok(())
}

/// Copy the pending result into its `Glob` account, creating the account at `glob_info`.
///
/// `strict = false` (opportunistic, from `place_order`): a wrong, missing or unusable account is
/// ignored and returns Ok(false), so it can never make an order fail. `strict = true` (`record_glob`):
/// those cases are errors. Robust to a pre-funded PDA (lamports sent to the address beforehand).
pub fn record_pending<'info>(
    launch: &mut Launch,
    launch_key: &Pubkey,
    glob_info: &AccountInfo<'info>,
    payer: &AccountInfo<'info>,
    system: &AccountInfo<'info>,
    program_id: &Pubkey,
    strict: bool,
) -> Result<bool> {
    let skip = |e: GlobberError| -> Result<bool> {
        if strict {
            Err(e.into())
        } else {
            Ok(false)
        }
    };
    if !launch.pending_live {
        return skip(GlobberError::GlobStillOpen);
    }
    let id = launch.pending.glob_id.to_le_bytes();
    let (expected, bump) = Pubkey::find_program_address(&[GLOB_SEED, launch_key.as_ref(), &id], program_id);
    if *glob_info.key != expected {
        return skip(GlobberError::WrongGlob);
    }
    if *glob_info.owner != system_program::ID || glob_info.data_len() != 0 || !glob_info.is_writable {
        return skip(GlobberError::WrongGlob);
    }
    let space = 8 + Glob::INIT_SPACE;
    let rent = Rent::get()?.minimum_balance(space);
    let have = glob_info.lamports();
    let seeds: &[&[u8]] = &[GLOB_SEED, launch_key.as_ref(), &id, &[bump]];
    if have < rent {
        system_program::transfer(
            CpiContext::new(*system.key, system_program::Transfer { from: payer.clone(), to: glob_info.clone() }),
            rent - have,
        )?;
    }
    system_program::allocate(
        CpiContext::new_with_signer(*system.key, system_program::Allocate { account_to_allocate: glob_info.clone() }, &[seeds]),
        space as u64,
    )?;
    system_program::assign(
        CpiContext::new_with_signer(*system.key, system_program::Assign { account_to_assign: glob_info.clone() }, &[seeds]),
        program_id,
    )?;
    let g = Glob {
        launch: *launch_key,
        result: launch.pending,
        unclaimed_count: launch.pending.order_count,
        recorder: *payer.key,
        bump,
    };
    let mut data = glob_info.try_borrow_mut_data()?;
    let mut w: &mut [u8] = &mut data[..];
    g.try_serialize(&mut w)?;
    drop(data);
    launch.pending_live = false;
    emit!(GlobRecorded { launch: *launch_key, glob_id: launch.pending.glob_id, recorder: *payer.key });
    Ok(true)
}

/// Rebuild the math crate's clearing result from a recorded glob, for per-order fills.
pub fn stored_clearing(launch: &Launch, g: &GlobResult) -> globber_math::Clearing {
    globber_math::Clearing {
        buy_total: g.buy_total,
        sell_total: g.sell_total,
        buy_eff: g.buy_eff,
        sell_eff: g.sell_eff,
        price_num: g.price_num,
        price_den: g.price_den,
        tokens_to_buyers: g.tokens_to_buyers,
        quote_to_sellers: g.quote_to_sellers,
        curve_before: curve(launch), // unused by fills
        curve_after: curve(launch),  // unused by fills
        cap: match g.cap {
            1 => Cap::BandBuys,
            2 => Cap::BandSells,
            3 => Cap::Graduation,
            _ => Cap::None,
        },
    }
}

/// Release whatever a fully claimed glob still reserves for fee refunds (rounding dust) into earned fees.
pub fn release_fee_reserve(launch: &mut Launch, glob: &mut Glob) -> Result<()> {
    let left = glob.result.fee_refund_reserved;
    glob.result.fee_refund_reserved = 0;
    launch.fees_reserved = launch.fees_reserved.checked_sub(left).ok_or(GlobberError::Overflow)?;
    launch.fees_accrued = launch.fees_accrued.checked_add(left).ok_or(GlobberError::Overflow)?;
    Ok(())
}

/// Move lamports out of a program-owned vault, never below its rent-exempt minimum.
pub fn pay_from_vault(vault: &AccountInfo, to: &AccountInfo, lamports: u64) -> Result<()> {
    if lamports == 0 {
        return Ok(());
    }
    let min = Rent::get()?.minimum_balance(vault.data_len());
    let available = vault.lamports().checked_sub(min).ok_or(GlobberError::VaultShort)?;
    require!(available >= lamports, GlobberError::VaultShort);
    **vault.try_borrow_mut_lamports()? -= lamports;
    **to.try_borrow_mut_lamports()? = to.lamports().checked_add(lamports).ok_or(GlobberError::Overflow)?;
    Ok(())
}
