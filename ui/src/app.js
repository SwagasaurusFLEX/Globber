// Globber UI (devnet): Phantom wallet, live launches, orders, claims, create, graduate.
// The page is static; this file is bundled by esbuild into dist/app.js (npm run build).

import { Connection, Keypair, PublicKey, Transaction } from "@solana/web3.js";
import * as C from "./chain.js";

const DEFAULT_RPC = "https://api.devnet.solana.com";
const DEADLINE_SLOTS = 150n;
const CU = 400_000;
const MAX_SUPPLY = 1_000_000_000_000n;
const MIN_TARGET_SOL = 7; // program minimum (MIN_GRADUATION_TARGET); smaller pools swing too hard (SPEC 15.4)
// Supply slider stops: 1, 2, 5, 10, 20, 50 ... 1 trillion (37 stops, log scale).
const SUPPLY_STOPS = Array.from({ length: 37 }, (_, i) => [1n, 2n, 5n][i % 3] * 10n ** BigInt(Math.floor(i / 3)));

const $ = id => document.getElementById(id);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const short = k => { const s = k.toBase58 ? k.toBase58() : String(k); return s.slice(0, 4) + "…" + s.slice(-4); };
const explorer = (kind, v) => `https://explorer.solana.com/${kind}/${v}?cluster=devnet`;
const esc = s => String(s).replace(/[&<>"']/g, ch => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[ch]);
const fmt = (x, d = 2) => Number(x).toLocaleString(undefined, { minimumFractionDigits: d, maximumFractionDigits: d });
// Short counts: 1.25T, 3.4B, 12.5M, 4.2K, 12.34, and small amounts with 3 significant digits (0.00162).
const fmtCount = t => t >= 1e12 ? fmt(t / 1e12, 2) + "T" : t >= 1e9 ? fmt(t / 1e9, 2) + "B" : t >= 1e6 ? fmt(t / 1e6, 2) + "M"
  : t >= 1e3 ? fmt(t / 1e3, 1) + "K" : t >= 1 ? fmt(t, 2) : t > 0 ? String(+t.toPrecision(3)) : "0";
const fmtTok = units => fmtCount(C.tokens(units));
// SOL per token: plain decimals when readable (30.12, 0.004521), scientific when tiny (1.306e-9).
const fmtPrice = p => (!(p > 0) ? "–" : p >= 1 ? fmt(p, 2) : p >= 1e-4 ? String(+p.toPrecision(4)) : p.toExponential(3));
const commas = n => n.toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
/** The supply box: whole tokens, 1 to 1 trillion, commas allowed. Null if invalid. */
function supplyTokens() {
  const s = $("c-supply").value.trim().replace(/[,_\s]/g, "");
  if (!/^\d+$/.test(s)) return null;
  const n = BigInt(s);
  return n >= 1n && n <= MAX_SUPPLY ? n : null;
}
const setText = (id, v) => { $(id).textContent = v; };

/** Parse a decimal string into base units (BigInt) without float rounding. */
function parseUnits(s, decimals) {
  s = String(s).trim().replace(/,/g, "");
  if (!/^\d*\.?\d*$/.test(s) || s === "" || s === ".") return null;
  const [i, f = ""] = s.split(".");
  return BigInt(i || "0") * 10n ** BigInt(decimals) + BigInt((f + "0".repeat(decimals)).slice(0, decimals) || "0");
}
const fmtUnits = (v, decimals) => { const s = v.toString().padStart(decimals + 1, "0"); return (s.slice(0, -decimals) + "." + s.slice(-decimals)).replace(/\.?0+$/, ""); };

// ───────────── state ─────────────

const rpcUrl = localStorage.getItem("globber:rpc") || DEFAULT_RPC;
const conn = new Connection(rpcUrl, "confirmed");
let cfg = null, ready = false;
let wallet = null, me = null, solBal = 0n; // wallet = a Wallet Standard wallet
let launches = new Map(); // key -> { key, L, meta }
let filter = "live";
let view = localStorage.getItem("globber:view") === "cards" ? "cards" : "rows"; // launch list layout
let search = ""; // home search box, lowercased
let slotNow = 0n, loaded = false; // for the top stats bar and launch ages
let cur = null; // the open launch page
let gen = 0; // bumps on every navigation, so stale async work can stop

const localMeta = mint => { try { return JSON.parse(localStorage.getItem("globber:meta:" + mint) || "null"); } catch { return null; } };

// Coin image, description and links live on IPFS (Filebase); the coin's on-chain metadata URI points at the JSON.
// Only links on Globber's own gateway, with an exact CID shape, are used (they go into CSS url() and fetch()).
// That gateway serves only files in Globber's bucket, so a taken-down file stops showing. Must match the server's
// FILEBASE_GATEWAY.
const IPFS_GATEWAY = "surviving-silver-krill.myfilebase.com";
const META_LINK = new RegExp(`^https://${IPFS_GATEWAY.replaceAll(".", "\\.")}/ipfs/(Qm[1-9A-HJ-NP-Za-km-z]{44}|b[a-z2-7]{58})$`);
const okLink = v => (typeof v === "string" && /^https?:\/\/[^\s"'<>()\\]+$/.test(v) ? v : "");
const remote = new Map(); // uri -> meta | "loading" | null
let redrawSoon = false;
function remoteMeta(uri) {
  if (!META_LINK.test(uri || "")) return null;
  const v = remote.get(uri);
  if (v !== undefined) return v === "loading" ? null : v;
  remote.set(uri, "loading");
  fetch(uri).then(r => r.json()).then(j => {
    remote.set(uri, {
      img: META_LINK.test(j.image) ? j.image : null,
      desc: typeof j.description === "string" ? j.description.slice(0, 280) : "",
      x: okLink(j.twitter), tg: okLink(j.telegram), web: okLink(j.website),
    });
    if (redrawSoon) return;
    redrawSoon = true;
    setTimeout(() => { redrawSoon = false; renderGrid(); if (cur?.L) renderHead(); }, 50);
  }).catch(() => remote.set(uri, null));
  return null;
}
/** IPFS metadata first; the creator's own browser copy for launches made before uploads existed. */
const coinMeta = (mint, meta) => remoteMeta(meta?.uri) || localMeta(mint.toBase58());

// ───────────── toasts ─────────────

let tt;
function toast(msg, err = false, ms = 4000) {
  const el = $("toast");
  el.innerHTML = msg; el.classList.toggle("err", err); el.classList.add("on");
  clearTimeout(tt); tt = setTimeout(() => el.classList.remove("on"), ms);
}

// ───────────── wallet (Wallet Standard) ─────────────
// Wallets hand us raw transaction bytes and sign raw bytes, so this works with web3.js v3 and with any
// standard wallet (Phantom, Solflare, Backpack...). Same discovery protocol as @wallet-standard/app.

const CHAIN = "solana:devnet";
const wallets = new Set();
const hooked = new WeakSet(); // wallets whose "change" event we already listen to
let account = null; // the wallet's account object (passed back when signing)

const usable = w => w.features?.["standard:connect"] && w.features?.["solana:signTransaction"];
const walletApi = Object.freeze({
  register(...ws) {
    ws.forEach(w => wallets.add(w));
    // Reconnect silently to the wallet used last time, as soon as it shows up.
    const last = localStorage.getItem("globber:wallet");
    if (!me && ready) for (const w of ws) if (w.name === last && usable(w)) connectTo(w, true);
    return () => ws.forEach(w => wallets.delete(w));
  },
});
addEventListener("wallet-standard:register-wallet", e => { try { e.detail(walletApi); } catch (err) { console.warn(err); } });
dispatchEvent(new CustomEvent("wallet-standard:app-ready", { detail: walletApi }));

async function connectWallet() {
  if (me) {
    try { await wallet.features["standard:disconnect"]?.disconnect(); } catch {}
    localStorage.removeItem("globber:wallet");
    return setWallet(null, null);
  }
  const ws = [...wallets].filter(usable);
  if (!ws.length) return toast('no Solana wallet found · install <a href="https://phantom.app" target="_blank" rel="noopener">Phantom</a> and switch it to devnet', true, 8000);
  if (ws.length === 1) return connectTo(ws[0]);
  // Several wallets installed: let the user pick.
  toast("pick a wallet: " + ws.map((w, i) => `<a data-w="${i}">${esc(w.name)}</a>`).join(" · "), false, 15000);
  $("toast").querySelectorAll("[data-w]").forEach(a => a.onclick = () => connectTo(ws[+a.dataset.w]));
}

async function connectTo(w, silent = false) {
  try {
    const { accounts } = await w.features["standard:connect"].connect(silent ? { silent: true } : undefined);
    const acc = accounts?.[0] || w.accounts?.[0];
    if (!acc) { if (!silent) toast("the wallet didn't share an account", true); return; }
    localStorage.setItem("globber:wallet", w.name);
    setWallet(w, acc);
  } catch (e) { if (!silent) toast("wallet: " + esc(e.message || e), true); }
}

function setWallet(w, acc) {
  wallet = w; account = acc; me = acc ? new PublicKey(acc.address) : null;
  // Wallet objects are frozen (Phantom's is), so remember hooked wallets here instead of marking them.
  if (w && !hooked.has(w) && w.features["standard:events"]) {
    hooked.add(w);
    // Account switched or disconnected inside the wallet.
    w.features["standard:events"].on("change", ({ accounts }) => {
      if (!accounts || wallet !== w) return;
      setWallet(accounts.length ? w : null, accounts[0] || null);
    });
  }
  renderWalletButton();
  refreshBalance();
  if (cur) { cur.orders = []; refreshMine(); }
}

async function refreshBalance() {
  if (!me) { solBal = 0n; renderWalletButton(); return; }
  try { solBal = BigInt(await conn.getBalance(me)); } catch {}
  renderWalletButton();
  if (cur) renderTrade();
}

function renderWalletButton() {
  $("connect").innerHTML = me ? `${short(me)} <span class="wallet-bal">${fmt(C.sol(solBal), 2)} SOL</span>` : "CONNECT";
}

// ───────────── sending ─────────────

/** Build, simulate, have the wallet sign, add extra signers, send, confirm. Returns the signature. */
async function send(ixs, { signers = [], label = "transaction" } = {}) {
  if (!me) throw new Error("connect a wallet first");
  const tx = new Transaction();
  tx.add(C.computeLimit(CU), ...(await Promise.all(ixs)));
  tx.feePayer = me;
  const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash("confirmed");
  tx.recentBlockhash = blockhash;
  // Dry run first, so the program's error shows here instead of as a scary wallet warning.
  const sim = await C.simulate(conn, tx);
  if (sim.err) throw new Error(sim.err);
  toast(`approve the ${label} in your wallet…`, false, 60000);
  const [out] = await wallet.features["solana:signTransaction"].signTransaction({ account, chain: CHAIN, transaction: await C.unsignedBytes(tx) });
  let raw = out.signedTransaction;
  if (signers.length) {
    // The wallet signs first; then our own keys (e.g. a new mint) sign the exact bytes it returned.
    const signed = Transaction.from(raw);
    await signed.partialSign(...signers);
    raw = await signed.serialize();
  }
  const sig = await conn.sendRawTransaction(raw, { skipPreflight: true, maxRetries: 5 });
  toast(`${label} sent · confirming… <a href="${explorer("tx", sig)}" target="_blank" rel="noopener">view</a>`, false, 60000);
  const res = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
  if (res.value.err) {
    const t = await conn.getTransaction(sig, { maxSupportedTransactionVersion: 0 }).catch(() => null);
    throw new Error(C.explainError(res.value.err, t?.meta?.logMessages));
  }
  refreshBalance();
  return sig;
}

// One wallet action at a time (buttons get re-rendered while a transaction is in flight).
let busy = false;
async function act(btn, fn) {
  if (busy) return toast("finish the transaction in progress first");
  busy = true;
  if (btn) btn.disabled = true;
  try { await fn(); } catch (e) { console.error(e); toast("" + esc(e.message || e), true, 7000); } finally { busy = false; if (btn) btn.disabled = false; }
}

// ───────────── launches list ─────────────

async function loadLaunches() {
  const accs = await conn.getProgramAccounts(C.PROGRAM_ID, { filters: [{ dataSize: C.LAUNCH_LEN }] });
  const next = new Map();
  for (const { pubkey, account } of accs) {
    const L = C.parseLaunch(account.data);
    if (L) next.set(pubkey.toBase58(), { key: pubkey, L, meta: launches.get(pubkey.toBase58())?.meta });
  }
  const need = [...next.values()].filter(x => !x.meta);
  for (let i = 0; i < need.length; i += 100) {
    const infos = await conn.getMultipleAccountsInfo(need.slice(i, i + 100).map(x => x.L.mint));
    infos.forEach((a, j) => { need[i + j].meta = (a && C.parseMintMetadata(a.data)) || { name: "?", symbol: "?", uri: "" }; });
  }
  launches = next;
}

const raised = L => L.curveQuote - L.q0;
const target = L => L.graduationQuote - L.q0;
// A target under the 7 SOL minimum can only come from a launch made before the program enforced it (2026-12-12):
// its Raydium pool would be tiny, so the price can be doubled or crashed with pocket change.
const lowLiquidity = L => target(L) < BigInt(MIN_TARGET_SOL) * 1_000_000_000n;
const RISK_TAG = '<span class="tag r risk" title="Graduation target under 7 SOL (made before the program minimum): tiny pool, extreme price swings">HIGH RISK · LOW LIQUIDITY</span>';
const progress = L => (L.status ? 1 : Number(raised(L)) / Number(target(L)));
const spot = L => C.solPerToken(L.curveQuote, L.curveBase);

function blobHtml(x, cls = "blob") {
  const lm = coinMeta(x.L.mint, x.meta);
  return lm?.img ? `<div class="${cls} img" style="background-image:url(${lm.img})"></div>` : `<div class="${cls}">${esc(x.meta.symbol.slice(0, 4))}</div>`;
}

const FILTERS = { live: "LIVE", new: "NEW", soon: "ABOUT TO GRADUATE", grad: "GRADUATED" };
const age = slot => {
  if (!slotNow || slot > slotNow) return "";
  const m = Number(slotNow - slot) * 0.4 / 60; // ~400 ms slots
  return m < 60 ? Math.max(1, Math.round(m)) + "m" : m < 1440 ? Math.round(m / 60) + "h" : Math.round(m / 1440) + "d";
};
const matches = x => !search || [x.meta.name, x.meta.symbol, x.L.mint.toBase58(), x.L.creator.toBase58(), x.key.toBase58()]
  .some(v => String(v).toLowerCase().includes(search));

function renderGrid() {
  let xs = [...launches.values()].sort((a, b) => Number(b.L.createdSlot - a.L.createdSlot));
  if (filter === "live") xs = xs.filter(x => x.L.status === 0);
  if (filter === "soon") xs = xs.filter(x => x.L.status === 0 && progress(x.L) >= 0.7).sort((a, b) => progress(b.L) - progress(a.L));
  if (filter === "grad") xs = xs.filter(x => x.L.status !== 0);
  xs = xs.filter(matches);
  const list = $("grid");
  list.classList.toggle("cards", view === "cards");
  list.innerHTML = xs.map(x => {
    const L = x.L, pct = Math.min(100, progress(L) * 100);
    const label = L.status === 2 ? "GRADUATED · RAYDIUM" : L.status === 1 ? "<b>GRADUATING</b>"
      : L.openLive ? (L.openGlobId === 0n ? "OPENING GLOB · <b>OPEN</b>" : `GLOB #${L.openGlobId} · <b>OPEN</b>`)
      : `NEXT GLOB #${L.openGlobId + 1n} · WAITING`;
    const chips = [];
    if (L.status === 0 && L.openLive) chips.push('<span class="chip live">LIVE</span>');
    if (L.status === 2) chips.push('<span class="chip acc">LP BURNED</span>');
    else if (L.status === 1 || pct >= 70) chips.push(`<span class="chip amb">${fmt(pct, 0)}% TO TARGET</span>`);
    else chips.push(`<span class="chip">${fmt(pct, 0)}% to target</span>`);
    if (L.bandBps) chips.push(`<span class="chip">band ${fmt(L.bandBps / 100, 0)}%</span>`);
    const a = age(L.createdSlot);
    if (a) chips.push(`<span class="chip" title="since launch">${a}</span>`);
    if (lowLiquidity(L)) chips.push(RISK_TAG);
    const globs = L.openGlobId + (L.openLive ? 1n : 0n);
    return `<a class="item${lowLiquidity(L) ? " risky" : ""}" href="#/launch/${x.key.toBase58()}">
      ${blobHtml(x)}
      <div class="body">
        <div class="lab">${label}</div>
        <div class="ttl">${esc(x.meta.name)}<span class="tick">$${esc(x.meta.symbol)}</span></div>
        <div class="desc">price <span class="num">${fmtPrice(spot(L))}</span> SOL · raised <span class="num">${fmt(C.sol(L.status ? target(L) : raised(L)))} / ${fmt(C.sol(target(L)))}</span> SOL · <span class="num">${globs}</span> globs</div>
        <div class="meter"><i style="width:${pct}%"></i></div>
      </div>
      <div class="chips">${chips.join("")}</div></a>`;
  }).join("");
  const empty = $("grid-empty");
  empty.classList.toggle("hidden", xs.length > 0);
  empty.innerHTML = !loaded ? "loading launches…" : search ? "no launches match that search"
    : launches.size ? "nothing here yet" : 'no launches yet · <a href="#/create">create the first one</a>';
}

/** Top bar: current slot, open globs, SOL sitting in live curves, launches in the last day. */
function renderStats() {
  const xs = [...launches.values()];
  setText("st-slot", slotNow ? commas(slotNow) : "–");
  if (!loaded) return;
  setText("st-open", String(xs.filter(x => x.L.status === 0 && x.L.openLive).length));
  setText("st-raised", fmt(C.sol(xs.filter(x => x.L.status === 0).reduce((t, x) => t + raised(x.L), 0n)), 2));
  setText("st-new", String(slotNow ? xs.filter(x => x.L.createdSlot + C.SLOTS_PER_DAY >= slotNow).length : 0));
}

/** Refresh the launch list and the slot: every 15 s on the home page, every 60 s elsewhere (the launch page polls its own launch). */
async function pollMarket() {
  for (;;) {
    const [slot] = await Promise.all([conn.getSlot().catch(() => 0), loadLaunches().then(() => { loaded = true; }).catch(console.error)]);
    if (slot) slotNow = BigInt(slot);
    renderStats();
    if (!$("v-home").classList.contains("hidden")) renderGrid();
    await sleep($("v-home").classList.contains("hidden") ? 60000 : 15000);
  }
}

// ───────────── launch page ─────────────

function histKey(k) { return "globber:hist:" + k; }
function loadHist(k) {
  try {
    const h = JSON.parse(localStorage.getItem(histKey(k)) || "null");
    if (h) return { lastSig: h.lastSig, globs: new Map(h.globs.map(g => [g.id, g])) };
  } catch {}
  return { lastSig: null, globs: new Map() };
}
function saveHist(k, h) {
  localStorage.setItem(histKey(k), JSON.stringify({ lastSig: h.lastSig, globs: [...h.globs.values()] }));
}

async function openLaunch(keyStr) {
  const my = gen;
  let key;
  try { key = new PublicKey(keyStr); } catch { return go("home"); }
  cur = { key, keyStr, L: null, meta: launches.get(keyStr)?.meta, slot: 0n, closedSlot: null, orders: [], globs: new Map(),
    hist: loadHist(keyStr), side: cur?.side || "buy", tokenBal: 0n, hashesAt: 0 };
  show("launch");
  await tickLaunch(my);
  if (my !== gen || !cur.L) return;
  await refreshMint();
  renderHead(); setSide(cur.side);
  refreshMine();
  backfillHistory(my);
  (async () => { while (my === gen) { await sleep(2000); if (my !== gen) break; await tickLaunch(my).catch(console.error); } })();
  (async () => { while (my === gen) { await sleep(8000); if (my !== gen) break; await refreshMine().catch(console.error); } })();
}

/** Poll the launch account (and SlotHashes when the open glob may have closed). */
async function tickLaunch(my) {
  const res = await conn.getAccountInfoAndContext(cur.key);
  if (my !== gen) return;
  if (!res.value) { $("lp-name").textContent = "NOT FOUND"; return; }
  const L = C.parseLaunch(res.value.data);
  if (!L) { $("lp-name").textContent = "NOT A v0.3 LAUNCH"; return; }
  const prev = cur.L;
  cur.L = L; cur.slot = BigInt(res.context.slot);
  // A glob that settled since the last poll: its result sits in `pending` until recorded.
  if (L.pendingLive) addGlob({ id: Number(L.pending.globId), num: L.pending.priceNum, den: L.pending.priceDen, n: L.pending.orderCount });
  // Has the open glob's time run out? (it stays "open" on chain until the next order or record touches it)
  cur.closedSlot = null;
  if (L.openLive && L.status === 0 && cur.slot >= L.openSlot + BigInt(L.openMinSlots) - 1n) {
    try {
      // A slot's hash exists from the next slot on, so the sysvar's own slot is the right "now".
      const sh = await conn.getAccountInfoAndContext(C.SLOT_HASHES);
      cur.closedSlot = await C.closedAt(L, cur.key, C.parseSlotHashes(sh.value.data), BigInt(sh.context.slot));
    } catch (e) { console.warn("slot hashes", e); }
  }
  if (my !== gen) return;
  if (prev && (prev.openGlobId !== L.openGlobId || prev.pendingLive !== L.pendingLive || prev.openOrderCount !== L.openOrderCount)) refreshMine();
  renderLaunch();
}

function addGlob(g) {
  if (cur.hist.globs.has(g.id)) return;
  cur.hist.globs.set(g.id, { id: g.id, num: g.num.toString(), den: g.den.toString(), n: g.n });
  saveHist(cur.keyStr, cur.hist);
}

/** Load past glob prices from GlobSettled events, newest first, gently (public RPC rate limits). */
async function backfillHistory(my) {
  try {
    const sigs = await conn.getSignaturesForAddress(cur.key, { limit: 200, ...(cur.hist.lastSig ? { until: cur.hist.lastSig } : {}) });
    if (my !== gen || !sigs.length) return;
    const newest = sigs[0].signature;
    let fetched = 0;
    for (const s of sigs) {
      if (s.err) continue;
      if (fetched++ >= 60) break;
      const tx = await conn.getTransaction(s.signature, { maxSupportedTransactionVersion: 0 }).catch(() => null);
      if (my !== gen) return;
      for (const e of C.parseEvents(tx?.meta?.logMessages))
        if (e.kind === "GlobSettled" && e.launch.equals(cur.key)) addGlob({ id: Number(e.globId), num: e.priceNum, den: e.priceDen, n: e.orderCount });
      renderLaunch();
      await sleep(300);
    }
    // Only mark as caught up if we read everything back to the previous mark.
    if (fetched <= 60) { cur.hist.lastSig = newest; saveHist(cur.keyStr, cur.hist); }
  } catch (e) { console.warn("history", e); }
}

/** My open orders on this launch, the Glob accounts they need, and my token balance. */
async function refreshMine() {
  if (!cur?.L) return;
  const my = gen;
  if (!me) { cur.orders = []; renderOrders(); return; }
  const owner = me;
  const [accs, tokAcc] = await Promise.all([
    conn.getProgramAccounts(C.PROGRAM_ID, { filters: [{ dataSize: C.ORDER_LEN }, { memcmp: { offset: 8, bytes: cur.key.toBase58() } }, { memcmp: { offset: 48, bytes: owner.toBase58() } }] }),
    C.ata(owner, cur.L.mint).then(a => conn.getAccountInfo(a)),
  ]);
  if (my !== gen || !me?.equals(owner)) return;
  cur.orders = accs.map(a => C.parseOrder(a.account.data)).filter(Boolean).sort((a, b) => Number(b.globId - a.globId));
  cur.tokenBal = C.tokenAmount(tokAcc?.data);
  const ids = [...new Set(cur.orders.map(o => o.globId))];
  const infos = ids.length ? await conn.getMultipleAccountsInfo(await Promise.all(ids.map(id => C.globPda(cur.key, id)))) : [];
  if (my !== gen) return;
  cur.globs = new Map();
  ids.forEach((id, i) => { const g = infos[i] && C.parseGlob(infos[i].data); if (g) { cur.globs.set(id, g); addGlob({ id: Number(id), num: g.result.priceNum, den: g.result.priceDen, n: g.result.orderCount }); } });
  renderOrders(); renderTrade();
}

function renderHead() {
  const L = cur.L, m = cur.meta, lm = coinMeta(L.mint, m);
  setText("lp-name", m.name); setText("lp-sym", m.symbol);
  const risky = lowLiquidity(L);
  $("lp-name").classList.toggle("red", risky);
  $("lp-risk").classList.toggle("hidden", !risky);
  const b = $("lp-blob");
  b.className = "blob" + (lm?.img ? " img" : ""); b.style.backgroundImage = lm?.img ? `url(${lm.img})` : ""; b.textContent = lm?.img ? "" : m.symbol.slice(0, 4);
  const cr = $("lp-creator"); cr.textContent = short(L.creator); cr.href = explorer("address", L.creator.toBase58());
  const mi = $("lp-mint"); mi.textContent = short(L.mint); mi.href = explorer("address", L.mint.toBase58());
  const links = [lm?.x && ["X", lm.x], lm?.tg && ["TG", lm.tg], lm?.web && ["WEB", lm.web]].filter(Boolean).filter(([, u]) => /^https?:\/\//.test(u));
  $("lp-desc").innerHTML = esc(lm?.desc || "") + links.map(([n, u]) => ` · <a href="${esc(u)}" target="_blank" rel="noopener">${n}</a>`).join("");
}

function renderLaunch() {
  const L = cur?.L;
  if (!L) return;
  const p = spot(L);
  setText("t-price", fmtPrice(p));
  setText("t-mcap", fmt(p * C.tokens(cur.supply ?? L.totalSupply), 1) + " SOL"); // live supply: burns lower it
  setText("t-raised", fmt(C.sol(L.status ? target(L) : raised(L))) + " SOL");
  setText("t-globs", String(L.openGlobId + (L.openLive ? 1n : 0n)));
  const sold = Number(L.t0 - L.curveBase) / Number(L.baseVaultAmount);
  setText("t-sold", fmt(Math.max(0, Math.min(1, sold)) * 100, 1) + "%");
  setText("grad-txt", L.status ? "GRADUATED" : `${fmt(C.sol(raised(L)))} / ${fmt(C.sol(target(L)))} SOL · ${fmt(progress(L) * 100, 1)}%`);
  $("grad-bar").style.width = Math.min(100, progress(L) * 100) + "%";
  const phase = $("lp-phase");
  phase.textContent = ["CURVE · LIVE", "GRADUATING", "GRADUATED · RAYDIUM"][L.status];
  phase.className = "tag" + (L.status === 0 ? " live" : L.status === 1 ? " y" : "");

  // actions under the graduation bar
  const acts = [];
  if (L.status === 1) acts.push(`<span class="fg">The target is reached. Anyone can move the liquidity into Raydium now.</span><button class="sm" id="do-grad">GRADUATE</button>`);
  if (L.status === 2) acts.push(`<span class="dim">Raydium pool <a class="mono-addr" href="${explorer("address", L.ammPool.toBase58())}" target="_blank" rel="noopener">${short(L.ammPool)}</a> · ${fmt(C.sol(L.poolQuoteIn))} SOL + ${fmtTok(L.poolBaseIn)} tokens · LP burned</span>`);
  // Creator allocation: public. Burned = supply that left the mint other than graduation's own burn.
  const burned = cur.supply != null ? L.totalSupply - cur.supply - L.burnedAtGraduation : 0n;
  const locked = L.creatorAlloc - L.creatorClaimed;
  if (L.creatorAlloc > 0n || burned > 0n) {
    const days = n => fmt(Number(n) / Number(C.SLOTS_PER_DAY), 1);
    const when = L.status === 2
      ? `lock ends at slot ${L.graduatedSlot + L.vestCliffSlots}, then vests over ${days(L.vestDurationSlots)} days`
      : `${days(L.vestCliffSlots)}-day lock from graduation, then vests over ${days(L.vestDurationSlots)} days`;
    acts.push(`<span class="dim">Creator allocation: ${fmtTok(locked)} locked` + (L.creatorClaimed ? ` · ${fmtTok(L.creatorClaimed)} claimed` : "")
      + (burned > 0n ? ` · <span class="fg">${fmtTok(burned)} burned</span>` : "") + (locked > 0n ? ` · ${when}` : "") + `</span>`);
    if (me && L.creator.equals(me) && locked > 0n) {
      acts.push(`<span class="burn-row"><input type="range" id="burn-pct" min="0" max="100" step="1" value="0" title="% of what's locked"><input type="text" id="burn-amt" placeholder="tokens to burn" inputmode="decimal"><a class="tag" id="burn-max">MAX</a>`
        + `<button class="sm" id="do-burn">BURN</button>` + (L.status === 2 ? `<button class="sm" id="do-vest">CLAIM VESTED</button>` : "") + `</span>`);
    }
  }
  // This runs every 2 s: only rebuild the panel when it changed, so typing in the burn box isn't wiped.
  const html = acts.join("<br>");
  if ($("lp-actions").dataset.html !== html) {
    $("lp-actions").dataset.html = html;
    $("lp-actions").innerHTML = html;
    $("do-grad")?.addEventListener("click", e => act(e.target, doGraduate));
    $("do-vest")?.addEventListener("click", e => act(e.target, doClaimVested));
    $("do-burn")?.addEventListener("click", e => act(e.target, doBurn));
    const left = () => cur.L.creatorAlloc - cur.L.creatorClaimed;
    $("burn-max")?.addEventListener("click", () => { $("burn-amt").value = fmtUnits(left(), 6); $("burn-pct").value = 100; });
    $("burn-pct")?.addEventListener("input", e => { const p = BigInt(e.target.value); $("burn-amt").value = p ? fmtUnits(p === 100n ? left() : left() * p / 100n, 6) : ""; });
  }

  // open glob status
  const og = $("og-title"), msg = $("og-msg"), age = $("og-age");
  const opening = L.openGlobId === 0n;
  if (L.status !== 0) {
    og.textContent = "CURVE CLOSED"; setText("og-n", "0"); setText("og-buy", "0"); setText("og-sell", "0");
    msg.textContent = "trading continues on Raydium"; age.textContent = "–";
  } else if (L.openLive) {
    const a = cur.slot - L.openSlot;
    og.textContent = `GLOB #${L.openGlobId} ` + (cur.closedSlot != null ? "CLOSED" : "OPEN");
    setText("og-n", String(L.openOrderCount)); setText("og-buy", fmt(C.sol(L.openBuyTotal))); setText("og-sell", fmtTok(L.openSellTotal));
    age.textContent = (a > 0n ? a : 0n) + " SLOTS";
    msg.textContent = cur.closedSlot != null
      ? `closed at slot ${cur.closedSlot} · settles at the next touch (an order, a claim or the keeper) · new orders go to glob #${L.openGlobId + 1n}`
      : opening ? `opening glob · at least ${L.openMinSlots} slots, then closes at a random slot (max ${L.openMaxSlots})`
      : "closes at a random slot · nobody knows when, not even the validator";
  } else {
    og.textContent = "NO GLOB OPEN"; setText("og-n", "0"); setText("og-buy", "0"); setText("og-sell", "0"); age.textContent = "–";
    msg.textContent = `waiting for the next order · it opens glob #${L.openGlobId + 1n}`;
  }

  // glob strip and chart
  const hs = [...cur.hist.globs.values()].sort((a, b) => a.id - b.id);
  const mine = new Set([...cur.orders.map(o => Number(o.globId)), ...doneList().map(d => d.globId)]);
  const strip = hs.slice(-24), mx = Math.max(4, ...strip.map(h => h.n), L.openOrderCount);
  $("globs").innerHTML = strip.map(h => `<div class="g ${mine.has(h.id) ? "mine" : ""}" title="glob #${h.id} · ${h.n} orders · ${fmtPrice(C.solPerToken(BigInt(h.num), BigInt(h.den)))} SOL"><i style="height:${h.n / mx * 70}px"></i><span>${h.id}</span></div>`).join("")
    + (L.openLive && L.status === 0 ? `<div class="g ${cur.closedSlot != null ? "closed" : "open"} ${mine.has(Number(L.openGlobId)) ? "mine" : ""}"><i style="height:${Math.max(2, L.openOrderCount / mx * 70)}px"></i><span>${L.openGlobId}</span></div>` : "");
  chart(hs, mine);
  renderTrade();
}

function chart(hs, mine) {
  const c = $("chart"), dpr = devicePixelRatio || 1;
  c.width = c.clientWidth * dpr; c.height = c.clientHeight * dpr;
  const x = c.getContext("2d"); x.scale(dpr, dpr);
  const W = c.clientWidth, H = c.clientHeight;
  const pts = hs.slice(-80).map(h => ({ id: h.id, price: C.solPerToken(BigInt(h.num), BigInt(h.den)) }));
  if (pts.length < 2) { x.fillStyle = "#a7bdb0"; x.font = "12px JetBrains Mono"; x.fillText(pts.length ? "one glob so far" : "no globs yet", 10, 20); return; }
  const ps = pts.map(h => h.price), lo = Math.min(...ps) * 0.98, hi = Math.max(...ps) * 1.02;
  const X = i => (i / (pts.length - 1)) * (W - 10) + 5, Y = v => H - 10 - ((v - lo) / (hi - lo || 1)) * (H - 20);
  x.strokeStyle = "#1a2e23"; for (let g = 0; g < 5; g++) { x.beginPath(); x.moveTo(0, (g * H) / 4); x.lineTo(W, (g * H) / 4); x.stroke(); }
  const grad = x.createLinearGradient(0, 0, 0, H); grad.addColorStop(0, "rgba(57,255,136,0.22)"); grad.addColorStop(1, "rgba(57,255,136,0)");
  const path = () => pts.forEach((h, i) => { if (i) x.lineTo(X(i), Y(pts[i - 1].price)); else x.moveTo(X(i), Y(h.price)); x.lineTo(X(i), Y(h.price)); });
  x.beginPath(); path(); x.lineTo(W - 5, H); x.lineTo(5, H); x.fillStyle = grad; x.fill();
  x.beginPath(); path(); x.strokeStyle = "#39ff88"; x.lineWidth = 2; x.stroke();
  x.fillStyle = "#a7bdb0"; x.font = "10px JetBrains Mono"; x.fillText(hi.toExponential(2), 6, 12); x.fillText(lo.toExponential(2), 6, H - 2);
  pts.forEach((h, i) => { if (mine.has(h.id)) { x.fillStyle = "#ffc247"; x.beginPath(); x.arc(X(i), Y(h.price), 4, 0, 7); x.fill(); } });
}

// ───────────── my orders and claims ─────────────

const doneKey = () => `globber:done:${me?.toBase58()}:${cur?.keyStr}`;
const doneList = () => { if (!me || !cur) return []; try { return JSON.parse(localStorage.getItem(doneKey()) || "[]"); } catch { return []; } };

/** Where an order stands: in an open glob, closed but unrecorded, or ready to claim (with its fill). */
function orderState(o) {
  const L = cur.L, g = cur.globs.get(o.globId);
  if (g) {
    const r = g.result, c = { ...r, buyTotal: r.buyTotal, sellTotal: r.sellTotal };
    const fill = o.side === "buy" ? C.buyerFill(c, o.amount, o.feePaid) : C.sellerFill(c, o.amount, L.feeBps);
    return { st: "ready", price: C.solPerToken(r.priceNum, r.priceDen), fill };
  }
  if (L.pendingLive && L.pending.globId === o.globId) return { st: "closed", price: C.solPerToken(L.pending.priceNum, L.pending.priceDen) };
  if (L.openLive && L.openGlobId === o.globId) return { st: cur.closedSlot != null ? "closed" : "open" };
  return { st: "closed" };
}

function renderOrders() {
  const tb = $("orders");
  if (!me) { tb.innerHTML = `<tr><td colspan="6" class="dim">connect a wallet to trade</td></tr>`; $("claim-all").classList.add("hidden"); return; }
  const sym = "$" + esc(cur.meta?.symbol || "");
  const rows = cur.orders.map(o => {
    const s = orderState(o);
    const amt = o.side === "buy" ? fmt(C.sol(o.amount), 3) + " SOL" : fmtTok(o.amount) + " " + sym;
    const got = s.fill ? (o.side === "buy" ? fmtTok(s.fill.tokens) + " " + sym + (s.fill.quoteRefund > 0n ? ` + ${fmt(C.sol(s.fill.quoteRefund + s.fill.feeRefund), 4)} SOL back` : "")
      : fmt(C.sol(s.fill.quoteNet), 4) + " SOL" + (s.fill.baseRefund > 0n ? ` + ${fmtTok(s.fill.baseRefund)} back` : "")) : "—";
    const status = s.st === "open" ? '<span class="tag live">IN GLOB</span>'
      : `<button class="sm" data-claim="${o.nonce}">${s.st === "ready" ? "CLAIM" : "SETTLE + CLAIM"}</button>`;
    return `<tr><td>#${o.globId}</td><td class="side-${o.side === "buy" ? "b" : "s"}">${o.side.toUpperCase()}</td><td>${amt}</td><td>${s.price ? fmtPrice(s.price) : "—"}</td><td>${got}</td><td>${status}</td></tr>`;
  });
  const done = doneList().slice(0, 20).map(d => `<tr><td>#${d.globId}</td><td class="side-${d.side === "buy" ? "b" : "s"}">${d.side.toUpperCase()}</td><td>${d.side === "buy" ? fmt(C.sol(BigInt(d.amount)), 3) + " SOL" : fmtTok(BigInt(d.amount)) + " " + sym}</td><td>${d.price ? fmtPrice(d.price) : "—"}</td><td>${d.side === "buy" ? fmtTok(BigInt(d.tokens)) + " " + sym : fmt(C.sol(BigInt(d.quote)), 4) + " SOL"}</td><td><a class="tag" href="${explorer("tx", d.sig)}" target="_blank" rel="noopener">DELIVERED</a></td></tr>`);
  tb.innerHTML = rows.concat(done).join("") || `<tr><td colspan="6" class="dim">no orders yet</td></tr>`;
  tb.querySelectorAll("[data-claim]").forEach(b => b.onclick = () => act(b, () => claim(cur.orders.filter(o => String(o.nonce) === b.dataset.claim))));
  const claimable = cur.orders.filter(o => orderState(o).st !== "open");
  const ca = $("claim-all");
  ca.classList.toggle("hidden", claimable.length < 2);
  ca.onclick = () => act(null, () => claim(claimable));
}

/**
 * Claim orders (up to 4 per transaction). Globs that closed but aren't recorded yet get recorded in the
 * same transaction (the claimer fronts the Glob rent and gets it back at that glob's last claim).
 */
async function claim(orders) {
  const L = cur.L, launch = cur.key;
  for (let i = 0; i < orders.length; i += 4) {
    const batch = orders.slice(i, i + 4), ixs = [], recorded = new Set();
    for (const o of batch) {
      let recorder = cur.globs.get(o.globId)?.recorder;
      if (!recorder) {
        if (!recorded.has(o.globId)) {
          // An earlier closed glob may be blocking the pending slot; record it first.
          if (L.pendingLive && L.pending.globId !== o.globId && !recorded.has(L.pending.globId)) {
            ixs.push(C.ixRecord({ payer: me, launch, globId: L.pending.globId })); recorded.add(L.pending.globId);
          }
          ixs.push(C.ixRecord({ payer: me, launch, globId: o.globId })); recorded.add(o.globId);
        }
        recorder = me;
      }
      ixs.push(C.ixClaim({ payer: me, launch, mint: L.mint, globId: o.globId, owner: o.owner, nonce: o.nonce, recorder }));
    }
    const sig = await send(ixs, { label: batch.length > 1 ? `claim of ${batch.length} orders` : "claim" });
    await recordDone(sig, batch);
  }
  toast(`◆ delivered to your wallet`);
  await refreshMine();
}

async function recordDone(sig, batch) {
  const tx = await conn.getTransaction(sig, { maxSupportedTransactionVersion: 0 }).catch(() => null);
  const evs = C.parseEvents(tx?.meta?.logMessages).filter(e => e.kind === "Claimed");
  const list = doneList();
  for (const o of batch) {
    const e = evs.find(e => e.nonce === o.nonce);
    const g = cur.globs.get(o.globId)?.result || (cur.L.pending.globId === o.globId ? cur.L.pending : null);
    list.unshift({ globId: Number(o.globId), side: o.side, amount: o.amount.toString(), tokens: (e?.tokens ?? 0n).toString(), quote: (e?.quote ?? 0n).toString(),
      price: g ? C.solPerToken(g.priceNum, g.priceDen) : null, sig });
    if (g) addGlob({ id: Number(o.globId), num: g.priceNum, den: g.priceDen, n: g.orderCount });
  }
  localStorage.setItem(doneKey(), JSON.stringify(list.slice(0, 100)));
}

async function doGraduate() {
  const sig = await send([C.ixGraduate({ payer: me, launch: cur.key, mint: cur.L.mint })], { label: "graduation" });
  toast(`◆ graduated to Raydium · <a href="${explorer("tx", sig)}" target="_blank" rel="noopener">view</a>`, false, 8000);
}

/** Mint metadata (name, symbol) and live supply, which drops when tokens are burned. */
async function refreshMint() {
  const a = await conn.getAccountInfo(cur.L.mint);
  if (!cur.meta) cur.meta = (a && C.parseMintMetadata(a.data)) || { name: "?", symbol: "?", uri: "" };
  cur.supply = a ? C.mintSupply(a.data) : null;
}

async function doBurn() {
  const L = cur.L, locked = L.creatorAlloc - L.creatorClaimed;
  const amount = parseUnits($("burn-amt").value.replace(/,/g, ""), 6);
  if (amount == null || amount <= 0n) throw new Error("enter how many tokens to burn");
  if (amount > locked) throw new Error(`you can burn at most ${fmtTok(locked)}`);
  if (!confirm(`Burn ${fmtTok(amount)} tokens of your allocation? This is permanent.`)) return;
  await send([C.ixBurnAllocation({ creator: me, launch: cur.key, mint: L.mint, amount })], { label: "burn" });
  $("burn-amt").value = "";
  await refreshMint();
  toast(`◆ ${fmtTok(amount)} tokens burned`);
}

async function doClaimVested() {
  await send([C.ixClaimVested({ creator: me, launch: cur.key, mint: cur.L.mint })], { label: "vesting claim" });
  toast("◆ vested tokens claimed"); refreshMine();
}

// ───────────── trade box ─────────────

function setSide(s) {
  cur.side = s;
  $("tab-b").className = s === "buy" ? "on" : "";
  $("tab-s").className = s === "sell" ? "on s" : "";
  setText("amt-label", s === "buy" ? "YOU PAY (SOL)" : "YOU SELL ($" + (cur.meta?.symbol || "") + ")");
  setText("q-out-k", s === "buy" ? "EST. YOU GET" : "EST. YOU RECEIVE");
  setText("q-limit-k", s === "buy" ? "MAX PRICE (YOUR LIMIT)" : "MIN PRICE (YOUR LIMIT)");
  $("amt").value = s === "buy" ? "0.5" : "";
  const q = s === "buy" ? ["0.1", "0.5", "1", "5"] : ["25%", "50%", "75%", "100%"];
  $("quick").innerHTML = q.map(v => `<a>${v}${s === "buy" ? " SOL" : ""}</a>`).join("");
  $("quick").querySelectorAll("a").forEach((el, i) => el.onclick = () => {
    $("amt").value = s === "buy" ? q[i] : fmtUnits((cur.tokenBal * BigInt(i + 1)) / 4n, C.DECIMALS) || "0";
    renderTrade();
  });
  const b = $("place"); b.textContent = s === "buy" ? "PLACE BUY ORDER" : "PLACE SELL ORDER"; b.className = "big" + (s === "sell" ? " sell" : "");
  renderTrade();
}

/** The glob an order would join right now, as the program will see it: curve and that glob's totals. */
function globState() {
  const L = cur.L;
  let curve = { quote: L.curveQuote, base: L.curveBase }, ob = 0n, os = 0n;
  const params = { graduationQuote: L.graduationQuote, bandBps: L.bandBps };
  if (L.openLive) {
    if (cur.closedSlot != null) {
      // The open glob is over: it settles first (moving the curve), and this order opens the next one.
      try { curve = C.clear(curve, params, L.openBuyTotal, L.openSellTotal).curveAfter; } catch {}
    } else { ob = L.openBuyTotal; os = L.openSellTotal; }
  }
  return { curve, params, ob, os };
}

/** Quote the order in the box. Returns { amount, clearing, ... } or { error }. */
function quote() {
  const L = cur.L, sell = cur.side === "sell";
  if (L.status !== 0) return { error: "the curve is closed · trade on Raydium" };
  const amount = parseUnits($("amt").value, sell ? C.DECIMALS : 9);
  if (amount == null || amount === 0n) return { error: "" };
  const slip = Math.round(parseFloat($("slip").value) * 100);
  if (!(slip >= 0 && slip < 10_000)) return { error: "slippage must be 0–99%" };
  const { curve, params, ob, os } = globState();
  let c;
  try { c = sell ? C.clear(curve, params, ob, os + amount) : C.clear(curve, params, ob + amount, os); } catch (e) { return { error: e.message }; }
  const fee = sell ? 0n : C.buyFee(amount, L.feeBps);
  const out = sell ? C.sellerFill(c, amount, L.feeBps) : C.buyerFill(c, amount, fee);
  let error = "";
  if (!sell && amount < L.minOrderQuote) error = `minimum order is ${fmtUnits(L.minOrderQuote, 9)} SOL`;
  if (sell && (amount * curve.quote) / curve.base < L.minOrderQuote) error = `minimum order is worth ${fmtUnits(L.minOrderQuote, 9)} SOL`;
  if (me && !sell && amount + fee + 5_000_000n > solBal) error = "not enough SOL (amount + fee + ~0.005 rent)";
  if (me && sell && amount > cur.tokenBal) error = "you don't have that many tokens";
  return { amount, fee, sell, c, out, slip, error };
}

function renderTrade() {
  if (!cur?.L) return;
  const sym = "$" + (cur.meta?.symbol || "");
  $("bal").textContent = me ? (cur.side === "buy" ? `wallet: ${fmt(C.sol(solBal), 3)} SOL` : `wallet: ${fmtTok(cur.tokenBal)} ${sym}`) : "";
  const q = quote();
  setText("q-fee", (cur.L.feeBps / 100).toFixed(2) + "%" + (q.fee ? ` · ${fmtUnits(q.fee, 9)} SOL` : ""));
  if (!q.c) {
    ["q-price", "q-out", "q-limit"].forEach(id => setText(id, "–"));
  } else {
    const p = C.solPerToken(q.c.priceNum, q.c.priceDen);
    setText("q-price", fmtPrice(p) + " SOL");
    setText("q-out", q.sell ? fmt(C.sol(q.out.quoteNet), 4) + " SOL" : fmtTok(q.out.tokens) + " " + sym);
    const lim = C.limitFor(q.c.priceNum, q.c.priceDen, q.sell, q.slip);
    setText("q-limit", fmtPrice(C.solPerToken(lim.quote, lim.base)) + " SOL");
    if (q.c.cap === 3 && !q.error) q.error = "this order reaches graduation · all buys past graduation are refunded";
  }
  setText("q-err", q.error || "");
  $("place").disabled = cur.L.status !== 0;
}

async function placeOrder() {
  if (!me) return connectWallet();
  const q = quote();
  if (!q.c || (q.error && q.c.cap !== 3)) return toast("" + (q.error || "enter an amount"), true);
  const L = cur.L;
  const nonce = new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true);
  // Record whichever glob would be waiting when this lands (SPEC 14.4); the program ignores it otherwise.
  const record = L.pendingLive ? L.pending.globId : L.openLive ? L.openGlobId : L.openGlobId + 1n;
  const ix = await C.ixPlace({ user: me, launch: cur.key, mint: L.mint, nonce, sell: q.sell, amount: q.amount,
    limit: C.limitFor(q.c.priceNum, q.c.priceDen, q.sell, q.slip), deadline: cur.slot + DEADLINE_SLOTS, record });
  const sig = await send([ix], { label: q.sell ? "sell order" : "buy order" });
  const tx = await conn.getTransaction(sig, { maxSupportedTransactionVersion: 0 }).catch(() => null);
  const ev = C.parseEvents(tx?.meta?.logMessages).find(e => e.kind === "OrderPlaced");
  toast(`◆ order joined glob #${ev ? ev.globId : "?"} · same price as everyone in it · <a href="${explorer("tx", sig)}" target="_blank" rel="noopener">view</a>`, false, 6000);
  await Promise.all([tickLaunch(gen), refreshMine()]);
}

// ───────────── create ─────────────

const TYPES = ["image/jpeg", "image/png", "image/gif", "image/webp"];
const IMG_PX = 512; // the coin image must be at most 512×512 pixels; it's uploaded exactly as given, never resized
const IMG_BYTES = 100 * 1024; // and at most 100 KB (the upload server's limit)
const picked = { img: null };
const readUrl = f => new Promise((res, rej) => { const fr = new FileReader(); fr.onload = () => res(fr.result); fr.onerror = rej; fr.readAsDataURL(f); });

/** Upload the image and the metadata JSON to IPFS through the site's server. Returns the metadata URI. */
async function uploadMeta(f) {
  let r;
  try {
    r = await fetch("/api/upload", { method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ image: f.img.slice(f.img.indexOf(",") + 1), name: f.name, symbol: f.symbol, description: f.desc, twitter: f.x, telegram: f.tg, website: f.web }) });
  } catch { throw new Error("couldn't reach the image upload, check your connection"); }
  const j = await r.json().catch(() => ({}));
  if (!r.ok || !META_LINK.test(j.uri || "")) throw new Error(j.error || `image upload failed (${r.status})`);
  return j.uri;
}

function wireImageDrop() {
  const drop = $("drop-img"), inp = $("f-img"), err = $("err-img"), pv = $("pv-img");
  const clear = () => { picked.img = null; pv.style.backgroundImage = ""; pv.textContent = "+"; };
  const take = async f => {
    err.textContent = "";
    if (!f) return;
    clear();
    if (!TYPES.includes(f.type)) return (err.textContent = "only JPG, PNG, GIF or WEBP");
    if (f.size > IMG_BYTES) return (err.textContent = `too big: ${Math.ceil(f.size / 1024)} KB · max 100 KB`);
    const url = await readUrl(f), im = new Image();
    try { await new Promise((res, rej) => { im.onload = res; im.onerror = rej; im.src = url; }); }
    catch { return (err.textContent = "that file isn't a readable image"); }
    if (im.naturalWidth > IMG_PX || im.naturalHeight > IMG_PX)
      return (err.textContent = `image is ${im.naturalWidth}×${im.naturalHeight} · max ${IMG_PX}×${IMG_PX}`);
    picked.img = url;
    pv.style.backgroundImage = `url(${url})`; pv.textContent = "";
  };
  drop.onclick = () => inp.click();
  inp.onchange = () => { take(inp.files[0]); inp.value = ""; };
  drop.ondragover = e => { e.preventDefault(); drop.classList.add("over"); };
  drop.ondragleave = () => drop.classList.remove("over");
  drop.ondrop = e => { e.preventDefault(); drop.classList.remove("over"); take(e.dataTransfer.files[0]); };
}

function renderCreateHints() {
  if (!cfg) return;
  // Graduation target: bigger raise = deeper Raydium pool = calmer price after graduation. The hint shows what a
  // 1 SOL buy does to the pool's price, and what doubling it costs (constant product: price ∝ (L + x)², so
  // a buy of x moves it by (1 + x/L)² − 1 and doubling takes L·(√2 − 1)). L = raise minus ~0.18 SOL pool costs.
  const g = parseFloat($("c-target").value);
  const okG = g >= MIN_TARGET_SOL;
  setText("c-target-val", okG ? String(+g.toFixed(2)) : "?");
  setText("c-target-vibe", !okG ? "" : g < 10 ? "WILD" : g < 30 ? "LIVELY" : g < 85 ? "STEADY" : "DEEP");
  $("c-target-vibe").className = okG && g < 10 ? "red" : "";
  const L = g - 0.18;
  setText("c-target-hint", okG
    ? `buyers raise ${fmt(g * 1.05, 2)} SOL · the pool gets the full ${+g.toFixed(2)} · 5% to Globber · after graduation, a 1 SOL buy moves the price ~${fmt(((1 + 1 / L) ** 2 - 1) * 100, 0)}% · doubling it takes ~${fmt(L * (Math.SQRT2 - 1), 1)} SOL · less SOL = sharper spikes both ways`
    : `minimum ${MIN_TARGET_SOL} SOL: below that, a few tenths of a SOL can double or crash the price after graduation`);
  $("c-target-hint").classList.toggle("red", !okG);

  // Curve multiple: slider + box over the config's range. Explained as the % rise from the first buy to graduation,
  // and how much of the coin the first 10% of the raise buys: 0.1·√M / (1 + 0.1·(√M − 1)) (from Q0 = G / (√M − 1)).
  const lo = cfg.minMultipleBps / 1e4, hi = cfg.maxMultipleBps / 1e4;
  $("c-mult-slider").min = lo; $("c-mult-slider").max = hi;
  const mv = parseFloat($("c-mult").value);
  const okM = mv >= lo && mv <= hi;
  setText("c-mult-val", okM ? String(+mv.toFixed(2)) : "?");
  const share = okM ? 0.1 * Math.sqrt(mv) / (1 + 0.1 * (Math.sqrt(mv) - 1)) : 0;
  setText("c-mult-hint", okM
    ? `the price rises ${fmt((mv - 1) * 100, 0)}% from the first buy to graduation · the first 10% of the raise buys ${fmt(share * 100, 0)}% of the coin`
    : `pick ${lo}× to ${hi}×`);
  $("c-mult-hint").classList.toggle("red", !okM);
  setText("c-band-hint", `the most the price can rise or fall in one glob · 0 = no cap · or ${cfg.minBandBps / 100}%–${cfg.maxBandBps / 100}% · extra demand is refunded`);
  setText("c-alloc-hint", `0 to ${cfg.maxCreatorAllocBps / 100}% · locked, publicly visible`);
  setText("c-buy-hint", `0 = none · at least ${fmtUnits(cfg.minOrderQuote, 9)} SOL · your buy goes into the opening glob in the same transaction, at the same price as everyone in that glob`);
  const alloc = parseFloat($("c-alloc").value) || 0;
  $("c-vest-row").classList.toggle("hidden", !(alloc > 0));
  // Vesting: linear, a little every slot, after the lock.
  const sup = supplyTokens();
  setText("c-supply-val", sup ? fmtCount(Number(sup)) : "?");
  $("c-supply-hint").classList.toggle("red", !sup);
  const tok = Number(sup || 0n) * alloc / 100, vd = +$("c-vest").value;
  setText("c-vest-val", String(vd));
  setText("c-vest-hint", `after the lock, unlocks a little every slot · about ${fmt(100 / vd, 2)}% a day` + (tok ? ` (${fmtTok(BigInt(Math.floor(tok / vd * 1e6)))} tokens) · claim any time` : ""));
  // Burn at launch: the checkbox is the 100% shortcut.
  const bp = +$("c-burn-pct").value;
  setText("c-burn-val", String(bp));
  setText("c-burn-hint", bp === 0 ? "0 = keep it all" : `burns ${fmtTok(BigInt(Math.floor(tok * bp / 100 * 1e6)))} tokens in the launch transaction · permanent` + (bp < 100 ? ` · the rest follows the lock and vesting` : ""));
}

async function createLaunch() {
  const e = $("err-create");
  e.textContent = "";
  if (!me) return connectWallet();
  const name = $("c-name").value.trim(), symbol = $("c-sym").value.trim().toUpperCase();
  const bytes = s => new TextEncoder().encode(s).length;
  if (!name || !symbol) return (e.textContent = "name and ticker required");
  if (bytes(name) > 32 || bytes(symbol) > 10) return (e.textContent = "name max 32 bytes, ticker max 10");
  if (!picked.img) return (e.textContent = "add an image or gif");
  const tgt = parseUnits($("c-target").value, 9);
  const mult = Math.round(parseFloat($("c-mult").value) * 1e4), band = Math.round(parseFloat($("c-band").value || "0") * 100);
  const alloc = Math.round(parseFloat($("c-alloc").value || "0") * 100);
  const cliff = parseFloat($("c-cliff").value || "0"), vest = +$("c-vest").value;
  if (tgt == null || tgt < BigInt(MIN_TARGET_SOL) * 1_000_000_000n) return (e.textContent = `graduation target must be at least ${MIN_TARGET_SOL} SOL`);
  if (!(mult >= cfg.minMultipleBps && mult <= cfg.maxMultipleBps)) return (e.textContent = `curve multiple must be ${cfg.minMultipleBps / 1e4}–${cfg.maxMultipleBps / 1e4}`);
  if (!(band === 0 || (band >= cfg.minBandBps && band <= cfg.maxBandBps))) return (e.textContent = `band must be 0 or ${cfg.minBandBps / 100}–${cfg.maxBandBps / 100}%`);
  if (!(alloc >= 0 && alloc <= cfg.maxCreatorAllocBps)) return (e.textContent = `creator allocation must be 0–${cfg.maxCreatorAllocBps / 100}%`);
  const sup = supplyTokens();
  if (!sup) return (e.textContent = "supply must be a whole number from 1 to 1,000,000,000,000");
  const supply = sup * 1_000_000n; // base units (6 decimals)
  const days = d => BigInt(Math.round(d * Number(C.SLOTS_PER_DAY)));
  if (alloc > 0 && !(cliff >= 3 && days(cliff) >= C.MIN_VEST_CLIFF_SLOTS)) return (e.textContent = "the allocation must stay locked at least 3 days after graduation");
  if (alloc > 0 && !(vest >= 1)) return (e.textContent = "vesting must be at least 1 day");
  const buy = parseUnits($("c-buy").value || "0", 9);
  if (buy == null || (buy > 0n && buy < cfg.minOrderQuote)) return (e.textContent = `buy at launch: 0, or at least ${fmtUnits(cfg.minOrderQuote, 9)} SOL`);
  const burnPct = alloc > 0 ? BigInt(+$("c-burn-pct").value) : 0n;
  // Image, description and links go to IPFS first; the returned link is written into the coin.
  const meta = { img: picked.img, desc: $("c-desc").value.trim(), x: $("c-x").value.trim(), tg: $("c-tg").value.trim(), web: $("c-web").value.trim() };
  e.textContent = "uploading image…";
  let uri;
  try { uri = await uploadMeta({ ...meta, name, symbol }); }
  catch (err) { e.textContent = "" + err.message; return; }
  e.textContent = "";
  const mint = await Keypair.generate();
  const p = { name, symbol, uri, totalSupply: supply, graduationTarget: tgt, priceMultipleBps: mult, creatorAllocBps: alloc,
    vestCliffSlots: alloc ? days(cliff) : 0n, vestDurationSlots: alloc ? days(vest) : 0n, bandBps: band };
  // Also keep a local copy keyed by mint, so the page shows it at once (before the IPFS read).
  try { localStorage.setItem("globber:meta:" + mint.publicKey.toBase58(), JSON.stringify(meta)); } catch {}
  // One transaction: create, then (optional) the creator's buy into the opening glob, then (optional) burn the
  // whole allocation. All or nothing.
  const launch = await C.launchPda(mint.publicKey);
  const ixs = [C.ixCreateLaunch({ creator: me, mint: mint.publicKey, p })];
  if (buy > 0n) {
    const nonce = new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true);
    // No limit price or deadline: the buy lands in the same transaction as the launch, so it can only join the
    // opening glob, at that glob's price (the same for everyone in it).
    ixs.push(C.ixPlace({ user: me, launch, mint: mint.publicKey, nonce, sell: false, amount: buy, limit: null, deadline: null, record: null }));
  }
  const allocTok = supply * BigInt(alloc) / 10_000n; // the program's own formula
  if (burnPct > 0n) ixs.push(C.ixBurnAllocation({ creator: me, launch, mint: mint.publicKey, amount: burnPct === 100n ? allocTok : allocTok * burnPct / 100n }));
  try {
    await send(ixs, { signers: [mint], label: "launch" });
  } catch (err) { localStorage.removeItem("globber:meta:" + mint.publicKey.toBase58()); throw err; }
  toast(`◆ ${esc(name)} launched · the opening glob is live` + (buy > 0n ? ` · your ${fmtUnits(buy, 9)} SOL buy is in it` : "") + (burnPct > 0n ? ` · ${burnPct}% of the allocation burned` : ""), false, 7000);
  location.hash = "#/launch/" + launch.toBase58();
}

// ───────────── routing ─────────────

function show(v) {
  ["home", "launch", "create", "how"].forEach(k => $("v-" + k).classList.toggle("hidden", k !== (v === "fix" ? "how" : v)));
  const nav = v === "home" ? ({ soon: "soon", grad: "graduated" }[filter] || "home") : v === "launch" ? "home" : v;
  document.querySelectorAll("[data-nav]").forEach(a => a.classList.toggle("active", a.dataset.nav === nav));
}

async function route() {
  gen++;
  const my = gen, h = location.hash.replace(/^#\/?/, "");
  scrollTo(0, 0);
  if (!ready) return;
  if (h.startsWith("launch/")) return openLaunch(h.slice(7));
  cur = null;
  if (h === "create") { show("create"); renderCreateHints(); return; }
  if (h === "how") return show("how");
  if (h === "how/fix") { show("fix"); scrollTo(0, $("how-fix").getBoundingClientRect().top + scrollY - 70); return; }
  filter = { soon: "soon", graduated: "grad", new: "new" }[h] || "live";
  $("filters").querySelectorAll("a").forEach(b => b.classList.toggle("on", b.dataset.f === filter));
  show("home");
  renderGrid();
}
const go = v => { location.hash = v === "home" ? "#/" : "#/" + v; };

// ───────────── boot ─────────────

async function boot() {
  $("connect").onclick = connectWallet;
  $("tab-b").onclick = () => setSide("buy");
  $("tab-s").onclick = () => setSide("sell");
  $("amt").oninput = renderTrade;
  $("slip").oninput = renderTrade;
  $("place").onclick = e => act(e.target, placeOrder);
  $("launch-it").onclick = e => act(e.target, createLaunch);
  $("c-alloc").oninput = renderCreateHints;
  $("c-vest").oninput = renderCreateHints;
  // Graduation target: slider 7–200 SOL; the box takes any amount (above 200 too) and moves the slider.
  $("c-target-slider").oninput = () => { $("c-target").value = $("c-target-slider").value; renderCreateHints(); };
  $("c-target").oninput = () => { const v = parseFloat($("c-target").value); if (v > 0) $("c-target-slider").value = Math.min(200, v); renderCreateHints(); };
  // Curve multiple: the slider writes the box; the box (any value in range, the one that's used) moves the slider.
  $("c-mult-slider").oninput = () => { $("c-mult").value = $("c-mult-slider").value; renderCreateHints(); };
  $("c-mult").oninput = () => { const v = parseFloat($("c-mult").value); if (v > 0) $("c-mult-slider").value = v; renderCreateHints(); };
  // Supply: the slider jumps through 1-2-5 stops; the box takes any whole number and moves the slider to the nearest stop.
  $("c-supply-slider").oninput = () => { $("c-supply").value = commas(SUPPLY_STOPS[+$("c-supply-slider").value]); renderCreateHints(); };
  $("c-supply").oninput = () => {
    const n = supplyTokens();
    if (n) {
      const lg = Math.log10(Number(n));
      let best = 0;
      SUPPLY_STOPS.forEach((v, i) => { if (Math.abs(Math.log10(Number(v)) - lg) < Math.abs(Math.log10(Number(SUPPLY_STOPS[best])) - lg)) best = i; });
      $("c-supply-slider").value = best;
    }
    renderCreateHints();
  };
  $("c-supply").onblur = () => { const n = supplyTokens(); if (n) $("c-supply").value = commas(n); };
  $("c-burn").onchange = () => { $("c-burn-pct").value = $("c-burn").checked ? 100 : 0; renderCreateHints(); };
  $("c-burn-pct").oninput = () => { $("c-burn").checked = $("c-burn-pct").value === "100"; renderCreateHints(); };
  $("lp-copy").onclick = () => { navigator.clipboard?.writeText(cur.L.mint.toBase58()); toast("mint copied"); };
  $("filters").querySelectorAll("a").forEach(a => a.onclick = () => {
    location.hash = { live: "#/", new: "#/new", soon: "#/soon", grad: "#/graduated" }[a.dataset.f];
  });
  const setView = v => {
    view = v; localStorage.setItem("globber:view", v);
    $("view-rows").classList.toggle("on", v === "rows"); $("view-cards").classList.toggle("on", v === "cards");
    renderGrid();
  };
  $("view-rows").onclick = () => setView("rows");
  $("view-cards").onclick = () => setView("cards");
  setView(view);
  $("q-search").oninput = () => { search = $("q-search").value.trim().toLowerCase(); renderGrid(); };
  $("how-program").textContent = C.PROGRAM_ID.toBase58(); $("how-program").href = explorer("address", C.PROGRAM_ID.toBase58());
  $("rpc-url").textContent = new URL(rpcUrl).host;
  $("rpc-change").onclick = () => {
    const u = prompt("Devnet RPC URL (blank = public devnet):", rpcUrl === DEFAULT_RPC ? "" : rpcUrl);
    if (u === null) return;
    if (u.trim()) localStorage.setItem("globber:rpc", u.trim()); else localStorage.removeItem("globber:rpc");
    location.reload();
  };
  addEventListener("hashchange", route);
  addEventListener("resize", () => cur && renderLaunch());
  wireImageDrop();

  await C.initDiscriminators();
  const warn = m => { $("warnbar").textContent = m; $("warnbar").classList.remove("hidden"); };
  try {
    // Never run against anything but devnet (same rule as the keeper).
    if ((await conn.getGenesisHash()) !== C.DEVNET_GENESIS) {
      $("net").textContent = "WRONG CLUSTER"; $("net").classList.add("bad"); return warn("this RPC is not devnet · refusing to run · change it under HOW IT WORKS");
    }
    const ca = await conn.getAccountInfo(await C.configPda());
    cfg = ca && C.parseConfig(ca.data);
    if (!cfg) return warn("Globber config not found on devnet");
  } catch (e) {
    $("net").textContent = "OFFLINE"; $("net").classList.add("bad");
    return warn("can't reach the RPC (" + (e.message || e) + ") · change it under HOW IT WORKS");
  }
  $("net").textContent = "DEVNET · LIVE";
  ready = true;
  // Reconnect silently to the last wallet (wallets that register later are handled in walletApi.register).
  const last = localStorage.getItem("globber:wallet");
  const w = [...wallets].find(w => w.name === last && usable(w));
  if (w) connectTo(w, true);
  route();
  pollMarket();
}

boot();
