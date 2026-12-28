#!/usr/bin/env python3
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
"""Test cases for the ARM64 model: random words of every class that the model decodes, and random
states, run once each on qemu, and written out as AnTT declarations that the model must compute.

gen.py SEED COUNT OUT_DIR: writes OUT_DIR/cases.s, runs it under qemu, and writes OUT_DIR/Cases.antt
(and OUT_DIR/rejected.txt with the words that the model must not decode).
"""
import os, random, struct, subprocess, sys

REGS = list(range(28)) + [31]  # x28 to x30 belong to the harness
M64 = (1 << 64) - 1


def f(w, lo, n):
    return (w >> lo) & ((1 << n) - 1)


def fits(w, mask, value):
    return w & mask == value


# ---- A mirror of ArmThread.Decoding.decode: only which words it takes, and of which class

def decodes(w):
    """The class that the model gives the word, or None. Must agree with Decoding.antt (checked: the
    AnTT file states it for each word)."""
    sf = f(w, 31, 1)
    if fits(w, 0x1F800000, 0x12800000):
        return 'move_wide' if f(w, 29, 2) != 1 and (sf == 1 or f(w, 21, 2) < 2) else None
    if fits(w, 0x1FE0FC00, 0x0B000000):
        return 'add_sub_register'
    if fits(w, 0x1FE0FC00, 0x0A000000):
        return 'logical_register'
    if fits(w, 0x1F800000, 0x11000000):
        s, n, d = f(w, 29, 1), f(w, 5, 5), f(w, 0, 5)
        return 'add_sub_immediate' if n != 31 and (s == 1 or d != 31) else None
    if fits(w, 0x7FE00000, 0x1B000000):
        return 'multiply_add'
    if fits(w, 0x7FE00000, 0x1AC00000):
        o = f(w, 10, 6)
        return 'two_source' if o in (2, 3) or 8 <= o <= 11 else None
    if fits(w, 0x7FFF0000, 0x5AC00000):
        return 'one_source' if f(w, 10, 6) in (0, 4) else None
    if fits(w, 0x1F800000, 0x13000000):
        opc, immr, imms = f(w, 29, 2), f(w, 16, 6), f(w, 10, 6)
        ok = opc in (0, 2) and f(w, 22, 1) == sf and (sf == 1 or (immr < 32 and imms < 32))
        return 'bitfield' if ok else None
    if fits(w, 0x7FA00000, 0x13800000):
        ok = f(w, 22, 1) == sf and (sf == 1 or f(w, 10, 6) < 32)
        return 'extract' if ok else None
    if fits(w, 0x7FE00000, 0x1A800000):
        return 'conditional_select' if f(w, 10, 2) in (0, 1) else None
    if fits(w, 0x3F20FC00, 0x38206800):
        size, opc, n = f(w, 30, 2), f(w, 22, 2), f(w, 5, 5)
        ok = n != 31 and (opc < 2 or (opc == 2 and size < 3) or (opc == 3 and size < 2))
        return 'load_store_register' if ok else None
    if fits(w, 0x3F200C00, 0x38000000):
        ok = f(w, 30, 2) == 3 and f(w, 22, 2) < 2 and f(w, 5, 5) != 31
        return 'load_store_unscaled' if ok else None
    if fits(w, 0x3F200400, 0x38000400):
        n, t = f(w, 5, 5), f(w, 0, 5)
        ok = f(w, 30, 2) == 3 and f(w, 22, 2) < 2 and n != 31 and n != t
        return 'load_store_indexed' if ok else None
    if fits(w, 0xFC000000, 0x14000000):
        return 'branch'
    if fits(w, 0xFF000010, 0x54000000):
        return 'branch_conditional'
    if fits(w, 0x7E000000, 0x34000000):
        return 'compare_branch'
    if fits(w, 0x9F000000, 0x10000000):
        return 'pc_relative'
    if fits(w, 0xFFFFFC1F, 0xD65F0000):
        return 'return'
    if fits(w, 0xFFE0001F, 0xD4000001):
        return 'supervisor_call'
    if fits(w, 0x7F20FC00, 0x1E200000):
        ftype, rmode, opcode = f(w, 22, 2), f(w, 19, 2), f(w, 16, 3)
        converts = ftype < 2 and ((rmode == 0 and opcode in (2, 3)) or (rmode == 3 and opcode in (0, 1)))
        moves = rmode == 0 and opcode in (6, 7) and ftype == sf
        return 'float_integer' if converts or moves else None
    if fits(w, 0xFF200C00, 0x1E200800):
        return 'float_two' if f(w, 22, 2) < 2 and f(w, 12, 4) < 6 else None
    if fits(w, 0xFF207C00, 0x1E204000):
        ftype, o = f(w, 22, 2), f(w, 15, 6)
        ok = ftype < 2 and (o == 3 or (o == 4 and ftype == 1) or (o == 5 and ftype == 0) or 8 <= o <= 11)
        return 'float_one' if ok else None
    if fits(w, 0xFF20FC1F, 0x1E202000):
        return 'float_compare' if f(w, 22, 2) < 2 else None
    if fits(w, 0xFFFFFC00, 0x0E205800):
        return 'count_bits'
    if fits(w, 0xFFFFFC00, 0x0E31B800):
        return 'add_across'
    if fits(w, 0xFFFFFFE0, 0xD51B4400):
        return 'write_fpcr'
    return None


