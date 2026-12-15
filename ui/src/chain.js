// Globber on-chain client for the browser: addresses, account parsers, instruction builders, the
// clearing math and the close oracle. A port of keeper/src/lib.rs, crates/globber-math and
// programs/globber/src/oracle.rs. Field orders follow programs/globber/src/state.rs (v0.3 layout).
// Every amount is a BigInt in base units (lamports, or token units with 6 decimals).
// Written for @solana/web3.js v3: address derivation is async, bytes are Uint8Array (no Buffer).

import { PublicKey, TransactionInstruction, ComputeBudgetProgram, SystemProgram, SYSVAR_RENT_PUBKEY, VersionedTransaction } from "@solana/web3.js";

export const PROGRAM_ID = new PublicKey("BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7");
export const TOKEN_2022 = new PublicKey("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
export const SPL_TOKEN = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const ATA_PROGRAM = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
export const SLOT_HASHES = new PublicKey("SysvarS1otHashes111111111111111111111111111");
export const NATIVE_MINT = new PublicKey("So11111111111111111111111111111111111111112");
export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
// Raydium CPMM on devnet (the program is built with `--features devnet`).
export const RAYDIUM = {
  program: new PublicKey("DRaycpLY18LhpbydsBWbVJtxpNv9oXPgjRSfpF2bWpYb"),
  ammConfig: new PublicKey("5MxLgy9oPdTC3YgkiePHqr3EoCRD9uLVYRQS2ANAs7wy"),
  feeReceiver: new PublicKey("3oE58BKVt8KuYkGxx8zBojugnymWmBiyafWgMrnb6eYy"),
};

export const DECIMALS = 6;
export const LAUNCH_LEN = 484, GLOB_LEN = 202, ORDER_LEN = 106, CONFIG_LEN = 121;
export const SLOTS_PER_DAY = 216_000n; // ~400 ms slots
export const MIN_VEST_CLIFF_SLOTS = 3n * SLOTS_PER_DAY; // program minimum when there is a creator allocation

// Program errors, in declaration order (Anchor numbers them from 6000).
export const ERRORS = ["NotUpgradeAuthority", "BadConfig", "BadLaunchParams", "MetadataTooLong", "NotCurvePhase", "StaleGlob",
  "PrevGlobRequired", "OrderTooSmall", "SideMismatch", "LimitExceeded", "GlobStillOpen", "GlobNotSettled", "WrongGlob",
  "BadSlotHashes", "Overflow", "MathError", "VaultShort", "NothingToSweep", "NotGraduating", "NotGraduated", "BadAmmAccount",
  "AmmCreateDisabled", "RaiseTooSmall", "NothingVested", "DeadlinePassed", "BadSystemProgram", "VestCliffTooShort", "BadBurnAmount", "GraduationTargetTooSmall",
  "ReopenTooEarly"];

// ───────────── hashing and discriminators ─────────────

export async function sha256(...parts) {
  const len = parts.reduce((n, p) => n + p.length, 0), all = new Uint8Array(len);
  let o = 0;
  for (const p of parts) { all.set(p, o); o += p.length; }
  return new Uint8Array(await crypto.subtle.digest("SHA-256", all));
}
const te = new TextEncoder();
const DISC = {};
/** Compute every discriminator once at startup (crypto.subtle is async). */
export async function initDiscriminators() {
  for (const n of ["place_order", "record_glob", "claim", "create_launch", "graduate", "claim_vested", "burn_allocation", "reopen_curve"])
    DISC["ix:" + n] = (await sha256(te.encode("global:" + n))).slice(0, 8);
  for (const n of ["Launch", "Glob", "Order", "Config"]) DISC["acc:" + n] = (await sha256(te.encode("account:" + n))).slice(0, 8);
  for (const n of ["GlobSettled", "OrderPlaced", "Claimed", "LaunchCreated", "Graduated"])
    DISC["ev:" + n] = (await sha256(te.encode("event:" + n))).slice(0, 8);
}
export const disc = k => DISC[k];
const eq8 = (a, b) => a.length >= 8 && b.every((x, i) => a[i] === x);

// ───────────── addresses (async in v3; cached, since the same ones are derived over and over) ─────────────

const u64le = v => { const b = new Uint8Array(8); new DataView(b.buffer).setBigUint64(0, BigInt(v), true); return b; };
const seedBytes = s => (typeof s === "string" ? te.encode(s) : s instanceof PublicKey ? s.toBytes() : s);
const hex = b => Array.from(b, x => x.toString(16).padStart(2, "0")).join("");
const pdaCache = new Map();
/** Program-derived address. Seeds: strings, PublicKeys or byte arrays. */
export async function findPda(programId, ...seeds) {
  const bytes = seeds.map(seedBytes);
  const k = programId.toBase58() + ":" + bytes.map(hex).join(":");
  let v = pdaCache.get(k);
  if (!v) { v = (await PublicKey.findProgramAddress(bytes, programId))[0]; pdaCache.set(k, v); }
  return v;
}
export const pda = (...seeds) => findPda(PROGRAM_ID, ...seeds);
export const configPda = () => pda("config");
export const launchPda = mint => pda("launch", mint);
export const globPda = (launch, id) => pda("glob", launch, u64le(id));
export const orderPda = (launch, owner, nonce) => pda("order", launch, owner, u64le(nonce));
export const vault = (name, launch) => pda(name, launch);
export const ata = (owner, mint, tokenProgram = TOKEN_2022) => findPda(ATA_PROGRAM, owner, tokenProgram, mint);

// ───────────── reading accounts ─────────────

class Cur {
  constructor(d, o = 8) { this.d = d; this.o = o; this.v = new DataView(d.buffer, d.byteOffset, d.byteLength); }
  u8() { return this.d[this.o++]; }
  bool() { return this.u8() === 1; }
  u16() { const x = this.v.getUint16(this.o, true); this.o += 2; return x; }
  u32() { const x = this.v.getUint32(this.o, true); this.o += 4; return x; }
  u64() { const x = this.v.getBigUint64(this.o, true); this.o += 8; return x; }
  u128() { const lo = this.u64(), hi = this.u64(); return (hi << 64n) | lo; }
  key() { const k = new PublicKey(this.d.slice(this.o, this.o + 32)); this.o += 32; return k; }
  str() { const n = this.u32(); const s = new TextDecoder().decode(this.d.subarray(this.o, this.o + n)); this.o += n; return s; }
}

function parseResult(c) {
  return {
    globId: c.u64(), openSlot: c.u64(), closeSlot: c.u64(), buyTotal: c.u64(), sellTotal: c.u64(),
    buyFeeTotal: c.u64(), feeRefundReserved: c.u64(), orderCount: c.u32(), cap: c.u8(),
    buyEff: c.u64(), sellEff: c.u64(), priceNum: c.u128(), priceDen: c.u128(),
    tokensToBuyers: c.u64(), quoteToSellers: c.u64(),
  };
}

export function parseLaunch(d) {
  if (d.length !== LAUNCH_LEN || !eq8(d, DISC["acc:Launch"])) return null;
  const c = new Cur(d);
  const L = {
    mint: c.key(), creator: c.key(), status: c.u8(), feeBps: c.u16(), bandBps: c.u16(), globMinSlots: c.u16(),
    globMaxSlots: c.u16(), closeThreshold: c.u64(), minOrderQuote: c.u64(), totalSupply: c.u64(), creatorAlloc: c.u64(),
    q0: c.u64(), t0: c.u64(), graduationQuote: c.u64(), baseVaultAmount: c.u64(), poolReserveAmount: c.u64(),
    vestCliffSlots: c.u64(), vestDurationSlots: c.u64(), curveQuote: c.u64(), curveBase: c.u64(),
    openLive: c.bool(), openGlobId: c.u64(), openSlot: c.u64(), openMinSlots: c.u16(), openMaxSlots: c.u16(),
    openThreshold: c.u64(), openCheckedTo: c.u64(), openBuyTotal: c.u64(), openSellTotal: c.u64(),
    openBuyFeeTotal: c.u64(), openOrderCount: c.u32(), pendingLive: c.bool(),
  };
  L.pending = parseResult(c);
  Object.assign(L, { createdSlot: c.u64(), graduatedSlot: c.u64(), feesAccrued: c.u64(), feesReserved: c.u64(), creatorClaimed: c.u64() });
  c.o += 4; // bumps
  Object.assign(L, { ammPool: c.key(), poolQuoteIn: c.u64(), poolBaseIn: c.u64(), poolCosts: c.u64(), burnedAtGraduation: c.u64() });
  if (c.o !== LAUNCH_LEN) throw new Error("Launch layout mismatch: " + c.o);
  return L;
}

export function parseGlob(d) {
  if (d.length !== GLOB_LEN || !eq8(d, DISC["acc:Glob"])) return null;
  const c = new Cur(d);
  const launch = c.key(), result = parseResult(c), unclaimedCount = c.u32(), recorder = c.key();
  return { launch, result, unclaimedCount, recorder };
}

export function parseOrder(d) {
  if (d.length !== ORDER_LEN || !eq8(d, DISC["acc:Order"])) return null;
  const c = new Cur(d);
  return { launch: c.key(), globId: c.u64(), owner: c.key(), nonce: c.u64(), side: c.u8() === 0 ? "buy" : "sell", amount: c.u64(), feePaid: c.u64() };
}

export function parseConfig(d) {
  if (d.length !== CONFIG_LEN || !eq8(d, DISC["acc:Config"])) return null;
  const c = new Cur(d);
  return {
    admin: c.key(), opsAccount: c.key(), feeBps: c.u16(), minMultipleBps: c.u32(), maxMultipleBps: c.u32(),
    globMinSlots: c.u16(), globMaxSlots: c.u16(), closeThreshold: c.u64(), openingGlobSlots: c.u16(), minOrderQuote: c.u64(),
    maxCreatorAllocBps: c.u16(), minBandBps: c.u16(), maxBandBps: c.u16(), bump: c.u8(), openingMaxSlots: c.u16(),
    openingCloseThreshold: c.u64(),
  };
}

/** Token-2022 mint with the metadata extension stored in the mint itself: name, symbol, uri. */
export function parseMintMetadata(d) {
  if (!d || d.length < 166 || d[165] !== 1) return null; // account type 1 = Mint
  const v = new DataView(d.buffer, d.byteOffset, d.byteLength);
  let o = 166;
  while (o + 4 <= d.length) {
    const type = v.getUint16(o, true), len = v.getUint16(o + 2, true);
    if (type === 19) { // TokenMetadata
      const c = new Cur(d, o + 4 + 64); // skip update authority and mint
      return { name: c.str(), symbol: c.str(), uri: c.str() };
    }
    if (type === 0) break;
    o += 4 + len;
  }
  return null;
}

/** Supply of an SPL / Token-2022 mint (it drops when tokens are burned). */
export const mintSupply = d => (d && d.length >= 44 ? new DataView(d.buffer, d.byteOffset).getBigUint64(36, true) : null);

/** Token amount of an SPL / Token-2022 account (0 if missing). */
export const tokenAmount = d => (d && d.length >= 72 ? new DataView(d.buffer, d.byteOffset).getBigUint64(64, true) : 0n);

// Events ("Program data: <base64>" lines in transaction logs).
const b64 = s => Uint8Array.from(atob(s), ch => ch.charCodeAt(0));
export function parseEvents(logs) {
  const out = [];
  for (const line of logs || []) {
    if (!line.startsWith("Program data: ")) continue;
    let d;
    try { d = b64(line.slice(14).trim()); } catch { continue; }
    const c = new Cur(d);
    if (eq8(d, DISC["ev:GlobSettled"]) && d.length >= 8 + 32 + 24 + 4 + 32 + 32 + 16 + 1) {
      out.push({ kind: "GlobSettled", launch: c.key(), globId: c.u64(), openSlot: c.u64(), closeSlot: c.u64(), orderCount: c.u32(),
        buyTotal: c.u64(), sellTotal: c.u64(), buyEff: c.u64(), sellEff: c.u64(), priceNum: c.u128(), priceDen: c.u128(),
        curveQuote: c.u64(), curveBase: c.u64(), graduates: c.bool() });
    } else if (eq8(d, DISC["ev:Claimed"])) {
      out.push({ kind: "Claimed", launch: c.key(), globId: c.u64(), owner: c.key(), nonce: c.u64(), tokens: c.u64(), quote: c.u64(), baseRefund: c.u64() });
    } else if (eq8(d, DISC["ev:OrderPlaced"])) {
      out.push({ kind: "OrderPlaced", launch: c.key(), globId: c.u64(), owner: c.key(), nonce: c.u64(), side: c.u8() === 0 ? "buy" : "sell", amount: c.u64(), fee: c.u64() });
    }
  }
  return out;
}

/** Turn a failed simulation / send into one readable line. */
export function explainError(err, logs) {
  for (const l of logs || []) {
    const m = l.match(/Error Message: (.*?)\.?$/);
    if (m) return m[1];
  }
  const s = typeof err === "string" ? err : JSON.stringify(err);
  const m = s && s.match(/"Custom":(\d+)/);
  if (m) { const n = +m[1]; return n >= 6000 && ERRORS[n - 6000] ? ERRORS[n - 6000] : n === 1 ? "Insufficient funds" : "Custom error " + n; }
  if (s && s.includes("InsufficientFundsForRent")) return "Not enough SOL for rent";
  return s || "unknown error";
}

// ───────────── instructions ─────────────

class Enc {
  constructor(name) { this.parts = [DISC["ix:" + name]]; }
  num(bytes, set) { const b = new Uint8Array(bytes); set(new DataView(b.buffer)); this.parts.push(b); return this; }
  u8(v) { return this.num(1, d => d.setUint8(0, v)); }
  u16(v) { return this.num(2, d => d.setUint16(0, v, true)); }
  u32(v) { return this.num(4, d => d.setUint32(0, v, true)); }
  u64(v) { this.parts.push(u64le(v)); return this; }
  str(s) { const b = te.encode(s); this.u32(b.length); this.parts.push(b); return this; }
  get data() {
    const out = new Uint8Array(this.parts.reduce((n, p) => n + p.length, 0));
    let o = 0;
    for (const p of this.parts) { out.set(p, o); o += p.length; }
    return out;
  }
}
const w = (pubkey, isSigner = false) => ({ pubkey, isSigner, isWritable: true });
const r = (pubkey, isSigner = false) => ({ pubkey, isSigner, isWritable: false });
// Keys may hold promises (derived addresses); they're resolved here, so every ix* builder is async.
const ix = async (keys, data) => new TransactionInstruction({
  programId: PROGRAM_ID, data: Uint8Array.from(data),
  keys: await Promise.all(keys.map(async k => ({ ...k, pubkey: await k.pubkey }))),
});

export const computeLimit = units => ComputeBudgetProgram.setComputeUnitLimit({ units });

/** Unsigned wire bytes of a legacy Transaction (what a Wallet Standard wallet signs). */
export const unsignedBytes = tx => tx.serialize({ requireAllSignatures: false, verifySignatures: false });

/** Dry-run an unsigned transaction. Returns { err, logs, unitsConsumed }; err is a readable line or null. */
export async function simulate(conn, tx) {
  const vtx = VersionedTransaction.deserialize(await unsignedBytes(tx));
  const { value } = await conn.simulateTransaction(vtx, { sigVerify: false, replaceRecentBlockhash: true, commitment: "confirmed" });
  return { err: value.err ? explainError(value.err, value.logs) : null, logs: value.logs, unitsConsumed: value.unitsConsumed };
}

/** place_order. `limit` = { quote, base } or null; `record` = glob id to opportunistically record, or null. */
export async function ixPlace({ user, launch, mint, nonce, sell, amount, limit, deadline, record }) {
  const e = new Enc("place_order").u64(nonce).u8(sell ? 1 : 0).u64(amount);
  if (limit) e.u8(1).u64(limit.quote).u64(limit.base); else e.u8(0);
  if (deadline != null) e.u8(1).u64(deadline); else e.u8(0);
  return ix([
    w(user, true), w(launch), r(mint), w(orderPda(launch, user, nonce)), w(ata(user, mint)),
    w(vault("base_vault", launch)), w(vault("quote_vault", launch)), w(vault("fee_vault", launch)),
    r(SLOT_HASHES), r(TOKEN_2022), r(ATA_PROGRAM), r(SystemProgram.programId),
    record != null ? w(globPda(launch, record)) : r(PROGRAM_ID), // PROGRAM_ID = Anchor's "None"
  ], e.data);
}

export async function ixRecord({ payer, launch, globId }) {
  return ix([w(payer, true), w(launch), w(globPda(launch, globId)), r(SLOT_HASHES), r(SystemProgram.programId)],
    new Enc("record_glob").u64(globId).data);
}

export async function ixClaim({ payer, launch, mint, globId, owner, nonce, recorder }) {
  return ix([
    r(payer, true), w(owner), w(launch), r(mint), w(orderPda(launch, owner, nonce)), w(globPda(launch, globId)),
    w(ata(owner, mint)), w(vault("base_vault", launch)), w(vault("quote_vault", launch)), w(vault("fee_vault", launch)),
    w(recorder), r(TOKEN_2022),
  ], new Enc("claim").data);
}

export async function ixCreateLaunch({ creator, mint, p }) {
  const launch = await launchPda(mint);
  const data = new Enc("create_launch").str(p.name).str(p.symbol).str(p.uri).u64(p.totalSupply).u64(p.graduationTarget)
    .u32(p.priceMultipleBps).u16(p.creatorAllocBps).u64(p.vestCliffSlots).u64(p.vestDurationSlots).u16(p.bandBps).data;
  return ix([
    w(creator, true), r(configPda()), w(mint, true), w(launch), w(vault("quote_vault", launch)), w(vault("fee_vault", launch)),
    w(vault("base_vault", launch)), r(vault("pool_authority", launch)), w(vault("pool_vault", launch)),
    w(vault("vesting_vault", launch)), r(TOKEN_2022), r(SystemProgram.programId),
  ], data);
}

/** Byte-wise comparison of two addresses (Raydium orders the pool's two mints this way). */
const cmpKeys = (a, b) => { const x = a.toBytes(), y = b.toBytes(); for (let i = 0; i < 32; i++) if (x[i] !== y[i]) return x[i] - y[i]; return 0; };

/** reopen_curve: a launch stuck in Graduating for a day (graduate keeps failing) reopens trading. Anyone may call. */
export async function ixReopenCurve({ launch }) {
  return ix([w(launch)], new Enc("reopen_curve").data);
}

export async function ixGraduate({ payer, launch, mint }) {
  const rp = (...s) => findPda(RAYDIUM.program, ...s);
  const poolAuthority = await vault("pool_authority", launch), ammPool = await vault("amm_pool", launch);
  const lpMint = await rp("pool_lp_mint", ammPool);
  const [m0, m1] = cmpKeys(NATIVE_MINT, mint) < 0 ? [NATIVE_MINT, mint] : [mint, NATIVE_MINT];
  return ix([
    w(payer, true), w(launch), w(mint), w(vault("quote_vault", launch)), w(vault("base_vault", launch)),
    w(vault("pool_vault", launch)), w(poolAuthority), w(vault("grad_wsol", launch)), r(NATIVE_MINT), r(RAYDIUM.ammConfig),
    r(rp("vault_and_lp_mint_auth_seed")), w(ammPool), w(lpMint), w(ata(poolAuthority, lpMint, SPL_TOKEN)),
    w(rp("pool_vault", ammPool, m0)), w(rp("pool_vault", ammPool, m1)), w(RAYDIUM.feeReceiver),
    w(rp("observation", ammPool)), r(SPL_TOKEN), r(TOKEN_2022), r(ATA_PROGRAM), r(SystemProgram.programId),
    r(SYSVAR_RENT_PUBKEY), r(RAYDIUM.program), w(vault("fee_vault", launch)), // fee vault: the 5% graduation cut
  ], DISC["ix:graduate"]);
}

/** Creator: permanently burn `amount` of the creator allocation still in the vesting vault. */
export async function ixBurnAllocation({ creator, launch, mint, amount }) {
  return ix([r(creator, true), w(launch), w(mint), w(vault("vesting_vault", launch)), r(TOKEN_2022)],
    new Enc("burn_allocation").u64(amount).data);
}

export async function ixClaimVested({ creator, launch, mint }) {
  return ix([
    w(creator, true), w(launch), r(mint), w(vault("vesting_vault", launch)), w(ata(creator, mint)),
    r(TOKEN_2022), r(ATA_PROGRAM), r(SystemProgram.programId),
  ], DISC["ix:claim_vested"]);
}

// ───────────── clearing math (crates/globber-math/src/clear.rs) ─────────────

const BPS = 10_000n;
const min = (a, b) => (a < b ? a : b);

/** Clear one glob: B = buy quote (net of fee), S = sell base. Throws on an invalid state. */
export function clear(curve, params, B, S) {
  const q = curve.quote, t = curve.base, C = params.graduationQuote;
  if (q === 0n || t === 0n) throw new Error("InvalidCurve");
  if (q > C) throw new Error("AlreadyGraduated"); // exactly C: a reopened launch (reopen_curve)
  if (B === 0n && S === 0n) throw new Error("EmptyGlob");
  let be = B, se = S, cap = 0;
  const band = BigInt(params.bandBps || 0);
  if (band > 0n) {
    const up = BPS + band;
    if ((q + B) * BPS * t > q * up * (t + S)) {
      be = min((q * up * (t + S)) / (BPS * t) - q, B); cap = 1;
    } else if ((q + B) * up * t < BPS * q * (t + S)) {
      se = min(((q + B) * up * t) / (BPS * q) - t, S); cap = 2;
    }
  }
  const qa = x => (q + x) - (se * (q + x)) / (t + se);
  if (qa(be) >= C) {
    let x = min((C * (t + se)) / t - q, be);
    while (qa(x) > C) x -= 1n;
    while (x < be && qa(x + 1n) <= C) x += 1n;
    be = x; cap = 3;
  }
  const pn = q + be, pd = t + se;
  const tb = (be * pd) / pn, qs = (se * pn) / pd;
  return { buyTotal: B, sellTotal: S, buyEff: be, sellEff: se, priceNum: pn, priceDen: pd, tokensToBuyers: tb,
    quoteToSellers: qs, curveAfter: { quote: pn - qs, base: pd - tb }, cap };
}

export const buyFee = (amount, feeBps) => (amount * BigInt(feeBps) + BPS - 1n) / BPS;

export function buyerFill(c, amount, feePaid) {
  const unfilled = c.buyTotal - c.buyEff;
  return { tokens: (amount * c.buyEff * c.priceDen) / (c.buyTotal * c.priceNum), quoteRefund: (amount * unfilled) / c.buyTotal, feeRefund: (feePaid * unfilled) / c.buyTotal };
}

export function sellerFill(c, amount, feeBps) {
  const gross = (amount * c.sellEff * c.priceNum) / (c.sellTotal * c.priceDen);
  const fee = (gross * BigInt(feeBps) + BPS - 1n) / BPS;
  return { gross, fee, quoteNet: gross - fee, baseRefund: (amount * (c.sellTotal - c.sellEff)) / c.sellTotal };
}

/** Limit that passes iff the glob's price is at most (buy) / at least (sell) `price` moved by `slipBps`. */
export function limitFor(priceNum, priceDen, sell, slipBps) {
  const f = BigInt(sell ? 10_000 - slipBps : 10_000 + slipBps);
  let quote = sell ? (priceNum * f) / BPS : (priceNum * f + BPS - 1n) / BPS, base = priceDen;
  const MAX = (1n << 64n) - 1n;
  while (quote > MAX || base > MAX) { quote >>= 1n; base >>= 1n; }
  return { quote: quote < 1n ? 1n : quote, base: base < 1n ? 1n : base };
}

// ───────────── close oracle (programs/globber/src/oracle.rs) ─────────────

/** Parse the SlotHashes sysvar into a Map(slot -> 32-byte hash). */
export function parseSlotHashes(d) {
  const v = new DataView(d.buffer, d.byteOffset, d.byteLength), m = new Map();
  const n = Math.min(Number(v.getBigUint64(0, true)), Math.floor((d.length - 8) / 40));
  for (let i = 0; i < n; i++) m.set(v.getBigUint64(8 + i * 40, true), d.subarray(16 + i * 40, 48 + i * 40));
  return m;
}

/**
 * Has the open glob closed before `now`? Returns the close slot, or null. Same rule as the program:
 * the first non-skipped slot c in [open+min-1, open+max-2] whose flip says close, else open+max-1.
 */
export async function closedAt(L, launchKey, hashes, now) {
  const minS = BigInt(Math.max(L.openMinSlots, 1)), maxS = BigInt(Math.max(L.openMaxSlots, L.openMinSlots, 1));
  const first = L.openSlot + minS - 1n, last = L.openSlot + maxS - 1n;
  const start = first > L.openCheckedTo ? first : L.openCheckedTo;
  const lk = launchKey.toBytes(), id = u64le(L.openGlobId);
  for (let c = start; c < now && c <= last; c++) {
    if (c === last) return last;
    const h = hashes.get(c);
    if (!h) continue;
    const x = new DataView((await sha256(h, lk, id)).buffer).getBigUint64(0, true);
    if (x < L.openThreshold) return c;
  }
  return null;
}

// ───────────── formatting ─────────────

/** SOL per whole token, as a float, from a quote/base ratio in base units. */
export const solPerToken = (num, den) => Number(num) / Number(den) / 1000; // lamports/unit * 1e6 / 1e9
export const sol = lamports => Number(lamports) / 1e9;
export const tokens = units => Number(units) / 1e6;
