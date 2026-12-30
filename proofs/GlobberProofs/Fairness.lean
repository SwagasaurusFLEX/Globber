import GlobberProofs.Clear

/-! # What a cleared glob guarantees -/

namespace Globber

/-! ## 1. One price -/

/-- **What "the clearing price" means.** Everyone trades at `p`, so buyers take `b/p` tokens and sellers bring `s`;
the curve supplies the difference `b/p - s` (it absorbs tokens if this is negative). `p` clears the glob if it is
also the average price the constant-product curve itself charges for that difference, `q / (t - (b/p - s))`. -/
def IsClearingPrice (q t b s p : ℚ) : Prop :=
  0 < p ∧ b / p - s < t ∧ p = q / (t - (b / p - s))

/-- The curve's average price: a constant-product trade of `m` quote for `d ≠ 0` tokens costs `q / (t - d)` each. -/
theorem swap_average_price {q t m d : ℚ} (hd : d ≠ 0) (hdt : d < t) (hk : (q + m) * (t - d) = q * t) :
    m / d = q / (t - d) := by
  have : t - d ≠ 0 := by linarith
  field_simp
  linear_combination hk

/-- **Existence and uniqueness.** Every glob has exactly one clearing price, `(q + b) / (t + s)`. -/
theorem clearing_price_unique {q t b s : ℚ} (hq : 0 < q) (ht : 0 < t) (hb : 0 ≤ b) (hs : 0 ≤ s) (p : ℚ) :
    IsClearingPrice q t b s p ↔ p = (q + b) / (t + s) := by
  have hts : 0 < t + s := by linarith
  constructor
  · rintro ⟨hp, hlt, he⟩
    have hne : t - (b / p - s) ≠ 0 := by linarith
    rw [eq_div_iff hne] at he
    have hbp : p * (b / p) = b := by field_simp
    rw [eq_div_iff hts.ne']
    linear_combination he + hbp
  · rintro rfl
    have hp : 0 < (q + b) / (t + s) := by positivity
    have hqb : q + b ≠ 0 := by linarith
    have e : t - (b / ((q + b) / (t + s)) - s) = (t + s) * q / (q + b) := by field_simp; ring
    refine ⟨hp, ?_, ?_⟩
    · have : 0 < (t + s) * q / (q + b) := by positivity
      linarith
    · rw [e]; field_simp

/-- The three cases: buyers want more than sellers bring, less, or exactly as much, at the curve's price. -/
theorem direction {q t b s : ℚ} (hq : 0 < q) (ht : 0 < t) (hb : 0 ≤ b) (hs : 0 ≤ s) :
    (s < b / ((q + b) / (t + s)) ↔ s * q < b * t) ∧ (b / ((q + b) / (t + s)) < s ↔ b * t < s * q) ∧
      (b / ((q + b) / (t + s)) = s ↔ b * t = s * q) := by
  have h1 : 0 < q + b := by linarith
  have h2 : 0 < t + s := by linarith
  have e : b / ((q + b) / (t + s)) = b * (t + s) / (q + b) := by field_simp
  rw [e, lt_div_iff₀ h1, div_lt_iff₀ h1, div_eq_iff h1.ne']
  refine ⟨?_, ?_, ?_⟩ <;> constructor <;> intro h <;> linarith

/-- **The price the program stores is the clearing price** of the buys and sells it fills, and no other price is. -/
theorem stored_price_is_clearing {cv p b s c} (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) (x : ℚ) :
    IsClearingPrice cv.quote cv.base c.buyEff c.sellEff x ↔ x = (c.priceNum : ℚ) / c.priceDen := by
  have f := facts_of_ok h hc
  rw [clearing_price_unique (by exact_mod_cast h.quote_pos) (by exact_mod_cast h.base_pos) (by positivity)
    (by positivity), f.priceNum, f.priceDen]
  push_cast; rfl

/-! ## 2. Order does not matter -/

structure Order where
  sell : Bool
  amount : ℕ
  /-- fee a buyer paid at placement -/
  fee : ℕ

def buyTotal (l : List Order) : ℕ := ((l.filter fun o => !o.sell).map (·.amount)).sum
def sellTotal (l : List Order) : ℕ := ((l.filter fun o => o.sell).map (·.amount)).sum

/-- Clear a glob given as a list of orders, in the order they landed. -/
def clearOrders (cv : Curve) (p : ClearParams) (l : List Order) : Res Clearing :=
  clear cv p (buyTotal l) (sellTotal l)

/-- What one order receives when the glob `l` clears. -/
def fill (cv : Curve) (p : ClearParams) (feeBps : ℕ) (l : List Order) (o : Order) : Res (BuyerFill ⊕ SellerFill) := do
  let c ← clearOrders cv p l
  if o.sell then (sellerFill c o.amount feeBps).map .inr else (buyerFill c o.amount o.fee).map .inl

/-- **Order independence.** Put the same orders in any other order: the price, the new curve and every single
order's fill are identical. -/
theorem order_independence (cv : Curve) (p : ClearParams) (feeBps : ℕ) {l l' : List Order} (h : l.Perm l') :
    clearOrders cv p l = clearOrders cv p l' ∧ ∀ o, fill cv p feeBps l o = fill cv p feeBps l' o := by
  have hb : buyTotal l = buyTotal l' := ((h.filter _).map _).sum_eq
  have hs : sellTotal l = sellTotal l' := ((h.filter _).map _).sum_eq
  have hc : clearOrders cv p l = clearOrders cv p l' := by unfold clearOrders; rw [hb, hs]
  exact ⟨hc, fun o => by unfold fill; rw [hc]⟩

/-! ## 3. Each order's fill -/

section
variable {cv : Curve} {p : ClearParams} {b s : ℕ} {c : Clearing}

theorem share_mono {a n x d m : ℕ} (ha : a ≤ n) (hn : 0 < n) : a * x * d / (n * m) ≤ x * d / m := by
  calc a * x * d / (n * m) ≤ n * (x * d) / (n * m) := Nat.div_le_div_right (by nlinarith [Nat.mul_le_mul_right (x * d) ha])
    _ = x * d / m := Nat.mul_div_mul_left _ _ hn

/-- A buy order's fill, with no failure and no overflow. -/
theorem buyerFill_ok (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) {a fee : ℕ} (hb : 0 < b) (ha : a ≤ b)
    (hfee : fee < U64) :
    buyerFill c a fee = .ok ⟨a * c.buyEff * c.priceDen / (b * c.priceNum), a * (b - c.buyEff) / b,
      fee * (b - c.buyEff) / b⟩ := by
  have f := facts_of_ok h hc
  have h1 := h.quote_pos; have h2 := h.base_pos; have h3 := h.quote_le; have h4 := h.grad_le; have h5 := h.base_le
  have h6 := h.buys_le; have h7 := h.sells_le; have h8 := f.be_le; have h9 := f.se_le
  simp only [MAX_GLOB_TOTAL] at h6 h7
  have hpn := f.priceNum
  have hpd := f.priceDen
  have hden : b * c.priceNum < U128 := by
    have : b * c.priceNum ≤ 2 ^ 62 * 2 ^ 63 := Nat.mul_le_mul h6 (by omega)
    unfold U128; omega
  have htok : a * c.buyEff * c.priceDen / (b * c.priceNum) < U64 := by
    refine lt_of_le_of_lt (share_mono ha hb) ?_
    rw [hpn]
    have : c.buyEff * c.priceDen / (cv.quote + c.buyEff) < c.priceDen := share_lt h1 (by omega)
    unfold U64; omega
  have hun : ∀ x, x * (b - c.buyEff) / b ≤ x := fun x => by
    apply Nat.div_le_of_le_mul; rw [Nat.mul_comm]; exact Nat.mul_le_mul_right _ (by omega)
  unfold buyerFill
  rw [f.buyTotal, ite_eq_right (by omega), ite_eq_right (by omega),
    mulDiv_ok (Nat.mul_pos hb (by omega)) (by simp only [U128, U64] at *; omega)]
  simp only [bind, Except.bind]
  rw [asU64_of_lt htok, asU64_of_lt (lt_of_le_of_lt (hun a) (by unfold U64; omega)),
    asU64_of_lt (lt_of_le_of_lt (hun fee) hfee)]

/-- A sell order's fill. `fee` is the exact fee rounded up, and never more than the proceeds. -/
theorem sellerFill_ok (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) {a feeBps : ℕ} (hs : 0 < s) (ha : a ≤ s)
    (hfee : feeBps ≤ BPS) :
    ∃ x, sellerFill c a feeBps = .ok x ∧ x.gross = a * c.sellEff * c.priceNum / (s * c.priceDen) ∧
      x.gross * feeBps ≤ x.fee * BPS ∧ x.fee * BPS < x.gross * feeBps + BPS ∧ x.quoteNet + x.fee = x.gross ∧
      x.baseRefund = a * (s - c.sellEff) / s := by
  have f := facts_of_ok h hc
  have h1 := h.quote_pos; have h2 := h.base_pos; have h3 := h.quote_le; have h4 := h.grad_le; have h5 := h.base_le
  have h6 := h.buys_le; have h7 := h.sells_le; have h8 := f.be_le; have h9 := f.se_le
  simp only [MAX_GLOB_TOTAL] at h6 h7
  have hpn := f.priceNum
  have hpd := f.priceDen
  have hden : s * c.priceDen < U128 := by
    have : s * c.priceDen ≤ 2 ^ 62 * 2 ^ 63 := Nat.mul_le_mul h7 (by omega)
    unfold U128; omega
  have hgr : a * c.sellEff * c.priceNum / (s * c.priceDen) < U64 := by
    refine lt_of_le_of_lt (share_mono ha hs) ?_
    rw [hpd]
    have : c.sellEff * c.priceNum / (cv.base + c.sellEff) ≤ c.priceNum := share_le h2
    unfold U64; omega
  have hun : a * (s - c.sellEff) / s ≤ a := by
    apply Nat.div_le_of_le_mul; rw [Nat.mul_comm]; exact Nat.mul_le_mul_right _ (by omega)
  unfold sellerFill
  rw [f.sellTotal, ite_eq_right (by omega), ite_eq_right (by omega),
    mulDiv_ok (Nat.mul_pos hs (by omega)) (by simp only [U128, U64] at *; omega)]
  simp only [bind, Except.bind]
  rw [asU64_of_lt hgr]
  set g := a * c.sellEff * c.priceNum / (s * c.priceDen) with hg
  have hgq : g * feeBps / BPS ≤ g := by
    apply Nat.div_le_of_le_mul; rw [Nat.mul_comm]; exact Nat.mul_le_mul_right _ hfee
  obtain ⟨y, hy⟩ : ∃ y, mulDivCeil g feeBps BPS = .ok y := by
    unfold mulDivCeil
    rw [mulDiv_ok (by norm_num) (by simp only [U128, U64] at *; omega)]
    simp only [bind, Except.bind]
    split
    · exact ⟨_, rfl⟩
    · rw [ite_eq_left (by simp only [U128, U64] at *; omega)]; exact ⟨_, rfl⟩
  obtain ⟨y1, y2⟩ := mulDivCeil_eq hy
  rw [hy]
  have hyg : y ≤ g := by
    by_contra hcon
    have : (g + 1) * BPS ≤ y * BPS := Nat.mul_le_mul_right _ (by omega)
    have : g * feeBps ≤ g * BPS := Nat.mul_le_mul_left _ hfee
    nlinarith
  refine ⟨_, rfl, rfl, ?_⟩
  simp only
  rw [asU64_of_lt (lt_of_le_of_lt hyg hgr), asU64_of_lt (lt_of_le_of_lt hun (by unfold U64; omega))]
  exact ⟨y1, y2, by omega, rfl⟩

/-! ## 4. Rounding always favors the pool -/

/-- **No order is ever paid more than its exact share.** `tokens / (a·B_e/B)` never beats the price. -/
theorem buyer_not_overpaid (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) {a fee : ℕ} {x : BuyerFill} (hb : 0 < b)
    (ha : a ≤ b) (hfee : fee < U64) (hx : buyerFill c a fee = .ok x) :
    x.tokens * (b * c.priceNum) ≤ a * c.buyEff * c.priceDen ∧ x.quoteRefund * b ≤ a * (b - c.buyEff) ∧
      x.feeRefund * b ≤ fee * (b - c.buyEff) := by
  rw [buyerFill_ok h hc hb ha hfee] at hx; cases hx
  exact ⟨Nat.div_mul_le_self _ _, Nat.div_mul_le_self _ _, Nat.div_mul_le_self _ _⟩

theorem seller_not_overpaid (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) {a feeBps : ℕ} {x : SellerFill}
    (hs : 0 < s) (ha : a ≤ s) (hfee : feeBps ≤ BPS) (hx : sellerFill c a feeBps = .ok x) :
    x.gross * (s * c.priceDen) ≤ a * c.sellEff * c.priceNum ∧ x.gross * feeBps ≤ x.fee * BPS ∧
      x.quoteNet + x.fee = x.gross ∧ x.baseRefund * s ≤ a * (s - c.sellEff) := by
  obtain ⟨y, e, h1, h2, -, h4, h5⟩ := sellerFill_ok h hc hs ha hfee
  rw [e] at hx; cases hx
  exact ⟨by rw [h1]; exact Nat.div_mul_le_self _ _, h2, h4, by rw [h5]; exact Nat.div_mul_le_self _ _⟩

/-- **The curve never loses value:** Q'·T' ≥ Q·T. -/
theorem curve_never_loses (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) :
    cv.quote * cv.base ≤ c.curveAfter.quote * c.curveAfter.base := by
  have f := facts_of_ok h hc
  have h1 := h.quote_pos; have h2 := h.base_pos
  have e1 := Nat.div_mul_le_self (c.sellEff * c.priceNum) c.priceDen
  have e2 := Nat.div_mul_le_self (c.buyEff * c.priceDen) c.priceNum
  rw [← f.quote] at e1
  rw [← f.tokens] at e2
  have f1 := f.quote_flow; have f2 := f.base_flow
  rw [← f.priceNum] at f1; rw [← f.priceDen] at f2
  have g1 : cv.base * c.priceNum ≤ c.curveAfter.quote * c.priceDen := by
    have := f.priceDen
    nlinarith
  have g2 : cv.quote * c.priceDen ≤ c.curveAfter.base * c.priceNum := by
    have := f.priceNum
    nlinarith
  have hpos : 0 < c.priceNum * c.priceDen := Nat.mul_pos (by rw [f.priceNum]; omega) (by rw [f.priceDen]; omega)
  have := Nat.mul_le_mul g1 g2
  exact Nat.le_of_mul_le_mul_right (by nlinarith) hpos

/-! ## 5. Conservation -/

theorem mapM_ok {α β} {f : α → Res β} {g : α → β} : ∀ {l : List α}, (∀ a ∈ l, f a = .ok (g a)) →
    l.mapM f = .ok (l.map g)
  | [], _ => rfl
  | a :: l, h => by
    rw [List.mapM_cons, h a (by simp), mapM_ok (l := l) fun x hx => h x (by simp [hx])]; rfl

theorem le_sum_of_mem' {l : List ℕ} {a : ℕ} (h : a ∈ l) : a ≤ l.sum := List.single_le_sum (by simp) a h

/-- **Conservation.** Pay every order of a glob: `buys` are (amount, fee paid), `sells` are amounts.
* quote: new curve + sellers' proceeds + buyers' refunds equals old curve + buyers' money, minus rounding dust;
* tokens: the same with the sides swapped;
* fees: earned fees + refunded fees equals the fees buyers paid, minus dust.

Either list may be empty (a glob of only buys, or only sells).

Dust is never negative (nothing is created) and is at most one unit per order. It stays in the vault. -/
theorem conservation (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) {feeBps : ℕ} (hfee : feeBps ≤ BPS)
    (buys : List (ℕ × ℕ)) (sells : List ℕ) (hb : (buys.map (·.1)).sum = b) (hs : sells.sum = s)
    (hbpos : ∀ o ∈ buys, 0 < o.1) (hspos : ∀ a ∈ sells, 0 < a) (hfees : (buys.map (·.2)).sum < U64) :
    ∃ bf sf, buys.mapM (fun o => buyerFill c o.1 o.2) = .ok bf ∧ sells.mapM (fun a => sellerFill c a feeBps) = .ok sf ∧
      (let out := c.curveAfter.quote + (sf.map (·.gross)).sum + (bf.map (·.quoteRefund)).sum
       out ≤ cv.quote + b ∧ cv.quote + b ≤ out + (buys.length + sells.length)) ∧
      (let out := c.curveAfter.base + (bf.map (·.tokens)).sum + (sf.map (·.baseRefund)).sum
       out ≤ cv.base + s ∧ cv.base + s ≤ out + (buys.length + sells.length)) ∧
      (let F := (buys.map (·.2)).sum
       let out := buyFeesEarned c F + (bf.map (·.feeRefund)).sum
       out ≤ F ∧ F ≤ out + buys.length) ∧
      ∀ x ∈ sf, x.quoteNet + x.fee = x.gross := by
  have f := facts_of_ok h hc
  have hbe := f.be_le; have hse := f.se_le
  have hpn : 0 < c.priceNum := by rw [f.priceNum]; have := h.quote_pos; omega
  have hpd : 0 < c.priceDen := by rw [f.priceDen]; have := h.base_pos; omega
  -- the fills
  let gb : ℕ × ℕ → BuyerFill := fun o => ⟨o.1 * c.buyEff * c.priceDen / (b * c.priceNum), o.1 * (b - c.buyEff) / b,
    o.2 * (b - c.buyEff) / b⟩
  have hB : buys.mapM (fun o => buyerFill c o.1 o.2) = .ok (buys.map gb) := mapM_ok fun o ho =>
    buyerFill_ok h hc (lt_of_lt_of_le (hbpos o ho) (hb ▸ le_sum_of_mem' (List.mem_map_of_mem ho))) (hb ▸ le_sum_of_mem' (List.mem_map_of_mem ho))
      (lt_of_le_of_lt (le_sum_of_mem' (List.mem_map_of_mem ho)) hfees)
  have hex : ∀ a : ℕ, ∃ x : SellerFill, 0 < a ∧ a ≤ s → sellerFill c a feeBps = .ok x ∧
      x.gross = a * c.sellEff * c.priceNum / (s * c.priceDen) ∧ x.quoteNet + x.fee = x.gross ∧
      x.baseRefund = a * (s - c.sellEff) / s := fun a => by
    by_cases ha : 0 < a ∧ a ≤ s
    · obtain ⟨x, e, h1, -, -, h4, h5⟩ := sellerFill_ok h hc (lt_of_lt_of_le ha.1 ha.2) ha.2 hfee
      exact ⟨x, fun _ => ⟨e, h1, h4, h5⟩⟩
    · exact ⟨⟨0, 0, 0, 0⟩, fun h => absurd h ha⟩
  choose gs hgs using hex
  have hle : ∀ a ∈ sells, 0 < a ∧ a ≤ s := fun a ha => ⟨hspos a ha, hs ▸ le_sum_of_mem' ha⟩
  have hS : sells.mapM (fun a => sellerFill c a feeBps) = .ok (sells.map gs) :=
    mapM_ok fun a ha => (hgs a (hle a ha)).1
  -- a side with no money on it has no orders
  have nob : b = 0 → buys = [] := fun h0 => List.eq_nil_iff_forall_not_mem.2 fun o ho => by
    have h1 := hbpos o ho
    have h2 : o.1 ≤ (buys.map (·.1)).sum := le_sum_of_mem' (List.mem_map_of_mem ho)
    omega
  have nos : s = 0 → sells = [] := fun h0 => List.eq_nil_iff_forall_not_mem.2 fun a ha => by
    have h1 := hle a ha; omega
  -- the rounded sums
  have r1 : ((buys.map (·.1)).map fun a => a * (c.buyEff * c.priceDen) / (b * c.priceNum)).sum ≤ c.tokensToBuyers ∧
      c.tokensToBuyers ≤ ((buys.map (·.1)).map fun a => a * (c.buyEff * c.priceDen) / (b * c.priceNum)).sum + (buys.map (·.1)).length := by
    rcases Nat.eq_zero_or_pos b with h0 | h0
    · have : c.buyEff = 0 := by omega
      rw [nob h0, f.tokens, this]; simp
    · have := sum_floor (buys.map (·.1)) (c.buyEff * c.priceDen) (b * c.priceNum) (Nat.mul_pos h0 hpn)
      rwa [hb, Nat.mul_div_mul_left _ _ h0, ← f.tokens] at this
  have r2 : ((buys.map (·.1)).map fun a => a * (b - c.buyEff) / b).sum ≤ b - c.buyEff ∧
      b - c.buyEff ≤ ((buys.map (·.1)).map fun a => a * (b - c.buyEff) / b).sum + (buys.map (·.1)).length := by
    rcases Nat.eq_zero_or_pos b with h0 | h0
    · rw [nob h0, h0]; simp
    · have := sum_floor (buys.map (·.1)) (b - c.buyEff) b h0
      rwa [hb, Nat.mul_div_cancel_left _ h0] at this
  have r3 : ((buys.map (·.2)).map fun a => a * (b - c.buyEff) / b).sum ≤ (buys.map (·.2)).sum * (b - c.buyEff) / b ∧
      (buys.map (·.2)).sum * (b - c.buyEff) / b ≤
        ((buys.map (·.2)).map fun a => a * (b - c.buyEff) / b).sum + (buys.map (·.2)).length := by
    rcases Nat.eq_zero_or_pos b with h0 | h0
    · rw [nob h0]; simp
    · exact sum_floor (buys.map (·.2)) (b - c.buyEff) b h0
  have r4 : (sells.map fun a => a * (c.sellEff * c.priceNum) / (s * c.priceDen)).sum ≤ c.quoteToSellers ∧
      c.quoteToSellers ≤ (sells.map fun a => a * (c.sellEff * c.priceNum) / (s * c.priceDen)).sum + sells.length := by
    rcases Nat.eq_zero_or_pos s with h0 | h0
    · have : c.sellEff = 0 := by omega
      rw [nos h0, f.quote, this]; simp
    · have := sum_floor sells (c.sellEff * c.priceNum) (s * c.priceDen) (Nat.mul_pos h0 hpd)
      rwa [hs, Nat.mul_div_mul_left _ _ h0, ← f.quote] at this
  have r5 : (sells.map fun a => a * (s - c.sellEff) / s).sum ≤ s - c.sellEff ∧
      s - c.sellEff ≤ (sells.map fun a => a * (s - c.sellEff) / s).sum + sells.length := by
    rcases Nat.eq_zero_or_pos s with h0 | h0
    · rw [nos h0, h0]; simp
    · have := sum_floor sells (s - c.sellEff) s h0
      rwa [hs, Nat.mul_div_cancel_left _ h0] at this
  simp only [List.map_map, List.length_map] at r1 r2 r3 r4 r5
  have s1 : ((buys.map gb).map (·.tokens)).sum = (buys.map ((fun a => a * (c.buyEff * c.priceDen) / (b * c.priceNum)) ∘ (·.1))).sum := by
    rw [List.map_map]; congr 1; apply List.map_congr_left; intro o _; simp only [gb, Function.comp, Nat.mul_assoc]
  have s2 : ((buys.map gb).map (·.quoteRefund)).sum = (buys.map ((fun a => a * (b - c.buyEff) / b) ∘ (·.1))).sum := by
    rw [List.map_map]; rfl
  have s3 : ((buys.map gb).map (·.feeRefund)).sum = (buys.map ((fun a => a * (b - c.buyEff) / b) ∘ (·.2))).sum := by
    rw [List.map_map]; rfl
  have s4 : ((sells.map gs).map (·.gross)).sum = (sells.map fun a => a * (c.sellEff * c.priceNum) / (s * c.priceDen)).sum := by
    rw [List.map_map]; congr 1; apply List.map_congr_left; intro a ha
    simp only [Function.comp, (hgs a (hle a ha)).2.1, Nat.mul_assoc]
  have s5 : ((sells.map gs).map (·.baseRefund)).sum = (sells.map fun a => a * (s - c.sellEff) / s).sum := by
    rw [List.map_map]; congr 1; apply List.map_congr_left; intro a ha
    simp only [Function.comp, (hgs a (hle a ha)).2.2.2]
  have q1 := f.quote_flow; have q2 := f.base_flow
  refine ⟨buys.map gb, sells.map gs, hB, hS, ?_, ?_, ?_, ?_⟩
  · simp only [s2, s4]; omega
  · simp only [s1, s5]; omega
  · have hF : (buys.map (·.2)).sum * (b - c.buyEff) / b ≤ (buys.map (·.2)).sum := by
      apply Nat.div_le_of_le_mul; rw [Nat.mul_comm]; exact Nat.mul_le_mul_right _ (by omega)
    simp only [s3, buyFeesEarned, f.buyTotal]
    rcases Nat.eq_zero_or_pos b with h0 | h0
    · rw [ite_eq_left h0, nob h0]; simp
    · rw [ite_eq_right (by omega), asU64_of_lt (lt_of_le_of_lt hF hfees)]
      omega
  · intro x hx
    obtain ⟨a, ha, rfl⟩ := List.mem_map.1 hx
    exact (hgs a (hle a ha)).2.2.1

/-! ## 6. Everyone pays the same price -/

/-- **Uniform price.** With `r` = the filled fraction of the buy side divided by the price — one number for the whole
glob — every buyer of `a` gets `a·r` tokens rounded down. Likewise every seller, with the filled fraction of the sell
side times the *same* price. Nothing about who, when or how else enters. -/
theorem uniform_price (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) :
    let price : ℚ := (c.priceNum : ℚ) / c.priceDen
    (0 < b → ∀ a fee x, a ≤ b → fee < U64 → buyerFill c a fee = .ok x →
      (x.tokens : ℚ) ≤ a * (c.buyEff / b) / price ∧ (a : ℚ) * (c.buyEff / b) / price < x.tokens + 1) ∧
    (0 < s → ∀ a feeBps x, a ≤ s → feeBps ≤ BPS → sellerFill c a feeBps = .ok x →
      (x.gross : ℚ) ≤ a * (c.sellEff / s) * price ∧ (a : ℚ) * (c.sellEff / s) * price < x.gross + 1) := by
  have f := facts_of_ok h hc
  have hpn : 0 < c.priceNum := by rw [f.priceNum]; have := h.quote_pos; omega
  have hpd : 0 < c.priceDen := by rw [f.priceDen]; have := h.base_pos; omega
  have hpn' : (0 : ℚ) < c.priceNum := by exact_mod_cast hpn
  have hpd' : (0 : ℚ) < c.priceDen := by exact_mod_cast hpd
  refine ⟨fun hb a fee x ha hfee hx => ?_, fun hs a feeBps x ha hfee hx => ?_⟩
  · rw [buyerFill_ok h hc hb ha hfee] at hx; cases hx
    obtain ⟨e1, e2⟩ := div_bounds (a * c.buyEff * c.priceDen) (Nat.mul_pos hb hpn)
    simp only
    have hb' : (0 : ℚ) < b := by exact_mod_cast hb
    have hD : (0 : ℚ) < b * c.priceNum := by positivity
    have e : (a : ℚ) * (c.buyEff / b) / (c.priceNum / c.priceDen) = a * c.buyEff * c.priceDen / (b * c.priceNum) := by
      field_simp
    rw [e, le_div_iff₀ hD, div_lt_iff₀ hD]
    exact ⟨by exact_mod_cast e1, by exact_mod_cast e2⟩
  · obtain ⟨y, e, h1, -⟩ := sellerFill_ok h hc hs ha hfee
    rw [e] at hx; cases hx
    obtain ⟨e1, e2⟩ := div_bounds (a * c.sellEff * c.priceNum) (Nat.mul_pos hs hpd)
    rw [h1]
    have hs' : (0 : ℚ) < s := by exact_mod_cast hs
    have hD : (0 : ℚ) < s * c.priceDen := by positivity
    have e : (a : ℚ) * (c.sellEff / s) * (c.priceNum / c.priceDen) = a * c.sellEff * c.priceNum / (s * c.priceDen) := by
      field_simp
    rw [e, le_div_iff₀ hD, div_lt_iff₀ hD]
    exact ⟨by exact_mod_cast e1, by exact_mod_cast e2⟩

/-- **Splitting an order across wallets never gets more** (SPEC P8). -/
theorem splitting_never_gains (a₁ a₂ N D : ℕ) (hD : 0 < D) : a₁ * N / D + a₂ * N / D ≤ (a₁ + a₂) * N / D := by
  have := (sum_floor [a₁, a₂] N D hD).1
  simpa using this

/-! ## 7. The caps -/

/-- **Price band.** When the band is on, the clearing price stays within it: at most (1 + β) times the opening price and
at least 1/(1 + β) of it. The curve must hold at least `10000 + β` base units on each side, or the rounding of a
single unit could cross the edge; real launches hold billions. -/
theorem band_holds (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) (hon : 0 < p.bandBps)
    (hq : BPS + p.bandBps ≤ cv.quote) (ht : BPS + p.bandBps ≤ cv.base) :
    BelowCeiling cv.quote cv.base p.bandBps c.priceNum c.priceDen ∧
      AboveFloor cv.quote cv.base p.bandBps c.priceNum c.priceDen := by
  have f := facts_of_ok h hc
  obtain ⟨be0, cap0, g, hle, hcase⟩ := f.band
  rw [f.priceNum, f.priceDen]
  have hqa := f.quote_flow
  have hQS := f.quote
  rw [f.priceNum, f.priceDen] at hQS
  have hq0 := h.quote_pos; have ht0 := h.base_pos; have hqc := h.quote_le
  generalize cv.quote = q at *
  generalize cv.base = t at *
  generalize p.bandBps = β at *
  generalize c.sellEff = se at *
  -- both edges hold before the graduation target is applied
  have base : BelowCeiling q t β (q + be0) (t + se) ∧ AboveFloor q t β (q + be0) (t + se) := by
    cases hcap : cap0 with
    | None => exact g.within hon hcap
    | Graduation => exact absurd hcap g.not_grad
    | BandBuys =>
      obtain ⟨-, -, -, h1, h2⟩ := g.buys hcap
      refine ⟨h1, ?_⟩
      unfold BelowCeiling at h2
      unfold AboveFloor
      push Not at h2
      set P := q + be0
      set D := t + se
      have hD : t ≤ D := by omega
      -- (P+1)·10000·t > q·up·D, up = 10000 + β, q ≥ up
      have k1 : (BPS + β) * t ≤ q * D := Nat.mul_le_mul hq hD
      have k2 : BPS * q * D * BPS + (BPS + β) * BPS * t ≤ q * (BPS + β) * D * (BPS + β) := by
        calc _ = BPS * BPS * (q * D) + BPS * ((BPS + β) * t) := by ring
          _ ≤ BPS * BPS * (q * D) + BPS * (q * D) := by gcongr
          _ = (BPS * BPS + BPS) * (q * D) := by ring
          _ ≤ (BPS + β) * (BPS + β) * (q * D) := Nat.mul_le_mul_right _ (by nlinarith)
          _ = _ := by ring
      nlinarith
    | BandSells =>
      obtain ⟨-, -, -, h1, h2⟩ := g.sells hcap
      refine ⟨?_, h1⟩
      unfold AboveFloor at h2
      unfold BelowCeiling
      push Not at h2
      set P := q + be0
      set D := t + se
      have hP : q ≤ P := by omega
      have k1 : (BPS + β) * q ≤ t * P := Nat.mul_le_mul ht hP
      have k2 : P * BPS * t * BPS + (BPS + β) * BPS * q ≤ P * (BPS + β) * t * (BPS + β) := by
        calc _ = BPS * BPS * (t * P) + BPS * ((BPS + β) * q) := by ring
          _ ≤ BPS * BPS * (t * P) + BPS * (t * P) := by gcongr
          _ = (BPS * BPS + BPS) * (t * P) := by ring
          _ ≤ (BPS + β) * (BPS + β) * (t * P) := Nat.mul_le_mul_right _ (by nlinarith)
          _ = _ := by ring
      nlinarith
  rcases hcase with ⟨e, -, -⟩ | ⟨-, e, -⟩
  · rw [e]; exact base
  · refine ⟨?_, ?_⟩
    · have b1 := base.1
      unfold BelowCeiling at *
      calc (q + c.buyEff) * BPS * t ≤ (q + be0) * BPS * t := by gcongr
        _ ≤ _ := b1
    · -- the curve ends at the target C ≥ q, so P t > (q - 1) D
      unfold AboveFloor
      have h1 : ¬ (q + c.buyEff - se * (q + c.buyEff) / (t + se) ≤ q - 1) := by omega
      rw [after_le_iff t se _ _ ht0] at h1
      obtain ⟨q', rfl⟩ : ∃ q', q = q' + 1 := ⟨q - 1, by omega⟩
      simp only [Nat.add_sub_cancel] at h1
      set P := q' + 1 + c.buyEff
      set D := t + se
      have h2 : q' * D ≤ P * t := by omega
      have h3 : BPS * (q' + 1) ≤ q' * (BPS + β) := by nlinarith
      calc BPS * (q' + 1) * D ≤ q' * (BPS + β) * D := Nat.mul_le_mul_right _ h3
        _ = (BPS + β) * (q' * D) := by ring
        _ ≤ (BPS + β) * (P * t) := Nat.mul_le_mul_left _ h2
        _ = _ := by ring

/-- **The band is tight:** it only cuts what it must. One more unit on the capped side would break it, and the other
side fills completely. -/
theorem band_tight (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) :
    (c.cap = .BandBuys → c.sellEff = s ∧ c.buyEff < b ∧
      ¬ BelowCeiling cv.quote cv.base p.bandBps (c.priceNum + 1) c.priceDen) ∧
    (c.cap = .BandSells → c.buyEff = b ∧ c.sellEff < s ∧
      ¬ AboveFloor cv.quote cv.base p.bandBps c.priceNum (c.priceDen + 1)) ∧
    (c.cap = .None → c.buyEff = b ∧ c.sellEff = s) := by
  have f := facts_of_ok h hc
  obtain ⟨be0, cap0, g, hle, hcase⟩ := f.band
  rw [f.priceNum, f.priceDen]
  rcases hcase with ⟨e, e', -⟩ | ⟨e, -, -⟩
  · rw [e, e']
    refine ⟨fun hx => ?_, fun hx => ?_, g.none⟩
    · obtain ⟨-, a, b, -, d⟩ := g.buys hx; exact ⟨a, b, d⟩
    · obtain ⟨-, a, b, -, d⟩ := g.sells hx; exact ⟨a, b, d⟩
  · rw [e]; simp

/-- **Graduation lands exactly on the target,** to the lamport, and the curve never passes it. Without graduation it stays
strictly below. -/
theorem graduation_exact (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) :
    (c.cap = .Graduation ↔ c.curveAfter.quote = p.graduationQuote) ∧ c.curveAfter.quote ≤ p.graduationQuote := by
  have f := facts_of_ok h hc
  obtain ⟨be0, cap0, g, hle, hcase⟩ := f.band
  rcases hcase with ⟨-, e, hlt⟩ | ⟨e, e', -⟩
  · refine ⟨⟨fun hx => absurd (e ▸ hx) g.not_grad, fun hx => by omega⟩, hlt.le⟩
  · exact ⟨⟨fun _ => e', fun _ => e⟩, e'.le⟩

/-- **A graduating glob fills its sellers completely** (for curves holding at least `2(10000+β)` units on each side). -/
theorem graduation_fills_sells (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) (hg : c.cap = .Graduation)
    (hq : 2 * (BPS + p.bandBps) ≤ cv.quote) (ht : 2 * (BPS + p.bandBps) ≤ cv.base) : c.sellEff = s := by
  have f := facts_of_ok h hc
  obtain ⟨be0, cap0, g, hle, hcase⟩ := f.band
  have hq0 := h.quote_pos; have ht0 := h.base_pos; have hqc := h.quote_le
  cases hcap : cap0 with
  | None => exact (g.none hcap).2
  | BandBuys => exact (g.buys hcap).2.1
  | Graduation => exact absurd hcap g.not_grad
  | BandSells =>
    exfalso
    obtain ⟨hon, -, -, -, h2⟩ := g.sells hcap
    have hT : c.curveAfter.quote = p.graduationQuote := (graduation_exact h hc).1.1 hg
    have hqa := f.quote_flow
    have hQS := f.quote
    rw [f.priceNum, f.priceDen] at hQS
    unfold AboveFloor at h2
    push Not at h2
    generalize cv.quote = q at *
    generalize cv.base = t at *
    generalize p.bandBps = β at *
    generalize c.sellEff = se at *
    have h1 : ¬ (q + c.buyEff - se * (q + c.buyEff) / (t + se) ≤ q - 1) := by omega
    rw [after_le_iff t se _ _ ht0] at h1
    obtain ⟨q', rfl⟩ : ∃ q', q = q' + 1 := ⟨q - 1, by omega⟩
    simp only [Nat.add_sub_cancel] at h1
    have h4 : (q' + 1 + c.buyEff) * t ≤ (q' + 1 + be0) * t := Nat.mul_le_mul_right _ (by omega)
    set P := (q' + 1 + be0) * t
    set D := t + se
    have hD : 2 * (BPS + β) ≤ D := by omega
    have h3 : q' * D < P := by omega
    have h5 : P * (BPS + β) < BPS * (q' + 1) * (D + 1) := by
      calc P * (BPS + β) = (q' + 1 + be0) * (BPS + β) * t := by ring
        _ < _ := h2
    -- (q'D)(10000+β) < 10000 (q'+1)(D+1) contradicts q', D large
    have h6 : q' * D * (BPS + β) < BPS * (q' + 1) * (D + 1) :=
      lt_of_le_of_lt (Nat.mul_le_mul_right _ h3.le) h5
    have h7 : q' * D ≤ q' * D * β := Nat.le_mul_of_pos_right _ hon
    have h8 : (2 * BPS + 1) * D ≤ q' * D := Nat.mul_le_mul_right _ (by omega)
    have h9 : q' * (2 * BPS + 2) ≤ q' * D := Nat.mul_le_mul_left _ (by omega)
    nlinarith

/-- **The graduation cap is the largest fill that fits:** one more lamport of buys would pass the target. -/
theorem graduation_tight (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) (hg : c.cap = .Graduation) :
    ∃ limit ≤ b, c.buyEff ≤ limit ∧ (c.buyEff < limit → p.graduationQuote <
      cv.quote + (c.buyEff + 1) - c.sellEff * (cv.quote + (c.buyEff + 1)) / (cv.base + c.sellEff)) := by
  have f := facts_of_ok h hc
  obtain ⟨be0, cap0, g, hle, hcase⟩ := f.band
  refine ⟨be0, g.be_le, hle, ?_⟩
  rcases hcase with ⟨-, e, -⟩ | ⟨-, -, e⟩
  · exact absurd (e ▸ hg) g.not_grad
  · exact e

/-! ## 8. Limit prices and solvency -/

/-- **A limit order is only admitted at its price or better,** counting itself and everything already in the glob. -/
theorem limit_respected {gb gs amount lq lb : ℕ} {sell : Bool} (hok : limitOk cv p gb gs sell amount lq lb = .ok true) :
    ∃ c, clear cv p (if sell then gb else gb + amount) (if sell then gs + amount else gs) = .ok c ∧
      if sell then lq * c.priceDen ≤ c.priceNum * lb else c.priceNum * lb ≤ lq * c.priceDen := by
  have key : ∀ b s : ℕ, ∀ t : Clearing → Bool,
      (if b ≥ U64 ∨ s ≥ U64 then .error .Overflow else do let c ← clear cv p b s; .ok (t c) : Res Bool) = .ok true →
      ∃ c, clear cv p b s = .ok c ∧ t c = true := by
    intro b s t hk
    by_cases h1 : b ≥ U64 ∨ s ≥ U64
    · rw [ite_eq_left h1] at hk; cases hk
    · rw [ite_eq_right h1] at hk
      cases hc : clear cv p b s with
      | error e => rw [hc] at hk; cases hk
      | ok c => rw [hc] at hk; exact ⟨c, rfl, by injection hk⟩
  unfold limitOk at hok
  by_cases h0 : lb = 0
  · rw [ite_eq_left h0] at hok; cases hok
  · rw [ite_eq_right h0] at hok
    cases sell
    · obtain ⟨c, h1, h2⟩ := key (gb + amount) gs (fun c => decide (c.priceNum * lb ≤ lq * c.priceDen)) hok
      exact ⟨c, h1, by simpa using h2⟩
    · obtain ⟨c, h1, h2⟩ := key gb (gs + amount) (fun c => decide (lq * c.priceDen ≤ c.priceNum * lb)) hok
      exact ⟨c, h1, by simpa using h2⟩

/-- **The curve never owes SOL it doesn't hold** (SPEC Lemma 3), one glob at a time. If sellers bring only tokens the curve
once paid out (`s ≤ T0 - T`), the curve's quote stays at or above its virtual start Q0, and both facts carry over to
the next glob. -/
theorem solvency (h : Bounds cv p b s) (hc : clear cv p b s = .ok c) {q0 t0 : ℕ} (ht0 : 0 < t0)
    (hk : q0 * t0 ≤ cv.quote * cv.base) (hs : cv.base + s ≤ t0) :
    q0 ≤ c.curveAfter.quote ∧ c.curveAfter.base ≤ t0 ∧ q0 * t0 ≤ c.curveAfter.quote * c.curveAfter.base := by
  have f := facts_of_ok h hc
  have k := curve_never_loses h hc
  have hb := f.base_flow; have hse := f.se_le
  have h1 : c.curveAfter.base ≤ t0 := by omega
  have h2 : q0 * t0 ≤ c.curveAfter.quote * c.curveAfter.base := le_trans hk k
  refine ⟨?_, h1, h2⟩
  have : q0 * t0 ≤ c.curveAfter.quote * t0 := le_trans h2 (Nat.mul_le_mul_left _ h1)
  exact Nat.le_of_mul_le_mul_right this ht0

end

end Globber
