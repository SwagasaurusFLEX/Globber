// Devnet check of coin metadata hosting: upload an image through the site's /api/upload (Arweave via Turbo),
// launch a coin whose on-chain metadata URI is the returned link, then read the URI back from the chain and
// follow it to the image. Usage:
//   node test/devnet-arweave.mjs <devnet keypair.json> <image file (≤100 KB, ≤512×512)> [server URL]
import { Connection, Keypair, Transaction } from "@solana/web3.js";
import { readFileSync } from "node:fs";
import * as C from "../src/chain.js";

const [keyFile, imageFile, server = "http://127.0.0.1:8137"] = process.argv.slice(2);
const conn = new Connection(process.env.RPC || "https://api.devnet.solana.com", "confirmed");
const payer = await Keypair.fromSecretKey(Uint8Array.from(JSON.parse(readFileSync(keyFile, "utf8"))));
await C.initDiscriminators();
if ((await conn.getGenesisHash()) !== C.DEVNET_GENESIS) throw new Error("not devnet");
console.log("cluster", conn.rpcEndpoint, "signer", payer.publicKey.toBase58());

// 1. Upload.
const img = readFileSync(imageFile);
const r = await fetch(server + "/api/upload", { method: "POST", headers: { "content-type": "application/json" },
  body: JSON.stringify({ image: img.toString("base64"), name: "Ooze Arweave", symbol: "OOZAR", description: "coin image hosted on Arweave", website: "https://www.ooze.run/" }) });
const up = await r.json();
if (!r.ok) throw new Error("upload: " + up.error);
console.log("uploaded: uri", up.uri, "image", up.image);

// 2. Launch with that URI.
const mint = await Keypair.generate(), launch = await C.launchPda(mint.publicKey);
const p = { name: "Ooze Arweave", symbol: "OOZAR", uri: up.uri, totalSupply: 10n ** 15n, graduationTarget: 7_000_000_000n,
  priceMultipleBps: 80_000, creatorAllocBps: 0, vestCliffSlots: 0n, vestDurationSlots: 0n, bandBps: 0 };
const tx = new Transaction().add(C.computeLimit(400_000), await C.ixCreateLaunch({ creator: payer.publicKey, mint: mint.publicKey, p }));
tx.feePayer = payer.publicKey;
const { blockhash, lastValidBlockHeight } = await conn.getLatestBlockhash();
tx.recentBlockhash = blockhash;
const sim = await C.simulate(conn, tx);
if (sim.err) throw new Error("create_launch: " + sim.err);
await tx.sign(payer, mint);
const sig = await conn.sendRawTransaction(await tx.serialize(), { skipPreflight: true });
const c = await conn.confirmTransaction({ signature: sig, blockhash, lastValidBlockHeight }, "confirmed");
if (c.value.err) throw new Error("create_launch: " + JSON.stringify(c.value.err));
console.log("launched", launch.toBase58(), "mint", mint.publicKey.toBase58(), "sig", sig.slice(0, 16) + "…");

// 3. Read it back the way wallets do: on-chain metadata -> URI -> JSON -> image.
const meta = C.parseMintMetadata((await conn.getAccountInfo(mint.publicKey)).data);
if (meta.uri !== up.uri) throw new Error(`on-chain uri ${meta.uri} != ${up.uri}`);
const j = await (await fetch(meta.uri)).json();
const back = Buffer.from(await (await fetch(j.image)).arrayBuffer());
if (!back.equals(img)) throw new Error("image read back differs");
console.log(`ok: on-chain uri -> ${j.name} (${j.symbol}) -> image ${back.length} bytes, identical`);
