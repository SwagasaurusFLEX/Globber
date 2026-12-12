// After a build: point index.html at dist/app.js?v=<hash> and style.css?v=<hash>, so browsers fetch the new files
// instead of cached old ones. Each hash comes from the file's contents, so it only changes when the file does.
// Run by `npm run build`.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";

const dir = new URL(".", import.meta.url);
const hashOf = path => createHash("sha256").update(readFileSync(new URL(path, dir))).digest("hex").slice(0, 10);
const index = new URL("index.html", dir);
let html = readFileSync(index, "utf8");

for (const [path, attr] of [["dist/app.js", "src"], ["style.css", "href"]]) {
  const hash = hashOf(path);
  const re = new RegExp(`${attr}="${path.replace(/[./]/g, "\\$&")}(\\?v=[0-9a-f]+)?"`);
  if (!re.test(html)) throw new Error(`stamp: ${attr}="${path}" not found in index.html`);
  html = html.replace(re, `${attr}="${path}?v=${hash}"`);
  console.log(`stamped index.html -> ${path}?v=${hash}`);
}
writeFileSync(index, html);
