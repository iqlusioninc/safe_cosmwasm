"""compiled.py COMPILER INTERPRETER DIR [COUNT [SEED]]: compiles straight-line functions, runs the programs, and compares
what they print with the interpreter, and with the results that WebAssembly's test suite expects (i32.wast, i64.wast and
conversions.wast in DIR). Run it in the jail, which must see DIR. DIR also needs wasmjob.py."""
import sys, os, re, random, subprocess, collections, concurrent.futures as cf
I32, I64 = 0x7f, 0x7e
def u(n):
    out = b''
    while True:
        out += bytes([n & 127 | (128 if n > 127 else 0)]); n >>= 7
        if not n: return out
def s(n):
    out = b''
    while True:
        b = n & 127; n >>= 7; done = n == 0 and not b & 64 or n == -1 and b & 64
        out += bytes([b | (0 if done else 128)])
        if done: return out
sec = lambda i, b: bytes([i]) + u(len(b)) + b
def module(params, results, local, code):
    ty = b'\x60' + u(len(params)) + bytes(params) + u(len(results)) + bytes(results)
    runs = u(len(local)) + b''.join(b'\x01' + bytes([t]) for t in local)
    body = runs + code + b'\x0b'
    return b'\0asm\1\0\0\0' + sec(1, b'\1' + ty) + sec(3, b'\1\0') + sec(7, b'\1\1f\0\0') + sec(10, b'\1' + u(len(body)) + body)
signed = lambda n, w: n - (n >> (w - 1) << w)
const = lambda t, v: b'\x41' + s(signed(v, 32)) if t == I32 else b'\x42' + s(signed(v, 64))
ALU = lambda base: [base + k for k in (0, 1, 2, 4, 6, 7, 8, 9, 10, 11, 12, 13, 14)]
B32, B64 = ALU(106), ALU(124); C32, C64 = range(70, 80), range(81, 91)
EDGE = [0, 1, 2, 31, 32, 33, 63, 64, 127, 128, 255, 256, 32767, 32768, 65535, 2**31 - 1, 2**31, 2**32 - 1, 2**32, 2**63 - 1, 2**63, 2**64 - 1]
def value(t):
    v = rnd.choice(EDGE) if rnd.random() < .6 else rnd.getrandbits(rnd.choice((8, 32, 64)))
    return v % 2 ** (32 if t == I32 else 64)
def program():
    params = [rnd.choice((I32, I64)) for _ in range(rnd.randrange(5))]; local = [rnd.choice((I32, I64)) for _ in range(rnd.choice((0, 1, 3, 14)))]
    names = params + local; stack = []; out = b''
    for _ in range(rnd.choice((3, 12, 40, 150))):
        k = rnd.random(); top = stack[-1:]; two = stack[-2:]
        if len(two) == 2 and two[0] == two[1] and k < .5:
            t = two[0]; stack = stack[:-2]; c = rnd.random() < .3
            out += bytes([rnd.choice((C32 if c else B32) if t == I32 else (C64 if c else B64))]); stack.append(I32 if c else t)
        elif len(stack) >= 3 and stack[-1] == I32 and stack[-2] == stack[-3] and k < .7:
            out += b'\x1b'; stack = stack[:-2]
        elif top and k < .65:
            t = stack.pop(); op, r = rnd.choice([(69, I32), (172, I64), (173, I64), (192, I32), (193, I32)] if t == I32 else [(80, I32), (167, I32), (194, I64), (195, I64), (196, I64)])
            out += bytes([op]); stack.append(r)
        elif names and top and k < .75 and stack[-1] in names:
            n = rnd.choice([i for i, t in enumerate(names) if t == stack[-1]]); tee = rnd.random() < .5
            out += (b'\x22' if tee else b'\x21') + u(n); stack = stack if tee else stack[:-1]
        elif names and k < .88: n = rnd.randrange(len(names)); out += b'\x20' + u(n); stack.append(names[n])
        elif top and k < .9: out += b'\x1a'; stack.pop()
        elif k < .91: out += b'\x01'
        else: t = rnd.choice((I32, I64)); out += const(t, value(t)); stack.append(t)
    if not stack: out += const(I64, value(I64)); stack.append(I64)
    while len(stack) > 1:
        if stack[-1] == stack[-2]: t = stack.pop(); out += bytes([0x73 if t == I32 else 0x85])
        else: out += b'\x1a'; stack.pop()
    return module(params, [stack[0]], local, out), [(t, value(t)) for t in params], stack[0]
