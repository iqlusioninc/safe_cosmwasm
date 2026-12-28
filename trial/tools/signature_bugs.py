"""den1-heavy signature_bugs.py TOOLCHAIN WORK [PATTERN] [WORKERS]: puts one bug at a time into the check of signatures, and shows what its proof says.
Every bug has to be refused, and the control proved. WORK is a new folder for its files."""
import concurrent.futures as cf, os, queue, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern, workers = (sys.argv[3:] + [''] * 2)[:2]; workers = int(workers or 2)
here = os.path.dirname(os.path.abspath(__file__)); crate = f'{here}/../signatures'
BUGS = [('', 'control', '', ''),
 ('field.rt', 'the last subtraction is made where it is too much', '{ less } else { number }', '{ number } else { less }'),
 ('field.rt', 'the bit above the sum is lost', 'above.carrying_add(0, over)', 'above.carrying_add(0, false)'),
 ('field.rt', 'the factor is another', 'sum[0].wrapping_mul(m.negated)', 'sum[0].wrapping_mul(m.number[0])'),
 ('field.rt', 'a difference below 0 gets another number back', 'add(&mut left, &m.number);', 'add(&mut left, b);'),
 ('field.rt', 'a number is entered once too little', 'montgomery(&m.square, number, m)', 'montgomery(&m.one, number, m)'),
 ('field.rt', 'three squarings for a digit', '        result = times(&result, &result, m);\n        result = times(&result, &table', '        result = times(&result, &table'),
 ('field.rt', 'a digit has three bits', 'as u32 & 15', 'as u32 & 7'),
 ('words.rt', 'words are added without the carry', 'number[i].carrying_add(other[i], over)', 'number[i].carrying_add(other[i], false)'),
 ('point.rt', 'doubling takes a z^3 for a z^4', 'times(a, &times(&zz, &zz, m), m)', 'times(a, &times(&zz, &p.z, m), m)'),
 ('point.rt', 'a point less itself is twice it', 'if is_zero(&r) { double', 'if is_zero(&h) { double'),
 ('point.rt', 'a point plus itself is twice it on another curve', '{ double(p, a, m) }', '{ double(p, &m.one, m) }'),
 ('point.rt', 'nothing plus a point is nothing', 'if is_zero(&p.z) {\n        return *q;', 'if is_zero(&p.z) {\n        return *p;'),
 ('point.rt', 'v s for r (v - x)', 'times(&s, &hhh, m)', 'times(&u, &hhh, m)'),
 ('point.rt', "both digits are u's", '&qs[digit(v, place)]', '&qs[digit(u, place)]'),
 ('point.rt', "the table of the key is the generator's", 'let qs = multiples(q, a, m);', 'let qs = multiples(p, a, m);'),
 ('ecdsa.rt', 'r may be 0', '        return KEY_FORMAT;\n    }\n    let r = number(signature, 0);\n    let s = number(signature, 32);\n    if !in_range(&r, &c.order.number) || ', '        return KEY_FORMAT;\n    }\n    let r = number(signature, 0);\n    let s = number(signature, 32);\n    if '),
 ('ecdsa.rt', 's may be 0', '!in_range(&s, &c.order.number) {\n        return OTHER;', '!in_range(&r, &c.order.number) {\n        return OTHER;'),
 ('ecdsa.rt', 'r and s may be the order and more', '!is_zero(a) && below(a, order)', '!is_zero(a) && below(order, a)'),
 ('ecdsa.rt', 'a point off the curve will do', '    if same(&times(&y, &y, &c.field), &right) { Some(Point { x, y, z: c.field.one }) } else { None }\n}\n\n/// Whether', '    if same(&right, &times(&right, &c.field.one, &c.field)) { Some(Point { x, y, z: c.field.one }) } else { None }\n}\n\n/// Whether'),
 ('ecdsa.rt', 'x may be past the field', 'if !below(&plain, &c.field.number) {', 'if false {'),
 ('ecdsa.rt', 'the other root', '% 2 == (key[0] % 2) as u64', '% 2 != (key[0] % 2) as u64'),
 ('ecdsa.rt', 'a point at infinity is accepted', 'if is_zero(&p.z) {\n        return false;', 'if is_zero(&p.z) {\n        return true;'),
 ('ecdsa.rt', 'r plus the order is not tried', '    let mut more = *r;', '    if true {\n        return false;\n    }\n    let mut more = *r;'),
 ('ecdsa.rt', "r plus the field's order is tried", 'add(&mut more, &c.order.number)', 'add(&mut more, &c.field.number)'),
 ('ecdsa.rt', 'r plus the order may pass the field', 'below(&more, &c.field.number) &&', 'below(r, &c.field.number) &&'),
 ('ecdsa.rt', 'the hash and r change places', 'if x_is(c, &combine(&c.g, &q, &u, &v,', 'if x_is(c, &combine(&c.g, &q, &v, &u,'),
 ('ecdsa.rt', 'the form of a long key is in its second byte', 'key.len() == 65 && key[0] == 4', 'key.len() == 65 && key[1] == 4'),
 ('ecdsa.rt', 'a wrong key gets another code', 'pub const OTHER: u32 = 10;', 'pub const OTHER: u32 = 8;'),
 ('ecdsa.rt', 'the hash is checked after the signature', 'if hash.len() != 32 {\n        return HASH_FORMAT;\n    }\n    if signature.len() != 64 {\n        return SIGNATURE_FORMAT;\n    }', 'if signature.len() != 64 {\n        return SIGNATURE_FORMAT;\n    }\n    if hash.len() != 32 {\n        return HASH_FORMAT;\n    }'),
 ('ecdsa.rt', 'one digit of the generator is wrong', '0xd7362e5a487e2097', '0xd7362e5a487e2098'),
 ('ecdsa.rt', 'one digit of the order is wrong', 'order: Modulus { number: [0xbfd25e8cd0364141', 'order: Modulus { number: [0xbfd25e8cd0364143'),
 ('ecdsa.rt', 'recovery: a wrong parameter gets another code', 'return Err(PARAMETER)', 'return Err(OTHER)'),
 ('ecdsa.rt', 'recovery: the other root', 'parameter % 2 == 1) else', 'parameter % 2 == 0) else'),
 ('ecdsa.rt', 'recovery: an x without a point will do', '    if same(&times(&y, &y, &c.field), &right) { Some(Point { x, y, z: c.field.one }) } else { None }\n}\n\n/// Writes', '    if same(&right, &times(&right, &c.field.one, &c.field)) { Some(Point { x, y, z: c.field.one }) } else { None }\n}\n\n/// Writes'),
 ('ecdsa.rt', 'recovery: the hash has the wrong sign', 'difference(&[0; 4], &enter(&number(hash, 0), &c.order), &c.order)', 'difference(&enter(&number(hash, 0), &c.order), &[0; 4], &c.order)'),
 ('ecdsa.rt', 'recovery: s is inverted', 'raise(&enter(&r, &c.order), &c.to_invert', 'raise(&enter(&s, &c.order), &c.to_invert'),
 ('ecdsa.rt', 'recovery: r is taken for s', 'let v = leave(&times(&enter(&s, &c.order), &w', 'let v = leave(&times(&enter(&r, &c.order), &w'),
 ('ecdsa.rt', 'recovery: u and v change places', 'combine(&c.g, &from, &u, &v,', 'combine(&c.g, &from, &v, &u,'),
 ('ecdsa.rt', 'recovery: zero is a key', 'if is_zero(&q.z) {\n        return Err(OTHER);', 'if is_zero(&q.x) {\n        return Err(OTHER);'),
 ('ecdsa.rt', 'recovery: y is divided by z^4', '&times(&ii, &i, &c.field), &c.field)', '&times(&ii, &ii, &c.field), &c.field)'),
 ('ecdsa.rt', 'recovery: x is not divided', 'leave(&times(&q.x, &ii, &c.field), &c.field)', 'leave(&q.x, &c.field)'),
 ('ecdsa.rt', 'recovery: x and y change places', 'put(&mut key, 1, &x);', 'put(&mut key, 1, &y);'),
 ('ecdsa.rt', 'recovery: the key starts with 3', 'key[0] = 4;', 'key[0] = 3;'),
 ('ecdsa.rt', 'recovery: y is a byte too early', 'put(&mut key, 33, &y);', 'put(&mut key, 32, &y);'),
 ('ecdsa.rt', 'recovery: the lowest byte is first', 'let place = 2 * (31 - i);', 'let place = 2 * i;'),
 ('ecdsa.rt', "recovery: a byte's digits change places", 'digit(number, place + 1) * 16 + digit(number, place)', 'digit(number, place) * 16 + digit(number, place + 1)'),
 ('ecdsa.rt', "recovery: one digit of the field's order less 2 is wrong", 'to_divide: [0xfffffffefffffc2d', 'to_divide: [0xfffffffefffffc2f'),
 ('ecdsa.rt', 'recovery: x is made of s', 'let mut x = r;', 'let mut x = s;'),
 ('ecdsa.rt', 'recovery: the field is added', 'add(&mut x, &c.order.number)', 'add(&mut x, &c.field.number)'),
 ('ecdsa.rt', 'recovery: an x past the field will do', 'if !below(&x, &c.field.number) {', 'if !below(&r, &c.field.number) {'),
 ('ecdsa.rt', 'recovery: r plus the order may pass 2^256', ') {\n        return Err(OTHER);\n    }\n    if !below(&x', ') && parameter > 9 {\n        return Err(OTHER);\n    }\n    if !below(&x'),
 ('ecdsa.rt', 'secp256r1: another a', 'a: [0xfffffffffffffffc', 'a: [0xfffffffffffffffb'),
 ('ecdsa.rt', 'secp256r1: the parameter 4 will do', 'most: 3,', 'most: 4,'),
 ('ecdsa.rt', 'secp256r1: 2 is no parameter', 'most: 3,', 'most: 1,')]
