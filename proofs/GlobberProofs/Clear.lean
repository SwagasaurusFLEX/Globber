import GlobberProofs.Arith

/-! # What `clear` returns

`clear_facts`: within the program's limits `clear` always succeeds, and its result satisfies every item of `Facts`.
All later theorems about a cleared glob come from this list.
-/

namespace Globber

/-- The inputs the program can pass to `clear`. `create_launch` allows less: base reserve ≤ 2^62 and
graduation quote ≤ 2^56 (SPEC 6.11). -/
structure Bounds (cv : Curve) (p : ClearParams) (b s : ℕ) : Prop where
  quote_pos : 0 < cv.quote
  base_pos : 0 < cv.base
  quote_le : cv.quote ≤ p.graduationQuote
  grad_le : p.graduationQuote ≤ 2 ^ 62
  base_le : cv.base ≤ 2 ^ 62
  band_lt : p.bandBps < 2 ^ 16
  buys_le : b ≤ MAX_GLOB_TOTAL
  sells_le : s ≤ MAX_GLOB_TOTAL
  nonempty : ¬ (b = 0 ∧ s = 0)

/-- `price ≤ ceiling` and `price ≥ floor` of the band, with the divisions cleared.
ceiling = (Q/T)(10000+β)/10000, floor = (Q/T) 10000/(10000+β). -/
def BelowCeiling (q t band pn pd : ℕ) : Prop := pn * BPS * t ≤ q * (BPS + band) * pd
def AboveFloor (q t band pn pd : ℕ) : Prop := BPS * q * pd ≤ pn * (BPS + band) * t

/-- What step 1 (the band) decides. -/
structure BandFacts (q t band b s be se : ℕ) (cap : Cap) : Prop where
  be_le : be ≤ b
  se_le : se ≤ s
  not_grad : cap ≠ .Graduation
  none : cap = .None → be = b ∧ se = s
  buys : cap = .BandBuys → 0 < band ∧ se = s ∧ be < b ∧ BelowCeiling q t band (q + be) (t + se) ∧
    ¬ BelowCeiling q t band (q + be + 1) (t + se)
  sells : cap = .BandSells → 0 < band ∧ be = b ∧ se < s ∧ AboveFloor q t band (q + be) (t + se) ∧
    ¬ AboveFloor q t band (q + be) (t + se + 1)
  within : 0 < band → cap = .None → BelowCeiling q t band (q + be) (t + se) ∧ AboveFloor q t band (q + be) (t + se)

