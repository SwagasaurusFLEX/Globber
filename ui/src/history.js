// One launch's history from its transaction logs: every GlobSettled, OrderPlaced and Claimed event, kept in
// the browser (localStorage) so a page reload doesn't refetch it. Filled two ways: live from a websocket logs
// subscription, and by walking getSignaturesForAddress back to the launch's creation (resumable, gentle on
// the public RPC). Also keeps the slot hashes seen while a glob was live, because SlotHashes only holds the
// last 512 slots and nothing else on RPC serves them later.

import * as C from "./chain.js";

const VERSION = 2;
const hex = b => Array.from(b, x => x.toString(16).padStart(2, "0")).join("");
const unhex = s => Uint8Array.from(s.match(/../g), h => parseInt(h, 16));
const big = v => BigInt(v);
const sleep = ms => new Promise(r => setTimeout(r, ms));
const MAX_HASHES = 20_000;

// Compact storage: arrays of decimal strings.
const G_FIELDS = ["id", "openSlot", "closeSlot", "n", "b", "s", "be", "se", "pn", "pd", "cq", "cb"];
const packG = g => [...G_FIELDS.map(k => String(g[k])), g.grad ? 1 : 0, g.sig || ""];
const unpackG = a => { const g = {}; G_FIELDS.forEach((k, i) => (g[k] = big(a[i]))); g.grad = !!a[12]; g.sig = a[13] || ""; return g; };

export class History {
  constructor(conn, launchKey, { fast = false } = {}) {
    this.conn = conn; this.key = launchKey; this.keyStr = launchKey.toBase58(); this.fast = fast;
    this.globs = new Map();  // id (BigInt) -> settled glob
    this.orders = new Map(); // "owner:nonce" -> { id, owner, nonce, side, amount, fee, sig }
    this.claims = new Map(); // "owner:nonce" -> { id, tokens, quote, baseRefund, sig }
    this.hashes = new Map(); // slot (BigInt) -> Uint8Array | "skipped"
    this.times = new Map();  // slot (number) -> unix ms, about one a minute, to place globs in time
    this.newest = null; this.cursor = null; this.done = false;
    this.seen = new Set();   // signatures already read this session
    this.progress = { read: 0, pending: 0, busy: false, error: "" };
    this.load();
  }

  get storeKey() { return `globber:hist${VERSION}:${this.keyStr}`; }
  get hashKey() { return `globber:sh:${this.keyStr}`; }

  load() {
    try {
      const j = JSON.parse(localStorage.getItem(this.storeKey) || "null");
      if (j) {
        for (const a of j.g || []) { const g = unpackG(a); this.globs.set(g.id, g); }
        for (const a of j.o || []) this.orders.set(a[0] + ":" + a[1], { owner: a[0], nonce: big(a[1]), id: big(a[2]), side: a[3] ? "sell" : "buy", amount: big(a[4]), fee: big(a[5]), sig: a[6] || "" });
        for (const a of j.c || []) this.claims.set(a[0] + ":" + a[1], { owner: a[0], nonce: big(a[1]), id: big(a[2]), tokens: big(a[3]), quote: big(a[4]), baseRefund: big(a[5]), sig: a[6] || "" });
        for (const [s, t] of j.t || []) this.times.set(s, t);
        Object.assign(this, { newest: j.newest || null, cursor: j.cursor || null, done: !!j.done });
      }
      const h = JSON.parse(localStorage.getItem(this.hashKey) || "null");
      if (h) for (const [s, v] of h) this.hashes.set(big(s), v === 0 ? "skipped" : unhex(v));
    } catch (e) { console.warn("history load", e); }
  }

  save() {
    const j = {
      g: [...this.globs.values()].map(packG),
      o: [...this.orders.values()].map(o => [o.owner, String(o.nonce), String(o.id), o.side === "sell" ? 1 : 0, String(o.amount), String(o.fee), o.sig]),
      c: [...this.claims.values()].map(c => [c.owner, String(c.nonce), String(c.id), String(c.tokens), String(c.quote), String(c.baseRefund), c.sig]),
      t: [...this.times], newest: this.newest, cursor: this.cursor, done: this.done,
    };
    try { localStorage.setItem(this.storeKey, JSON.stringify(j)); } catch (e) { console.warn("history save (storage full?)", e); }
  }

