#!/usr/bin/env python3
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
"""bugs.py TOOLCHAIN WORK [JOBS]: puts one deliberate mistake at a time into the encoder, whose proof has to refuse it, and has to
accept it with none. WORK is where ../try proved the encoder."""
import concurrent.futures as cf, os, shutil, subprocess, sys, tempfile
here = os.path.dirname(os.path.realpath(__file__)); tc, work = map(os.path.realpath, sys.argv[1:3])
BUGS = [('none', '', ''),
 ('subs is sub', 'AluOp::Subs => add_sub_register(wide, 1, 1', 'AluOp::Subs => add_sub_register(wide, 1, 0'),
 ('operands swapped', 'AluOp::Sub => add_sub_register(wide, 1, 0, rm, rn', 'AluOp::Sub => add_sub_register(wide, 1, 0, rn, rm'),
 ('stack pointer as base', 'if n == 31 || (opc == 2 && size > 2)', 'if (opc == 2 && size > 2)'),
 ('udiv for sdiv', 'two_source(wide, 3, rm, rn, rd)', 'two_source(wide, 2, rm, rn, rd)'),
 ('branch too far', 'by > 0x3_FFFF', 'by > 0x4_0000'),
 ('branch too far back', 'by < -0x4_0000', 'by < -0x4_0001'),
 ('far branch too far', 'by > 0x1FF_FFFF', 'by > 0x200_0000'),
 ('branch from the next instruction', 'Inst::B { by } => branch(far(by)?)', 'Inst::B { by } => branch(far(by)? / 2)'),
 ('wrong condition', 'Cond::Lt => 11', 'Cond::Lt => 10'),
 ('signed is unsigned', '0, 3 - flag(signed)', '0, 2 + flag(signed)'),
 ('part is not inverted', 'imm: 0xffff - imm, hw', 'imm, hw'),
 ('exit is exit_group of x86', 'EXIT_GROUP: u64 = 94', 'EXIT_GROUP: u64 = 231'),
 ('bytes the other way', 'code.push((w % 256) as u8);\n    code.push((w / 256 % 256) as u8);', 'code.push((w / 256 % 256) as u8);\n    code.push((w % 256) as u8);'),
 ('invert wrong cond', 'Cond::Eq => Cond::Ne,', 'Cond::Eq => Cond::Eq,'),
 ('mov is 32 bits', 'Inst::Alu { op: AluOp::Orr, wide: true, rd, rn: ZR, rm: rn }', 'Inst::Alu { op: AluOp::Orr, wide: false, rd, rn: ZR, rm: rn }'),
 ('low is 64 bits', 'Inst::Alu { op: AluOp::Orr, wide: false, rd, rn: ZR, rm: rn }', 'Inst::Alu { op: AluOp::Orr, wide: true, rd, rn: ZR, rm: rn }'),
 ('cset not inverted', 'Inst::Csinc { wide: true, rd, rn: ZR, rm: ZR, cond: invert(c) }', 'Inst::Csinc { wide: true, rd, rn: ZR, rm: ZR, cond: c }'),
 ('cmp without flags', 'Inst::Alu { op: AluOp::Subs, wide, rd: ZR, rn, rm }', 'Inst::Alu { op: AluOp::Sub, wide, rd: ZR, rn, rm }'),
 ('tst without flags', 'Inst::Alu { op: AluOp::Ands, wide, rd: ZR, rn, rm: rn }', 'Inst::Alu { op: AluOp::And, wide, rd: ZR, rn, rm: rn }'),
 ('lsr is asr', 'ShiftOp::Lsr => Inst::Ubfm { wide, rd, rn, immr: c, imms: bits - 1 },', 'ShiftOp::Lsr => Inst::Sbfm { wide, rd, rn, immr: c, imms: bits - 1 },')]
src = open(here + '/../encoder/src/lib.rt').read()
def run(bug):
    name, a, b = bug
    if a: assert src.count(a) == 1, (name, src.count(a))
    w = tempfile.mkdtemp(prefix='bug-', dir=os.path.dirname(work))
    try:
        for x in ('checked', 'logic', 'ArmThread'): subprocess.run(['cp', '-r', '--reflink=auto', f'{work}/{x}', w], check=True)
        for x in ('encoder', 'scripts'): shutil.copytree(f'{here}/../{x}', f'{w}/{x}')
        if a: open(w + '/encoder/src/lib.rt', 'w').write(src.replace(a, b))
        r = subprocess.run([here + '/../../tools/jail', tc, w, 'bash', 'scripts/encoder.sh'], capture_output=True, text=True)
    finally: shutil.rmtree(w)
    return name, r.returncode == 0, next((l for l in (r.stdout + r.stderr).split('\n') if l.startswith('error')), '')
wrong = 0
with cf.ThreadPoolExecutor(int(sys.argv[3]) if len(sys.argv) > 3 else 3) as pool:
    for (name, proved, why), (_, a, _) in zip(pool.map(run, BUGS), BUGS):
        wrong += proved != (not a); print('proved ' if proved else 'refused', name, '|', why[:110], flush=True)
print('all as they should be' if not wrong else f'{wrong} NOT as they should be'); sys.exit(bool(wrong))
