#!/usr/bin/env python3
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
"""constants.py OUT: what the moves of `loading` leave in the register, a lemma for each part."""
import sys
H = '''-- Copyright 2026 iqlusion
-- SPDX-License-Identifier: Apache-2.0

-- The moves that `loading` lists leave the number in the register, whatever was there.

from Prim.Native.Nat use ℕ, ◌%◌, ◌*◌, ◌+◌, ◌-◌, ◌/◌, ◌<◌, ◌^◌
from Rattle.arm64.specs.Constants use begins, how_many, loading, part_of, parts, skipped, still
from Rattle.arm64.types use Inst
from native.Bool use eqb, eqb-eq-false_iff, eqb-eq-true_iff, ltb
from std.Bool use Bool, cond, false, true
from std.List use List, [], append_assoc, ◌++◌, ◌∷◌
from std.Path use ap, refl, sym, ◌∙◌, ◌≡◌

-- What a move makes of the register's 64 bits, as the model has it
abbrev pub moved : Inst → ℕ → ℕ
moved (Inst.MovN wide rd imm hw) old = 2 ^ 64 - 1 - imm * 2 ^ (16 * hw) % 2 ^ 64
moved (Inst.MovZ wide rd imm hw) old = imm * 2 ^ (16 * hw)
moved (Inst.MovK wide rd imm hw) old =
    old - old / 2 ^ (16 * hw) % 2 ^ 16 * 2 ^ (16 * hw) + imm * 2 ^ (16 * hw)
moved _ old = old

abbrev pub all_moved : List Inst → ℕ → ℕ
all_moved [] old = old
all_moved (i ∷ rest) old = all_moved rest (moved i old)

pub all_moved-append : (a b : List Inst) (old : ℕ) → all_moved (a ++ b) old ≡ all_moved b (all_moved a old)
all_moved-append [] b old = refl
all_moved-append (i ∷ a) b old = all_moved-append a b (moved i old)

-- The parts below `place` are done: the register has them, and above them what the first move left there.
-- While no move was needed yet, they are all the ones to skip.
abbrev pub Done : (inverted first : Bool) (place value r : ℕ) → Type 0
Done false false place value r = r ≡ value % place
Done true false place value r = r ≡ value % place + (18446744073709551616 - place)
Done false true place value r = value % place ≡ 0
Done true true place value r = value % place ≡ place - 1

by_bool : (P : Bool → Type 0) → P false → P true → (b : Bool) → P b
by_bool P f t false = f
by_bool P f t true = t

'''
out = [H]
for k in range(4):
    P, Q = 2 ** (16 * k), 2 ** (16 * k + 16)
    out.append(f'''-- Part {k}
part{k} : (inverted first : Bool) (rd value r part : ℕ)
    → part ≡ value / {P} % 65536
    → Done inverted first {P} value r
    → (same : Bool) → eqb part (skipped inverted) ≡ same
    → Done inverted (still inverted first part) {Q} value (all_moved (part_of inverted first rd part {k}) r)
''' + '\n'.join(f'''part{k} {i} {f} rd value r part is done {s} e =
    let known = (eqb-eq-{s}_iff _ _).0 e in rw e (omega (is, done, known))''' for i in ('false', 'true') for f in ('false', 'true') for s in ('false', 'true')) + '\n')
out.append('''-- And where no part needed a move, the last one
last : (inverted first : Bool) (rd value r : ℕ)
    → value < 2 ^ 64
    → Done inverted first 18446744073709551616 value r
    → all_moved (cond first [ begins inverted rd (skipped inverted) 0 ] []) r ≡ value
last false false rd value r small done = omega (small, done)
last false true rd value r small done = omega (small, done)
last true false rd value r small done = omega (small, done)
last true true rd value r small done = omega (small, done)

start : (inverted : Bool) (value r : ℕ) → Done inverted true 1 value r
start false value r = omega
start true value r = omega

pub parts_load : (inverted : Bool) (rd value r a b c d : ℕ)
    → value < 2 ^ 64
    → a ≡ value % 65536
    → b ≡ value / 65536 % 65536
    → c ≡ value / 4294967296 % 65536
    → d ≡ value / 281474976710656 % 65536
    → all_moved (parts inverted rd a b c d) r ≡ value
parts_load inverted rd value r a b c d small ia ib ic id =
    let f₁ = still inverted true a in
    let f₂ = still inverted f₁ b in
    let f₃ = still inverted f₂ c in
    let f₄ = still inverted f₃ d in
    let r₁ = all_moved (part_of inverted true rd a 0) r in
    let r₂ = all_moved (part_of inverted f₁ rd b 1) r₁ in
    let r₃ = all_moved (part_of inverted f₂ rd c 2) r₂ in
    let r₄ = all_moved (part_of inverted f₃ rd d 3) r₃ in
    let d₁ = part0 inverted true rd value r a (omega ia) (start inverted value r) _ refl in
    let d₂ = part1 inverted f₁ rd value r₁ b ib d₁ _ refl in
    let d₃ = part2 inverted f₂ rd value r₂ c ic d₂ _ refl in
    let d₄ = part3 inverted f₃ rd value r₃ d id d₃ _ refl in
    rw (all_moved-append, all_moved-append, all_moved-append, all_moved-append) (last inverted f₄ rd value r₄ small d₄)

pub loads : (rd value r : ℕ) → value < 2 ^ 64 → all_moved (loading rd value) r ≡ value
loads rd value r small = parts_load _ rd value r _ _ _ _ small refl refl refl refl
''')
open(sys.argv[1], 'w').write('\n'.join(out))
