# Globber — Specification v0.4

Status: **v0.4 approved by David (2026-12-12)**: a one-minute opening glob, creator allocation up to 50% with a 3-day
minimum lock after graduation, creator burns, and an optional creator buy in the launch transaction (section 15).
Built on v0.3 (approved 2026-12-05, section 14). Built and tested: 24 LiteSVM tests pass, and the program is upgraded
on devnet.
The clearing-math crate (deliverable 2, `crates/globber-math`) implements section 6 and is **compiled and tested**:
20 tests, about 230,000 random globs and 300 simulated launches.
Date: 2026-12-05. Author: Claude Code for Ooze Labs. Owner: David.

Sections 1–2 are plain language. Sections 3 onward are the engineering spec. Section 12 records the resolved
decisions.

**What changed from v0.2 (section 14):**
- **Orders never name a glob.** An order joins whatever glob is open when its transaction lands. A landed order is
  never rejected for timing.
- The open glob's running totals live in `Launch`. A closed glob's result is copied into its own `Glob` account by
  `record_glob` (or by the next order), and deleted by its last claim.
- Orders are keyed by a client-chosen nonce, so a retry can't place the same order twice.
- A per-order deadline slot.
- Limit and deadline are on by default in every client (5.2).
- The opening glob is random: at least 150 slots, then a 1-in-60 chance per slot, at most 400 (about 83 s on
  average; v0.4, was 25/150). Nobody knows its last safe slot.
- One user may place several orders, on either side, in the same glob.
- The keeper alerts when a closed glob stays unrecorded.

**What changed from v0.1 to v0.2:**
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
2. **Place order.** Buy = deposit SOL into escrow. Sell = deposit tokens into escrow. Nothing fills yet. The order
   joins whatever glob is open when it lands. The app always sets a max price (buy) or min price (sell) and a
   deadline: the order is rejected if the glob is already past the price, or if it lands after the deadline.
3. **Close.** A glob closes at a slot nobody can know in advance (section 7).
4. **Settle.** The first instruction that touches the launch after the close computes the glob's single clearing
   price, and the curve moves. Usually that is the next order. A permissionless `record_glob` does it too, and copies
   the result into the glob's own account for delivery, so nobody ever waits on someone else trading.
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
| `min/max_price_multiple_bps` | bounds on curve slope M | 15000–160000 (1.5×–16×; v0.4, was 6×). UI default 8× |
| `glob_min_slots / glob_max_slots` | glob length bounds | 2 / 6 |
| `close_prob_q` (u64 threshold) | per-slot close probability once past min | 2^63 (q = 1/2) |
| `opening_glob_slots` | guaranteed minimum length of a launch's first glob | 150 (~60 s; v0.4) |
| `opening_max_slots` | maximum length of the first glob (≤ 400) | 400 (~2 min 40 s; v0.4) |
| `opening_close_threshold` (u64) | per-slot close probability of the first glob, once past its minimum | 2^64/60 (q = 1/60) |
| `min_order_quote / min_order_base` | dust floor | 0.001 SOL / equivalent |
| `max_creator_alloc_bps` | cap on creator allocation (≤ 5000) | 5000 (50%; v0.4) |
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
| `creator_alloc_bps` c | 0 to the cap, locked then vested |
| `vest_cliff_slots`, `vest_duration_slots` | measured **from graduation**. With an allocation, the cliff is at least `MIN_VEST_CLIFF_SLOTS` = 648,000 slots (3 days of 400 ms slots; a program constant, v0.4) and the duration is more than 0. No maximum |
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
| mint, creator | |
| params snapshot | fee_bps, band_bps, glob bounds, q, G, M, Q0, T0, C, min orders |
| `curve_quote` Q, `curve_base` T | current curve state (u64) |
| `status` | `Curve`, `Graduating`, `Graduated` |
| **open glob** | `open_live`, `open_glob_id`, `open_slot`, its min/max length and close threshold, `open_checked_to` (slots below it already checked, a cache), and the running totals: buy total B, sell total S, buy-fee total, order count |
| **pending result** | `pending_live` plus one `GlobResult` (below): the glob that closed but is not yet copied into its `Glob` account. **At most one.** |
| `created_slot`, `graduated_slot` | |
| `fees_accrued`, `fees_reserved` | fee-vault bookkeeping: fees earned and sweepable, and buy fees that may still be refunded |
| `creator_alloc`, `creator_claimed` | vesting state |
| bumps, graduation record | pool address, quote and base deposited, Raydium costs, tokens burned |

484 bytes, roughly 0.0043 SOL rent, paid by the creator. A fixed size forever.

### 4.3 `Glob` — seeds `["glob", launch, glob_id_le]`
Holds one closed glob's **result**, for claims. A `GlobResult` is:

| Field | Notes |
|---|---|
| `glob_id`, `open_slot`, `close_slot` | `close_slot` = the slot the close rule picked (section 7) |
| `buy_total` B, `sell_total` S, `buy_fee_total` | |
| `fee_refund_reserved` | buy fees set aside for refunds on the unfilled part (capped globs only) |
| `order_count` | |
| `cap` | 0 none, 1 band on buys, 2 band on sells, 3 graduation |
| `effective_buy` B_e, `effective_sell` S_e | equal B and S unless a cap applied (6.7) |
| `price_num` Pn, `price_den` Pd | u128. The clearing price is Pn/Pd quote per base unit |
| `tokens_to_buyers`, `quote_to_sellers` | |

The `Glob` account adds `unclaimed_count` and `recorder`, the payer of its rent. 202 bytes, roughly 0.0023 SOL rent.

**Lifecycle.** The account doesn't exist while the glob is open. When the glob closes, its result is computed in
`Launch` (and the curve moves) and waits in `Launch.pending`. `record_glob`, or the next order that passes the account,
creates the `Glob` account from it. Whoever records fronts the rent. The last claim deletes the account and refunds
the recorder. Usually zero to two `Glob` accounts exist per launch. Nothing grows forever; the chain's own transaction
history is the permanent record.

