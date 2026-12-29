// Verify past globs from what the chain recorded. Pure functions over plain data (no RPC, no DOM), so the
// launch page's verify view and the headless checker (test/devnet-verify.mjs) run the same code.
//
// A settled glob `g` is the GlobSettled event in this shape (all amounts BigInt):
//   { id, openSlot, closeSlot, n, b, s, be, se, pn, pd, cq, cb, grad }
// (n = order count, b/s = buy/sell totals, be/se = effective totals, pn/pd = price, cq/cb = curve after.)
// Glob accounts close at their last claim, so the events are the durable record; a still-open Glob account
// adds tokens_to_buyers, quote_to_sellers, cap and the fee totals, and those are checked too when present.

import * as M from "./math.js";

/**
 * The curve each glob cleared against. Only `clear` moves the curve (graduate and reopen_curve don't), so the
 * curve before glob k is the curve after glob k-1, and before the first glob it is (Q0, T0). Glob 0 is the
 * opening glob and may be empty (no event); every later glob opened with an order, so a missing id is a gap in
 * the loaded history, and the globs after it can't be checked until it's loaded.
 * Returns Map(id -> { curve, from }) where from is "launch" or the id it came from; ids after a gap are absent.
 */
export function curvesBefore(launch, settled) {
  const out = new Map(), gs = [...settled].sort((a, b) => cmpId(a.id, b.id));
  let prev = null;
  for (const g of gs) {
    const id = BigInt(g.id);
    if (prev === null) {
      if (id <= 1n) out.set(id, { curve: { quote: launch.q0, base: launch.t0 }, from: "launch" });
    } else if (BigInt(prev.id) === id - 1n && out.has(BigInt(prev.id))) {
      out.set(id, { curve: { quote: prev.cq, base: prev.cb }, from: BigInt(prev.id) });
    }
    prev = g;
  }
  return out;
}
const cmpId = (a, b) => (BigInt(a) < BigInt(b) ? -1 : BigInt(a) > BigInt(b) ? 1 : 0);

/**
 * Recompute one glob's clearing and compare every recorded field.
 * params = { graduationQuote, bandBps, feeBps }; account = parsed Glob account result (optional).
 * Returns { ok, rows: [{ field, ours, chain, ok }], clearing, trace, error }.
 */
export function verifyClearing(g, curveBefore, params, account = null) {
  const trace = [];
  let c;
  try { c = M.clear(curveBefore, params, g.b, g.s, trace); }
  catch (e) { return { ok: false, rows: [], clearing: null, trace, error: e.message }; }
  const rows = [
    ["price_num", c.priceNum, g.pn], ["price_den", c.priceDen, g.pd],
    ["buy_eff", c.buyEff, g.be], ["sell_eff", c.sellEff, g.se],
    ["curve_after.quote", c.curveAfter.quote, g.cq], ["curve_after.base", c.curveAfter.base, g.cb],
    ["graduates", c.cap === M.CAP.GRADUATION, !!g.grad],
  ];
  if (account) {
    const r = account;
    rows.push(
      ["buy_total (account)", c.buyTotal, r.buyTotal], ["sell_total (account)", c.sellTotal, r.sellTotal],
      ["tokens_to_buyers", c.tokensToBuyers, r.tokensToBuyers], ["quote_to_sellers", c.quoteToSellers, r.quoteToSellers],
      ["cap", M.CAP_NAMES[c.cap], M.CAP_NAMES[r.cap] ?? String(r.cap)],
      ["fee_refund_reserved", r.buyFeeTotal - M.buyFeesEarned(c, r.buyFeeTotal), r.feeRefundReserved],
    );
  }
  const out = rows.map(([field, ours, chain]) => ({ field, ours, chain, ok: ours === chain }));
  return { ok: out.every(r => r.ok), rows: out, clearing: c, trace, error: null };
}

/** Check a whole launch: every loaded glob, plus the last curve against the Launch account's live curve. */
export function verifyLaunch(launch, settled, accounts = new Map()) {
  const params = { graduationQuote: launch.graduationQuote, bandBps: launch.bandBps };
  const before = curvesBefore(launch, settled);
  const results = [...settled].sort((a, b) => cmpId(a.id, b.id)).map(g => {
    const b = before.get(BigInt(g.id));
    if (!b) return { id: BigInt(g.id), ok: null, missing: true };
    return { id: BigInt(g.id), from: b.from, ...verifyClearing(g, b.curve, params, accounts.get(BigInt(g.id)) || null) };
  });
  const last = [...settled].sort((a, b) => cmpId(b.id, a.id))[0];
  const curveNow = last ? { ok: last.cq === launch.curveQuote && last.cb === launch.curveBase, quote: last.cq, base: last.cb } : null;
  return { results, curveNow };
}

