/-!
# The hand-written 256-bit arithmetic, as a Lean program

A copy of `crates/globber-math/src/u256.rs`, with every shift, mask and wrapping step a 128-bit machine performs:
`x % 2^128` drops the bits that a `u128` shift drops.
-/

namespace Globber.U256

abbrev L : Nat := 2 ^ 64
abbrev W : Nat := 2 ^ 128

/-- `mul_full`: the 256-bit product as (high, low) halves, from four 64-bit limb products. -/
def mulFull (a b : Nat) : Nat × Nat :=
  let a1 := a / L; let a0 := a % L
  let b1 := b / L; let b0 := b % L
  let p00 := a0 * b0
  let p01 := a0 * b1
  let p10 := a1 * b0
  let p11 := a1 * b1
  let mid := p00 / L + p01 % L + p10 % L
  -- `(p00 & LO64) | ((mid & LO64) << 64)`: the two parts share no bits, so `|` is `+`.
  let lo := p00 % L + (mid % L) * L
  let hi := p11 + p01 / L + p10 / L + mid / L
  (hi, lo)

/-- One step of the long division: shift in bit `bit`, subtract `d` if it fits. -/
def divStep (d bit r q : Nat) : Nat × Nat :=
  let carry := r / 2 ^ 127
  let r' := (r * 2) % W + bit
  let q' := (q * 2) % W
  if carry = 1 ∨ r' ≥ d then ((r' + W - d) % W, q' + 1) else (r', q')

/-- The loop `while i > 0`, with `i` bits of `lo` left to read. -/
def divLoop (lo d : Nat) : Nat → Nat → Nat → Nat
  | 0, _, q => q
  | i + 1, r, q =>
    let (r', q') := divStep d (lo / 2 ^ i % 2) r q
    divLoop lo d i r' q'

/-- `mul_div`. -/
def mulDiv (a b d : Nat) : Option Nat :=
  if d = 0 then none
  else
    let (hi, lo) := mulFull a b
    if hi = 0 then some (lo / d)
    else if hi ≥ d then none
    else some (divLoop lo d 128 hi 0)

/-- `mul_div_ceil`. -/
def mulDivCeil (a b d : Nat) : Option Nat := do
  let q ← mulDiv a b d
  if mulFull q d = mulFull a b then some q
  else if q + 1 < W then some (q + 1) else none

/-- `cmp_products`: compare (high, low) pairs, high half first. -/
def cmpProducts (a b c d : Nat) : Ordering :=
  let x := mulFull a b
  let y := mulFull c d
  (compare x.1 y.1).then (compare x.2 y.2)

end Globber.U256
