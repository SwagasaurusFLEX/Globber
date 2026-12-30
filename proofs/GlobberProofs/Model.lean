/-!
# The Globber clearing math, as a Lean program

A line-by-line copy of `crates/globber-math/src/clear.rs`. It uses no library, so it also compiles to the
program that is compared with the Rust crate on recorded cases (`Parity.lean`).

Numbers are Lean's `Nat` (unbounded). Where the Rust code can fail on size, the model returns the same error.
Where the Rust code casts with `as u64`, the model keeps the low 64 bits, as Rust does. Rust's plain `+ - *`
panic when they overflow (`overflow-checks = true`); `Bounds.lean` proves they never do within the program's limits.
-/

namespace Globber

inductive MathError
  | Overflow | InvalidCurve | AlreadyGraduated | EmptyGlob | BadOrder | BadParams | CapSearch
  deriving DecidableEq, Repr

abbrev Res := Except MathError

deriving instance DecidableEq for Except

abbrev BPS : Nat := 10000
abbrev MAX_GLOB_TOTAL : Nat := 2 ^ 62
abbrev MAX_CAP_STEPS : Nat := 8
abbrev U64 : Nat := 2 ^ 64
abbrev U128 : Nat := 2 ^ 128

/-- `x as u64`. -/
def asU64 (x : Nat) : Nat := x % U64

/-- `u256::mul_div(..).ok_or(Overflow)`: floor(a * b / d), an error if d = 0 or the result needs more than 128 bits.
`U256.lean` proves that the hand-written 256-bit routine computes this. -/
def mulDiv (a b d : Nat) : Res Nat :=
  if d = 0 then .error .Overflow
  else if a * b / d < U128 then .ok (a * b / d) else .error .Overflow

/-- `u256::mul_div_ceil`. -/
def mulDivCeil (a b d : Nat) : Res Nat := do
  let q ← mulDiv a b d
  if q * d = a * b then .ok q
  else if q + 1 < U128 then .ok (q + 1) else .error .Overflow

structure Curve where
  quote : Nat
  base : Nat
  deriving DecidableEq, Repr

structure ClearParams where
  graduationQuote : Nat
  bandBps : Nat
  deriving DecidableEq, Repr

inductive Cap | None | BandBuys | BandSells | Graduation
  deriving DecidableEq, Repr

structure Clearing where
  buyTotal : Nat
  sellTotal : Nat
  buyEff : Nat
  sellEff : Nat
  priceNum : Nat
  priceDen : Nat
  tokensToBuyers : Nat
  quoteToSellers : Nat
  curveBefore : Curve
  curveAfter : Curve
  cap : Cap
  deriving DecidableEq, Repr

/-- `quote_after`: Q + x - floor(s_e * (Q + x) / (T + s_e)). -/
def quoteAfter (c : Curve) (se x : Nat) : Res Nat := do
  let qs ← mulDiv se (c.quote + x) (c.base + se)
  .ok (c.quote + x - qs)

/-- The first loop of the graduation search: step down while past the target. `steps` counts both loops. -/
def stepDown (cv : Curve) (se c x steps : Nat) : Res (Nat × Nat) := do
  let qa ← quoteAfter cv se x
  if qa > c then
    if steps + 1 > MAX_CAP_STEPS then .error .CapSearch
    else stepDown cv se c (x - 1) (steps + 1)
  else .ok (x, steps)
termination_by MAX_CAP_STEPS - steps

/-- The second loop: step up while one more unit still fits. -/
def stepUp (cv : Curve) (se c be x steps : Nat) : Res Nat := do
  if x < be then
    let qa ← quoteAfter cv se (x + 1)
    if qa ≤ c then
      if steps + 1 > MAX_CAP_STEPS then .error .CapSearch
      else stepUp cv se c be (x + 1) (steps + 1)
    else .ok x
  else .ok x
termination_by MAX_CAP_STEPS - steps

/-- Step 1 of `clear`, the price band: effective buys, effective sells, cap. -/
def applyBand (q t band b s : Nat) : Res (Nat × Nat × Cap) :=
  if band > 0 then
    if (q + b) * BPS * t > q * (BPS + band) * (t + s) then do
      let bound ← mulDiv (q * (BPS + band)) (t + s) (BPS * t)
      .ok (asU64 (min (bound - q) b), s, .BandBuys)
    else if (q + b) * (BPS + band) * t < BPS * q * (t + s) then do
      let bound ← mulDiv ((q + b) * (BPS + band)) t (BPS * q)
      .ok (b, asU64 (min (bound - t) s), .BandSells)
    else .ok (b, s, .None)
  else .ok (b, s, .None)