# ---- Values

def int_value(r):
    k = r.randrange(12)
    edges = [0, 1, M64, 1 << 63, (1 << 63) - 1, 1 << 32, (1 << 32) - 1, 1 << 31, (1 << 31) - 1,
             0xFFFFFFFF80000000, 0x8000000000000001]
    if k < 5:
        return r.choice(edges)
    if k < 7:
        return r.randrange(64)
    if k < 8:
        return (M64 - r.randrange(64)) & M64
    if k < 9:
        return r.getrandbits(32)
    return r.getrandbits(64)


def f64_value(r):
    k = r.randrange(10)
    if k < 6:
        sign = r.getrandbits(1) << 63
        pick = r.randrange(16)
        if pick == 0: return sign
        if pick == 1: return sign | 0x7FF0000000000000
        if pick == 2: return sign | 0x7FF8000000000000 | r.getrandbits(51)  # quiet NaN
        if pick == 3: return sign | 0x7FF0000000000000 | (r.getrandbits(51) or 1)  # signaling
        if pick == 4: return sign | r.getrandbits(52)  # subnormal
        if pick == 5: return sign | 0x7FEFFFFFFFFFFFFF
        if pick == 6: return sign | 0x0010000000000000
        if pick == 7: return sign | struct.unpack('<Q', struct.pack('<d', r.choice(
            [0.5, 1.5, 2.5, -0.0, 1.0, 3.5, 0.49999999999999994, 4503599627370495.5])))[0]
        if pick == 8: return sign | struct.unpack('<Q', struct.pack('<d', float(r.choice(
            [2**63, 2**64, 2**31, 2**32, 2**63 - 1024, 2**31 - 1, 2**32 - 1, 2**53, 2**53 + 2]))))[0]
        if pick == 9: return sign | struct.unpack('<Q', struct.pack('<d', r.uniform(-1e3, 1e3)))[0]
        if pick == 10: return sign | struct.unpack('<Q', struct.pack('<d', float(r.randrange(-100, 100)) + r.choice([0, 0.5, 0.25, 0.75])))[0]
        return r.getrandbits(64)
    if k < 8:
        return f32_value(r) | (r.getrandbits(32) << 32 if r.random() < 0.3 else 0)
    return r.getrandbits(64)


def f32_value(r):
    sign = r.getrandbits(1) << 31
    pick = r.randrange(14)
    if pick == 0: return sign
    if pick == 1: return sign | 0x7F800000
    if pick == 2: return sign | 0x7FC00000 | r.getrandbits(22)
    if pick == 3: return sign | 0x7F800000 | (r.getrandbits(22) or 1)
    if pick == 4: return sign | r.getrandbits(23)
    if pick == 5: return sign | 0x7F7FFFFF
    if pick == 6: return sign | 0x00800000
    if pick == 7: return sign | struct.unpack('<I', struct.pack('<f', r.choice([0.5, 1.5, 2.5, 1.0, 3.5, 8388607.5])))[0]
    if pick == 8: return sign | struct.unpack('<I', struct.pack('<f', float(r.choice([2**63, 2**64, 2**31, 2**32, 2**24, 2**24 + 2]))))[0]
    if pick == 9: return sign | struct.unpack('<I', struct.pack('<f', r.uniform(-1e3, 1e3)))[0]
    return r.getrandbits(32)