def compiled(k, m, args):
    head = b'f' + b''.join(b' %d' % v for _, v in args) + b'\n'
    p = subprocess.run([compiler], input=head + m, capture_output=True, timeout=60)
    if p.returncode: return f'refused {p.returncode}'
    path = f'{work}/run{k}'; open(path, 'wb').write(p.stdout); os.chmod(path, 0o755)
    q = subprocess.run([path], capture_output=True, timeout=60); os.unlink(path)
    if q.returncode == 2 and not q.stdout: return 'trap'
    return str(int(q.stdout) % 2 ** 64) if q.returncode == 0 else f'status {q.returncode} {q.stdout!r}'
def interpreted(m, args, r):
    p = subprocess.run([interpreter], input=W.job(m, [('invoke', 'f', args, 10 ** 9)]), capture_output=True, timeout=60)
    line = p.stdout.decode().split('\n')[1]
    if line.startswith('trap'): return 'trap'
    got = re.match(r'ok i(32|64):(-?\d+)$', line)
    return str(int(got[2]) % 2 ** int(got[1])) if got else 'interpreter: ' + line
def main():
    global compiler, interpreter, work, rnd, W
    compiler, interpreter, work = sys.argv[1:4]; count = int(sys.argv[4]) if len(sys.argv) > 4 else 2000
    sys.path.insert(0, work); import wasmjob as W
    rnd = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 1)
    bad = 0; tally = collections.Counter()
    def check(job):
        k, (m, args, r) = job; a = compiled(k, m, args); b = interpreted(m, args, r); return k, a, b, m, args
    with cf.ThreadPoolExecutor(8) as pool:
        for k, a, b, m, args in pool.map(check, enumerate([program() for _ in range(count)])):
            tally['trap' if a == 'trap' else 'value' if a.isdigit() else a] += 1
            if a != b:
                bad += 1
                if bad < 6: print('DIFFERS', k, a, b, args, m.hex())
    print('random programs:', dict(tally), 'differing:', bad)
    num = lambda v, n: int(v.replace('_', ''), 0) % 2 ** n
    line = re.compile(r'\(assert_(return|trap)\s+\(invoke "([\w.]+)"((?:\s+\(i(?:32|64)\.const [^)]*\))+)\)\s*(?:\(i(32|64)\.const ([^)]*)\)|"([^"]*)")\)')
    names = 'eqz eq ne lt_s lt_u gt_s gt_u le_s le_u ge_s ge_u'.split(); arith = 'clz ctz popcnt add sub mul div_s div_u rem_s rem_u and or xor shl shr_s shr_u rotl rotr'.split()
    OPS = {**{('i32', n): 69 + i for i, n in enumerate(names)}, **{('i64', n): 80 + i for i, n in enumerate(names)}, **{('i32', n): 103 + i for i, n in enumerate(arith)}, **{('i64', n): 121 + i for i, n in enumerate(arith)},
        ('i32', 'extend8_s'): 192, ('i32', 'extend16_s'): 193, ('i64', 'extend8_s'): 194, ('i64', 'extend16_s'): 195, ('i64', 'extend32_s'): 196,
        ('conversions', 'i32.wrap_i64'): 167, ('conversions', 'i64.extend_i32_s'): 172, ('conversions', 'i64.extend_i32_u'): 173}
    cases = []
    for name in ('i32', 'i64', 'conversions'):
        for kind, op, given, w, want, _ in line.findall(re.sub(r';;.*', '', open(f'{work}/{name}.wast').read())):
            code = OPS.get((name, op)); vals = [(I32 if n == '32' else I64, num(v, int(n))) for n, v in re.findall(r'\(i(32|64)\.const ([^)]*)\)', given)]
            if code is None: tally['official: no such integer instruction'] += 1; continue
            r = I32 if (w or '32') == '32' else I64
            body = b''.join(b'\x20' + u(i) for i in range(len(vals))) + bytes([code])
            cases.append((op, module([t for t, _ in vals], [r if kind == 'return' else vals[0][0]], [], body), vals, 'trap' if kind == 'trap' else str(num(want, int(w)))))
    official = collections.Counter(); refused = collections.Counter(); wrong = 0
    with cf.ThreadPoolExecutor(8) as pool:
        for (op, m, args, want), got in zip(cases, pool.map(lambda c: compiled('s%d' % c[0], c[1][1], c[1][2]), enumerate(cases))):
            if got.startswith('refused'): refused[op] += 1
            elif got == want: official['passed'] += 1
            else: wrong += 1; print('WRONG', op, args, got, want)
    print('official tests:', dict(official), 'wrong:', wrong, 'refused:', dict(refused))
    sys.exit(bool(bad or wrong))
if __name__ == '__main__': main()