  saveHashes() {
    let entries = [...this.hashes.entries()].sort((a, b) => (a[0] < b[0] ? 1 : -1)).slice(0, MAX_HASHES);
    try { localStorage.setItem(this.hashKey, JSON.stringify(entries.map(([s, v]) => [String(s), v === "skipped" ? 0 : hex(v)]))); }
    catch (e) { console.warn("slot hash save", e); }
  }

  /** Take the events of one transaction. Returns true if anything new arrived. */
  ingest(events, sig = "") {
    let changed = false;
    for (const e of events) {
      if (!e.launch?.equals?.(this.key)) continue;
      if (e.kind === "GlobSettled") {
        const g = { id: e.globId, openSlot: e.openSlot, closeSlot: e.closeSlot, n: BigInt(e.orderCount), b: e.buyTotal, s: e.sellTotal,
          be: e.buyEff, se: e.sellEff, pn: e.priceNum, pd: e.priceDen, cq: e.curveQuote, cb: e.curveBase, grad: e.graduates, sig };
        if (!this.globs.has(g.id)) { this.globs.set(g.id, g); changed = true; }
      } else if (e.kind === "OrderPlaced") {
        const k = e.owner.toBase58() + ":" + e.nonce;
        if (!this.orders.has(k)) { this.orders.set(k, { owner: e.owner.toBase58(), nonce: e.nonce, id: e.globId, side: e.side, amount: e.amount, fee: e.fee, sig }); changed = true; }
      } else if (e.kind === "Claimed") {
        const k = e.owner.toBase58() + ":" + e.nonce;
        if (!this.claims.has(k)) { this.claims.set(k, { owner: e.owner.toBase58(), nonce: e.nonce, id: e.globId, tokens: e.tokens, quote: e.quote, baseRefund: e.baseRefund, sig }); changed = true; }
      }
    }
    if (changed) this.save();
    return changed;
  }

  /** Read one transaction's events (skipping ones already read). */
  async readTx(sig) {
    if (this.seen.has(sig)) return false;
    const tx = await this.conn.getTransaction(sig, { maxSupportedTransactionVersion: 0, commitment: "confirmed" });
    this.seen.add(sig);
    this.progress.read++;
    return tx?.meta && !tx.meta.err ? this.ingest(C.parseEvents(tx.meta.logMessages), sig) : false;
  }

  /** Block times that come free with a page of signatures, thinned to one per ~150 slots. */
  keepTimes(sigs) {
    for (const s of sigs) {
      if (!s.blockTime) continue;
      const slot = Number(s.slot), k = Math.floor(slot / 150);
      this.timeKeys ??= new Set([...this.times.keys()].map(x => Math.floor(x / 150)));
      if (!this.timeKeys.has(k)) { this.timeKeys.add(k); this.times.set(slot, Number(s.blockTime) * 1000); }
    }
  }

  /** History cached before block times were kept: ask for the oldest and newest glob's (once each). */
  async fillTimes() {
    const gs = this.list();
    if (!gs.length) return false;
    let got = false;
    const near = slot => [...this.times.keys()].some(s => Math.abs(s - slot) < 1500);
    this.asked ??= new Set();
    for (const g of [gs[0], gs.at(-1)]) {
      const slot = Number(g.closeSlot);
      if (this.asked.has(slot) || near(slot)) continue;
      this.asked.add(slot);
      try { const t = await this.conn.getBlockTime(slot); if (t) { this.times.set(slot, Number(t) * 1000); got = true; } } catch {} // skipped slot or pruned
    }
    if (got) this.save();
    return got;
  }

  /** All signatures newer than `until` (newest first). */
  async sigsSince(until) {
    const out = [];
    let before;
    for (;;) {
      const page = await this.conn.getSignaturesForAddress(this.key, { limit: 1000, ...(until ? { until } : {}), ...(before ? { before } : {}) });
      this.keepTimes(page);
      out.push(...page);
      if (page.length < 1000) return out;
      before = page.at(-1).signature;
    }
  }

