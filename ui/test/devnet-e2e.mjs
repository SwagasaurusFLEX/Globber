// Devnet smoke test of the UI's transaction builders (src/chain.js), signed by a local keypair instead of
// a browser wallet: create a launch with a creator allocation and a creator buy in the same transaction (as the
// create page does), burn part of the allocation, settle + claim, sell, settle + claim, buy to graduation,
// graduate, then check the allocation is still locked (3-day minimum) and burn the rest.
// Written for @solana/web3.js v3 (async keypairs, signing and serialization).
// Usage: node test/devnet-e2e.mjs ~/globber/keys/devnet-wallet.json   (devnet only; refuses anything else)
import { Connection, Keypair, Transaction } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import * as C from "../src/chain.js";

const conn = new Connection(process.env.RPC || "https://api.devnet.solana.com", "confirmed");
const payer = await Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(process.argv[2], "utf8"))));
const sleep = ms => new Promise(r => setTimeout(r, ms));
await C.initDiscriminators();
if ((await conn.getGenesisHash()) !== C.DEVNET_GENESIS) throw new Error("not devnet");
console.log("payer", payer.publicKey.toBase58(), C.sol(await conn.getBalance(payer.publicKey)), "SOL");

async function send(label, ixs, extra = []) {
  const tx = new Transaction().add(C.computeLimit(400_000), ...ixs);
  tx.feePayer = payer.publicKey;
  const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash();
  tx.recentBlockhash = blockhash;
  const sim = await C.simulate(conn, tx);
  if (sim.err) throw new Error(`${label}: ${sim.err}`);
  await tx.sign(payer, ...extra);
  const sig = await conn.sendRawTransaction(await tx.serialize(), { skipPreflight: true });
  const r = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
  if (r.value.err) throw new Error(`${label}: ${JSON.stringify(r.value.err)}`);
  const t = await conn.getTransaction(sig, { maxSupportedTransactionVersion: 0 });
  console.log(`${label}: ok ${sig.slice(0, 16)}… CU ${t?.meta?.computeUnitsConsumed}`);
  return C.parseEvents(t?.meta?.logMessages);
}
const launchState = async key => C.parseLaunch((await conn.getAccountInfo(key)).data);

// 1. create (7 SOL target, the program minimum, 3x, 20% creator allocation locked 3 days after graduation, then 30 days) with the
//    creator's 0.2 SOL buy in the same transaction, like the create page.
const mint = await Keypair.generate(), launch = await C.launchPda(mint.publicKey);
const supply = 10n ** 15n, allocBps = 2_000;
const params = cliff => ({ name: "UI Smoke", symbol: "UISMK", uri: "", totalSupply: supply, graduationTarget: 7_000_000_000n,
  priceMultipleBps: 30_000, creatorAllocBps: allocBps, vestCliffSlots: cliff, vestDurationSlots: 30n * C.SLOTS_PER_DAY, bandBps: 0 });
// A lock shorter than 3 days is refused (dry run only).
{
  const tx = new Transaction().add(C.computeLimit(400_000), await C.ixCreateLaunch({ creator: payer.publicKey, mint: mint.publicKey, p: params(C.MIN_VEST_CLIFF_SLOTS - 1n) }));
  tx.feePayer = payer.publicKey; tx.recentBlockhash = (await conn.getLatestBlockhash()).blockhash;
  const sim = await C.simulate(conn, tx);
  if (!/allocation must stay locked/i.test(sim.err || "")) throw new Error("short lock was not refused: " + sim.err);
  console.log("short lock refused:", sim.err);
}
{
  const tx = new Transaction().add(C.computeLimit(400_000), await C.ixCreateLaunch({ creator: payer.publicKey, mint: mint.publicKey, p: { ...params(C.MIN_VEST_CLIFF_SLOTS), graduationTarget: 6_990_000_000n } }));
  tx.feePayer = payer.publicKey; tx.recentBlockhash = (await conn.getLatestBlockhash()).blockhash;
  const sim = await C.simulate(conn, tx);
  if (!/at least 7 SOL/i.test(sim.err || "")) throw new Error("6.99 SOL target was not refused: " + sim.err);
  console.log("6.99 SOL target refused:", sim.err);
}
const b1 = { nonce: BigInt(Date.now()), globId: 0n };
const created = await send("create_launch + creator buy", [
  await C.ixCreateLaunch({ creator: payer.publicKey, mint: mint.publicKey, p: params(C.MIN_VEST_CLIFF_SLOTS) }),
  await C.ixPlace({ user: payer.publicKey, launch, mint: mint.publicKey, nonce: b1.nonce, sell: false, amount: 200_000_000n, limit: null, deadline: null, record: null }),
], [mint]);
if (created.find(e => e.kind === "OrderPlaced")?.globId !== 0n) throw new Error("creator buy is not in the opening glob");
let L = await launchState(launch);
{ // Launch fee: 0.1 SOL, earned at creation; the creator buy's fee is only reserved until settlement.
  const fv = await C.vault("fee_vault", launch), acc = await conn.getAccountInfo(fv);
  const above = BigInt(acc.lamports - await conn.getMinimumBalanceForRentExemption(acc.data.length));
  if (L.feesAccrued !== 100_000_000n) throw new Error(`launch fee: fees_accrued ${L.feesAccrued}`);
  if (above !== L.feesAccrued + L.feesReserved) throw new Error(`fee vault ${above} != accrued + reserved`);
  console.log("launch fee ok: 0.1 SOL earned, fee vault", C.sol(above), "SOL (incl. creator buy fee reserved)");
}
const meta = C.parseMintMetadata((await conn.getAccountInfo(mint.publicKey)).data);
console.log("launch", launch.toBase58(), "meta", meta.name, meta.symbol, "q0", L.q0, "target", C.sol(L.graduationQuote - L.q0),
  "| creator buy in glob 0 | opening glob min/max", L.openMinSlots, L.openMaxSlots);
