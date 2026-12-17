# Globber UI (devnet)

Built on `@solana/web3.js` v3, so keypairs, address derivation, signing and serialization are async.

Static site: `index.html`, `style.css`, the bundled `dist/app.js` and self-hosted fonts in `fonts/` (Tilt Warp,
Bebas Neue, Inter, JetBrains Mono; OFL, licenses alongside). Talks to the Globber program on
**devnet only**. It checks the genesis hash at startup and refuses any other cluster.

- `src/chain.js`: addresses, account parsers, instruction builders, the clearing math and the close
  oracle (ported from `keeper/src/lib.rs`, `crates/globber-math`, `programs/globber/src/oracle.rs`).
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
```

RPC: public devnet by default. It rate-limits hard, so glob history loads slowly. To use your own
devnet RPC, click "RPC: … (change)" on HOW IT WORKS (saved in the browser).

Devnet shortcuts, until image hosting is picked:
- The image, banner, description and links are saved only in the creator's browser (localStorage).
- The on-chain metadata URI is empty.

Deploy on Railway: set the service's Root Directory to `/ui` (it was `/ui-mockup`).
