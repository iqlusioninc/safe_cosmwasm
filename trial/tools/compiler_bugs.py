"""compiler_bugs.py TOOLCHAIN WORK [PATTERN]: puts one bug at a time into the compiler, and shows what its proof says.
WORK is where compiler/try proved it. Every bug has to be refused, and the control proved."""
import os, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern = sys.argv[3] if len(sys.argv) > 3 else ''
here = os.path.dirname(os.path.abspath(__file__))
crate = f'{here}/../compiler/wasmc'
P, S, A, L, B = 'pieces.rt', 'slots.rt', 'assemble.rt', 'link.rt', 'body.rt'
BUGS = [('control', P, '', ''),
 ('sub adds', P, 'Arith::Sub => AluOp::Sub', 'Arith::Sub => AluOp::Add'),
 ('or is xor', P, 'Arith::Or => AluOp::Or', 'Arith::Or => AluOp::Xor'),
 ('lt_u is signed', P, 'Test::LtU => Cond::B,', 'Test::LtU => Cond::L,'),
 ('ge_s is gt_s', P, 'Test::GeS => Cond::Ge,', 'Test::GeS => Cond::G,'),
 ('shr_s is shr_u', P, '21 => Calc::Shift { op: ShiftOp::Sar }', '21 => Calc::Shift { op: ShiftOp::Shr }'),
 ('div_s is div_u', P, '14 => Calc::Div,', '13 | 14 => Calc::Div,'),
 ('rem gives the quotient', P, 'src: Rm::Reg { reg: RDX } }));\n        }\n    }\n}', 'src: rax }));\n        }\n    }\n}'),
 ('division without a zero check', P, '    out.push(Piece::NonZero { s });\n', '    out.push(act(Does::Const { dst: RDX, value: 0 }));\n'),
 ('division keeps an old rdx', P, 'Does::Const { dst: RDX, value: 0 }', 'Does::Const { dst: RCX, value: 0 }'),
 ('rotr rotates by one less', P, 'op: UnaryOp::Neg', 'op: UnaryOp::Not'),
 ('i64 arithmetic in 32 bits', P, '124..=138 => (Size::S64', '124..=138 => (Size::S32'),
 ('extend_i32_s has no sign', P, '167 | 173 => Change::Low,\n        172 | 196', '167 | 172 | 173 => Change::Low,\n        196'),
 ('extend8_s takes 16 bits', P, '192 => Change::Sign { from: Narrow::N8', '192 => Change::Sign { from: Narrow::N16'),
 ('eqz tests the low half', P, '80 => Change::IsZero { s: Size::S64 }', '80 => Change::IsZero { s: Size::S32 }'),
 ('a flag keeps the high bytes', P, 'Does::Movzx { from: Narrow::N8', 'Does::Movzx { from: Narrow::N16'),
 ('select the wrong way', P, 'cond: Cond::E, s: Size::S64', 'cond: Cond::Ne, s: Size::S64'),
 ('select tests 64 bits', P, 'Does::Test { w: Width::W32, a: Rm', 'Does::Test { w: Width::W64, a: Rm'),
 ('two slots share a word', P, 'slot as i32 - 11', 'slot as i32 - 12'),
 ('a slot in a scratch register', P, 'Reg { n: 3 }', 'Reg { n: 2 }'),
 ('a slot at the limit', P, 'if to >= limit || a >= limit || b >= limit {', 'if to >= limit || a >= limit || b > limit {'),
 ('operands swapped', P, 'out.push(load(RAX, a));\n            out.push(load(RCX, b));', 'out.push(load(RAX, b));\n            out.push(load(RCX, a));'),
 ('local.tee drops', S, 'LOCAL_TEE if a < count && have >= 1 => Some((Op::Move { to: a, from: depth - 1 }, depth))', 'LOCAL_TEE if a < count && have >= 1 => Some((Op::Move { to: a, from: depth - 1 }, depth - 1))'),
 ('local.get of an operand', S, 'LOCAL_GET if a < count && depth', 'LOCAL_GET if depth'),
 ('drop can eat a local', S, 'DROP if have >= 1 =>', 'DROP if depth >= 1 =>'),
 ('drop drops two', S, 'DROP if have >= 1 => Some((Op::Keep, depth - 1))', 'DROP if have >= 2 => Some((Op::Keep, depth - 2))'),
 ('any depth at the end', S, '{ Some(ops) } else { None };', '{ Some(ops) } else { Some(Vec::new()) };'),
 ('the zero check jumps wrongly', A, 'cond: Cond::Ne', 'cond: Cond::E'),
 ('the jump is one short', A, 'by: stop.len() as i8 }', 'by: stop.len() as i8 - 1 }'),
 ('the check is of 64 bits', A, 'Size::S32 => Width::W32', 'Size::S32 => Width::W64'),
 ('a trap has another status', A, 'exit(TRAPPED)', 'exit(TRAPPED + 1)'),
 ('an instruction left out', A, '                if !add(&mut code, inst) {\n                    return None;\n                }\n', '                let _ = inst;\n'),
 ('a result exits with 1', L, 'code.extend_from_slice(&exit(0));', 'code.extend_from_slice(&exit(1));'),
 ('an argument one place off', B, 'Op::Const { to: k, value', 'Op::Const { to: k + 1, value'),
 ('the last operation is lost', B, 'while next < ops.len() {\n        if', 'while next + 1 < ops.len() {\n        if'),
 ('the result is a local', B, 'pieces.push(load(RAX, frame.len()))', 'pieces.push(load(RAX, frame.len() / 2))'),
 ('too little stack is fine', B, 'if body.len() < limit {', 'if body.len() < limit - 1 {')]
for name, file, old, new in BUGS:
    count = open(f'{crate}/src/{file}').read().count(old)
    if old and count != 1: sys.exit(f'{name}: found {count} times')
bad = 0
for name, file, old, new in BUGS:
    if not re.search(pattern, name): continue
    shutil.rmtree(f'{work}/bug', ignore_errors=True); shutil.copytree(crate, f'{work}/bug')
    path = f'{work}/bug/src/{file}'; text = open(path).read()
    if old: open(path, 'w').write(text.replace(old, new))
    began = time.time()
    p = subprocess.run(['den1-heavy', f'{here}/jail', toolchain, work, 'env', 'OUT=/w/bugout', 'bash', 'scripts/theorem.sh', 'bug'],
        capture_output=True, text=True)
    said = re.findall(r'^error.*|^    goal [^,\n]*', p.stdout + p.stderr, re.M)
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or said); bad += not fine
    print('' if fine else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(s.strip() for s in said[:3])[:260], flush=True)
print('wrong:', bad); sys.exit(bool(bad))
