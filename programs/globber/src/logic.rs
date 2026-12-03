//! Shared logic: lazy settlement (SPEC 5 `advance`) and lamport moves out of the quote vault.

use anchor_lang::prelude::*;
use globber_math::{buy_fees_earned, clear, Cap, ClearParams, Curve};

use crate::errors::GlobberError;
use crate::oracle::closed_at;
use crate::state::{Glob, Launch, LaunchStatus};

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
    pub close_slot: u64,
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

/// If the launch's current glob has closed and isn't settled, settle it. `glob` must be that glob.
/// Returns true if the current glob is (now) settled.
pub fn advance(launch: &mut Launch, launch_key: &Pubkey, glob: &mut Glob, slot_hashes: &AccountInfo, now: u64) -> Result<bool> {
    if launch.current_settled {
        return Ok(true);
    }
    require!(glob.glob_id == launch.current_glob_id && glob.launch == *launch_key, GlobberError::WrongGlob);
    let closed = closed_at(
        slot_hashes,
        launch_key,
        glob.glob_id,
        launch.current_open_slot,
        launch.current_min_slots,
        launch.current_max_slots,
        launch.close_threshold,
        now,
    )?;
    let Some(close_slot) = closed else { return Ok(false) };
    settle(launch, launch_key, glob, close_slot)?;
    Ok(true)
}

fn settle(launch: &mut Launch, launch_key: &Pubkey, glob: &mut Glob, close_slot: u64) -> Result<()> {
    // An empty glob (only possible for the opening glob) settles as a no-op at the spot price.
    if glob.buy_total == 0 && glob.sell_total == 0 {
        glob.settled = true;
        glob.close_slot = close_slot;
        glob.price_num = launch.curve_quote as u128;
        glob.price_den = launch.curve_base as u128;
        launch.current_settled = true;
        return Ok(());
    }
    let c = clear(curve(launch), clear_params(launch), glob.buy_total, glob.sell_total).map_err(GlobberError::from)?;
    glob.settled = true;
    glob.close_slot = close_slot;
    glob.buy_eff = c.buy_eff;
    glob.sell_eff = c.sell_eff;
    glob.price_num = c.price_num;
    glob.price_den = c.price_den;
    glob.tokens_to_buyers = c.tokens_to_buyers;
    glob.quote_to_sellers = c.quote_to_sellers;
    glob.cap = match c.cap {
        Cap::None => 0,
        Cap::BandBuys => 1,
        Cap::BandSells => 2,
        Cap::Graduation => 3,
    };
    launch.curve_quote = c.curve_after.quote;
    launch.curve_base = c.curve_after.base;
    // Buy fees: the filled share becomes earned; the rest stays reserved for refunds (SPEC 6.10).
    let earned = buy_fees_earned(&c, glob.buy_fee_total);
    glob.fee_refund_reserved = glob.buy_fee_total - earned;
    launch.fees_reserved = launch.fees_reserved.checked_sub(earned).ok_or(GlobberError::Overflow)?;
    launch.fees_accrued = launch.fees_accrued.checked_add(earned).ok_or(GlobberError::Overflow)?;
    launch.current_settled = true;
    if c.graduates() {
        launch.status = LaunchStatus::Graduating;
    }
    emit!(GlobSettled {
        launch: *launch_key,
        glob_id: glob.glob_id,
        close_slot,
        buy_total: c.buy_total,
        sell_total: c.sell_total,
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

/// Rebuild the math crate's clearing result from a settled glob, for per-order fills.
pub fn stored_clearing(launch: &Launch, glob: &Glob) -> globber_math::Clearing {
    globber_math::Clearing {
        buy_total: glob.buy_total,
        sell_total: glob.sell_total,
        buy_eff: glob.buy_eff,
        sell_eff: glob.sell_eff,
        price_num: glob.price_num,
        price_den: glob.price_den,
        tokens_to_buyers: glob.tokens_to_buyers,
        quote_to_sellers: glob.quote_to_sellers,
        curve_before: curve(launch), // unused by fills
        curve_after: curve(launch),  // unused by fills
        cap: match glob.cap {
            1 => Cap::BandBuys,
            2 => Cap::BandSells,
            3 => Cap::Graduation,
            _ => Cap::None,
        },
    }
}

/// Release whatever a fully claimed glob still reserves for fee refunds (rounding dust) into earned fees.
pub fn release_fee_reserve(launch: &mut Launch, glob: &mut Glob) -> Result<()> {
    let left = glob.fee_refund_reserved;
    glob.fee_refund_reserved = 0;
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
