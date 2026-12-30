# Globber proofs

Machine-checked proofs, in Lean 4, about how a glob is priced and when it closes.

**In plain words.** We wrote Globber's clearing math as a Lean program and proved that, for every possible glob within
the program's limits: there is exactly one clearing price; everyone in the glob gets that price, whatever order their
orders landed in; all money and tokens are accounted for, with rounding never creating any; and the price band and
graduation target hold. We also proved that the close rule picks one definite slot. Lean's checker verifies every step.
The Lean program is a hand-made copy of the Rust code, tested to give identical answers on more than 300,000 recorded
cases. The proofs cover the math, not the whole deployed program.

## Check it yourself

    proofs/check.sh

Needs `cargo`, `node` and [Lean](https://lean-lang.org/install/) (`elan` reads the version from `lean-toolchain`).
The first run downloads
Lean and a prebuilt Mathlib (about 12 GB on disk) and compiles the Rust dependencies, so it takes longer.
## Version these claims refer to

| | |
|---|---|
| Globber (proofs, Rust math, program) | commit [`9f31e266c61d51cfd6eff7ccbcd28fda18ec5879`](https://github.com/SwagasaurusFLEX/Globber/tree/9f31e266c61d51cfd6eff7ccbcd28fda18ec5879) |
| Lean | 4.37.1, commit `6be762c4573d467cf3159beda61a8e74cc269a36` |
| Mathlib | v4.37.1, commit `58f6e1abecd1dd1ec62c854c5c1d0aa266502bcf` (all packages: `lake-manifest.json`) |

After changing the math or the proofs, run `check.sh` and update the commit here.

The script runs the Rust tests, compiles the proofs, fails on `sorry` or any axiom beyond Lean's standard three
(`propext`, `Classical.choice`, `Quot.sound`), replays the proofs with `leanchecker`, and compares Rust, Lean and
JavaScript case by case.

## What is proven

"Within limits" means what `Bounds` in `Clear.lean` says: reserves above zero, curve not past its target, base reserve
and target at most 2^62, glob totals at most 2^62. `create_launch` allows less than that, and `launch_step` proves a launch
that starts inside the limits stays inside.

| Claim | Theorem | File |
|---|---|---|
| Every non-empty glob within limits clears: no error, no overflow | `clear_facts`, `clear_products_fit`, `clear_subtractions` | Clear, Bounds |
| Exactly one clearing price exists, (Q+B)/(T+S) | `clearing_price_unique`, `direction` | Fairness |
| The price the program stores is that price, for the amounts it fills | `stored_price_is_clearing` | Fairness |
| Reordering a glob's orders changes nothing for anyone | `order_independence` | Fairness |
| Everyone gets the same price, within one unit of rounding | `uniform_price` | Fairness |
| Splitting an order across wallets never gets more | `splitting_never_gains` | Fairness |
| Quote, tokens and fees all add up; the dust left over is at most one unit per order | `conservation` | Fairness |
| No order is paid more than its exact share | `buyer_not_overpaid`, `seller_not_overpaid` | Fairness |
| The curve never loses value: Q'T' ≥ QT | `curve_never_loses` | Fairness |
| The price stays inside the band, and the band cuts no more than it must | `band_holds`, `band_tight` | Fairness |
| Graduation lands exactly on the target, and fills as many buys as fit | `graduation_exact`, `graduation_tight`, `graduation_closed_form` | Fairness, Bounds |
| A graduating glob fills its sells completely | `graduation_fills_sells` | Fairness |
| An order with a limit is admitted only if the glob's price, counting it, is within the limit | `limit_respected` | Fairness |
| The curve never owes more SOL than it took in | `solvency`, `launch_step` | Fairness, Bounds |
| The hand-written 256-bit arithmetic is exact | `mulDiv_spec`, `mulDiv_model`, `mulDivCeil_model`, `cmpProducts_spec` | U256 |
| The rule picks exactly one close slot | `isCloseSlot_exists`, `isCloseSlot_unique` | Close |
| Whether a glob is closed does not depend on how often `advance` ran | `closed_iff` | Close |
| The recorded slot is the rule's, if recorded within 512 slots of it | `close_slot_exact` | Close |
| Recorded later than that, it can only be a later slot, never past the forced close | `close_slot_late` | Close |
| Expired hashes never change whether a glob is closed, so never which orders it holds | `expired_hashes_same_orders` | Close |
| The SlotHashes binary search finds an entry exactly when it exists | `search_spec` | Close |

## Limits of these statements

- **Rounding.** "Same price" and "adds up" are exact up to rounding down by less than one base unit per payout. The
  leftover stays in the vault.
- **Tiny curves.** `band_holds` needs at least 10,000 + band units in each reserve, and `graduation_fills_sells` twice
  that. Below it, one unit of rounding can cross the edge. Real launches hold billions.
- **Limit prices** are checked when an order is placed. Later orders in the same glob can still move the price past them.
- **Late recording.** Solana keeps 512 slot hashes, about 3.5 minutes. If nobody touches a launch for longer than that after a
  glob closes, the recorded `close_slot` can be later than the rule's. That changes only this label, never which orders are
  in the glob or the price: if nobody touched the launch, no orders came in, and the first order to arrive finds the glob
  closed (`closed_iff`, `expired_hashes_same_orders`). The program uses `close_slot` in no price or payout.
- **A glob waiting its turn.** While the previous glob's result is not recorded yet, `advance` does nothing (SPEC 7.1, "Late
  settlement"). Orders placed in that time still join the open glob, even after its close slot. So here a late record does
  let more orders in, and they count toward the price. Everyone in the glob still gets that one price. The close theorems are
  about the calls of `advance` that do run the check.

## What we assume

1. **The Lean model matches the Rust code.** It is a copy made by hand. The evidence is testing, not proof: identical
   results, field by field, on every recorded case, including tiny, extreme and invalid inputs.
2. **SlotHashes** (`Sees` in `Close.lean`): its entries are true, sorted, and include every unskipped slot of the last 512.
3. **Sellers bring only tokens the curve paid out** (`hs` in `solvency` and `launch_step`): all others are locked until
   graduation. That is the job of the token accounts and the program, and is not proven here.
4. Lean itself, and the Rust compiler.

## What is not covered

- The rest of the program: accounts, signatures, token transfers, fees leaving the vaults, claims being paid once,
  graduation into Raydium, admin powers.
- The compiled on-chain bytecode.
- Randomness. The coin flip is treated as a given yes/no per slot. We do not prove it is unpredictable, and it is not
  fully: the leader of a slot can influence that slot's hash (SPEC 7.3).
- How launch parameters are derived (`derive_launch`), and whether a launch is a good buy.

## Files

- `GlobberProofs/Model.lean`, `U256Model.lean`, `CloseModel.lean`: the models. Compare them with `clear.rs`, `u256.rs`, `oracle.rs`.
- `Arith`, `U256`, `Clear`, `Fairness`, `Bounds`, `Close`: the proofs.
- `Parity.lean`: runs the models on recorded cases. `Audit.lean`: lists what each theorem rests on.

If you change the Rust math, change the model with it: `check.sh` fails until they agree again. If a listed answer in
`ui/test/vectors/sample.jsonl` is meant to change, record it again too.
