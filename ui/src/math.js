// Globber clearing math and close rule, ported from crates/globber-math/src/clear.rs and
// programs/globber/src/oracle.rs. BigInt only, no dependencies, no web3: the browser bundle and `node --test`
// both import this file. Every result must equal the Rust crate's exactly (ui/test/math.test.mjs checks it
// against the Rust property-test vectors), so nothing here may be approximated or "simplified".
//
// Amounts are BigInt base units: lamports for quote, token units (6 decimals) for base.

export const BPS = 10_000n;
/** Largest buy or sell total a glob may hold (clear.rs MAX_GLOB_TOTAL). */
export const MAX_GLOB_TOTAL = 1n << 62n;
/** Step bound of the graduation-cap search (clear.rs MAX_CAP_STEPS). */
export const MAX_CAP_STEPS = 8;
export const U64_MAX = (1n << 64n) - 1n;
const U128_MAX = (1n << 128n) - 1n;
export const TWO64 = 1n << 64n;

/** Cap codes, as stored on chain (GlobResult.cap). */
export const CAP = { NONE: 0, BAND_BUYS: 1, BAND_SELLS: 2, GRADUATION: 3 };
export const CAP_NAMES = ["none", "band-buys", "band-sells", "graduation"];

/** A math error with the Rust MathError variant name as its message (InvalidCurve, Overflow, ...). */
export class MathError extends Error {
  constructor(code) { super(code); this.name = "MathError"; this.code = code; }
}
const fail = code => { throw new MathError(code); };

/** floor(a * b / d); Overflow if d == 0 or the quotient needs more than 128 bits (u256.rs mul_div). */
export function mulDiv(a, b, d) {
  if (d === 0n) fail("Overflow");
  const q = (a * b) / d;
  if (q > U128_MAX) fail("Overflow");
  return q;
}
/** ceil(a * b / d) (u256.rs mul_div_ceil). */
export function mulDivCeil(a, b, d) {
  const q = mulDiv(a, b, d);
  if (q * d === a * b) return q;
  if (q + 1n > U128_MAX) fail("Overflow");
  return q + 1n;
}
const min = (a, b) => (a < b ? a : b);
/** Rust's `x as u64`: keeps the low 64 bits (a cast, not a checked conversion). */
const u64 = x => BigInt.asUintN(64, x);
const cmp = (a, b) => (a > b ? 1 : a < b ? -1 : 0);

/** Q + x - floor(s_e * (Q + x) / (T + s_e)): the integer curve quote after clearing (clear.rs quote_after). */
function quoteAfter(q, t, se, x) {
  const pn = q + x, pd = t + se;
  return pn - mulDiv(se, pn, pd);
}

/**
 * Clear one glob (clear.rs `clear`). curve = { quote, base }, params = { graduationQuote, bandBps },
 * B = buy quote net of fee, S = sell base. Throws MathError exactly where Rust returns Err.
 *
 * `trace`, if given, is an array that receives the intermediate values of this same computation, for the
 * live math panel and the verify view. It never changes the result.
 */