theorem applyBand_facts {q t band b s : ℕ} (hq : 0 < q) (ht : 0 < t) (hq' : q ≤ 2 ^ 62) (ht' : t ≤ 2 ^ 62)
    (hb : b ≤ 2 ^ 62) (hs : s ≤ 2 ^ 62) :
    ∃ be se cap, applyBand q t band b s = .ok (be, se, cap) ∧ BandFacts q t band b s be se cap := by
  unfold applyBand
  by_cases h0 : band > 0
  · rw [ite_eq_left h0]
    by_cases h1 : (q + b) * BPS * t > q * (BPS + band) * (t + s)
    · rw [ite_eq_left h1]
      have hd : 0 < BPS * t := by positivity
      obtain ⟨e1, e2⟩ := div_bounds (q * (BPS + band) * (t + s)) hd
      set k := q * (BPS + band) * (t + s) / (BPS * t) with hk
      have k_lt : k < q + b := by
        by_contra hc
        have : (q + b) * (BPS * t) ≤ k * (BPS * t) := Nat.mul_le_mul_right _ (by omega)
        nlinarith
      have k_ge : q ≤ k := by
        rw [hk, Nat.le_div_iff_mul_le hd]
        calc q * (BPS * t) = q * BPS * t := by ring
          _ ≤ q * (BPS + band) * (t + s) := Nat.mul_le_mul (Nat.mul_le_mul_left _ (by omega)) (by omega)
      rw [mulDiv_ok hd (by rw [← hk]; unfold U128; omega)]
      refine ⟨k - q, s, .BandBuys, ?_, ?_⟩
      · simp only [bind, Except.bind]
        rw [← hk, min_eq_left (by omega), asU64_of_lt (by unfold U64; omega)]
      · have hqk : q + (k - q) = k := by omega
        refine ⟨by omega, le_rfl, by simp, by simp, fun _ => ⟨h0, rfl, by omega, ?_, ?_⟩, by simp, by simp⟩
        · unfold BelowCeiling; rw [hqk]; linarith
        · unfold BelowCeiling; rw [hqk]; push Not; linarith
    · rw [ite_eq_right h1]
      by_cases h2 : (q + b) * (BPS + band) * t < BPS * q * (t + s)
      · rw [ite_eq_left h2]
        have hd : 0 < BPS * q := by positivity
        obtain ⟨e1, e2⟩ := div_bounds ((q + b) * (BPS + band) * t) hd
        set k := (q + b) * (BPS + band) * t / (BPS * q) with hk
        have k_lt : k < t + s := by
          by_contra hc
          have : (t + s) * (BPS * q) ≤ k * (BPS * q) := Nat.mul_le_mul_right _ (by omega)
          nlinarith
        have k_ge : t ≤ k := by
          rw [hk, Nat.le_div_iff_mul_le hd]
          calc t * (BPS * q) = q * BPS * t := by ring
            _ ≤ (q + b) * (BPS + band) * t :=
              Nat.mul_le_mul_right _ (Nat.mul_le_mul (by omega) (by omega))
        rw [mulDiv_ok hd (by rw [← hk]; unfold U128; omega)]
        refine ⟨b, k - t, .BandSells, ?_, ?_⟩
        · simp only [bind, Except.bind]
          rw [← hk, min_eq_left (by omega), asU64_of_lt (by unfold U64; omega)]
        · have htk : t + (k - t) = k := by omega
          refine ⟨le_rfl, by omega, by simp, by simp, by simp, fun _ => ⟨h0, rfl, by omega, ?_, ?_⟩, by simp⟩
          · unfold AboveFloor; rw [htk]; linarith
          · unfold AboveFloor; rw [htk]; push Not; linarith
      · rw [ite_eq_right h2]
        refine ⟨b, s, .None, rfl, le_rfl, le_rfl, by simp, fun _ => ⟨rfl, rfl⟩, by simp, by simp, fun _ _ => ?_⟩
        exact ⟨not_lt.1 h1, not_lt.1 h2⟩
  · rw [ite_eq_right h0]
    exact ⟨b, s, .None, rfl, le_rfl, le_rfl, by simp, fun _ => ⟨rfl, rfl⟩, by simp, by simp, fun h => absurd h h0⟩

theorem quoteAfter_ok {cv : Curve} {se x : ℕ} (ht : 0 < cv.base) (h : cv.quote + x < U128) :
    quoteAfter cv se x = .ok (cv.quote + x - se * (cv.quote + x) / (cv.base + se)) := by
  unfold quoteAfter
  rw [mulDiv_ok (by omega) (lt_of_le_of_lt (share_le ht) h)]
  rfl

