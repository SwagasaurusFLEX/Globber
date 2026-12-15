//! # globber-math
//!
//! The clearing math for Globber, a Solana launchpad whose bonding-curve phase runs as frequent
//! batch auctions called **globs**. Same glob, same price. See `SPEC.md` section 6 for the
//! derivations and proofs that these functions implement.
//!
//! - [`clear::clear`]: one glob's uniform clearing price, caps (price band, graduation) and new curve state.
//! - [`clear::buyer_fill`] / [`clear::seller_fill`]: what each order receives. Constant work per order.
//! - [`clear::limit_ok`]: placement-time max/min price check.
//! - [`launch::derive_launch`]: virtual reserves and vault amounts from launch parameters.
//! - [`u256`]: hand-written 256-bit multiply-divide (no dependencies).
//!
//! Pure integer arithmetic, `no_std`, no dependencies, every rounding in the curve's favor.

#![cfg_attr(not(test), no_std)]

pub mod clear;
pub mod launch;
pub mod u256;

pub use clear::{
    buy_fee, buy_fees_earned, buyer_fill, clear, limit_ok, seller_fill, BuyerFill, Cap, ClearParams, Clearing, Curve,
    LimitPrice, SellerFill, Side,
};
pub use launch::{derive_launch, pool_base_for, LaunchDerived, LaunchInput};

