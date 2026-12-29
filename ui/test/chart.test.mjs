// The price chart's data and SVG. Synthetic data; no RPC.   node --test test/chart.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { amountText, launchCaps, parsePyth, plain, priceText, setRate, targetFor } from "../src/usd.js";
import { chartSvg, priceSeries, slotClock, windowOf } from "../src/chart.js";

const T = 1_800_000_000_000, SOL = 10n ** 9n, TOK = 10n ** 15n;
const L = { status: 0, q0: 100n * SOL, t0: TOK, createdSlot: 1000n, curveQuote: 120n * SOL, curveBase: TOK, graduationQuote: 500n * SOL, bandBps: 0,
  openGlobId: 3n, openLive: false, openBuyTotal: 0n, openSellTotal: 0n };
const glob = (id, slot, q) => ({ id, closeSlot: slot, cq: q * SOL, cb: TOK, pn: q * SOL, pd: TOK });
const globs = [glob(1n, 2000n, 110n), glob(2n, 10000n, 120n)];
const fmt = p => p.toExponential(3);

test("slotClock: interpolates between known times, 0.4 s a slot outside", () => {
  const c = slotClock([[200, 5000], [100, 1000]]);
  assert.equal(c(150n), 3000); assert.equal(c(210n), 9000);
});

test("series: starts at the launch price, ends at the live curve, no invented points", () => {
  const s = priceSeries(L, globs, slotClock([[10000, T]]), T + 1000);
  assert.deepEqual(s.points.map(p => p.id), [null, 1n, 2n]);
  assert.equal(s.end, T + 1000); assert.equal(s.next, null);
  assert.ok(Math.abs(windowOf(s, "ALL").change - 0.2) < 1e-9);
  assert.ok(Math.abs(windowOf(s, "15M").change - 120 / 110 + 1) < 1e-9);
  // Older globs not loaded yet: don't draw a line from the launch price over the gap.
  assert.equal(priceSeries(L, globs.slice(1), slotClock([[10000, T]]), T).points[0].id, 2n);
});

test("svg: finite geometry in every state, dashed step only with orders waiting", () => {
  const clock = slotClock([[10000, T]]);
  const many = Array.from({ length: 5000 }, (_, i) => glob(BigInt(i + 1), 2000n + BigInt(i), 100n + BigInt(i % 50)));
  const cases = [[L, globs], [L, []], [{ ...L, openLive: true, openBuyTotal: 5n * SOL }, globs], [{ ...L, status: 2 }, globs], [L, many], [{ ...L, openGlobId: 0n }, []]];
  for (const [l, g] of cases) for (const r of ["15M", "1H", "1D", "ALL"]) for (const w of [340, 900]) {
    const c = chartSvg(priceSeries(l, g, clock, T), r, w, 280, fmt);
    assert.ok(!/NaN|Infinity|undefined/.test(c.svg), c.svg.match(/.{40}(NaN|Infinity|undefined).{10}/)?.[0]);
    assert.equal(c.svg.includes('class="cn"'), !!l.openLive);
    const h = c.at(w / 2); if (g.length) assert.ok(h.p > 0 && Number.isFinite(h.x + h.y));
    assert.ok(c.svg.length < 60_000);
  }
});

test("dollars: plain decimals, never scientific; SOL without a rate", () => {
  setRate(0); assert.equal(priceText(8.864e-9), "0.00000000886 SOL");
  setRate(59.72);
  assert.equal(priceText(8.864e-9), "$0.000000529");
  assert.equal(amountText(8.9), "$531.51"); assert.equal(amountText(100_000), "$5.97M"); assert.equal(amountText(0), "$0");
  for (let e = -15; e < 9; e++) assert.ok(!/e/.test(plain(1.234 * 10 ** e)));
  setRate(0);
});

test("Pyth account: only the right, verified, fresh one counts", () => {
  const d = new Uint8Array(134), v = new DataView(d.buffer), put = (o, h) => h.match(/../g).forEach((x, i) => (d[o + i] = parseInt(x, 16)));
  put(0, "22f123639d7ef4cd"); d[40] = 1; put(41, "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d");
  v.setBigInt64(73, 5972107690n, true); v.setInt32(89, -8, true); v.setBigInt64(93, 1000n, true);
  const own = "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ";
  assert.ok(Math.abs(parsePyth(d, own, 1010) - 59.7210769) < 1e-9);
  assert.equal(parsePyth(d, own, 9999), 0); assert.equal(parsePyth(d, "other", 1010), 0);
  d[41] ^= 1; assert.equal(parsePyth(d, own, 1010), 0);
});

test("launchCaps: matches a real devnet launch (7 SOL, 3x, 1B supply)", () => {
  const { start, grad } = launchCaps(7, 3); // on chain: 6.696e-9 SOL a token at launch, 2.009e-8 at graduation
  assert.ok(Math.abs(start / 6.696 - 1) < 0.002, String(start));
  assert.ok(Math.abs(grad / 20.09 - 1) < 0.002, String(grad));
  for (const m of [1.5, 3, 8, 16]) for (const usd of [5000, 12345]) {
    const t = targetFor(usd / 59.7, m), got = launchCaps(t, m).start * 59.7;
    assert.ok(got >= usd && got < usd * 1.001, `${m}x ${usd}: ${got}`);
  }
});
