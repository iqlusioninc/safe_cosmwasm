"""den1-heavy float_bugs.py TOOLCHAIN WORK [PATTERN] [WORKERS]: puts one bug at a time into what the interpreter does with floats and with the stack
of calls, and shows what its proof says. Every bug has to be refused, and the control proved. WORK is a folder for its files."""
import concurrent.futures as cf, os, queue, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern, workers = (sys.argv[3:] + [''] * 2)[:2]; workers = int(workers or 2)
here = os.path.dirname(os.path.abspath(__file__)); runtime = f'{here}/../runtime'
BUGS = [('control', '', ''),
 ('a call takes nothing of the stack', 'm.used = used + 1;', 'm.used = m.used;', 'exec.rt'),
 ('a call forgets its return address', 'm.used = used + 1;', 'm.used = used;', 'exec.rt'),
 ('a return gives nothing back', 'm.used = f.used;', '', 'exec.rt'),
 ('a return gives back what the caller has as well', 'm.used = f.used;', 'm.used = 0;', 'exec.rt'),
 ('the frame forgets what was in use', 'labels: m.label_base, used: m.used }', 'labels: m.label_base, used: 0 }', 'exec.rt'),
 ('nothing is too deep', 'let used = m.used.saturating_add(between).saturating_add(func.words);\n    if used > STACK_WORDS {', 'let used = m.used.saturating_add(between).saturating_add(func.words);\n    if false {', 'exec.rt'),
 ('two words too many fit', 'saturating_add(func.words);\n    if used > STACK_WORDS {', 'saturating_add(func.words);\n    if used > STACK_WORDS + 2 {', 'exec.rt'),
 ('an indirect call costs no more than another', 'm.used.saturating_add(between).saturating_add(func.words)', 'm.used.saturating_add(func.words)', 'exec.rt'),
 ('f32.lt is le', 'op == 0x5d { x < y }', 'op == 0x5d { x <= y }'),
 ('f64.ne is eq', 'op == 0x62 { x != y }', 'op == 0x62 { x == y }'),
 ('f64.ge is gt', 'op == 0x65 { x <= y } else { x >= y }', 'op == 0x65 { x <= y } else { x > y }'),
 ('min of the two zeros is the first', 'else { a >= 0x8000_0000 }', 'else { true }'),
 ('f64.max of the two zeros is the negative one', 'else { a >= 0x8000_0000_0000_0000 }', 'else { a < 0x8000_0000_0000_0000 }'),
 ('f32.min is max', 'minmax32(a, b, op == 0x96)', 'minmax32(a, b, op != 0x96)'),
 ('min ignores a NaN on the right', 'if x.is_nan() || y.is_nan() {\n        return NAN64;', 'if x.is_nan() || x.is_nan() {\n        return NAN64;'),
 ('f32.ceil is of another number', 'op == 0x8d { x.ceil() }', 'op == 0x8d { f32_of(a ^ 1).ceil() }'),
 ('f64.nearest is of another number', 'f64::from_bits(a).round_ties_even()', 'f64::from_bits(a ^ 1).round_ties_even()'),
 ('f64.sqrt of another number', 'f64::from_bits(a).round_ties_even()) } else { x.sqrt() }', 'f64::from_bits(a).round_ties_even()) } else { f64_of(a / 2).sqrt() }'),
 ('promote gives every NaN alike', 'return bits / 0x8000_0000 * 0x8000_0000_0000_0000 + NAN64 + bits % 0x40_0000 * 0x2000_0000;', 'return NAN64;'),
 ('demote loses the sign of a NaN', 'return a / 0x8000_0000_0000_0000 * 0x8000_0000 + NAN32', 'return NAN32'),
 ('i32 is converted without its sign', 'op == 0xb7 { FloatCast::cast(low.cast_signed()) }', 'op == 0xb7 { FloatCast::cast(low) }'),
 ('u64 is converted with a sign', 'op == 0xb9 { FloatCast::cast(a.cast_signed()) } else { FloatCast::cast(a) }', 'op == 0xb9 { FloatCast::cast(a.cast_signed()) } else { FloatCast::cast(a.cast_signed()) }'),
 ('i32 begins at -2^31 + 1', 'else { -0x8000_0000 };', 'else { -0x7fff_ffff };'),
 ('i64 is one number longer', 'let high = low + all - 1;', 'let high = low + all;'),
 ('a number too large saturates to 0', 'return if sat { Ok(high as u64) }', 'return if sat { Ok(0) }'),
 ('a number too small saturates to 0', 'Ok((if signed { low + all } else { 0 }) as u64)', 'Ok(0)'),
 ('a NaN is cast to 0 without a trap', 'return if sat { Ok(0) } else { Err(BAD_CONVERSION) };', 'return if sat { Ok(0) } else { Ok(0) };'),
 ('a negative number keeps its size', 'whole < 0 { whole + all }', 'whole < 0 { -whole }'),
 ('casts from f64 read an f32', 'whole_part(k % 4 < 2, a)', 'whole_part(k % 4 < 3, a)'),
 ('signed and unsigned casts change places', 'fitted(whole, k % 2 == 0,', 'fitted(whole, k % 2 == 1,'),
 ('a cast that saturates traps', 'k >= 4, sat)', 'k >= 4, false)'),
 ('the operands change places', 'let b = pop(stack)?;\n        let a = pop(stack)?;\n        let r = two', 'let a = pop(stack)?;\n        let b = pop(stack)?;\n        let r = two'),
 ('the result is there twice', '        stack.push(r);\n        return Ok(());', '        stack.push(r);\n        stack.push(r);\n        return Ok(());')]
BUGS = [(*b, 'float.rt')[:4] for b in BUGS]
source = {f: open(f'{runtime}/wasm/src/{f}').read() for f in {b[3] for b in BUGS}}
lost = [name for name, old, new, f in BUGS if old and source[f].count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
free = queue.Queue(); [free.put(i) for i in range(workers)]
def tried(bug):
    name, old, new, file = bug; i = free.get(); at = f'{work}/float{i}'
    try:
        shutil.rmtree(at, ignore_errors=True); shutil.copytree(runtime, f'{at}/runtime')
        if old: open(f'{at}/runtime/wasm/src/{file}', 'w').write(source[file].replace(old, new))
        script = open(f'{at}/runtime/scripts/prove-program.sh').read(); cut = script.index('echo "[$(date -u +%T)] $name: verdict"')
        open(f'{at}/runtime/scripts/theorem.sh', 'w').write(script[:cut]); began = time.time()
        p = subprocess.run([f'{here}/jail', toolchain, at, 'bash', '/w/runtime/scripts/theorem.sh', '/w/runtime/wasm', 'wasm', '/w/out'],
            capture_output=True, text=True, env={**os.environ, 'THREADS': str(8 // workers)})
        said = re.findall(r'^error.*|^    goal [^,\n]*', p.stdout + p.stderr, re.M)
    finally: free.put(i)
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    weak = bool(errors) and all(re.search('has no field|projects from a|not in scope(?! here)|that can be named', x) for x in errors) and not any('goal' in x[:9] for x in said)
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or bool(said)) and not weak
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(s.strip() for s in said[:3])[:260], flush=True)
    return not fine
todo = [b for b in BUGS if b[0] == 'control' or re.search(pattern, b[0])]
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
