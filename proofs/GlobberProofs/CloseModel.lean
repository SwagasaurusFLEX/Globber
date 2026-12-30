/-!
# When a glob closes, as a Lean program

A copy of `closed_at` and `slot_hash` in `programs/globber/src/oracle.rs`, and of the cache `open_checked_to`
that `advance` in `logic.rs` keeps between calls.

`view c` says what the program sees for slot `c` in the SlotHashes sysvar:
`none` if there is no entry, else `some b` with `b` = "this slot's coin flip closes the glob".
The flip itself (SHA-256 of slot hash, launch and glob id, compared with the threshold) is not modeled: any function will do.
-/

namespace Globber.Close

/-- `first` and `last` in `closed_at`. -/
def first (openSlot minSlots : Nat) : Nat := openSlot + max minSlots 1 - 1
def last (openSlot minSlots maxSlots : Nat) : Nat := openSlot + max (max maxSlots minSlots) 1 - 1

/-- The `while c < now && c <= last` loop. -/
def scan (view : Nat → Option Bool) (last now c : Nat) : Option Nat :=
  if c < now ∧ c ≤ last then
    if c = last then some last
    else if view c = some true then some c
    else scan view last now (c + 1)
  else none
termination_by now - c

/-- `closed_at`, from the first and last candidate slots. -/
def closedAt (view : Nat → Option Bool) (first last checkedTo now : Nat) : Option Nat :=
  scan view last now (max first checkedTo)

/-- What `advance` keeps about the open glob: still open and checked up to a slot, or closed at a slot. -/
inductive State | opened (checkedTo : Nat) | closed (slot : Nat)
  deriving DecidableEq, Repr

/-- One call of `advance` at slot `now`. -/
def advance (first last : Nat) (view : Nat → Option Bool) (now : Nat) : State → State
  | .closed c => .closed c
  | .opened k =>
    match closedAt view first last k now with
    | some c => .closed c
    | none => .opened (max k now)

/-- The binary search in `slot_hash`: the position of `slot` among entries sorted newest first. -/
def search (slotAt : Nat → Nat) (slot lo hi : Nat) : Option Nat :=
  if lo < hi then
    let mid := (lo + hi) / 2
    if slotAt mid = slot then some mid
    else if slotAt mid > slot then search slotAt slot (mid + 1) hi
    else search slotAt slot lo mid
  else none
termination_by hi - lo
decreasing_by all_goals omega

end Globber.Close