const mintSupply = async () => C.mintSupply((await conn.getAccountInfo(mint.publicKey)).data);

// 1b. burn a quarter of the allocation during the curve (the coin page's BURN button)
const alloc = L.creatorAlloc, burn1 = alloc / 4n;
await send("burn_allocation", [await C.ixBurnAllocation({ creator: payer.publicKey, launch, mint: mint.publicKey, amount: burn1 })]);
L = await launchState(launch);
console.log("  burned", C.tokens(burn1), "| allocation left", C.tokens(L.creatorAlloc), "| supply drop matches:", (await mintSupply()) === supply - burn1);

async function order(sell, amount, slip = 2500) {
  L = await launchState(launch);
  const slot = BigInt(await conn.getSlot("confirmed"));
  const params = { graduationQuote: L.graduationQuote, bandBps: L.bandBps };
  const ob = L.openLive ? L.openBuyTotal : 0n, os = L.openLive ? L.openSellTotal : 0n;
  const c = sell ? C.clear({ quote: L.curveQuote, base: L.curveBase }, params, ob, os + amount) : C.clear({ quote: L.curveQuote, base: L.curveBase }, params, ob + amount, os);
  const nonce = BigInt(Date.now());
  const record = L.pendingLive ? L.pending.globId : L.openLive ? L.openGlobId : L.openGlobId + 1n;
  const ev = await send(sell ? "sell" : "buy", [await C.ixPlace({ user: payer.publicKey, launch, mint: mint.publicKey, nonce, sell, amount,
    limit: C.limitFor(c.priceNum, c.priceDen, sell, slip), deadline: slot + 150n, record })]);
  const placed = ev.find(e => e.kind === "OrderPlaced");
  console.log("  joined glob", placed.globId, "nonce", placed.nonce);
  return { nonce, globId: placed.globId };
}

async function settleAndClaim(o) {
  for (let i = 0; i < 120; i++) {
    L = await launchState(launch);
    const gi = await conn.getAccountInfo(await C.globPda(launch, o.globId));
    const ixs = [];
    let recorder = payer.publicKey;
    if (gi) recorder = C.parseGlob(gi.data).recorder;
    else {
      if (L.pendingLive && L.pending.globId !== o.globId) ixs.push(await C.ixRecord({ payer: payer.publicKey, launch, globId: L.pending.globId }));
      ixs.push(await C.ixRecord({ payer: payer.publicKey, launch, globId: o.globId }));
    }
    ixs.push(await C.ixClaim({ payer: payer.publicKey, launch, mint: mint.publicKey, globId: o.globId, owner: payer.publicKey, nonce: o.nonce, recorder }));
    try {
      const ev = await send(`settle+claim glob ${o.globId}`, ixs);
      const cl = ev.find(e => e.kind === "Claimed"), st = ev.find(e => e.kind === "GlobSettled");
      if (st) {
        // The UI's clearing math must reproduce the program's settlement exactly.
        console.log("  settled: price", C.solPerToken(st.priceNum, st.priceDen).toExponential(4), "graduates", st.graduates);
      }
      console.log("  claimed: tokens", C.tokens(cl.tokens), "quote", C.sol(cl.quote), "refund", cl.baseRefund);
      return cl;
    } catch (e) {
      if (!/GlobStillOpen|Glob is still open/.test(e.message)) throw e;
      await sleep(1500);
    }
  }
  throw new Error("glob never closed");
}

