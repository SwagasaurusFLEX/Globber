//! Uniform-price glob clearing on a constant-product curve (SPEC.md 6.3–6.8, 6.10).
//!
//! Every function here is a pure function of the curve state, the launch parameters and glob
//! *totals*. Nothing depends on the order orders arrived in, so permuting a glob's orders cannot
//! change any result (property P7).

use crate::u256::{cmp_products, mul_div, mul_div_ceil};
use crate::MathError;
use core::cmp::Ordering;

/// Basis-point denominator.
pub const BPS: u128 = 10_000;

/// Largest buy or sell total a single glob may hold (keeps every product inside 256 bits, SPEC 6.11).
pub const MAX_GLOB_TOTAL: u64 = 1 << 62;

/// Hard limit on graduation-cap search steps (SPEC 6.7 shows at most 3 under the slope bounds).
pub const MAX_CAP_STEPS: u32 = 8;

/// Virtual reserves of the bonding curve. Price = quote / base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curve {
    /// Virtual quote reserve Q (real quote raised + Q0).
    pub quote: u64,
    /// Virtual base reserve T.
    pub base: u64,
}

/// Launch-level constants the clearing needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearParams {
    /// C = Q0 + G: virtual quote at which the launch graduates.
    pub graduation_quote: u64,
    /// Per-glob price band in basis points. 0 = off.
    pub band_bps: u16,
}

/// Which cap, if any, limited the glob.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    None,
    /// Buys filled pro-rata so the price stays <= the band ceiling.
    BandBuys,
    /// Sells filled pro-rata so the price stays >= the band floor.
    BandSells,
    /// Buys filled pro-rata so the curve lands on the graduation target. The launch graduates.
    Graduation,
}

/// Result of clearing one glob. These are the constants stored in the `Glob` account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clearing {
    pub buy_total: u64,
    pub sell_total: u64,
    /// B_e: buy quote that actually fills.
    pub buy_eff: u64,
    /// S_e: sell base that actually fills.
    pub sell_eff: u64,
    /// Pn = Q + B_e. Clearing price = price_num / price_den (quote per base unit).
    pub price_num: u128,
    /// Pd = T + S_e.
    pub price_den: u128,
    /// TB: base owed to all buyers together.
    pub tokens_to_buyers: u64,
    /// QS: quote (gross of seller fee) owed to all sellers together.
    pub quote_to_sellers: u64,
    pub curve_before: Curve,
    pub curve_after: Curve,
    pub cap: Cap,
}

impl Clearing {
    pub fn graduates(&self) -> bool {
        self.cap == Cap::Graduation
    }
}

/// Integer curve quote after clearing with effective buys `x` and effective sells `s_e`:
/// Q + x - floor(s_e * (Q + x) / (T + s_e)).
fn quote_after(curve: Curve, s_e: u64, x: u64) -> Result<u128, MathError> {
    let pn = curve.quote as u128 + x as u128;
    let pd = curve.base as u128 + s_e as u128;
    let qs = mul_div(s_e as u128, pn, pd).ok_or(MathError::Overflow)?;
    Ok(pn - qs)
}

