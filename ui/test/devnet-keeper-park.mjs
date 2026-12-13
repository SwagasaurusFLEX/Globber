// Devnet test of the keeper's bad-claim handling: three buyers land in the same glob, then one closes their
// token account, so their claim fails. The keeper must still deliver the other two (it bundles several claims
// per transaction, so one bad claim used to sink the whole bundle on every pass), and set the bad one aside.
// Afterwards the buyer reopens their token account and claims it themselves.
// Usage: node test/devnet-keeper-park.mjs ~/globber/keys/devnet-wallet.json   (devnet only; refuses anything else)
import { Connection, Keypair, SystemProgram, Transaction, TransactionInstruction } from "@solana/web3.js";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import * as C from "../src/chain.js";

const conn = new Connection(process.env.RPC || "https://api.devnet.solana.com", "confirmed");
const payer = await Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(process.argv[2], "utf8"))));
const KEEPER = new URL("../../keeper/target/release/globber-keeper", import.meta.url).pathname;
const KEEPER_CFG = new URL("../../keys/solana-cli.yml", import.meta.url).pathname;
const sleep = ms => new Promise(r => setTimeout(r, ms));
await C.initDiscriminators();
if ((await conn.getGenesisHash()) !== C.DEVNET_GENESIS) throw new Error("not devnet");
console.log("payer", payer.publicKey.toBase58(), C.sol(await conn.getBalance(payer.publicKey)), "SOL");

async function send(label, ixs, signers = []) {
  const tx = new Transaction().add(C.computeLimit(400_000), ...ixs);
  tx.feePayer = payer.publicKey;
  const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash();
  tx.recentBlockhash = blockhash;
  const sim = await C.simulate(conn, tx);
  if (sim.err) throw new Error(`${label}: ${sim.err}`);
  await tx.sign(payer, ...signers);
  const sig = await conn.sendRawTransaction(await tx.serialize(), { skipPreflight: true });
  const r = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
  if (r.value.err) throw new Error(`${label}: ${JSON.stringify(r.value.err)}`);
  console.log(`${label}: ok ${sig.slice(0, 16)}…`);
}
const exists = async k => (await conn.getAccountInfo(k)) !== null;

// 1. A launch, and three buyers (A, B, C) in its opening glob.
const mint = await Keypair.generate(), launch = await C.launchPda(mint.publicKey);
await send("create_launch", [await C.ixCreateLaunch({ creator: payer.publicKey, mint: mint.publicKey, p: {
  name: "Keeper Park", symbol: "KPARK", uri: "", totalSupply: 10n ** 15n, graduationTarget: 7_000_000_000n,
  priceMultipleBps: 30_000, creatorAllocBps: 0, vestCliffSlots: 0n, vestDurationSlots: 0n, bandBps: 0 } })], [mint]);
const buyers = [];
for (const name of ["A", "B", "C"]) {
  const kp = await Keypair.generate(), nonce = BigInt(Date.now());
  await send(`fund + buy ${name}`, [
    SystemProgram.transfer({ fromPubkey: payer.publicKey, toPubkey: kp.publicKey, lamports: 50_000_000 }),
    await C.ixPlace({ user: kp.publicKey, launch, mint: mint.publicKey, nonce, sell: false, amount: 10_000_000n, limit: null, deadline: null, record: null }),
  ], [kp]);
  buyers.push({ name, kp, nonce, order: await C.orderPda(launch, kp.publicKey, nonce), ata: await C.ata(kp.publicKey, mint.publicKey) });
}

// 2. A closes their (still empty) token account: Token-2022 CloseAccount = instruction 9.
const A = buyers[0];
await send("A closes token account", [new TransactionInstruction({ programId: C.TOKEN_2022, data: Buffer.from([9]), keys: [
  { pubkey: A.ata, isSigner: false, isWritable: true },
  { pubkey: A.kp.publicKey, isSigner: false, isWritable: true },
  { pubkey: A.kp.publicKey, isSigner: true, isWritable: false },
] })], [A.kp]);
if (await exists(A.ata)) throw new Error("A's token account still exists");

// 3. Run the keeper (one pass at a time) until B and C are delivered. The opening glob lasts up to ~60 s.
let log = "";
for (let pass = 0; pass < 60; pass++) {
  try {
    log += execFileSync(KEEPER, ["--config", KEEPER_CFG, "--once"], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  } catch (e) { log += (e.stdout || "") + (e.stderr || ""); }
  const left = await Promise.all(buyers.map(b => exists(b.order)));
  if (!left[1] && !left[2]) break;
  await sleep(3000);
}
// stderr isn't captured on success by execFileSync; rerun once with stderr merged to see the skip message.
const lastPass = execFileSync("sh", ["-c", `"${KEEPER}" --config "${KEEPER_CFG}" --once 2>&1`], { encoding: "utf8" });
const delivered = await Promise.all(buyers.map(async b => !(await exists(b.order))));
console.log("delivered by the keeper:", buyers.map((b, i) => `${b.name}=${delivered[i]}`).join(" "));
if (!delivered[1] || !delivered[2]) throw new Error("the keeper did not deliver B and C");
if (delivered[0]) throw new Error("A's claim succeeded although their token account was closed?");
const ourLines = (log + lastPass).split("\n").filter(l => l.includes(A.order.toBase58()) || l.includes(launch.toBase58()));
console.log(ourLines.slice(-8).join("\n"));

// 4. A reopens their token account (A pays the rent, not the keeper) and claims it themselves.
const L = C.parseLaunch((await conn.getAccountInfo(launch)).data);
const o = C.parseOrder((await conn.getAccountInfo(A.order)).data);
const g = C.parseGlob((await conn.getAccountInfo(await C.globPda(launch, o.globId))).data);
const createAta = new TransactionInstruction({ programId: C.ATA_PROGRAM, data: Buffer.from([1]), keys: [
  { pubkey: A.kp.publicKey, isSigner: true, isWritable: true }, { pubkey: A.ata, isSigner: false, isWritable: true },
  { pubkey: A.kp.publicKey, isSigner: false, isWritable: false }, { pubkey: mint.publicKey, isSigner: false, isWritable: false },
  { pubkey: SystemProgram.programId, isSigner: false, isWritable: false }, { pubkey: C.TOKEN_2022, isSigner: false, isWritable: false },
] });
await send("A reopens + claims", [createAta,
  await C.ixClaim({ payer: A.kp.publicKey, launch, mint: L.mint ?? mint.publicKey, globId: o.globId, owner: A.kp.publicKey, nonce: A.nonce, recorder: g.recorder })], [A.kp]);
const tok = C.tokenAmount((await conn.getAccountInfo(A.ata)).data);
console.log("A's tokens after claiming:", C.tokens(tok));
if (tok === 0n) throw new Error("A got nothing");
console.log("keeper park test ok");