**No ring buffer (D16, still holds).** A fixed ring of recent globs must either overwrite globs that still have
unclaimed orders, which strands those claims, or stop the launch until stragglers claim, which lets one user freeze
trading by never claiming. Per-glob accounts avoid both.

### 4.4 `Order` — seeds `["order", launch, owner, nonce_le]`
| Field | Notes |
|---|---|
| owner, `nonce` | the client picks the nonce (a random u64). **The same nonce can't be used twice**, so re-sending an order after a timeout can't create a second one |
| `glob_id` | the glob the order actually joined |
| side (Buy/Sell) | a user may place several orders in one glob, on either side. Each fills on its own at the same price |
| `amount` | quote for buys (net of fee), base for sells |
| `fee_paid` | buys only |

A limit price and deadline are checked at placement only and are not stored (5.2, 6.8).

106 bytes, roughly 0.0016 SOL rent, paid by the user and **refunded at claim** when the account closes.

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

`place_order` and `record_glob` first run **`advance()`**:

```
advance(launch, now_slot):
    if a glob is open, it has closed at now_slot (section 7), and the pending slot is empty:
        settle it in Launch (section 6): the curve moves, the price is final,
        its result goes into Launch.pending, possibly setting status = Graduating
    if the pending slot is occupied, do nothing: the open glob simply stays open (14.4)
```

This is the lazy settlement. Whoever touches the launch first after a close pays the small, constant settlement cost.
It never fails because of timing, so the close always sticks.

