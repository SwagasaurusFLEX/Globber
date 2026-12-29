// Dollars. The program works in SOL; the page shows dollars using Pyth's SOL/USD price, read on-chain over the
// same RPC as everything else (the account has this address on devnet and mainnet). Display only: no
// order, limit or check uses it. Without a fresh rate every helper falls back to SOL.

export const PYTH_SOL_USD = "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE";
export const PYTH_RECEIVER = "rec5EKMGg6MxZYaMdyBfgwp4d5rB9T1VQH5pJv5LtFJ";
const FEED = "ef0d8b6fda2ceba41da15d4095d1da392a0d2f8ed0c6c7bc0f4cfac8c280b56d";
const DISC = "22f123639d7ef4cd"; // PriceUpdateV2
const MAX_AGE_S = 3600;
const hex = b => Array.from(b, x => x.toString(16).padStart(2, "0")).join("");

/** SOL/USD from a PriceUpdateV2 account, or 0 if it's the wrong account, not fully verified, or too old. */
export function parsePyth(data, owner, nowSec) {
  if (owner !== PYTH_RECEIVER || data.length < 101 || hex(data.subarray(0, 8)) !== DISC) return 0;
  if (data[40] !== 1 || hex(data.subarray(41, 73)) !== FEED) return 0; // 1 = fully verified
  const v = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const px = Number(v.getBigInt64(73, true)) * 10 ** v.getInt32(89, true);
  if (nowSec - Number(v.getBigInt64(93, true)) > MAX_AGE_S) return 0;
  return px > 0 && Number.isFinite(px) ? px : 0;
}

let rate = 0;
export const setRate = r => { rate = r; };
export const hasRate = () => rate > 0;

/** Ordinary decimals, never scientific notation: 0.000000529, 0.0123, 4.56, 1,234. */
export function plain(x, sig = 3) {
  if (!(x > 0)) return "0";
  const mag = Math.floor(Math.log10(x));
  if (mag >= 3) return x.toLocaleString("en-US", { maximumFractionDigits: 0 });
  return x.toFixed(mag >= 0 ? 2 : Math.min(20, sig - 1 - mag));
}
/** The price of one token, given in SOL. */
export const priceText = (sol, sig = 3) => !(sol > 0) ? "–" : rate ? "$" + plain(sol * rate, sig) : plain(sol, sig) + " SOL";
/** An amount of SOL: $531, $12.34, $1.25M. */
export function amountText(sol) {
  if (!rate) return (sol > 0 ? plain(sol) : "0") + " SOL";
  const d = sol * rate;
  if (!(d > 0)) return "$0";
  return d >= 1e6 ? "$" + (d >= 1e9 ? (d / 1e9).toFixed(2) + "B" : (d / 1e6).toFixed(2) + "M") : d < 0.01 ? "<$0.01" : "$" + (d >= 1000 ? plain(d) : d.toFixed(2));
}
/** " (≈ $12.34)" next to an exact SOL amount, or nothing without a rate. */
export const approx = sol => (rate && sol > 0 ? ` (≈ ${amountText(sol)})` : "");

/** The SOL figure to show under a dollar one ("8.86 SOL"), or nothing when there is no rate (the figure is SOL then). */
export const solUnder = sol => (rate && sol > 0 ? (sol >= 1000 ? plain(sol) : sol.toFixed(2)) + " SOL" : "");
/** The dollar figure to show under or beside a SOL one ("$529.12"), or nothing without a rate. */
export const usdUnder = sol => (rate && sol > 0 ? amountText(sol) : "");

/**
 * Starting and graduation market cap, in SOL, for a graduation target (SOL) and a price multiple. Same formulas as
 * derive_launch with raise R = target × 1.05; ignores its 0.1% pool margin and integer rounding. Not counting any
 * creator allocation.
 */
export function launchCaps(target, multiple) {
  const start = target * 1.05 * (Math.sqrt(multiple) + 1) / multiple;
  return { start, grad: start * multiple };
}
/** The graduation target (SOL, rounded up to 0.01) that starts a launch at `start` SOL of market cap. */
export const targetFor = (start, multiple) => Math.ceil(start / launchCaps(1, multiple).start * 100) / 100;