export function clear(curve, params, B, S, trace) {
  const q = BigInt(curve.quote), t = BigInt(curve.base);
  const C = BigInt(params.graduationQuote), band = BigInt(params.bandBps || 0);
  B = BigInt(B); S = BigInt(S);
  const note = trace ? o => trace.push(o) : () => {};
  if (q === 0n || t === 0n) fail("InvalidCurve");
  // A curve exactly on the target is a reopened launch (reopen_curve); only past the target is invalid.
  if (q > C) fail("AlreadyGraduated");
  if (B === 0n && S === 0n) fail("EmptyGlob");
  if (B > MAX_GLOB_TOTAL || S > MAX_GLOB_TOTAL) fail("Overflow");
  let be = B, se = S, cap = CAP.NONE;

  // 1. Price band. P0 = Q/T, hi = P0 (1+β), lo = P0 / (1+β).
  if (band > 0n) {
    const up = BPS + band;
    // Uncapped p > hi  <=>  (Q+B) * BPS * T > Q * up * (T+S)
    if ((q + B) * BPS * t > q * up * (t + S)) {
      const bound = mulDiv(q * up, t + S, BPS * t);
      be = min(bound - q, B);
      cap = CAP.BAND_BUYS;
      note({ step: "band-buys", up, bound, bandEff: bound - q, buyEff: be });
    // Uncapped p < lo  <=>  (Q+B) * up * T < BPS * Q * (T+S)
    } else if ((q + B) * up * t < BPS * q * (t + S)) {
      const bound = mulDiv((q + B) * up, t, BPS * q);
      se = min(bound - t, S);
      cap = CAP.BAND_SELLS;
      note({ step: "band-sells", up, bound, bandEff: bound - t, sellEff: se });
    } else {
      note({ step: "band-ok", up });
    }
  }

  // 2. Graduation target. Only a buy-dominant glob can reach it.
  const qaFull = quoteAfter(q, t, se, be);
  if (qaFull >= C) {
    // Closed form C (T + S_e) / T - Q, then step to the largest x <= B_e with quote_after(x) <= C.
    const start = mulDiv(C, t + se, t) - q;
    let x = min(start, be), steps = 0;
    while (quoteAfter(q, t, se, x) > C) {
      x -= 1n;
      if (++steps > MAX_CAP_STEPS) fail("CapSearch");
    }
    while (x < be && quoteAfter(q, t, se, x + 1n) <= C) {
      x += 1n;
      if (++steps > MAX_CAP_STEPS) fail("CapSearch");
    }
    note({ step: "graduation", quoteAfterUncapped: qaFull, start, buyEff: x, steps });
    be = x;
    cap = CAP.GRADUATION;
  } else {
    note({ step: "graduation-not-reached", quoteAfterUncapped: qaFull });
  }

  // 3. Uniform clearing. Every rounding favors the curve.
  const pn = q + be, pd = t + se;
  const tb = mulDiv(be, pd, pn), qs = mulDiv(se, pn, pd);
  const qAfter = pn - qs, tAfter = pd - tb;
  if (qAfter > U64_MAX || tAfter > U64_MAX) fail("Overflow");
  if (tAfter === 0n) fail("InvalidCurve");
  note({ step: "clear", pn, pd, tb, qs, qAfter, tAfter });
  return {
    buyTotal: B, sellTotal: S, buyEff: be, sellEff: se, priceNum: pn, priceDen: pd,
    tokensToBuyers: u64(tb), quoteToSellers: u64(qs),
    curveBefore: { quote: q, base: t }, curveAfter: { quote: qAfter, base: tAfter }, cap,
  };
}

/** Which way the glob leans: compare the clearing price Pn/Pd with the spot Q/T before it. */
export function direction(c) {
  const d = cmp(c.priceNum * c.curveBefore.base, c.curveBefore.quote * c.priceDen);
  return d > 0 ? "buy-dominant" : d < 0 ? "sell-dominant" : "balanced";
}
/** The case the panel names: a cap if one applied, else the direction. */
export function clearCase(c) {
  return c.cap === CAP.BAND_BUYS || c.cap === CAP.BAND_SELLS ? "band-capped" : c.cap === CAP.GRADUATION ? "graduation-capped" : direction(c);
}

/** Fee a buyer pays on top of `amount` at placement: ceil(amount * fee_bps / 10000) (clear.rs buy_fee). */
export const buyFee = (amount, feeBps) => u64((BigInt(amount) * BigInt(feeBps) + BPS - 1n) / BPS);

/** What one buy order receives (clear.rs buyer_fill). `c` needs buyTotal, buyEff, priceNum, priceDen. */
export function buyerFill(c, amount, feePaid) {
  amount = BigInt(amount); feePaid = BigInt(feePaid);
  const b = BigInt(c.buyTotal), bE = BigInt(c.buyEff);
  if (amount > b || b === 0n) fail("BadOrder");
  const den = b * BigInt(c.priceNum);
  if (den > U128_MAX) fail("Overflow");
  const tokens = mulDiv(amount * bE, BigInt(c.priceDen), den);
  const unfilled = b - bE;
  return { tokens: u64(tokens), quoteRefund: u64((amount * unfilled) / b), feeRefund: u64((feePaid * unfilled) / b) };
}

/** What one sell order receives (clear.rs seller_fill). `c` needs sellTotal, sellEff, priceNum, priceDen. */
export function sellerFill(c, amount, feeBps) {
  amount = BigInt(amount);
  const s = BigInt(c.sellTotal), sE = BigInt(c.sellEff);
  if (amount > s || s === 0n) fail("BadOrder");
  const den = s * BigInt(c.priceDen);
  if (den > U128_MAX) fail("Overflow");
  const gross = u64(mulDiv(amount * sE, BigInt(c.priceNum), den));
  const fee = u64(mulDivCeil(gross, BigInt(feeBps), BPS));
  if (fee > gross) fail("Overflow"); // Rust's gross - fee would panic; unreachable for fee_bps <= 10000
  return { gross, fee, quoteNet: gross - fee, baseRefund: u64((amount * (s - sE)) / s) };
}

