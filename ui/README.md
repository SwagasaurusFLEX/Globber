# Globber UI (devnet)

Built on `@solana/web3.js` v3, so keypairs, address derivation, signing and serialization are async.

Static site: `index.html`, `style.css`, the bundled `dist/app.js` and self-hosted fonts in `fonts/` (OFL,
licenses alongside). Talks to the Globber program on
**devnet only**. It checks the genesis hash at startup and refuses any other cluster.

- `src/chain.js`: addresses, account parsers, instruction builders (ported from `keeper/src/lib.rs`).
- `src/math.js`: the clearing math and the close rule, an exact BigInt port of `crates/globber-math` and
  `programs/globber/src/oracle.rs`. No web3 import, so node tests load it directly. Parity-tested against the
  Rust property tests (below); never approximate anything in it.
- `src/history.js`: one launch's GlobSettled / OrderPlaced / Claimed events from its transaction logs
  (websocket live, plus a resumable walk back to creation), cached in localStorage, and the slot hashes seen
  while a glob was live.
- `src/verify.js`: recomputes past globs from those events (clearing, close flips, fills). Pure.
- `src/glob-ui.js`: markup for the live math panel, the coin flips, the verify view and the glob history.
- `src/chart.js`: the live price chart (curve price after each glob, against time, plus the open glob's
  "if it closed now" step). Pure SVG, no chart library.
- `src/usd.js`: dollars, from Pyth's on-chain SOL/USD account. Display only:
  everything is set and settled in SOL. Without a fresh rate the page shows SOL. Past prices use today's rate, so % changes are in SOL terms.
- `src/app.js`: the page. It connects a wallet over Wallet Standard (Phantom, Solflare, Backpack...),
  lists launches, runs the live launch page, places orders, and handles settle + claim, create,
  graduate and claim vested. The wallet only ever sees raw transaction bytes.
- `test/devnet-e2e.mjs`: devnet smoke test of the same transaction builders, signed by a local keypair.

```
npm install          # @solana/web3.js 3.x + esbuild (dev)
npm run build        # -> dist/app.js (commit it; Railway doesn't build)
npm run watch        # rebuild on save
cd server && npm start      # then open http://127.0.0.1:8137 (same server, CSP and fonts as Railway)
node test/devnet-e2e.mjs ~/globber/keys/devnet-wallet.json   # spends ~1.2 devnet SOL
npm test                                                     # JS math == Rust math, views render
```

## Show the math live, and verify past globs

The launch page has a **THE OPEN GLOB** panel at the bottom: the price if it closed now, one plain sentence, and,
folded under "Show the math", the open glob's totals, the curve, the clearing
(the program's own `clear`, via `src/math.js`), the formula with the current values and which case applies,
and the coin flip of every slot since the minimum length. Updates arrive over the RPC's websocket (Launch
account, the launch's logs, slot ticks); without one the page polls every 2 s. **GLOB HISTORY** shows one bar
per glob; click a bar (or use *Verify a glob* in the sidebar, or `#/launch/<launch>/glob/<id>`) to recompute that
glob and check every field against the chain.

Limits worth knowing:
- Glob accounts close at their last claim, so past globs are checked from the GlobSettled events.
- Close flips need slot hashes, and the SlotHashes sysvar keeps only the last 512 slots (~3.4 min). The page saves
  the hashes it sees while a glob is live; an older glob nobody was watching shows its close as "incomplete"
  (its price and fills still verify).
- The opening glob's close rule is read from the current config.

Parity tests (`npm test`) run a committed slice of the Rust property-test vectors. For all ~230k of them:

```
cd ~/globber && GLOBBER_VECTORS=$PWD/target/math-vectors cargo test -p globber-math --release --test properties
cd ui && npm test        # picks up ../target/math-vectors automatically
```

Devnet check that every glob of a launch matches the chain (same code as the verify view):

```
node test/devnet-verify.mjs run ~/globber/keys/devnet-wallet.json   # new launch traded to graduation, then verified
node test/devnet-verify.mjs check <launch>                          # verify an existing launch
```

RPC: public devnet by default. It rate-limits hard, so glob history loads slowly. To use your own
devnet RPC, click "RPC: … (change)" on HOW IT WORKS (saved in the browser).

Devnet shortcuts, until image hosting is picked:
- The image, banner, description and links are saved only in the creator's browser (localStorage).
- The on-chain metadata URI is empty.

Deploy on Railway: set the service's Root Directory to `/ui` (it was `/ui-mockup`).