| Instruction | Who | What |
|---|---|---|
| `initialize_config` / `update_config` | admin | set global config. Affects future launches only |
| `migrate_config` | admin | one-time resize of a v0.2 config account to v0.3, then writes the config. Affects future launches only |
| `create_launch(params)` | anyone (the creator) | Validates params against config and derives Q0, T0 and vault amounts. Creates the mint with **mint authority revoked after minting N** and no freeze authority. Writes metadata. Funds the vaults. Opens the opening glob at the creation slot with its own length rule (7.1). Places no order itself; the client may put the creator's own `place_order` (and a `burn_allocation`) after it in the same transaction, so the creator's buy lands in the opening glob at that glob's price, like everyone in it (v0.4). |
| `place_order(nonce, side, amount, limit?, deadline_slot?)` | anyone | Rejects if `deadline_slot` is set and has passed (first, before anything else). `advance()`. If the optional `Glob` account passed is the pending glob's, records it (the user fronts the rent and gets it back at the last claim). A wrong or missing account is **ignored, never an error**. Rejects if status ≠ Curve. **Joins the open glob, or opens the next one at this slot.** If `limit` is set, rejects when the indicative clearing price is past it (6.8). Escrows the funds: for buys, amount + fee, with the fee recorded. Creates the buyer's token account if missing, paid by the buyer, so delivery never has to. Adds to the open glob's totals in `Launch` and creates the `Order`. Enforces the minimum order size. **Never rejected for timing.** **Previous-order fallback (5.1):** the client can put a `claim` for the caller's previous order in the same transaction, after `place_order` (which can record that order's glob first). One signature, and it is atomic. |
| `record_glob(glob_id)` | anyone (normally the claim-keeper) | `advance()`. Requires `glob_id` to be the pending glob (`GlobStillOpen` if it is the open one). Creates its `Glob` account from `Launch.pending` (the payer fronts the rent), empties the pending slot, then `advance()` again in case the open glob had run past its close. Works even if someone pre-funded the account's address. |
| `claim(order)` | **anyone** (normally the claim-keeper) | Requires the order's glob recorded. Pays the fill and refund (section 6.5) **only to `owner`'s own wallet and token account**. The program checks both. Closes the `Order` (rent to owner) and decrements `unclaimed_count`. If zero, closes the `Glob` (rent to the recorder). Several claims fit in one transaction. |
| `graduate` | anyone | Requires status = Graduating. Creates the AMM pool by CPI with the real quote (minus pool-creation costs) and the computed pool base. Burns LP tokens. Burns any unneeded pool-reserve tokens. Sets status = Graduated. Outstanding claims keep working. |
| `claim_vested` | creator | Nothing until `graduated_slot` + cliff, then linear over `vest_duration_slots` (10). Fails before graduation. |
| `burn_allocation(amount)` | creator | Any phase. Burns `amount` (> 0, at most the allocation still in `vesting_vault`) from the vesting vault and lowers `creator_alloc` by it; the mint's supply drops by the same amount. The schedule then runs over the smaller allocation (10). Permanent. (v0.4) |
| `sweep_fees` | anyone | Moves `fees_accrued` to `ops_account`. |

**No `cancel_order`** (decided, D3). A cancel while the glob is open is a free option. Place early, watch the
totals, cancel if they look bad. That is exactly the last-look game Globber exists to remove.

### 5.1 Automatic delivery: the claim-keeper

Your price isn't known until your glob closes, so the tokens can't be handed over in the transaction that places the
order. Delivery is a second step, and users should never have to do it.

- **Ooze Labs claim-keeper (default path).** An off-chain service watches every active launch. As soon as a glob
  closes it sends `record_glob`, then `claim` for every order in that glob, batched several per transaction. It pays
  transaction fees, about 5,000 lamports per signature shared across the batch, and fronts each `Glob` account's rent
  for a few seconds. The 0.5% fee covers it easily.
- **How it watches (2026-12-29).** It keeps every launch, order and recorded glob in memory, updated over one WebSocket
  (program accounts, program logs, slots). Closed accounts aren't announced on the account stream, so delivered orders
  are removed on the `Claimed` event. A full reread every 2 minutes is the backstop. If the connection drops, goes
  silent for 10 s, or misses an update the reread found, the keeper reconnects, and polls every 2 s until it's back.
- **Operating it.** `--dry-run` simulates every transaction and never sends one. `http://127.0.0.1:9464/metrics` (local
  only, Prometheus format) has passes, sends, failures, alerts, reconnects, undelivered orders and the wallet balance.
- **Alerts.** The keeper raises an alert if a closed glob stays unrecorded, or the open glob overruns its maximum
  length, by more than 10 slots. That is a monitoring signal, not a safety mechanism: nothing is at risk then, the open
  glob just runs long, and anyone can record.
- **The keeper can't steal.** `claim` pays only to the order owner's own wallet and token account, enforced
  on-chain. The keeper never holds user funds or keys. It needs only a small hot wallet for transaction fees.
- **Anyone can run a keeper.** `claim` and `record_glob` are permissionless. If Ooze Labs' keeper stops, any third
  party or the web UI can do the same job.
- **Fallback 1:** a user's next order records the pending glob (passing its account) and claims their previous order
  in the same transaction.
- **Fallback 2:** a "claim" button in the UI calls `claim` directly.
- **Target:** tokens land about 1–2 slots after the glob closes, so 1–3 seconds after placing in the typical case.
- **After graduation** there are no new orders. The keeper delivers any curve orders still outstanding, then has
  nothing left to do for that launch.

### 5.2 Client defaults: limit and deadline on (decided)

Under v0.3 a slow transaction joins whatever glob is open when it lands, possibly at a very different price. A limit
price and a deadline are what protect against that, so **every client sets both by default**: the site, the keeper's
own tools, any bot Ooze Labs ships, and the simulation.
- **Limit:** the glob's expected price with this order in it (the client runs the same clearing math on the open
  glob's current totals), plus a default slippage for buys or minus it for sells, like pump.fun's slippage setting.
  The user can loosen it.
- **Deadline:** a slot, enforced on-chain: the current slot plus 75–150 slots (about 30–60 s). The UI says plainly
  that a transaction that lands later expires instead of executing at whatever the price is then.
- Both are checked when the order lands. A rejected order leaves nothing behind (no account, no escrow), because a
  failed Solana transaction changes nothing.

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

What it protects: you never walk into a glob that is already priced past your limit. A buy limit is a maximum price,
a sell limit a minimum. Both are compared against the price the glob would clear at, counting this order and every
order already in the glob, at the moment the order lands.

Quantity: every admitted order fills in full at the clearing price, except in a capped glob (band or graduation,
6.7), where the capped side fills pro rata and the unfilled part is refunded at claim.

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
Glob g opens at slot o, the slot of its first order. For the opening glob, o is the creation slot, and it uses its own
min, max and threshold (`opening_glob_slots`, `opening_max_slots`, `opening_close_threshold`). It closes at slot c,
defined as:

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

**Opening glob (v0.3, D19).** Min 25, then q = 1/60 per slot, max 150: about 77 slots on average (~31 s). A quarter
close by slot 42 (~17 s), half by 66 (~26 s), three quarters by 107 (~43 s), and 12% run to the forced close at 150
(~60 s). Because the close is memoryless, waiting is never safe: at any slot past the minimum, the glob closes before
the next one with probability 1/60. A bot that waits to see the whole launch's demand before joining risks missing
the batch. A fixed 75-slot window would have given it a known last safe slot.

**Opening glob (v0.4, D24).** Min 150, then q = 1/60 per slot, max 400: about 208 slots on average (~83 s). A quarter
close by slot 167 (~67 s), half by 191 (~76 s), three quarters by 232 (~93 s), and 1.5% run to the forced close at
400 (~2 min 40 s). Max 400 is the program's limit: SlotHashes keeps 512 slots, and the margin past the forced close is
what lets a late recorder still see every flip.

**Cache.** `Launch.open_checked_to` remembers the slots already checked. Hashes never change, so each instruction only
checks the slots that are new since the last one. The worst case, checking a whole 150-slot opening glob at once, costs
about 113k compute units (measured in LiteSVM).

**Late settlement.** If a glob's close slot passes while the previous glob still waits to be recorded (14.4), it
settles when that one is recorded, with the close slot the rule picked. Orders that landed in between are in it.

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

### 8.5 If graduation keeps failing: `reopen_curve`
`graduate` depends on Raydium, which can disable pool creation on its config, upgrade its program, or change fees
or account sizes. If that leaves a launch stuck in Graduating, nobody can trade and the raise sits in the vault.
The escape hatch reopens normal trading:
- Entering Graduating (the glob that reaches the target settles) stores that slot in `graduated_slot`, every time.
- `reopen_curve` is permissionless. It needs status Graduating (so `graduate` hasn't succeeded) and
  now >= `graduated_slot` + `REOPEN_AFTER_SLOTS` (216,000 slots, ~1 day). It sets the status back to Curve and
  zeroes `graduated_slot`; the curve, vaults, fees and unclaimed orders are untouched.
- Then everything works as before. The curve sits exactly on the target, so the clearing accepts a curve *at* the
  target (only one past it is invalid): a sell-dominant glob clears as usual and moves it below the target, and a
  buy-dominant glob fills no buys (all refunded) and graduates again. Reaching the target again means Graduating
  again, with a fresh timer, and the keeper retries `graduate`.
- The keeper raises an ALERT about once a minute while `graduate` keeps failing, and calls `reopen_curve` when due.
- `graduated_slot` means the Graduating entry slot only while Graduating; `graduate` overwrites it with the
  graduation slot (start of the creator's lock), as before.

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
- `create_launch` creates the mint, metadata and launch. It places no order itself, but the client may add the
  creator's `place_order` to the same transaction (v0.4): that buy can only join the opening glob, at its price.
- The **opening glob** is at least `opening_glob_slots` long (default 150 slots, about 60 s, then a random close with
  q = 1/60 per slot, at most 400 slots, about 2 min 40 s; 7.1), so the creator's own order in the same block has no
  edge. The launch is publicly visible and everyone can join the first glob at the same price.
- Optional creator allocation of up to `max_creator_alloc_bps`. It sits in `vesting_vault`, shown publicly, and is
  **locked until graduation** (required by Lemma 3). Nothing unlocks until `graduated_slot + vest_cliff_slots`. From
  then it unlocks linearly and is fully vested `vest_duration_slots` later:
  `vested = alloc · min(now − (graduated_slot + cliff), duration) / duration`; claimable = vested − claimed, floored at
  0. With an allocation the cliff is at least 3 days (648,000 slots, v0.4) and the duration is more than 0. Only the
  creator can claim, into their own token account.
- **Burning (v0.4).** The creator can burn part or all of the allocation still in the vault, at any time, in any phase
  (`burn_allocation`), including all of it in the launch transaction. It lowers `alloc`, so the schedule runs over what
  is left: after a burn that follows claims, nothing is claimable until the schedule catches up with what was already
  claimed. Burned tokens leave the mint's supply, which the UI shows as "burned" (supply drop other than graduation's
  own burn). Locking forever is not an option; burning is the clean version of it.
- No creator fee on volume.

---

## 11. Threats

| # | Threat | What happens | Mitigation and status |
|---|---|---|---|
| **T1** | **Last-look / tailgating** | Order amounts are visible on-chain as they land, so the glob totals are public while it is open. A late arrival can see a large buy and join the same glob. They get the same price as the whale (pushing it up for everyone, whale included), then sell in the next glob near the higher post-glob price. Example on the section 1.2 curve: whale buys 10 SOL. A tailgater adding 10 SOL raises everyone's price from 0.110 to 0.120 and sells next glob for 10.91 SOL (+9.1% before fees). A classic sandwich on a normal curve makes the attacker +18%, so globs roughly halve this, but don't remove it. | **Accepted v1 risk** (decided: no hidden orders). Random close: a late joiner risks missing the glob. No cancels. Fee on both legs. The optional band roughly halves the take in this example (6.7). Victims can set a max price (6.8) so they don't walk into an already-inflated glob. |
| **T2** | **Slot-hash grinding / leader control** | See 7.3. The leader of the closing slot can pick the close and sees all glob orders. With 4-slot leader windows, that is often one entity for the whole glob. | Documented and accepted. Per-launch hash mixing. No VRF (7.4). A future Ooze beacon (7.5). The leader still can't get a better price than other glob members, only information and timing. |
| **T3** | **Graduation dump** | After graduation, trading is continuous. The first sellers on the AMM get the best exit, the same race Globber removes from the curve. Buyers in the crossing glob paid p*, below the pool's opening price, so they have an immediate incentive to sell. | Pool opens at the curve's final spot (no arbitrage gap). Deep pool from a gentle curve (37% of supply at 3×). The race itself is outside Globber's control. State it publicly. No `open_time` delay (D8). |
| **T4** | **Whale concentration** | One buyer can take a large share of the supply. Per-wallet caps don't work because sybils beat them. | Public display: top holders, each glob's largest order share, and any creator allocation. Uniform pricing means a whale pays the same price their buying causes for everyone, with no first-in discount. |
| **T5** | **Settlement griefing** | Someone refuses to settle, or spams to delay settlement. | Settlement is lazy, permissionless and constant-cost. Closing needs no crank. Forced close at max length needs no randomness. Every order closes a due glob itself, and that close always sticks (v0.3). Spamming `place_order` costs fees, rent and the minimum order size. |
| **T6** | **Rent / account bloat** | One `Order` per order, plus one `Glob` per closed glob with undelivered orders. | Users pay their own `Order` rent and get it back at claim. The recorder fronts `Glob` rent and gets it back when the last order claims. `Launch` is a fixed size. Unclaimed orders keep only their owner's rent locked. Minimum order size stops dust orders. |
| T7 | Throughput | Every `place_order` write-locks the launch account. That is the one serialization point, as in v0.2 (dropping the per-glob account removes an account, not the contention). Solana limits compute per writable account per block (about 12M CU), so one launch can take roughly 250 orders per block at ~45k CU each. | Same limit pump.fun has with its curve account. Measured in LiteSVM: ~45k CU for a normal order, ~55k when it also closes and records a glob, ~113k worst case (7.1). Still to measure: throughput under real concurrent load. |
| T8 | Creator edge at launch | Creator sees the mint first, and (v0.4) may put a buy in the launch transaction. | That buy can only join the opening glob, which lasts at least ~60 s with a random end (section 10), so everyone who joins it pays the same price. The creator gets certainty of being in it, not a better price. |
| T9 | Admin / upgrade key | The program upgrade authority could change anything, including escrow handling. | Config admin can't touch funds or existing launches. Upgrade authority: multisig before mainnet, and consider freezing after an audit (decision D13). |
| T10 | Rounding / overflow | Bugs here create or destroy value. | Floor every payout and round the curve in its own favor (Lemmas 1–2). Checked math. Bounds in 6.11. Property tests in deliverable 2. |
| T11 | Limited price protection | A user can't cap the final price if a whale joins their glob **after** them. | **Partly mitigated.** The max/min price at placement (6.8) protects against entering a glob already past your limit. The optional band (6.7) bounds the whole glob's move. A full limit order checked at settlement stays out: eligibility would depend on the price, which depends on eligibility. A whale also pays the price they cause. |
| T12 | Wash volume | Buying and selling in the same glob nets out at one price, so it moves nothing, but it can fake activity (order counts, wallet counts, gross volume). Same-wallet opposite sides in one glob are allowed again since v0.3 (14.7). | Cosmetic only: the price can't be moved and every leg pays the fee, so faking gross volume costs real money while faking counts is nearly free. **Headline stats use what can't be faked: SOL raised (net inflow) and the price chart;** order and wallet counts are secondary (UI, planned 2026-12-12). |
| T13 | **Regulatory** | Launchpads that take public deposits draw regulatory attention in several jurisdictions. | Noted, not assessed. This spec offers no legal conclusions. Get advice before mainnet. |
| **T14** | **Priority-fee race to land in an earlier glob** | Each coin has one writable launch account and one current glob account, and Solana limits writes per account per block (T7). On a hot launch more orders arrive than fit, and validators admit higher priority fees first. **Within a glob position is worthless, but across globs being earlier is worth the price step between this glob and the next.** So in a frenzy people will pay to land one glob earlier. No launchpad can remove the block limit. | Globber shrinks the prize: from "the cheapest price on the whole curve" (pump.fun) to "one glob's price step". **The optional band caps that step at β** (e.g. 10%), which caps what the race is worth. With the band off, the step is unbounded in a frenzy. |
| T15 | Claim-keeper outage | Ooze Labs' keeper stops, so delivery stops. | Funds are never at risk, only delayed. `claim` is permissionless, so anyone or the UI can claim. A user's next order claims their previous one. |
| T17 | Recording stalls | Nobody records a closed glob (keeper down, no client passing the account). | **Can't block trading:** orders keep landing; the open glob just runs past its max until someone records (14.4). Anyone can record, and every order can. The keeper alerts after 10 slots. Pre-funding a `Glob` address to block its creation doesn't work (tested). |
| T18 | Late landing | A transaction that takes ~20 s to land joins a much later glob, at a different price. | The user's limit price and deadline (5.2), on by default in every client. A rejected order leaves nothing behind. |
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
| D8 | Globs min 2 / max 6 slots, q = 1/2, no AMM `open_time` delay. Opening glob: see D19. |
| D9 | Creator allocation cap ~~10%~~ **50% (v0.4, D25)**, locked until graduation; the creator sets the cliff (**at least 3 days, v0.4**) and the linear vest. The UI suggests 3 days, then 30. |
| D10 | Token-2022 with metadata-pointer and metadata extensions only. |
| D11 | ~~Stale glob tag: reject.~~ **Replaced in v0.3 by D20:** orders don't name a glob. |
| D12 | Minimum order 0.001 SOL (sells: equivalent at the current price). |
| D13 | Devnet upgrade authority = the project's devnet key. Multisig before any mainnet talk. |
| D14 | Anchor **1.0.2**, the same as Raydium CPMM, with every Anchor sub-crate pinned to 1.0.2. The program builds with the installed Solana 4.0.1 toolchain (`cargo build-sbf`), so Solana 3.1.10 is not needed. The Anchor CLI upgrade is pending David running it himself (blocked by the auto-mode classifier). |
| D15 | Hand-written 256-bit multiply-divide, no new crate. |
| D16 | Per-glob PDAs instead of a ring (still holds in v0.3: they now hold only closed results). |
| D17 | **Price band:** launch parameter `band_bps`, **default off**, config bounds 2%–50% when on (6.7). |
| D18 | **Automatic delivery:** Ooze Labs claim-keeper, plus claim-on-next-order and a manual fallback (5.1). The keeper stays invisible to users and unnamed (decided 2026-12-05). |
| D19 | **Opening glob (v0.3):** min 25 slots, then q = 1/60 per slot, max 150. About 30 s on average, no known last safe slot. Later globs stay 2–6 slots. Both can change with feedback. **Changed in v0.4 (D24).** |
| D20 | **Orders never name a glob (v0.3):** they join whatever glob is open when they land. Results go through one pending slot in `Launch` into per-glob accounts. |
| D21 | **Nonce-keyed orders;** several orders per user per glob, either side, are allowed (David, 2026-12-05). |
| D22 | **Limit and deadline on by default** in every client (5.2). The deadline is a slot enforced on-chain. |
| D23 | **Keeper alert** when a closed glob stays unrecorded or the open glob overruns, more than 10 slots. |
| D24 | **Opening glob (v0.4):** at least 150 slots (~60 s), then q = 1/60 per slot, max 400 (~2 min 40 s; 3 min would need more than 400 and thin the SlotHashes margin, 7.1). It still opens at creation (David, 2026-12-12). |
| D25 | **Creator allocation up to 50%**, a config value (the program allows up to 50%). |
| D29 | **Graduation cut 5% on top** of the pool target (`GRADUATION_CUT_BPS`): the pool gets the full target, the extra 5% is raised by the curve and swept to ops. |
| D30 | **Stuck graduation reopens trading** after a day (`reopen_curve`, SPEC 8.5): not redemption, not sell-only; the timer restarts every time the target is reached again. |
| D28 | **Launch fee 0.1 SOL**, a program constant (`LAUNCH_FEE`), earned at creation, swept to ops; pays for image hosting. Rent is never refunded. |
| D27 | **Graduation target at least 7 SOL**, a program constant (`MIN_GRADUATION_TARGET`). UI default 20 SOL. Older launches under 7 SOL are flagged HIGH RISK in the UI. |
| D26 | **Minimum lock: nothing unlocks until 3 days after graduation** (648,000 slots, program constant). **Creator burns** of the locked allocation, any time (`burn_allocation`). **Optional creator buy** in the launch transaction (client-side). |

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
   - **v0.3 on devnet (2026-12-05).** Program upgraded in place, config migrated with `migrate_config`. Clients send a
     default limit (25% slippage on this tiny 2–3 SOL test curve) and a 150-slot deadline (5.2).

     | Run | Attempts | Landed | Rejected for timing | Limit price | After graduation |
     |---|---|---|---|---|---|
     | v0.2 baseline (8 wallets, 2 SOL) | 70 | 14 (20%) | **55 (79%)** | – | 1 |
     | v0.3 (8 wallets, 2 SOL) | 19 | 9 (47%) | **0** | 6 | 4 |
     | v0.3 (12 wallets, 3 SOL) | 26 | 18 (69%) | **0** | 3 | 5 |

     - In the 12-wallet run, 16 of the 18 landed orders joined a later glob than the one open when they were sent.
       v0.2 would have rejected them.
     - Opening glob: 71 slots (~28 s), 2 orders. Later globs: median 3 slots, up to 4 orders each.
     - All 13 exact checks passed in both runs.
     - "After graduation" orders were sent while the graduation glob closed; that rejection is correct.
     - **Open item:** over the shared, rate-limited public devnet RPC, the keeper reached each closed glob 20–50
       slots late (it raised alerts as designed). Nothing failed, but delivery took longer than on localnet. A
       production keeper needs a dedicated RPC and account subscriptions instead of polling.
6. Later: minimal web UI.

**Devnet wallet.** A devnet-only keypair lives in `~/globber/keys/` (gitignored, never committed). See
`keys/README.txt` for the address, the keypair file, the seed-phrase file and the project CLI config. Every Globber
Solana command uses `-C ~/globber/keys/solana-cli.yml` (devnet). The global CLI config, which points at mainnet with
`~/.config/solana/id.json`, is never used or changed. The cluster URL and signer pubkey are printed before any deploy
or transaction.

Nothing touches mainnet.

---

## 14. v0.3 change log: orders never go stale

Approved by David on 2026-12-05, with two changes to the proposal: the opening glob got a random close instead of a
fixed 75 slots (D19), and limit plus deadline became client defaults (D22). Sections 3–7, 11 and 12 above now describe
v0.3. This section keeps the measurements and reasoning behind it.

### 14.1 The problem, measured

Today an order must name the glob it joins (`place_order(glob_id, …)`). If that glob closes before the transaction
lands, the order is rejected (D11). On devnet over public RPC, most orders were rejected this way.

Instrumented devnet run (2026-12-05: 8 wallets, a 2 SOL target, 2–6 slot globs; per-order rows in
`keys/sim-devnet/orders-instrumented.csv`):
- 134 attempts. 23 landed, 67 were stale, and 42 failed because the simulation tried buys larger than the wallet held.
  That last group was a simulation bug, now fixed. The earlier "70 of 100 stale" figure was inflated by the same bug.
- **Every stale order hit the same case:** its glob had closed, and no later glob had opened yet. 30 of the 67 were
  already past their glob's maximum length in the state the client read.
- **Landing time:** the median was 5 slots from the state the client read, but about 1 in 4 transactions took 46–53
  slots (about 20 s). In a busy market, a 20-second transaction would miss about ten 2–6 slot globs, not one.
- **Clean baseline** (same workload, simulation bug fixed; `keys/sim-devnet/orders-baseline.csv`): **70 attempts,
  14 landed (20%), 55 stale (79%)**, and 1 arrived after graduation. In 42 of the 55, the glob was already past its
  maximum length in the state the client read: closed, but nobody had settled it yet. Landing: median 6 slots, p90
  47. All 13 exact checks passed again.

There is a second cause. A stale order settles the closed glob, then fails, which rolls the settle back. So the glob
keeps looking open until the claim-keeper settles it, and every order sent in that gap fails too.

Option A ("accept the current or the next glob") fixes the quiet case but not slow transactions in a busy market.
This proposal fixes both.

### 14.2 The rule, in one sentence

**An order joins whatever glob is open when its transaction lands.** It doesn't name a glob, so it can't name the
wrong one. Same glob, same price, as before. A landed order is never rejected for timing.

**Scope of "never rejected for timing".** It means the glob schedule can't reject an order. The user's own guards
still can, on purpose: a deadline that has passed, or a glob already past the limit price (5.2). A guard rejection
fails the whole transaction, including any glob close it would have done. That can't recreate v0.2's stuck-glob
problem: each order has its own guards, so the next order or the keeper closes the glob, and the keeper alerts if
nobody does (D23).

### 14.3 What changes in the accounts

- **`Launch`** also holds:
  - **The open glob's running totals:** id, open slot, min/max length, buy total, sell total, buy-fee total, order
    count. They move out of the `Glob` account, so placing an order no longer writes to a `Glob` account at all.
  - **One "closed, not yet recorded" slot.** It holds the result of the glob that just closed (id, close slot,
    price, effective buy/sell, tokens to buyers, SOL to sellers, fee refund reserve, order count), until that result
    is copied into its `Glob` account. Never more than one.

  `Launch` grows to 484 bytes, a fixed size forever.
- **`Glob`** (`["glob", launch, glob_id]`) now holds only a closed glob's result, for claims. It is **created when the
  result is recorded** and **deleted by the last claim**, which refunds its rent to whoever recorded it. The same
  per-glob-PDA model as D16, with no ring buffer and nothing that grows forever. Usually zero to two exist per launch.
- **`Order`** seeds become **`["order", launch, owner, nonce]`**. The client picks the nonce (a random u64). The
  order stores the `glob_id` it actually joined. Rent is paid by the user and refunded at delivery, as today.

### 14.4 What happens when an order lands

`place_order(nonce, side, amount, limit?, deadline_slot?)`:
1. If `deadline_slot` is set and the current slot is past it, reject. This is the "don't fill me if this lands late"
   guard, on by default in every client (5.2). The blockhash alone would cap lateness at about 60 s.
2. If the open glob has closed (section 7 rule, unchanged):
   - **Settle it in `Launch`.** The curve moves and the price is final immediately. This persists, because the order
     itself no longer fails.
   - Its result goes into the "closed, not yet recorded" slot.
   - A new glob opens at this slot, and this order joins it.
   - **If the slot is still occupied by the glob before** (not recorded yet), the closed glob can't be settled yet,
     so it **stays open** and this order joins it. Recording is permissionless and normally happens within a slot or
     two, so this is rare. When it happens, the glob just runs a bit long.
3. Limit check and escrow, as today, against the glob the order joins (6.8 unchanged).
4. Add to the open glob's totals in `Launch` and create the `Order`.

**Opportunistic recording.** `place_order` takes an optional `Glob` account. If the client passes the right one for
the closed-not-recorded result, the program records it in the same transaction, and the client pays the ~0.0023 SOL
rent and gets it back at the last claim. A wrong or missing account is **ignored, never an error**. This keeps
"never rejected for timing" true.

### 14.5 Recording and delivery

- **`record_glob`** (anyone, normally the claim-keeper): copies the closed-not-recorded result into its `Glob`
  account and empties the slot. It also settles first if needed. The payer fronts the rent and gets it back when the
  last order in that glob is delivered.
- **`claim(order)`** (anyone, normally the claim-keeper): requires the order's glob recorded. Pays only the owner
  (unchanged), closes the `Order` (rent to owner), decrements the count, and closes the `Glob` at zero.
- If the keeper is down: a user's next order records the pending result opportunistically, and the UI's "Claim"
  button works as before. **Users never see rent, records or results.** They see "Filled at X" and tokens in their
  wallet.

### 14.6 Retries and duplicates

The nonce makes retries safe. Re-sending the same order (same nonce) after a timeout can't create a second order,
because the second attempt finds the `Order` account already exists and fails. A failed transaction leaves nothing
behind (Solana transactions are all-or-nothing). Both get explicit tests.

### 14.7 Rules that change or drop

- **D11 (stale tag: reject) is replaced** by 14.2.
- **"One order per user per glob" and "no opposite side in the same glob" are dropped.** With nonce-keyed orders the
  program can't see a user's other orders in the open glob without the client naming them. T12 already says this rule
  is cosmetic: other wallets get around it. A top-up becomes a second order in the same glob, which fills identically.
  *(Confirmed by David, 2026-12-05.)*
- **No cancel, no expiry, no waiting room.** An order is either in a glob or it never landed.
- **T7 (throughput) is unchanged:** `place_order` still write-locks `Launch`, the one serialization point. It no
  longer writes a `Glob`, which saves an account but not contention.
- **T14 is unchanged:** paying to land a glob earlier is still worth one glob's price step, and the band still caps it.

### 14.8 Glob lengths (decided 2026-12-05; the opening glob changed in v0.4, section 15)

- **Opening glob: about 30 s.** The proposal said a fixed 75 slots. As approved: at least 25 slots, then a 1-in-60
  chance per slot, at most 150 (7.1, D19), so it averages about 30 s and nobody knows its last safe slot. The launch
  moment is when sniping happens, so this is where batching matters most. Everyone who buys in it pays one price, and
  a human who clicks "buy" when it goes live lands in the same batch as the bots.
- **Later globs: 2–6 slots, unchanged.** A glob only opens when someone orders, so a quiet launch has no globs and no
  timer. A lone buyer just gets the curve price. Both are config values and can change with feedback.

### 14.9 Tests (all written and passing, 21 in total)

- Order lands after its expected glob closed: joins the next, settle persists.
- Closed-not-recorded slot occupied: the glob extends, then closes correctly once recorded.
- Wrong or missing optional `Glob` account: ignored.
- Same-nonce retry: rejected, no double escrow.
- Failed `place_order`: no `Order` account left.
- `deadline_slot` passed: rejected.
- The full random launch through graduation with vault invariants after every transaction, as before, now with
  stretches where the keeper is slow and orders close globs themselves.
- Pre-funding a `Glob` address can't block recording.
- One user buying twice and selling once in the same glob: each order fills on its own.
- Record, order and claim of the previous order in one transaction (keeper-down fallback).
- The random opening glob closes exactly where an independent computation of the rule says, including across the
  scan cache; the normal 2–6 slot coin flip too.
- Compute units per instruction (7.1, T7).
- Account sizes the keeper relies on, and the v0.2 → v0.3 config migration (admin only).
- Devnet: the same simulation as 14.1. Target: zero timing rejections.

---

## 15. v0.4 change log (approved by David 2026-12-12)

### 15.1 Why
- **The opening glob ran out empty.** On a test launch, the creator's first buy landed about 40 s after creation. The
  30-second opening glob had already closed with no orders, so the first buy got a normal 1-second glob, the opposite
  of what the opening glob is for. David chose a longer opening glob (still opening at creation) over starting it at
  the first order.
- **Creators wanted more room:** allocation up to 50%, a guaranteed lock, and a way to burn.

### 15.2 What changed
- **Config (devnet, `update_config`):** `opening_glob_slots` 150, `opening_max_slots` 400, `opening_close_threshold`
  2^64/60, `max_creator_alloc_bps` 5000. No program change was needed for these.
- **Curve multiple: 1.5×–16×, default 8× (David, 2026-12-12)**, close to pump.fun's ~14.7× for familiarity. The
  simulation tool had been writing 60× into the devnet config since deliverable 5 (a mistake, never decided). What
  sets concentration is the share of the raise: the first 10% of the raise buys 0.1·√M / (1 + 0.1·(√M − 1)) of the
  curve's tokens, about 24% at 8× and 31% at 16× (versus about 46% at 60×). The UI shows it as a slider plus a box,
  with the % rise from the first buy to graduation and that share. 1× is impossible: a flat curve would need an
  infinite virtual reserve (Q0 = G / (√M − 1)).
- **Program:**
  - `create_launch` requires a cliff of at least `MIN_VEST_CLIFF_SLOTS` (648,000 slots) when there is an allocation
    (new error `VestCliffTooShort`).
  - New instruction `burn_allocation(amount)` (new error `BadBurnAmount`, event `AllocationBurned`).
  - `claim_vested` floors claimable at 0, so a burn after claims can't make it fail with an overflow.
  - Account sizes are unchanged (Launch 484, Config 121 bytes), so existing launches, the keeper and the UI keep working.
    New error codes are appended, so the old ones keep their numbers.
- **UI:** an optional "buy at launch" amount (the creator's `place_order` in the launch transaction, no limit or
  deadline since it can only join the opening glob); the 3-day minimum lock; "burn my whole allocation at launch"; a
  public allocation line on the coin page (locked, claimed, burned) and a BURN box for the creator.
- **Time:** the lock is counted in slots. Slots target 400 ms but run a little slower, so 648,000 slots is 3 days or a
  bit more, never less in practice.

### 15.3 Tests
- LiteSVM, 24 in total, all passing: the 21 from 14.9 (the vesting test now uses the 3-day cliff) plus
  - a lock shorter than 3 days is refused; exactly 3 days, or no allocation, is accepted;
  - burns before graduation and after claims: only the creator, never zero or more than what is left, supply drops by
    the burned amount, the schedule runs over the rest, and everything adds up at full vesting;
  - the opening glob with the new settings (min 150, max 400) closes exactly where the rule says.
- Devnet (2026-12-12, program upgraded and config written): the UI's own transaction code created a launch with a 20%
  allocation and a creator buy in one transaction (the buy joined glob 0); a short lock was refused; a quarter of the
  allocation was burned during the curve; the opening glob closed at 160 slots; settle, claim, sell, graduation cap and
  graduation worked; claiming during the lock was refused; the rest was burned after graduation.

### 15.4 Graduation target: minimum 7 SOL (program), UI default 20 (2026-12-12)
After graduation the Raydium pool holds about L = raise − 0.18 SOL. Constant product: a buy of x moves the price by
(1 + x/L)² − 1, and doubling the price takes L·(√2 − 1).

| Raise | Pool | 1 SOL buy moves the price | SOL to double the price |
|---|---|---|---|
| 1 | 0.82 | +393% | 0.34 |
| 5 | 4.82 | +46% | 2.0 |
| 10 | 9.82 | +21% | 4.1 |
| 20 | 19.82 | +10% | 8.2 |
| 85 (pump.fun) | 84.82 | +2% | 35 |

| 7 (minimum) | 6.82 | +31% | 2.8 |

- Below that, a few tenths of a SOL can double or crash a graduated coin: an easy pump-and-dump on followers. It is
  the classic low-liquidity pump-and-dump, not something globs prevent: globs make ordering fair, not liquidity deep.
  The damage is capped by what followers put in, and a small target also makes the curve itself thin before
  graduation. **Enforced by the program:** `MIN_GRADUATION_TARGET` = 7 SOL (constant), error
  `GraduationTargetTooSmall` (David, 2026-12-12). Launches made before this upgrade with smaller targets are flagged
  in the UI in red: "HIGH RISK · LOW LIQUIDITY".
- Default 20 SOL: lively (a 1 SOL buy moves the price ~10%) but reachable for a new venue. pump.fun graduates at ~85 SOL
  and only ~0.2–2% of its coins reach it (2026 reports).
- The UI shows the raise as a slider (7–200) plus a box (any amount), with a label (WILD under 10, LIVELY under 30,
  STEADY under 85, DEEP from 85) and a live line: what a 1 SOL buy does after graduation and what doubling costs.


### 15.5 Launch fee: 0.1 SOL (2026-12-12)

- **What:** `create_launch` moves `LAUNCH_FEE` = 0.1 SOL (a program constant) from the creator into the launch's
  fee vault and sets `fees_accrued` to it. It is earned at once (never refundable) and `sweep_fees` sends it to ops
  with the buy fees. The fee-vault invariant (balance above rent == `fees_accrued + fees_reserved`) still holds.
- **Why:** David's decision. It pays for the launch's image and metadata hosting (IPFS through Filebase, paid by Globber, not by
  the creator) and is revenue. Rent deposits stay in the launch's accounts and are never refunded: those accounts
  (globs, vaults, launch record) are kept for good.
- **Cost of a launch (LiteSVM, measured):** 0.1 SOL fee + 0.01144 SOL rent + 0.00001 SOL signatures = 0.11145 SOL,
  not counting an optional creator buy.
- **Tests:** `launch_fee_is_charged_and_swept_to_ops` (exact cost breakdown, sweep to ops, a creator with rent but
  not the fee is refused and nothing is created). Every other test's vault model starts with the fee in the vault.

### 15.6 Graduation cut: 5% on top of the pool target (2026-12-12)

- **What:** the creator's graduation target T is what the Raydium pool gets (before Raydium's own create fee and
  rents, as before). `create_launch` builds the curve to raise R = floor(T · 10500 / 10000). At graduation the pool's
  share is ceil(R · 10000 / 10500) = T exactly, and the rest (R − T ≈ 5% of T) moves from the trading vault to the
  fee vault as earned fees (`fees_accrued`), swept to ops. Constant `GRADUATION_CUT_BPS` = 500. The `graduate`
  instruction takes the fee vault as a new last account; the `Graduated` event gains `globber_cut`.
- **Why:** David's decision. After graduation Globber earns nothing (the pool is Raydium's, the LP is burned), so the
  cut is Globber's share of a successful coin. Pump.fun took ~6 SOL of ~85 (about 7%) when graduating to Raydium,
  plus ~1% per trade; it dropped that cut once it ran its own exchange (PumpSwap, March 2025). Taking it on top keeps
  the liquidity promise: the 7 SOL minimum still means a 7 SOL pool, and creators lose nothing. Buyers pay ~5% more
  along the curve; the pool still opens at the curve's final price (the pool's tokens are matched to its SOL).
- **Ordering detail:** the cut moves after the last CPI in `graduate` (a direct lamport move must balance before any
  CPI that doesn't list both accounts).
- **Older devnet launches** (made before this upgrade, raise = target) also pay the cut when they graduate: their pool
  is ~4.8% below their target. Test coins only; mainnet starts with the cut.
- **Revenue per graduated coin** (launch fee + 0.5% trading fees on the raise + cut): 7 SOL ≈ 0.49 SOL,
  20 SOL ≈ 1.2 SOL, 50 SOL ≈ 2.9 SOL.
- **Tests:** `graduation_cut_keeps_the_full_pool_target` (7, 20 and 7.123456789 SOL: raise = target + 5%, pool share
  = target exactly, cut earned and swept); every graduation in the suite checks pool + costs + cut = raise.
  Devnet e2e: 7 SOL target → raise 7.35, pool share 7, cut 0.35.
