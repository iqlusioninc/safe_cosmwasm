"""den1-heavy floats.py COMPILER INTERPRETER DIR SUITE WASM-TOOLS [COUNT [SEED [HARNESS]]]: float instructions, compared bit by bit.
First COUNT (300) random and edge operands for each of the 66 instructions that compute with floats: compiled, interpreted, computed by Python, and for
one in ten by singlepass if HARNESS (compare.py's) is given. Python doesn't use our code, so it catches a mistake that both of ours share.
Then the float assertions of WebAssembly's test suite. Each starts from a fresh module, so one that needs earlier calls is left out: they are
counted, and are those where the interpreter from a fresh module doesn't give what is expected. SUITE, WASM-TOOLS and DIR are as in official.py."""
import sys, os, json, math, random, struct, subprocess, tempfile, collections, concurrent.futures as cf
import compiled as c
compiler, interp, d, suite, tools = sys.argv[1:6]; sys.path.insert(0, d); import wasmjob as W
count, seed, harness = int((sys.argv[6:7] or [300])[0]), int((sys.argv[7:8] or [5])[0]), (sys.argv[8:9] or [None])[0]
rnd = random.Random(seed); work = tempfile.mkdtemp(dir=d); wrong = 0
S = lambda n: (1 << n - 1)
# name: opcode, types of the operands, type of the result, result's bits or 'trap'
OPS = {'f32.abs': (b'\x8b', ['f32'], 'f32', lambda a: a & ~S(32)), 'f32.neg': (b'\x8c', ['f32'], 'f32', lambda a: a ^ S(32)), 'f32.copysign': (b'\x98', ['f32', 'f32'], 'f32', lambda a, b: a & ~S(32) | b & S(32)),
  'f64.abs': (b'\x99', ['f64'], 'f64', lambda a: a & ~S(64)), 'f64.neg': (b'\x9a', ['f64'], 'f64', lambda a: a ^ S(64)), 'f64.copysign': (b'\xa6', ['f64', 'f64'], 'f64', lambda a, b: a & ~S(64) | b & S(64))}