/**
 * Recompute the close: every slot in the glob's window up to its close slot. `hashes` maps slot (BigInt) to a
 * 32-byte hash, or to "skipped" for a slot seen to have no block. A slot not in the map is unknown: SlotHashes
 * keeps only the last 512 slots, so old hashes can't be read back from RPC unless they were saved while live.
 * rule = { minSlots, maxSlots, threshold }. Returns { status: "match" | "mismatch" | "incomplete", rows, first, last, forced, note }.
 */
export async function verifyClose(g, rule, launchBytes, hashes) {
  const { first, last } = M.closeWindow(g.openSlot, rule.minSlots, rule.maxSlots);
  const close = BigInt(g.closeSlot), thr = BigInt(rule.threshold), rows = [];
  let status = "match", note = "";
  const bad = (s, n) => { if (status !== "mismatch") { status = s; note = n; } };
  if (close < first || close > last) {
    return { status: "mismatch", rows, first, last, forced: false, note: `close slot ${close} is outside the window ${first}–${last}` };
  }
  for (let c = first; c <= close && c < last; c++) {
    const h = hashes.get(c);
    if (h === "skipped") { rows.push({ slot: c, state: "skipped" }); if (c === close) bad("mismatch", `slot ${c} was skipped, so it can't close the glob`); continue; }
    if (!h) { rows.push({ slot: c, state: "unknown" }); if (status === "match") bad("incomplete", `the hash of slot ${c} is no longer available`); continue; }
    const flip = await M.flipValue(h, launchBytes, BigInt(g.id)), closes = flip < thr;
    rows.push({ slot: c, state: closes ? "closes" : "open", flip, hash: h });
    if (closes && c < close) bad("mismatch", `slot ${c}'s flip closes the glob, but the chain closed it at ${close}`);
    if (!closes && c === close) bad("mismatch", `the chain closed the glob at ${close}, but that slot's flip says stay open`);
  }
  const forced = close === last;
  if (forced) rows.push({ slot: last, state: "forced" });
  return { status, rows, first, last, forced, note };
}

/** The close rule a glob used: the opening glob (id 0) has its own, from the config at creation. */
export const closeRule = (g, launch, cfg) => BigInt(g.id) === 0n
  ? { minSlots: cfg.openingGlobSlots, maxSlots: cfg.openingMaxSlots, threshold: cfg.openingCloseThreshold, opening: true }
  : { minSlots: launch.globMinSlots, maxSlots: launch.globMaxSlots, threshold: launch.closeThreshold, opening: false };

/** The clearing constants a fill needs, from a settled glob. */
export const clearingOf = g => ({ buyTotal: g.b, sellTotal: g.s, buyEff: g.be, sellEff: g.se, priceNum: g.pn, priceDen: g.pd });

/**
 * What one order should receive (buyer_fill / seller_fill), and whether its Claimed event agrees.
 * order = OrderPlaced { side, amount, fee }; claimed = Claimed { tokens, quote, baseRefund } or null.
 */
export function verifyFill(g, order, feeBps, claimed = null) {
  const c = clearingOf(g);
  let expect;
  if (order.side === "buy") {
    const f = M.buyerFill(c, order.amount, order.fee);
    expect = { tokens: f.tokens, quote: f.quoteRefund + f.feeRefund, baseRefund: 0n, detail: f };
  } else {
    const f = M.sellerFill(c, order.amount, feeBps);
    expect = { tokens: 0n, quote: f.quoteNet, baseRefund: f.baseRefund, detail: f };
  }
  const ok = claimed ? claimed.tokens === expect.tokens && claimed.quote === expect.quote && claimed.baseRefund === expect.baseRefund : null;
  return { expect, claimed, ok };
}

/** The glob's orders against its totals: count, Σ buys = B, Σ sells = S (only meaningful once all are loaded). */
export function verifyOrders(g, orders) {
  let b = 0n, s = 0n;
  for (const o of orders) if (o.side === "buy") b += o.amount; else s += o.amount;
  const complete = BigInt(orders.length) === BigInt(g.n);
  return { complete, loaded: orders.length, ok: complete ? b === g.b && s === g.s : null, b, s };
}
