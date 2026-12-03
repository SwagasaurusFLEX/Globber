# Globber — Specification v0.2

Status: **v0.1 reviewed by David; v0.2 incorporates his decisions** (handoff section "Decisions after SPEC.md v0.1").
The clearing-math crate (deliverable 2, `crates/globber-math`) implements section 6 and is **compiled and tested**:
20 tests, about 230,000 random globs and 300 simulated launches. The on-chain program (deliverable 3, minus graduation) is
**compiled and tested in LiteSVM**, including graduation into the real Raydium CPMM program (deliverable 4).
Nothing is deployed.
Date: 2026-12-03. Author: Claude Code for Ooze Labs. Owner: David.

Sections 1–2 are plain language. Sections 3 onward are the engineering spec. Section 12 records the resolved
decisions and the few small calls made while writing v0.2.

**What changed from v0.1:**
- Optional per-glob price band (6.7).
- Per-order max/min price (6.8).
- Automatic delivery by a claim-keeper (5.1).
- No hidden orders (T1 accepted).
- Slot-hash randomness only, no VRF or bucket layout (7).
- An "Ooze beacon" as a future randomness source (7.5).
- A new threat row for the race between globs (T14).
- The never-bonds case (8.4).
- A native-SOL quote vault (9).
- A devnet-only wallet (13).

---

## 1. What Globber is

Globber is a Solana token launchpad. Like pump.fun, a new coin first trades against a **bonding curve** (a formula
that sets the price from how much has been bought), and once enough quote (SOL) has been raised it **graduates** to a
normal AMM pool with locked liquidity.

The difference: on Globber, the curve phase runs as **frequent batch auctions**. Orders are not filled one by one.
They are collected for a short, unpredictable window of a few slots (about 1–2 seconds), then filled **all together at
one price**. That window and its orders are called a **glob**.

Same glob, same price. Whether your order landed first or last inside a glob changes nothing, so there is nothing to
gain by paying for position: no reason for priority-fee wars, Jito tips, or bundlers racing to be first in the block.

### 1.1 What a batch auction is

A continuous market fills each order the moment it arrives. On a bonding curve that means every buy pushes the price
up for the next buyer, so the earliest buyer gets the best price and the earliest seller gets the best exit. Speed is
worth money, so people pay for it.

A batch auction waits, collects everyone who wants to trade during a window, and then finds **one price** that works
for the whole group. Buyers and sellers inside the batch are matched against each other first. Only the leftover
imbalance (the *net* flow) moves the curve. Everyone gets the same price.

### 1.2 Worked example

The curve holds 100 SOL and 1,000M tokens of (virtual) reserves. The current price is 0.1 SOL per million tokens.
During one glob these orders arrive, in some order nobody controls:

| Who   | Order                  |
|-------|------------------------|
| Alice | buy with 5 SOL         |
| Bob   | buy with 3 SOL         |
| Carol | buy with 2 SOL         |
| Dan   | sell 20M tokens        |

Totals: buys B = 10 SOL, sells S = 20M tokens. Globber's clearing price (derived in section 6) is

```
p = (100 + 10) / (1000 + 20) = 0.107843 SOL per million tokens
```

| Who   | Gets on Globber | Range on a normal curve, depending on position |
|-------|-----------------|------------------------------------------------|
| Alice | 46.36M tokens   | 43.29M (last) to 49.50M (best position)        |
| Bob   | 27.82M tokens   |                                                |
| Carol | 18.55M tokens   |                                                |
| Dan   | 2.157 SOL       | 1.961 SOL (first) to 2.368 SOL (last)          |

Dan's 20M tokens cancel part of the buying. The curve only absorbs the net: it takes in 7.843 SOL and pays out
72.73M tokens, ending at 107.843 SOL / 927.27M tokens. The product of the reserves is unchanged
(107.843 × 927.27 = 100,000), so the curve moved exactly as if one net buy of 7.843 SOL had happened.

On a normal curve Alice's result swings by about 14% depending on where she lands. On Globber it does not depend on
position at all.

### 1.3 Where batch auctions are already used (verified 2026-12-02)

