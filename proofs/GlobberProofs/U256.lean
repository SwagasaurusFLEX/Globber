import GlobberProofs.U256Model
import GlobberProofs.Model
import Mathlib.Tactic

/-! # The hand-written 256-bit arithmetic is exact

For all 128-bit inputs, the limb-by-limb code gives the mathematical answer.
-/

namespace Globber.U256

theorem mulFull_spec (a b : ℕ) : (mulFull a b).1 * W + (mulFull a b).2 = a * b ∧ (mulFull a b).2 < W := by
  have hL : 0 < L := by norm_num
  have hW : W = L * L := by norm_num
  unfold mulFull
  simp only
  have ha := Nat.div_add_mod a L
  have hb := Nat.div_add_mod b L
  set a1 := a / L; set a0 := a % L; set b1 := b / L; set b0 := b % L
  have h00 := Nat.div_add_mod (a0 * b0) L
  have h01 := Nat.div_add_mod (a0 * b1) L
  have h10 := Nat.div_add_mod (a1 * b0) L
  have l00 := Nat.mod_lt (a0 * b0) hL
  set x := a0 * b0 / L; set xr := a0 * b0 % L
  set y := a0 * b1 / L; set yr := a0 * b1 % L
  set z := a1 * b0 / L; set zr := a1 * b0 % L
  have hm := Nat.div_add_mod (x + yr + zr) L
  have lm := Nat.mod_lt (x + yr + zr) hL
  set m := (x + yr + zr) / L; set mr := (x + yr + zr) % L
  rw [hW]
  generalize L = l at *
  constructor
  · rw [← ha, ← hb]
    zify at *
    linear_combination l * hm + h00 + l * h01 + l * h10
  · nlinarith

theorem mulFull_eq {a b c d : ℕ} (h : mulFull a b = mulFull c d) : a * b = c * d := by
  rw [← (mulFull_spec a b).1, ← (mulFull_spec c d).1, h]

