import GlobberProofs.Model
import Mathlib.Tactic

/-! # Whole-number facts used by the clearing proofs -/

namespace Globber

theorem mulDiv_ok {a b d : ℕ} (hd : 0 < d) (h : a * b / d < U128) : mulDiv a b d = .ok (a * b / d) := by
  unfold mulDiv; rw [ite_eq_right (by omega), ite_eq_left h]

theorem mulDiv_eq {a b d r : ℕ} (h : mulDiv a b d = .ok r) : 0 < d ∧ r = a * b / d ∧ r < U128 := by
  unfold mulDiv at h
  split at h
  · cases h
  · split at h
    · cases h; exact ⟨by omega, rfl, by assumption⟩
    · cases h

/-- floor(n / d) ≤ n / d < floor(n / d) + 1, with the division cleared. -/
theorem div_bounds (n : ℕ) {d : ℕ} (hd : 0 < d) : n / d * d ≤ n ∧ n < (n / d + 1) * d :=
  ⟨Nat.div_mul_le_self n d, by
    have := Nat.div_add_mod n d; have := Nat.mod_lt n hd; nlinarith⟩

theorem mulDivCeil_eq {a b d r : ℕ} (h : mulDivCeil a b d = .ok r) :
    a * b ≤ r * d ∧ r * d < a * b + d := by
  unfold mulDivCeil at h
  cases hq : mulDiv a b d with
  | error e => rw [hq] at h; cases h
  | ok q =>
    rw [hq] at h
    obtain ⟨hd, hq', -⟩ := mulDiv_eq hq
    obtain ⟨h1, h2⟩ := div_bounds (a * b) hd
    simp only [bind, Except.bind] at h
    split at h
    · rename_i he; cases h; rw [he]; omega
    · split at h
      · rename_i he _
        cases h
        subst hq'
        constructor <;> nlinarith [Nat.lt_of_le_of_ne h1 he]
      · cases h

theorem asU64_of_lt {x : ℕ} (h : x < U64) : asU64 x = x := Nat.mod_eq_of_lt h

/-- The curve's new quote, `P - floor(s P / (t + s))`, is at most `C` exactly when `P t ≤ C (t + s)`.
Rounding never blurs the graduation test. -/
theorem after_le_iff (t s P C : ℕ) (ht : 0 < t) :
    P - s * P / (t + s) ≤ C ↔ P * t ≤ C * (t + s) := by
  obtain ⟨h1, h2⟩ := div_bounds (s * P) (d := t + s) (by omega)
  set m := s * P / (t + s)
  constructor
  · intro h
    have : P ≤ C + m := by omega
    nlinarith [Nat.mul_le_mul_right (t + s) this]
  · intro h
    have : P * (t + s) < (C + m + 1) * (t + s) := by nlinarith
    have := Nat.lt_of_mul_lt_mul_right this
    omega

/-- The rounded payout is below the whole amount: `floor(x d / (q + x)) < d` when `q > 0`. -/
theorem share_lt {q x d : ℕ} (hq : 0 < q) (hd : 0 < d) : x * d / (q + x) < d := by
  rw [Nat.div_lt_iff_lt_mul (by omega)]; nlinarith

theorem share_le {t s P : ℕ} (ht : 0 < t) : s * P / (t + s) ≤ P := by
  apply Nat.div_le_of_le_mul; nlinarith

/-- Rounding each share of a list down loses less than one unit per entry, and never gains. -/
theorem sum_floor (l : List ℕ) (N D : ℕ) (hD : 0 < D) :
    (l.map fun a => a * N / D).sum ≤ l.sum * N / D ∧
    l.sum * N / D ≤ (l.map fun a => a * N / D).sum + l.length := by
  have key : (l.map fun a => a * N / D).sum * D ≤ l.sum * N ∧
      l.sum * N ≤ ((l.map fun a => a * N / D).sum + l.length) * D := by
    induction l with
    | nil => simp
    | cons a l ih =>
      obtain ⟨h1, h2⟩ := div_bounds (a * N) hD
      simp only [List.map_cons, List.sum_cons, List.length_cons]
      constructor <;> nlinarith [ih.1, ih.2]
  exact ⟨(Nat.le_div_iff_mul_le hD).2 key.1, Nat.div_le_of_le_mul (by linarith [key.2])⟩

end Globber
