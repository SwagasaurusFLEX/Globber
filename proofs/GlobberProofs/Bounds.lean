import GlobberProofs.Fairness
import GlobberProofs.U256

/-! # No arithmetic panics, and the limits hold for a whole launch

Rust's plain `+`, `-`, `*` abort the transaction if they overflow. An abort inside `clear` would freeze a launch, so it
matters that none can happen. `clear_facts` already shows the model returns no error. Here: the intermediate steps.
-/

namespace Globber

/-- Every unchecked product and sum in `clear` fits in 128 bits. `be`, `se`, `x` are any values up to the totals. -/
theorem clear_products_fit {cv : Curve} {p : ClearParams} {b s : ℕ} (h : Bounds cv p b s) :
    (cv.quote + b) * BPS < U128 ∧ cv.quote * (BPS + p.bandBps) < U128 ∧ (cv.quote + b) * (BPS + p.bandBps) < U128 ∧
      BPS * cv.base < U128 ∧ BPS * cv.quote < U128 ∧
      ∀ x ≤ b, ∀ se ≤ s, cv.quote + x < U64 ∧ cv.base + se < U64 := by
  obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8, -⟩ := h
  simp only [MAX_GLOB_TOTAL] at h7 h8
  have k : ∀ x y : ℕ, x ≤ 2 ^ 63 → y ≤ 2 ^ 17 → x * y < U128 := fun x y hx hy =>
    lt_of_le_of_lt (Nat.mul_le_mul hx hy) (by norm_num)
  refine ⟨k _ _ (by omega) (by norm_num), k _ _ (by omega) (by simp only [BPS]; omega),
    k _ _ (by omega) (by simp only [BPS]; omega), ?_, ?_, fun x hx se hse => ?_⟩
  · rw [Nat.mul_comm]; exact k _ _ (by omega) (by norm_num)
  · rw [Nat.mul_comm]; exact k _ _ (by omega) (by norm_num)
  · simp only [U64]; omega

/-- The three subtractions `bound - Q`, `bound - T`, `start - Q` never go below zero. -/
theorem clear_subtractions (q t band b s c se : ℕ) (hq : 0 < q) (ht : 0 < t) (hqc : q ≤ c) :
    q ≤ q * (BPS + band) * (t + s) / (BPS * t) ∧ t ≤ (q + b) * (BPS + band) * t / (BPS * q) ∧
      q ≤ c * (t + se) / t := by
  refine ⟨?_, ?_, ?_⟩
  · rw [Nat.le_div_iff_mul_le (by positivity)]
    calc q * (BPS * t) = q * BPS * t := by ring
      _ ≤ _ := Nat.mul_le_mul (Nat.mul_le_mul_left _ (by omega)) (by omega)
  · rw [Nat.le_div_iff_mul_le (by positivity)]
    calc t * (BPS * q) = q * BPS * t := by ring
      _ ≤ _ := Nat.mul_le_mul_right _ (Nat.mul_le_mul (by omega) (by omega))
  · rw [Nat.le_div_iff_mul_le ht]; exact Nat.mul_le_mul hqc (by omega)

/-- **The graduation cap is a closed form.** The buys that fill are exactly `min(⌊C(T+S_e)/T⌋ - Q, buys allowed by the
band)`, so the search loops in the Rust code, and their step limit, are never needed. -/
theorem graduation_closed_form {cv : Curve} {p : ClearParams} {b s : ℕ} {c : Clearing} (h : Bounds cv p b s)
    (hc : clear cv p b s = .ok c) (hg : c.cap = .Graduation) :
    ∃ limit ≤ b, c.buyEff = min (p.graduationQuote * (cv.base + c.sellEff) / cv.base - cv.quote) limit := by
  have f := facts_of_ok h hc
  obtain ⟨limit, h1, h2, h3⟩ := graduation_tight h hc hg
  have h4 := (graduation_exact h hc).2
  have hQ := f.quote_flow
  have hq := f.quote
  rw [f.priceNum, f.priceDen] at hq
  have h5 : cv.quote + c.buyEff - c.sellEff * (cv.quote + c.buyEff) / (cv.base + c.sellEff) ≤ p.graduationQuote := by
    omega
  rw [after_le_iff _ _ _ _ h.base_pos, ← Nat.le_div_iff_mul_le h.base_pos] at h5
  refine ⟨limit, h1, ?_⟩
  by_cases hlt : c.buyEff < limit
  · have h6 := h3 hlt
    rw [← not_le, after_le_iff _ _ _ _ h.base_pos, ← Nat.le_div_iff_mul_le h.base_pos] at h6
    omega
  · omega

