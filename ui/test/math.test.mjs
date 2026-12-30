// Parity: the UI's JavaScript clearing math (src/math.js) against the Rust crate (crates/globber-math).
//
//   node --test test/math.test.mjs          (or: npm test)
//
// Vectors come from the Rust property tests themselves (crates/globber-math/tests/properties.rs records every
// clearing and fill it checks when GLOBBER_VECTORS is set). Two sets:
//   - test/vectors/sample.jsonl: a committed slice, so this runs anywhere;
//   - all of them, when present: GLOBBER_VECTORS=$PWD/target/math-vectors cargo test -p globber-math --release --test properties
//     (from the repo root; ~310k cases, ~130 MB, kept out of git). Point GLOBBER_VECTORS at another directory to use it.
//     The close-rule cases come from `cargo test -p globber --release --test close_vectors`.
// The Lean model behind the proofs reads the same files; proofs/check.sh runs Rust, Lean and JS together.
// Every field must be identical: price_num/price_den, buy_eff, sell_eff, tokens, curve after, cap, and every fill.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createReadStream, existsSync, readdirSync } from "node:fs";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import path from "node:path";
import * as M from "../src/math.js";

const here = path.dirname(fileURLToPath(import.meta.url));
const SAMPLE = path.join(here, "vectors", "sample.jsonl");
const FULL = process.env.GLOBBER_VECTORS || path.join(here, "..", "..", "target", "math-vectors");
const CAPS = { None: 0, BandBuys: 1, BandSells: 2, Graduation: 3 };
const SOL = 1_000_000_000n, MTOK = 1_000_000n * 1_000_000n;

const errName = e => (e instanceof M.MathError ? e.code : (() => { throw e; })());

const orNone = f => { try { return String(f()); } catch (e) { errName(e); return "none"; } };
const bytes = hex => Uint8Array.from(hex.match(/../g), x => parseInt(x, 16));

/** Check one recorded case. Returns nothing; throws with the case on any difference. */
async function check(v) {
  if (v.k === "u256") {
    const [a, b, c, d] = [v.a, v.b, v.c, v.d].map(BigInt);
    assert.equal(orNone(() => M.mulDiv(a, b, d)), v.div);
    assert.equal(orNone(() => M.mulDivCeil(a, b, d)), v.ceil);
    assert.equal(a * b < c * d ? "Less" : a * b > c * d ? "Greater" : "Equal", v.cmp);
    return;
  }
  if (v.k === "close") {
    const launch = bytes(v.launch), globId = BigInt(v.glob_id), threshold = BigInt(v.threshold);
    const hashes = new Map(v.slots.map(([slot, hash]) => [BigInt(slot), bytes(hash)]));
    for (const [, hash, closes] of v.slots) assert.equal((await M.flipValue(bytes(hash), launch, globId)) < threshold ? "1" : "0", closes);
    const got = await M.closedAt({ launch, globId, openSlot: BigInt(v.open), minSlots: v.min, maxSlots: v.max, threshold,
      checkedTo: BigInt(v.checked_to) }, hashes, BigInt(v.now));
    assert.equal(got === null ? "none" : String(got), v.out);
    return;
  }
  const curve = { quote: BigInt(v.q), base: BigInt(v.t) }, params = { graduationQuote: BigInt(v.grad), bandBps: v.band };
  if (v.k === "limit") {
    let got;
    try { got = M.limitOk(curve, params, BigInt(v.gb), BigInt(v.gs), v.sell, BigInt(v.amount), { quote: BigInt(v.lq), base: BigInt(v.lb) }); }
    catch (e) { got = errName(e); }
    assert.equal(got, v.ok);
    return;
  }
  let c;
  try { c = M.clear(curve, params, BigInt(v.b), BigInt(v.s)); }
  catch (e) { assert.equal(errName(e), v.err); return; }
  assert.equal(v.err, undefined, "JS cleared where Rust failed with " + v.err);
  const o = v.out;
  assert.deepEqual(
    [c.buyEff, c.sellEff, c.priceNum, c.priceDen, c.tokensToBuyers, c.quoteToSellers, c.curveAfter.quote, c.curveAfter.base, c.cap],
    [o.buy_eff, o.sell_eff, o.pn, o.pd, o.tb, o.qs, o.q_after, o.t_after].map(BigInt).concat(CAPS[o.cap]),
  );
  assert.equal(M.buyFeesEarned(c, BigInt(v.fee_total)), BigInt(v.earned));
  for (const [a, f, ...want] of v.buys) {
    let got;
    try { const x = M.buyerFill(c, BigInt(a), BigInt(f)); got = [x.tokens, x.quoteRefund, x.feeRefund].map(String); }
    catch (e) { got = [errName(e)]; }
    assert.deepEqual(got, want, `buy ${a}`);
  }
  for (const [a, ...want] of v.sells) {
    let got;
    try { const x = M.sellerFill(c, BigInt(a), v.fee_bps); got = [x.gross, x.fee, x.quoteNet, x.baseRefund].map(String); }
    catch (e) { got = [errName(e)]; }
    assert.deepEqual(got, want, `sell ${a}`);
  }
}

