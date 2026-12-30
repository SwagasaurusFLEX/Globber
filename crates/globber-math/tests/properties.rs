//! Randomized property tests for globber-math (SPEC.md 6.4–6.8).
//!
//! No external crates: a small SplitMix64 generator drives every test from fixed seeds, so runs are
//! reproducible. Each property runs thousands of random globs.

use globber_math::u256::{cmp_products, mul_div, mul_div_ceil};
use globber_math::*;
use std::cmp::Ordering;
use std::fmt::Write as _;
use std::io::Write as _;

const SOL: u64 = 1_000_000_000;
const BPS: u128 = 10_000;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in [lo, hi].
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
    /// Log-uniform-ish in [1, hi]: spans many orders of magnitude.
    fn amount(&mut self, hi: u64) -> u64 {
        let bits = 64 - hi.leading_zeros() as u64;
        let b = self.range(1, bits);
        let cap = if b >= 64 { hi } else { ((1u64 << b) - 1).min(hi) };
        self.range(1, cap.max(1))
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = (self.next() % (i as u64 + 1)) as usize;
            v.swap(i, j);
        }
    }
}

/// Parity vectors for the two copies of this crate's math: the UI's JavaScript port (ui/src/math.js, checked by
/// ui/test/math.test.mjs) and the Lean model behind the proofs (proofs/GlobberProofs/Model.lean, checked by
/// proofs/Parity.lean). proofs/check.sh runs all three on the full set.
/// Off unless the GLOBBER_VECTORS environment variable names a directory; then every property test also writes
/// each clearing it checks, with the fills of its orders, to `<dir>/<test>.jsonl`. Recording never changes a test.
struct Vectors(Option<std::io::BufWriter<std::fs::File>>);

impl Vectors {
    fn new(test: &str) -> Self {
        let Some(dir) = std::env::var_os("GLOBBER_VECTORS") else { return Self(None) };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(Some(std::io::BufWriter::new(std::fs::File::create(dir.join(format!("{test}.jsonl"))).unwrap())))
    }