source = {f: open(f'{crate}/src/{f}').read() for f in {b[0] for b in BUGS if b[0]}}
lost = [name for f, name, old, new in BUGS if f and source[f].count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
def tried(job):
    i, (file, name, old, new) = job; at = f'{work}/{i}'; os.makedirs(f'{at}/scripts')
    for part in ('src', 'specs', 'proofs'): shutil.copytree(f'{crate}/{part}', f'{at}/sig/{part}')
    if file: open(f'{at}/sig/src/{file}', 'w').write(source[file].replace(old, new))
    for s in os.listdir(f'{here}/../runtime/scripts'): shutil.copy(f'{here}/../runtime/scripts/{s}', f'{at}/scripts')
    script = open(f'{at}/scripts/prove-program.sh').read()
    open(f'{at}/scripts/theorem.sh', 'w').write(script[:script.index('echo "[$(date -u +%T)] $name: verdict"')]); began = time.time()
    p = subprocess.run([f'{here}/jail', toolchain, at, 'bash', 'scripts/theorem.sh', 'sig', 'sig', 'out'], capture_output=True, text=True,
        env={**os.environ, 'THREADS': str(8 // workers)})
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    # A refusal that is only about names or a warning says nothing of the bug.
    weak = bool(errors) and all(re.search('has no field|has no `|projects from a|not in scope(?! here)|that can be named|unused|unreachable', x) for x in errors)
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or bool(errors)) and not weak
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s',
        ' | '.join(e.split('\n')[0] + ' ' + ' '.join(re.findall(r'--> /w/(\S+)', e)[:1]) for e in errors[:3])[:330], flush=True)
    return not fine
todo = [(i, b) for i, b in enumerate(BUGS) if b[1] == 'control' or re.search(pattern, b[1])]
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
