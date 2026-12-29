// The coin's live price chart: the curve price (the same number as the PRICE tile) after every settled glob,
// against time, plus where the open glob would leave it if it closed now. Pure: data in, SVG string out.
// The price only moves when a glob closes, so the line is a step line; nothing between globs is made up.

import * as M from "./math.js";

const MS_PER_SLOT = 400;
const price = (q, t) => Number(q) / Number(t) / 1000; // lamports per token unit -> SOL per token
export const RANGES = { "15M": 15 * 60e3, "1H": 3600e3, "1D": 86400e3, "ALL": Infinity };

/**
 * slot -> estimated unix ms, from known [slot, ms] pairs (block times, and the wall clock for the live slot).
 * Linear between pairs, 0.4 s a slot outside them.
 */
export function slotClock(pairs) {
  const ps = pairs.map(([s, t]) => [Number(s), t]).sort((a, b) => a[0] - b[0]);
  return slot => {
    const s = Number(slot);
    if (!ps.length) return NaN;
    if (s <= ps[0][0]) return ps[0][1] - (ps[0][0] - s) * MS_PER_SLOT;
    if (s >= ps.at(-1)[0]) return ps.at(-1)[1] + (s - ps.at(-1)[0]) * MS_PER_SLOT;
    let lo = 0, hi = ps.length - 1;
    while (hi - lo > 1) { const m = (lo + hi) >> 1; if (ps[m][0] <= s) lo = m; else hi = m; }
    const [s0, t0] = ps[lo], [s1, t1] = ps[hi];
    return t0 + (t1 - t0) * (s - s0) / (s1 - s0);
  };
}

/**
 * The chart's data. globs = settled globs, oldest first; clock from slotClock; now = unix ms.
 * points: { t, p, id, paid } where p is the curve price from t on, and paid is that glob's clearing price.
 */
export function priceSeries(L, globs, clock, now) {
  const points = [];
  // The launch price is only joined to the line once the first glob is loaded; otherwise it would skip globs.
  if (!globs.length ? L.openGlobId <= 1n : globs[0].id <= 1n) points.push({ t: clock(L.createdSlot), p: price(L.q0, L.t0), id: null });
  for (const g of globs) points.push({ t: clock(g.closeSlot), p: price(g.cq, g.cb), id: g.id, paid: price(g.pn, g.pd) });
  for (let i = 1; i < points.length; i++) points[i].t = Math.max(points[i].t, points[i - 1].t);
  const live = L.status === 0;
  const last = points.at(-1);
  const end = live ? Math.max(now, last?.t ?? now) : last?.t ?? now;
  const current = live ? price(L.curveQuote, L.curveBase) : last?.p ?? price(L.curveQuote, L.curveBase);
  let next = null;
  if (live && L.openLive && (L.openBuyTotal > 0n || L.openSellTotal > 0n)) {
    try {
      const c = M.clear({ quote: L.curveQuote, base: L.curveBase }, { graduationQuote: L.graduationQuote, bandBps: L.bandBps }, L.openBuyTotal, L.openSellTotal);
      next = price(c.curveAfter.quote, c.curveAfter.base);
    } catch {}
  }
  return { points, end, current, next, live };
}

/** The part of the series inside a range, with the price it entered the range at. */
export function windowOf(s, range) {
  const first = s.points[0]?.t ?? s.end;
  const from = Math.min(Math.max(s.end - (RANGES[range] ?? Infinity), first), s.end - 30e3);
  let i = s.points.findIndex(p => p.t > from);
  if (i < 0) i = s.points.length;
  const entry = s.points[i - 1] ?? s.points[0];
  const pts = s.points.slice(i);
  const open = entry?.p ?? s.current;
  return { from, to: s.end, entry, pts, open, change: open > 0 ? s.current / open - 1 : 0 };
}

const clockText = (t, span) => new Date(t).toLocaleString(undefined, span > 1.5 * 86400e3 ? { month: "short", day: "numeric" }
  : { hour: "2-digit", minute: "2-digit", ...(span < 5 * 60e3 ? { second: "2-digit" } : {}) });

