import Lean.Data.Json
import GlobberProofs.Model
import GlobberProofs.U256Model
import GlobberProofs.CloseModel

/-! Runs the Lean model on cases recorded from the Rust code and demands the same answer in every field.

    lake exe parity FILE.jsonl ...

The cases are the ones `ui/test/math.test.mjs` runs through the JavaScript port, so Rust = Lean = JS. -/

open Lean Globber

abbrev P := Except String

/-- Amounts are decimal strings (JSON numbers lose digits); small parameters are plain numbers. -/
def nat (j : Json) : P Nat :=
  match j with
  | .str s => match s.toNat? with | some n => .ok n | none => .error s!"not a number: {s}"
  | _ => j.getNat?

def get (j : Json) (k : String) : P Nat := do nat (← j.getObjVal? k)
def has (j : Json) (k : String) : Bool := (j.getObjVal? k).toOption.isSome

def errName : MathError → String
  | .Overflow => "Overflow" | .InvalidCurve => "InvalidCurve" | .AlreadyGraduated => "AlreadyGraduated"
  | .EmptyGlob => "EmptyGlob" | .BadOrder => "BadOrder" | .BadParams => "BadParams" | .CapSearch => "CapSearch"

def capName : Cap → String
  | .None => "None" | .BandBuys => "BandBuys" | .BandSells => "BandSells" | .Graduation => "Graduation"

def want (what : String) (got exp : List String) : P Unit :=
  if got = exp then .ok () else .error s!"{what}: Lean {got}, recorded {exp}"

def strs (j : Json) : P (List String) := do (← j.getArr?).toList.mapM fun x => x.getStr?

def checkClear (j : Json) : P Unit := do
  let cv : Curve := ⟨← get j "q", ← get j "t"⟩
  let p : ClearParams := ⟨← get j "grad", ← get j "band"⟩
  match clear cv p (← get j "b") (← get j "s") with
  | .error e =>
    if has j "err" then want "error" [errName e] [← (← j.getObjVal? "err").getStr?]
    else .error s!"Lean failed with {errName e}, Rust cleared"
  | .ok c =>
    if has j "err" then throw "Lean cleared, Rust failed"
    let o ← j.getObjVal? "out"
    let keys := ["buy_eff", "sell_eff", "pn", "pd", "tb", "qs", "q_after", "t_after", "cap"]
    want "clear" ([c.buyEff, c.sellEff, c.priceNum, c.priceDen, c.tokensToBuyers, c.quoteToSellers,
      c.curveAfter.quote, c.curveAfter.base].map toString ++ [capName c.cap])
      (← keys.mapM fun k => do (← o.getObjVal? k).getStr?)
    want "fees earned" [toString (buyFeesEarned c (← get j "fee_total"))] [toString (← get j "earned")]
    for x in ← (← j.getObjVal? "buys").getArr? do
      match ← strs x with
      | a :: f :: exp =>
        want s!"buy {a}" (match buyerFill c a.toNat! f.toNat! with
          | .ok r => [r.tokens, r.quoteRefund, r.feeRefund].map toString
          | .error e => [errName e]) exp
      | _ => throw "bad buy"
    for x in ← (← j.getObjVal? "sells").getArr? do
      match ← strs x with
      | a :: exp =>
        want s!"sell {a}" (match sellerFill c a.toNat! (← get j "fee_bps") with
          | .ok r => [r.gross, r.fee, r.quoteNet, r.baseRefund].map toString
          | .error e => [errName e]) exp
      | _ => throw "bad sell"

def checkLimit (j : Json) : P Unit := do
  let got := limitOk ⟨← get j "q", ← get j "t"⟩ ⟨← get j "grad", ← get j "band"⟩ (← get j "gb") (← get j "gs")
    (← (← j.getObjVal? "sell").getBool?) (← get j "amount") (← get j "lq") (← get j "lb")
  let exp ← match ← j.getObjVal? "ok" with
    | .bool b => pure (toString b)
    | x => x.getStr?
  want "limit" [match got with | .ok b => toString b | .error e => errName e] [exp]

def optStr : Option Nat → String | some n => toString n | none => "none"

/-- The 256-bit routines: both the limb-by-limb copy and the plain floor used in the proofs. -/
def checkU256 (j : Json) : P Unit := do
  let a ← get j "a"; let b ← get j "b"; let c ← get j "c"; let d ← get j "d"
  let s := fun k => do (← j.getObjVal? k).getStr?
  let r := fun (x : Res Nat) => optStr x.toOption
  want "mul_div" [optStr (U256.mulDiv a b d), r (mulDiv a b d)] [← s "div", ← s "div"]
  want "mul_div_ceil" [optStr (U256.mulDivCeil a b d), r (mulDivCeil a b d)] [← s "ceil", ← s "ceil"]
  want "cmp_products" [match U256.cmpProducts a b c d with | .lt => "Less" | .eq => "Equal" | .gt => "Greater"] [← s "cmp"]

/-- The close rule. `slots` holds the SlotHashes entries, newest first, as [slot, hash, flip closes]. -/
def checkClose (j : Json) : P Unit := do
  let rows ← (← (← j.getObjVal? "slots").getArr?).mapM fun x => do
    match ← strs x with
    | [s, _, f] => pure (s.toNat!, f == "1")
    | _ => throw "bad slot"
  let view : Nat → Option Bool := fun c =>
    (Close.search (fun i => (rows[i]?.map (·.1)).getD 0) c 0 rows.size).bind fun i => rows[i]?.map (·.2)
  let o ← get j "open"; let mn ← get j "min"; let mx ← get j "max"
  want "closed_at"
    [optStr (Close.closedAt view (Close.first o mn) (Close.last o mn mx) (← get j "checked_to") (← get j "now"))]
    [← (← j.getObjVal? "out").getStr?]

def check (line : String) : P Unit := do
  let j ← Json.parse line
  match ← (← j.getObjVal? "k").getStr? with
  | "clear" => checkClear j
  | "limit" => checkLimit j
  | "u256" => checkU256 j
  | "close" => checkClose j
  | k => throw s!"unknown case kind {k}"

partial def runFile (path : String) : IO Nat := do
  let h ← IO.FS.Handle.mk path .read
  let rec go (n : Nat) : IO Nat := do
    let line ← h.getLine
    if line.isEmpty then return n
    if line.trimAscii.isEmpty then return ← go n
    match check line with
    | .ok () => go (n + 1)
    | .error e => throw <| IO.userError s!"{path} line {n + 1}: {e}\ncase: {line}"
  go 0

def main (args : List String) : IO UInt32 := do
  if args.isEmpty then
    IO.eprintln "usage: lake exe parity FILE.jsonl ..."
    return 2
  let mut total := 0
  for f in args do
    let n ← runFile f
    IO.println s!"{f}: {n} cases identical"
    total := total + n
  if total = 0 then
    IO.eprintln "no cases found"
    return 1
  IO.println s!"Rust = Lean on {total} cases"
  return 0