/-- The plain products in `buyer_fill`, `seller_fill` and `buy_fee` fit in 128 bits. -/
theorem fill_products_fit {a x : ℕ} (ha : a ≤ 2 ^ 64) (hx : x ≤ 2 ^ 62) :
    a * x < U128 ∧ ∀ f < 2 ^ 16, a * f + (BPS - 1) < U128 := by
  constructor
  · exact lt_of_le_of_lt (Nat.mul_le_mul ha hx) (by norm_num)
  · intro f hf
    have := Nat.mul_le_mul ha hf.le
    simp only [U128, BPS]; omega

/-- **The 256-bit product fits in its two halves.** -/
theorem mulFull_fits {a b : ℕ} (ha : a < U256.W) (hb : b < U256.W) : (U256.mulFull a b).1 < U256.W := by
  obtain ⟨h1, -⟩ := U256.mulFull_spec a b
  have : a * b < U256.W * U256.W := Nat.mul_lt_mul'' ha hb
  exact Nat.lt_of_mul_lt_mul_right (lt_of_le_of_lt (by omega : (U256.mulFull a b).1 * U256.W ≤ a * b) this)

/-- `buy_fee` is the exact fee rounded up. -/
theorem buyFee_spec {a f : ℕ} (ha : a < U64) (hf : f ≤ BPS) :
    a * f ≤ buyFee a f * BPS ∧ buyFee a f * BPS < a * f + BPS ∧ buyFee a f ≤ a := by
  have h1 : a * f ≤ a * BPS := Nat.mul_le_mul_left _ hf
  simp only [BPS] at *
  have h2 : (a * f + (10000 - 1)) / 10000 ≤ a := by omega
  unfold buyFee
  rw [asU64_of_lt (lt_of_le_of_lt h2 ha)]
  simp only [Nat.reduceSub]; omega

/-- What holds for a launch between globs: `q0`, `t0` are its starting curve, `C` its graduation quote. -/
structure LaunchInv (q0 t0 C : ℕ) (cv : Curve) : Prop where
  quote_ge : q0 ≤ cv.quote
  quote_le : cv.quote ≤ C
  base_pos : 0 < cv.base
  base_le : cv.base ≤ t0
  product : q0 * t0 ≤ cv.quote * cv.base

/-- A launch as `derive_launch` creates it. -/
structure GoodLaunch (q0 t0 : ℕ) (p : ClearParams) : Prop where
  q0_pos : 0 < q0
  t0_pos : 0 < t0
  q0_le : q0 ≤ p.graduationQuote
  grad_le : p.graduationQuote ≤ 2 ^ 62
  t0_le : t0 ≤ 2 ^ 62
  band_lt : p.bandBps < 2 ^ 16

theorem launch_start {q0 t0 : ℕ} {p : ClearParams} (g : GoodLaunch q0 t0 p) :
    LaunchInv q0 t0 p.graduationQuote ⟨q0, t0⟩ := ⟨le_rfl, g.q0_le, g.t0_pos, le_rfl, le_rfl⟩

/-- **From the first glob to the last.** Whatever trades, every glob clears without error, and the launch stays inside
the limits every theorem here needs. `hs`: sellers can only bring tokens the curve has paid out, because all others
are locked until graduation (SPEC 6.6). -/
theorem launch_step {q0 t0 b s : ℕ} {p : ClearParams} {cv : Curve} (g : GoodLaunch q0 t0 p)
    (i : LaunchInv q0 t0 p.graduationQuote cv) (hb : b ≤ MAX_GLOB_TOTAL) (hs : cv.base + s ≤ t0)
    (hne : ¬ (b = 0 ∧ s = 0)) :
    Bounds cv p b s ∧ ∃ c, clear cv p b s = .ok c ∧ LaunchInv q0 t0 p.graduationQuote c.curveAfter := by
  have hB : Bounds cv p b s := {
    quote_pos := lt_of_lt_of_le g.q0_pos i.quote_ge, base_pos := i.base_pos, quote_le := i.quote_le
    grad_le := g.grad_le, base_le := le_trans i.base_le g.t0_le, band_lt := g.band_lt, buys_le := hb
    sells_le := by have := g.t0_le; simp only [MAX_GLOB_TOTAL]; omega
    nonempty := hne }
  obtain ⟨c, hc, f⟩ := clear_facts hB
  obtain ⟨h1, h2, h3⟩ := solvency hB hc g.t0_pos i.product hs
  exact ⟨hB, c, hc, h1, (graduation_exact hB hc).2, f.after_pos, h2, h3⟩

end Globber
