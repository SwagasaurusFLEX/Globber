// Globber site server: serves the static UI and uploads coin images + metadata to Arweave through ArDrive Turbo,
// paid by Globber (the 0.1 SOL launch fee covers it). One service: the page and /api/upload share an origin.
//
// Env:
//   PORT               default 8137
//   HOST               default 127.0.0.1 (the Dockerfile sets 0.0.0.0)
//   NETWORK            devnet (default: Turbo's sandbox, files purged after ~3 days, read from ar-io.dev)
//                      or mainnet (permanent Arweave, read from arweave.net)
//   UPLOADER_KEY       the uploader wallet's secret key: a JSON byte array or base58. Or:
//   UPLOADER_KEY_FILE  path to a Solana keypair JSON file.
// Without a key the site still works; /api/upload answers 503.

import http from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { TurboFactory } from "@ardrive/turbo-sdk/node";

// Base58 (Bitcoin alphabet), for Solana secret keys. Small enough to keep here instead of another dependency.
const B58 = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
const bs58 = {
  encode(bytes) {
    let n = 0n; for (const x of bytes) n = n * 256n + BigInt(x);
    let s = ""; while (n > 0n) { s = B58[Number(n % 58n)] + s; n /= 58n; }
    for (const x of bytes) { if (x) break; s = "1" + s; }
    return s;
  },
  decode(str) {
    let n = 0n; for (const c of str) { const i = B58.indexOf(c); if (i < 0) throw new Error("not base58"); n = n * 58n + BigInt(i); }
    const out = []; while (n > 0n) { out.unshift(Number(n % 256n)); n /= 256n; }
    for (const c of str) { if (c !== "1") break; out.unshift(0); }
    return Uint8Array.from(out);
  },
};

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const PORT = +(process.env.PORT || 8137);
const HOST = process.env.HOST || "127.0.0.1";
const NETWORK = process.env.NETWORK === "mainnet" ? "mainnet" : "devnet";
const GATEWAY = NETWORK === "mainnet" ? "https://arweave.net" : "https://ar-io.dev";

// ───────────── limits ─────────────

const MAX_IMAGE = 100 * 1024; // each file stays under Turbo's 105 KiB free size
const MAX_PX = 512; // the coin image must be at most 512×512 pixels (uploaded exactly as given, never resized)
const MAX_BODY = 160 * 1024; // one base64 image + text
const PER_IP = { n: 6, ms: 10 * 60_000 }; // 6 uploads per IP per 10 minutes
const GLOBAL = { n: 200, ms: 60 * 60_000 }; // 200 uploads per hour in total

// ───────────── Turbo ─────────────

function loadKey() {
  let raw = process.env.UPLOADER_KEY;
  if (!raw && process.env.UPLOADER_KEY_FILE) raw = readFileSync(process.env.UPLOADER_KEY_FILE, "utf8");
  if (!raw) return null;
  raw = raw.trim();
  const bytes = raw.startsWith("[") ? Uint8Array.from(JSON.parse(raw)) : bs58.decode(raw);
  if (bytes.length !== 64) throw new Error("UPLOADER key must be a 64-byte Solana secret key");
  return bs58.encode(bytes);
}

let turbo = null;
try {
  const privateKey = loadKey();
  if (privateKey) {
    turbo = TurboFactory.authenticated({
      privateKey, token: "solana",
      ...(NETWORK === "devnet" && {
        gatewayUrl: "https://api.devnet.solana.com",
        paymentServiceConfig: { url: "https://payment.services.ar-io.dev" },
        uploadServiceConfig: { url: "https://upload.services.ar-io.dev" },
      }),
    });
  }
} catch (e) {
  console.error("uploader key not usable:", e.message);
}
if (turbo) console.log(`uploads on (${NETWORK}) as`, await turbo.signer.getNativeAddress());
else console.log("uploads off: no UPLOADER_KEY / UPLOADER_KEY_FILE");

async function put(data, type) {
  const r = await turbo.upload({ data, signal: AbortSignal.timeout(30_000), dataItemOpts: { tags: [{ name: "Content-Type", value: type }, { name: "App-Name", value: "Globber" }] } });
  return `${GATEWAY}/${r.id}`;
}

// ───────────── image checks ─────────────

