//! Minimal 256-bit helpers: full 128x128 multiply, floor multiply-divide, and product comparison.
//! Hand-written per SPEC.md D15 so the crate has no dependencies.

use core::cmp::Ordering;

const LO64: u128 = u64::MAX as u128;

/// Full 256-bit product of two u128 values, returned as (high, low) 128-bit halves.
pub fn mul_full(a: u128, b: u128) -> (u128, u128) {
    let (a1, a0) = (a >> 64, a & LO64);
    let (b1, b0) = (b >> 64, b & LO64);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    // mid < 3 * 2^64, fits easily.
    let mid = (p00 >> 64) + (p01 & LO64) + (p10 & LO64);
    let lo = (p00 & LO64) | ((mid & LO64) << 64);
    let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
    (hi, lo)
}

/// floor(a * b / d) with a 256-bit intermediate.
/// Returns None if d == 0 or the quotient does not fit in u128.
pub fn mul_div(a: u128, b: u128, d: u128) -> Option<u128> {
    if d == 0 {
        return None;
    }
    let (hi, lo) = mul_full(a, b);
    if hi == 0 {
        return Some(lo / d);
    }
    if hi >= d {
        return None; // quotient >= 2^128
    }
    // Long division of (hi:lo) by d, one bit at a time. Invariant: r < d.
    let mut r = hi;
    let mut q: u128 = 0;
    let mut i = 128;
    while i > 0 {
        i -= 1;
        let carry = r >> 127;
        r = (r << 1) | ((lo >> i) & 1);
        q <<= 1;
        // If the shift overflowed (carry), the true remainder is r + 2^128 >= d.
        if carry == 1 || r >= d {
            r = r.wrapping_sub(d);
            q |= 1;
        }
    }
    Some(q)
}

/// ceil(a * b / d). Returns None on d == 0 or overflow.
pub fn mul_div_ceil(a: u128, b: u128, d: u128) -> Option<u128> {
    let q = mul_div(a, b, d)?;
    let (hi, lo) = mul_full(q, d);
    let (phi, plo) = mul_full(a, b);
    if (hi, lo) == (phi, plo) {
        Some(q)
    } else {
        q.checked_add(1)
    }
}

/// Compare a*b with c*d exactly.
pub fn cmp_products(a: u128, b: u128, c: u128, d: u128) -> Ordering {
    mul_full(a, b).cmp(&mul_full(c, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values_match_native() {
        for &(a, b, d) in &[(0u128, 5u128, 3u128), (7, 9, 2), (1 << 60, 1 << 60, 3), (u64::MAX as u128, u64::MAX as u128, 7)] {
            assert_eq!(mul_div(a, b, d), Some(a * b / d));
        }
    }

    #[test]
    fn full_width_cases() {
        let m = u128::MAX;
        assert_eq!(mul_div(m, m, m), Some(m));
        assert_eq!(mul_div(m, 2, 2), Some(m));
        assert_eq!(mul_div(m, 2, 1), None);
        assert_eq!(mul_div(1 << 127, 4, 2), None);
        assert_eq!(mul_div(1 << 127, 4, 4), Some(1 << 127));
        assert_eq!(mul_div(5, 5, 0), None);
        // (2^100 * 3^40) / 3^40 = 2^100
        let p = 3u128.pow(40);
        assert_eq!(mul_div(1 << 100, p, p), Some(1 << 100));
        assert_eq!(mul_full(m, m), (m - 1, 1));
    }

    #[test]
    fn ceil_and_compare() {
        assert_eq!(mul_div_ceil(7, 3, 2), Some(11));
        assert_eq!(mul_div_ceil(8, 3, 2), Some(12));
        assert_eq!(cmp_products(u128::MAX, 2, u128::MAX - 1, 3), Ordering::Less);
        assert_eq!(cmp_products(6, 4, 3, 8), Ordering::Equal);
    }
}
