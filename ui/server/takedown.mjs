// Take a coin's image and metadata down: deletes the objects from the Filebase bucket, which unpins them, and the
// gateway stops serving them. Give the coin's metadata link (its on-chain URI), an image link, or a bare CID; for a
// metadata JSON the image it names is removed too. Usage (from ui/server):
//   node --env-file=.env takedown.mjs <link or CID> [more...]          shows what would be deleted
//   node --env-file=.env takedown.mjs --yes <link or CID> [more...]    deletes it
// The coin itself stays on-chain with its (now dead) link; the UI then shows it without an image.
// A deleted file can still exist elsewhere if someone else saved or pinned it: for illegal content, also report it
// (CSAM: NCMEC CyberTipline, report.cybertip.org).

import { fromEnv } from "./filebase.mjs";

const args = process.argv.slice(2), yes = args.includes("--yes");
const want = new Set(args.filter(a => a !== "--yes").map(a => (/\/ipfs\/([A-Za-z0-9]+)/.exec(a) || [, a])[1]));
if (!want.size) { console.error("usage: node --env-file=.env takedown.mjs [--yes] <link or CID>..."); process.exit(2); }
const fb = fromEnv();
if (!fb) throw new Error("no FILEBASE_* settings (run with --env-file=.env)");

// The bucket only knows names, so read each object's CID (fine for the free plan's 1,000 objects).
const keys = await fb.keys(), byCid = new Map();
for (let i = 0; i < keys.length; i += 20)
  await Promise.all(keys.slice(i, i + 20).map(async k => { const c = await fb.cidOf(k); if (c) byCid.set(c, k); }));

const found = new Map(); // object key -> cid
for (const cid of want) {
  const k = byCid.get(cid);
  if (!k) { console.log("not in the bucket:", cid); continue; }
  found.set(k, cid);
  if (k.endsWith(".json")) {
    try {
      const img = (/\/ipfs\/([A-Za-z0-9]+)/.exec(JSON.parse(await fb.get(k)).image || "") || [])[1];
      if (img && byCid.has(img)) found.set(byCid.get(img), img);
    } catch {}
  }
}
for (const [k, cid] of found) console.log(yes ? "deleting" : "would delete", k, cid);
if (!yes) { if (found.size) console.log("run again with --yes to delete"); process.exit(0); }
for (const k of found.keys()) await fb.remove(k);
console.log(`deleted ${found.size}`);