/** Type and pixel size from the file's own header (never trust the name or the browser's label). */
function sniff(b) {
  const u32be = i => b.readUInt32BE(i);
  if (b.length > 30 && b.toString("ascii", 0, 4) === "RIFF" && b.toString("ascii", 8, 12) === "WEBP") {
    const kind = b.toString("ascii", 12, 16);
    if (kind === "VP8 ") return { type: "image/webp", w: b.readUInt16LE(26) & 0x3fff, h: b.readUInt16LE(28) & 0x3fff };
    if (kind === "VP8L") { const n = b.readUInt32LE(21); return { type: "image/webp", w: (n & 0x3fff) + 1, h: ((n >> 14) & 0x3fff) + 1 }; }
    if (kind === "VP8X") return { type: "image/webp", w: b.readUIntLE(24, 3) + 1, h: b.readUIntLE(27, 3) + 1 };
    return null;
  }
  if (b.length > 24 && u32be(0) === 0x89504e47 && u32be(4) === 0x0d0a1a0a) return { type: "image/png", w: u32be(16), h: u32be(20) };
  if (b.length > 10 && b.toString("ascii", 0, 4) === "GIF8") return { type: "image/gif", w: b.readUInt16LE(6), h: b.readUInt16LE(8) };
  if (b.length > 4 && b[0] === 0xff && b[1] === 0xd8) {
    // JPEG: walk the segments to the frame header (SOF0-SOF15, not DHT/JPG/DAC).
    let i = 2;
    while (i + 9 < b.length) {
      if (b[i] !== 0xff) return null;
      const m = b[i + 1], len = b.readUInt16BE(i + 2);
      if (m >= 0xc0 && m <= 0xcf && m !== 0xc4 && m !== 0xc8 && m !== 0xcc) return { type: "image/jpeg", w: b.readUInt16BE(i + 7), h: b.readUInt16BE(i + 5) };
      i += 2 + len;
    }
  }
  return null;
}

function checkImage(b64) {
  if (typeof b64 !== "string") throw new Error("image missing");
  const b = Buffer.from(b64, "base64");
  if (b.length > MAX_IMAGE) throw new Error(`image too big (${Math.ceil(b.length / 1024)} KB, max 100 KB)`);
  const s = sniff(b);
  if (!s) throw new Error("image is not a JPG, PNG, GIF or WEBP");
  if (!(s.w >= 1 && s.h >= 1 && s.w <= MAX_PX && s.h <= MAX_PX)) throw new Error(`image must be at most ${MAX_PX}×${MAX_PX} (got ${s.w}×${s.h})`);
  return { b, type: s.type };
}