/** The SVG for a width x height box. Returns { svg, x, y, at } so the page can place the crosshair. */
export function chartSvg(s, range, W, H, fmtPrice) {
  const w = windowOf(s, range), span = w.to - w.from;
  const pad = { l: 6, r: 0, t: 12, b: 24 }, bottom = H - pad.b;
  const live = s.next != null ? 34 : 0; // room for the dashed "if it closed now" step
  const all = [w.open, s.current, ...w.pts.map(p => p.p), ...(s.next != null ? [s.next] : [])];
  let lo = Math.min(...minmax(all)), hi = Math.max(...minmax(all));
  const m = Math.max((hi - lo) * 0.08, hi * 0.01); lo -= m; hi += m;
  const ticks = [0.08, 0.36, 0.64, 0.92].map(k => lo + (hi - lo) * k);
  pad.r = Math.min(W / 3, 16 + 7 * Math.max(...[...ticks, s.current].map(p => fmtPrice(p).length))); // room for the longest label
  const right = W - pad.r;
  const x = t => pad.l + (t - w.from) / span * (right - live - pad.l);
  const y = p => bottom - (p - lo) / (hi - lo) * (bottom - pad.t);
  const f = v => v.toFixed(1);

  // One pixel column can hold many globs: keep each column's low, high and last price.
  let d = `M${f(w.entry ? Math.max(pad.l, x(w.entry.t)) : pad.l)},${f(y(w.open))}`;
  for (let i = 0; i < w.pts.length;) {
    const col = Math.round(x(w.pts[i].t)); let a = Infinity, b = -Infinity, j = i;
    for (; j < w.pts.length && Math.round(x(w.pts[j].t)) === col; j++) { a = Math.min(a, w.pts[j].p); b = Math.max(b, w.pts[j].p); }
    d += `H${col}` + (j - i > 1 ? `V${f(y(a))}V${f(y(b))}` : "") + `V${f(y(w.pts[j - 1].p))}`;
    i = j;
  }
  const nx = x(w.to), cy = y(s.current);
  d += `H${f(nx)}V${f(cy)}`;

  const grid = ticks.map(p =>
    `<line class="cg" x1="${pad.l}" x2="${right}" y1="${f(y(p))}" y2="${f(y(p))}"/>` +
    (Math.abs(y(p) - cy) > 16 ? `<text class="ct" x="${right + 8}" y="${f(y(p) + 4)}">${fmtPrice(p)}</text>` : "")).join("");
  const n = W < 480 ? 2 : 4;
  const times = Array.from({ length: n + 1 }, (_, i) => w.from + span * i / n).map((t, i) =>
    `<text class="ct" x="${f(x(t))}" y="${H - 6}" text-anchor="${i === 0 ? "start" : i === n && !live ? "end" : "middle"}">${clockText(t, span)}</text>`).join("");
  const next = s.next == null ? "" : `<path class="cn" d="M${f(nx)},${f(cy)}V${f(y(s.next))}H${f(right)}"/>`;
  const svg = `<svg width="${W}" height="${H}" role="img" aria-label="Price over time. Now ${fmtPrice(s.current)}.">${grid}${times}
    <path class="cl" d="${d}"/>${next}<circle class="cd${s.live ? " live" : ""}" cx="${f(nx)}" cy="${f(cy)}" r="4"/>
    <text class="ct now" x="${right + 8}" y="${f(cy + 4)}">${fmtPrice(s.current)}</text></svg>`;

  /** What the crosshair shows at pixel px: the price in force at that moment. */
  const at = px => {
    const t = Math.max(w.from, Math.min(w.to, w.from + (px - pad.l) / (right - live - pad.l) * span));
    let hit = w.entry;
    for (const p of w.pts) { if (p.t > t) break; hit = p; }
    return hit ? { t, x: x(t), y: y(hit.p), p: hit.p, id: hit.id, paid: hit.paid, top: pad.t, bottom } : null;
  };
  return { svg, change: w.change, at };
}

/** [min, max] without spreading a huge array into Math.min. */
function minmax(a) { let lo = Infinity, hi = -Infinity; for (const v of a) { if (v < lo) lo = v; if (v > hi) hi = v; } return [lo, hi]; }
