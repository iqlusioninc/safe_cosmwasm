"""compiled.py COMPILER INTERPRETER DIR [COUNT [SEED]]: compiles random functions with blocks, loops and branches, runs
the programs, and compares them with the interpreter: the result or trap, the gas left, and what happens with less gas.
Then it compares with the results that WebAssembly's test suite expects (i32.wast, i64.wast and conversions.wast in DIR).
Run it in the jail, which must see DIR. DIR also needs wasmjob.py."""
import sys, os, re, random, subprocess, collections, concurrent.futures as cf
sys.path.insert(1, os.path.dirname(os.path.abspath(__file__)))
import sequences
GAS = 10 ** 8
TABLES = 0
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
ALU = lambda base: [base + k for k in range(15)]
B32, B64 = ALU(106), ALU(124); C32, C64 = range(70, 80), range(81, 91)
EDGE = [0, 1, 2, 31, 32, 33, 63, 64, 127, 128, 255, 256, 32767, 32768, 65535, 2**31 - 1, 2**31, 2**32 - 1, 2**32, 2**63 - 1, 2**63, 2**64 - 1]
def value(t):
    v = rnd.choice(EDGE) if rnd.random() < .6 else rnd.getrandbits(rnd.choice((8, 32, 64)))
    return v % 2 ** (32 if t == I32 else 64)
def wrapped(params, result, local, code):
    """The function f, and an entry point `run` that calls it with the arguments, whose gas the interpreter tells."""
    ty = lambda p, r: b'\x60' + u(len(p)) + bytes(p) + u(len(r)) + bytes(r)
    runs = u(len(local)) + b''.join(b'\x01' + bytes([t]) for t in local)
    f = runs + code + b'\x0b'
    def whole(args):
        run = b'\0' + b''.join(const(t, v) for t, v in args) + b'\x10\0\x1a\x41\0\x0b'
        return (b'\0asm\1\0\0\0' + sec(1, b'\2' + ty(params, [result]) + ty([], [I32])) + sec(3, b'\2\0\1') + sec(5, b'\1\0\1')
            + sec(7, b'\2\1f\0\0\3run\0\1') + sec(10, b'\2' + u(len(f)) + f + u(len(run)) + run))
    return whole