    /// One clearing (or its error) and the fills of the given orders: buys as (amount, fee paid), sells as amounts.
    fn clear(&mut self, curve: Curve, p: ClearParams, b: u64, s: u64, fee_bps: u16, buys: &[(u64, u64)], sells: &[u64]) {
        let Some(w) = self.0.as_mut() else { return };
        let mut j = format!(
            r#"{{"k":"clear","q":"{}","t":"{}","grad":"{}","band":{},"b":"{b}","s":"{s}","fee_bps":{fee_bps}"#,
            curve.quote, curve.base, p.graduation_quote, p.band_bps
        );
        match clear(curve, p, b, s) {
            Err(e) => write!(j, r#","err":"{e:?}"}}"#).unwrap(),
            Ok(c) => {
                write!(
                    j,
                    r#","out":{{"buy_eff":"{}","sell_eff":"{}","pn":"{}","pd":"{}","tb":"{}","qs":"{}","q_after":"{}","t_after":"{}","cap":"{:?}"}}"#,
                    c.buy_eff, c.sell_eff, c.price_num, c.price_den, c.tokens_to_buyers, c.quote_to_sellers,
                    c.curve_after.quote, c.curve_after.base, c.cap
                )
                .unwrap();
                let fee_total: u64 = buys.iter().map(|x| x.1).sum();
                write!(j, r#","fee_total":"{fee_total}","earned":"{}","buys":["#, buy_fees_earned(&c, fee_total)).unwrap();
                for (i, &(a, f)) in buys.iter().enumerate() {
                    let sep = if i == 0 { "" } else { "," };
                    match buyer_fill(&c, a, f) {
                        Ok(x) => write!(j, r#"{sep}["{a}","{f}","{}","{}","{}"]"#, x.tokens, x.quote_refund, x.fee_refund),
                        Err(e) => write!(j, r#"{sep}["{a}","{f}","{e:?}"]"#),
                    }
                    .unwrap();
                }
                j.push_str(r#"],"sells":["#);
                for (i, &a) in sells.iter().enumerate() {
                    let sep = if i == 0 { "" } else { "," };
                    match seller_fill(&c, a, fee_bps) {
                        Ok(x) => write!(j, r#"{sep}["{a}","{}","{}","{}","{}"]"#, x.gross, x.fee, x.quote_net, x.base_refund),
                        Err(e) => write!(j, r#"{sep}["{a}","{e:?}"]"#),
                    }
                    .unwrap();
                }
                j.push_str("]}");
            }
        }
        writeln!(w, "{j}").unwrap();
    }

    /// One case of the 256-bit routines: a*b/d both ways, and a*b against c*d.
    fn u256(&mut self, a: u128, b: u128, c: u128, d: u128) {
        let Some(w) = self.0.as_mut() else { return };
        let s = |x: Option<u128>| x.map_or("none".into(), |v| v.to_string());
        writeln!(
            w,
            r#"{{"k":"u256","a":"{a}","b":"{b}","c":"{c}","d":"{d}","div":"{}","ceil":"{}","cmp":"{:?}"}}"#,
            s(mul_div(a, b, d)), s(mul_div_ceil(a, b, d)), cmp_products(a, b, c, d)
        )
        .unwrap();
    }

    /// One limit check and its answer.
    #[allow(clippy::too_many_arguments)]
    fn limit(&mut self, curve: Curve, p: ClearParams, gb: u64, gs: u64, side: Side, amount: u64, limit: LimitPrice) {
        let Some(w) = self.0.as_mut() else { return };
        let ok = match limit_ok(curve, p, gb, gs, side, amount, limit) {
            Ok(v) => v.to_string(),
            Err(e) => format!(r#""{e:?}""#),
        };
        writeln!(
            w,
            r#"{{"k":"limit","q":"{}","t":"{}","grad":"{}","band":{},"gb":"{gb}","gs":"{gs}","sell":{},"amount":"{amount}","lq":"{}","lb":"{}","ok":{ok}}}"#,
            curve.quote, curve.base, p.graduation_quote, p.band_bps, side == Side::Sell, limit.quote, limit.base
        )
        .unwrap();
    }
}

/// Split orders into the recorder's buy and sell lists.
fn split(orders: &[Order]) -> (Vec<(u64, u64)>, Vec<u64>) {
    let buys = orders.iter().filter(|o| o.side == Side::Buy).map(|o| (o.amount, o.fee)).collect();
    let sells = orders.iter().filter(|o| o.side == Side::Sell).map(|o| o.amount).collect();
    (buys, sells)
}

#[derive(Clone, Copy, Debug)]
struct Order {
    side: Side,
    amount: u64,
    fee: u64,
}

fn random_curve(r: &mut Rng) -> Curve {
    Curve { quote: r.range(SOL, 1 << 50), base: r.range(1 << 40, 1 << 61) }
}

fn random_orders(r: &mut Rng, curve: Curve, fee_bps: u16) -> Vec<Order> {
    let nb = r.range(0, 8);
    let ns = r.range(0, 8);
    let mut v = Vec::new();
    for _ in 0..nb {
        let a = r.amount(curve.quote.saturating_mul(2).min(1 << 58));
        v.push(Order { side: Side::Buy, amount: a, fee: buy_fee(a, fee_bps) });
    }
    for _ in 0..ns {
        let a = r.amount((curve.base / 2).clamp(1, 1 << 58));
        v.push(Order { side: Side::Sell, amount: a, fee: 0 });
    }
    if v.is_empty() {
        v.push(Order { side: Side::Buy, amount: r.range(1, SOL), fee: 0 });
    }
    v
}

fn totals(orders: &[Order]) -> (u64, u64, u64) {
    let mut b = 0u64;
    let mut s = 0u64;
    let mut f = 0u64;
    for o in orders {
        match o.side {
            Side::Buy => {
                b = b.checked_add(o.amount).unwrap();
                f = f.checked_add(o.fee).unwrap();
            }
            Side::Sell => s = s.checked_add(o.amount).unwrap(),
        }
    }
    (b, s, f)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fill {
    B(BuyerFill),
    S(SellerFill),
}

fn fills(c: &Clearing, orders: &[Order], fee_bps: u16) -> Vec<Fill> {
    orders
        .iter()
        .map(|o| match o.side {
            Side::Buy => Fill::B(buyer_fill(c, o.amount, o.fee).unwrap()),
            Side::Sell => Fill::S(seller_fill(c, o.amount, fee_bps).unwrap()),
        })
        .collect()
}

fn random_params(r: &mut Rng, curve: Curve) -> ClearParams {
    let band_bps = if r.next() % 2 == 0 { 0 } else { r.range(200, 5000) as u16 };
    let graduation_quote = match r.next() % 3 {
        0 => u64::MAX,
        _ => curve.quote + r.amount(curve.quote),
    };
    ClearParams { graduation_quote, band_bps }
}

/// P7: permuting a glob's orders, and the order claims are processed in, gives identical results.
#[test]
fn order_independence() {
    let mut r = Rng(1);
    let mut v = Vectors::new("order_independence");
    for _ in 0..20_000 {
        let curve = random_curve(&mut r);
        let params = random_params(&mut r, curve);
        let fee_bps = r.range(0, 100) as u16;
        let orders = random_orders(&mut r, curve, fee_bps);
        let (b, s, _) = totals(&orders);
        let c1 = clear(curve, params, b, s).unwrap();
        let f1 = fills(&c1, &orders, fee_bps);
        let (vb, vs) = split(&orders);
        v.clear(curve, params, b, s, fee_bps, &vb, &vs);

        let mut idx: Vec<usize> = (0..orders.len()).collect();
        r.shuffle(&mut idx);
        let permuted: Vec<Order> = idx.iter().map(|&i| orders[i]).collect();
        let (b2, s2, _) = totals(&permuted);
        let c2 = clear(curve, params, b2, s2).unwrap();
        assert_eq!(c1, c2);
        // Claim in yet another order; every order's fill must match exactly.
        let mut claim_order: Vec<usize> = (0..permuted.len()).collect();
        r.shuffle(&mut claim_order);
        for &j in &claim_order {
            let o = permuted[j];
            let f = match o.side {
                Side::Buy => Fill::B(buyer_fill(&c2, o.amount, o.fee).unwrap()),
                Side::Sell => Fill::S(seller_fill(&c2, o.amount, fee_bps).unwrap()),
            };
            assert_eq!(f, f1[idx[j]]);
        }
    }
}

/// Conservation, Lemmas 1–2, rounding toward the pool, bounded dust.
#[test]
fn conservation_and_rounding() {
    let mut r = Rng(2);
    let mut v = Vectors::new("conservation_and_rounding");
    for _ in 0..20_000 {
        let curve = random_curve(&mut r);
        let params = random_params(&mut r, curve);
        let fee_bps = r.range(0, 100) as u16;
        let orders = random_orders(&mut r, curve, fee_bps);
        let (b, s, fee_total) = totals(&orders);
        let c = clear(curve, params, b, s).unwrap();
        let fs = fills(&c, &orders, fee_bps);
        let (vb, vs) = split(&orders);
        v.clear(curve, params, b, s, fee_bps, &vb, &vs);

        // Lemma 1: k never decreases.
        let k0 = curve.quote as u128 * curve.base as u128;
        let k1 = c.curve_after.quote as u128 * c.curve_after.base as u128;
        assert!(k1 >= k0, "k decreased");

        let (mut tok, mut gross, mut qref, mut bref, mut fref) = (0u128, 0u128, 0u128, 0u128, 0u128);
        let (mut nb, mut ns) = (0u128, 0u128);
        for (o, f) in orders.iter().zip(&fs) {
            match f {
                Fill::B(x) => {
                    nb += 1;
                    tok += x.tokens as u128;
                    qref += x.quote_refund as u128;
                    fref += x.fee_refund as u128;
                    // Each payout <= its exact share: tokens * B * Pn <= a * B_e * Pd
                    let ord = cmp_products(
                        x.tokens as u128 * b as u128,
                        c.price_num,
                        o.amount as u128 * c.buy_eff as u128,
                        c.price_den,
                    );
                    assert_ne!(ord, Ordering::Greater, "buyer overpaid");
                }
                Fill::S(x) => {
                    ns += 1;
                    gross += x.gross as u128;
                    bref += x.base_refund as u128;
                    assert!(x.fee as u128 * BPS >= x.gross as u128 * fee_bps as u128, "fee rounded down");
                    assert_eq!(x.quote_net + x.fee, x.gross);
                }
            }
        }
        // Lemma 2.
        assert!(tok <= c.tokens_to_buyers as u128);
        assert!(gross <= c.quote_to_sellers as u128);
        assert!(qref <= (b - c.buy_eff) as u128);
        assert!(bref <= (s - c.sell_eff) as u128);
        assert!(fref <= (fee_total - buy_fees_earned(&c, fee_total)) as u128);

        // Quote conservation: curve gain + seller gross + buyer refunds <= B, dust <= one unit per order.
        let curve_gain = c.curve_after.quote as i128 - curve.quote as i128;
        let quote_out = curve_gain + gross as i128 + qref as i128;
        assert!(quote_out <= b as i128, "quote created");
        assert!(b as i128 - quote_out <= (nb + ns) as i128, "quote dust too large");
        // Base conservation.
        let base_gain = c.curve_after.base as i128 - curve.base as i128;
        let base_out = base_gain + tok as i128 + bref as i128;
        assert!(base_out <= s as i128, "base created");
        assert!(s as i128 - base_out <= (nb + ns) as i128, "base dust too large");
    }
}

/// P1, P2, P4, P5, P6 on uncapped globs (exact rational comparisons).
#[test]
fn price_properties_uncapped() {
    let mut r = Rng(3);
    let mut v = Vectors::new("price_properties_uncapped");
    let p = ClearParams { graduation_quote: u64::MAX, band_bps: 0 };
    for _ in 0..20_000 {
        let curve = random_curve(&mut r);
        let (q, t) = (curve.quote as u128, curve.base as u128);
        let b = if r.next() % 4 == 0 { 0 } else { r.amount(curve.quote) };
        let s = if b != 0 && r.next() % 4 == 0 { 0 } else { r.amount(curve.base / 2) };
        let c = clear(curve, p, b, s).unwrap();
        v.clear(curve, p, b, s, 0, &[(b, 0)][..(b > 0) as usize], &[s][..(s > 0) as usize]);
        assert_eq!(c.cap, Cap::None);
        let (pn, pd) = (c.price_num, c.price_den);
        // P2: single side == standard constant product.
        if s == 0 {
            assert_eq!(c.tokens_to_buyers as u128, b as u128 * t / (q + b as u128));
        }
        if b == 0 {
            assert_eq!(c.quote_to_sellers as u128, s as u128 * q / (t + s as u128));
        }
        // P4: p* between pre spot Q/T and post spot (exact post-state from P3).
        let pre = cmp_products(pn, t, q, pd); // p* vs Q/T
        let dir = cmp_products(b as u128, t, s as u128, q); // P1: B*T vs S*Q
        assert_eq!(pre, dir, "direction mismatch");
        if dir == Ordering::Equal {
            // P5: matched flow is free (up to rounding in the curve's favor).
            assert!(c.curve_after.quote >= curve.quote && c.curve_after.base >= curve.base);
        }
        // P6: buyers do at least as well as the buy side alone; sellers likewise.
        assert_ne!(cmp_products(pn, t, q + b as u128, pd), Ordering::Greater);
        assert_ne!(cmp_products(pn, t + s as u128, q, pd), Ordering::Less);
    }
}

/// Band (SPEC 6.7): the price stays within [P0/(1+β), P0(1+β)], and the cap is tight.
#[test]
fn band_bounds_and_tightness() {
    let mut r = Rng(4);
    let mut v = Vectors::new("band_bounds_and_tightness");
    let mut capped = [0u32; 2];
    for _ in 0..60_000 {
        let curve = random_curve(&mut r);
        let band = r.range(200, 5000) as u16;
        let p = ClearParams { graduation_quote: u64::MAX, band_bps: band };
        let b = if r.next() % 3 == 0 { 0 } else { r.amount(curve.quote.saturating_mul(3).min(1 << 60)) };
        let s = r.amount(curve.base.saturating_mul(2).min(1 << 62));
        let c = clear(curve, p, b, s).unwrap();
        v.clear(curve, p, b, s, 30, &[(b, buy_fee(b, 30))][..(b > 0) as usize], &[s]);
        let (q, t, up) = (curve.quote as u128, curve.base as u128, BPS + band as u128);
        // p* <= hi  <=>  Pn * BPS * T <= Q * up * Pd
        assert_ne!(cmp_products(c.price_num * BPS, t, q * up, c.price_den), Ordering::Greater);
        // p* >= lo  <=>  Pn * up * T >= BPS * Q * Pd
        assert_ne!(cmp_products(c.price_num * up, t, BPS * q, c.price_den), Ordering::Less);
        match c.cap {
            Cap::BandBuys => {
                capped[0] += 1;
                assert!(c.buy_eff < b && c.sell_eff == s);
                // One more unit of buys would breach the ceiling.
                let pn1 = c.price_num + 1;
                assert_eq!(cmp_products(pn1 * BPS, t, q * up, c.price_den), Ordering::Greater);
            }
            Cap::BandSells => {
                capped[1] += 1;
                assert!(c.sell_eff < s && c.buy_eff == b);
                let pd1 = c.price_den + 1;
                assert_eq!(cmp_products(c.price_num * up, t, BPS * q, pd1), Ordering::Less);
            }
            Cap::None => assert!(c.buy_eff == b && c.sell_eff == s),
            Cap::Graduation => unreachable!(),
        }
    }
    assert!(capped[0] > 1000 && capped[1] > 1000, "band rarely exercised: {capped:?}");
}

/// Graduation cap (SPEC 6.7): Q' <= C, maximal B_e, tighter cap wins, search never fails.
#[test]
fn graduation_cap() {
    let mut r = Rng(5);
    let mut v = Vectors::new("graduation_cap");
    let mut grads = 0;
    for _ in 0..20_000 {
        let curve = random_curve(&mut r);
        let gq = curve.quote + r.amount(curve.quote / 4 + 1);
        let band = if r.next() % 2 == 0 { 0 } else { r.range(200, 5000) as u16 };
        let p = ClearParams { graduation_quote: gq, band_bps: band };
        let b = r.amount(curve.quote.saturating_mul(2));
        let s = if r.next() % 2 == 0 { 0 } else { r.amount(curve.base / 3) };
        let c = clear(curve, p, b, s).unwrap();
        v.clear(curve, p, b, s, 50, &[(b, buy_fee(b, 50))], &[s][..(s > 0) as usize]);
        // Never past the target, whatever happened.
        assert!(c.curve_after.quote <= gq);
        if c.graduates() {
            grads += 1;
            assert_eq!(c.sell_eff, s, "sells must fill fully in a graduating glob");
            // Maximality: one more lamport of buys would cross the target (unless no buys are left).
            let limit = clear(curve, ClearParams { graduation_quote: u64::MAX, band_bps: band }, b, s).unwrap().buy_eff;
            v.clear(curve, ClearParams { graduation_quote: u64::MAX, band_bps: band }, b, s, 0, &[], &[]);
            if c.buy_eff < limit {
                let more = clear(curve, ClearParams { graduation_quote: u64::MAX, band_bps: 0 }, c.buy_eff + 1, s).unwrap();
                v.clear(curve, ClearParams { graduation_quote: u64::MAX, band_bps: 0 }, c.buy_eff + 1, s, 0, &[], &[]);
                assert!(more.curve_after.quote > gq);
            }
            // Lands exactly on the target: Q'_int(x) rises in steps of 0 or 1, so the largest x with
            // Q'_int(x) <= C has Q'_int(x) == C.
            assert_eq!(c.curve_after.quote, gq, "graduating glob missed the target");
        } else {
            // Not graduating: then even the (band-limited) buys don't reach the target.
            assert!(c.curve_after.quote < gq);
        }
    }
    assert!(grads > 3000, "graduation rarely exercised: {grads}");
}

/// P8: splitting an order across wallets never gains.
#[test]
fn splitting_never_gains() {
    let mut r = Rng(6);
    let mut v = Vectors::new("splitting_never_gains");
    for _ in 0..20_000 {
        let curve = random_curve(&mut r);
        let p = random_params(&mut r, curve);
        let a = r.amount(curve.quote) .max(2);
        let a1 = r.range(1, a - 1);
        let other = r.amount(curve.base / 2);
        let c = clear(curve, p, a, other).unwrap();
        let o1 = r.range(1, other.max(2) - 1).min(other);
        v.clear(curve, p, a, other, 0, &[(a, 0), (a1, 0), (a - a1, 0)], &[other, o1, other - o1][..if o1 < other { 3 } else { 1 }]);
        let whole = buyer_fill(&c, a, 0).unwrap();
        let x = buyer_fill(&c, a1, 0).unwrap();
        let y = buyer_fill(&c, a - a1, 0).unwrap();
        assert!(x.tokens + y.tokens <= whole.tokens);
        assert!(x.quote_refund + y.quote_refund <= whole.quote_refund);
        let sw = seller_fill(&c, other, 0).unwrap();
        if o1 < other {
            let s1 = seller_fill(&c, o1, 0).unwrap();
            let s2 = seller_fill(&c, other - o1, 0).unwrap();
            assert!(s1.gross + s2.gross <= sw.gross);
        }
    }
}

/// Limit check (SPEC 6.8) agrees with the clearing price, at and around the boundary.
#[test]
fn limit_check() {
    let mut r = Rng(7);
    let mut v = Vectors::new("limit_check");
    for _ in 0..10_000 {
        let curve = random_curve(&mut r);
        let p = random_params(&mut r, curve);
        let (gb, gs) = (r.amount(curve.quote), r.amount(curve.base / 4));
        let side = if r.next() % 2 == 0 { Side::Buy } else { Side::Sell };
        let amt = match side {
            Side::Buy => r.amount(curve.quote),
            Side::Sell => r.amount(curve.base / 4),
        };
        let (b, s) = match side {
            Side::Buy => (gb + amt, gs),
            Side::Sell => (gb, gs + amt),
        };
        let c = clear(curve, p, b, s).unwrap();
        // Limit = the exact clearing price, expressed over a base of 2^40 units (rounded both ways).
        let base = 1u64 << 40;
        let lo_q = mul_div(c.price_num, base as u128, c.price_den).unwrap() as u64;
        let hi_q = lo_q + 1;
        for lq in [lo_q.saturating_sub(1), lo_q, hi_q, hi_q + 1] {
            v.limit(curve, p, gb, gs, side, amt, LimitPrice { quote: lq, base });
        }
        v.clear(curve, p, b, s, 0, &[], &[]);
        let ok = |lq: u64| limit_ok(curve, p, gb, gs, side, amt, LimitPrice { quote: lq, base }).unwrap();
        match side {
            Side::Buy => {
                assert!(ok(hi_q), "buy rejected at a limit above the price");
                if lo_q > 0 && cmp_products(c.price_num, base as u128, lo_q as u128 - 1, c.price_den) == Ordering::Greater {
                    assert!(!ok(lo_q - 1), "buy accepted below the price");
                }
            }
            Side::Sell => {
                assert!(ok(lo_q), "sell rejected at a limit below the price");
                assert!(!ok(hi_q + 1), "sell accepted above the price");
            }
        }
    }
}

/// Lemma 3 and vault sufficiency over whole launches: the curve never owes quote it doesn't hold,
/// the curve-sale vault never runs dry, and the pool reserve covers graduation.
#[test]
fn launch_simulation_solvency() {
    let mut r = Rng(8);
    let mut v = Vectors::new("launch_simulation_solvency");
    let mut graduated = 0;
    for _ in 0..300 {
        let g = r.range(10, 500) * SOL;
        let m = r.range(15_000, 60_000) as u32;
        let n = 1_000_000_000u64 * 1_000_000;
        let d = derive_launch(LaunchInput { market_supply: n, graduation_target: g, price_multiple_bps: m }).unwrap();
        let band = if r.next() % 2 == 0 { 0 } else { r.range(200, 5000) as u16 };
        let params = ClearParams { graduation_quote: d.graduation_quote, band_bps: band };
        let fee_bps = 50u16;
        let mut curve = d.initial_curve();
        let mut quote_vault: i128 = 0; // real SOL held (excluding fees)
        let mut base_vault: i128 = d.base_vault as i128;
        let mut holders: Vec<u64> = vec![0; 16];
        for _ in 0..3_000 {
            // Random glob: buyers and sellers drawn from the 16 wallets; sellers only sell what they hold.
            let mut buys: Vec<(usize, u64, u64)> = Vec::new();
            let mut sells: Vec<(usize, u64)> = Vec::new();
            for w in 0..holders.len() {
                match r.next() % 6 {
                    0 | 1 => {
                        let a = r.range(SOL / 100, g / 4);
                        buys.push((w, a, buy_fee(a, fee_bps)));
                    }
                    2 if holders[w] > 0 => {
                        let a = r.range(1, holders[w]);
                        holders[w] -= a;
                        sells.push((w, a));
                    }
                    _ => {}
                }
            }
            if buys.is_empty() && sells.is_empty() {
                continue;
            }
            let b: u64 = buys.iter().map(|x| x.1).sum();
            let s: u64 = sells.iter().map(|x| x.1).sum();
            quote_vault += b as i128;
            base_vault += s as i128;
            let c = clear(curve, params, b, s).unwrap();
            let vb: Vec<(u64, u64)> = buys.iter().map(|x| (x.1, x.2)).collect();
            let vs: Vec<u64> = sells.iter().map(|x| x.1).collect();
            v.clear(curve, params, b, s, fee_bps, &vb, &vs);
            for &(w, a, f) in &buys {
                let x = buyer_fill(&c, a, f).unwrap();
                holders[w] += x.tokens;
                base_vault -= x.tokens as i128;
                quote_vault -= x.quote_refund as i128;
            }
            for &(w, a) in &sells {
                let x = seller_fill(&c, a, fee_bps).unwrap();
                quote_vault -= x.gross as i128; // net to seller, fee to fee vault
                holders[w] += x.base_refund;
                base_vault -= x.base_refund as i128;
            }
            curve = c.curve_after;
            // Lemma 3: the curve's real quote is never negative and the vault always covers it.
            assert!(curve.quote >= d.q0, "curve owes quote it never received");
            assert!(quote_vault >= (curve.quote - d.q0) as i128, "quote vault short");
            assert!(base_vault >= 0, "curve-sale vault ran dry");
            if c.graduates() {
                let raised = curve.quote - d.q0;
                let need = mul_div(raised as u128, curve.base as u128, curve.quote as u128).unwrap();
                assert!(need <= d.pool_reserve as u128, "pool reserve short at graduation");
                assert_eq!(pool_base_for(curve, raised, d.pool_reserve).unwrap() as u128, need);
                graduated += 1;
                break;
            }
        }
    }
    assert!(graduated > 250, "too few launches graduated: {graduated}");
}

/// Launch derivation over the allowed parameter range.
#[test]
fn launch_derivation_range() {
    let mut r = Rng(9);
    for _ in 0..5_000 {
        let n = r.range(1_000_000, 1 << 59);
        let g = r.range(1_000_000, 1 << 50);
        let m = r.range(10_100, 1_000_000) as u32;
        match derive_launch(LaunchInput { market_supply: n, graduation_target: g, price_multiple_bps: m }) {
            Ok(d) => {
                assert_eq!(d.base_vault + d.pool_reserve, n);
                assert!(d.pool_reserve >= d.pool_need_with_margin);
                assert_eq!(d.graduation_quote, d.q0 + g);
                // Realized multiple (C/Q0)^2 is within 0.1% of the request.
                let c = d.graduation_quote as f64 / d.q0 as f64;
                let realized = c * c * 10_000.0;
                assert!((realized - m as f64).abs() / (m as f64) < 1e-3, "multiple {realized} vs {m}");
            }
            Err(MathError::BadParams) => {} // out-of-range combos are rejected, never mis-derived
            Err(e) => panic!("unexpected {e:?}"),
        }
    }
}

/// Tiny and extreme inputs, including ones the program never allows: every branch and every error of `clear`.
#[test]
fn edge_cases() {
    let mut r = Rng(10);
    let mut v = Vectors::new("edge_cases");
    let big = [1u64 << 56, (1 << 62) - 1, 1 << 62, (1 << 62) + 1, u64::MAX - 1, u64::MAX];
    let mut caps = [0u32; 4];
    let mut errors = std::collections::BTreeSet::new();
    for i in 0..40_000u32 {
        // Mostly 0..=12, where every rounding case shows up; sometimes a value at a limit.
        let pick = |r: &mut Rng| if i % 4 == 3 && r.next() % 2 == 0 { big[r.range(0, 5) as usize] } else { r.range(0, 12) };
        let curve = Curve { quote: pick(&mut r), base: pick(&mut r) };
        let p = ClearParams {
            graduation_quote: pick(&mut r),
            band_bps: [0, 1, 200, 5000, 10_000, u16::MAX][r.range(0, 5) as usize],
        };
        let (b, s) = (pick(&mut r), pick(&mut r));
        // One order holding the whole side, one holding part of it, one too large for the glob.
        let part = |r: &mut Rng, n: u64| r.range(0, n.min(1 << 40));
        let (b1, s1) = (part(&mut r, b), part(&mut r, s));
        let buys = [(b, b / 200), (b1, 7), (b.saturating_add(1), 0)];
        let sells = [s, s1, s.saturating_add(1)];
        v.clear(curve, p, b, s, 50, &buys, &sells);
        match clear(curve, p, b, s) {
            Ok(c) => caps[c.cap as usize] += 1,
            Err(e) => {
                errors.insert(format!("{e:?}"));
            }
        }
    }
    assert!(caps.iter().all(|&n| n > 100), "a cap was rarely exercised: {caps:?}");
    assert_eq!(errors.into_iter().collect::<Vec<_>>(), ["AlreadyGraduated", "EmptyGlob", "InvalidCurve", "Overflow"]);
}

/// The 256-bit routines on operands of every width, with the identity q*d <= a*b < (q+1)*d checked exactly.
#[test]
fn wide_arithmetic() {
    let mut r = Rng(11);
    let mut v = Vectors::new("wide_arithmetic");
    let wide = |r: &mut Rng| {
        let x = (r.next() as u128) << 64 | r.next() as u128;
        match r.next() % 8 {
            0 => u128::MAX - (x & 3),
            1 => 1u128 << (x % 128),
            2 => x & 3,
            _ => x >> (r.next() % 128),
        }
    };
    let mut fits = 0;
    for _ in 0..40_000 {
        let (a, b, c, d) = (wide(&mut r), wide(&mut r), wide(&mut r), wide(&mut r));
        v.u256(a, b, c, d);
        if let Some(q) = mul_div(a, b, d) {
            fits += 1;
            assert_ne!(cmp_products(q, d, a, b), Ordering::Greater);
            if let Some(q1) = q.checked_add(1) {
                assert_eq!(cmp_products(q1, d, a, b), Ordering::Greater);
            }
        }
    }
    assert!(fits > 10_000);
}

/// The committed sample (ui/test/vectors/sample.jsonl) is what the JavaScript port and the Lean model are checked
/// against everywhere. Recording its clearings again must give the same lines, so a change to this crate's math
/// cannot pass here while the copies still match an old answer.
#[test]
fn committed_sample_is_current() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui/test/vectors/sample.jsonl");
    let text = std::fs::read_to_string(root).unwrap();
    // The recorder writes fixed key names and digits only, so plain searching is enough to read it back.
    let field = |line: &str, key: &str| -> String {
        let at = line.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no {key} in {line}")) + key.len() + 3;
        line[at..].trim_start_matches('"').chars().take_while(|c| c.is_ascii_alphanumeric()).collect()
    };
    let num = |line: &str, key: &str| field(line, key).parse::<u128>().unwrap();
    // First `n` fields of each entry of the "buys" / "sells" array.
    let rows = |line: &str, key: &str| -> Vec<Vec<String>> {
        let Some(at) = line.find(&format!("\"{key}\":[")) else { return vec![] };
        let body = &line[at + key.len() + 4..];
        let end = if body.starts_with(']') { 0 } else { body.find("]]").unwrap() };
        body[..end].split("],").filter(|x| !x.is_empty())
            .map(|x| x.trim_start_matches('[').split(',').map(|y| y.trim_matches('"').to_string()).collect()).collect()
    };
    let path = std::env::temp_dir().join(format!("globber-sample-{}.jsonl", std::process::id()));
    let mut v = Vectors(Some(std::io::BufWriter::new(std::fs::File::create(&path).unwrap())));
    let mut expected = Vec::new();
    for line in text.lines() {
        let curve = || Curve { quote: num(line, "q") as u64, base: num(line, "t") as u64 };
        let params = || ClearParams { graduation_quote: num(line, "grad") as u64, band_bps: num(line, "band") as u16 };
        match field(line, "k").as_str() {
            "clear" => {
                let buys: Vec<(u64, u64)> = rows(line, "buys").iter().map(|x| (x[0].parse().unwrap(), x[1].parse().unwrap())).collect();
                let sells: Vec<u64> = rows(line, "sells").iter().map(|x| x[0].parse().unwrap()).collect();
                v.clear(curve(), params(), num(line, "b") as u64, num(line, "s") as u64, num(line, "fee_bps") as u16, &buys, &sells);
            }
            "limit" => {
                let side = if field(line, "sell") == "true" { Side::Sell } else { Side::Buy };
                let limit = LimitPrice { quote: num(line, "lq") as u64, base: num(line, "lb") as u64 };
                v.limit(curve(), params(), num(line, "gb") as u64, num(line, "gs") as u64, side, num(line, "amount") as u64, limit);
            }
            "u256" => v.u256(num(line, "a"), num(line, "b"), num(line, "c"), num(line, "d")),
            "close" => continue, // recorded and checked by programs/globber/tests/close_vectors.rs
            k => panic!("unknown case kind {k}"),
        }
        expected.push(line);
    }
    drop(v);
    let got = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(expected.len() > 1000);
    for (g, e) in got.lines().zip(&expected) {
        assert_eq!(&g, e, "the Rust math no longer gives the recorded answer");
    }
    assert_eq!(got.lines().count(), expected.len());
}