/// Clear one glob. `buy_total` = B (quote, net of fee), `sell_total` = S (base).
pub fn clear(curve: Curve, params: ClearParams, buy_total: u64, sell_total: u64) -> Result<Clearing, MathError> {
    let (q, t) = (curve.quote as u128, curve.base as u128);
    if q == 0 || t == 0 {
        return Err(MathError::InvalidCurve);
    }
    // A curve can sit exactly on the target: a launch whose graduation failed reopens trading there
    // (`reopen_curve`). Then a sell-dominant glob clears as usual and a buy-dominant one fills no buys and
    // graduates again. Only a curve past the target is invalid.
    if curve.quote > params.graduation_quote {
        return Err(MathError::AlreadyGraduated);
    }
    if buy_total == 0 && sell_total == 0 {
        return Err(MathError::EmptyGlob);
    }
    if buy_total > MAX_GLOB_TOTAL || sell_total > MAX_GLOB_TOTAL {
        return Err(MathError::Overflow);
    }
    let (b, s) = (buy_total as u128, sell_total as u128);
    let mut b_e = buy_total;
    let mut s_e = sell_total;
    let mut cap = Cap::None;

    // 1. Price band (SPEC 6.7). P0 = Q/T, hi = P0 (1+β), lo = P0 / (1+β).
    if params.band_bps > 0 {
        let up = BPS + params.band_bps as u128;
        // Uncapped p > hi  <=>  (Q+B) * BPS * T > Q * up * (T+S)
        if cmp_products((q + b) * BPS, t, q * up, t + s) == Ordering::Greater {
            let bound = mul_div(q * up, t + s, BPS * t).ok_or(MathError::Overflow)?;
            let b_band = bound - q; // bound >= Q because up >= BPS
            b_e = b_band.min(b) as u64;
            cap = Cap::BandBuys;
        // Uncapped p < lo  <=>  (Q+B) * up * T < BPS * Q * (T+S)
        } else if cmp_products((q + b) * up, t, BPS * q, t + s) == Ordering::Less {
            let bound = mul_div((q + b) * up, t, BPS * q).ok_or(MathError::Overflow)?;
            let s_band = bound - t; // bound >= T because (Q+B) up >= Q BPS
            s_e = s_band.min(s) as u64;
            cap = Cap::BandSells;
        }
    }

    // 2. Graduation target (SPEC 6.7). Only a buy-dominant glob can reach it.
    let c = params.graduation_quote as u128;
    if quote_after(curve, s_e, b_e)? >= c {
        // Closed form B_grad* = C (T + S_e) / T - Q, then step to the exact integer answer:
        // the largest x <= b_e with quote_after(x) <= C. quote_after is non-decreasing in x.
        let start = mul_div(c, t + s_e as u128, t).ok_or(MathError::Overflow)? - q;
        let mut x = start.min(b_e as u128) as u64;
        let mut steps = 0u32;
        while quote_after(curve, s_e, x)? > c {
            x -= 1; // x = 0 gives quote_after <= Q < C, so this never underflows
            steps += 1;
            if steps > MAX_CAP_STEPS {
                return Err(MathError::CapSearch);
            }
        }
        while x < b_e && quote_after(curve, s_e, x + 1)? <= c {
            x += 1;
            steps += 1;
            if steps > MAX_CAP_STEPS {
                return Err(MathError::CapSearch);
            }
        }
        b_e = x;
        cap = Cap::Graduation;
    }

    // 3. Uniform clearing (SPEC 6.5). Every rounding favors the curve.
    let pn = q + b_e as u128;
    let pd = t + s_e as u128;
    let tb = mul_div(b_e as u128, pd, pn).ok_or(MathError::Overflow)?;
    let qs = mul_div(s_e as u128, pn, pd).ok_or(MathError::Overflow)?;
    let q_after = pn - qs;
    let t_after = pd - tb;
    if q_after > u64::MAX as u128 || t_after > u64::MAX as u128 {
        return Err(MathError::Overflow);
    }
    if t_after == 0 {
        return Err(MathError::InvalidCurve);
    }
    Ok(Clearing {
        buy_total,
        sell_total,
        buy_eff: b_e,
        sell_eff: s_e,
        price_num: pn,
        price_den: pd,
        tokens_to_buyers: tb as u64,
        quote_to_sellers: qs as u64,
        curve_before: curve,
        curve_after: Curve { quote: q_after as u64, base: t_after as u64 },
        cap,
    })
}

/// What one buy order receives at claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BuyerFill {
    /// Base tokens delivered.
    pub tokens: u64,
    /// Unfilled quote returned (capped globs only).
    pub quote_refund: u64,
    /// Fee returned on the unfilled part (capped globs only).
    pub fee_refund: u64,
}

/// What one sell order receives at claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SellerFill {
    /// Quote before fee.
    pub gross: u64,
    /// Fee charged on `gross`, rounded up.
    pub fee: u64,
    /// Quote delivered = gross - fee.
    pub quote_net: u64,
    /// Unfilled base returned (band-capped sells only).
    pub base_refund: u64,
}