class Body:
    """Random valid code. Loops may well run until the gas ends."""
    def __init__(self, params, local): self.names = params + local; self.out = b''; self.tables = 0; self.left = rnd.choice((3, 12, 40, 150))
    def plain(self, stack):
        names = self.names; out = b''; k = rnd.random(); top = stack[-1:]; two = stack[-2:]
        if len(two) == 2 and two[0] == two[1] and k < .5:
            t = two[0]; del stack[-2:]; c = rnd.random() < .3
            out = bytes([rnd.choice((C32 if c else B32) if t == I32 else (C64 if c else B64))]); stack.append(I32 if c else t)
        elif len(stack) >= 3 and stack[-1] == I32 and stack[-2] == stack[-3] and k < .7: out = b'\x1b'; del stack[-2:]
        elif top and k < .65:
            t = stack.pop(); op, r = rnd.choice([(69, I32), (172, I64), (173, I64), (192, I32), (193, I32), (103, I32), (104, I32), (105, I32)] if t == I32 else [(80, I32), (167, I32), (194, I64), (195, I64), (196, I64), (121, I64), (122, I64), (123, I64)])
            out = bytes([op]); stack.append(r)
        elif names and top and k < .75 and stack[-1] in names:
            n = rnd.choice([i for i, t in enumerate(names) if t == stack[-1]]); tee = rnd.random() < .5
            out = (b'\x22' if tee else b'\x21') + u(n)
            if not tee: stack.pop()
        elif names and k < .88: n = rnd.randrange(len(names)); out = b'\x20' + u(n); stack.append(names[n])
        elif top and k < .9: out = b'\x1a'; stack.pop()
        elif k < .91: out = b'\x01'
        else: t = rnd.choice((I32, I64)); out = const(t, value(t)); stack.append(t)
        self.out += out
    def need(self, stack, t):
        """Has a number of type t on top."""
        if stack and stack[-1] == t: return
        if t in self.names and rnd.random() < .7: self.out += b'\x20' + u(rnd.choice([i for i, n in enumerate(self.names) if n == t]))
        else: self.out += const(t, value(t))
        stack.append(t)
    def seq(self, result, labels):
        """Code from an empty stack that leaves `result` (a type or None), inside blocks whose branches take `labels`."""
        stack = []
        for _ in range(rnd.choice((1, 4, 12, 40))):
            if self.left <= 0: break
            self.left -= 1; k = rnd.random()
            if k < .72: self.plain(stack)
            elif k < .86 and len(labels) < 9:
                kind = rnd.choice((2, 3, 4, 4)); r = rnd.choice((None, None, I32, I64)); ty = bytes([r or 0x40])
                counted = kind == 3 and rnd.random() < .8 and I32 in self.names
                if counted:
                    n = rnd.choice([i for i, t in enumerate(self.names) if t == I32]); self.out += const(I32, rnd.choice((1, 2, 7, 60))) + b'\x21' + u(n)
                if kind == 4: self.need(stack, I32); stack.pop()
                self.out += bytes([kind]) + ty; inner = [None if kind == 3 else r] + labels
                if counted:
                    self.seq(None, inner); self.out += b'\x20' + u(n) + b'\x41\x01\x6b\x22' + u(n) + b'\x0d\0'; self.seq(r, inner)
                else: self.seq(r, inner)
                if kind == 4 and (r or rnd.random() < .5): self.out += b'\x05'; self.seq(r, inner)
                self.out += b'\x0b'
                if r: stack.append(r)
            elif k < .94 and labels:
                n = rnd.randrange(len(labels)); t = labels[n]
                if t: self.need(stack, t)
                self.out += const(I32, rnd.choice((0, 1, 5))) if rnd.random() < .3 else b''.join((b'\x20' + u(rnd.choice([i for i, t in enumerate(self.names) if t == I32])),)) if I32 in self.names else const(I32, 0)
                self.out += b'\x0d' + u(n)
            elif k < .98 and labels:
                t = rnd.choice(labels); same = [n for n, l in enumerate(labels) if l == t]
                if t: self.need(stack, t)
                if I32 in self.names and rnd.random() < .7: self.out += b'\x20' + u(rnd.choice([i for i, n in enumerate(self.names) if n == I32]))
                else: self.out += const(I32, rnd.choice((0, 1, 2, 3, 5, 40, 2 ** 31, 2 ** 32 - 1)))
                if rnd.random() < .5: self.out += const(I32, rnd.choice((1, 3, 7))) + b'\x71'
                ways = [rnd.choice(same) for _ in range(rnd.choice((0, 1, 2, 3, 8, 8, 130)))]
                self.out += b'\x0e' + u(len(ways)) + b''.join(u(n) for n in ways + [rnd.choice(same)]); self.tables += 1
                if rnd.random() < .4: self.out += rnd.choice((b'\x41\1\x1a', b'\x6a\x1a', b'\2\x40\x0c\0\x0b'))
                return
            elif k < .99:
                n = rnd.randrange(len(labels) + 1); t = (labels + [labels[-1]])[n]
                if n == len(labels) or n == len(labels) - 1: t = labels[-1]
                if n == len(labels) or rnd.random() < .1: self.need(stack, labels[-1]); self.out += b'\x0f'
                elif rnd.random() < .1: self.out += b'\0'
                else:
                    if t: self.need(stack, t)
                    self.out += b'\x0c' + u(n)
                # Code that can't be reached
                if rnd.random() < .4: self.out += rnd.choice((b'\x41\1\x1a', b'\x6a\x1a', b'\2\x40\x0c\0\x0b', b'\3\x40\x0b', b'\1', b'\x41\0\4\x7f\x41\1\5\x41\2\x0b\x1a'))
                if result and rnd.random() < .5: self.out += const(result, 0)
                return
        if result: self.need(stack, result); keep = 1
        else: keep = 0
        while len(stack) > keep:
            t = stack.pop(); self.out += bytes([0x73 if t == I32 else 0x85]) if stack and stack[-1] == t else b'\x1a'
        if keep and stack[-1] != result:
            self.out += b'\x1a'; stack.pop(); self.need(stack, result)
def program():
    params = [rnd.choice((I32, I64)) for _ in range(rnd.randrange(5))]; local = [rnd.choice((I32, I64)) for _ in range(rnd.choice((0, 1, 3, 14)))]
    body = Body(params, local); r = rnd.choice((I32, I64)); body.seq(r, [r]); global TABLES; TABLES += body.tables
    return wrapped(params, r, local, body.out), [(t, value(t)) for t in params], r
