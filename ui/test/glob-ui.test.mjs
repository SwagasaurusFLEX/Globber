// The glob math views render for every case without throwing, escape what they show, and the verify logic
// catches a tampered glob. Synthetic data; no RPC.   node --test test/glob-ui.test.mjs

import { test } from "node:test";
import assert from "node:assert/strict";
import * as M from "../src/math.js";
import * as V from "../src/verify.js";
import * as UI from "../src/glob-ui.js";

const SOL = 1_000_000_000n, MTOK = 1_000_000n * 1_000_000n;
const launch = { q0: 100n * SOL, t0: 1000n * MTOK, graduationQuote: 105n * SOL, bandBps: 1000, feeBps: 50, curveQuote: 0n, curveBase: 0n,
  globMinSlots: 2, globMaxSlots: 6, closeThreshold: 1n << 63n };
const params = { graduationQuote: launch.graduationQuote, bandBps: launch.bandBps };

/** A chain of settled globs as the program would emit them. */
function settle(globs) {
  let curve = { quote: launch.q0, base: launch.t0 };
  return globs.map(([b, s], i) => {
    const c = M.clear(curve, params, b, s);
    curve = c.curveAfter;
    return { id: BigInt(i + 1), openSlot: 1000n + 10n * BigInt(i), closeSlot: 1001n + 10n * BigInt(i), n: 2n, b, s, be: c.buyEff, se: c.sellEff,
      pn: c.priceNum, pd: c.priceDen, cq: c.curveAfter.quote, cb: c.curveAfter.base, grad: c.cap === M.CAP.GRADUATION, sig: "x" };
  });
}
const chain = settle([[SOL, 0n], [SOL / 2n, 30n * MTOK], [20n * SOL, 0n], [0n, 200n * MTOK], [10n * SOL, 0n]]);
const L = { ...launch, curveQuote: chain.at(-1).cq, curveBase: chain.at(-1).cb };

test("verifyLaunch: an honest chain matches, and every case shows up", () => {
  const { results, curveNow } = V.verifyLaunch(L, chain);
  assert.ok(results.every(r => r.ok), JSON.stringify(results.filter(r => !r.ok).map(r => r.rows), (k, v) => typeof v === "bigint" ? String(v) : v));
  assert.ok(curveNow.ok);
  const cases = results.map(r => M.clearCase(r.clearing));
  assert.ok(cases.includes("band-capped") && cases.includes("graduation-capped"), cases.join());
});

test("verifyLaunch: a tampered price or curve is caught at that glob", () => {
  const bad = chain.map(g => ({ ...g }));
  bad[1].pn += 1n;
  const r = V.verifyLaunch(L, bad).results;
  assert.equal(r[1].ok, false);
  assert.deepEqual(r[1].rows.filter(x => !x.ok).map(x => x.field), ["price_num"]);
  // A gap in the loaded history: globs after it can't be checked (not "matched").
  const gap = V.verifyLaunch(L, chain.filter(g => g.id !== 3n)).results;
  assert.equal(gap.find(x => x.id === 4n).missing, true);
});

test("verifyFill: recomputed fills against Claimed events", () => {
  const g = chain[1], fee = M.buyFee(SOL / 4n, 50);
  const f = V.verifyFill(g, { side: "buy", amount: SOL / 4n, fee }, 50, null);
  assert.equal(f.ok, null);
  const claimed = { tokens: f.expect.tokens, quote: f.expect.quote, baseRefund: 0n };
  assert.equal(V.verifyFill(g, { side: "buy", amount: SOL / 4n, fee }, 50, claimed).ok, true);
  assert.equal(V.verifyFill(g, { side: "buy", amount: SOL / 4n, fee }, 50, { ...claimed, tokens: claimed.tokens + 1n }).ok, false);
});