async function runFile(file) {
  let n = 0;
  for await (const line of createInterface({ input: createReadStream(file), crlfDelay: Infinity })) {
    if (!line) continue;
    const v = JSON.parse(line);
    try { await check(v); } catch (e) { e.message = `${path.basename(file)} line ${n + 1}: ${e.message}\ncase: ${line}`; throw e; }
    n++;
  }
  return n;
}

test("parity: committed sample of the Rust property-test vectors", async () => {
  const n = await runFile(SAMPLE);
  assert.ok(n > 1000, "sample too small: " + n);
});

test("parity: every Rust property-test vector (when generated)", async t => {
  const files = existsSync(FULL) ? readdirSync(FULL).filter(f => f.endsWith(".jsonl")) : [];
  if (!files.length) return t.skip(`no vectors in ${FULL}; generate them with GLOBBER_VECTORS (see the top of this file)`);
  let total = 0;
  for (const f of files.sort()) {
    const n = await runFile(path.join(FULL, f));
    t.diagnostic(`${f}: ${n} cases identical`);
    total += n;
  }
  t.diagnostic(`total: ${total} cases identical`);
  assert.ok(total > 200_000, "expected the full set, got " + total);
});

// The crate's own unit tests (crates/globber-math/src/lib.rs), with their exact numbers.
const example = { quote: 100n * SOL, base: 1000n * MTOK };
const noCaps = { graduationQuote: M.U64_MAX, bandBps: 0 };

test("lib.rs worked example (SPEC 1.2)", () => {
  const c = M.clear(example, noCaps, 10n * SOL, 20n * MTOK);
  assert.equal(c.priceNum, 110n * SOL);
  assert.equal(c.priceDen, 1020n * MTOK);
  assert.equal(M.buyerFill(c, 5n * SOL, 0n).tokens, 46_363_636_363_636n);
  assert.equal(M.sellerFill(c, 20n * MTOK, 0).gross, 2_156_862_745n);
  assert.equal(c.curveAfter.quote, 107_843_137_255n);
  assert.equal(c.cap, M.CAP.NONE);
  assert.equal(M.clearCase(c), "buy-dominant");
});

test("lib.rs band example (SPEC 6.7)", () => {
  const c = M.clear(example, { graduationQuote: M.U64_MAX, bandBps: 1000 }, 20n * SOL, 0n);
  assert.equal(c.cap, M.CAP.BAND_BUYS);
  assert.equal(c.buyEff, 10n * SOL);
  const f = M.buyerFill(c, 10n * SOL, 0n);
  assert.equal(f.quoteRefund, 5n * SOL);
  assert.equal(f.tokens, 45_454_545_454_545n);
  assert.equal(M.clearCase(c), "band-capped");
});