def compiled(k, m, args, gas=GAS, left=False):
    head = b'f %d %d' % (gas, left) + b''.join(b' %d' % v for _, v in args) + b'\n'
    p = subprocess.run([compiler], input=head + m, capture_output=True, timeout=60)
    if p.returncode: return f'refused {p.returncode}'
    path = f'{work}/run{k}'; open(path, 'wb').write(p.stdout); os.chmod(path, 0o755)
    q = subprocess.run([path], capture_output=True, timeout=60); os.unlink(path)
    if q.returncode in (2, 3) and not q.stdout: return 'trap' if q.returncode == 2 else 'spent'
    return str(int(q.stdout) % 2 ** 64) if q.returncode == 0 else f'status {q.returncode} {q.stdout!r}'
def interpreted(m, args):
    p = subprocess.run([interpreter], input=W.job(m, [('invoke', 'f', args, 10 ** 9)]), capture_output=True, timeout=60)
    line = p.stdout.decode().split('\n')[1]
    if line.startswith('trap'): return 'trap' if 'fuel' not in line else 'fuel'
    got = re.match(r'ok i(32|64):(-?\d+)$', line)
    return str(int(got[2]) % 2 ** int(got[1])) if got else 'interpreter: ' + line
def entered(m, gas):
    """How `run` ends in the interpreter with this gas, and the gas left. It gives no region, so it is always refused after f."""
    p = subprocess.run([interpreter], input=sequences.jobs(m, [sequences.call('run', [], 2 ** 62, gas)], {}, priced=True), capture_output=True, timeout=60)
    lines = p.stdout.decode().split('\n'); assert lines[0] == 'module: ok' and lines[2].startswith('gas '), lines
    return {'trap: out of gas': 'spent', 'trap: refused by the host': 'done', 'trap: out of bounds memory access': 'done'}.get(lines[1], lines[1]), int(lines[2][4:])
around = {}
def outside(params):
    """The gas that `run` takes before f and after it, by the number of arguments: from a function that is just a constant."""
    n = len(params)
    if n not in around:
        whole = wrapped(params, I32, [], b'\x41\0'); args = [(t, 1) for t in params]; end, left = entered(whole(args), GAS); assert end == 'done', end
        own = GAS - int(compiled(f'c{n}', whole(args), args, GAS, True))
        broken = wrapped(params, I32, [], b'\0')(args); low, high = 0, GAS
        while high - low > 1:
            mid = (low + high) // 2
            if entered(broken, mid)[0] == 'spent': low = mid
            else: high = mid
        least, most = 0, GAS
        while most - least > 1:
            mid = (least + most) // 2
            if compiled(f'c{n}', broken, args, mid) == 'spent': least = mid
            else: most = mid
        around[n] = (high - most, GAS - left - own)
    return around[n]
def main():
    global compiler, interpreter, work, rnd, W
    compiler, interpreter, work = sys.argv[1:4]; count = int(sys.argv[4]) if len(sys.argv) > 4 else 2000
    sys.path.insert(0, work); import wasmjob as W
    rnd = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 1)
    bad = 0; tally = collections.Counter()
    programs = [(*program(), [rnd.random() for _ in range(3)]) for _ in range(count)]
    for n in range(5): outside([I32] * n)
    def check(job):
        k, (whole, args, r, parts) = job; m = whole(args); before, both = outside([t for t, _ in args])
        got = compiled(k, m, args); end, left = entered(m, before + GAS); spent = before + GAS - left - both
        said = []; differs = lambda what, a, b: said.append((what, a, b)) if a != b else None
        if got.startswith('refused'): return k, got, [('refused', got, end)], m, args
        kind = 'value' if got.isdigit() else got
        if kind == 'value':
            differs('result', got, interpreted(m, args)); differs('end', 'done', end)
            differs('gas', compiled(k, m, args, GAS, True), str(GAS - spent))
            differs('all of the gas', compiled(k, m, args, spent, True), '0')
            if spent: differs('1 less', compiled(k, m, args, spent - 1), 'spent')
        else: differs('end', got, end if end in ('spent', 'done') else 'trap')
        for part in parts:
            some = int(part * (min(spent, GAS) if kind == 'value' else rnd_gas(part)))
            if kind == 'value' and some >= spent: continue
            e = entered(m, before + some)[0]; differs(f'with {some}', compiled(k, m, args, some), e if e in ('spent', 'done') else 'trap')
        return k, kind, said, m, args
    rnd_gas = lambda part: 10 ** (3 + int(part * 997) % 6)
    with cf.ThreadPoolExecutor(8) as pool:
        for k, kind, said, m, args in pool.map(check, enumerate(programs)):
            tally[kind] += 1
            if said:
                bad += 1
                if bad < 6: print('DIFFERS', k, said, args, m.hex())
    print('gas of the call before and after:', around)
    print('br_tables in them:', TABLES)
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