/-- What step 2 (the graduation target) decides. `be0`, `cap0` come from step 1. -/
theorem applyGraduation_facts {cv : Curve} {c be0 se : ℕ} {cap0 : Cap} (hq : 0 < cv.quote) (ht : 0 < cv.base)
    (hqc : cv.quote ≤ c) (hc : c ≤ 2 ^ 62) (ht' : cv.base ≤ 2 ^ 62) (hb : be0 ≤ 2 ^ 62) (hs : se ≤ 2 ^ 62) :
    ∃ be cap, applyGraduation cv c be0 se cap0 = .ok (be, cap) ∧ be ≤ be0 ∧
      ((be = be0 ∧ cap = cap0 ∧ cv.quote + be - se * (cv.quote + be) / (cv.base + se) < c) ∨
       (cap = .Graduation ∧ cv.quote + be - se * (cv.quote + be) / (cv.base + se) = c ∧
        (be < be0 → c < cv.quote + (be + 1) - se * (cv.quote + (be + 1)) / (cv.base + se)))) := by
  obtain ⟨q, t⟩ := cv
  simp only at *
  unfold applyGraduation
  rw [quoteAfter_ok ht (by simp only [U128]; omega)]
  simp only [bind, Except.bind]
  by_cases hge : q + be0 - se * (q + be0) / (t + se) ≥ c
  · rw [ite_eq_left hge]
    obtain ⟨e1, e2⟩ := div_bounds (c * (t + se)) ht
    have hk_lt : c * (t + se) / t < U128 := by
      have : c * (t + se) ≤ 2 ^ 62 * 2 ^ 63 := Nat.mul_le_mul hc (by omega)
      have := Nat.div_le_self (c * (t + se)) t
      unfold U128; omega
    rw [mulDiv_ok ht hk_lt]
    simp only
    set k := c * (t + se) / t with hk
    have k_ge : c ≤ k := by rw [hk, Nat.le_div_iff_mul_le ht]; nlinarith
    -- The closed form is already the exact answer, so neither loop moves.
    have fits : ∀ x, q + x - se * (q + x) / (t + se) ≤ c ↔ q + x ≤ k := fun x => by
      rw [after_le_iff t se (q + x) c ht, hk, Nat.le_div_iff_mul_le ht]
    rw [asU64_of_lt (lt_of_le_of_lt (min_le_right _ _) (by unfold U64; omega))]
    set x := min (k - q) be0 with hx
    have hx1 : q + x ≤ k := by omega
    have hdown : stepDown ⟨q, t⟩ se c x 0 = .ok (x, 0) := by
      unfold stepDown
      rw [quoteAfter_ok ht (by simp only [U128]; omega)]
      simp only [bind, Except.bind]
      rw [ite_eq_right (not_lt.2 ((fits x).2 hx1))]
    have hup : stepUp ⟨q, t⟩ se c be0 x 0 = .ok x := by
      unfold stepUp
      by_cases hlt : x < be0
      · rw [ite_eq_left hlt, quoteAfter_ok ht (by simp only [U128]; omega)]
        simp only [bind, Except.bind]
        rw [ite_eq_right]
        rw [fits (x + 1)]; omega
      · rw [ite_eq_right hlt]
    rw [hdown]
    simp only
    rw [hup]
    refine ⟨x, .Graduation, rfl, by omega, Or.inr ⟨rfl, ?_, ?_⟩⟩
    · apply le_antisymm ((fits x).2 hx1)
      by_cases hlt : x < be0
      · -- x = k - q, and c - 1 < (q + x) t / (t + se)
        have hxk : q + x = k := by omega
        by_contra hcon
        have h1 : q + x - se * (q + x) / (t + se) ≤ c - 1 := by omega
        rw [after_le_iff t se (q + x) (c - 1) ht, hxk] at h1
        obtain ⟨c', rfl⟩ : ∃ c', c = c' + 1 := ⟨c - 1, by omega⟩
        simp only [Nat.add_sub_cancel] at h1
        nlinarith
      · have : x = be0 := by omega
        rw [this]; exact hge
    · intro hlt
      rw [← not_le, fits (x + 1)]; omega
  · rw [ite_eq_right hge]
    exact ⟨be0, cap0, rfl, le_rfl, Or.inl ⟨rfl, rfl, by omega⟩⟩

/-- Everything the proofs need to know about a successful `clear`. -/
structure Facts (cv : Curve) (p : ClearParams) (b s : ℕ) (c : Clearing) : Prop where
  buyTotal : c.buyTotal = b
  sellTotal : c.sellTotal = s
  before : c.curveBefore = cv
  be_le : c.buyEff ≤ b
  se_le : c.sellEff ≤ s
  priceNum : c.priceNum = cv.quote + c.buyEff
  priceDen : c.priceDen = cv.base + c.sellEff
  tokens : c.tokensToBuyers = c.buyEff * c.priceDen / c.priceNum
  quote : c.quoteToSellers = c.sellEff * c.priceNum / c.priceDen
  /-- quote in = quote out, exactly, for the glob as a whole -/
  quote_flow : c.curveAfter.quote + c.quoteToSellers = cv.quote + c.buyEff
  base_flow : c.curveAfter.base + c.tokensToBuyers = cv.base + c.sellEff
  after_pos : 0 < c.curveAfter.base
  /-- step 1's decision: `be0` and `cap0` are the buys and cap before the graduation target -/
  band : ∃ be0 cap0, BandFacts cv.quote cv.base p.bandBps b s be0 c.sellEff cap0 ∧ c.buyEff ≤ be0 ∧
    ((c.buyEff = be0 ∧ c.cap = cap0 ∧ c.curveAfter.quote < p.graduationQuote) ∨
     (c.cap = .Graduation ∧ c.curveAfter.quote = p.graduationQuote ∧
      (c.buyEff < be0 → p.graduationQuote <
        cv.quote + (c.buyEff + 1) - c.sellEff * (cv.quote + (c.buyEff + 1)) / (cv.base + c.sellEff))))

/-- **Clearing never fails and never overflows** for a non-empty glob within the program's limits. -/
theorem clear_facts {cv : Curve} {p : ClearParams} {b s : ℕ} (h : Bounds cv p b s) :
    ∃ c, clear cv p b s = .ok c ∧ Facts cv p b s c := by
  obtain ⟨hq, ht, hqc, hc, ht', hband, hb, hs, hne⟩ := h
  simp only [MAX_GLOB_TOTAL] at hb hs
  obtain ⟨be0, se, cap0, e1, f1⟩ := applyBand_facts (band := p.bandBps) hq ht (by omega) ht' hb hs
  have hbe0 := f1.be_le
  have hse := f1.se_le
  obtain ⟨be, cap, e2, hle, f2⟩ := applyGraduation_facts (cap0 := cap0) (se := se) (be0 := be0) hq ht hqc hc ht'
    (by omega) (by omega)
  unfold clear
  rw [ite_eq_right (by omega), ite_eq_right (by omega), ite_eq_right hne, ite_eq_right (by simp only [MAX_GLOB_TOTAL]; omega), e1]
  simp only [bind, Except.bind]
  rw [e2]
  simp only [settle, bind, Except.bind]
  have htb : be * (cv.base + se) / (cv.quote + be) < cv.base + se := share_lt hq (by omega)
  have hqs : se * (cv.quote + be) / (cv.base + se) ≤ cv.quote + be := share_le ht
  rw [mulDiv_ok (by omega) (by simp only [U128]; omega), mulDiv_ok (by omega) (by simp only [U128]; omega)]
  simp only
  have htb0 : 0 ≤ be * (cv.base + se) / (cv.quote + be) := Nat.zero_le _
  rw [ite_eq_right (by
    simp only [U64]
    generalize be * (cv.base + se) / (cv.quote + be) = x at *
    generalize se * (cv.quote + be) / (cv.base + se) = y at *
    omega), ite_eq_right (by omega)]
  refine ⟨_, rfl, ?_⟩
  have c1 := asU64_of_lt (x := be * (cv.base + se) / (cv.quote + be)) (by simp only [U64]; omega)
  have c2 := asU64_of_lt (x := se * (cv.quote + be) / (cv.base + se)) (by simp only [U64]; omega)
  exact {
    buyTotal := rfl, sellTotal := rfl, before := rfl, be_le := by simp only; omega, se_le := hse
    priceNum := rfl, priceDen := rfl, tokens := c1, quote := c2
    quote_flow := by simp only [c2]; omega
    base_flow := by simp only [c1]; omega
    after_pos := by simp only; omega
    band := ⟨be0, cap0, f1, hle, f2⟩ }

theorem facts_of_ok {cv : Curve} {p : ClearParams} {b s : ℕ} {c : Clearing} (h : Bounds cv p b s)
    (hc : clear cv p b s = .ok c) : Facts cv p b s c := by
  obtain ⟨c', e, f⟩ := clear_facts h
  rw [hc] at e; cases e; exact f

end Globber
