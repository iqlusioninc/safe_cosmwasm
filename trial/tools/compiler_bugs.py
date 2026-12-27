"""compiler_bugs.py TOOLCHAIN WORK [PATTERN]: puts one bug at a time into the compiler, and shows what its proof says.
WORK is where compiler/try proved it. Every bug has to be refused, and the control proved."""
import os, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern = sys.argv[3] if len(sys.argv) > 3 else ''
here = os.path.dirname(os.path.abspath(__file__))
crate = f'{here}/../compiler/wasmc'
P, S, A, L, B, F, E = 'pieces.rt', 'slots.rt', 'assemble.rt', 'link.rt', 'body.rt', 'flow.rt', 'emit.rt'
BUGS = [('control', P, '', ''),
 ('sub adds', P, 'Arith::Sub => AluOp::Sub', 'Arith::Sub => AluOp::Add'),
 ('or is xor', P, 'Arith::Or => AluOp::Or', 'Arith::Or => AluOp::Xor'),
 ('lt_u is signed', P, 'Test::LtU => Cond::B,', 'Test::LtU => Cond::L,'),
 ('ge_s is gt_s', P, 'Test::GeS => Cond::Ge,', 'Test::GeS => Cond::G,'),
 ('shr_s is shr_u', P, '21 => Calc::Shift { op: ShiftOp::Sar }', '21 => Calc::Shift { op: ShiftOp::Shr }'),
 ('div_s is div_u', P, '13 => Calc::DivSigned', '13 => Calc::Div'),
 ('rem gives the quotient', P, '            push_divide(out, s);\n            out.push(act(Does::Mov { s: Size::S64, dst: RAX, src: Rm::Reg { reg: RDX } }));', '            push_divide(out, s);'),
 ('division without a zero check', P, '    out.push(Piece::NonZero { s });\n    out.push(act(Does::Const', '    out.push(act(Does::Const'),
 ('division keeps an old rdx', P, 'Does::Const { dst: RDX, value: 0 }', 'Does::Const { dst: RCX, value: 0 }'),
 ('rotr rotates by one less', P, 'op: UnaryOp::Neg', 'op: UnaryOp::Not'),
 ('i64 arithmetic in 32 bits', P, '124..=138 => (Size::S64', '124..=138 => (Size::S32'),
 ('extend_i32_s has no sign', P, '167 | 173 => Change::Low,\n        172 | 196', '167 | 172 | 173 => Change::Low,\n        196'),
 ('extend8_s takes 16 bits', P, '192 => Change::Sign { from: Narrow::N8', '192 => Change::Sign { from: Narrow::N16'),
 ('eqz tests the low half', P, '80 => Change::IsZero { s: Size::S64 }', '80 => Change::IsZero { s: Size::S32 }'),
 ('a flag keeps the high bytes', P, 'Does::Movzx { from: Narrow::N8, dst: RAX', 'Does::Movzx { from: Narrow::N16, dst: RAX'),
 ('select the wrong way', P, 'cond: Cond::E, s: Size::S64, dst: RAX, src: Rm::Reg { reg: RDX }', 'cond: Cond::Ne, s: Size::S64, dst: RAX, src: Rm::Reg { reg: RDX }'),
 ('select tests 64 bits', P, 'out.push(act(Does::Test { w: Width::W32, a: Rm', 'out.push(act(Does::Test { w: Width::W64, a: Rm'),
 ('br_if tests 64 bits', P, 'Does::Test { w: Width::W32, a: Rm::Reg { reg: RCX }, b: RCX })\n}', 'Does::Test { w: Width::W64, a: Rm::Reg { reg: RCX }, b: RCX })\n}'),
 ('two slots share a word', P, 'slot as i32 - 11', 'slot as i32 - 12'),
 ('a slot in a scratch register', P, 'Reg { n: 3 }', 'Reg { n: 2 }'),
 ('a slot at the limit', P, 'if to >= limit || a >= limit || b >= limit {', 'if to >= limit || a >= limit || b > limit {'),
 ('operands swapped', P, 'out.push(load(RAX, a));\n            out.push(load(RCX, b));', 'out.push(load(RAX, b));\n            out.push(load(RCX, a));'),
 ('local.tee drops', S, 'LOCAL_TEE if a < count && have >= 1 => Some((Op::Move { to: a, from: depth - 1 }, depth))', 'LOCAL_TEE if a < count && have >= 1 => Some((Op::Move { to: a, from: depth - 1 }, depth - 1))'),
 ('local.get of an operand', S, 'LOCAL_GET if a < count && depth', 'LOCAL_GET if depth'),
 ('drop can eat a local', S, 'DROP if have >= 1 =>', 'DROP if depth >= 1 =>'),
 ('drop drops two', S, 'DROP if have >= 1 => Some((Op::Keep, depth - 1))', 'DROP if have >= 2 => Some((Op::Keep, depth - 2))'),
 ('the zero check jumps wrongly', A, 'cond: Cond::Ne', 'cond: Cond::E'),
 ('the jump is one short', A, 'by: stop.len() as i8 }', 'by: stop.len() as i8 - 1 }'),
 ('the check is of 64 bits', A, 'Size::S32 => Width::W32', 'Size::S32 => Width::W64'),
 ('a trap has another status', A, 'exit(TRAPPED)', 'exit(TRAPPED + 1)'),
 ('an instruction left out', A, '                if !add(&mut code, inst) {\n                    return None;\n                }\n', '                let _ = inst;\n'),
 ('a result exits with 1', L, 'code.extend_from_slice(&exit(0));', 'code.extend_from_slice(&exit(1));'),
 ('too little stack is fine', B, 'if body.len() < limit {', 'if body.len() < limit - 1 {'),
 ('an argument one place off', B, 'Op::Const { to: k, value', 'Op::Const { to: k + 1, value'),
 ('the gas is not set', B, 'all.push(gas);', 'all.push(0);'),
 ('the depth of the arguments is not checked', B, '!is_deep(&depths, 0, frame.len())', 'false'),
 ('an unchecked depth', F, 'pc < depths.len() && depths[pc] != DEAD && depths[pc] - 1 == depth', 'pc < depths.len() && depths[pc] != DEAD'),
 ('a loop is left by a branch to it', F, 'let to = j.x + 1;', 'let to = if j.op == LOOP { j.x } else { j.x + 1 };'),
 ('a branch to a loop takes the results', F, 'if j.op == LOOP { takes } else { j.b as usize }', 'j.b as usize'),
 ('a branch carries the number below', F, 'Carry::One { to: height, from: depth - 1 }', 'Carry::One { to: height, from: height }'),
 ('a branch keeps no number', F, 'if arity == 0 { Carry::Nothing }', 'if arity <= 1 { Carry::Nothing }'),
 ('every branch leaves just one block', F, 'open[open.len() - 1 - levels]', 'open[open.len() - 1 - levels.min(0)]'),
 ('a false if goes to the end', F, 'let to = i.v as usize;', 'let to = i.x;'),
 ('br_if tests the wrong slot', F, 'Some(Step::When { c: d - 1, to, carry })', 'Some(Step::When { c: 0, to, carry })'),
 ('else falls through', F, 'Step::Goto { to: i.x + 1, carry: Carry::Nothing }', 'Step::Goto { to: pc + 1, carry: Carry::Nothing }'),
 ('reachable code taken for dead', F, 'if depths[pc] == DEAD {\n        return Some(Step::Dead);', 'if depths[pc] <= 1 {\n        return Some(Step::Dead);'),
 ('an instruction is free', F, 'Line { cost: i.cost, step }', 'Line { cost: if i.op == LOOP { 0 } else { i.cost }, step }'),
 ('the gas is not checked', E, '    jump(code, Some(Cond::B), count + 1, offsets)', '    true'),
 ('the last gas cannot be spent', E, 'Some(Cond::B), count + 1', 'Some(Cond::Be), count + 1'),
 ('gas is compared as signed', E, 'Some(Cond::B), count + 1', 'Some(Cond::L), count + 1'),
 ('spent gas is a trap', E, 'Some(Cond::B), count + 1', 'Some(Cond::B), count'),
 ('a large cost is free', E, 'if cost >= 1 << 31 {\n        return false;', 'if cost >= 1 << 31 {\n        return true;'),
 ('a jump one byte off', E, 'aim as i32 - end as i32', 'aim as i32 - end as i32 + 1'),
 ('br_if is the wrong way round', E, 'if to > count || !test(code, c, limit) || !jump(code, Some(Cond::E), pc + 1, offsets)', 'if to > count || !test(code, c, limit) || !jump(code, Some(Cond::Ne), pc + 1, offsets)'),
 ('if is the wrong way round', E, 'jump(code, Some(Cond::E), to, offsets)', 'jump(code, Some(Cond::Ne), to, offsets)'),
 ('the condition is one slot off', E, '&[load(RCX, c + 1), low_test()]', '&[load(RCX, c), low_test()]'),
 ('the gas is a local', E, 'Op::Keep => Op::Keep,\n        Op::Const { to, value } => Op::Const { to: to.checked_add(1)?, value }', 'Op::Keep => Op::Keep,\n        Op::Const { to, value } => Op::Const { to, value }'),
 ('the result for the gas', E, 'if left { 0 } else { from + 1 }', 'if left { from + 1 } else { 0 }'),
 ('a line is not where jumps go', E, 'if offsets[pc] != code.len()\n            || ', 'if '),
 ('out of gas prints as a trap', E, 'code.extend_from_slice(&exit(SPENT));', 'code.extend_from_slice(&exit(TRAPPED));'),
 ('gas is added', P, 'op: AluOp::Sub, dst: place(0)', 'op: AluOp::Add, dst: place(0)'),
 ('the default is the first branch', F, 'let last = i.x.checked_add(a)?;', 'let last = i.x;'),
 ('every branch is the first', F, 'first.checked_add(k)?', 'first'),
 ('the index is the result', F, 'from: (d - 1).saturating_sub(1), ways', 'from: d - 1, ways'),
 ('br_table leaves with no result', F, 'if depth == 0 { None } else { Some(Exit::Home) }', 'Some(Exit::Home)'),
 ('br_table compares the wrong way round', E, 'jump(code, Some(Cond::Ne), 0, &[past])', 'jump(code, Some(Cond::E), 0, &[past])'),
 ('br_table is off by one', E, 'branch(code, k as u32, ways[k]', 'branch(code, k as u32 + 1, ways[k]'),
 ('the length of a skip is not checked', E, '    code.len() == past\n', '    true\n'),
 ('the index is one slot off', E, '&[load(RCX, c + 1)])\n', '&[load(RCX, c)])\n'),
 ('every comparison is with 0', P, 'imm: Imm::I32 { bits: k }', 'imm: Imm::I32 { bits: 0 }'),
 ('clz looks at 3 bits of 4', P, 'push_half(out, side, 4, 15)', 'push_half(out, side, 4, 7)'),
 ('clz moves by 3 of 4', P, 'push_half(out, side, 4, 15)', 'push_half(out, side, 3, 15)'),
 ('clz goes to the wrong side', P, 'cond: Cond::Ne, s: Size::S64, dst: RAX, src: rdx', 'cond: Cond::E, s: Size::S64, dst: RAX, src: rdx'),
 ('clz does not double', P, 'scale: Scale::X2', 'scale: Scale::X1'),
 ('clz of i64 skips the first half', P, 'Size::S64 => push_half(out, side, 32, 0xffff_ffff)', 'Size::S64 => {}'),
 ('clz is ctz', P, '103 => Change::Zeros { side: Side::High', '103 => Change::Zeros { side: Side::Low'),
 ('popcnt misses a bit', P, 'while k < count {\n        push_bit(out);', 'while k + 1 < count {\n        push_bit(out);'),
 ('div_s tests the overflow with and', P, 'op: AluOp::Or, w, dst: RCX', 'op: AluOp::And, w, dst: RCX'),
 ('the least number is one off', P, 'Size::S32 => 1 << 31', 'Size::S32 => (1 << 31) + 1'),
 ('div_s divides unsigned', P, '    out.push(act(Does::Cdq { s }));\n    out.push(act(Does::Wide { op: WideOp::Idiv, s, src: rcx }));\n}\n\n/// It divides by 1', '    out.push(act(Does::Cdq { s }));\n    out.push(act(Does::Wide { op: WideOp::Div, s, src: rcx }));\n}\n\n/// It divides by 1'),
 ('rem_s divides by -1', P, 'cond: Cond::E, s: Size::S64, dst: RCX', 'cond: Cond::Ne, s: Size::S64, dst: RCX')]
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
