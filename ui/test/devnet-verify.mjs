// Devnet check of the glob verify view (Part A3/A5): every glob of a launch must "match the chain".
//
//   node test/devnet-verify.mjs check <launch>                 verify an existing launch from its logs
//   node test/devnet-verify.mjs run ~/globber/keys/devnet-wallet.json
//        create a launch (7 SOL target, 10% band), trade from three wallets until it graduates (buys, sells,
//        band-capped globs, the graduation glob), claim every order, graduate into Raydium, then verify it.
//
// The check uses the UI's own code: src/history.js reads the GlobSettled / OrderPlaced / Claimed events from
// the launch's transactions, src/verify.js recomputes each glob with src/math.js. Per glob: the clearing
// (price, effective totals, curve after, graduation), the close (every slot's coin flip in the window), the
// order totals and every claimed fill. Exits non-zero if anything differs.
//
// Close flips need slot hashes, and SlotHashes keeps only the last 512 slots, so `run` saves them while it
// trades (in test/.cache/, like the browser's localStorage). `check` on an older launch reports those globs'
// closes as "incomplete" unless their hashes were saved by an earlier run on this machine.
// Devnet only (checks the genesis hash). Set RPC to use another devnet endpoint.

import { Connection, Keypair, PublicKey, SystemProgram, Transaction } from "@solana/web3.js";
import { readFileSync, writeFileSync, mkdirSync, existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";

// History keeps its data in localStorage; give node a file-backed one before loading it.
const here = path.dirname(fileURLToPath(import.meta.url)), cacheDir = path.join(here, ".cache"), storeFile = path.join(cacheDir, "storage.json");
mkdirSync(cacheDir, { recursive: true });
const store = new Map(Object.entries(existsSync(storeFile) ? JSON.parse(readFileSync(storeFile, "utf8")) : {}));
let saveTimer = null;
const persist = () => { clearTimeout(saveTimer); saveTimer = setTimeout(() => writeFileSync(storeFile, JSON.stringify(Object.fromEntries(store))), 200); };
Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
  getItem: k => (store.has(k) ? store.get(k) : null), setItem: (k, v) => { store.set(k, String(v)); persist(); },
  removeItem: k => { store.delete(k); persist(); },
} });

const C = await import("../src/chain.js");
const M = await import("../src/math.js");
const { History } = await import("../src/history.js");
const V = await import("../src/verify.js");

const RPC = process.env.RPC || "https://api.devnet.solana.com";
const conn = new Connection(RPC, "confirmed");
// The public devnet RPC answers bursts with 429. Retry those (with backoff) on every call this script makes.
for (const m of ["getAccountInfo", "getAccountInfoAndContext", "getBalance", "getLatestBlockhash", "sendRawTransaction", "confirmTransaction",
  "getTransaction", "getSignaturesForAddress", "simulateTransaction", "getGenesisHash", "getSlot"]) {
  const f = conn[m].bind(conn);
  conn[m] = async (...a) => {
    for (let i = 0; ; i++) {
      try { return await f(...a); }
      catch (e) { if (i >= 12 || !/429|Too Many/i.test(String(e?.message || e))) throw e; await new Promise(r => setTimeout(r, 1000 * 2 ** Math.min(i, 4))); }
    }
  };
}
const sleep = ms => new Promise(r => setTimeout(r, ms));
await C.initDiscriminators();
if ((await conn.getGenesisHash()) !== C.DEVNET_GENESIS) throw new Error("not devnet: refusing to run");
const cfg = C.parseConfig((await conn.getAccountInfo(await C.configPda())).data);
const launchState = async key => C.parseLaunch((await conn.getAccountInfo(key)).data);

// ───────────── verify ─────────────

