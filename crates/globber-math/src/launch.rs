//! Launch parameter derivation (SPEC.md 3.3 and 8.3).
//!
//! From the market supply N_m, graduation target G and price multiple M, derive the virtual
//! reserves (Q0, T0), the graduation quote C = Q0 + G, and the token amounts minted into the
//! curve-sale vault and the pool-reserve vault, such that rounding can never short either vault.

use crate::clear::{Curve, BPS};
use crate::u256::mul_div;
use crate::MathError;

/// Bounds from SPEC 6.11.
pub const MAX_T0: u64 = 1 << 62;
pub const MAX_GRADUATION_QUOTE: u64 = 1 << 56;
/// Pool-reserve margin: 1001/1000 of the pool's exact need (SPEC 8.3).
const MARGIN_NUM: u128 = 1001;
const MARGIN_DEN: u128 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchInput {
    /// N_m: total supply minus the creator allocation, in base units.
    pub market_supply: u64,
    /// G: real quote to raise, in quote base units.
    pub graduation_target: u64,
    /// M in basis points (30000 = 3x). Must be > 10000.
    pub price_multiple_bps: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaunchDerived {
    pub q0: u64,
    pub t0: u64,
    /// C = Q0 + G.
    pub graduation_quote: u64,
    /// Tokens minted into the curve-sale vault: T0 - floor(k0 / C).
    pub base_vault: u64,
    /// Tokens minted into the pool-reserve vault: N_m - base_vault.
    pub pool_reserve: u64,
    /// The pool's exact token need with the margin applied (pool_reserve >= this).
    pub pool_need_with_margin: u64,
}

impl LaunchDerived {
    pub fn initial_curve(&self) -> Curve {
        Curve { quote: self.q0, base: self.t0 }
    }
}

/// Integer square root (floor).
pub fn isqrt(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Derive all launch constants. See SPEC 3.3 for the formulas.
pub fn derive_launch(input: LaunchInput) -> Result<LaunchDerived, MathError> {
    let n = input.market_supply as u128;
    let g = input.graduation_target as u128;
    let m = input.price_multiple_bps as u128;
    if n == 0 || g == 0 || m <= BPS {
        return Err(MathError::BadParams);
    }
    // sqrt(M) * 1e8 = sqrt(M_bps * 1e12). Q0 = G / (sqrt(M) - 1).
    let s = isqrt(m * 1_000_000_000_000);
    let one = 100_000_000u128;
    if s <= one {
        return Err(MathError::BadParams);
    }
    let q0 = mul_div(g, one, s - one).ok_or(MathError::Overflow)?;
    let c = q0 + g;
    if q0 == 0 || c > MAX_GRADUATION_QUOTE as u128 {
        return Err(MathError::BadParams);
    }
    // T0 = N_m * 1000 * C^2 / (G * (1000 C + 1001 Q0)), then step down until the vaults fit N_m.
    let den = g * (MARGIN_DEN * c + MARGIN_NUM * q0);
    let mut t0 = mul_div(n * MARGIN_DEN, c * c, den).ok_or(MathError::Overflow)?;
    let mut steps = 0;
    loop {
        if t0 == 0 || t0 > MAX_T0 as u128 {
            return Err(MathError::BadParams);
        }
        let k0 = q0 * t0;
        let t_end_floor = k0 / c;
        let t_end_ceil = (k0 + c - 1) / c;
        let base_vault = t0 - t_end_floor;
        // Exact pool need: G * T_end / C, rounded up, then the margin, rounded up.
        let need = (g * t_end_ceil + c - 1) / c;
        let need_m = (need * MARGIN_NUM + MARGIN_DEN - 1) / MARGIN_DEN;
        if base_vault + need_m <= n {
            return Ok(LaunchDerived {
                q0: q0 as u64,
                t0: t0 as u64,
                graduation_quote: c as u64,
                base_vault: base_vault as u64,
                pool_reserve: (n - base_vault) as u64,
                pool_need_with_margin: need_m as u64,
            });
        }
        t0 -= 1;
        steps += 1;
        if steps > 64 {
            return Err(MathError::BadParams);
        }
    }
}

/// Tokens to pair with `quote_in` in the AMM so it opens at the curve's final spot price
/// (SPEC 8.2): min(floor(quote_in * T' / Q'), pool_reserve).
pub fn pool_base_for(curve_after: Curve, quote_in: u64, pool_reserve: u64) -> Result<u64, MathError> {
    let v = mul_div(quote_in as u128, curve_after.base as u128, curve_after.quote as u128).ok_or(MathError::Overflow)?;
    Ok((v.min(pool_reserve as u128)) as u64)
}