def vector(r, floats):
    low = f64_value(r) if floats else r.getrandbits(64)
    return low | (r.getrandbits(64) << 64 if r.random() < 0.7 else 0)


# ---- Words

def reg(r):
    return r.choice(REGS)


def word(r, cls):
    """A random word of the class, mostly with fields that the model takes."""
    g = r.getrandbits
    sf = g(1)
    if cls == 'move_wide':
        opc = r.choice([0, 2, 3, 3, 1])
        hw = g(2) if sf else r.choice([0, 1, 0, 1, 2])
        return sf << 31 | opc << 29 | 0b100101 << 23 | hw << 21 | g(16) << 5 | reg(r)
    if cls == 'add_sub_register':
        return sf << 31 | g(2) << 29 | 0b01011 << 24 | reg(r) << 16 | reg(r) << 5 | reg(r)
    if cls == 'logical_register':
        return sf << 31 | g(2) << 29 | 0b01010 << 24 | reg(r) << 16 | reg(r) << 5 | reg(r)
    if cls == 'add_sub_immediate':
        imm = r.choice([g(12), g(3), 0xFFF])
        return sf << 31 | g(2) << 29 | 0b100010 << 23 | g(1) << 22 | imm << 10 | reg(r) << 5 | reg(r)
    if cls == 'multiply_add':
        return sf << 31 | 0b11011 << 24 | reg(r) << 16 | g(1) << 15 | reg(r) << 10 | reg(r) << 5 | reg(r)
    if cls == 'two_source':
        op = r.choice([2, 3, 8, 9, 10, 11, 2, 3, 4])
        return sf << 31 | 0b11010110 << 21 | reg(r) << 16 | op << 10 | reg(r) << 5 | reg(r)
    if cls == 'one_source':
        return sf << 31 | 1 << 30 | 0b11010110 << 21 | r.choice([0, 4, 4, 5]) << 10 | reg(r) << 5 | reg(r)
    if cls == 'bitfield':
        n = sf if r.random() < 0.95 else 1 - sf
        top = 64 if sf else 32
        return (sf << 31 | r.choice([0, 2, 0, 2, 1]) << 29 | 0b100110 << 23 | n << 22
                | r.randrange(top) << 16 | r.randrange(top) << 10 | reg(r) << 5 | reg(r))
    if cls == 'extract':
        top = 64 if sf else 32
        return sf << 31 | 0b100111 << 23 | sf << 22 | reg(r) << 16 | r.randrange(top) << 10 | reg(r) << 5 | reg(r)
    if cls == 'conditional_select':
        return sf << 31 | 0b11010100 << 21 | reg(r) << 16 | g(4) << 12 | r.choice([0, 1, 0, 1, 2]) << 10 | reg(r) << 5 | reg(r)
    if cls == 'load_store_register':
        size, opc = r.choice([(s, o) for s in range(4) for o in range(4)])
        return size << 30 | 0b111 << 27 | opc << 22 | 1 << 21 | reg(r) << 16 | 0b011 << 13 | 0b10 << 10 | r.choice(REGS[:28]) << 5 | reg(r)
    if cls == 'load_store_unscaled':
        return 3 << 30 | 0b111 << 27 | g(1) << 22 | g(9) << 12 | r.choice(REGS[:28]) << 5 | reg(r)
    if cls == 'load_store_indexed':
        return 3 << 30 | 0b111 << 27 | g(1) << 22 | g(9) << 12 | g(1) << 11 | 1 << 10 | r.choice(REGS[:28]) << 5 | reg(r)
    if cls == 'branch':
        return 0b000101 << 26 | (r.choice([-2, 1, 2, 3]) & ((1 << 26) - 1))
    if cls == 'branch_conditional':
        return 0b01010100 << 24 | (r.choice([-2, 1, 2, 3]) & ((1 << 19) - 1)) << 5 | g(4)
    if cls == 'compare_branch':
        return sf << 31 | 0b011010 << 25 | g(1) << 24 | (r.choice([-2, 1, 2, 3]) & ((1 << 19) - 1)) << 5 | reg(r)
    if cls == 'pc_relative':
        return g(2) << 29 | 0b10000 << 24 | g(19) << 5 | reg(r)
    if cls == 'return':
        return 0xD65F0000 | r.choice(REGS[:28]) << 5
    if cls == 'float_integer':
        rmode, opcode = r.choice([(0, 2), (0, 3), (3, 0), (3, 1), (0, 6), (0, 7)])
        ftype = r.choice([0, 1]) if opcode < 6 else sf
        return sf << 31 | 0b11110 << 24 | ftype << 22 | 1 << 21 | rmode << 19 | opcode << 16 | reg(r) << 5 | reg(r)
    if cls == 'float_two':
        return 0b11110 << 24 | g(1) << 22 | 1 << 21 | reg(r) << 16 | r.randrange(6) << 12 | 0b10 << 10 | reg(r) << 5 | reg(r)
    if cls == 'float_one':
        ftype, op = r.choice([(0, 3), (1, 3), (1, 4), (0, 5)] + [(t, o) for t in (0, 1) for o in (8, 9, 10, 11)])
        return 0b11110 << 24 | ftype << 22 | 1 << 21 | op << 15 | 0b10000 << 10 | reg(r) << 5 | reg(r)
    if cls == 'float_compare':
        return 0b11110 << 24 | g(1) << 22 | 1 << 21 | reg(r) << 16 | 0b1000 << 10 | reg(r) << 5
    if cls == 'count_bits':
        return 0x0E205800 | reg(r) << 5 | reg(r)
    if cls == 'add_across':
        return 0x0E31B800 | reg(r) << 5 | reg(r)
    raise ValueError(cls)