  /**
   * Catch up: first everything since the newest transaction read, then (once) walk back to the creation.
   * `alive()` returning false stops it (page navigation). `onChange()` runs when new events arrive.
   */
  async sync(alive, onChange) {
    if (this.progress.busy) return;
    this.progress.busy = true; this.progress.error = "";
    const gap = this.fast ? 40 : 250, par = this.fast ? 4 : 1;
    const run = async sigs => {
      sigs = sigs.filter(s => !s.err && !this.seen.has(s.signature));
      this.progress.pending += sigs.length;
      for (let i = 0; i < sigs.length && alive(); i += par) {
        const part = sigs.slice(i, i + par);
        const got = await Promise.all(part.map(s => this.readTx(s.signature).catch(e => { console.warn("tx", e); return false; })));
        this.progress.pending -= part.length;
        if (got.some(Boolean)) onChange();
        await sleep(gap);
      }
    };
    try {
      if (this.newest) {
        const fresh = await this.sigsSince(this.newest);
        if (fresh.length) { await run(fresh); if (alive()) { this.newest = fresh[0].signature; this.save(); } }
      }
      while (!this.done && alive()) {
        const page = await this.conn.getSignaturesForAddress(this.key, { limit: 200, ...(this.cursor ? { before: this.cursor } : {}) });
        this.keepTimes(page);
        if (!this.newest && page.length) this.newest = page[0].signature;
        if (!page.length) { this.done = true; this.save(); break; }
        // Oldest-first within the page doesn't matter (maps), but the cursor must only move past read ones.
        for (let i = 0; i < page.length && alive(); i += par) {
          await run(page.slice(i, i + par));
          if (!alive()) break;
          this.cursor = page[Math.min(i + par, page.length) - 1].signature;
        }
        this.save();
      }
    } catch (e) {
      this.progress.error = e.message || String(e);
      console.warn("history sync", e);
    } finally {
      if (alive()) await this.fillTimes().catch(() => {});
      this.progress.busy = false; this.progress.pending = 0; onChange(); }
  }

  /** Remember slot hashes (and skipped slots) inside [from, to] from a parsed SlotHashes map. */
  keepHashes(map, from, to) {
    let changed = false, newestSeen = 0n, oldestSeen = null;
    for (const s of map.keys()) { if (s > newestSeen) newestSeen = s; if (oldestSeen === null || s < oldestSeen) oldestSeen = s; }
    for (let s = from; s <= to; s++) {
      if (this.hashes.has(s)) continue;
      const h = map.get(s);
      if (h) { this.hashes.set(s, h); changed = true; }
      // Absent but inside the range the sysvar data covered: that slot was skipped (no block).
      else if (oldestSeen !== null && s > oldestSeen && s < newestSeen) { this.hashes.set(s, "skipped"); changed = true; }
    }
    if (changed) this.saveHashes();
    return changed;
  }

  // ───── views over the data ─────

  /** Settled globs, oldest first. */
  list() { return [...this.globs.values()].sort((a, b) => (a.id < b.id ? -1 : 1)); }
  ordersOf(id) { return [...this.orders.values()].filter(o => o.id === BigInt(id)); }
  claimOf(o) { return this.claims.get(o.owner + ":" + o.nonce) || null; }
  /** History is complete when the walk reached the creation and no glob id is missing. */
  complete() {
    if (!this.done) return false;
    const ids = this.list().map(g => g.id);
    return ids.every((id, i) => i === 0 ? id <= 1n : id === ids[i - 1] + 1n);
  }
  /** Headline numbers that wash trading can't inflate cheaply: SOL that changed hands, distinct wallets. */
  stats() {
    let vol = 0n, orders = 0n;
    for (const g of this.globs.values()) {
      vol += g.be + (g.pd === 0n ? 0n : (g.se * g.pn) / g.pd); // SOL into the glob that filled + SOL paid to sellers
      orders += g.n;
    }
    return { solVolume: vol, owners: new Set([...this.orders.values()].map(o => o.owner)).size, orders, globs: this.globs.size };
  }
}