async function verifyAll(launch) {
  const L = await launchState(launch);
  const h = new History(conn, launch, { fast: !!process.env.RPC });
  // Read the logs from scratch (only the saved slot hashes are reused), so this is independent of `run`.
  Object.assign(h, { globs: new Map(), orders: new Map(), claims: new Map(), newest: null, cursor: null, done: false });
  try { const sh = await conn.getAccountInfoAndContext(C.SLOT_HASHES); const m = M.parseSlotHashes(sh.value.data); h.keepHashes(m, [...m.keys()].at(-1), [...m.keys()][0]); } catch {}
  for (let i = 0; i < 20 && !h.done; i++) {
    await h.sync(() => true, () => {});
    if (h.progress.error) { console.log("  history:", h.progress.error, "· retrying"); await sleep(3000); }
  }
  const globs = h.list();
  console.log(`\nlaunch ${launch.toBase58()} · status ${["curve", "graduating", "graduated"][L.status]} · ${globs.length} settled globs · ${h.orders.size} orders · ${h.claims.size} claims · history ${h.complete() ? "complete" : "INCOMPLETE"}`);
  const { results, curveNow } = V.verifyLaunch(L, globs);
  const byId = new Map(results.map(r => [r.id, r]));
  let bad = 0, incomplete = 0;
  const cases = {};
  console.log("glob  orders  price (SOL/token)   case                clearing  close          fills");
  for (const g of globs) {
    const r = byId.get(g.id);
    const close = await V.verifyClose(g, V.closeRule(g, L, cfg), launch.toBytes(), h.hashes);
    const os = h.ordersOf(g.id), tot = V.verifyOrders(g, os);
    let fillsOk = 0, fillsBad = 0, unclaimed = 0;
    for (const o of os) {
      let f;
      try { f = V.verifyFill(g, o, L.feeBps, h.claimOf(o)); } catch (e) { fillsBad++; continue; }
      if (f.ok === true) fillsOk++; else if (f.ok === false) fillsBad++; else unclaimed++;
    }
    const kase = r.clearing ? M.clearCase(r.clearing) : "?";
    cases[kase] = (cases[kase] || 0) + 1;
    const clearingOk = r.missing ? "MISSING" : r.ok ? "✓" : "✗ " + (r.error || r.rows.filter(x => !x.ok).map(x => x.field).join(","));
    const closeTxt = close.status === "match" ? (close.forced ? "✓ forced" : "✓ flip") : close.status === "mismatch" ? "✗ " + close.note : "… " + close.note;
    const fillTxt = `${fillsOk}/${os.length} ✓` + (fillsBad ? ` ${fillsBad} ✗` : "") + (unclaimed ? ` ${unclaimed} unclaimed` : "") + (tot.ok === false ? " TOTALS ✗" : tot.complete ? "" : " (orders missing)");
    console.log(`${String(g.id).padStart(4)}  ${String(g.n).padStart(6)}  ${C.solPerToken(g.pn, g.pd).toExponential(6).padEnd(18)}  ${kase.padEnd(18)}  ${clearingOk.padEnd(8)}  ${closeTxt.padEnd(13)}  ${fillTxt}`);
    if (!r.ok || close.status === "mismatch" || fillsBad || tot.ok === false || !tot.complete) bad++;
    if (close.status === "incomplete") incomplete++;
  }
  console.log(`cases: ${Object.entries(cases).map(([k, v]) => `${k} ${v}`).join(" · ")}`);
  console.log(`last glob's curve after = Launch curve: ${curveNow?.ok ? "✓" : "✗"}`);
  const ok = bad === 0 && curveNow?.ok && h.complete();
  console.log(ok ? `ALL ${globs.length} GLOBS MATCH THE CHAIN` + (incomplete ? ` (${incomplete} closes not rechecked: hashes no longer available)` : "") : `FAILED: ${bad} glob(s) with a problem`);
  return ok;
}

// ───────────── run: a launch traded to graduation ─────────────