theorem divStep_spec {d bit r q : ℕ} (hd : d < W) (hr : r < d) (hbit : bit < 2) (hq : q < 2 ^ 127) :
    ∃ e, (divStep d bit r q).2 = 2 * q + e ∧ 2 * r + bit = e * d + (divStep d bit r q).1 ∧
      (divStep d bit r q).1 < d ∧ e < 2 := by
  have hq' : q * 2 % W = q * 2 := Nat.mod_eq_of_lt (by unfold W; omega)
  unfold divStep
  simp only [hq']
  unfold W at *
  by_cases hc : r / 2 ^ 127 = 1
  · rw [ite_eq_left (Or.inl hc)]
    refine ⟨1, by simp only; omega, ?_, ?_, by omega⟩ <;> simp only <;> omega
  · by_cases hge : r * 2 % 2 ^ 128 + bit ≥ d
    · rw [ite_eq_left (Or.inr hge)]
      refine ⟨1, by simp only; omega, ?_, ?_, by omega⟩ <;> simp only <;> omega
    · rw [ite_eq_right (by tauto)]
      refine ⟨0, by simp only; omega, ?_, ?_, by omega⟩ <;> simp only <;> omega

theorem divLoop_spec {lo d : ℕ} (hd : d < W) : ∀ i r q, i ≤ 128 → r < d → q < 2 ^ (128 - i) →
    divLoop lo d i r q = q * 2 ^ i + (r * 2 ^ i + lo % 2 ^ i) / d := by
  intro i
  induction i with
  | zero => intro r q _ hr _; simp [divLoop, Nat.mod_one, Nat.div_eq_of_lt hr]
  | succ i ih =>
    intro r q hi hr hq
    have hq127 : q < 2 ^ 127 :=
      lt_of_lt_of_le hq (Nat.pow_le_pow_right (by norm_num) (by omega))
    obtain ⟨e, h1, h2, h3, h4⟩ := divStep_spec (bit := lo / 2 ^ i % 2) hd hr (Nat.mod_lt _ (by norm_num)) hq127
    unfold divLoop
    simp only
    have hpow : 2 ^ (128 - i) = 2 * 2 ^ (128 - (i + 1)) := by
      rw [← pow_succ']; congr 1; omega
    rw [ih _ _ (by omega) h3 (by rw [h1, hpow]; omega), h1]
    have hmod : lo % 2 ^ (i + 1) = lo / 2 ^ i % 2 * 2 ^ i + lo % 2 ^ i := by
      rw [pow_succ, Nat.mod_mul]; ring
    have hnum : r * 2 ^ (i + 1) + lo % 2 ^ (i + 1) =
        ((divStep d (lo / 2 ^ i % 2) r q).1 * 2 ^ i + lo % 2 ^ i) + e * 2 ^ i * d := by
      rw [hmod, pow_succ]
      calc _ = (2 * r + lo / 2 ^ i % 2) * 2 ^ i + lo % 2 ^ i := by ring
        _ = _ := by rw [h2]; ring
    rw [hnum, Nat.add_mul_div_right _ _ (by omega : 0 < d), pow_succ]
    ring

/-- `mul_div` returns floor(a b / d) when it fits in 128 bits, and nothing otherwise. -/
theorem mulDiv_spec {a b d : ℕ} (hd0 : 0 < d) (hd : d < W) :
    mulDiv a b d = if a * b / d < W then some (a * b / d) else none := by
  obtain ⟨h1, h2⟩ := mulFull_spec a b
  unfold mulDiv
  rw [ite_eq_right (by omega)]
  simp only
  set hi := (mulFull a b).1
  set lo := (mulFull a b).2
  rw [← h1]
  by_cases h0 : hi = 0
  · rw [ite_eq_left h0, h0, ite_eq_left (lt_of_le_of_lt (Nat.div_le_self _ _) (by simpa using h2))]; simp
  · rw [ite_eq_right h0]
    by_cases hge : hi ≥ d
    · rw [ite_eq_left hge, ite_eq_right]
      rw [not_lt, Nat.le_div_iff_mul_le hd0]; nlinarith
    · rw [ite_eq_right hge, divLoop_spec hd 128 hi 0 le_rfl (by omega) (by norm_num), ite_eq_left]
      · simp only [Nat.zero_mul, Nat.zero_add]
        rw [Nat.mod_eq_of_lt h2]
      · rw [Nat.div_lt_iff_lt_mul hd0]
        have : hi + 1 ≤ d := by omega
        nlinarith

/-- The Rust routine and the `mulDiv` used in the clearing model are the same function. -/
theorem mulDiv_model {a b d : ℕ} (hd : d < W) :
    Globber.mulDiv a b d = match mulDiv a b d with | some r => .ok r | none => .error .Overflow := by
  unfold Globber.mulDiv
  by_cases h0 : d = 0
  · simp [h0, mulDiv]
  · rw [ite_eq_right h0, mulDiv_spec (by omega) hd]
    by_cases h : a * b / d < W
    · rw [ite_eq_left h, ite_eq_left h]
    · rw [ite_eq_right h, ite_eq_right h]

theorem mulFull_inj {a b c d : ℕ} : mulFull a b = mulFull c d ↔ a * b = c * d := by
  refine ⟨mulFull_eq, fun h => ?_⟩
  obtain ⟨h1, h2⟩ := mulFull_spec a b
  obtain ⟨h3, h4⟩ := mulFull_spec c d
  ext
  · unfold W at *; omega
  · unfold W at *; omega

theorem mulDivCeil_model {a b d : ℕ} (hd : d < W) :
    Globber.mulDivCeil a b d = match mulDivCeil a b d with | some r => .ok r | none => .error .Overflow := by
  unfold Globber.mulDivCeil mulDivCeil
  rw [mulDiv_model hd]
  cases mulDiv a b d with
  | none => rfl
  | some q =>
    simp only [bind, Except.bind, Option.bind, mulFull_inj]
    split
    · rfl
    · split <;> rfl

/-- `cmp_products` compares the exact 256-bit products. -/
theorem cmpProducts_spec (a b c d : ℕ) : cmpProducts a b c d = compare (a * b) (c * d) := by
  obtain ⟨h1, h2⟩ := mulFull_spec a b
  obtain ⟨h3, h4⟩ := mulFull_spec c d
  unfold cmpProducts
  simp only
  rw [← h1, ← h3]
  generalize (mulFull a b).1 = x at *
  generalize (mulFull a b).2 = y at *
  generalize (mulFull c d).1 = u at *
  generalize (mulFull c d).2 = v at *
  unfold W at *
  rcases lt_trichotomy x u with h | h | h
  · rw [compare_lt_iff_lt.2 h, compare_lt_iff_lt.2 (show x * 2 ^ 128 + y < u * 2 ^ 128 + v by omega)]; rfl
  · subst h
    rw [compare_eq_iff_eq.2 rfl]
    rcases lt_trichotomy y v with h | h | h
    · rw [compare_lt_iff_lt.2 h, compare_lt_iff_lt.2 (by omega)]; rfl
    · subst h; rw [compare_eq_iff_eq.2 rfl, compare_eq_iff_eq.2 rfl]; rfl
    · rw [compare_gt_iff_gt.2 h, compare_gt_iff_gt.2 (by omega)]; rfl
  · rw [compare_gt_iff_gt.2 h, compare_gt_iff_gt.2 (show x * 2 ^ 128 + y > u * 2 ^ 128 + v by omega)]; rfl

end Globber.U256
