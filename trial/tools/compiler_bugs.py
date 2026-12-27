"""compiler_bugs.py TOOLCHAIN WORK [PATTERN]: puts one bug at a time into the compiler, and shows what its proof says.
WORK is where compiler/try proved it. Every bug has to be refused, and the control proved.
PATTERN is a regular expression for the names."""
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
 ('rem gives the quotient', P, '            push_divide(out, s);\n            out.push(act(Does::Mov { s: Size::S64, dst: RAX, src: Rm::Reg { reg: RDX } }));', '            push_divide(out, s);\n            out.push(act(Does::Mov { s: Size::S64, dst: RAX, src: Rm::Reg { reg: RAX } }));'),
 ('division without a zero check', P, '    out.push(Piece::NonZero { s });\n    out.push(act(Does::Const { dst: RDX, value: 0 }));', '    out.push(act(Does::Const { dst: RDX, value: 1 }));\n    out.push(act(Does::Const { dst: RDX, value: 0 }));'),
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
 ('a slot is the first word of the memory', P, 'slot as i32 - 10', 'slot as i32 - 11'),
 ('a slot in a scratch register', P, 'Reg { n: 3 }', 'Reg { n: 2 }'),
 ('a slot at the limit', P, 'if to >= limit || a >= limit || b >= limit {', 'if to >= limit || a >= limit || b > limit {'),
 ('operands swapped', P, 'out.push(load(RAX, a));\n            out.push(load(RCX, b));', 'out.push(load(RAX, b));\n            out.push(load(RCX, a));'),
 ('local.tee drops', S, 'LOCAL_TEE if a < count && have >= 1 => Some((Op::Move { to: a, from: depth - 1 }, depth))', 'LOCAL_TEE if a < count && have >= 1 => Some((Op::Move { to: a, from: depth - 1 }, depth - 1))'),
 ('local.get of an operand', S, 'LOCAL_GET if a < count && depth', 'LOCAL_GET if depth'),
 ('drop can eat a local', S, 'DROP if have >= 1 =>', 'DROP if depth >= 1 =>'),
 ('drop drops two', S, 'DROP if have >= 1 => Some((Op::Keep, depth - 1))', 'DROP if have >= 2 => Some((Op::Keep, depth - 2))'),
 ('the zero check jumps wrongly', A, 'cond: Cond::Ne', 'cond: Cond::E'),
 ('the jump is one short', A, 'cond: Cond::Ne, to: Rel::Short { by: stop.len() as i8 }', 'cond: Cond::Ne, to: Rel::Short { by: stop.len() as i8 - 1 }'),
 ('the check has the other size', A, 'Size::S32 => Width::W32,\n        Size::S64 => Width::W64,', 'Size::S32 => Width::W64,\n        Size::S64 => Width::W32,'),
 ('a trap has another status', A, 'exit(TRAPPED);\n    let test', 'exit(TRAPPED + 1);\n    let test'),
 ('an instruction is there twice', A, '                if !add(&mut code, inst) {', '                if !add(&mut code, inst) || !add(&mut code, inst) {'),
 ('a result exits with 1', L, 'code.extend_from_slice(&exit(0));', 'code.extend_from_slice(&exit(1));'),
 ('too little stack is fine', B, 'if body.len() < limit {', 'if body.len() < limit - 1 {'),
 ('an argument one place off', B, 'Op::Const { to: k, value', 'Op::Const { to: k + 1, value'),
 ('the gas is not set', B, 'all.push(gas);', 'all.push(0);'),
 ('the depth of the arguments is not checked', B, '!is_deep(&depths, 0, frame.len())', '!is_deep(&depths, 0, frame.len() / 2)'),
 ('an unchecked depth', F, 'pc < depths.len() && depths[pc] != DEAD && depths[pc] - 1 == depth', 'pc < depths.len() && depths[pc] != DEAD'),
 ('a loop is left by a branch to it', F, 'let to = j.x + 1;', 'let to = j.x + if j.op == LOOP { 0 } else { 1 };'),
 ('a branch to a loop takes the results', F, 'if j.op == LOOP { takes } else { j.b as usize }', 'if j.op == LOOP { j.b as usize } else { j.b as usize }'),
 ('a branch carries the number below', F, 'Carry::One { to: height, from: depth - 1 }', 'Carry::One { to: height, from: height }'),
 ('a branch puts its number a slot too high', F, 'if arity == 0 { Carry::Nothing } else { Carry::One { to: height, from: depth - 1 } }', 'if arity == 0 { Carry::Nothing } else { Carry::One { to: height + 1, from: depth - 1 } }'),
 ('every branch leaves just one block', F, 'open[open.len() - 1 - levels]', 'open[open.len() - 1 - levels.min(0)]'),
 ('a false if goes to the end', F, 'let to = i.v as usize;', 'let to = i.x;'),
 ('br_if tests the wrong slot', F, 'Some(Step::When { c: d - 1, to, carry })', 'Some(Step::When { c: 0, to, carry })'),
 ('else falls through', F, 'Step::Goto { to: i.x + 1, carry: Carry::Nothing }', 'Step::Goto { to: pc + 1, carry: Carry::Nothing }'),
 ('reachable code taken for dead', F, 'if depths[pc] == DEAD {\n        return Some(Step::Dead);', 'if depths[pc] <= 1 {\n        return Some(Step::Dead);'),
 ('an instruction is half price', F, 'Line { cost: i.cost, step }', 'Line { cost: i.cost / 2, step }'),
 ('a jump for the gas may be missing', E, '    jump(code, Some(Cond::B), count + 1, offsets)', '    jump(code, Some(Cond::B), count + 1, offsets) || true'),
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
 ('a line is not where jumps go', E, 'if offsets[pc] != code.len()', 'if offsets[pc] / 2 != code.len() / 2'),
 ('out of gas prints as a trap', E, 'code.extend_from_slice(&exit(SPENT));', 'code.extend_from_slice(&exit(TRAPPED));'),
 ('gas is added', P, 'op: AluOp::Sub, dst: place(0)', 'op: AluOp::Add, dst: place(0)'),
 ('the default is the first branch', F, 'let last = i.x.checked_add(a)?;', 'let last = i.x;'),
 ('every other branch is the one before', F, 'first.checked_add(k)?', 'first.checked_add(k / 2)?'),
 ('the index is the result', F, 'from: (d - 1).saturating_sub(1), ways', 'from: d - 1, ways'),
 ('br_table leaves with no result', F, 'if depth == 0 { None } else { Some(Exit::Home) }', 'Some(Exit::Home)'),
 ('br_table compares the wrong way round', E, 'jump(code, Some(Cond::Ne), 0, &[past])', 'jump(code, Some(Cond::E), 0, &[past])'),
 ('br_table is off by one', E, 'branch(code, k as u32, ways[k]', 'branch(code, k as u32 + 1, ways[k]'),
 ('the length of a skip is not checked', E, '    code.len() == past\n', '    code.len() >= past\n'),
 ('the index is one slot off', E, '&[load(RCX, c + 1)])\n', '&[load(RCX, c)])\n'),
 ('every comparison is with 0', P, 'imm: Imm::I32 { bits: k }', 'imm: Imm::I32 { bits: 0 }'),
 ('clz looks at 3 bits of 4', P, 'push_half(out, side, 4, 15)', 'push_half(out, side, 4, 7)'),
 ('clz moves by 3 of 4', P, 'push_half(out, side, 4, 15)', 'push_half(out, side, 3, 15)'),
 ('clz goes to the wrong side', P, 'cond: Cond::Ne, s: Size::S64, dst: RAX, src: rdx', 'cond: Cond::E, s: Size::S64, dst: RAX, src: rdx'),
 ('clz does not double', P, 'scale: Scale::X2', 'scale: Scale::X1'),
 ('clz of i64 begins with 16 bits', P, 'push_half(out, side, 32, 0xffff_ffff)', 'push_half(out, side, 16, 0xffff_ffff)'),
 ('clz is ctz', P, '103 => Change::Zeros { side: Side::High', '103 => Change::Zeros { side: Side::Low'),
 ('popcnt misses a bit', P, 'while k < count {\n        push_bit(out);', 'while k + 1 < count {\n        push_bit(out);'),
 ('div_s tests the overflow with and', P, 'op: AluOp::Or, w, dst: RCX', 'op: AluOp::And, w, dst: RCX'),
 ('the least number is one off', P, 'Size::S32 => 1 << 31', 'Size::S32 => (1 << 31) + 1'),
 ('div_s divides unsigned', P, '    out.push(act(Does::Cdq { s }));\n    out.push(act(Does::Wide { op: WideOp::Idiv, s, src: rcx }));\n}\n\n/// It divides by 1', '    out.push(act(Does::Cdq { s }));\n    out.push(act(Does::Wide { op: WideOp::Div, s, src: rcx }));\n}\n\n/// It divides by 1'),
 ('rem_s divides by -1', P, 'cond: Cond::E, s: Size::S64, dst: RCX', 'cond: Cond::Ne, s: Size::S64, dst: RCX'),
 ('the check forgets the size', P, 'disp: (offset + n) as i32 }', 'disp: offset as i32 }'),
 ('the last byte is refused', P, 'cond: Cond::Be }', 'cond: Cond::B }'),
 ('the check is backwards', P, 'cond: Cond::Be }', 'cond: Cond::Ae }'),
 ('the address keeps its high half', P, 'act(Does::Mov { s: Size::S32, dst: RAX, src: Rm::Reg { reg: RCX } })', 'act(Does::Mov { s: Size::S64, dst: RAX, src: Rm::Reg { reg: RCX } })'),
 ('load8_s extends with zeros', P, '44 => Fetch::Signs { from: Narrow::N8, s: Size::S32 }', '44 => Fetch::Zeros { from: Narrow::N8 }'),
 ('store16 writes four bytes', P, '59 | 61 => Width::W16', '59 | 61 => Width::W32'),
 ('the access ignores its offset', P, 'index: RAX, scale: Scale::X1, disp: offset as i32', 'index: RAX, scale: Scale::X1, disp: 0'),
 ('memory grows a page too far', P, '((most + 1) * 65536) as i32', '((most + 2) * 65536) as i32'),
 ('a failed grow still grows', P, 'act(Does::Cmov { cond: Cond::Ae, s: Size::S64, dst: RAX, src: rcx })', 'act(Does::Cmov { cond: Cond::B, s: Size::S64, dst: RAX, src: rcx })'),
 ('global 0 is the size', P, 'ROOM + 8 * (global as u64 + 1)', 'ROOM + 8 * (global as u64)'),
 ('any size can be set', P, 'value <= ROOM && value % 65536 == 0', 'value % 65536 == 0'),
 ('a trap of an access has another status', A, 'exit(TRAPPED);\n    if !add(code, inst)', 'exit(TRAPPED + 1);\n    if !add(code, inst)'),
 ('a guard jumps too little', A, 'Inst::Jcc { cond, to: Rel::Short { by: stop.len() as i8 } }', 'Inst::Jcc { cond, to: Rel::Short { by: stop.len() as i8 - 1 } }'),
 ('a load halves its offset', S, 'from: depth - 1, offset: capped(i.a) }, depth)', 'from: depth - 1, offset: capped(i.a / 2) }, depth)'),
 ('a store takes its operands swapped', S, 'at: depth - 2, from: depth - 1, offset', 'at: depth - 1, from: depth - 2, offset'),
 ('a huge offset wraps to a small one', S, '{ (ROOM + 1) as u32 }', '{ 0 }'),
 ('global.set of a global that is not there', S, 'GLOBAL_SET if a < shape.globals && have', 'GLOBAL_SET if have'),
 ('memory.grow has no most', S, 'most: shape.most }, depth))', 'most: 512 }, depth))'),
 ('memory.size leaves nothing', S, 'Some((Op::Size { to: depth }, depth + 1))', 'Some((Op::Size { to: depth }, depth))'),
 ('the globals are filled one too far', B, 'ROOM as usize + 8 * (k + 1)', 'ROOM as usize + 8 * (k + 2)'),
 ('the memory loses its last word', B, 'while k < memory.len() / 8 {', 'while k + 1 < memory.len() / 8 {'),
 ('a word begins a byte late', B, 'generate(pieces, Op::Word { at: 8 * k, value }', 'generate(pieces, Op::Word { at: 8 * k + 1, value }'),
 ('the bytes are read the wrong way round', B, 'wrapping_mul(256).wrapping_add(bytes[i] as u64)', 'wrapping_mul(256).wrapping_add(bytes[bytes.len() - 1 - i] as u64)'),
 ('the size is half', B, 'value: memory.len() as u64 }', 'value: memory.len() as u64 / 2 }'),
 ('a memory a page over its most is taken', B, ' || memory.len() > most_pages as usize * PAGE {', ' || memory.len() > most_pages as usize * PAGE + PAGE {'),
 ('a part of a page is taken', B, 'memory.len() % PAGE != 0 || ', 'memory.len() % 8 != 0 || '),
 ('more pages than there is room for', B, 'most_pages > MOST_PAGES || ', 'most_pages / 2 > MOST_PAGES || ')]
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
    # A proof that only names what isn't there any more says nothing of the bug: it has to be put another way.
    errors = [x for x in said if x.startswith('error')]
    weak = bool(errors) and all(re.search('has no field|not in scope|that can be named', x) for x in errors) and not any('goal' in x[:9] for x in said)
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or said) and not weak; bad += not fine
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(s.strip() for s in said[:3])[:260], flush=True)
print('wrong:', bad); sys.exit(bool(bad))
