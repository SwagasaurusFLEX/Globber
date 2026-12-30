#!/usr/bin/env bash
# Checks everything the README claims. Run from anywhere:  proofs/check.sh
#   1. the Rust tests pass and record their cases;
#   2. every proof compiles, with no `sorry`, no added axiom and no unaudited theorem;
#   3. a second checker (leanchecker) replays the proofs through Lean's kernel;
#   4. Lean and JavaScript give Rust's answer on every recorded case.
# Needs cargo, node and Lean (elan reads the version from proofs/lean-toolchain).
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.elan/bin:$PATH"
export GLOBBER_VECTORS="$PWD/target/math-vectors"
step() { printf '\n== %s\n' "$*"; }
die() { echo "FAILED: $*" >&2; exit 1; }

step "Rust tests, recording every case"
rm -f "$GLOBBER_VECTORS"/*.jsonl
cargo test -q -p globber-math --release
cargo test -q -p globber --release --test close_vectors

cd proofs
step "Lean proofs"
# A fresh clone: fetch Mathlib prebuilt, or lake would compile it from source for hours.
[ -d .lake/packages/mathlib/.lake/build/lib ] || lake exe cache get
log=$(lake build 2>&1) || { echo "$log"; die "the proofs do not compile"; }
echo "compiled"
# Tactics that would let something in without a kernel proof.
if grep -nwE 'sorry|admit|axiom|native_decide|unsafe|implemented_by|extern|skipKernelTC' GlobberProofs.lean GlobberProofs/*.lean; then
  die "forbidden word above"
fi
total=$(cat GlobberProofs/*.lean | grep -cE '^theorem ')
audit=$(lake env lean Audit.lean)
seen=$(grep -cE 'depends on axioms|does not depend on any axioms' <<<"$audit")
[ "$total" = "$seen" ] || die "$total theorems but $seen audited: update Audit.lean"
used=$(grep -oE 'axioms: \[.*\]' <<<"$audit" | grep -oE '[A-Za-z][A-Za-z.]*' | sort -u | grep -vxE 'axioms|propext|Classical.choice|Quot.sound' || true)
[ -z "$used" ] || die "unexpected axioms: $used"
echo "$total theorems, only Lean's standard axioms"

step "Second check of the proofs (leanchecker)"
# One process per file: all of them in one process need more than 7 GB of memory.
ls GlobberProofs/*.lean | sed 's|/|.|; s|\.lean$||' | xargs -P 3 -I{} sh -c 'lake env leanchecker {} && echo "  {} accepted"' ||
  die "leanchecker rejected a file (or ran out of memory)"

step "Rust = Lean"
lake exe parity "$GLOBBER_VECTORS"/*.jsonl ../ui/test/vectors/sample.jsonl

step "Rust = JavaScript"
cd ../ui
node --test test/math.test.mjs | grep -E '^# (tests|pass|fail)|total:|not ok|identical' || true
node --test test/math.test.mjs >/dev/null || die "JavaScript parity"

printf '\nAll checks passed.\n'