const text = (v, max) => (typeof v === "string" ? v.trim().slice(0, max) : "");
const link = v => { const s = text(v, 200); return /^https?:\/\/[^\s"'<>]+$/.test(s) ? s : ""; };

// ───────────── rate limits ─────────────

const hits = new Map(); // ip -> [times]
let globalHits = [];
function allow(ip) {
  const now = Date.now();
  globalHits = globalHits.filter(t => now - t < GLOBAL.ms);
  const mine = (hits.get(ip) || []).filter(t => now - t < PER_IP.ms);
  if (mine.length >= PER_IP.n || globalHits.length >= GLOBAL.n) { hits.set(ip, mine); return false; }
  mine.push(now); globalHits.push(now); hits.set(ip, mine);
  if (hits.size > 10_000) for (const [k, v] of hits) if (!v.some(t => now - t < PER_IP.ms)) hits.delete(k);
  return true;
}
// Railway puts the client first in X-Forwarded-For; locally it's the socket.
// The client's IP, for rate limiting. Behind Railway's edge proxy: X-Real-IP, which the edge overwrites on every
// request. Otherwise the LAST X-Forwarded-For entry (added by the proxy in front of us); never the first, which
// the sender writes and can fake. TRUST_PROXY=0 (no proxy in front) uses the connection's own address.
const clientIp = req => {
  if (process.env.TRUST_PROXY !== "0") {
    const real = String(req.headers["x-real-ip"] || "").trim();
    if (real) return real;
    const hops = String(req.headers["x-forwarded-for"] || "").split(",").map(h => h.trim()).filter(Boolean);
    if (hops.length) return hops[hops.length - 1];
  }
  return req.socket.remoteAddress;
};

// ───────────── upload ─────────────

async function upload(req, res) {
  if (!turbo) return json(res, 503, { error: "image upload is not available right now" });
  if (!allow(clientIp(req))) return json(res, 429, { error: "too many uploads, try again in a few minutes" });
  let body;
  try { body = JSON.parse(await readBody(req)); } catch (e) { return json(res, 400, { error: e.message === "too big" ? "upload too big" : "bad request" }); }
  let img;
  try { img = checkImage(body.image); } catch (e) { return json(res, 400, { error: e.message }); }
  const name = text(body.name, 32), symbol = text(body.symbol, 10);
  if (!name || !symbol) return json(res, 400, { error: "name and ticker required" });
  try {
    const image = await put(img.b, img.type);
    // Token metadata JSON in the common shape wallets and explorers read (name, symbol, description, image),
    // plus the links the Globber page shows.
    const meta = {
      name, symbol, description: text(body.description, 280), image,
      ...(link(body.twitter) && { twitter: link(body.twitter) }),
      ...(link(body.telegram) && { telegram: link(body.telegram) }),
      ...(link(body.website) && { website: link(body.website), external_url: link(body.website) }),
      properties: { files: [{ uri: image, type: img.type }], category: "image" },
      createdOn: "Globber",
    };
    const uri = await put(Buffer.from(JSON.stringify(meta)), "application/json");
    console.log("uploaded", symbol, uri);
    json(res, 200, { uri, image });
  } catch (e) {
    console.error("upload failed:", e.message);
    json(res, 502, { error: "the image host didn't accept the upload, try again" });
  }
}

function readBody(req) {
  return new Promise((resolve, reject) => {
    let n = 0; const parts = [];
    req.on("data", c => { n += c.length; if (n > MAX_BODY) { reject(new Error("too big")); req.destroy(); } else parts.push(c); });
    req.on("end", () => resolve(Buffer.concat(parts).toString("utf8")));
    req.on("error", reject);
  });
}

// Extra protection on top of the UI escaping everything users type: only our own scripts run, images only from
// Arweave (and the create form's local preview), styles and fonts only from us and Google Fonts. Connections may
// go to any https/wss host because users can pick their own RPC under How It Works.
const AR_HOSTS = "https://arweave.net https://*.arweave.net https://ar-io.dev https://*.ar-io.dev";
const SECURITY_HEADERS = {
  "content-security-policy": [
    "default-src 'self'",
    "script-src 'self'",
    "style-src 'self' 'unsafe-inline' https://fonts.googleapis.com",
    "font-src https://fonts.gstatic.com",
    `img-src 'self' data: blob: ${AR_HOSTS}`,
    "connect-src 'self' https: wss:",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join("; "),
  "x-content-type-options": "nosniff",
  "x-frame-options": "DENY",
  "referrer-policy": "strict-origin-when-cross-origin",
};

function json(res, code, obj) {
  res.writeHead(code, { "content-type": "application/json", "cache-control": "no-store" });
  res.end(JSON.stringify(obj));
}

// ───────────── static files ─────────────

// Only these files are served. app.js and style.css carry content-hash ?v= stamps, so they can be cached for good.
const FILES = {
  "/": ["index.html", "text/html; charset=utf-8", "no-cache"],
  "/index.html": ["index.html", "text/html; charset=utf-8", "no-cache"],
  "/style.css": ["style.css", "text/css; charset=utf-8", "public, max-age=31536000, immutable"],
  "/dist/app.js": ["dist/app.js", "text/javascript; charset=utf-8", "public, max-age=31536000, immutable"],
};

http.createServer(async (req, res) => {
  try {
    const path = new URL(req.url, "http://x").pathname;
    if (path === "/api/upload" && req.method === "POST") return await upload(req, res);
    if (path === "/api/health") return json(res, 200, { ok: true, network: NETWORK, uploads: !!turbo });
    const f = FILES[path];
    if (!f || (req.method !== "GET" && req.method !== "HEAD")) { res.writeHead(404, { "content-type": "text/plain" }); return res.end("not found"); }
    const body = readFileSync(join(ROOT, f[0])); // small files; read each time so a rebuild shows up without a restart
    res.writeHead(200, { "content-type": f[1], "cache-control": f[2], ...SECURITY_HEADERS });
    res.end(req.method === "HEAD" ? undefined : body);
  } catch (e) {
    console.error(e);
    if (!res.headersSent) json(res, 500, { error: "server error" });
  }
}).listen(PORT, HOST, () => console.log(`globber on http://${HOST}:${PORT} (${NETWORK})`));
