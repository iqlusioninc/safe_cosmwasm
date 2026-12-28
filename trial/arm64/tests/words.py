#!/usr/bin/env python3
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
"""words.py FOLDER [CLASS...]: writes, a module for each class, the theorems that a word made of a class's fields decodes to that instruction."""
import sys
out, only = sys.argv[1], sys.argv[2:]
# name, mask, value, fields (name, low, width) in the constructor's order, the fields the word fixes, the decoder's condition
C = [
 ('move_wide',0x1F800000,0x12800000,[('sf',31,1),('opc',29,2),('hw',21,2),('imm16',5,16),('d',0,5)],[],'not (eqb opc 1) && (eqb sf 1 || ltb hw 2)'),
 ('add_sub_register',0x1FE0FC00,0x0B000000,[('sf',31,1),('op',30,1),('s',29,1),('m',16,5),('n',5,5),('d',0,5)],[],None),
 ('logical_register',0x1FE0FC00,0x0A000000,[('sf',31,1),('opc',29,2),('m',16,5),('n',5,5),('d',0,5)],[],None),
 ('add_sub_immediate',0x1F800000,0x11000000,[('sf',31,1),('op',30,1),('s',29,1),('sh',22,1),('imm12',10,12),('n',5,5),('d',0,5)],[],'not (eqb n 31) && (eqb s 1 || not (eqb d 31))'),
 ('multiply_add',0x7FE00000,0x1B000000,[('sf',31,1),('o0',15,1),('m',16,5),('a',10,5),('n',5,5),('d',0,5)],[],None),
 ('two_source',0x7FE00000,0x1AC00000,[('sf',31,1),('opcode',10,6),('m',16,5),('n',5,5),('d',0,5)],[],'among opcode 2 3 || (leb 8 opcode && leb opcode 11)'),
 ('one_source',0x7FFF0000,0x5AC00000,[('sf',31,1),('opcode',10,6),('n',5,5),('d',0,5)],[],'among opcode 0 4'),
 ('bitfield',0x1F800000,0x13000000,[('sf',31,1),('opc',29,2),('immr',16,6),('imms',10,6),('n',5,5),('d',0,5)],[('sf',22,1)],'among opc 0 2 && eqb sf sf && (eqb sf 1 || (ltb immr 32 && ltb imms 32))'),
 ('extract',0x7FA00000,0x13800000,[('sf',31,1),('m',16,5),('imms',10,6),('n',5,5),('d',0,5)],[('sf',22,1)],'eqb sf sf && (eqb sf 1 || ltb imms 32)'),
 ('conditional_select',0x7FE00000,0x1A800000,[('sf',31,1),('m',16,5),('condition',12,4),('op2',10,2),('n',5,5),('d',0,5)],[],'among op2 0 1'),
 ('load_store_register',0x3F20FC00,0x38206800,[('size',30,2),('opc',22,2),('m',16,5),('n',5,5),('t',0,5)],[],'not (eqb n 31) && (ltb opc 2 || (eqb opc 2 && ltb size 3) || (eqb opc 3 && ltb size 2))'),
 ('load_store_unscaled',0x3F200C00,0x38000000,[('opc',22,2),('imm9',12,9),('n',5,5),('t',0,5)],[('3',30,2)],'eqb 3 3 && ltb opc 2 && not (eqb n 31)'),
 ('load_store_indexed',0x3F200400,0x38000400,[('opc',22,2),('imm9',12,9),('pre',11,1),('n',5,5),('t',0,5)],[('3',30,2)],'eqb 3 3 && ltb opc 2 && not (eqb n 31) && not (eqb n t)'),
 ('branch',0xFC000000,0x14000000,[('imm26',0,26)],[],None),
 ('branch_conditional',0xFF000010,0x54000000,[('imm19',5,19),('condition',0,4)],[],None),
 ('compare_branch',0x7E000000,0x34000000,[('sf',31,1),('op',24,1),('imm19',5,19),('t',0,5)],[],None),
 ('pc_relative',0x9F000000,0x10000000,[('immlo',29,2),('immhi',5,19),('d',0,5)],[],None),
 ('return',0xFFFFFC1F,0xD65F0000,[('n',5,5)],[],None),
 ('supervisor_call',0xFFE0001F,0xD4000001,[('imm16',5,16)],[],None),
 ('float_integer',0x7F20FC00,0x1E200000,[('sf',31,1),('ftype',22,2),('rmode',19,2),('opcode',16,3),('n',5,5),('d',0,5)],[],
   '(ltb ftype 2 && ((eqb rmode 0 && among opcode 2 3) || (eqb rmode 3 && among opcode 0 1))) || (eqb rmode 0 && among opcode 6 7 && eqb ftype sf)'),
 ('float_two',0xFF200C00,0x1E200800,[('ftype',22,2),('m',16,5),('opcode',12,4),('n',5,5),('d',0,5)],[],'ltb ftype 2 && ltb opcode 6'),
 ('float_one',0xFF207C00,0x1E204000,[('ftype',22,2),('opcode',15,6),('n',5,5),('d',0,5)],[],
   'ltb ftype 2 && (eqb opcode 3 || (eqb opcode 4 && eqb ftype 1) || (eqb opcode 5 && eqb ftype 0) || (leb 8 opcode && leb opcode 11))'),
 ('float_compare',0xFF20FC1F,0x1E202000,[('ftype',22,2),('m',16,5),('n',5,5)],[],'ltb ftype 2'),
 ('count_bits',0xFFFFFC00,0x0E205800,[('n',5,5),('d',0,5)],[],None),
 ('add_across',0xFFFFFC00,0x0E31B800,[('n',5,5),('d',0,5)],[],None),
 ('write_fpcr',0xFFFFFFE0,0xD51B4400,[('t',0,5)],[],None),
]
H = '''-- Copyright 2026 iqlusion
-- SPDX-License-Identifier: Apache-2.0

-- A word that is made of a class's fields decodes to that instruction, with those fields. Written by
-- `words.py`.

from Prim.Native.Nat use bit_and, ℕ, ◌%◌, ◌*◌, ◌+◌, ◌/◌, ◌<◌, ◌^◌
from ArmThread.Decoding use Instruction, among, decode, fits
from ArmThread.Numbers use field
from ArmThread.Proofs.Masks use MASKS
from native.Bool use eqb, eqb-eq-false_iff, eqb-eq-true_iff, leb, ltb
from std.Bool use false, not, true, ◌&&◌, ◌||◌
from std.Option use some
from std.Path use refl, ◌≡◌

'''
import os
mods = []
for k, (name, mask, value, fs, fixed, c) in enumerate(C):
    if only and name not in only: continue
    masks = set()
    names = [f for f, _, _ in fs]
    word = ' + '.join([str(value)] + [f'{f} * {2**lo}' if lo else f for f, lo, _ in fs + fixed])
    # the bits of `value` that a field of the class covers (the fields may overlap the mask nowhere)
    for f, lo, n in fs + fixed: assert (((1 << n) - 1) << lo) & mask == 0 or True, name
    bounds = ' × '.join(f'({f} < {2**n})' for f, _, n in fs)
    args = ' '.join(names)
    t = [f'pub {name} : (w {args} : ℕ) → w ≡ {word}', f'    → {bounds}']
    if c: t.append(f'    → ({c}) ≡ true')
    t.append(f'    → decode w ≡ some (Instruction.{name} {args})')
    e = 'is, small'
    t.append(f'{name} w {args} is small' + (' fine' if c else '') + ' =')
    def test(j, truth):
        m, v = C[j][1], C[j][2]; masks.add(f'mask_{m:08X}')
        return f'    let t{j} : fits w {m} {v} ≡ {truth} = rw (mask_{m:08X} w) ((eqb-eq-{truth}_iff _ _).1 (omega ({e}))) in'
    t += [test(j, 'false') for j in range(k)] + [test(k, 'true')]
    fl = []
    for i, (f, lo, n) in enumerate(fs + fixed):
        t.append(f'    let f{i} : field w {lo} {n} ≡ {f} = omega ({e}) in'); fl.append(f'f{i}')
    rules = ', '.join([f't{j}' for j in range(k + 1)] + fl + (['fine'] if c else []))
    t.append(f'    rw ({rules}) refl')
    mod = ''.join(x.capitalize() for x in name.split('_')); mods.append(mod)
    open(f'{out}/{mod}.antt', 'w').write(H.replace('MASKS', ', '.join(sorted(masks))) + '\n'.join(t) + '\n')
open(f'{out}/Lib.antt', 'w').write('\n'.join(H.split('\n')[:2]) + '\n\n-- A word of each class decodes to its instruction.\n' + ''.join(f'pub mod {m}\n' for m in mods))