CLASSES = ['move_wide', 'add_sub_register', 'logical_register', 'add_sub_immediate', 'multiply_add',
           'two_source', 'one_source', 'bitfield', 'extract', 'conditional_select', 'load_store_register',
           'load_store_unscaled', 'load_store_indexed', 'branch', 'branch_conditional', 'compare_branch',
           'pc_relative', 'return', 'float_integer', 'float_two', 'float_one', 'float_compare', 'count_bits',
           'add_across']
FLOATS = {'float_integer', 'float_two', 'float_one', 'float_compare'}

# Block layout, in bytes: x0 to x27, NZCV, the instruction's address, the scratch's address, V0 to V31,
# the scratch, and for the state after, the landing count in place of the addresses
X, NZCV, PC, SCRATCH_AT, V, SCRATCH, BLOCK = 0, 224, 232, 240, 256, 768, 832
SCRATCH_BYTES = 64


def memory_fixup(r, w, cls):
    """(register, offset from the scratch) to set after loading, for a load or a store, so that the
    access falls in the scratch; and a register value to set for the offset register."""
    if cls == 'load_store_register':
        size = f(w, 30, 2)
        n, m = f(w, 5, 5), f(w, 16, 5)
        d = r.randrange(SCRATCH_BYTES - (1 << size) + 1)
        if m == 31:
            return [(n, d)], {}
        if m == n:
            return None  # the address is twice the register: leave it out
        k = r.choice([0, r.randrange(1, 64)])
        # n + m = scratch + d: m is -k or a small positive number
        if k and r.random() < 0.5:
            return [(n, d + k)], {m: (-k) & M64}
        j = r.randrange(d + 1)
        return [(n, d - j)], {m: j}
    imm = f(w, 12, 9)
    imm = imm - 512 if imm >= 256 else imm
    n = f(w, 5, 5)
    d = r.randrange(SCRATCH_BYTES - 8 + 1)
    if cls == 'load_store_unscaled' or f(w, 11, 1) == 1:  # the address is n + imm
        return [(n, d - imm)], {}
    return [(n, d)], {}


def make_case(r, cls):
    while True:
        w = word(r, cls)
        if decodes(w) == cls:
            break
    xs = [int_value(r) for _ in range(28)]
    vs = [vector(r, cls in FLOATS) for _ in range(32)]
    if cls == 'two_source' and r.random() < 0.3:  # division's edges
        n, m = f(w, 5, 5), f(w, 16, 5)
        if n < 28: xs[n] = r.choice([1 << 63, 0xFFFFFFFF80000000, 1 << 31])
        if m < 28: xs[m] = r.choice([M64, 0, 0xFFFFFFFF])
    nzcv = r.getrandbits(4) << 28
    fix = []
    if cls.startswith('load_store'):
        got = memory_fixup(r, w, cls)
        if got is None:
            return None
        fix, values = got
        for k, v in values.items():
            xs[k] = v
        fix = [('scratch', n, d) for n, d in fix]
    if cls == 'return':
        fix = [('land', f(w, 5, 5), 2)]
    scratch = [r.getrandbits(8) for _ in range(SCRATCH_BYTES)]
    return dict(word=w, cls=cls, xs=xs, vs=vs, nzcv=nzcv, fix=fix, scratch=scratch)