/// Errors from the math layer. The on-chain program maps these to its own error codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathError {
    /// A product or result does not fit its type.
    Overflow,
    /// Curve has a zero reserve or would reach zero base.
    InvalidCurve,
    /// The curve is already at or past its graduation quote.
    AlreadyGraduated,
    /// The glob has no orders.
    EmptyGlob,
    /// An order amount is inconsistent with the glob totals, or a limit is malformed.
    BadOrder,
    /// Launch parameters are out of range.
    BadParams,
    /// The graduation-cap search exceeded its step bound (should be unreachable).
    CapSearch,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOL: u64 = 1_000_000_000; // lamports
    const MTOK: u64 = 1_000_000 * 1_000_000; // one million tokens at 6 decimals

    fn example_curve() -> Curve {
        Curve { quote: 100 * SOL, base: 1000 * MTOK }
    }
    fn no_caps() -> ClearParams {
        ClearParams { graduation_quote: u64::MAX, band_bps: 0 }
    }

    /// SPEC 1.2 worked example: buys 5 + 3 + 2 SOL, Dan sells 20M tokens.
    #[test]
    fn worked_example() {
        let c = clear(example_curve(), no_caps(), 10 * SOL, 20 * MTOK).unwrap();
        assert_eq!(c.price_num, 110 * SOL as u128);
        assert_eq!(c.price_den, 1020 * MTOK as u128);
        let alice = buyer_fill(&c, 5 * SOL, 0).unwrap().tokens;
        // 5 / 0.107843... = 46.3636...M tokens
        assert_eq!(alice, 46_363_636_363_636);
        let dan = seller_fill(&c, 20 * MTOK, 0).unwrap();
        assert_eq!(dan.gross, 2_156_862_745); // 2.156862745 SOL
        // Curve absorbs the net: 107.843 SOL / 927.27M tokens, k never decreases.
        assert_eq!(c.curve_after.quote, 107_843_137_255);
        let k0 = 100 * SOL as u128 * (1000 * MTOK) as u128;
        let k1 = c.curve_after.quote as u128 * c.curve_after.base as u128;
        assert!(k1 >= k0);
        assert_eq!(c.cap, Cap::None);
    }

    /// SPEC 6.7 band example: whale 10 SOL + tailgater 10 SOL with a 10% band.
    #[test]
    fn band_example() {
        let p = ClearParams { graduation_quote: u64::MAX, band_bps: 1000 };
        let c = clear(example_curve(), p, 20 * SOL, 0).unwrap();
        assert_eq!(c.cap, Cap::BandBuys);
        assert_eq!(c.buy_eff, 10 * SOL);
        let f = buyer_fill(&c, 10 * SOL, 0).unwrap();
        assert_eq!(f.quote_refund, 5 * SOL);
        assert_eq!(f.tokens, 45_454_545_454_545); // 5 SOL at 0.11
        // Tailgater sells next glob, alone.
        let c2 = clear(c.curve_after, no_caps(), 0, f.tokens).unwrap();
        let back = seller_fill(&c2, f.tokens, 0).unwrap().gross;
        assert!(back > 5_237_000_000 && back < 5_239_000_000, "got {back}"); // ~5.238 SOL
    }

    #[test]
    fn empty_glob_is_an_error() {
        assert_eq!(clear(example_curve(), no_caps(), 0, 0), Err(MathError::EmptyGlob));
    }

    /// Zero sells: a pure buy glob equals one ordinary constant-product buy of B.
    #[test]
    fn zero_sells() {
        let c = clear(example_curve(), no_caps(), 10 * SOL, 0).unwrap();
        // 1000M * 10 / 110 = 90.909...M tokens
        assert_eq!(c.tokens_to_buyers, 90_909_090_909_090);
        assert_eq!(c.quote_to_sellers, 0);
        assert_eq!(c.curve_after, Curve { quote: 110 * SOL, base: 1000 * MTOK - 90_909_090_909_090 });
    }

    /// Zero buys: a pure sell glob equals one ordinary constant-product sell of S.
    #[test]
    fn zero_buys() {
        let c = clear(example_curve(), no_caps(), 0, 20 * MTOK).unwrap();
        // 100 SOL * 20 / 1020 = 1.96078... SOL
        assert_eq!(c.quote_to_sellers, 1_960_784_313);
        assert_eq!(c.tokens_to_buyers, 0);
        assert_eq!(c.curve_after.base, 1020 * MTOK);
    }

    /// Exact balance (B/Q == S/T): everyone trades at the spot price and the curve doesn't move.
    #[test]
    fn exact_balance() {
        let c = clear(example_curve(), no_caps(), 10 * SOL, 100 * MTOK).unwrap();
        assert_eq!(c.tokens_to_buyers, 100 * MTOK);
        assert_eq!(c.quote_to_sellers, 10 * SOL);
        assert_eq!(c.curve_after, example_curve());
    }

    /// Graduation-crossing glob: buys fill pro-rata so the curve lands exactly on the target,
    /// sells fill fully, the rest of the buy quote and its fee are refunded.
    #[test]
    fn graduation_crossing() {
        // Target C = 105 SOL of virtual quote, i.e. only ~5 SOL of net buying fits.
        let p = ClearParams { graduation_quote: 105 * SOL, band_bps: 0 };
        let b = 20 * SOL;
        let s = 10 * MTOK;
        let c = clear(example_curve(), p, b, s).unwrap();
        assert!(c.graduates());
        assert_eq!(c.curve_after.quote, 105 * SOL);
        assert_eq!(c.sell_eff, s);
        assert!(c.buy_eff < b);
        // Closed form: B_e* = C (T+S)/T - Q = 105 * 1010/1000 - 100 = 6.05 SOL
        assert!((c.buy_eff as i128 - 6_050_000_000).abs() <= 2, "buy_eff {}", c.buy_eff);
        let fee = buy_fee(b, 50);
        let f = buyer_fill(&c, b, fee).unwrap();
        assert_eq!(f.quote_refund, b - c.buy_eff);
        assert!(f.fee_refund <= fee && f.fee_refund >= fee * (b - c.buy_eff) / b - 1);
        assert_eq!(buy_fees_earned(&c, fee) + f.fee_refund, fee);
        // A curve sitting on the target (a reopened launch, see reopen_curve): buys alone fill nothing and
        // graduate again, everything refunded; sells clear as usual and move it back below the target.
        let again = clear(c.curve_after, p, SOL, 0).unwrap();
        assert!(again.graduates());
        assert_eq!((again.buy_eff, again.tokens_to_buyers), (0, 0));
        assert_eq!(again.curve_after, c.curve_after);
        let sold = clear(c.curve_after, p, 0, MTOK).unwrap();
        assert!(!sold.graduates());
        assert!(sold.curve_after.quote < 105 * SOL && sold.quote_to_sellers > 0);
        // A curve past the target is invalid.
        let past = Curve { quote: 105 * SOL + 1, base: c.curve_after.base };
        assert_eq!(clear(past, p, SOL, 0), Err(MathError::AlreadyGraduated));
    }

    /// SPEC 3.3 example: N = 1B tokens, G = 85 SOL, M = 3x.
    #[test]
    fn launch_example() {
        let d = derive_launch(LaunchInput {
            market_supply: 1_000_000_000 * 1_000_000,
            graduation_target: 85 * SOL,
            price_multiple_bps: 30_000,
        })
        .unwrap();
        assert_eq!(d.q0 / SOL, 116); // 116.11 SOL
        assert!(d.t0 > 1_498_000_000_000_000 && d.t0 < 1_500_000_000_000_000);
        assert!(d.pool_reserve >= d.pool_need_with_margin);
        assert_eq!(d.base_vault + d.pool_reserve, 1_000_000_000 * 1_000_000);
    }
}