// 2. the creator's 0.2 SOL buy is in the opening glob; check the oracle port predicts the close
for (;;) {
  L = await launchState(launch);
  const sh = await conn.getAccountInfoAndContext(C.SLOT_HASHES);
  const cs = await C.closedAt(L, launch, C.parseSlotHashes(sh.value.data), BigInt(sh.context.slot));
  if (cs != null) { console.log("  oracle (JS): opening glob closed at slot", cs, "(opened", L.openSlot, ")"); break; }
  await sleep(2000);
}
const before = { quote: L.curveQuote, base: L.curveBase }, ob = L.openBuyTotal;
const cl1 = await settleAndClaim(b1);
L = await launchState(launch);
const model = C.clear(before, { graduationQuote: L.graduationQuote, bandBps: L.bandBps }, ob, 0n);
console.log("  JS clear matches chain:", model.curveAfter.quote === L.curveQuote && model.curveAfter.base === L.curveBase,
  "| buyerFill matches claim:", C.buyerFill(model, 200_000_000n, C.buyFee(200_000_000n, L.feeBps)).tokens === cl1.tokens);

// 3. sell half of it
const s1 = await order(true, cl1.tokens / 2n);
await settleAndClaim(s1);

// 4. buy past the target -> graduation cap, then graduate into Raydium
const b2 = await order(false, 8_000_000_000n, 9000);
await settleAndClaim(b2);
L = await launchState(launch);
console.log("status after capped glob:", L.status, "(1 = graduating)");
{ // Graduating: the slot it entered is stored, and reopen_curve is refused until a day has passed (SPEC 8.5).
  const G = await launchState(launch);
  if (!(G.graduatedSlot > 0n)) throw new Error("graduating slot not stored");
  const tx = new Transaction().add(await C.ixReopenCurve({ launch }));
  tx.feePayer = payer.publicKey; tx.recentBlockhash = (await conn.getLatestBlockhash()).blockhash;
  const sim = await C.simulate(conn, tx);
  if (!/a day stuck in graduation|ReopenTooEarly/i.test(sim.err || "")) throw new Error("early reopen was not refused: " + sim.err);
  console.log("entered Graduating at slot", G.graduatedSlot, "| early reopen refused:", sim.err);
}
await send("graduate", [await C.ixGraduate({ payer: payer.publicKey, launch, mint: mint.publicKey })]);
L = await launchState(launch);
console.log("status", L.status, "pool", L.ammPool.toBase58(), "pool quote", C.sol(L.poolQuoteIn), "tokens burned", C.tokens(L.burnedAtGraduation));
{ // 5% graduation cut on top: the pool's share (pool + Raydium's costs) is exactly the 7 SOL target, the rest is earned.
  const raise = L.graduationQuote - L.q0, cut = raise - (L.poolQuoteIn + L.poolCosts);
  if (L.poolQuoteIn + L.poolCosts !== 7_000_000_000n) throw new Error(`pool share ${L.poolQuoteIn + L.poolCosts} != 7 SOL`);
  if (cut !== 350_000_000n) throw new Error(`graduation cut ${cut} != 0.35 SOL`);
  console.log("graduation cut ok: raise", C.sol(raise), "-> pool share 7 SOL + Globber", C.sol(cut), "SOL");
}

// 5. after graduation the allocation is still locked (3-day minimum); burn the rest of it
const vest = new Transaction().add(C.computeLimit(400_000), await C.ixClaimVested({ creator: payer.publicKey, launch, mint: mint.publicKey }));
vest.feePayer = payer.publicKey; vest.recentBlockhash = (await conn.getLatestBlockhash()).blockhash;
console.log("claim vested during the lock:", (await C.simulate(conn, vest)).err);
await send("burn rest of allocation", [await C.ixBurnAllocation({ creator: payer.publicKey, launch, mint: mint.publicKey, amount: L.creatorAlloc })]);
L = await launchState(launch);
console.log("  allocation left", L.creatorAlloc, "| burned in total", C.tokens(supply - (await mintSupply()) - L.burnedAtGraduation), "of", C.tokens(alloc));
console.log("payer now", C.sol(await conn.getBalance(payer.publicKey)), "SOL");
