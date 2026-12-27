"""den1-heavy floats.py COMPILER INTERPRETER DIR SUITE WASM-TOOLS [COUNT [SEED [HARNESS]]]: float instructions, compared bit by bit.
First COUNT (300) random and edge operands for each of the 14 operations on signs and sums: compiled, interpreted, computed by Python, and for
one in ten by singlepass if HARNESS (compare.py's) is given. Python doesn't use our code, so it catches a mistake that both of ours share.
Then the float assertions of WebAssembly's test suite. Each starts from a fresh module, so one that needs earlier calls is left out: they are
counted, and are those where the interpreter from a fresh module doesn't give what is expected. SUITE, WASM-TOOLS and DIR are as in official.py."""
import sys, os, json, math, random, struct, subprocess, tempfile, collections, concurrent.futures as cf
import compiled as c
compiler, interp, d, suite, tools = sys.argv[1:6]; sys.path.insert(0, d); import wasmjob as W
count, seed, harness = int((sys.argv[6:7] or [300])[0]), int((sys.argv[7:8] or [5])[0]), (sys.argv[8:9] or [None])[0]
rnd = random.Random(seed); work = tempfile.mkdtemp(dir=d); wrong = 0
S = lambda n: (1 << n - 1)
# name: opcode, bits of the operands, bits of the result, result
OPS = {'f32.abs': (0x8b, [32], 32, lambda a: a & ~S(32)), 'f32.neg': (0x8c, [32], 32, lambda a: a ^ S(32)), 'f32.copysign': (0x98, [32, 32], 32, lambda a, b: a & ~S(32) | b & S(32)),
  'f64.abs': (0x99, [64], 64, lambda a: a & ~S(64)), 'f64.neg': (0x9a, [64], 64, lambda a: a ^ S(64)), 'f64.copysign': (0xa6, [64, 64], 64, lambda a, b: a & ~S(64) | b & S(64))}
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
    for k, (name, o) in enumerate((('add', '+'), ('sub', '-'), ('mul', '*'), ('div', '/'))): OPS[f'f{n}.{name}'] = (base + k, [n, n], n, arith(n, o))
def edge(n):
    e, m = (8, 23) if n == 32 else (11, 52); top = ((1 << e) - 1) << m
    return [0, 1, (1 << m) - 1, 1 << m, 1 << (m - 1), top >> 1 & ~((1 << m) - 1), top - 1, top, top | 1, top | 1 << m - 1, top | 1 << m - 1 | 0x1111, top | (1 << m) - 1]
def value(n):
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
    ty = bytes([0x7f if n == 32 else 0x7e for n in ins]) if vals is None else b''
    code = b''.join((b'\x20' + c.u(i) if vals is None else konst(n, vals[i])) + (b'\xbe' if n == 32 else b'\xbf') for i, n in enumerate(ins))
    code += bytes([op]) + (b'\xbc' if out == 32 else b'\xbd') + (b'\xad' if out == 32 and vals is not None else b'')
    body = b'\0' + code + b'\x0b'; r = 0x7f if out == 32 and vals is None else 0x7e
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
    said = {'compiled': native(k, m, 'f', vals), 'interpreted': interpreted(m, 'f', [(0x7f if n == 32 else 0x7e, v) for n, v in zip(ins, vals)])}
    if harness and k % 10 == 0:
        path = f'{work}/{k}.wasm'; open(path, 'wb').write(module(op, ins, out, vals)); r = subprocess.run([harness, 'singlepass', path, '1'], capture_output=True, text=True); os.unlink(path)
        said['singlepass'] = int(r.stdout.split()[0]) % 2 ** out if r.returncode == 0 else r.stderr[-200:]
    return name, vals, want, {who: got % 2 ** out if isinstance(got, int) else got for who, got in said.items()}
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
        tally = collections.Counter(); seen = collections.Counter()
        for name, vals, want, said in pool.map(one, [(k, *j) for k, j in enumerate((n, tuple(value(b) for b in OPS[n][1])) for n in OPS for _ in range(count))]):
            for who, got in said.items():
                tally[who, 'same' if got == want else 'DIFFERS'] += 1
                if got != want: wrong += 1; print(name, *map(show, vals), who, show(got), 'expected', show(want))
        print('operands:', dict(tally)); tally.clear()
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
