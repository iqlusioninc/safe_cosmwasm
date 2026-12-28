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
 ('ecdsa.rt', 'secp256r1: 2 is no parameter', 'most: 3,', 'most: 1,'),
 ('sha512.rt', 'sha512: the end mark is 0', '} else if i == size {\n        128', '} else if i == size {\n        0'),
 ('sha512.rt', 'sha512: a constant is changed', '0x428a2f98d728ae22', '0x428a2f98d728ae23'),
 ('sha512.rt', 'sha512: the first hash is changed', '0x5be0cd19137e2179', '0x5be0cd19137e2178'),
 ('sha512.rt', 'sha512: a block too few', 'let count = (64 + message.len() + 17','let count = (64 + message.len() + 16'),
 ('sha512.rt', 'sha512: the hash before is not added to h', 'hash[7].wrapping_add(h)', 'hash[6].wrapping_add(h)'),
 ('edwards.rt', 'eddsa: words of a number in the other order', '[word_at(bytes, start), word_at(bytes, start + 8),', '[word_at(bytes, start + 8), word_at(bytes, start),'),
 ('edwards.rt', 'eddsa: bytes in the other order', 'bytes[start + i] as u64', 'bytes[start + 7 - i] as u64'),
 ('edwards.rt', 'eddsa: the hash is not turned', 'out * 256 + rest % 256', 'out * 256 + rest / 256 % 256'),
 ('edwards.rt', 'eddsa: the halves of the hash are swapped', 'times(&enter(&high, &c.order), &c.order.square', 'times(&enter(&low, &c.order), &c.order.square'),
 ('edwards.rt', 'eddsa: the high half counts for 1', '&c.order.square, &c.order)', '&c.order.one, &c.order)'),
 ('edwards.rt', 'eddsa: nothing has y = 0', 'x: [0; 4], y: c.field.one', 'x: [0; 4], y: [0; 4]'),
 ('edwards.rt', 'eddsa: add takes d for 2 d', '&times(&p.t, &c.twice, m)', '&times(&p.t, &c.d, m)'),
 ('edwards.rt', 'eddsa: add takes z and t', '&sum(&p.z, &p.z, m)', '&sum(&p.z, &p.t, m)'),
 ('edwards.rt', 'eddsa: add swaps f and g in z', 'z: times(&g, &h, m)', 'z: times(&f, &h, m)'),
 ('edwards.rt', 'eddsa: add has i = a + a', 'let i = sum(&b, &a, m)', 'let i = sum(&a, &a, m)'),
 ('edwards.rt', 'eddsa: opposite keeps t', 't: difference(&[0; 4], &p.t, &c.field)', 't: difference(&p.t, &[0; 4], &c.field)'),
 ('edwards.rt', 'eddsa: opposite changes y too', '&c.field), y: p.y', '&c.field), y: p.x'),
 ('edwards.rt', 'eddsa: multiples add the last one', 'add(&table[k - 1], p, c)', 'add(&table[k - 1], &table[k - 1], c)'),
 ('edwards.rt', 'eddsa: combine takes the digit of u twice', '&qs[digit(v, place)]', '&qs[digit(u, place)]'),
 ('edwards.rt', 'eddsa: combine swaps the points', 'let ps = multiples(p, c);\n    let qs = multiples(q, c);', 'let ps = multiples(q, c);\n    let qs = multiples(p, c);'),
 ('edwards.rt', 'eddsa: y keeps the highest bit', 'number[2], high % 0x8000000000000000]', 'number[2], high]'),
 ('edwards.rt', 'eddsa: the sign is the second bit', 'let odd = high / 0x8000000000000000;', 'let odd = high / 0x4000000000000000;'),
 ('edwards.rt', 'eddsa: v is d y^2 + y^2', 'let v = sum(&times(&c.d, &yy, m), &m.one, m)', 'let v = sum(&times(&c.d, &yy, m), &yy, m)'),
 ('edwards.rt', 'eddsa: the other root is not tried', 'times(&first, &c.imaginary, m)', 'times(&first, &m.one, m)'),
 ('edwards.rt', 'eddsa: the sign is ignored', '{ difference(&[0; 4], &x, m) }', '{ difference(&x, &[0; 4], m) }'),
 ('edwards.rt', 'eddsa: the sign is turned round', '% 2 == odd {', '% 2 != odd {'),
 ('edwards.rt', 'eddsa: the first root is checked again', 'if same(&times(&v, &times(&x, &x, m), m), &u)', 'if same(&times(&v, &times(&first, &first, m), m), &u)'),
 ('edwards.rt', 'eddsa: t is x', 't: times(&x, &y, m) })', 't: times(&x, &m.one, m) })'),
 ('edwards.rt', 'eddsa: zero is told by x alone', 'same(&p.y, &p.z)', 'same(&p.y, &p.y)'),
 ('edwards.rt', 'eddsa: zero is told by y alone', 'is_zero(&p.x) &&', 'is_zero(&[0; 4]) &&'),
 ('edwards.rt', 'eddsa: the key is looked at first', 'if signature.len() != 64 {\n        return SIGNATURE_FORMAT;\n    }\n    if key.len() != 32 {\n        return KEY_FORMAT;', 'if key.len() != 32 {\n        return KEY_FORMAT;\n    }\n    if signature.len() != 64 {\n        return SIGNATURE_FORMAT;'),
 ('edwards.rt', 'eddsa: s may be too large', 'if !below(&s, &c.order.number) {', 'if !below(&s, &c.field.number) {'),
 ('edwards.rt', 'eddsa: s is read from R', 'number(signature, 32)', 'number(signature, 0)'),
 ('edwards.rt', 'eddsa: the key is hashed before R', 'first[i] = signature[i];\n        first[32 + i] = key[i];', 'first[i] = key[i];\n        first[32 + i] = signature[i];'),
 ('edwards.rt', 'eddsa: s is hashed for R', 'first[i] = signature[i];', 'first[i] = signature[32 + i];'),
 ('edwards.rt', 'eddsa: R stands for the key', '&opposite(&a, c), &s', '&opposite(&r, c), &s'),
 ('edwards.rt', 'eddsa: the key stands for R', '&opposite(&r, c), c)', '&opposite(&a, c), c)'),
 ('edwards.rt', 'eddsa: s and k are swapped', '&s, &k, c)', '&k, &s, c)'),
 ('edwards.rt', 'eddsa: times 4, not 8', 'let w = add(&w, &w, c);\n    if', 'let w = add(&w, &nothing(c), c);\n    if'),
 ('edwards.rt', 'eddsa: always valid', 'if is_nothing(&w, c)', 'if is_nothing(&nothing(c), c)'),
 ('edwards.rt', 'batch: one message stands for many keys only', '| (messages == 1) & (keys == signatures)', '| (messages == 1) & (keys == messages)'),
 ('edwards.rt', 'batch: one signature may stand for all', '(messages == signatures) & (keys == signatures) |', '(signatures == 1) & (keys == messages) |'),
 ('edwards.rt', 'batch: one message has one key', 'keys[if keys.len() == 1 { 0 } else { i }]', 'keys[if messages.len() == 1 { 0 } else { i }]'),
 ('edwards.rt', 'batch: always the first signature', 'signatures[i], key)', 'signatures[0], key)'),
 ('edwards.rt', 'batch: ends at the first that is not valid', 'if code > 1 {', 'if code > 0 {'),
 ('edwards.rt', 'batch: the last signature is not looked at', 'while i < count {', 'while i + 1 < count {'),
 ('edwards.rt', 'batch: one that is not valid is forgotten', 'so_far = INVALID;', 'so_far = VALID;'),
 ('edwards.rt', 'eddsa: the base point is changed', 'x: [0xe2ca', 'x: [0xe3ca'),
 ('edwards.rt', 'eddsa: d is changed', 'd: [0x80ed', 'd: [0x81ed')]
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