test("lib.rs single-sided and balanced globs", () => {
  assert.equal(M.clear(example, noCaps, 10n * SOL, 0n).tokensToBuyers, 90_909_090_909_090n);
  assert.equal(M.clear(example, noCaps, 0n, 20n * MTOK).quoteToSellers, 1_960_784_313n);
  const bal = M.clear(example, noCaps, 10n * SOL, 100n * MTOK);
  assert.deepEqual(bal.curveAfter, example);
  assert.equal(M.clearCase(bal), "balanced");
  assert.equal(M.clearCase(M.clear(example, noCaps, 0n, MTOK)), "sell-dominant");
});

test("lib.rs graduation crossing, reopened curve and errors", () => {
  const p = { graduationQuote: 105n * SOL, bandBps: 0 };
  const c = M.clear(example, p, 20n * SOL, 10n * MTOK);
  assert.equal(c.cap, M.CAP.GRADUATION);
  assert.equal(c.curveAfter.quote, 105n * SOL);
  assert.ok(c.buyEff - 6_050_000_000n <= 2n && 6_050_000_000n - c.buyEff <= 2n);
  const again = M.clear(c.curveAfter, p, SOL, 0n);
  assert.equal(again.cap, M.CAP.GRADUATION);
  assert.equal(again.buyEff, 0n);
  assert.throws(() => M.clear({ quote: 105n * SOL + 1n, base: c.curveAfter.base }, p, SOL, 0n), { message: "AlreadyGraduated" });
  assert.throws(() => M.clear(example, noCaps, 0n, 0n), { message: "EmptyGlob" });
  assert.throws(() => M.clear({ quote: 0n, base: 1n }, noCaps, 1n, 0n), { message: "InvalidCurve" });
  assert.throws(() => M.clear(example, noCaps, M.MAX_GLOB_TOTAL + 1n, 0n), { message: "Overflow" });
  assert.throws(() => M.buyerFill(c, 21n * SOL, 0n), { message: "BadOrder" });
});

test("trace records the same computation it returns", () => {
  const tr = [];
  const c = M.clear(example, { graduationQuote: 105n * SOL, bandBps: 1000 }, 20n * SOL, 10n * MTOK, tr);
  const last = tr.at(-1);
  assert.equal(last.step, "clear");
  assert.equal(last.pn, c.priceNum);
  assert.equal(last.qAfter, c.curveAfter.quote);
  assert.ok(tr.some(s => s.step === "graduation"));
});

test("close rule: window, flip and closedAt follow oracle.rs", async () => {
  assert.deepEqual(M.closeWindow(100n, 2, 6), { first: 101n, last: 105n });
  assert.deepEqual(M.closeWindow(100n, 0, 0), { first: 100n, last: 100n });
  const launch = new Uint8Array(32).fill(7), hash = new Uint8Array(32).fill(9);
  const x = await M.flipValue(hash, launch, 3n);
  // Independent recomputation with node's own crypto.
  const { createHash } = await import("node:crypto");
  const id = Buffer.alloc(8); id.writeBigUInt64LE(3n);
  assert.equal(x, createHash("sha256").update(hash).update(launch).update(id).digest().readBigUInt64LE(0));
  const g = { launch, globId: 3n, openSlot: 100n, minSlots: 2, maxSlots: 6 };
  const hashes = new Map([[101n, hash], [102n, hash], [104n, hash]]);
  // Threshold above the flip: the first hashed slot in the window closes it.
  assert.equal(await M.closedAt({ ...g, threshold: x + 1n }, hashes, 110n), 101n);
  // Below: no slot closes by flip, forced at last = 105 (once now > 105).
  assert.equal(await M.closedAt({ ...g, threshold: x }, hashes, 105n), null);
  assert.equal(await M.closedAt({ ...g, threshold: x }, hashes, 106n), 105n);
  // checkedTo skips slots already checked; a slot with no hash is passed over.
  assert.equal(await M.closedAt({ ...g, threshold: x + 1n, checkedTo: 103n }, hashes, 110n), 104n);
});