/** Buy fees the glob earns at settlement (clear.rs buy_fees_earned). */
export function buyFeesEarned(c, feeTotal) {
  feeTotal = BigInt(feeTotal);
  const b = BigInt(c.buyTotal);
  if (b === 0n) return feeTotal;
  return feeTotal - u64((feeTotal * (b - BigInt(c.buyEff))) / b);
}

/** Placement-time limit check (clear.rs limit_ok): may this order be placed with limit { quote, base }? */
export function limitOk(curve, params, globBuyTotal, globSellTotal, sell, amount, limit) {
  const lq = BigInt(limit.quote), lb = BigInt(limit.base);
  if (lb === 0n) fail("BadOrder");
  let b = BigInt(globBuyTotal), s = BigInt(globSellTotal);
  if (sell) s += BigInt(amount); else b += BigInt(amount);
  if (b > U64_MAX || s > U64_MAX) fail("Overflow");
  const c = clear(curve, params, b, s);
  const ord = cmp(c.priceNum * lb, lq * c.priceDen);
  return sell ? ord !== -1 : ord !== 1;
}

/** Limit that passes iff the glob's price is at most (buy) / at least (sell) `price` moved by `slipBps`. */
export function limitFor(priceNum, priceDen, sell, slipBps) {
  const f = BigInt(sell ? 10_000 - slipBps : 10_000 + slipBps);
  let quote = sell ? (priceNum * f) / BPS : (priceNum * f + BPS - 1n) / BPS, base = priceDen;
  while (quote > U64_MAX || base > U64_MAX) { quote >>= 1n; base >>= 1n; }
  return { quote: quote < 1n ? 1n : quote, base: base < 1n ? 1n : base };
}

// ───────────── close rule (oracle.rs) ─────────────

const u64le = v => { const b = new Uint8Array(8); new DataView(b.buffer).setBigUint64(0, BigInt(v), true); return b; };

/**
 * The coin flip for one slot: u64_le(sha256(slot_hash ‖ launch ‖ glob_id)[0..8]). The slot closes the glob
 * if this is below the threshold. `hash` and `launch` are 32-byte Uint8Arrays.
 */
export async function flipValue(hash, launch, globId) {
  const all = new Uint8Array(72);
  all.set(hash, 0); all.set(launch, 32); all.set(u64le(globId), 64);
  const h = new Uint8Array(await crypto.subtle.digest("SHA-256", all));
  return new DataView(h.buffer).getBigUint64(0, true);
}

/** The slots that can close a glob: c in [first, last - 1] by flip, else forced at `last` (oracle.rs). */
export function closeWindow(openSlot, minSlots, maxSlots) {
  const mn = Math.max(Number(minSlots), 1), mx = Math.max(Number(maxSlots), Number(minSlots), 1);
  const open = BigInt(openSlot);
  return { first: open + BigInt(mn) - 1n, last: open + BigInt(mx) - 1n };
}

/**
 * Has the glob closed before `now`? Same rule as oracle.rs `closed_at`: the first slot c >= max(first, checkedTo)
 * with a hash whose flip closes, else the forced close at `last`. `hashes` is a Map(slot BigInt -> hash).
 * A slot missing from `hashes` is passed over, as the program passes over a slot missing from SlotHashes.
 */
export async function closedAt({ launch, globId, openSlot, minSlots, maxSlots, threshold, checkedTo = 0n }, hashes, now) {
  const { first, last } = closeWindow(openSlot, minSlots, maxSlots);
  const start = first > BigInt(checkedTo) ? first : BigInt(checkedTo);
  for (let c = start; c < now && c <= last; c++) {
    if (c === last) return last;
    const h = hashes.get(c);
    if (h && (await flipValue(h, launch, globId)) < BigInt(threshold)) return c;
  }
  return null;
}

/** Parse SlotHashes sysvar data (u64 count, then newest-first (slot, hash) pairs) into a Map(slot -> hash). */
export function parseSlotHashes(d) {
  const v = new DataView(d.buffer, d.byteOffset, d.byteLength), m = new Map();
  if (d.length < 8) return m;
  const n = Math.min(Number(v.getBigUint64(0, true)), Math.floor((d.length - 8) / 40));
  for (let i = 0; i < n; i++) m.set(v.getBigUint64(8 + i * 40, true), d.slice(16 + i * 40, 48 + i * 40));
  return m;
}