- **Stock exchanges.** NYSE runs an opening auction at 9:30 ET and a closing auction at 4:00 ET
  ([NYSE trading info](https://www.nyse.com/markets/nyse/trading-info)). Orders are collected and crossed at a
  single price. *(The NYSE page lists the auctions. The single-price detail is standard market-structure knowledge
  that I did not confirm on that page.)*
- **Budish, Cramton & Shim (2015)**, "The High-Frequency Trading Arms Race: Frequent Batch Auctions as a Market Design
  Response", *Quarterly Journal of Economics* 130(4):1547–1621. Proposes treating time as discrete and running
  uniform-price double auctions every ~100 ms to end the latency arms race. This is the academic basis for Globber.
- **CoW Protocol (Ethereum).** Collects intents off-chain and auctions batches to solvers. Orders on the same
  directed pair in one auction settle at a uniform price
  ([docs](https://docs.cow.fi/cow-protocol/concepts/introduction/fair-combinatorial-auction)).
- **Penumbra.** "All swaps in each block are executed in a single batch." Current inputs are public. Sealed-bid
  batches are listed as a future upgrade ([protocol spec](https://protocol.penumbra.zone/main/dex/swap.html)).
- **Uniswap Continuous Clearing Auction (EVM, Nov 2025).** A token *sale* that clears once per block at a single
  price, then seeds a Uniswap v4 pool ([blog](https://blog.uniswap.org/continuous-clearing-auctions)). It sells a
  fixed supply schedule, not a two-sided curve, and trading after the sale is continuous.
- **Sorella Angstrom (Ethereum, Uniswap v4 hook).** Settles each block's protected-pool orders at a uniform clearing
  price via a staked off-chain node network. *(Secondary sources only. Its docs site did not resolve.)*
- **Meteora Alpha Vault (Solana).** Users deposit before launch. The vault buys during a protected pre-activation
  window, then public trading is continuous
  ([docs](https://docs.meteora.ag/helper-products/alpha-vault/what-is-alpha-vault)). Batching covers **launch only**.
- **Metaplex Genesis Uniform Price Auction (Solana).** One auction window and one clearing price, then allocation
  ([docs](https://www.metaplex.com/docs/smart-contracts/genesis/uniform-price-auction)). Also **launch only**.
- **Kinetic SUPA (Solana).** The closest relative. A constant-product AMM that clears all trades in each slot at one
  price. Its whitepaper (Oct 23, 2025) derives the same quadratic Globber uses (section 6). The first transaction
  after a slot commits the batch, and permissionless cranks settle orders in chunks
  ([docs](https://docs.kinetic.xyz/liquidity/supa-amm), whitepaper at kinetic.xyz/supa/whitepaper.pdf). It is a
  **general AMM pool** (SOL/USDC, SOL/USD1), not a launchpad. Its docs list those pools under "What's Next", so I
  could not confirm it is live.

### 1.4 Does any Solana launchpad already batch every trade? (honest answer)

I found **none**. Searches covered pump.fun, Raydium LaunchLab, Meteora DBC and Alpha Vault, Metaplex Genesis,
Heaven, Jupiter Studio, Orca Wavebreak, Steady, Kinetic and general "batch auction launchpad" queries.

- Existing Solana anti-sniper tools are decaying sniper taxes (Heaven, Jupiter Studio), CAPTCHAs (Orca Wavebreak), or
  launch-only batching (Alpha Vault, Genesis).
- Per-slot uniform-price clearing on Solana exists (SUPA), but for ordinary AMM pools, not a launch curve.

Globber's combination is novel as far as I can find: glob-by-glob uniform clearing on a bonding curve for the
**entire** curve phase, with random-length globs and lazy settlement with no crank. Search is never exhaustive, and
a private or very new project could exist.

### 1.5 Comparison: Steady (steadypad.fun), the inspiration

Steady ([how it works](https://steadypad.fun/how-it-works)) runs on Raydium LaunchLab with an almost flat curve. The
last curve price is at most 1.01× the first ("Until bonding, nobody gets in cheaper"). Creators choose a 25, 50 or
140 SOL target, may reserve up to 20% supply (locked, unlocking 30 days after bonding over 90 days), and the token
moves to a locked Raydium pool at bonding. Its 2% trade fee mostly buys back and burns tokens.

| | pump.fun | Steady | Globber |
|---|---|---|---|
| Curve, first-to-last price | ~14.7× | ≤1.01× | gentle, launch parameter (default 3×) |
| Does order position matter? | a lot | barely, because the price barely moves | **no**, by construction |
| Does the price respond to demand? | yes, steeply | almost not | yes, one step per glob |
| Pool depth at graduation (share of supply) | ~21% | ~50% | ~37% at 3× |
| Fee use | protocol + creator | buyback & burn | one flat fee to ops. No buybacks, no creator volume fee |

Steady removes the speed advantage by making the curve flat, which also removes price discovery. A coin with real
demand sells out at nearly the same price as one with none. Globber keeps a rising curve and removes the speed
advantage by batching instead. Steady's pool-depth figure (~50% at 1.01×) matches Globber's general formula in
section 6.9, which is a useful cross-check.

### 1.6 Why not batch only the launch?

If only the launch is batched, the race moves to the first slot after it. The first seller gets the best exit and the
first buyer the lowest price. Alpha Vault and Genesis have this property. Globber batches every trade until
graduation. After graduation, trading on the AMM is continuous and outside Globber's control (threat T3).

---

## 2. Lifecycle at a glance

```
create_launch ──► opening glob ──► glob, glob, glob ... ──► graduation glob ──► graduate ──► AMM pool (continuous, locked LP)
                  (longer, so everyone       │                (partial fill +       (permissionless)
                   can see the launch)       │                 refunds)
                                             └─ each glob: collect orders ▸ random close ▸ one price ▸ users claim
```

1. **Create.** The creator creates the token and the launch. They get no buy in the same transaction. If they want
   supply, they place an order in the opening glob like anyone else, or take an optional, publicly visible, vested
   allocation.
2. **Place order.** Buy = deposit SOL into escrow. Sell = deposit tokens into escrow. Nothing fills yet. Optionally
   set a max price (buy) or min price (sell). The order is rejected if the glob is already past it.
3. **Close.** A glob closes at a slot nobody can know in advance (section 7).
4. **Settle.** The first instruction that touches the launch after the close computes the glob's single clearing
   price. A permissionless `settle_glob` exists so nobody ever waits on someone else trading.
5. **Delivery (automatic).** Ooze Labs' claim-keeper delivers every order's tokens or SOL, plus any refund, to the
   owner's own wallet a moment after the glob settles. If the keeper is down, your next order delivers your previous
   one, or you can press "claim" yourself. To users it feels like pump.fun with a 1–2 second delay.
6. **Graduate.** When real quote raised reaches the target, the crossing glob is partially filled, the reserves move
   into an AMM pool, and the LP tokens are burned (section 8). After that, trading is on Raydium: instant, nothing to
   claim. Any curve orders not yet delivered still get delivered.
7. **If it never bonds,** nothing breaks. The curve keeps trading in globs indefinitely, and holders can always sell
   back into it (section 8.4).

---

## 3. Parameters

### 3.1 Global config (one account, admin-controlled)

| Field | Meaning | Proposed default |
|---|---|---|
| `admin` | can change config for **future** launches only | David's key (later a multisig) |
| `ops_account` | receives the flat fee | Ooze Labs ops wallet |
| `fee_bps` | flat fee, both sides | 50 (0.5%) |
| `allowed_quote_mints` | quote assets a launch may use | [wSOL] |
| `min/max_price_multiple_bps` | bounds on curve slope M | 15000–60000 (1.5×–6×) |
| `glob_min_slots / glob_max_slots` | glob length bounds | 2 / 6 |
| `close_prob_q` (u64 threshold) | per-slot close probability once past min | 2^63 (q = 1/2) |
| `opening_glob_slots` | minimum length of a launch's first glob | 25 (~10 s) |
| `min_order_quote / min_order_base` | dust floor | 0.001 SOL / equivalent |
| `max_creator_alloc_bps` | cap on creator allocation | 1000 (10%) |
| `min/max_band_bps` | allowed range when a creator turns the price band on | 200–5000 (2%–50%) |

The program copies every relevant value into the `Launch` at creation. Changing the config never changes an
existing launch.

### 3.2 Launch parameters (creator's choice, within bounds)

| Field | Meaning |
|---|---|
| `quote_mint` | must be in `allowed_quote_mints` (SOL as wSOL in v1) |
| `total_supply` N | default 1,000,000,000 × 10^6 base units |
| `graduation_target` G | real quote to raise, e.g. 85 SOL |
| `price_multiple` M | last curve price ÷ first curve price |
| `creator_alloc_bps` c | 0 to the cap, vested |
| `vest_cliff_slots`, `vest_duration_slots` | measured **from graduation** |
| `band_bps` β | per-glob price band. **0 = off (default).** Otherwise within config bounds. The UI suggests 1000 (10%) |
| name, symbol, uri | metadata |

### 3.3 Derived curve parameters

The curve is constant product with virtual reserves: `Q · T = k`. Q is virtual quote and T is virtual base. Price is
Q/T. Real quote raised R = Q − Q0. Graduation happens when Q reaches C = Q0 + G.

Along a constant-product curve, T = k/Q, so price = Q²/k. The price ratio between start and graduation is
M = ((Q0+G)/Q0)². That gives

```
Q0        = G / (√M − 1)
T_end     = T0 / √M                         (virtual base left at graduation)
sold      = T0 − T_end = T0 (1 − 1/√M)      (tokens bought from curve, net)
pool_base = G · T_end / C = T0 (1 − 1/√M)/√M (tokens paired with G in the AMM at the same price)
sold + pool_base = T0 (1 − 1/M)  ⇒  T0 = N(1 − c) / (1 − 1/M)
```

Example, N = 1B tokens, c = 0, G = 85 SOL, M = 3:

| Quantity | Value |
|---|---|
| Q0 (virtual quote) | 116.11 SOL |
| T0 (virtual base) | 1.5B |
| Sold on curve | 634.0M (63.4%) |
| Paired in AMM pool | 366.0M (36.6%) |
| Start price | 77.4 SOL per billion |
| Graduation price | 232.2 SOL per billion (3×) |

pump.fun's 30 SOL virtual / ~85 SOL raised gives M = (115/30)² ≈ 14.7, which matches Steady's "up to 14.7×" figure.
The real token amounts minted into each vault are given in section 8.3 so rounding can never short a vault.

---

## 4. Accounts

All PDAs are derived from the `globber` program ID. Sizes and rent are estimates at current default rent
(about 6,960 lamports per byte including 128 bytes of overhead). They will be confirmed on localnet.

### 4.1 `GlobalConfig` — seeds `["config"]`
Section 3.1 fields. About 400 bytes.

### 4.2 `Launch` — seeds `["launch", mint]`
| Field | Notes |
|---|---|
| mint, quote_mint, creator | |
| params snapshot | fee_bps, band_bps, glob bounds, q, opening slots, G, M, Q0, T0, C, min orders |
| `virtual_quote` Q, `virtual_base` T | current curve state (u64) |
| `status` | `Curve`, `Graduating`, `Graduated` |
| `current_glob_id`, `current_glob_open_slot` | |
| `last_settled_glob_id` | |
| `created_slot`, `graduated_slot` | |
| `fees_accrued`, `fees_reserved` | fee-vault bookkeeping: fees earned and sweepable, and buy fees that may still be refunded |
| `creator_alloc`, `creator_claimed` | vesting state |
| vault addresses, bumps | |

About 350 bytes, roughly 0.0033 SOL rent, paid by the creator.

### 4.3 `Glob` — seeds `["glob", launch, glob_id_le]`
| Field | Notes |
|---|---|
| `glob_id`, `open_slot`, `close_slot` | `close_slot` is recorded at settle (0 = closed by max length, exact slot not needed) |
| `total_buy_quote` B, `total_sell_base` S | u64, checked adds |
| `buy_fee_total` | fees escrowed with buys |
| `order_count`, `unclaimed_count` | |
| `settled`, `graduates`, `band_capped` | `graduates` = this glob crossed the graduation target |
| `price_num` Pn, `price_den` Pd | u128. The clearing price is Pn/Pd quote per base unit |
| `effective_buy` B_e, `effective_sell` S_e | equal B and S unless a cap applied (6.7) |
| `opener` | payer of this account's rent, refunded when it closes |

About 200 bytes, roughly 0.0023 SOL rent.

**Change from the handoff's suggested ring buffer, with justification.** A fixed ring of recent globs must either
overwrite globs that still have unclaimed orders, which strands those claims, or stop the launch until stragglers
claim, which lets one user freeze trading by never claiming. Instead each glob is its own PDA. The first order in a
glob pays its rent. The last claim closes it and refunds the opener. Storage stays bounded by live, unclaimed globs,
and nobody can freeze trading.

### 4.4 `Order` — seeds `["order", launch, glob_id_le, owner]`
| Field | Notes |
|---|---|
| owner, glob_id, side (Buy/Sell) | One order per user per glob. Top-ups on the same side add to it. The opposite side in the same glob is rejected because it is pointless at one price. |
| `amount` | quote for buys (net of fee), base for sells |
| `fee_paid` | buys only |

A limit price is checked at placement only and is not stored (6.8).

About 100 bytes, roughly 0.0016 SOL rent, paid by the user and **refunded at claim** when the account closes.

### 4.5 Vaults (token accounts owned by the launch PDA)
- `quote_vault` (the **trading vault**): curve real reserves, buy escrow, seller proceeds owed and buyer refunds owed.
  **It never holds fees.** For SOL launches this is a
  program-owned PDA holding **native lamports**, the way pump.fun holds SOL, so buyers pay and sellers receive plain
  SOL with no wSOL wrapping (section 9). For any other quote mint it is an SPL token account.
- `base_vault`: curve-sale tokens plus sell escrow plus buyer claims owed.
- `pool_reserve_vault`: tokens reserved for the AMM pool. Untouchable until `graduate`. Its token authority is the
  **pool authority**, a system-owned PDA with no data (`["pool_authority", launch]`) that acts as the Raydium pool
  creator at graduation (8.2). Only `graduate` signs for it.
- `vesting_vault`: creator allocation. Untouchable until graduation.
- `fee_vault`: a **separate** program-owned SOL vault holding only fees. Fees move into it the moment they are
  charged:
  - buy fees at placement, paid by the buyer straight into the fee vault;
  - sell fees at claim, moved from the trading vault into the fee vault.
- Fee bookkeeping: `fee_vault` balance above rent = `fees_accrued` + `fees_reserved`.
  - `fees_reserved` is buy fees that may still be refunded: those in the open glob, and the unfilled share in a capped
    glob until its buyers claim. When a glob's last order is claimed, its leftover reserve is released to
    `fees_accrued`.
  - `sweep_fees` moves `fees_accrued` to the ops account. That is the fee vault's whole balance, except buy fees still
    owed back to buyers. It never touches the trading vault.
- No vault ever pays out below its own rent-exempt minimum.

Keeping pool and vesting tokens in separate vaults is what makes the solvency proof in section 6.6 work.

---

## 5. Instructions

Every instruction that takes a `Launch` first runs **`advance()`**:

```
advance(launch, now_slot):
    if current glob exists and is closed at now_slot (section 7) and not settled:
        settle it (section 6), possibly setting status = Graduating
```

This is the lazy settlement. Whoever touches the launch first after a close pays the small, constant settlement cost.

| Instruction | Who | What |
|---|---|---|
| `initialize_config` / `update_config` | admin | set global config. Affects future launches only |
| `create_launch(params)` | anyone (the creator) | Validates params against config and derives Q0, T0 and vault amounts. Creates the mint with **mint authority revoked after minting N** and no freeze authority. Writes metadata. Funds the vaults. Sets the opening glob to start at the creation slot with length ≥ `opening_glob_slots`. **Does not accept an order.** |
| `place_order(glob_id, side, amount, limit?)` | anyone | `advance()`. Rejects if status ≠ Curve. Rejects if `glob_id` ≠ the current open glob (stale tag means "retry", D11). Opens a new glob if the previous one closed. If `limit` is set, rejects when the indicative clearing price is past it (6.8). Escrows the funds: for buys, amount + fee, with the fee recorded. Creates the buyer's token account if missing, paid by the buyer, so delivery never has to. Adds to the glob totals and creates or tops up the `Order`. Enforces the minimum order size. **Previous-order fallback (5.1):** the client puts a `claim` for the caller's previous unclaimed order in front of `place_order` in the **same transaction**. One signature, and it is atomic. This avoids extra optional accounts and duplicate-account hazards inside `place_order`. |
| `settle_glob(glob_id)` | anyone | `advance()` only. Lets a keeper or claimant settle without trading. |
| `claim(glob_id, owner)` | **anyone** (normally the claim-keeper) | `advance()`. Requires the glob settled. Pays the fill and refund (section 6.5) **only to `owner`'s own wallet and token account**. The program checks both. Closes the `Order` (rent to owner) and decrements `unclaimed_count`. If zero, closes the `Glob` (rent to opener). Several claims fit in one transaction. |
| `graduate` | anyone | Requires status = Graduating. Creates the AMM pool by CPI with the real quote (minus pool-creation costs) and the computed pool base. Burns LP tokens. Burns any unneeded pool-reserve tokens. Sets status = Graduated. Outstanding claims keep working. |
| `claim_vested` | creator | Nothing until `graduated_slot` + cliff, then linear over `vest_duration_slots` (10). Fails before graduation. |
| `sweep_fees` | anyone | Moves `fees_accrued` to `ops_account`. |

**No `cancel_order`** (decided, D3). A cancel while the glob is open is a free option. Place early, watch the
totals, cancel if they look bad. That is exactly the last-look game Globber exists to remove.

### 5.1 Automatic delivery: the claim-keeper

Your price isn't known until your glob closes, so the tokens can't be handed over in the transaction that places the
order. Delivery is a second step, and users should never have to do it.

- **Ooze Labs claim-keeper (default path).** An off-chain service watches every active launch. As soon as a glob
  closes it sends `settle_glob`, then `claim` for every order in that glob, batched several per transaction. It pays
  only transaction fees, about 5,000 lamports per signature shared across the batch. The 0.5% fee covers it easily.
- **The keeper can't steal.** `claim` pays only to the order owner's own wallet and token account, enforced
  on-chain. The keeper never holds user funds or keys. It needs only a small hot wallet for transaction fees.
- **Anyone can run a keeper.** `claim` and `settle_glob` are permissionless. If Ooze Labs' keeper stops, any third
  party or the web UI can do the same job.
- **Fallback 1:** a user's next `place_order` on the same launch claims their previous order inline.
- **Fallback 2:** a "claim" button in the UI calls `claim` directly.
- **Target:** tokens land about 1–2 slots after the glob closes, so 1–3 seconds after placing in the typical case.
- **After graduation** there are no new orders. The keeper delivers any curve orders still outstanding, then has
  nothing left to do for that launch.

---

## 6. Clearing math

### 6.1 Notation
- Q, T > 0: virtual quote and base reserves before the glob. k = Q·T.
- B ≥ 0: total quote from buyers (net of fee). S ≥ 0: total base from sellers. Not both zero.
- p > 0: clearing price, quote per base unit.
- Uniform fills: every buyer gets (their quote)/p base. Every seller gets (their base)·p quote.

### 6.2 The requirement and the quadratic
In aggregate, buyers receive B/p base and sellers receive S·p quote. The curve supplies only the difference. It takes
in B − S·p quote and S − B/p base (either can be negative, meaning the curve pays out). It must stay on its invariant:

```
(Q + B − S·p)(T + S − B/p) = Q·T                                    (1)
```

Multiplying by p and expanding gives

```
S(T+S)·p² − (T·B + S·Q + 2·S·B)·p + B(Q+B) = 0                     (2)
```

with roots **p = B/S** and **p = (Q+B)/(T+S)**. Check: the product of the roots is B(Q+B)/(S(T+S)) = c/a, and the
sum is B/S + (Q+B)/(T+S) = (B(T+S) + S(Q+B))/(S(T+S)) = −b/a. This matches the SUPA whitepaper's result with
X = base, Y = quote.

### 6.3 Which root, and uniqueness (the theorem)

**Definition.** The clearing price is

```
p* = (Q + B) / (T + S)
```

**Theorem 1 (existence and uniqueness).** p* is the unique price at which (a) all fills are uniform and (b) the curve's
own net trade is an ordinary constant-product swap at that same average price.

*Proof.*

- Buy-dominant: the curve pays out ΔT > 0 base and receives ΔQ quote. A constant-product swap paying out ΔT costs
  ΔQ = Q·ΔT/(T − ΔT), so the curve's average price is Q/(T − ΔT). Uniformity requires ΔT = B/p − S. Setting
  p = Q/(T − ΔT) gives p(T − B/p + S) = Q, so **p(T + S) = Q + B**.
- Sell-dominant: the curve takes in ΔT' = S − B/p base and its average price is Q/(T + ΔT'). This gives
  p(T + S − B/p) = Q, the **same linear equation**.
- The equation is linear in p with positive coefficient T + S, so its solution is unique, and it is positive because
  Q + B > 0.

Existence: p* always exists. Substituting it into (1):

```
Q + B − S·p* = (Q+B)·T/(T+S)    and    T + S − B/p* = (T+S)·Q/(Q+B)
```

Their product is Q·T. ∎

**Why the other root (B/S) is rejected.** At p = B/S buyers get exactly S and sellers get exactly B. This is pure
barter and the curve does not move. It ignores the curve: one sell of a single base unit against 10 SOL of buys would
"clear" at 10 SOL per unit. That would let a tiny counter-order set any price. It is undefined when S = 0. It agrees
with p* only when B/Q = S/T, the genuinely balanced case, where both roots equal Q/T. So "balanced" means balanced
**at the curve's price**.

### 6.4 Properties (each is a unit or property test in deliverable 2)

- **P1 Direction.** The glob is buy-dominant iff B·T > S·Q, sell-dominant iff B·T < S·Q, and balanced iff equal.
  (Expand B/p* > S.)
- **P2 Reduces to the normal curve.** With S = 0, buyers get B·T/(Q+B), exactly a standard constant-product buy. With
  B = 0, sellers get S·Q/(T+S), exactly a standard sell. A lone order on Globber pays what it would pay on pump.fun's
  math.
- **P3 Post-state.** Q' = (Q+B)·T/(T+S) and T' = (T+S)·Q/(Q+B). Q'·T' = Q·T.
- **P4 Fair midpoint.** p*² = (Q/T)·(Q'/T'). The clearing price is the geometric mean of the curve price before and
  after the glob, so it always lies between them.
- **P5 Matched flow is free.** If B/Q = S/T the curve does not move at all.
- **P6 Netting helps both sides.** p* ≤ (Q+B)/T, so buyers do at least as well as if the buy side traded alone.
  p* ≥ Q/(T+S), so sellers do at least as well as if the sell side traded alone.
- **P7 Order independence.** p*, Q' and T' depend only on Q, T and the sums B and S. Integer addition is commutative
  and exact (checked u64), so any permutation of a glob's orders gives bit-identical totals. Each order's fill
  (section 6.5) depends only on its own amount and the glob's stored constants. **Therefore any permutation of
  placement order, and any order of claiming, gives identical fills.** Deliverable 2 tests this by shuffling orders
  and claim sequences and comparing every output exactly. A Python model of these integer rules passed this on
  20,000 random globs while preparing this spec.
- **P8 Splitting gains nothing.** For per-order floors, ⌊a·x⌋ + ⌊b·x⌋ ≤ ⌊(a+b)·x⌋. Splitting an order across wallets
  can only lose up to one base unit per piece. Uniform price plus pro-rata fills makes sybils pointless.

### 6.5 Integer arithmetic (all rounding favors the pool)

All amounts are u64 base units. Intermediates are u128. The one capped-glob product that can exceed u128 uses a
256-bit multiply-divide (decision D15).

B_e ≤ B and S_e ≤ S are the effective (filled) totals. They equal B and S unless a cap applies (6.7).

```
Pn = Q + B_e                    Pd = T + S_e                     (u128, stored in Glob)
TB = ⌊B_e · Pd / Pn⌋            tokens owed to all buyers
QS = ⌊S_e · Pn / Pd⌋            quote owed to all sellers
Q' = Q + B_e − QS               T' = T + S_e − TB                (new curve state)

buyer i:   tokens_i     = ⌊b_i · B_e · Pd / (B · Pn)⌋            (= ⌊b_i · Pd / Pn⌋ when B_e = B)
           refund_i     = ⌊b_i · (B − B_e) / B⌋                   quote back
           fee_refund_i = ⌊fee_i · (B − B_e) / B⌋
seller j:  gross_j      = ⌊s_j · S_e · Pn / (S · Pd)⌋            (= ⌊s_j · Pn / Pd⌋ when S_e = S)
           fee_j        = ⌈gross_j · fee_bps / 10000⌉ ;  quote_j = gross_j − fee_j
           refund_j     = ⌊s_j · (S − S_e) / S⌋                   tokens back
```

One formula covers capped and uncapped globs. Each payout is the floor of its exact share.

**Lemma 1 (curve never loses value).** Q'·T' ≥ Q·T.
*Proof.* QS ≤ S·Pn/Pd and TB ≤ B·Pd/Pn, so Q' and T' are each ≥ their exact values (both positive). By P3 the
product of the exact values is Q·T. ∎

**Lemma 2 (claims never exceed what the glob owes).** Σ tokens_i ≤ TB, Σ gross_j ≤ QS,
Σ refund_i ≤ B − B_e and Σ refund_j ≤ S − S_e.
*Proof.* The exact shares sum to the exact totals, and Σ⌊x_i⌋ ≤ ⌊Σ x_i⌋. ∎

Rounding leftovers (dust) are at most one unit per order. They stay in the vault as surplus. They are never paid to
anyone, so they cannot create value.

### 6.6 Conservation and solvency

Fees aside, settlement moves value only between the glob's escrow and the curve's accounting:

- **Quote.** Before settle, the vault holds real reserves R = Q − Q0 plus B escrowed. After settle the liabilities
  are R' = Q' − Q0, plus seller claims Σ gross_j, plus buyer refunds Σ refund_i. That is at most
  (Q − Q0) + B_e − QS + QS + (B − B_e) = R + B. Assets ≥ liabilities, with equality up to dust. Fees never enter
  this vault's accounting. They live in the separate fee vault.

The on-chain tests check both vaults to the lamport after every transaction:
- the trading vault equals curve reserves + open buy escrow + seller proceeds owed + buyer refunds owed + rounding
  dust;
- the fee vault equals fees charged − fees refunded − fees swept.

The expected values come from an independent model.
- **Base.** Symmetric, using TB and the seller refunds.

**Lemma 3 (the curve never owes quote it doesn't hold).** At every point R = Q − Q0 ≥ 0.

*Proof.* Before graduation, every base unit that can be sold into the curve was previously paid out by the curve.
The pool reserve and creator vesting are locked in separate vaults until graduation. So S ≤ T0 − T, which gives
T' ≤ T + S ≤ T0. By Lemma 1, Q'·T' ≥ Q0·T0, so Q' ≥ Q0·T0/T' ≥ Q0. ∎

This is why **creator vesting must not unlock before graduation**. It is required for correctness, not just a
preference. If unlocked creator tokens could be sold into the curve, they could drain buyers' SOL.

**Base vault sufficiency.** Total base ever paid out by the curve is T0 − T'. Since Q' ≤ C (section 6.7) and
Q'T' ≥ k0, T' ≥ k0/C. The curve-sale vault is funded with T0 − ⌊k0/C⌋, which covers it.

### 6.7 Capped globs: the price band and the graduation target

Two caps can stop a glob from filling in full. Both use the same mechanism: one side fills **pro-rata** up to an
effective total, the rest is refunded, and everyone in the glob still gets the same price and the same fill
fraction. Both caps are linear in the capped total, so each has a closed form. Both depend only on the glob totals,
so order independence (P7) is unaffected.

**The price band (optional, `band_bps` = β, off when 0).** Let P0 = Q/T be the curve price when the glob opened. The
previous glob is always settled before the next one opens, so the curve doesn't move during a glob. The band is

```
hi = P0 · (10000 + β) / 10000            lo = P0 · 10000 / (10000 + β)
```

The floor is the mirror image of the ceiling: one glob up by the band, then one glob down by the band, returns to
the same price. With β = 1000 the price can rise at most 10% or fall at most about 9.1% in one glob.

- **Buys capped (p* would exceed hi).** Solve (Q + B_e)/(T + S) = hi:

  ```
  B_band = ⌊ Q·(10000+β)·(T+S) / (10000·T) ⌋ − Q        (exact integer: the largest B_e with p* ≤ hi)
  ```

  Sells fill in full.
- **Sells capped (p* would fall below lo).** Solve (Q + B)/(T + S_e) = lo:

  ```
  S_band = ⌊ (Q+B)·(10000+β)·T / (10000·Q) ⌋ − T        (the largest S_e with p* ≥ lo)
  ```

  Buys fill in full.
- At most one side can be band-capped in a glob, because p* can't be above hi and below lo at once.

**The graduation target.** Let C = Q0 + G be the virtual quote at the target. From P3, the curve's quote after
clearing is Q'(x) = (Q + x)·T/(T + S_e). Setting it equal to C gives

```
B_grad* = C·(T + S_e)/T − Q          (closed form, linear)
```

Integer rule: B_grad = the largest integer x ≤ the current buy limit with Q'_int(x) ≤ C.

- Q'_int(x) is non-decreasing in x. Each +1 of x raises Q + x by 1 and raises QS by at most 1, because S_e < Pd.
- Q'_int(x) is within 1 of its exact value.
- So B_grad is found by stepping from ⌊B_grad*⌋. Under the slope bounds that takes at most 3 steps, and the crate
  enforces a hard limit of 8. That is constant compute.
- Q'_int rises in steps of exactly 0 or 1, so a graduating glob lands **exactly** on C, to the lamport. The crate's
  tests assert this for every graduating glob.

**Order of application. The tighter cap wins.**
1. Compute the uncapped price. Apply the band if it is on and binding. This gives B_e = min(B, B_band) or
   S_e = min(S, S_band).
2. If Q'_int(B_e) ≥ C, the glob **graduates**: B_e ← B_grad ≤ B_e. Otherwise the band was the tighter cap, the
   target isn't reached, and the glob doesn't graduate.
3. A graduating glob is always buy-dominant, so sells fill in full.
4. Graduation is triggered by "this glob's cap was the target". It is never inferred by comparing Q' to C, which
   avoids any off-by-one-lamport ambiguity. A graduating glob sets status = **Graduating**.

**Worked example of the band (β = 10%).** Use the section 1.2 curve (100 SOL / 1,000M tokens, P0 = 0.1). A whale
buys 10 SOL and a tailgater buys 10 SOL in the same glob.
- Uncapped, p* = 0.12, a 20% jump.
- With the band, B_band = ⌊100·1.1·1000/1000⌋ − 100 = 10 SOL, so each fills half (5 SOL) at p* = 0.11 and gets 5 SOL
  back.
- The tailgater's 45.45M tokens sell in the next glob for about 5.24 SOL. That is a profit of about 0.24 SOL
  (+4.8% on the 5 SOL that filled), versus 0.91 SOL (+9.1%) without the band. The whale pays 0.11 instead of 0.12.

The band roughly halves what tailgating pays here. It does not remove it. T1 stays an accepted risk.

**Cost of the band:** a large order fills over several globs, with the unfilled part refunded and re-placed (the app
can automate this). Price discovery lags a frenzy by a few globs, and partial fills are harder to display. That is
why it defaults to off.

### 6.8 Per-order limit price (checked at placement)

`place_order` takes an optional limit `(limit_quote, limit_base)`, meaning "at most limit_quote per limit_base" for a
buy, or "at least" for a sell. It is stored as a ratio so tiny token prices lose no precision.

At placement the program runs the full clearing function (6.3–6.7, including any band or graduation cap) on the
glob's **current totals plus this order**. It rejects the order if the resulting price Pn/Pd is past the limit,
compared exactly as Pn·limit_base vs limit_quote·Pd with a 256-bit product.

What it protects: you never walk into a glob that is already priced past your limit.
What it doesn't protect: orders that arrive **later in the same glob** can still push the price past your limit
before it closes. Only the band bounds that. The limit isn't re-checked at settlement, because an order's eligibility
would then depend on the price, which depends on eligibility. That can't be solved in one pass (T11).

Which orders get admitted can depend on arrival order. A limit check that passed earlier can fail later as the glob
fills. Once admitted, fills are still fully order-independent.

### 6.9 Pool depth at graduation
The pool's share of the market supply (excluding the creator allocation) is
(1 − 1/√M)/(√M(1 − 1/M)) = **1/(√M + 1)**. That gives 50% at 1.01× (Steady's figure), 37% at 3× and 21% at 14.7×
(pump.fun). Gentler curves give deeper pools.

### 6.10 Fees
One flat `fee_bps` on both sides, charged in quote:
- **Buyers** pay the fee on top of their order at placement (`fee_i = ⌈b_i · fee_bps / 10000⌉`). It goes straight
  into the fee vault as reserved. At settlement the filled share becomes earned. The unfilled share of a capped glob
  is refunded from the fee vault at claim.
- **Sellers** pay it on their gross proceeds at claim. It moves from the trading vault into the fee vault.

Both are per-order formulas over glob constants, so P7 still holds. There are no creator fees on volume, no buybacks,
no platform token, and no priority lane.

**Within a glob, nothing anyone can pay changes their fill.** Across globs that is not true during congestion. A
priority fee can land an order in this glob instead of the next, which is worth the price step between the two
globs (T14). The optional band caps that step.

### 6.11 Bounds (no overflow)
Required at creation: N ≤ 10^18, T0 ≤ 2^62, Q0 + G ≤ 2^56 (about 72M SOL). Any product that can exceed u128 goes
through a hand-written 256-bit multiply-divide: the band and graduation caps, the capped fills, and the limit
comparison. All arithmetic is checked, and an overflow aborts the transaction instead of wrapping.

---

## 7. Randomness: when does a glob close?

### 7.1 Rule (v1, as agreed)
Glob g opens at slot o, the slot of its first order. For the opening glob, o is the creation slot, and min length is
`opening_glob_slots`. It closes at slot c, defined as:

```
c = the first slot ≥ o + min − 1 that was not skipped and whose hash h satisfies
    u64_le(sha256(h ‖ launch_pubkey ‖ glob_id)[0..8]) < q_threshold
otherwise c = o + max − 1   (forced close, needs no hash)
```

Glob g contains every order placed in slots o..c.

An instruction running in slot s decides "is the current glob closed?":
- If s > o + max − 1: yes. No hashes are needed.
- Otherwise, read the `SlotHashes` sysvar entries for slots o+min−1 … s−1 and apply the rule.

During slot s, `SlotHashes` already contains the hash of slot s−1. Hashes stay available for the last 512 slots, and
a glob is at most `max` slots long, so the lookup never needs an expired entry.

The exact close slot only matters for one question: "was the glob already closed when this order arrived?" That is
always answered with fresh data at placement time. Slots skipped by their leader have no hash and never close a glob.

Mixing in the launch pubkey and glob_id means different launches close at different slots. One grind cannot move
every launch at once.

**Reading SlotHashes on-chain.** `Sysvar::get` is unsupported for SlotHashes because it is too large. The program
must use `PodSlotHashes::fetch()` (the `sol_get_sysvar` syscall) or a partial `get_sysvar` read of the newest
entries ([solana-sysvar docs](https://docs.rs/solana-sysvar/2.3.0/src/solana_sysvar/slot_hashes.rs.html)). The
exact API depends on the crate version and will be confirmed in deliverable 3.

**Expected length** with min 2, max 6, q = 1/2: about 2.9 slots, roughly 1.2 s. The chance of a forced close at max is
1/16.

### 7.2 Interface
```rust
trait CloseOracle {
    /// true = the glob closed at a slot before `now_slot`.
    fn is_closed(glob: &GlobHeader, now_slot: u64, ctx: &OracleAccounts) -> Result<bool>;
}
```
v1 implements it with SlotHashes and nothing else (decided). The interface stays so the source can be swapped later
(7.5) without touching clearing or accounts.

### 7.3 Known weakness, stated plainly
The slot hash is the leader's **bank hash**, which depends on the transactions the leader chose to include. The
leader of a candidate closing slot can try a couple of variants of their block, for example including or excluding
one transaction, and pick one. With q = 1/2 that is about two tries. So **the leader of that slot effectively chooses
whether the glob closes there.**

Solana leaders currently produce 4 consecutive slots, so one leader often controls most of a glob. That leader sees
every order in the glob, can add their own, and can choose when it closes. Anyone who buys the leader's cooperation
(block engines, bundlers) gets the same powers.

Slot-hash randomness stops ordinary searchers and bots from knowing the close. It does **not** stop a motivated
leader. What the leader can extract is limited by uniform pricing (T1), but it is not zero.

### 7.4 Why not VRF (decided: no VRF, no bucket layout)
The randomness has one job: making the **end** of a glob unpredictable, so waiting until the last moment risks
missing the glob. It plays no part in pricing. Uniform price makes position worthless with no randomness at all.

A VRF would only remove the leader's re-flip (7.3). With visible orders, the leader keeps the bigger advantage of
seeing the glob, so the gain is small. The costs are real:
- **Switchboard announced its shutdown in September 2026**, leaving ORAO as the only option, with undocumented fee
  and latency.
- A request per glob, about one per second per active coin.
- A different account layout, because glob boundaries would have to be fixed after the fact.

So v1 uses slot hashes and keeps the current layout.

### 7.5 Future source: an "Ooze beacon" (not built now)
Running the Ooze scheduler alone wouldn't fix the re-flip: an Ooze leader still chooses which transactions go into
its block, and that moves the bank hash.

What would fix it: Ooze validators already draw a random seed for their shuffle. Each could publish that seed with a
VRF proof in every slot it leads. The seed would be **chained** (each derived from the previous) so the leader can't
choose it. Globber would verify the proof and use the seed as the coin flip for those slots, falling back to the slot
hash for slots led by anyone else.

It would plug in as one more `CloseOracle` source, with no change to clearing or accounts.

> **Globber is fair on any validator. It gets fairer the more of Solana runs Ooze.**

---

## 8. Graduation

### 8.1 Venue recommendation: **Raydium CPMM, LP tokens burned**

| | Raydium CPMM | PumpSwap |
|---|---|---|
| Program (mainnet) | `CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C` | `pAMMBay6oceH9fJKBRHGP5D4bD4sWpmSwMn52FMfXEA` |
| Devnet | separate ID `DRaycpLY18LhpbydsBWbVJtxpNv9oXPgjRSfpF2bWpYb` | same ID |
| Permissionless pool creation | yes (`initialize`) | yes (`create_pool`) |
| Source code | public (`raydium-io/raydium-cp-swap`) | IDL and docs only |
| Create cost | 0.15 SOL create fee (config 0) plus rent | rent only (per docs) |
| Trade fee | 0.25% (config 0). 84% to LPs | 0.20% LP + 0.05% protocol (non-pump.fun pools) |
| Creator fee | opt-in, off by default | `coin_creator` empty for non-pump.fun pools, so no creator fee |
| Locking | burn LP, or Burn & Earn (permanent lock that keeps a fee-claim NFT) | burn LP |
| Any-quote support | yes. Token-2022 with an extension allow-list | yes, including custom quote pairs |
| Track record for launchpads | LaunchLab, Steady and Metaplex Genesis graduate here | pump.fun's canonical venue. Ours would be non-canonical |
| Admin risk | config admin can disable pool creation | global admin can disable create/buy/sell and change fees. The docs folder shows several **mandatory breaking account changes** |

**Why Raydium:**
- Open source, so we can read exactly what our CPI does and test against the real dumped program on localnet.
- A separate devnet deployment.
- The standard graduation target for non-pump.fun launchpads, with good aggregator coverage.

PumpSwap's history of breaking account changes on buy/sell and its closed source are the main risks. A breaking
change to `create_pool` would brick `graduate` until we ship an upgrade.

**Why burn the LP tokens instead of Burn & Earn:** Burn & Earn locks the LP permanently but mints a Fee Key NFT whose
holder collects the pool's LP fees forever. Whoever holds that NFT would earn a fee on every trade. That is a volume
fee for the creator or for Ooze Labs, which the design rules out. Burning the LP tokens outright leaves the fees in
the pool, deepening it for everyone. Burn & Earn is also closed source. (Decision D5 if David wants the fee stream.)

*Sources: docs.raydium.io (program addresses, CPMM instructions, fees, Burn & Earn pages, dated 2026-09-09), the
raydium-cp-swap repo, and `~/pump-public-docs` (PumpSwap README and fee READMEs). Verify the create fee and program
IDs on-chain before devnet.*

### 8.2 `graduate` steps
Permissionless. Anyone (normally the claim-keeper) sends it once the graduation glob has settled. Raydium needs a
pool creator that signs, pays rents and the create fee, and owns the deposited tokens. A program account with data
can't pay through the system program, so Globber uses the **pool authority** PDA (4.5) for that role.

1. Require status = Graduating. The graduation glob is settled.
2. Raise R = Q' − Q0. Raydium's costs are computed exactly from its account sizes: the AmmConfig's create fee
   (0.15 SOL) plus rent for the pool state, observation account, LP mint, LP token account and the two pool vaults.
   That is **192,156,720 lamports (about 0.192 SOL)** at mainnet's current rent (measured on a local validator). LiteSVM
   uses a lower rent rate and shows 0.181 SOL. The program reads rent on-chain, so it is exact on any cluster. quote_in = R − costs. The costs come out of the
   raise, as on pump.fun and LaunchLab.
3. Move R from the trading vault to the pool authority. It wraps quote_in into a temporary wSOL account
   (`["grad_wsol", launch]`, rent fronted by the caller) and keeps `costs` to pay Raydium.
4. base_in = min(⌊quote_in · T' / Q'⌋, pool reserve), so the pool opens at the curve's final spot price (not at p*).
5. CPI Raydium `initialize` with the two mints sorted by key bytes and `open_time` = 0 (Raydium makes it now + 1 s).
   **The pool-state account is Globber's own PDA** (`["amm_pool", launch]`), which Raydium accepts as a signed
   account, not Raydium's canonical PDA. Anyone can create the canonical COIN/SOL pool before graduation, because
   tokens are transferable. If graduation used that address, a griefer could block it forever by creating it first.
   With our own PDA graduation can't be blocked (T16).
6. Burn every LP token received. Raydium itself keeps 100 LP units locked and never mints them.
7. Close the temporary wSOL account and refund its rent to the caller. Any lamports still with the pool authority
   (only possible if someone pre-funded one of Raydium's addresses) go back to the trading vault.
8. Burn the unused pool reserve. Burn the unsold curve-sale tokens: base_vault started at T0 − ⌊k0/C⌋ and the curve
   has paid out T0 − T' net, so the unsold part is exactly T' − ⌊k0/C⌋. Everything else in base_vault is owed to
   holders of unclaimed orders.
9. status = Graduated. Record `graduated_slot` (the vesting clock starts) plus `amm_pool`, `pool_quote_in`,
   `pool_base_in`, `pool_costs` and `burned_at_graduation` on the launch.
10. Claims from earlier globs and the graduation glob still work, before or after `graduate`, in any order.

The Raydium program ID and AmmConfig are compile-time constants, not admin config, so no admin key can redirect a
graduation. Build with the `devnet` feature for the devnet IDs. **Tested** in LiteSVM and on a local validator against
the real program dumped from mainnet. On the local validator an 85 SOL raise put 84.808 SOL plus 346.8M tokens into the
pool. A holder then sold into that pool
through Raydium's own `swap_base_input` and got the constant-product amount minus Raydium's 0.25% fee.

### 8.3 Vault funding at creation
Let N_m = N − c·N be the market supply. With a = Q0/C, the curve-sale tokens are about T0·(1 − a), and the pool
needs about T0·a·(1 − a). The pool reserve gets a 0.1% margin, because rounding in the curve's favor nudges T' up by
at most one unit per glob. So

```
T0                 = ⌊ N_m · 1000 · C² / (G · (1000·C + 1001·Q0)) ⌋     (then decremented until the vaults fit N_m)
base_vault         = T0 − ⌊k0 / C⌋                                     covers everything the curve can pay out (6.6)
pool_reserve_vault = N_m − base_vault                                  ≥ 1.001 × the pool's exact need
vesting_vault      = c · N
```

N is fixed. The unused pool reserve is burned at graduation, so final circulating supply is slightly under N. It
consists of the 0.1% margin plus the share that matches Raydium's costs, because the pool gets R − costs instead of
G, so it needs that much less base. Measured in tests:

| Target G | Unused reserve burned | Share of total supply |
|---|---|---|
| 85 SOL | about 1.13M tokens (0.31% of the reserve) | 0.11% |
| 10 SOL | 6.3M–7.0M tokens (about 1.9% of the reserve) | about 0.65% |

The unsold curve-sale part is a few base units at most. That is stated publicly.

### 8.4 If a launch never bonds
Nothing breaks and nothing expires. The curve keeps trading in globs indefinitely, like a pump.fun coin that never
bonds.
- Holders can always sell back into the curve at the curve price.
- Lemma 3 guarantees the vault always holds the SOL the curve owes sellers.
- The creator allocation stays locked, because it unlocks only at graduation.
- There is no deadline and no refund event. One could be added later as a launch option, but it is not in v1.

---

## 9. Quote asset: SOL now, the Ooze LST later

The quote mint is a launch parameter checked against `allowed_quote_mints`. The program has one quote-vault interface
with two backends:
- **SOL (the wSOL mint).** A program-owned PDA holds native lamports. Buyers pay plain SOL. Delivery and refunds pay
  plain SOL straight into the owner's wallet, with no wSOL account to create or unwrap. That is what makes automatic
  delivery feel like pump.fun. At graduation the lamports are wrapped once for Raydium.
- **Any other allowed mint.** SPL token accounts through the token interface. The buyer's or seller's token account
  for the quote is created at placement, paid by them.

The clearing math is identical for both. Only the transfer helper differs.

What changes for an LST quote such as the Ooze LST (a planned liquid-staking token whose stake goes to fair-ordering
validators; name not decided):
- **No new code path.** It uses the SPL backend. Decimals come from the mint, and Q0 and G are in quote base units.
- **Token-2022 extensions.** A quote mint with a transfer fee, transfer hook or similar would break exact
  conservation, because the vault receives less than the order amount. The allow-list only admits mints without
  such extensions, and the program re-checks at creation.
- **Units drift.** An LST appreciates against SOL as staking rewards accrue. "85 Ooze LST" is slightly more SOL every
  epoch. The UI should show both.
- **Peg risk.** If the Ooze LST depegs, every curve priced in it reprices in SOL terms. Graduated pools inherit the
  risk. Holders of coins quoted in the Ooze LST carry it on top of the coin's own risk. Display it.
- **Liquidity after graduation.** A COIN/Ooze-LST pool is only as tradeable as Ooze-LST/SOL is liquid. Most aggregators
  route through SOL or USDC.
- **Admin trust.** Adding a quote mint is an admin action, so the admin key controls which assets launches can use.

---

## 10. Creator rules
- `create_launch` creates the mint, metadata and launch. It cannot place an order.
- The **opening glob** is at least `opening_glob_slots` long (default 25 slots, about 10 s), so the creator's own
  order in the same block has no edge. The launch is publicly visible and everyone can join the first glob at the same
  price.
- Optional creator allocation of up to `max_creator_alloc_bps`. It sits in `vesting_vault`, shown publicly, and is
  **locked until graduation** (required by Lemma 3). Nothing unlocks until `graduated_slot + vest_cliff_slots`. From
  then it unlocks linearly and is fully vested `vest_duration_slots` later:
  `vested = alloc · min(now − (graduated_slot + cliff), duration) / duration`. A zero duration means fully vested at the
  cliff. Only the creator can claim, into their own token account.
- No creator fee on volume.

---

## 11. Threats

| # | Threat | What happens | Mitigation and status |
|---|---|---|---|
| **T1** | **Last-look / tailgating** | Order amounts are visible on-chain as they land, so the glob totals are public while it is open. A late arrival can see a large buy and join the same glob. They get the same price as the whale (pushing it up for everyone, whale included), then sell in the next glob near the higher post-glob price. Example on the section 1.2 curve: whale buys 10 SOL. A tailgater adding 10 SOL raises everyone's price from 0.110 to 0.120 and sells next glob for 10.91 SOL (+9.1% before fees). A classic sandwich on a normal curve makes the attacker +18%, so globs roughly halve this, but don't remove it. | **Accepted v1 risk** (decided: no hidden orders). Random close: a late joiner risks missing the glob. No cancels. Fee on both legs. The optional band roughly halves the take in this example (6.7). Victims can set a max price (6.8) so they don't walk into an already-inflated glob. |
| **T2** | **Slot-hash grinding / leader control** | See 7.3. The leader of the closing slot can pick the close and sees all glob orders. With 4-slot leader windows, that is often one entity for the whole glob. | Documented and accepted. Per-launch hash mixing. No VRF (7.4). A future Ooze beacon (7.5). The leader still can't get a better price than other glob members, only information and timing. |
| **T3** | **Graduation dump** | After graduation, trading is continuous. The first sellers on the AMM get the best exit, the same race Globber removes from the curve. Buyers in the crossing glob paid p*, below the pool's opening price, so they have an immediate incentive to sell. | Pool opens at the curve's final spot (no arbitrage gap). Deep pool from a gentle curve (37% of supply at 3×). The race itself is outside Globber's control. State it publicly. No `open_time` delay (D8). |
| **T4** | **Whale concentration** | One buyer can take a large share of the supply. Per-wallet caps don't work because sybils beat them. | Public display: top holders, each glob's largest order share, and any creator allocation. Uniform pricing means a whale pays the same price their buying causes for everyone, with no first-in discount. |
| **T5** | **Settlement griefing** | Someone refuses to settle, or spams to delay settlement. | Settlement is lazy, permissionless and constant-cost. Closing needs no crank. Forced close at max length needs no randomness. `claim` itself settles. Spamming `place_order` costs fees, rent and the minimum order size. |
| **T6** | **Rent / account bloat** | One `Order` per user per glob, plus one `Glob` per glob. | Users pay their own `Order` rent and get it back at claim. The glob opener pays `Glob` rent and gets it back when the last order claims. Unclaimed orders keep only their owner's rent locked. Minimum order size stops dust orders. |
| T7 | Throughput | Every `place_order` write-locks the launch and its current glob. Solana limits compute per writable account per block, so one launch can take a few hundred orders per slot. | Same limit pump.fun has with its curve account. Keep `place_order` small. Measure compute in deliverable 3. |
| T8 | Creator edge at launch | Creator sees the mint first. | Opening glob length (section 10). No create-and-buy. |
| T9 | Admin / upgrade key | The program upgrade authority could change anything, including escrow handling. | Config admin can't touch funds or existing launches. Upgrade authority: multisig before mainnet, and consider freezing after an audit (decision D13). |
| T10 | Rounding / overflow | Bugs here create or destroy value. | Floor every payout and round the curve in its own favor (Lemmas 1–2). Checked math. Bounds in 6.11. Property tests in deliverable 2. |
| T11 | Limited price protection | A user can't cap the final price if a whale joins their glob **after** them. | **Partly mitigated.** The max/min price at placement (6.8) protects against entering a glob already past your limit. The optional band (6.7) bounds the whole glob's move. A full limit order checked at settlement stays out: eligibility would depend on the price, which depends on eligibility. A whale also pays the price they cause. |
| T12 | Wash volume | Buying and selling in the same glob nets out. | Opposite sides from the same wallet in one glob are rejected. Other wallets can still do it, paying the fee. It is cosmetic only. |
| T13 | **Regulatory** | Launchpads that take public deposits draw regulatory attention in several jurisdictions. | Noted, not assessed. This spec offers no legal conclusions. Get advice before mainnet. |
| **T14** | **Priority-fee race to land in an earlier glob** | Each coin has one writable launch account and one current glob account, and Solana limits writes per account per block (T7). On a hot launch more orders arrive than fit, and validators admit higher priority fees first. **Within a glob position is worthless, but across globs being earlier is worth the price step between this glob and the next.** So in a frenzy people will pay to land one glob earlier. No launchpad can remove the block limit. | Globber shrinks the prize: from "the cheapest price on the whole curve" (pump.fun) to "one glob's price step". **The optional band caps that step at β** (e.g. 10%), which caps what the race is worth. With the band off, the step is unbounded in a frenzy. |
| T15 | Claim-keeper outage | Ooze Labs' keeper stops, so delivery stops. | Funds are never at risk, only delayed. `claim` is permissionless, so anyone or the UI can claim. A user's next order claims their previous one. |
| T16 | Graduation griefing and pool fragmentation | Anyone holding the coin can create a COIN/SOL Raydium pool (at Raydium's canonical address, or any other) before graduation, at a price of their choosing. | **Can't block graduation:** Globber's pool lives at its own PDA, which only Globber can sign for. **Can't redirect it:** the Raydium program and config are compiled in. **Fragmentation is accepted:** a side pool can exist, and arbitrage aligns it with the real pool. The UI and indexers should treat `launch.amm_pool` as canonical. |

---

## 12. Decisions (resolved after v0.1 review)

David accepted all v0.1 recommendations, with the changes in the handoff's "Decisions after SPEC.md v0.1":

| # | Decision |
|---|---|
| D1 | Tailgating is an **accepted v1 risk**. **No hidden orders** (commit-reveal or encryption) are planned. |
| D2 | **Slot hashes only.** No VRF, no per-slot bucket layout. `CloseOracle` stays swappable (Ooze beacon, 7.5). |
| D3 | No cancels while a glob is open. |
| D4 | No settlement-time limit orders. **Placement-time max/min price added** (6.8). |
| D5 | Raydium CPMM, LP burned. |
| D6 | Fee 0.5% both sides, to the ops account. |
| D7 | Default slope 3×, allowed 1.5×–6×. |
| D8 | Globs min 2 / max 6 slots, q = 1/2, opening glob 25 slots, no AMM `open_time` delay. |
| D9 | Creator allocation cap 10%, locked until graduation, 30-day cliff, 90-day linear vest. |
| D10 | Token-2022 with metadata-pointer and metadata extensions only. |
| D11 | Stale glob tag: reject. |
| D12 | Minimum order 0.001 SOL (sells: equivalent at the current price). |
| D13 | Devnet upgrade authority = the project's devnet key. Multisig before any mainnet talk. |
| D14 | Anchor **1.0.2**, the same as Raydium CPMM, with every Anchor sub-crate pinned to 1.0.2. The program builds with the installed Solana 4.0.1 toolchain (`cargo build-sbf`), so Solana 3.1.10 is not needed. The Anchor CLI upgrade is pending David running it himself (blocked by the auto-mode classifier). |
| D15 | Hand-written 256-bit multiply-divide, no new crate. |
| D16 | Per-glob PDAs instead of a ring. |
| D17 | **Price band:** launch parameter `band_bps`, **default off**, config bounds 2%–50% when on (6.7). |
| D18 | **Automatic delivery:** Ooze Labs claim-keeper, plus claim-on-next-order and a manual fallback (5.1). |

Small calls made while writing v0.2, open to override:
- **The band floor is the mirror of the ceiling** (P0/(1+β), not P0·(1−β)). One step up then one step down returns
  to the same price.
- **A native-lamport quote vault for SOL** (section 9). This keeps delivery to plain SOL with no wSOL step, needed for
  the "feels like pump.fun" goal.
- **Pool-reserve margin of 0.1%** (8.3). It is burned at graduation.
- **Band config bounds of 2%–50%.**

---

## 13. Milestones and environment

1. **SPEC.md.** v0.1 written and reviewed. v0.2 is this document.
2. **Pure Rust clearing-math crate** `crates/globber-math`. Standard library only, no dependencies. Covers 6.3–6.11:
   clearing, band, graduation cap, limit check, fills, launch derivation, and 256-bit multiply-divide. Unit tests and
   a hand-rolled randomized property suite cover conservation, order independence, rounding toward the pool, zero
   buys, zero sells, exact balance, graduation-crossing globs and band-capped globs.
3. Anchor program `globber` (`programs/globber`): config, create, place (with limit), settle, claim, sweep, with a
   separate fee vault.
   - **Compiled and tested on localnet (LiteSVM)**: 9 integration tests in `tests-litesvm/`, which is pinned to Rust
     1.97.1 by its own `rust-toolchain.toml`. One is a full launch with 132 random globs through graduation, checking
     both vaults to the lamport after every transaction.
   - A deliberate fee-misrouting bug was caught by the vault checks on the first order.
   - SOL quote backend only. The SPL quote backend (for the Ooze LST) is not written yet.
   Plus a claim-keeper script (not written yet).
4. **Graduation and creator vesting: compiled and tested on localnet (LiteSVM)** against the real Raydium CPMM program
   and its config-0 and fee-receiver accounts, dumped read-only from mainnet into `tests-litesvm/fixtures/`.
   - 11 integration tests in total.
   - The full random launch now graduates, and both vault invariants hold through graduation. The trading vault is
     left with exactly the 13 lamports of rounding dust.
   - A holder then trades on the new pool through Raydium.
   - A deliberate bug that burned only half the LP tokens failed 4 tests.
5. Devnet deploy plus a many-user simulation script.
   - **Localnet: passed.** `scripts/localnet.sh` starts a local validator with globber plus the real Raydium program
     and accounts. The claim-keeper runs as its own process. `keeper/src/bin/sim.rs` creates a launch with a vested 5%
     creator allocation, and 20 wallets trade it until it graduates: 371 orders (72 of them sells) over 52 globs, in
     137 seconds.
   - The keeper graduated the launch and delivered every order within 3 seconds of the last one.
   - An independent model, built only from the orders the sim saw confirmed, matched the chain exactly on 13 checks:
     final curve, every wallet's tokens, trading-vault dust (22 lamports), fee vault, Raydium vaults, LP burn, fee
     sweep and creator vesting.
   - **Devnet: deployed and passed (2026-12-03).**
     - Program `BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7`. Its upgrade authority is the devnet wallet in `keys/`.
     - Built with `cargo build-sbf --arch v3 --features devnet`. Devnet refuses new SBPFv0 deployments; SBPFv3 is
       active on devnet and on mainnet. All 11 LiteSVM tests pass on the v3 build. **Always build with `--arch v3`.**
     - Sim with 8 wallets and a 2 SOL target: 30 orders over 11 globs, graduated into Raydium's devnet CPMM. Pool
       `Fm53J3xt7rzVAD52XJM7m659PHBre16yJDeEF6KZaidi`: 1.834 SOL plus 318.8M tokens.
     - All 13 exact checks passed. Raydium's costs on devnet were 0.166 SOL, because devnet rent is lower.
     - **Finding:** 70 of 100 sent orders were rejected as stale. Over the public RPC, the round trip often outlasts
       a 2–6 slot glob. Rejected orders cost nothing, because they fail preflight, but a real client must retry
       into the next glob automatically. The glob length should be tuned with real client latency in mind.
6. Later: minimal web UI.

**Devnet wallet.** A devnet-only keypair lives in `~/globber/keys/` (gitignored, never committed). See
`keys/README.txt` for the address, the keypair file, the seed-phrase file and the project CLI config. Every Globber
Solana command uses `-C ~/globber/keys/solana-cli.yml` (devnet). The global CLI config, which points at mainnet with
`~/.config/solana/id.json`, is never used or changed. The cluster URL and signer pubkey are printed before any deploy
or transaction.

Nothing touches mainnet.