async function run(walletFile) {
  const payer = await Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(walletFile, "utf8"))));
  const others = [await Keypair.generate(), await Keypair.generate()];
  const wallets = [payer, ...others];
  console.log("payer", payer.publicKey.toBase58(), C.sol(await conn.getBalance(payer.publicKey)), "SOL");

  async function send(label, ixs, signers, quiet = false) {
    const tx = new Transaction().add(C.computeLimit(400_000), ...ixs);
    tx.feePayer = signers[0].publicKey;
    const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash();
    tx.recentBlockhash = blockhash;
    const sim = await C.simulate(conn, tx);
    if (sim.err) throw new Error(`${label}: ${sim.err}`);
    await tx.sign(...signers);
    const sig = await conn.sendRawTransaction(await tx.serialize(), { skipPreflight: true });
    const r = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
    if (r.value.err) throw new Error(`${label}: ${JSON.stringify(r.value.err)}`);
    if (!quiet) console.log(`  ${label}: ${sig.slice(0, 12)}…`);
    const t = await conn.getTransaction(sig, { maxSupportedTransactionVersion: 0, commitment: "confirmed" });
    return C.parseEvents(t?.meta?.logMessages);
  }

  await send("fund 2 wallets", others.map(w => SystemProgram.transfer({ fromPubkey: payer.publicKey, toPubkey: w.publicKey, lamports: 4_000_000_000 })), [payer]);

  const mint = await Keypair.generate(), launch = await C.launchPda(mint.publicKey);
  const p = { name: "Verify Run", symbol: "VRFY", uri: "", totalSupply: 10n ** 15n, graduationTarget: 7_000_000_000n, priceMultipleBps: 30_000,
    creatorAllocBps: 0, vestCliffSlots: 0n, vestDurationSlots: 0n, bandBps: 1000 };
  const pending = []; // orders not yet claimed: { w, nonce, globId }
  const nonce = () => new DataView(crypto.getRandomValues(new Uint8Array(8)).buffer).getBigUint64(0, true);
  const n0 = nonce();
  const created = await send("create_launch + creator buy (10% band)", [
    await C.ixCreateLaunch({ creator: payer.publicKey, mint: mint.publicKey, p }),
    await C.ixPlace({ user: payer.publicKey, launch, mint: mint.publicKey, nonce: n0, sell: false, amount: 300_000_000n, limit: null, deadline: null, record: null }),
  ], [payer, mint]);
  pending.push({ w: payer, nonce: n0, globId: created.find(e => e.kind === "OrderPlaced").globId });
  console.log("launch", launch.toBase58());

  // Save every slot hash while trading (SlotHashes forgets after 512 slots).
  const h = new History(conn, launch);
  let archiving = true;
  const archiver = (async () => {
    while (archiving) {
      try {
        const sh = await conn.getAccountInfoAndContext(C.SLOT_HASHES);
        const m = M.parseSlotHashes(sh.value.data), ks = [...m.keys()];
        h.keepHashes(m, ks.at(-1), ks[0]);
      } catch (e) { console.warn("  slot hashes:", e.message); }
      await sleep(5000);
    }
  })();

  const place = async (w, sell, amount) => {
    const L = await launchState(launch), n = nonce();
    const record = L.pendingLive ? L.pending.globId : null;
    const ev = await send(`${sell ? "sell" : "buy"} ${sell ? C.tokens(amount).toFixed(0) + " tok" : C.sol(amount) + " SOL"} (${w.publicKey.toBase58().slice(0, 4)})`,
      [await C.ixPlace({ user: w.publicKey, launch, mint: mint.publicKey, nonce: n, sell, amount, limit: null, deadline: null, record })], [w]);
    const o = ev.find(e => e.kind === "OrderPlaced");
    pending.push({ w, nonce: n, globId: o.globId });
    return o.globId;
  };
  const tokenBal = async w => C.tokenAmount((await conn.getAccountInfo(await C.ata(w.publicKey, mint.publicKey)))?.data);

  /** Record closed globs and claim every order whose glob has closed (payer delivers, owners receive). */
  let claimClosed = async function () {
    const ids = [...new Set(pending.map(o => o.globId))].sort((a, b) => (a < b ? -1 : 1));
    for (const id of ids) {
      const L = await launchState(launch);
      if (L.openLive && L.openGlobId === id) {
        // Still open on chain: only claimable once its time has run out (record_glob settles it then).
        const sh = await conn.getAccountInfoAndContext(C.SLOT_HASHES);
        if ((await C.closedAt(L, launch, M.parseSlotHashes(sh.value.data), BigInt(sh.context.slot))) == null) continue;
      }
      const mine = pending.filter(o => o.globId === id);
      for (let i = 0; i < mine.length; i += 4) {
        const batch = mine.slice(i, i + 4), ixs = [];
        const gi = await conn.getAccountInfo(await C.globPda(launch, id));
        let recorder = payer.publicKey;
        if (gi) recorder = C.parseGlob(gi.data).recorder;
        else {
          const L2 = await launchState(launch);
          if (L2.pendingLive && L2.pending.globId !== id) ixs.push(await C.ixRecord({ payer: payer.publicKey, launch, globId: L2.pending.globId }));
          ixs.push(await C.ixRecord({ payer: payer.publicKey, launch, globId: id }));
        }
        const live = [];
        for (const o of batch) {
          // Someone else (the devnet keeper) may have delivered it already: its order account is gone then.
          if (!(await conn.getAccountInfo(await C.orderPda(launch, o.w.publicKey, o.nonce)))) { live.push(o); continue; }
          ixs.push(await C.ixClaim({ payer: payer.publicKey, launch, mint: mint.publicKey, globId: id, owner: o.w.publicKey, nonce: o.nonce, recorder }));
          live.push(o);
        }
        try {
          if (ixs.length) await send(`record/claim glob ${id} (${batch.length})`, ixs, [payer], true);
          for (const o of live) pending.splice(pending.indexOf(o), 1);
        } catch (e) {
          if (!/GlobStillOpen|still open|NotCurvePhase|WrongGlob/i.test(e.message)) console.warn("  claim:", e.message);
        }
      }
    }
  };

  // The public devnet RPC rate-limits (429). A failed round or claim pass waits and tries again instead of crashing.
  const calm = async (label, fn) => {
    for (let i = 0; ; i++) {
      try { return await fn(); }
      catch (e) { if (i >= 20) throw e; console.warn(`  ${label}: ${e.message.split("\n")[0]} · retrying`); await sleep(5000 + 2000 * i); }
    }
  };
  const claimClosed_ = claimClosed;
  claimClosed = () => calm("claims", claimClosed_);

  // Opening glob: a second buyer joins, then wait for its random close (150–400 slots).
  await calm("opening buy", () => place(others[0], false, 200_000_000n));
  console.log("waiting for the opening glob to close (150–400 slots)…");
  while (pending.some(o => o.globId === 0n)) { await sleep(4000); await claimClosed(); }

  // Rounds: 1–3 orders from different wallets sent together, so most land in one glob.
  let round = 0;
  for (;;) {
    const L = await calm("launch", () => launchState(launch));
    if (L.status !== 0) break;
    round++;
    try {
    const raisedPct = Number(L.curveQuote - L.q0) / Number(L.graduationQuote - L.q0);
    const jobs = [];
    for (const w of wallets) {
      const r = Math.random();
      if (r < 0.55) {
        // Buys grow near the end so the last glob crosses the target (graduation cap).
        const sol = raisedPct > 0.8 ? 1.5 + Math.random() : 0.05 + Math.random() * (round % 5 === 0 ? 1.6 : 0.6);
        if (C.sol(await conn.getBalance(w.publicKey)) > sol + 0.1) jobs.push(place(w, false, BigInt(Math.round(sol * 1e9))).catch(e => { console.warn("  order:", e.message.split("\n")[0]); }));
      } else if (r < 0.85) {
        const bal = await tokenBal(w);
        if (bal > 1_000_000n) jobs.push(place(w, true, bal * BigInt(round % 4 === 0 ? 85 : 25 + Math.floor(Math.random() * 30)) / 100n).catch(e => { console.warn("  order:", e.message.split("\n")[0]); }));
      }
    }
    if (jobs.length) {
      const settled = await Promise.allSettled(jobs);
      settled.filter(s => s.status === "rejected").forEach(s => console.warn("  order:", s.reason.message.split("\n")[0]));
    }
    } catch (e) { console.warn("  round:", e.message.split("\n")[0], "· pausing"); await sleep(8000); }
    await sleep(3000);
    await claimClosed();
    if (round > 150) throw new Error("no graduation after 150 rounds");
  }
  console.log("graduating · claiming what's left");
  for (let i = 0; i < 30 && pending.length; i++) { await claimClosed(); if (pending.length) await sleep(3000); }
  if (pending.length) console.warn(`  ${pending.length} orders left unclaimed`);
  await calm("graduate", async () => send("graduate into Raydium", [await C.ixGraduate({ payer: payer.publicKey, launch, mint: mint.publicKey })], [payer]));
  archiving = false;
  await archiver;
  // Return what's left in the two helper wallets.
  for (const w of others) {
    const bal = Number(await conn.getBalance(w.publicKey));
    if (bal > 10_000) await send("return SOL", [SystemProgram.transfer({ fromPubkey: w.publicKey, toPubkey: payer.publicKey, lamports: bal - 5000 })], [w], true).catch(() => {});
  }
  writeFileSync(storeFile, JSON.stringify(Object.fromEntries(store)));
  return launch;
}

const [mode, arg] = process.argv.slice(2);
let ok;
if (mode === "check" && arg) ok = await verifyAll(new PublicKey(arg));
else if (mode === "run" && arg) ok = await verifyAll(await run(arg));
else { console.log("usage: node test/devnet-verify.mjs check <launch> | run <wallet.json>"); process.exit(2); }
clearTimeout(saveTimer);
writeFileSync(storeFile, JSON.stringify(Object.fromEntries(store)));
process.exit(ok ? 0 : 1);