/-- Step 2 of `clear`, the graduation target: effective buys, cap. -/
def applyGraduation (cv : Curve) (c be se : Nat) (cap : Cap) : Res (Nat × Cap) := do
  let qa ← quoteAfter cv se be
  if qa ≥ c then
    let bound ← mulDiv c (cv.base + se) cv.base
    let (x, steps) ← stepDown cv se c (asU64 (min (bound - cv.quote) be)) 0
    let x ← stepUp cv se c be x steps
    .ok (x, .Graduation)
  else .ok (be, cap)

/-- Step 3 of `clear`, the uniform price and the new curve. -/
def settle (cv : Curve) (b s be se : Nat) (cap : Cap) : Res Clearing := do
  let pn := cv.quote + be
  let pd := cv.base + se
  let tb ← mulDiv be pd pn
  let qs ← mulDiv se pn pd
  if pn - qs ≥ U64 ∨ pd - tb ≥ U64 then .error .Overflow
  else if pd - tb = 0 then .error .InvalidCurve
  else .ok {
    buyTotal := b, sellTotal := s, buyEff := be, sellEff := se, priceNum := pn, priceDen := pd
    tokensToBuyers := asU64 tb, quoteToSellers := asU64 qs
    curveBefore := cv, curveAfter := ⟨pn - qs, pd - tb⟩, cap := cap }

/-- `clear`: clear one glob with buy total `b` and sell total `s`. -/
def clear (cv : Curve) (p : ClearParams) (b s : Nat) : Res Clearing :=
  if cv.quote = 0 ∨ cv.base = 0 then .error .InvalidCurve
  else if cv.quote > p.graduationQuote then .error .AlreadyGraduated
  else if b = 0 ∧ s = 0 then .error .EmptyGlob
  else if b > MAX_GLOB_TOTAL ∨ s > MAX_GLOB_TOTAL then .error .Overflow
  else do
    let (be, se, cap) ← applyBand cv.quote cv.base p.bandBps b s
    let (be, cap) ← applyGraduation cv p.graduationQuote be se cap
    settle cv b s be se cap

structure BuyerFill where
  tokens : Nat
  quoteRefund : Nat
  feeRefund : Nat
  deriving DecidableEq, Repr

structure SellerFill where
  gross : Nat
  fee : Nat
  quoteNet : Nat
  baseRefund : Nat
  deriving DecidableEq, Repr

/-- `buy_fee`: ceil(amount * fee_bps / 10000). -/
def buyFee (amount feeBps : Nat) : Nat := asU64 ((amount * feeBps + (BPS - 1)) / BPS)

/-- `buyer_fill`. -/
def buyerFill (c : Clearing) (amount feePaid : Nat) : Res BuyerFill :=
  if amount > c.buyTotal ∨ c.buyTotal = 0 then .error .BadOrder
  else if c.buyTotal * c.priceNum ≥ U128 then .error .Overflow
  else do
    let tokens ← mulDiv (amount * c.buyEff) c.priceDen (c.buyTotal * c.priceNum)
    let unfilled := c.buyTotal - c.buyEff
    .ok ⟨asU64 tokens, asU64 (amount * unfilled / c.buyTotal), asU64 (feePaid * unfilled / c.buyTotal)⟩

/-- `seller_fill`. -/
def sellerFill (c : Clearing) (amount feeBps : Nat) : Res SellerFill :=
  if amount > c.sellTotal ∨ c.sellTotal = 0 then .error .BadOrder
  else if c.sellTotal * c.priceDen ≥ U128 then .error .Overflow
  else do
    let g ← mulDiv (amount * c.sellEff) c.priceNum (c.sellTotal * c.priceDen)
    let gross := asU64 g
    let f ← mulDivCeil gross feeBps BPS
    let fee := asU64 f
    .ok ⟨gross, fee, gross - fee, asU64 (amount * (c.sellTotal - c.sellEff) / c.sellTotal)⟩

/-- `buy_fees_earned`. -/
def buyFeesEarned (c : Clearing) (feeTotal : Nat) : Nat :=
  if c.buyTotal = 0 then feeTotal
  else feeTotal - asU64 (feeTotal * (c.buyTotal - c.buyEff) / c.buyTotal)

/-- `limit_ok`: may an order with this limit price (lq quote per lb base) be placed? -/
def limitOk (cv : Curve) (p : ClearParams) (gb gs : Nat) (sell : Bool) (amount lq lb : Nat) : Res Bool :=
  if lb = 0 then .error .BadOrder
  else
    let b := if sell then gb else gb + amount
    let s := if sell then gs + amount else gs
    if b ≥ U64 ∨ s ≥ U64 then .error .Overflow
    else do
      let c ← clear cv p b s
      .ok (if sell then decide (lq * c.priceDen ≤ c.priceNum * lb) else decide (c.priceNum * lb ≤ lq * c.priceDen))

end Globber