def assembly(cases):
    out = ['.text', '.global _start', '_start:', '  msr fpcr, xzr']
    data = ['.data', '.balign 16']
    for k, c in enumerate(cases):
        data.append(f'in_{k}:')
        data.append('  .quad ' + ', '.join(str(x) for x in c['xs']))
        data.append(f'  .quad {c["nzcv"]}, 0, 0, 0')
        for v in c['vs']:
            data.append(f'  .quad {v & M64}, {v >> 64}')
        data.append('  .byte ' + ', '.join(str(b) for b in c['scratch']))
        o = []
        o.append(f'  adrp x28, in_{k}')
        o.append(f'  add x28, x28, :lo12:in_{k}')
        for i in range(0, 32, 2):
            o.append(f'  ldp q{i}, q{i + 1}, [x28, #{V + 16 * i}]')
        o.append(f'  ldr x30, [x28, #{NZCV}]')
        o.append('  msr nzcv, x30')
        for i in range(0, 28, 2):
            o.append(f'  ldp x{i}, x{i + 1}, [x28, #{X + 8 * i}]')
        for kind, n, d in c['fix']:
            if kind == 'scratch':
                o.append(f'  add x{n}, x28, #{SCRATCH + d}')
            else:
                o.append(f'  adr x{n}, t_{k} + {4 * d}')
        # The state before
        o.append(f'  adrp x29, out_{k}')
        o.append(f'  add x29, x29, :lo12:out_{k}')
        for i in range(0, 28, 2):
            o.append(f'  stp x{i}, x{i + 1}, [x29, #{X + 8 * i}]')
        o.append('  mrs x30, nzcv')
        o.append(f'  str x30, [x29, #{NZCV}]')
        o.append(f'  adr x30, t_{k}')
        o.append(f'  str x30, [x29, #{PC}]')
        o.append(f'  add x30, x28, #{SCRATCH}')
        o.append(f'  str x30, [x29, #{SCRATCH_AT}]')
        for i in range(0, 32, 2):
            o.append(f'  stp q{i}, q{i + 1}, [x29, #{V + 16 * i}]')
        o.append('  movz x30, #0')
        o.append(f'  b t_{k}')
        o.append('  add x30, x30, #8')
        o.append(f'  b after_{k}')
        o.append(f't_{k}:')
        o.append(f'  .inst 0x{c["word"]:08x}')
        o.append('  add x30, x30, #1')
        o.append('  add x30, x30, #1')
        o.append('  add x30, x30, #1')
        o.append(f'after_{k}:')
        o.append(f'  adrp x29, out_{k} + {BLOCK}')
        o.append(f'  add x29, x29, :lo12:out_{k} + {BLOCK}')
        o.append(f'  str x30, [x29, #{PC}]')
        for i in range(0, 28, 2):
            o.append(f'  stp x{i}, x{i + 1}, [x29, #{X + 8 * i}]')
        o.append('  mrs x30, nzcv')
        o.append(f'  str x30, [x29, #{NZCV}]')
        for i in range(0, 32, 2):
            o.append(f'  stp q{i}, q{i + 1}, [x29, #{V + 16 * i}]')
        for i in range(0, SCRATCH_BYTES, 8):
            o.append(f'  ldr x30, [x28, #{SCRATCH + i}]')
            o.append(f'  str x30, [x29, #{SCRATCH + i}]')
        out.extend(o)
    total = 2 * BLOCK * len(cases)
    out += ['  adrp x1, out_0', '  add x1, x1, :lo12:out_0', f'  movz x2, #{total & 0xFFFF}',
            f'  movk x2, #{total >> 16}, lsl #16', 'write_more:', '  movz x0, #1', '  movz x8, #64', '  svc #0',
            '  cmp x0, #0', '  b.le failed', '  add x1, x1, x0', '  sub x2, x2, x0', '  cbnz x2, write_more',
            '  movz x0, #0', '  movz x8, #94', '  svc #0', 'failed:', '  movz x0, #1', '  movz x8, #94', '  svc #0']
    bss = ['.bss', '.balign 16'] + [f'out_{k}: .skip {2 * BLOCK}' for k in range(len(cases))]
    return '\n'.join(out + data + bss) + '\n'


