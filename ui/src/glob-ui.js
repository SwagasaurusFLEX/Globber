// Markup for the glob math views: the live panel (open glob, clearing formula, coin flips), the verify view
// and the glob history bars. Pure string builders over data passed in; every value that isn't ours is escaped
// or is a BigInt/number we format. Numbers are shown exactly (integers in base units) next to readable units.

import * as M from "./math.js";
import { amountText, plain, priceText, solUnder } from "./usd.js";

export const esc = s => String(s).replace(/[&<>"']/g, ch => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[ch]);
export const commas = n => n.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
const trimDec = (v, d) => { const neg = v < 0n; if (neg) v = -v; const s = v.toString().padStart(d + 1, "0"); const r = (s.slice(0, -d) + "." + s.slice(-d)).replace(/\.?0+$/, ""); return (neg ? "-" : "") + r; };
/** Exact SOL from lamports, and exact tokens from 6-decimal units. */
export const solStr = lamports => trimDec(BigInt(lamports), 9);
export const tokStr = units => trimDec(BigInt(units), 6);
/** SOL per whole token from a lamports-per-unit ratio, 6 significant digits. */
export function priceStr(num, den) {
  if (!den || den === 0n) return "–";
  return pf(Number(num) / Number(den) / 1000);
}
/** The same price for people: dollars, or plain SOL when there is no rate. */
export const priceUsd = (num, den) => priceText(den ? Number(num) / Number(den) / 1000 : 0);
const pf = p => (!(p > 0) ? "0" : p >= 1e-4 ? String(+p.toPrecision(6)) : p.toExponential(5));
const lam = v => `<b>${commas(v)}</b> <span class="u">lamports · ${solStr(v)} SOL</span>`;
const units = v => `<b>${commas(v)}</b> <span class="u">units · ${tokStr(v)} tokens</span>`;
const n = v => `<b>${commas(v)}</b>`;
const blockUrl = slot => `https://explorer.solana.com/block/${slot}?cluster=devnet`;
const txUrl = sig => `https://explorer.solana.com/tx/${sig}?cluster=devnet`;
const frac = (x, digits = 4) => (Number(x) / 2 ** 64).toFixed(digits);
export const CASE_TEXT = {
  "buy-dominant": "BUY-DOMINANT · B·T > S·Q: more SOL in than tokens out at spot, so p* is above spot",
  "sell-dominant": "SELL-DOMINANT · B·T < S·Q: more tokens out than SOL in at spot, so p* is below spot",
  "balanced": "BALANCED · B·T = S·Q: buys and sells match at spot, so p* is the spot price and the curve doesn't move",
  "band-capped": "BAND-CAPPED · the uncapped price would leave the band, so one side fills pro rata and the rest is refunded",
  "graduation-capped": "GRADUATION-CAPPED · buys fill pro rata so the curve lands exactly on the graduation target; the launch graduates",
};

/** The same five cases in one plain sentence each, for the default view. */
export const CASE_PLAIN = {
  "buy-dominant": "More buying than selling, so the price goes up.",
  "sell-dominant": "More selling than buying, so the price goes down.",
  "balanced": "Buying and selling match, so the price stays put.",
  "band-capped": "The price hit this coin's limit for one glob. One side fills partly and gets the rest back.",
  "graduation-capped": "This glob reaches the graduation target. Buys fill partly and get the rest back.",
};
/** Detail that starts folded. app.js keeps a fold open across re-renders by its data-k. */
const fold = (k, title, body) => `<details class="fold" data-k="${k}"><summary>${title}</summary><div class="fold-in">${body}</div></details>`;
/** Slots as rough seconds (~0.4 s a slot). */
const secs = slots => `~${Math.max(1, Math.round(Number(slots) * 0.4))} s`;

/**
 * The clearing, written out with the actual values, step by step, from the trace `clear` recorded.
 * Returns HTML lines for a <div class="formula">.
 */
export function formulaHtml(c, trace, params) {
  const q = c.curveBefore.quote, t = c.curveBefore.base, B = c.buyTotal, S = c.sellTotal;
  const L = [];
  const row = (k, v) => L.push(`<div class="fl"><span class="fk">${k}</span><span class="fv">${v}</span></div>`);
  const sub = s => L.push(`<div class="fs">${s}</div>`);
  row("Q", lam(q) + " <span class='u'>virtual SOL in the curve</span>");
  row("T", units(t) + " <span class='u'>virtual tokens in the curve</span>");
  row("B", lam(B) + " <span class='u'>buys, net of fee</span>");
  row("S", units(S) + " <span class='u'>sells</span>");
  row("spot", `Q / T = <b>${priceStr(q, t)}</b> <span class="u">SOL per token</span>`);
  for (const s of trace) {
    if (s.step === "band-ok") sub(`band β = ${Number(params.bandBps) / 100}%: the uncapped price stays within spot ×/÷ ${(Number(s.up) / 10_000).toFixed(4)} · no cap`);
    if (s.step === "band-buys") {
      sub(`band β = ${Number(params.bandBps) / 100}%: uncapped (Q+B)/(T+S) would pass the ceiling Q(1+β)/T, so buys fill pro rata`);
      row("B_e", `⌊Q·(1+β)·(T+S) / T⌋ − Q = ${commas(s.bound)} − ${commas(q)} = ${n(s.bandEff)}${s.bandEff > B ? ` → min(·, B) = ${n(s.buyEff)}` : ""}`);
      sub(`refunded pro rata: B − B_e = ${commas(B - s.buyEff)} lamports (and their fees)`);
    }
    if (s.step === "band-sells") {
      sub(`band β = ${Number(params.bandBps) / 100}%: uncapped (Q+B)/(T+S) would fall under the floor Q/(T(1+β)), so sells fill pro rata`);
      row("S_e", `⌊(Q+B)·(1+β)·T / Q⌋ − T = ${commas(s.bound)} − ${commas(t)} = ${n(s.bandEff)}${s.bandEff > S ? ` → min(·, S) = ${n(s.sellEff)}` : ""}`);
      sub(`returned pro rata: S − S_e = ${commas(S - s.sellEff)} token units`);
    }
    if (s.step === "graduation-not-reached") {
      sub(params.graduationQuote >= M.U64_MAX ? "no graduation target" :
        `curve after would be ${commas(s.quoteAfterUncapped)} < C = ${commas(params.graduationQuote)} (graduation quote) · no cap`);
    }
    if (s.step === "graduation") {
      sub(`curve after would be ${commas(s.quoteAfterUncapped)} ≥ C = ${commas(params.graduationQuote)}: this glob reaches graduation`);
      row("B_e", `largest x ≤ B with Q'(x) ≤ C · start C·(T+S_e)/T − Q = ${commas(s.start)} · ${s.steps} step${s.steps === 1 ? "" : "s"} → ${n(s.buyEff)}`);
      sub(`refunded pro rata: B − B_e = ${commas(B - s.buyEff)} lamports (and their fees)`);
    }
    if (s.step === "clear") {
      row("p*", `(Q + B_e) / (T + S_e) = ${commas(s.pn)} / ${commas(s.pd)} = <b class="acc">${priceStr(s.pn, s.pd)}</b> <span class="u">SOL per token</span>`);
      row("TB", `⌊B_e·(T+S_e) / (Q+B_e)⌋ = ${units(s.tb)} <span class="u">to buyers, pro rata</span>`);
      row("QS", `⌊S_e·(Q+B_e) / (T+S_e)⌋ = ${lam(s.qs)} <span class="u">to sellers before fee, pro rata</span>`);
      row("after", `Q' = Q + B_e − QS = ${n(s.qAfter)} · T' = T + S_e − TB = ${n(s.tAfter)}`);
    }
  }
  return L.join("");
}

/** A1: the open glob. Price and one plain sentence up front; the formula and raw values are folded. */
export function liveHtml(st) {
  const { L, slot, closedSlot, orders, feed, you } = st;
  const head = `<div class="h">THE OPEN GLOB</div>`;
  if (L.status !== 0) return head + `<div class="dim">${L.status === 1 ? "Target reached. The liquidity moves to Raydium next." : "This coin graduated and trades on Raydium."}</div>`;
  const params = { graduationQuote: L.graduationQuote, bandBps: L.bandBps };
  const curve = { quote: L.curveQuote, base: L.curveBase };
  const spot = priceStr(curve.quote, curve.base);
  const big = (k, v, num, den) => `<div class="ind"><span class="k">${k}</span><span class="v">${v} <small>per token${v.startsWith("$") ? ` · ${plain(Number(num) / Number(den) / 1000)} SOL` : ""}</small></span></div>`;
  if (!L.openLive) return head + big("PRICE NOW", priceUsd(curve.quote, curve.base), curve.quote, curve.base) + `<div class="plain">No glob is open. The next order starts one.</div>`;

  const kv = (k, v) => `<div class="mk"><span>${k}</span><b>${v}</b></div>`;
  const elapsed = slot > L.openSlot ? slot - L.openSlot : 0n;
  const math = [`<div class="mgrid">
    ${kv("OPEN SLOT", `<a href="${blockUrl(L.openSlot)}" target="_blank" rel="noopener">${commas(L.openSlot)}</a>`)}${kv("SLOTS ELAPSED", commas(elapsed))}
    ${kv("LENGTH", `${L.openMinSlots}–${L.openMaxSlots} slots`)}${kv("SPOT Q/T", spot + " SOL")}
    ${kv("BUYS B", solStr(L.openBuyTotal) + " SOL")}${kv("SELLS S", tokStr(L.openSellTotal) + " tok")}
    ${kv("UPDATES", feed === "ws" ? "live" : "every 2 s")}</div>`];
  const parts = [];
  if (L.openBuyTotal === 0n && L.openSellTotal === 0n) {
    parts.push(big("PRICE NOW", priceUsd(curve.quote, curve.base), curve.quote, curve.base), `<div class="plain">No orders in this glob yet.</div>`);
  } else {
    const trace = [];
    let c = null, err = "";
    try { c = M.clear(curve, params, L.openBuyTotal, L.openSellTotal, trace); } catch (e) { err = e.message; }
    if (c) {
      const kind = M.clearCase(c);
      parts.push(big(closedSlot != null ? "FINAL PRICE FOR EVERYONE IN IT" : "PRICE IF IT CLOSED NOW", priceUsd(c.priceNum, c.priceDen), c.priceNum, c.priceDen), `<div class="plain">${CASE_PLAIN[kind]}</div>`);
      math.push(`<div class="case">${esc(CASE_TEXT[kind])}</div><div class="formula">${formulaHtml(c, trace, params)}</div>`);
    } else parts.push(`<div class="err">clearing error: ${esc(err)}</div>`);
  }
  if (you) parts.push(`<div class="you"><span class="k">YOUR ORDER WOULD GET</span> ${you}<div class="dim">This changes if more orders join before the glob closes.</div></div>`);
  if (orders?.length) {
    math.push(`<div class="mini-h">ORDERS IN THIS GLOB</div><div class="olist">` +
      orders.slice(-12).reverse().map(o => `<a href="${txUrl(o.sig)}" target="_blank" rel="noopener" class="${o.side === "buy" ? "b" : "s"}">${o.side.toUpperCase()} ${o.side === "buy" ? solStr(o.amount) + " SOL" : tokStr(o.amount) + " tok"} · ${esc(o.owner.slice(0, 4))}…</a>`).join("") +
      (orders.length > 12 ? `<span class="dim">+${orders.length - 12} more</span>` : "") + `</div>`);
  }
  return head + parts.join("") + fold("live-math", "Show the math", math.join(""));
}

/**
 * A2: the coin flip, slot by slot. `flips` = [{ slot, state: "open"|"closes"|"skipped"|"wait", flip? }] for the
 * decided slots from the first eligible one, computed by app.js with math.flipValue.
 */
export function flipsHtml(st) {
  const { L, slot, flips, closedSlot } = st;
  const h = `<div class="h">THE COIN FLIP</div>`;
  if (L.status !== 0 || !L.openLive) return h + `<div class="dim">${L.status !== 0 ? "No more globs on this coin." : "Starts when the next glob opens."}</div>`;
  const { first, last } = M.closeWindow(L.openSlot, L.openMinSlots, L.openMaxSlots);
  const thr = L.openThreshold, p = Number(thr) / 2 ** 64;
  const cells = [];
  const shown = flips.slice(-36), hidden = flips.length - shown.length;
  if (hidden > 0) cells.push(`<span class="fl-more">+${hidden} earlier slots stayed open</span>`);
  for (const f of shown) {
    const t = f.forced ? "maximum length reached: forced close" : f.state === "skipped" ? "skipped: no block, no hash" : f.state === "wait" ? "hash not read yet" : `flip ${frac(f.flip, 6)} vs ${frac(thr, 6)}`;
    const x = f.forced ? "max" : f.state === "skipped" ? "skip" : f.state === "wait" ? "…" : frac(f.flip, 3);
    cells.push(`<a class="flip ${f.state}${f.forced ? " forced" : ""}" href="${blockUrl(f.slot)}" target="_blank" rel="noopener" title="slot ${f.slot} · ${t}"><span class="s">…${String(f.slot).slice(-4)}</span><span class="x">${x}</span><span class="r">${f.forced ? "FORCED" : f.state === "closes" ? "CLOSED" : f.state === "open" ? "open" : ""}</span></a>`);
  }
  const next = slot < first ? first : slot;
  if (closedSlot == null && next <= last) {
    cells.push(`<span class="flip next${next === last ? " forced" : ""}" title="slot ${next}"><span class="s">…${String(next).slice(-4)}</span><span class="x">?</span><span class="r">${next === last ? "forced" : "next"}</span></span>`);
  }
  const now = closedSlot != null ? "This glob has closed."
    : slot < first ? `Too early to close. The flips start in ${secs(first - slot)}.`
    : next >= last ? "Time's up. It closes now."
    : `Still open. It closes in ${secs(last - slot)} at the latest.`;
  return h + `<div class="flip-now">${now}</div>
    <div class="plain">${p >= 0.1 ? "About every 0.4 seconds" : "After the minimum time, about every 0.4 seconds"}, a coin flip decides if the glob closes. The chance is ${(p * 100).toFixed(p < 0.1 ? 1 : 0)}% each time. Nobody can know the result early.</div>` +
    fold("flip-math", "Show every flip", `<div class="flips">${cells.join("") || '<span class="dim">no flips yet</span>'}</div>
    <div class="mgrid">
      <div class="mk"><span>THRESHOLD</span><b title="${commas(thr)}">${frac(thr, 6)} × 2^64</b></div>
      <div class="mk"><span>FIRST SLOT THAT CAN CLOSE</span><b>${commas(first)}</b></div>
      <div class="mk"><span>FORCED CLOSE</span><b>${commas(last)}</b></div></div>
    <div class="rule">slot c closes the glob if u64_le(sha256(slot_hash(c) ‖ launch ‖ glob_id)[0..8]) &lt; threshold · hashes from the SlotHashes sysvar · a skipped slot has no hash and can't close it</div>`);
}

const okMark = ok => (ok === true ? '<span class="ok">✓</span>' : ok === false ? '<span class="bad">✗</span>' : '<span class="dim">–</span>');
const fmtVal = v => (typeof v === "bigint" ? commas(v) : esc(String(v)));

/**
 * A3: verify one past glob. v = { g, clearing: verifyClearing result | null, from, missing, close: verifyClose
 * result | null, rule, fills: [{ o, r, mine }], orders: verifyOrders result, curveNow, params, historyNote }.
 */
export function verifyHtml(v, keyStr) {
  const { g } = v;
  const close = `<a class="tag" href="#/launch/${keyStr}">CLOSE</a>`;
  if (!g) return `<div class="h">VERIFY GLOB #${esc(v.id)} ${close}</div><div class="dim">${esc(v.historyNote || "This glob's GlobSettled event isn't loaded yet.")}</div>`;
  const c = v.clearing;
  const verdict = v.missing ? `<span class="verdict wait">CAN'T CHECK YET · glob #${g.id - 1n}'s result isn't loaded, so the curve before is unknown</span>`
    : c?.ok ? `<span class="verdict good">✓ MATCHES THE CHAIN</span>`
    : `<span class="verdict bad">✗ MISMATCH · ${esc(c?.error || c?.rows.filter(r => !r.ok).map(r => r.field).join(", "))}</span>`;
  const nOk = v.fills.filter(f => f.r.ok === true).length, nBad = v.fills.filter(f => f.r.ok === false).length;
  const li = (ok, text) => `<li>${okMark(ok)} ${text}</li>`;
  const top = `<div class="h">VERIFY GLOB #${g.id} ${close}</div><div class="vtop">${verdict}</div><ul class="checks">` +
    li(v.missing ? null : !!c?.ok, `<b>Price.</b> Everyone in this glob got ${priceUsd(g.pn, g.pd)} per token.${c?.clearing ? " " + CASE_PLAIN[M.clearCase(c.clearing)] : ""}`) +
    (v.close ? li(v.close.status === "match" ? true : v.close.status === "mismatch" ? false : null, `<b>Closing time.</b> ${v.close.status === "match" ? (v.close.forced ? "It ran to the maximum length." : "The coin flip picked it.") : v.close.status === "mismatch" ? "It doesn't match the coin flip." : "Can't be rechecked here, because this browser wasn't watching when it closed."}`) : "") +
    li(nBad ? false : nOk ? true : null, `<b>Payouts.</b> ${nBad ? `${nBad} don't match.` : nOk ? `${nOk} of ${commas(g.n)} orders checked and correct.` : "None checked yet."}`) + `</ul>`;
  const parts = [];
  parts.push(`<div class="mini-h">INPUTS</div><div class="mgrid">
    <div class="mk"><span>CURVE BEFORE</span><b>${v.missing ? "unknown" : v.from === "launch" ? "Q0, T0 at creation" : "after glob #" + v.from}</b></div>
    <div class="mk"><span>OPEN → CLOSE SLOT</span><b>${commas(g.openSlot)} → ${commas(g.closeSlot)}</b></div>
    <div class="mk"><span>ORDERS</span><b>${commas(g.n)}</b></div>
    <div class="mk"><span>BAND</span><b>${v.params.bandBps ? Number(v.params.bandBps) / 100 + "%" : "off"}</b></div>
    <div class="mk"><span>GRADUATION QUOTE C</span><b>${commas(v.params.graduationQuote)}</b></div>
    <div class="mk"><span>EVENT</span><b>${g.sig ? `<a href="${txUrl(g.sig)}" target="_blank" rel="noopener">GlobSettled ↗</a>` : "–"}</b></div></div>`);
  if (c?.clearing) {
    parts.push(`<div class="mini-h">RECOMPUTED, STEP BY STEP</div><div class="case">${esc(CASE_TEXT[M.clearCase(c.clearing)])}</div><div class="formula">${formulaHtml(c.clearing, c.trace, v.params)}</div>`);
    parts.push(`<div class="mini-h">AGAINST THE CHAIN</div><table class="vt"><thead><tr><th>FIELD</th><th>RECOMPUTED</th><th>ON CHAIN</th><th></th></tr></thead><tbody>` +
      c.rows.map(r => `<tr class="${r.ok ? "" : "bad-row"}"><td>${esc(r.field)}</td><td>${fmtVal(r.ours)}</td><td>${fmtVal(r.chain)}</td><td>${okMark(r.ok)}</td></tr>`).join("") + `</tbody></table>`);
  }
  if (v.curveNow && v.isLast) parts.push(`<div class="dim">This is the latest glob: its curve after ${v.curveNow.ok ? "equals" : "<b class='bad'>differs from</b>"} the Launch account's live curve ${okMark(v.curveNow.ok)}</div>`);

  // The close.
  const cl = v.close;
  if (cl) {
    const cv = cl.status === "match" ? `<span class="ok">✓ the close slot is the one the rule picks${cl.forced ? " (forced: no flip closed it)" : ""}</span>`
      : cl.status === "mismatch" ? `<span class="bad">✗ ${esc(cl.note)}</span>` : `<span class="wait">… ${esc(cl.note)}. SlotHashes keeps only the last 512 slots (~3.4 min); this browser saves the hashes it sees while a glob is live, and only those can be rechecked later.</span>`;
    parts.push(`<div class="mini-h">THE CLOSE · ${v.rule.opening ? "opening glob rule" : "glob rule"}: ${v.rule.minSlots}–${v.rule.maxSlots} slots, threshold ${frac(v.rule.threshold, 6)} × 2^64</div><div class="vtop">${cv}</div>
      <div class="flips">${cl.rows.map(r => `<a class="flip ${r.state === "closes" ? "closes" : r.state === "open" ? "open" : r.state === "forced" ? "forced next" : r.state === "skipped" ? "skipped" : "wait"}" href="${blockUrl(r.slot)}" target="_blank" rel="noopener" title="slot ${r.slot}"><span class="s">…${String(r.slot).slice(-4)}</span><span class="x">${r.flip != null ? frac(r.flip, 3) : r.state === "skipped" ? "skip" : r.state === "forced" ? "max" : "?"}</span><span class="r">${r.state === "closes" ? "CLOSED" : r.state === "forced" ? "forced" : r.state === "unknown" ? "gone" : r.state}</span></a>`).join("")}</div>`);
  }

  // Fills.
  const o = v.orders;
  parts.push(`<div class="mini-h">FILLS · buyer_fill / seller_fill against each Claimed event</div>` +
    `<div class="dim">${o.complete ? (o.ok ? `all ${commas(g.n)} orders loaded · Σ buys = B and Σ sells = S ${okMark(true)}` : `<span class="bad">order totals differ from B/S ✗</span>`) : `${o.loaded} of ${commas(g.n)} orders loaded from the logs`}</div>` +
    `<label class="f">CHECK AN ORDER · OWNER (and optional nonce)</label><input type="text" id="vf-owner" placeholder="wallet address" value="${esc(v.ownerFilter || "")}" autocomplete="off">`);
  const rows = v.fills.filter(f => !v.ownerFilter || f.o.owner.startsWith(v.ownerFilter) || (f.o.owner + ":" + f.o.nonce).startsWith(v.ownerFilter));
  parts.push(`<table class="vt"><thead><tr><th>ORDER</th><th>AMOUNT</th><th>SHOULD GET</th><th>CLAIMED</th><th></th></tr></thead><tbody>` +
    (rows.slice(0, 60).map(({ o, r, mine }) => {
      const want = o.side === "buy" ? `${tokStr(r.expect.tokens)} tok${r.expect.quote ? ` + ${solStr(r.expect.quote)} SOL back` : ""}` : `${solStr(r.expect.quote)} SOL${r.expect.baseRefund ? ` + ${tokStr(r.expect.baseRefund)} tok back` : ""}`;
      const got = r.claimed ? `<a href="${txUrl(r.claimed.sig)}" target="_blank" rel="noopener">${o.side === "buy" ? tokStr(r.claimed.tokens) + " tok" + (r.claimed.quote ? " + " + solStr(r.claimed.quote) + " SOL" : "") : solStr(r.claimed.quote) + " SOL" + (r.claimed.baseRefund ? " + " + tokStr(r.claimed.baseRefund) + " tok" : "")}</a>` : '<span class="dim">not claimed yet</span>';
      return `<tr class="${mine ? "mine" : ""}"><td class="side-${o.side === "buy" ? "b" : "s"}" title="${esc(o.owner)} · nonce ${o.nonce}">${o.side.toUpperCase()} ${esc(o.owner.slice(0, 4))}…${esc(o.owner.slice(-4))}</td><td>${o.side === "buy" ? solStr(o.amount) + " SOL" : tokStr(o.amount) + " tok"}</td><td>${want}</td><td>${got}</td><td>${okMark(r.ok)}</td></tr>`;
    }).join("") || `<tr><td colspan="5" class="dim">${v.ownerFilter ? "no order from that owner in this glob" : "no orders loaded yet"}</td></tr>`) + `</tbody></table>`);
  return top + fold("verify-full", "Show the full check", parts.join(""));
}

/** A4: one bar per glob (price, buy vs sell SOL), headline SOL volume and unique owners. Bars link to verify. */
export function historyHtml(globs, stats, keyStr, verdicts, progress) {
  const hs = globs.slice(-90);
  const head = `<div class="hstats">
    <div><span>VOLUME</span><b>${amountText(Number(stats.solVolume) / 1e9)}</b><small>${solUnder(Number(stats.solVolume) / 1e9)}</small></div>
    <div><span>UNIQUE OWNERS</span><b>${commas(stats.owners)}</b></div></div>`;
  const prog = progress.busy || progress.error || !progress.done
    ? `<div class="dim hprog">${progress.error ? "history paused: " + esc(progress.error) : progress.busy ? `reading history from the logs… ${progress.read} transactions read` : "older history not loaded yet"}</div>` : "";
  if (!hs.length) return head + prog + `<div class="dim">no globs settled yet</div>`;
  const ps = hs.map(g => Number(g.pn) / Number(g.pd) / 1000), lo = Math.min(...ps), hi = Math.max(...ps);
  const base = lo === hi ? lo * 0.9 : lo - (hi - lo) * 0.08, span = hi - base || 1;
  const vols = hs.map(g => [Number(g.be) / 1e9, Number(g.pd ? (g.se * g.pn) / g.pd : 0n) / 1e9]);
  const vmax = Math.max(1e-9, ...vols.flat());
  const bars = hs.map((g, i) => {
    const ph = 6 + ((ps[i] - base) / span) * 94, [bv, sv] = vols[i], ok = verdicts.get(g.id);
    return `<a class="hb${g.grad ? " grad" : ""}${ok === false ? " bad" : ""}" href="#/launch/${keyStr}/glob/${g.id}" title="glob #${g.id} · ${priceUsd(g.pn, g.pd)} · ${g.n} orders · buys ${solStr(g.be)} SOL · sells ${(sv).toFixed(4)} SOL${ok === true ? " · matches the chain" : ok === false ? " · MISMATCH" : ""}">
      <span class="pp"><i style="height:${ph.toFixed(1)}%"></i></span>
      <span class="vv"><i class="vb" style="height:${(bv / vmax * 100).toFixed(1)}%"></i><i class="vs" style="height:${(sv / vmax * 100).toFixed(1)}%"></i></span>
      <span class="id">${g.id}</span></a>`;
  }).join("");
  const axis = `<div class="haxis"><span>${priceText(hi)}</span><span>${priceText(base)}</span><span class="vlab">vol ${amountText(vmax)}</span><span>0</span></div>`;
  return head + prog + `<div class="hist-wrap">${axis}<div class="hist">${bars}</div></div>
    <div class="hleg"><span><i class="lp"></i>price</span><span><i class="lb"></i>bought</span><span><i class="ls"></i>sold</span><span class="dim">click a bar to check that glob</span></div>`;
}
