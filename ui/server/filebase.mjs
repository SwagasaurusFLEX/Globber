// Filebase (IPFS) through its S3 API: a bucket on the IPFS network pins every object it holds, and the upload's
// response carries the file's CID. Deleting the object unpins it, and the account's own (restricted) gateway stops
// serving it. No SDK: requests are signed with AWS Signature V4 using node:crypto.
//
// Env:
//   FILEBASE_KEY, FILEBASE_SECRET  the account's S3 access key (20 chars) and secret (40 chars)
//   FILEBASE_BUCKET                the IPFS bucket, e.g. globber-images
//   FILEBASE_GATEWAY               the account's gateway host, e.g. surviving-silver-krill.myfilebase.com

import { createHash, createHmac } from "node:crypto";

const ENDPOINT = "s3.filebase.com", REGION = "us-east-1";
const sha256 = d => createHash("sha256").update(d).digest("hex");
const hmac = (k, d) => createHmac("sha256", k).update(d).digest();
// RFC 3986 encoding, as SigV4 wants it (encodeURIComponent leaves !'()* alone).
const enc = s => encodeURIComponent(s).replace(/[!'()*]/g, c => "%" + c.charCodeAt(0).toString(16).toUpperCase());

/** The Filebase settings from the environment, or null when uploads are not configured. Throws if half-set. */
export function fromEnv(env = process.env) {
  const { FILEBASE_KEY: key, FILEBASE_SECRET: secret, FILEBASE_BUCKET: bucket, FILEBASE_GATEWAY: gw } = env;
  if (!key && !secret && !bucket && !gw) return null;
  if (!key || !secret || !bucket || !gw) throw new Error("set all four: FILEBASE_KEY, FILEBASE_SECRET, FILEBASE_BUCKET, FILEBASE_GATEWAY");
  const gateway = gw.trim().replace(/^https?:\/\//, "").replace(/\/+$/, "");
  if (!/^[a-z0-9-]+\.myfilebase\.com$/.test(gateway)) throw new Error("FILEBASE_GATEWAY should look like name.myfilebase.com");
  return client({ key: key.trim(), secret: secret.trim(), bucket: bucket.trim(), gateway });
}

export function client({ key, secret, bucket, gateway }) {
  /** One signed S3 request. `path` is the object key ("" for the bucket); `query` an object of strings. */
  async function s3(method, path, { body = Buffer.alloc(0), type, query = {}, timeout = 30_000 } = {}) {
    const now = new Date().toISOString().replace(/[-:]|\.\d{3}/g, ""); // 20251213T120000Z
    const day = now.slice(0, 8), scope = `${day}/${REGION}/s3/aws4_request`;
    const uri = "/" + [bucket, ...(path ? path.split("/") : [])].map(enc).join("/");
    const qs = Object.keys(query).sort().map(k => `${enc(k)}=${enc(query[k])}`).join("&");
    const hash = sha256(body);
    const headers = { host: ENDPOINT, "x-amz-content-sha256": hash, "x-amz-date": now, ...(type && { "content-type": type }) };
    const names = Object.keys(headers).sort();
    const canonical = [method, uri, qs, names.map(n => `${n}:${headers[n]}\n`).join(""), names.join(";"), hash].join("\n");
    const toSign = ["AWS4-HMAC-SHA256", now, scope, sha256(canonical)].join("\n");
    const k = ["s3", "aws4_request"].reduce(hmac, hmac(hmac("AWS4" + secret, day), REGION));
    headers.authorization = `AWS4-HMAC-SHA256 Credential=${key}/${scope}, SignedHeaders=${names.join(";")}, Signature=${hmac(k, toSign).toString("hex")}`;
    delete headers.host;
    const go = () => fetch(`https://${ENDPOINT}${uri}${qs ? "?" + qs : ""}`, {
      method, headers, body: method === "PUT" ? body : undefined, signal: AbortSignal.timeout(timeout),
    });
    // One retry on a network failure (seen once in testing: "fetch failed"), not on an HTTP error. Every request
    // here is safe to repeat: the PUT writes the same bytes to the same name.
    let r;
    try { r = await go(); } catch (e) { if (e.name === "TimeoutError") throw e; await new Promise(s => setTimeout(s, 500)); r = await go(); }
    if (!r.ok) {
      const t = await r.text().catch(() => "");
      throw new Error(`filebase ${method} ${path || "/"}: ${r.status} ${(/<Code>([^<]+)/.exec(t) || [])[1] || t.slice(0, 120)}`);
    }
    return r;
  }

  const link = cid => `https://${gateway}/ipfs/${cid}`;

  return {
    bucket, gateway, link,
    /** Store bytes under a name derived from their SHA-256 (same file, same object). Returns { key, cid, url }. */
    async put(data, type, ext) {
      const objKey = `${sha256(data)}.${ext}`;
      const r = await s3("PUT", objKey, { body: data, type });
      const cid = r.headers.get("x-amz-meta-cid");
      if (!cid) throw new Error("filebase returned no CID (is the bucket on the IPFS network?)");
      return { key: objKey, cid, url: link(cid) };
    },
    /** The CID of a stored object, or null if it isn't there. */
    async cidOf(objKey) {
      try { return (await s3("HEAD", objKey)).headers.get("x-amz-meta-cid"); }
      catch (e) { if (/: 404\b/.test(e.message)) return null; throw e; }
    },
    async get(objKey) { return Buffer.from(await (await s3("GET", objKey)).arrayBuffer()); },
    async remove(objKey) { await s3("DELETE", objKey); },
    /** Every object key in the bucket. */
    async keys() {
      const out = []; let token;
      do {
        const xml = await (await s3("GET", "", { query: { "list-type": "2", ...(token && { "continuation-token": token }) } })).text();
        for (const m of xml.matchAll(/<Key>([^<]+)<\/Key>/g)) out.push(m[1]);
        token = /<IsTruncated>true<\/IsTruncated>/.test(xml) ? (/<NextContinuationToken>([^<]+)</.exec(xml) || [])[1] : null;
      } while (token);
      return out;
    },
  };
}