/// Fee a buyer pays on top of `amount` at placement: ceil(amount * fee_bps / 10000).
pub fn buy_fee(amount: u64, fee_bps: u16) -> u64 {
    // amount < 2^64 and fee_bps < 2^16, so the product fits in u128 and the result fits in u64.
    let f = (amount as u128 * fee_bps as u128 + (BPS - 1)) / BPS;
    f as u64
}

/// Per-order buyer fill (SPEC 6.5): tokens = floor(b * B_e * Pd / (B * Pn)), refunds floor-pro-rata.
pub fn buyer_fill(c: &Clearing, amount: u64, fee_paid: u64) -> Result<BuyerFill, MathError> {
    if amount > c.buy_total || c.buy_total == 0 {
        return Err(MathError::BadOrder);
    }
    let (b, b_e, a) = (c.buy_total as u128, c.buy_eff as u128, amount as u128);
    let num = a * b_e; // < 2^126
    let den = b.checked_mul(c.price_num).ok_or(MathError::Overflow)?;
    let tokens = mul_div(num, c.price_den, den).ok_or(MathError::Overflow)?;
    let unfilled = b - b_e;
    let quote_refund = a * unfilled / b;
    let fee_refund = fee_paid as u128 * unfilled / b;
    Ok(BuyerFill { tokens: tokens as u64, quote_refund: quote_refund as u64, fee_refund: fee_refund as u64 })
}

/// Per-order seller fill (SPEC 6.5): gross = floor(s * S_e * Pn / (S * Pd)), fee rounded up.
pub fn seller_fill(c: &Clearing, amount: u64, fee_bps: u16) -> Result<SellerFill, MathError> {
    if amount > c.sell_total || c.sell_total == 0 {
        return Err(MathError::BadOrder);
    }
    let (s, s_e, a) = (c.sell_total as u128, c.sell_eff as u128, amount as u128);
    let num = a * s_e;
    let den = s.checked_mul(c.price_den).ok_or(MathError::Overflow)?;
    let gross = mul_div(num, c.price_num, den).ok_or(MathError::Overflow)? as u64;
    let fee = mul_div_ceil(gross as u128, fee_bps as u128, BPS).ok_or(MathError::Overflow)? as u64;
    let base_refund = (a * (s - s_e) / s) as u64;
    Ok(SellerFill { gross, fee, quote_net: gross - fee, base_refund })
}

/// Buyer fees the glob earns for ops at settlement: total escrowed buy fees minus the most that
/// can be refunded, floor(F * (B - B_e) / B). Σ per-order fee refunds never exceed that bound.
pub fn buy_fees_earned(c: &Clearing, fee_total: u64) -> u64 {
    if c.buy_total == 0 {
        return fee_total;
    }
    let reserved = fee_total as u128 * (c.buy_total - c.buy_eff) as u128 / c.buy_total as u128;
    fee_total - reserved as u64
}

/// Which way an order trades.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

/// A limit price as a ratio: `quote` quote units per `base` base units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitPrice {
    pub quote: u64,
    pub base: u64,
}

/// Placement-time limit check (SPEC 6.8). Clears the glob as if it closed now with this order
/// added, including any band or graduation cap, and compares the price to the limit exactly.
/// Returns Ok(true) if the order may be placed.
pub fn limit_ok(
    curve: Curve,
    params: ClearParams,
    glob_buy_total: u64,
    glob_sell_total: u64,
    side: Side,
    amount: u64,
    limit: LimitPrice,
) -> Result<bool, MathError> {
    if limit.base == 0 {
        return Err(MathError::BadOrder);
    }
    let (b, s) = match side {
        Side::Buy => (glob_buy_total.checked_add(amount), Some(glob_sell_total)),
        Side::Sell => (Some(glob_buy_total), glob_sell_total.checked_add(amount)),
    };
    let (b, s) = (b.ok_or(MathError::Overflow)?, s.ok_or(MathError::Overflow)?);
    let c = clear(curve, params, b, s)?;
    // price Pn/Pd vs limit quote/base  <=>  Pn * base vs quote * Pd
    let ord = cmp_products(c.price_num, limit.base as u128, limit.quote as u128, c.price_den);
    Ok(match side {
        Side::Buy => ord != Ordering::Greater,
        Side::Sell => ord != Ordering::Less,
    })
}