test("verifyClose: match, mismatch, forced and incomplete", async () => {
  const lk = new Uint8Array(32).fill(3), rule = { minSlots: 2, maxSlots: 6, threshold: 1n << 63n };
  const hashes = new Map();
  // Find hashes whose flip stays open / closes for glob 9.
  let open = null, closes = null;
  for (let i = 0; i < 64 && (!open || !closes); i++) {
    const hsh = new Uint8Array(32).fill(i);
    const x = await M.flipValue(hsh, lk, 9n);
    if (x >= rule.threshold) open ??= hsh; else closes ??= hsh;
  }
  const g = { id: 9n, openSlot: 100n, closeSlot: 102n };
  hashes.set(101n, open); hashes.set(102n, closes);
  assert.equal((await V.verifyClose(g, rule, lk, hashes)).status, "match");
  hashes.set(101n, closes);
  assert.equal((await V.verifyClose(g, rule, lk, hashes)).status, "mismatch");
  hashes.set(101n, "skipped");
  assert.equal((await V.verifyClose(g, rule, lk, hashes)).status, "match");
  hashes.delete(101n);
  assert.equal((await V.verifyClose(g, rule, lk, hashes)).status, "incomplete");
  const forced = new Map([[101n, open], [102n, open], [103n, open], [104n, open]]);
  const r = await V.verifyClose({ id: 9n, openSlot: 100n, closeSlot: 105n }, rule, lk, forced);
  assert.equal(r.status, "match"); assert.equal(r.forced, true);
});

test("live panel, flips, verify and history render, and escape owner text", () => {
  const live = { ...L, status: 0, openLive: true, openGlobId: 6n, openSlot: 2000n, openMinSlots: 2, openMaxSlots: 6, openOrderCount: 3,
    openBuyTotal: 3n * SOL, openSellTotal: 50n * MTOK, openThreshold: 1n << 63n, curveQuote: 101n * SOL, curveBase: 990n * MTOK };
  const orders = [{ side: "buy", amount: SOL, owner: "<script>x", sig: "s" }];
  const html = UI.liveHtml({ L: live, slot: 2003n, closedSlot: null, orders, feed: "ws", you: "<b>1</b>" });
  assert.match(html, /PRICE IF IT CLOSED NOW/);
  assert.match(html, /p\*/);
  assert.ok(!html.includes("<script>"), "owner text must be escaped");
  for (const [b, s] of [[0n, 0n], [SOL, 0n], [0n, 10n * MTOK], [50n * SOL, 0n]]) UI.liveHtml({ L: { ...live, openBuyTotal: b, openSellTotal: s }, slot: 2003n, closedSlot: null, orders: [], feed: "poll", you: "" });
  UI.liveHtml({ L: { ...live, openLive: false }, slot: 2003n, orders: [] });
  UI.liveHtml({ L: { ...live, status: 2 }, slot: 2003n, orders: [] });
  const flips = [{ slot: 2001n, state: "open", flip: 1n << 63n }, { slot: 2002n, state: "skipped" }, { slot: 2003n, state: "closes", flip: 5n }];
  assert.match(UI.flipsHtml({ L: live, slot: 2004n, flips, closedSlot: 2003n }), /CLOSED/);
  assert.match(UI.flipsHtml({ L: live, slot: 2000n, flips: [], closedSlot: null }), /Too early to close/);
  const { results } = V.verifyLaunch(L, chain);
  const g = chain[2], r = results[2];
  const vh = UI.verifyHtml({ id: g.id, g, params, from: r.from, clearing: r, rule: { ...V.closeRule(g, L, {}), threshold: 1n << 63n }, close: null, isLast: false,
    curveNow: { ok: true }, fills: [], orders: { complete: false, loaded: 0 }, ownerFilter: '"><img>' }, "KEY");
  assert.match(vh, /MATCHES THE CHAIN/);
  assert.ok(!vh.includes('"><img>'));
  assert.match(UI.verifyHtml({ id: 99n, g: null, params, historyNote: "x" }, "KEY"), /VERIFY GLOB #99/);
  const hh = UI.historyHtml(chain, { solVolume: 5n * SOL, owners: 3, orders: 10n, globs: 5 }, "KEY", new Map([[2n, false]]), { busy: false, done: true, read: 0 });
  assert.match(hh, /UNIQUE OWNERS/);
  assert.match(hh, /#\/launch\/KEY\/glob\/3/);
});