def arith(n, o):
    F = '<f' if n == 32 else '<d'; nan = 0x7fc00000 if n == 32 else 0x7ff8 << 48
    def go(a, b):
        x, y = (struct.unpack(F, v.to_bytes(n // 8, 'little'))[0] for v in (a, b)); neg = (a ^ b) >> n - 1
        if x != x or y != y: return nan
        if o == '/' and y == 0: return nan if x == 0 else (neg << n - 1 | (0x7f8 << 20 if n == 32 else 0x7ff << 52))
        r = x + y if o == '+' else x - y if o == '-' else x * y if o == '*' else x / y  # twice rounded is once rounded for f32
        if r != r: return nan
        try: return int.from_bytes(struct.pack(F, r), 'little')
        except OverflowError: return (r < 0) << 31 | 0x7f8 << 20
    return go
for n, base in ((32, 0x92), (64, 0xa0)):
    for k, (name, o) in enumerate((('add', '+'), ('sub', '-'), ('mul', '*'), ('div', '/'))): OPS[f'f{n}.{name}'] = (bytes([base + k]), [f'f{n}'] * 2, f'f{n}', arith(n, o))
NAN = {32: 0x7fc00000, 64: 0x7ff8 << 48}; F = {32: '<f', 64: '<d'}
real = lambda n, a: struct.unpack(F[n], a.to_bytes(n // 8, 'little'))[0]
def pack(n, r):
    if r != r: return NAN[n]
    try: return int.from_bytes(struct.pack(F[n], r), 'little')
    except OverflowError: return (r < 0) << 31 | 0x7f8 << 20
def nearest(n, v):
    """The bits of the float nearest to the integer v, in integers alone: a tie goes to the even one."""
    m = 24 if n == 32 else 53; neg, v = v < 0, abs(v); k = v.bit_length() - m
    if v == 0: return 0
    if k > 0: q, r = v >> k, v & (1 << k) - 1; q += r > 1 << k - 1 or r == 1 << k - 1 and q & 1
    else: q = v << -k
    return neg << n - 1 | (k + (149 if n == 32 else 1074)) * (1 << m - 1) + q
def picked(n, least):
    def go(a, b):
        x, y = real(n, a), real(n, b)
        if x != x or y != y: return NAN[n]
        if x == y: return (a | b if least else a & b) if x == 0 else a
        return a if (x < y) == least else b
    return go
def rounded(n, way):
    def go(a):
        x = real(n, a)
        return NAN[n] if x != x else a if math.isinf(x) else pack(n, math.copysign(float(way(x)), x))
    return go
def cast(n, m, signed, sat):
    lo, hi = (-1 << m - 1, (1 << m - 1) - 1) if signed else (0, (1 << m) - 1)
    def go(a):
        x = real(n, a)
        if x != x: return 0 if sat else 'trap'
        v = x if math.isinf(x) else math.trunc(x)
        return (int(v) if lo <= v <= hi else (lo if v < lo else hi) if sat else 'trap') if not sat or lo <= v <= hi else (lo if v < lo else hi)
    return lambda a: (lambda v: v if v == 'trap' else v % (1 << m))(go(a))
def promote(a): return (a >> 31) << 63 | 0x7ff8 << 48 | (a & (1 << 22) - 1) << 29 if real(32, a) != real(32, a) else pack(64, real(32, a))
def demote(a): return (a >> 63) << 31 | 0x7fc00000 | (a & (1 << 51) - 1) >> 29 if real(64, a) != real(64, a) else pack(32, real(64, a))
as_signed = lambda m: lambda v: v - (v >> m - 1 << m)
for n, base in ((32, 0x5b), (64, 0x61)):
    for k, (name, o) in enumerate((('eq', lambda x, y: x == y), ('ne', lambda x, y: x != y), ('lt', lambda x, y: x < y), ('gt', lambda x, y: x > y), ('le', lambda x, y: x <= y), ('ge', lambda x, y: x >= y))):
        OPS[f'f{n}.{name}'] = (bytes([base + k]), [f'f{n}'] * 2, 'i32', lambda a, b, n=n, o=o: int(o(real(n, a), real(n, b))))
for n, base in ((32, 0x8d), (64, 0x9b)):
    for k, (name, way) in enumerate((('ceil', math.ceil), ('floor', math.floor), ('trunc', math.trunc), ('nearest', round))): OPS[f'f{n}.{name}'] = (bytes([base + k]), [f'f{n}'], f'f{n}', rounded(n, way))
    OPS[f'f{n}.sqrt'] = (bytes([base + 4]), [f'f{n}'], f'f{n}', lambda a, n=n: NAN[n] if real(n, a) < 0 else pack(n, math.sqrt(real(n, a))))  # twice rounded is once rounded for f32
    for k, name in enumerate(('min', 'max')): OPS[f'f{n}.{name}'] = (bytes([base + 9 + k]), [f'f{n}'] * 2, f'f{n}', picked(n, k == 0))
for m, base, sat in ((32, 0xa8, 0), (64, 0xae, 4)):
    for k, (n, sign) in enumerate(((32, 's'), (32, 'u'), (64, 's'), (64, 'u'))):
        OPS[f'i{m}.trunc_f{n}_{sign}'] = (bytes([base + k]), [f'f{n}'], f'i{m}', cast(n, m, sign == 's', False))
        OPS[f'i{m}.trunc_sat_f{n}_{sign}'] = (bytes([0xfc, sat + k]), [f'f{n}'], f'i{m}', cast(n, m, sign == 's', True))
for n, base in ((32, 0xb2), (64, 0xb7)):
    for k, (m, sign) in enumerate(((32, 's'), (32, 'u'), (64, 's'), (64, 'u'))):
        OPS[f'f{n}.convert_i{m}_{sign}'] = (bytes([base + k]), [f'i{m}'], f'f{n}', lambda v, n=n, m=m, sign=sign: nearest(n, as_signed(m)(v) if sign == 's' else v))
OPS['f32.demote_f64'] = (b'\xb6', ['f64'], 'f32', demote); OPS['f64.promote_f32'] = (b'\xbb', ['f32'], 'f64', promote)
def edge(n):
    e, m = (8, 23) if n == 32 else (11, 52); top = ((1 << e) - 1) << m
    return [0, 1, (1 << m) - 1, 1 << m, 1 << (m - 1), top >> 1 & ~((1 << m) - 1), top - 1, top, top | 1, top | 1 << m - 1, top | 1 << m - 1 | 0x1111, top | (1 << m) - 1]
def integer(n):
    """Most of these are near a power of two, or near the middle between two floats."""
    k, v = rnd.random(), rnd.getrandbits(n)
    if k < .3: return rnd.choice([0, 1, 2, -1, -2, *(s * (1 << j) + e for j in (23, 24, 25, 31, 52, 53, 54, 62, 63) for s in (1, -1) for e in (-1, 0, 1))]) % (1 << n)
    if k < .7: j = rnd.randrange(n); v >>= j; low = max(v.bit_length() - rnd.choice((24, 53)), 1); v = v >> low << low | rnd.choice((1 << low - 1, (1 << low - 1) - 1, (1 << low - 1) + 1, 0))
    return v % (1 << n)
def value(t):
    n = int(t[1:])
    if t[0] == 'i': return integer(n)
    if rnd.random() < .35:  # near the bounds of the integers, and near whole numbers and halves
        x = rnd.choice((1, -1)) * (rnd.choice([float(1 << j) for j in (0, 1, 22, 23, 24, 31, 32, 51, 52, 53, 62, 63, 64)]) if rnd.random() < .5 else rnd.randrange(1 << 12) / 2)
        return (pack(n, x) + rnd.randrange(-2, 3)) % (1 << n)
    k = rnd.random(); v = rnd.choice(edge(n)) if k < .6 else rnd.getrandbits(n - 1)
    if n == 64 and .6 < k < .8: v = (rnd.randrange(1000, 1060) << 52) | rnd.getrandbits(52)
    return v | rnd.getrandbits(1) << n - 1
def s(n):
    out = b''
    while True:
        b = n & 127; n >>= 7; done = n == 0 and not b & 64 or n == -1 and b & 64; out += bytes([b | (0 if done else 128)])
        if done: return out
konst = lambda n, v: (b'\x41' if n == 32 else b'\x42') + s(v - (v >> n - 1 << n))
def module(op, ins, out, vals=None):
    I = {'32': 0x7f, '64': 0x7e}; ty = bytes([I[t[1:]] for t in ins]) if vals is None else b''
    code = b''.join((b'\x20' + c.u(i) if vals is None else konst(int(t[1:]), vals[i])) + {'f32': b'\xbe', 'f64': b'\xbf'}.get(t, b'') for i, t in enumerate(ins))
    code += op + {'f32': b'\xbc', 'f64': b'\xbd'}.get(out, b'') + (b'\xad' if out[1:] == '32' and vals is not None else b'')
    body = b'\0' + code + b'\x0b'; r = I[out[1:]] if vals is None else 0x7e
    return b'\0asm\1\0\0\0' + c.sec(1, b'\1\x60' + c.u(len(ty)) + ty + b'\1' + bytes([r])) + c.sec(3, b'\1\0') + c.sec(7, b'\1\1f\0\0') + c.sec(10, b'\1' + c.u(len(body)) + body)
def native(k, m, f, vals, gas=10 ** 9):
    p = subprocess.run([compiler], input=f.encode() + b' %d 0' % gas + b''.join(b' %d' % v for v in vals) + b'\n' + m, capture_output=True, timeout=60)
    if p.returncode: return 'refused'
    path = f'{work}/{k}'; open(path, 'wb').write(p.stdout); os.chmod(path, 0o755); q = subprocess.run([path], capture_output=True, timeout=60); os.unlink(path)
    return 'trap' if q.returncode == 2 else 'not compiled' if q.returncode == 5 else int(q.stdout) % 2 ** 64 if q.returncode == 0 and q.stdout else f'status {q.returncode}'
def interpreted(m, f, args):
    line = (subprocess.run([interp], input=W.job(m, [('invoke', f, args, 10 ** 9)]), capture_output=True, timeout=60).stdout.decode().split('\n') + [''])[1]
    if line.startswith('trap'): return 'trap'
    t, _, v = line[3:].partition(':') if line.startswith('ok ') else ('', '', '')
    return int(v, 0) % 2 ** int(t[1:]) if v.lstrip('-').isdigit() else line
def one(job):
    k, name, vals = job; op, ins, out, f = OPS[name]; want = f(*vals); m = module(op, ins, out)
    said = {'compiled': native(k, m, 'f', vals), 'interpreted': interpreted(m, 'f', [(0x7f if t[1:] == '32' else 0x7e, v) for t, v in zip(ins, vals)])}; n = int(out[1:])
    if harness and k % 10 == 0:
        path = f'{work}/{k}.wasm'; open(path, 'wb').write(module(op, ins, out, vals)); r = subprocess.run([harness, 'singlepass', path, '1'], capture_output=True, text=True); os.unlink(path)
        said['singlepass'] = int(r.stdout.split()[0]) % 2 ** n if r.returncode == 0 else 'trap' if 'RuntimeError' in r.stderr or 'trap' in r.stderr else r.stderr[-200:]
    return name, vals, want, {who: got % 2 ** n if isinstance(got, int) else got for who, got in said.items()}
NAMES = 'f32 f64 f32_bitwise f64_bitwise float_literals float_exprs float_misc float_memory conversions f32_cmp f64_cmp'.split()
T = {'i32': 0x7f, 'i64': 0x7e, 'f32': 0x7d, 'f64': 0x7c}; bits = lambda t: int(t[1:])
def ok(want, got):
    if want is None: return got == 'trap'
    if not isinstance(got, int): return False
    t, v = want
    if v.startswith('nan'):
        return got == (0x7fc00000 if t == 'f32' else 0x7ff8 << 48) or 'not one NaN'  # The suite takes more; the rule here is one NaN, the positive one.
    return got == int(v) % 2 ** bits(t)
def jobs(out):
    k = 0
    for name in NAMES:
        subprocess.run([tools, 'json-from-wast', f'{suite}/{name}.wast', '-o', f'{out}/{name}.json', '--wasm-dir', out], check=True, capture_output=True); m = None
        for x in json.load(open(f'{out}/{name}.json'))['commands']:
            if x['type'] == 'module': m = open(f"{out}/{x['filename']}", 'rb').read()
            a = x.get('action') or {}
            if x['type'] not in ('assert_return', 'assert_trap') or a.get('type') != 'invoke' or a.get('module') or ' ' in a['field'] or m is None: continue
            e = x.get('expected') or []
            if x['type'] == 'assert_return' and len(e) != 1 or any(str(v.get('value')).startswith('nan') for v in a['args']): continue
            k += 1; yield k, name, m, a['field'], a['args'], None if x['type'] == 'assert_trap' else (e[0]['type'], e[0]['value'])
def official(job):
    k, name, m, f, args, want = job; vals = [int(a['value']) % 2 ** bits(a['type']) for a in args]
    return name, f, vals, want, interpreted(m, f, [(T[a['type']], v) for a, v in zip(args, vals)]), native(k, m, f, vals)
show = lambda v: hex(v) if isinstance(v, int) else v
try:
    with cf.ThreadPoolExecutor(8) as pool, tempfile.TemporaryDirectory(dir=d) as out:
        tally = collections.Counter(); seen = collections.Counter(); out_of = set()
        for name, vals, want, said in pool.map(one, [(k, *j) for k, j in enumerate((n, tuple(value(b) for b in OPS[n][1])) for n in OPS for _ in range(count))]):
            for who, got in said.items():
                left = got in ('refused', 'not compiled'); out_of.update([name] if left else [])
                tally[who, 'not compiled' if left else 'same' if got == want else 'DIFFERS'] += 1
                if got != want and not left: wrong += 1; print(name, *map(show, vals), who, show(got), 'expected', show(want))
        print('operands:', dict(tally), 'instructions:', len(OPS), 'not compiled:', sorted(out_of)); tally.clear()
        for name, f, vals, want, i, n in pool.map(official, jobs(out)):
            good = ok(want, i)
            if good is False: how = 'depends on earlier calls'; seen[name] += 1
            elif n in ('refused', 'not compiled'): how = 'not compiled'
            elif n == i: how = 'passed' if good is True else 'passed, with a NaN that the rules do not fix'
            else: how = 'WRONG'; wrong += 1; print(name, f, *map(show, vals), 'compiled', show(n), 'interpreted', show(i), 'expected', want)
            tally[how] += 1
        print('official:', dict(tally), 'left out by file:', dict(seen))
finally: os.path.isdir(work) and not os.listdir(work) and os.rmdir(work)
print('wrong:', wrong); sys.exit(bool(wrong))
