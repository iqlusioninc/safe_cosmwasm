"""standard.py SPEC-TEST-CORE OUT: the integer results that WebAssembly's test suite expects, as theorems about
specs/Numerics.antt. The interpreter has no part in it."""
import re, sys
core, out = sys.argv[1:]
two = {'add':'iadd_','sub':'isub_','mul':'imul_','div_s':'idiv_s','div_u':'idiv_u','rem_s':'irem_s','rem_u':'irem_u',
  'and':'iand_','or':'ior_','xor':'ixor_','shl':'ishl_','shr_s':'ishr_s','shr_u':'ishr_u','rotl':'irotl_','rotr':'irotr_',
  'eq':'ieq_','ne':'ine_','lt_s':'ilt_s','lt_u':'ilt_u','gt_s':'igt_s','gt_u':'igt_u','le_s':'ile_s','le_u':'ile_u','ge_s':'ige_s','ge_u':'ige_u'}
one = {'clz':'iclz_','ctz':'ictz_','popcnt':'ipopcnt_','eqz':'ieqz_'}
partial = {'div_s','div_u','rem_s','rem_u'}
num = lambda s, n: int(s.replace('_', ''), 0) % 2 ** n
line = re.compile(r'\(assert_(return|trap)\s+\(invoke "(\w+)"((?:\s+\(i(?:32|64)\.const [^)]*\))+)\)\s*(?:\(i(?:32|64)\.const ([^)]*)\)|"([^"]*)")\)')
const = re.compile(r'\(i(32|64)\.const ([^)]*)\)')
seen, skipped, facts = {}, [], []
def fact(op, left, right):
    facts.append((op, left, right)); seen[op] = seen.get(op, 0) + 1
for n in (32, 64):
    text = re.sub(r';;.*', '', open(f'{core}/i{n}.wast').read())
    total = len(re.findall(r'\(assert_(?:return|trap)\b', text)); found = list(line.finditer(text))
    if len(found) != total: sys.exit(f'i{n}.wast: read {len(found)} of {total}')
    for m in found:
        kind, op, args, result, why = m.groups(); a = [str(num(v, int(w))) for w, v in const.findall(args)]
        if op in two or op in one:
            want = 'None' if kind == 'trap' else str(num(result, 32 if op in ('eqz','eq','ne') or op[:2] in ('lt','gt','le','ge') else n))
            if op in partial and kind == 'return': want = f'Some {want}'
            if kind == 'trap' and op not in partial: sys.exit(f'{op} traps?')
            fact(op, f'{(two | one)[op]} {n} {" ".join(a)}', want)
        elif re.fullmatch(r'extend(8|16|32)_s', op):
            k = op[6:-2]; fact(op, f'extend_s {k} {n} (wrap__ {n} {k} {a[0]})', str(num(result, n)))
        else: skipped.append(op)
text = re.sub(r';;.*', '', open(f'{core}/conversions.wast').read())
for m in re.finditer(r'\(assert_return \(invoke "(i32\.wrap_i64|i64\.extend_i32_[su])" \(i\d\d\.const ([^)]*)\)\) \(i\d\d\.const ([^)]*)\)\)', text):
    op, a, r = m.groups()
    f, x, y = {'i32.wrap_i64':('wrap__ 64 32',64,32),'i64.extend_i32_s':('extend_s 32 64',32,64),'i64.extend_i32_u':('extend_u 32 64',32,64)}[op]
    fact(op, f'{f} {num(a, x)}', str(num(r, y)))
names = sorted({l.split()[0] for _, l, _ in facts} | {'wrap__'})
with open(out, 'w') as f:
    f.write('-- Copyright 2026 iqlusion\n-- SPDX-License-Identifier: Apache-2.0\n\n-- Written by tools/standard.py from i32.wast, i64.wast and conversions.wast of WebAssembly\'s test suite.\n\n'
      f'from RattleGenerated.Prelude use None, Some, refl, ◌≡◌\nfrom Rattle.wasm.specs.Numerics use {", ".join(names)}\n\n')
    for i, (_, l, r) in enumerate(facts): f.write(f'case-{i} : {l} ≡ {r}\ncase-{i} = refl\n\n')
print(len(facts), 'facts;', 'skipped', sorted(set(skipped)), '\n', seen)