def q(b, at):
    return struct.unpack_from('<Q', b, at)[0]


def parse(blob, cases):
    for k, c in enumerate(cases):
        before = blob[2 * BLOCK * k: 2 * BLOCK * k + BLOCK]
        after = blob[2 * BLOCK * k + BLOCK: 2 * BLOCK * (k + 1)]
        def state(b):
            return dict(xs=[q(b, X + 8 * i) for i in range(28)], nzcv=q(b, NZCV),
                        vs=[q(b, V + 16 * i) | q(b, V + 16 * i + 8) << 64 for i in range(32)],
                        scratch=list(b[SCRATCH:SCRATCH + SCRATCH_BYTES]))
        c['before'] = state(before)
        c['before']['scratch'] = c['scratch']
        c['before']['pc'] = q(before, PC)
        c['before']['at'] = q(before, SCRATCH_AT)
        c['after'] = state(after)
        landing = q(after, PC)
        offset = {3: 1, 2: 2, 1: 3, 8: -2}[landing]
        c['after']['pc'] = (c['before']['pc'] + 4 * offset) & M64
        c['after']['scratch'] = c['after']['scratch']


def nats(xs):
    return '[ ' + ', '.join(str(x) for x in xs) + ' ]'


def antt(cases, module):
    lines = ['-- Generated by gen.py from runs on qemu: what the model must compute for each word and state.',
             '', 'from ArmTests.Testing use test', 'from std.Bool use true', 'from std.List use [], ◌∷◌', 'from std.Path use refl, ◌≡◌', '']
    for k, c in enumerate(cases):
        b, a = c['before'], c['after']
        lines.append(f'-- {c["cls"]}')
        lines.append(f'case{k} : test 0x{c["word"]:08x} {b["pc"]} {b["nzcv"] >> 28} {b["at"]} {nats(b["xs"])}')
        lines.append(f'    {nats(b["vs"])}')
        lines.append(f'    {nats(b["scratch"])}')
        lines.append(f'    {a["pc"]} {a["nzcv"] >> 28} {nats(a["xs"])}')
        lines.append(f'    {nats(a["vs"])}')
        lines.append(f'    {nats(a["scratch"])} ≡ true')
        lines.append('unfolding std.Option.Option-elim X86.Std.BitVec.toNat X86.Std.BitVec.ofNat')
        lines.append(f'case{k} = refl')
        lines.append('')
    return '\n'.join(lines)


def main():
    seed, count, out = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    classes = sys.argv[4].split(',') if len(sys.argv) > 4 else CLASSES
    r = random.Random(seed)
    os.makedirs(out, exist_ok=True)
    cases = []
    while len(cases) < count:
        c = make_case(r, classes[len(cases) % len(classes)])
        if c:
            cases.append(c)
    with open(f'{out}/cases.s', 'w') as fh:
        fh.write(assembly(cases))
    subprocess.run(['aarch64-linux-gnu-as', '-o', f'{out}/cases.o', f'{out}/cases.s'], check=True)
    subprocess.run(['aarch64-linux-gnu-ld', '-o', f'{out}/cases', f'{out}/cases.o'], check=True)
    blob = subprocess.run(['qemu-aarch64', f'{out}/cases'], check=True, capture_output=True).stdout
    assert len(blob) == 2 * BLOCK * len(cases), len(blob)
    parse(blob, cases)
    name = os.path.basename(out.rstrip('/'))
    with open(f'{out}/Cases.antt', 'w') as fh:
        fh.write(antt(cases, name))
    # Words the model must not decode: random words, and words of each class with fields it leaves out
    rejected = []
    while len(rejected) < count // 4:
        w = r.getrandbits(32) if r.random() < 0.5 else word(r, r.choice(CLASSES))
        if decodes(w) is None:
            rejected.append(w)
    with open(f'{out}/rejected.txt', 'w') as fh:
        fh.write('\n'.join(f'0x{w:08x}' for w in rejected) + '\n')
    print(f'{len(cases)} cases, {len(rejected)} rejected words')


if __name__ == '__main__':
    main()
