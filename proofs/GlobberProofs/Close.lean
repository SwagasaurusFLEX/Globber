import GlobberProofs.CloseModel
import Mathlib.Tactic

/-! # The close rule

`chain c` is the truth for slot `c`: `none` if its leader skipped it, else whether its flip closes the glob.
-/

namespace Globber.Close

/-- **The rule.** `c` is the first slot in `[f, l-1]` whose flip closes the glob, or `l` if there is none. -/
structure IsCloseSlot (chain : ℕ → Option Bool) (f l c : ℕ) : Prop where
  ge : f ≤ c
  le : c ≤ l
  closes : c = l ∨ chain c = some true
  earliest : ∀ d, f ≤ d → d < c → chain d ≠ some true

/-- What the program can see at slot `now`: entries are never wrong, and every slot of the last 512 that has a
hash is there. (Solana's SlotHashes sysvar keeps the newest 512 entries.) -/
structure Sees (chain view : ℕ → Option Bool) (now : ℕ) : Prop where
  honest : ∀ c, view c = chain c ∨ view c = none
  recent : ∀ c, c < now → now ≤ c + 512 → view c = chain c

theorem isCloseSlot_unique {chain f l c d} (hc : IsCloseSlot chain f l c) (hd : IsCloseSlot chain f l d) :
    c = d := by
  rcases lt_trichotomy c d with h | h | h
  · rcases hc.closes with e | e
    · have := hd.le; omega
    · exact absurd e (hd.earliest c hc.ge h)
  · exact h
  · rcases hd.closes with e | e
    · have := hc.le; omega
    · exact absurd e (hc.earliest d hd.ge h)

theorem isCloseSlot_exists (chain : ℕ → Option Bool) {f l : ℕ} (hfl : f ≤ l) : ∃ c, IsCloseSlot chain f l c := by
  classical
  have hex : ∃ c, f ≤ c ∧ (c = l ∨ chain c = some true) := ⟨l, hfl, Or.inl rfl⟩
  refine ⟨Nat.find hex, (Nat.find_spec hex).1, Nat.find_min' hex ⟨hfl, Or.inl rfl⟩, (Nat.find_spec hex).2, ?_⟩
  intro d hd hlt hcl
  exact Nat.find_min hex hlt ⟨hd, Or.inr hcl⟩

/-- `scan` returns the first slot from `c0` that is `last` or is seen to close, if it is before `now`. -/
theorem scan_some {view last now} : ∀ {c0 c}, scan view last now c0 = some c →
    c0 ≤ c ∧ c < now ∧ c ≤ last ∧ (c = last ∨ view c = some true) ∧
      ∀ d, c0 ≤ d → d < c → d ≠ last ∧ view d ≠ some true := by
  intro c0
  induction c0 using scan.induct (view := view) (last := last) (now := now) with
  | case1 h =>
    intro c hs; unfold scan at hs; rw [ite_eq_left h, ite_eq_left rfl] at hs; cases hs
    exact ⟨le_rfl, h.1, le_rfl, Or.inl rfl, fun d _ _ => by omega⟩
  | case2 c0 h hne hv =>
    intro c hs; unfold scan at hs; rw [ite_eq_left h, ite_eq_right hne, ite_eq_left hv] at hs; cases hs
    exact ⟨le_rfl, h.1, h.2, Or.inr hv, fun d _ _ => by omega⟩
  | case3 c0 h hne hv ih =>
    intro c hs; unfold scan at hs; rw [ite_eq_left h, ite_eq_right hne, ite_eq_right hv] at hs
    obtain ⟨a1, a2, a3, a4, a5⟩ := ih hs
    refine ⟨by omega, a2, a3, a4, fun d h1 h2 => ?_⟩
    rcases Nat.eq_or_lt_of_le h1 with e | e
    · subst e; exact ⟨hne, hv⟩
    · exact a5 d e h2
  | case4 c0 h => intro c hs; unfold scan at hs; rw [ite_eq_right h] at hs; cases hs

theorem scan_none {view last now} : ∀ {c0}, scan view last now c0 = none →
    ∀ d, c0 ≤ d → d < now → d ≤ last → d ≠ last ∧ view d ≠ some true := by
  intro c0
  induction c0 using scan.induct (view := view) (last := last) (now := now) with
  | case1 h => intro hs; unfold scan at hs; rw [ite_eq_left h, ite_eq_left rfl] at hs; cases hs
  | case2 c0 h hne hv => intro hs; unfold scan at hs; rw [ite_eq_left h, ite_eq_right hne, ite_eq_left hv] at hs; cases hs
  | case3 c0 h hne hv ih =>
    intro hs d h1 h2 h3; unfold scan at hs; rw [ite_eq_left h, ite_eq_right hne, ite_eq_right hv] at hs
    rcases Nat.eq_or_lt_of_le h1 with e | e
    · subst e; exact ⟨hne, hv⟩
    · exact ih hs d e h2 h3
  | case4 c0 h => intro _ d h1 h2 h3; omega

section
variable {chain view : ℕ → Option Bool} {f l tc k now : ℕ}

/-- Before the close slot has passed, the program says "open". -/
theorem closedAt_before (hv : Sees chain view now) (ht : IsCloseSlot chain f l tc) (h : now ≤ tc) :
    closedAt view f l k now = none := by
  unfold closedAt
  cases hs : scan view l now (max f k) with
  | none => rfl
  | some c =>
    obtain ⟨a1, a2, a3, a4, -⟩ := scan_some hs
    have hle := ht.le
    rcases a4 with e | e
    · omega
    · rcases hv.honest c with e' | e'
      · exact absurd (e' ▸ e) (ht.earliest c (by omega) (by omega))
      · rw [e'] at e; cases e

/-- After the close slot `tc` has passed, the program says "closed", at a slot from `tc` to the forced one.
Within 512 slots of `tc` it names exactly `tc`. `k` is any correct cache value. -/
theorem closedAt_after (hv : Sees chain view now) (ht : IsCloseSlot chain f l tc) (hk : k ≤ tc) (h : tc < now)
    (hlen : l < f + 512) :
    ∃ c, closedAt view f l k now = some c ∧ tc ≤ c ∧ c ≤ l ∧ (now ≤ tc + 512 → c = tc) := by
  have hle := ht.le
  have hge := ht.ge
  unfold closedAt
  cases hs : scan view l now (max f k) with
  | none =>
    exfalso
    have hn := scan_none hs
    by_cases hw : now ≤ tc + 512
    · obtain ⟨n1, n2⟩ := hn tc (by omega) h hle
      rcases ht.closes with e | e
      · exact n1 e
      · exact n2 ((hv.recent tc h hw).trans e)
    · exact (hn l (by omega) (by omega) le_rfl).1 rfl
  | some c =>
    obtain ⟨a1, a2, a3, a4, a5⟩ := scan_some hs
    have hc : tc ≤ c := by
      by_contra hcon
      rcases a4 with e | e
      · omega
      · rcases hv.honest c with e' | e'
        · exact absurd (e' ▸ e) (ht.earliest c (by omega) (by omega))
        · rw [e'] at e; cases e
    refine ⟨c, rfl, hc, a3, fun hw => ?_⟩
    by_contra hne
    obtain ⟨n1, n2⟩ := a5 tc (by omega) (by omega)
    rcases ht.closes with e | e
    · exact n1 e
    · exact n2 ((hv.recent tc h hw).trans e)
end

/-- A history of `advance` calls on one glob: each has a slot and what the program saw then. -/
def run (f l : ℕ) (calls : List (ℕ × (ℕ → Option Bool))) (s : State) : State :=
  calls.foldl (fun s x => advance f l x.2 x.1 s) s

theorem run_closed (f l c calls) : run f l calls (.closed c) = .closed c := by
  induction calls with
  | nil => rfl
  | cons x xs ih => exact ih

/-- The general statement, for any starting cache value the program could hold. -/
theorem run_spec {chain f l tc} (ht : IsCloseSlot chain f l tc) (hlen : l < f + 512) :
    ∀ (calls : List (ℕ × (ℕ → Option Bool))) (k : ℕ), k ≤ tc → (∀ x ∈ calls, Sees chain x.2 x.1) →
      (∃ k' ≤ tc, run f l calls (.opened k) = .opened k' ∧ ∀ x ∈ calls, x.1 ≤ tc) ∨
      (∃ c, run f l calls (.opened k) = .closed c ∧ tc ≤ c ∧ c ≤ l ∧ (∃ x ∈ calls, tc < x.1) ∧
        ((∀ x ∈ calls, x.1 ≤ tc + 512) → c = tc)) := by
  intro calls
  induction calls with
  | nil => intro k hk _; exact Or.inl ⟨k, hk, rfl, by simp⟩
  | cons x xs ih =>
    intro k hk hv
    have hx := hv x (by simp)
    have hrun : run f l (x :: xs) (.opened k) = run f l xs (advance f l x.2 x.1 (.opened k)) := rfl
    rw [hrun]
    by_cases h : x.1 ≤ tc
    · have : advance f l x.2 x.1 (.opened k) = .opened (max k x.1) := by
        simp only [advance, closedAt_before hx ht h]
      rw [this]
      rcases ih (max k x.1) (by omega) (fun y hy => hv y (by simp [hy])) with ⟨k', h1, h2, h3⟩ | ⟨c, h1, h2, h3, ⟨y, h4, h4'⟩, h5⟩
      · exact Or.inl ⟨k', h1, h2, by simpa [h] using h3⟩
      · exact Or.inr ⟨c, h1, h2, h3, ⟨y, by simp [h4], h4'⟩, fun hh => h5 fun y hy => hh y (by simp [hy])⟩
    · obtain ⟨c, h1, h2, h3, h4⟩ := closedAt_after (k := k) hx ht hk (by omega) hlen
      have : advance f l x.2 x.1 (.opened k) = .closed c := by simp only [advance, h1]
      rw [this, run_closed]
      exact Or.inr ⟨c, rfl, h2, h3, ⟨x, by simp, by omega⟩, fun hh => h4 (hh x (by simp))⟩

/-- **Whether the glob is closed never depends on how often `advance` ran.** For any history of calls, the program
says "closed" exactly when some call came after the rule's close slot. No timing assumption is needed. -/
theorem closed_iff {chain f l tc} (ht : IsCloseSlot chain f l tc) (hlen : l < f + 512)
    (calls : List (ℕ × (ℕ → Option Bool))) (hv : ∀ x ∈ calls, Sees chain x.2 x.1) :
    (∃ c, run f l calls (.opened 0) = .closed c) ↔ ∃ x ∈ calls, tc < x.1 := by
  rcases run_spec ht hlen calls 0 (by omega) hv with ⟨k', -, h2, h3⟩ | ⟨c, h1, -, -, h4, -⟩
  · constructor
    · rintro ⟨c, hc⟩; rw [h2] at hc; cases hc
    · rintro ⟨x, hx, hlt⟩; have := h3 x hx; omega
  · exact ⟨fun _ => h4, fun _ => ⟨c, h1⟩⟩

/-- **Expired hashes never change when a glob closes to orders.** Take two histories with calls at the same slots, one
seeing every hash and one where old hashes have expired. After the same calls, both say "closed" or both say "open". Only the
slot number they record can differ. -/
theorem expired_hashes_same_orders {chain f l tc} (ht : IsCloseSlot chain f l tc) (hlen : l < f + 512)
    (calls calls' : List (ℕ × (ℕ → Option Bool))) (hv : ∀ x ∈ calls, Sees chain x.2 x.1)
    (hv' : ∀ x ∈ calls', Sees chain x.2 x.1) (hslots : calls.map Prod.fst = calls'.map Prod.fst) :
    (∃ c, run f l calls (.opened 0) = .closed c) ↔ ∃ c, run f l calls' (.opened 0) = .closed c := by
  rw [closed_iff ht hlen calls hv, closed_iff ht hlen calls' hv']
  have key : ∀ L : List (ℕ × (ℕ → Option Bool)), (∃ x ∈ L, tc < x.1) ↔ ∃ n ∈ L.map Prod.fst, tc < n := fun L => by
    simp only [List.mem_map]
    exact ⟨fun ⟨x, h1, h2⟩ => ⟨x.1, ⟨x, h1, rfl⟩, h2⟩, fun ⟨_, ⟨x, h1, h2⟩, h3⟩ => ⟨x, h1, h2 ▸ h3⟩⟩
  rw [key calls, key calls', hslots]

/-- **The recorded close slot is the rule's**, whatever the history of calls, if none came more than 512 slots after it
(while the hashes are still on chain). -/
theorem close_slot_exact {chain f l tc c} (ht : IsCloseSlot chain f l tc) (hlen : l < f + 512)
    (calls : List (ℕ × (ℕ → Option Bool))) (hv : ∀ x ∈ calls, Sees chain x.2 x.1)
    (hsoon : ∀ x ∈ calls, x.1 ≤ tc + 512) (hc : run f l calls (.opened 0) = .closed c) : c = tc := by
  rcases run_spec ht hlen calls 0 (by omega) hv with ⟨k', -, h2, -⟩ | ⟨c', h1, -, -, -, h5⟩
  · rw [h2] at hc; cases hc
  · rw [h1] at hc; cases hc; exact h5 hsoon

/-- **Recorded late, the slot can only be later than the rule's, never earlier,** and never past the forced close. -/
theorem close_slot_late {chain f l tc c} (ht : IsCloseSlot chain f l tc) (hlen : l < f + 512)
    (calls : List (ℕ × (ℕ → Option Bool))) (hv : ∀ x ∈ calls, Sees chain x.2 x.1)
    (hc : run f l calls (.opened 0) = .closed c) : tc ≤ c ∧ c ≤ l := by
  rcases run_spec ht hlen calls 0 (by omega) hv with ⟨k', -, h2, -⟩ | ⟨c', h1, h2, h3, -, -⟩
  · rw [h2] at hc; cases hc
  · rw [h1] at hc; cases hc; exact ⟨h2, h3⟩

/-- The window of every allowed glob (at most 400 slots long) satisfies the length condition above. -/
theorem window_ok {o mn mx : ℕ} (h : mx ≤ 400) (h' : mn ≤ mx) :
    first o mn ≤ last o mn mx ∧ last o mn mx < first o mn + 512 := by
  unfold first last; omega

/-- **Binary search** in SlotHashes finds a slot's entry if there is one, and only that. -/
theorem search_spec {slotAt : ℕ → ℕ} {slot : ℕ} : ∀ {lo hi : ℕ},
    (∀ i j, lo ≤ i → i < j → j < hi → slotAt j < slotAt i) →
    (∀ i, search slotAt slot lo hi = some i → lo ≤ i ∧ i < hi ∧ slotAt i = slot) ∧
    (search slotAt slot lo hi = none → ∀ i, lo ≤ i → i < hi → slotAt i ≠ slot) := by
  intro lo hi
  induction lo, hi using search.induct (slotAt := slotAt) (slot := slot) with
  | case1 lo hi h mid he =>
    intro _
    unfold search
    simp only [ite_eq_left h]
    rw [ite_eq_left he]
    exact ⟨fun i e => by cases e; exact ⟨by omega, by omega, he⟩, fun e => by cases e⟩
  | case2 lo hi h mid hne hgt ih =>
    intro hs
    unfold search
    simp only [ite_eq_left h]
    rw [ite_eq_right hne, ite_eq_left hgt]
    obtain ⟨i1, i2⟩ := ih (fun i j a b c => hs i j (by omega) b c)
    refine ⟨fun i e => ?_, fun e i a b => ?_⟩
    · obtain ⟨x, y, z⟩ := i1 i e; exact ⟨by omega, y, z⟩
    · rcases Nat.lt_trichotomy i mid with c | c | c
      · have := hs i mid a c (by omega); omega
      · subst c; exact hne
      · exact i2 e i c b
  | case3 lo hi h mid hne hgt ih =>
    intro hs
    unfold search
    simp only [ite_eq_left h]
    rw [ite_eq_right hne, ite_eq_right hgt]
    obtain ⟨i1, i2⟩ := ih (fun i j a b c => hs i j a b (by omega))
    refine ⟨fun i e => ?_, fun e i a b => ?_⟩
    · obtain ⟨x, y, z⟩ := i1 i e; exact ⟨x, by omega, z⟩
    · rcases Nat.lt_trichotomy i mid with c | c | c
      · exact i2 e i a c
      · subst c; exact hne
      · have := hs mid i (by omega) c b; omega
  | case4 lo hi h =>
    intro _
    unfold search
    rw [ite_eq_right h]
    exact ⟨fun i e => (by cases e), fun _ i a b => (by omega)⟩

end Globber.Close
