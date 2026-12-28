"""compiled.py COMPILER INTERPRETER DIR [COUNT [SEED]]: compiles random functions with blocks, loops, branches, calls, a memory
and globals, runs the programs, and compares them with the interpreter: the result or trap, the gas left, and what happens with less gas.
Then it compares with the results that WebAssembly's test suite expects (i32.wast, i64.wast and conversions.wast in DIR).
Run it in the jail, which must see DIR. DIR also needs wasmjob.py."""
import sys, os, re, random, subprocess, collections, concurrent.futures as cf
sys.path.insert(1, os.path.dirname(os.path.abspath(__file__)))
import sequences
GAS = 10 ** 8
TABLES = 0
USES = collections.Counter()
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
def module(params, results, local, code, memory=b''):
    ty = b'\x60' + u(len(params)) + bytes(params) + u(len(results)) + bytes(results)
    runs = u(len(local)) + b''.join(b'\x01' + bytes([t]) for t in local)
    body = runs + code + b'\x0b'
    return b'\0asm\1\0\0\0' + sec(1, b'\1' + ty) + sec(3, b'\1\0') + memory + sec(7, b'\1\1f\0\0') + sec(10, b'\1' + u(len(body)) + body)
signed = lambda n, w: n - (n >> (w - 1) << w)
const = lambda t, v: b'\x41' + s(signed(v, 32)) if t == I32 else b'\x42' + s(signed(v, 64))
ALU = lambda base: [base + k for k in range(15)]
B32, B64 = ALU(106), ALU(124); C32, C64 = range(70, 80), range(81, 91)
EDGE = [0, 1, 2, 31, 32, 33, 63, 64, 127, 128, 255, 256, 32767, 32768, 65535, 2**31 - 1, 2**31, 2**32 - 1, 2**32, 2**63 - 1, 2**63, 2**64 - 1]
def value(t):
    v = rnd.choice(EDGE) if rnd.random() < .6 else rnd.getrandbits(rnd.choice((8, 32, 64)))
    return v % 2 ** (32 if t == I32 else 64)
class Store:
    """The memory and the globals of a random module: pages, most pages or None, pieces of data, and (type, value) of each global."""
    def __init__(self, pages=1, most=None, data=(), globals=()): self.pages, self.most, self.data, self.globals = pages, most, data, globals
    def before(self):
        out = sec(5, b'\1' + (b'\0' + u(self.pages) if self.most is None else b'\1' + u(self.pages) + u(self.most)))
        return out + (sec(6, u(len(self.globals)) + b''.join(bytes([t, 1]) + const(t, v) + b'\x0b' for t, v in self.globals)) if self.globals else b'')
    def after(self):
        return sec(11, u(len(self.data)) + b''.join(b'\0' + const(I32, at) + b'\x0b' + u(len(b)) + b for at, b in self.data)) if self.data else b''
def store():
    pages = rnd.choice((1, 1, 2)); most = rnd.choice((pages, 3, 4)); near = lambda n: max(0, min(pages * 65536 - n, rnd.choice((rnd.randrange(72), pages * 65536 - n - rnd.randrange(9), 65536 - rnd.randrange(16)))))
    data = []
    for _ in range(rnd.choice((0, 1, 3))): b = rnd.randbytes(rnd.choice((1, 7, 8, 9, 40))); data.append((near(len(b)), b))
    return Store(pages, most, data, [(t, value(t)) for t in (rnd.choice((I32, I64)) for _ in range(rnd.choice((0, 1, 4))))])
LOADS = {I32: {0x28: 4, 0x2c: 1, 0x2d: 1, 0x2e: 2, 0x2f: 2}, I64: {0x29: 8, 0x30: 1, 0x31: 1, 0x32: 2, 0x33: 2, 0x34: 4, 0x35: 4}}
STORES = {I32: {0x36: 4, 0x3a: 1, 0x3b: 2}, I64: {0x37: 8, 0x3c: 1, 0x3d: 2, 0x3e: 4}}
def wrapped(params, result, local, code, store=Store(), others=(), table=()):
    """The function f, others from number 2 on as (params, result or None, locals, code), and an entry point `run` that calls it with the arguments, whose gas the interpreter tells."""
    ty = lambda p, r: b'\x60' + u(len(p)) + bytes(p) + u(len(r)) + bytes(r)
    whole_of = lambda local, code: (lambda b: u(len(b)) + b)(u(len(local)) + b''.join(b'\x01' + bytes([t]) for t in local) + code + b'\x0b')
    def whole(args):
        run = b'\0' + b''.join(const(t, v) for t, v in args) + b'\x10\0\x1a' + b'\x41\0\x42\0\x37\0\0' + b'\x41\0\x42\0\x37\0\x08' + b'\x41\0\x0b'
        return (b'\0asm\1\0\0\0' + sec(1, u(2 + len(others)) + ty(params, [result]) + ty([], [I32]) + b''.join(ty(p, [r] if r else []) for p, r, _, _ in others)) + sec(3, u(2 + len(others)) + bytes(range(2 + len(others)))) + (sec(4, b'\1\x70\0' + u(len(table))) if table else b'') + store.before()
            + sec(7, b'\2\1f\0\0\3run\0\1') + (sec(9, elems(table)) if any(f is not None for f in table) else b'') + sec(10, u(2 + len(others)) + whole_of(local, code) + u(len(run)) + run + b''.join(whole_of(l, c) for _, _, l, c in others)) + store.after())
    return whole
def elems(table):
    there = [(k, f) for k, f in enumerate(table) if f is not None]
    return u(len(there)) + b''.join(b'\0' + const(I32, k) + b'\x0b\1' + u(f) for k, f in there)
class Body:
    """Random valid code. Loops may well run until the gas ends."""
    def __init__(self, params, local, store, sigs=(), most=150, table=(), types=()): self.sigs = sigs; self.table = table; self.types = types; self.names = params + local; self.store = store; self.uses = collections.Counter(); self.out = b''; self.tables = 0; self.left = min(most, rnd.choice((3, 12, 40, 150)))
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
    def address(self, size):
        """Code for an address, and the offset for the instruction. It is mostly inside the memory, and often at its edges."""
        end = self.store.pages * 65536; k = rnd.random(); same = [i for i, t in enumerate(self.names) if t == I32]
        if k < .02: return const(I32, rnd.choice((end - size + 1, end, 2 ** 31, 2 ** 32 - 1, end + 65536))), rnd.choice((0, 0, 1, 2 ** 32 - 1))
        if k < .03: return const(I32, rnd.randrange(9)), rnd.choice((end - size + 1, end, 2 ** 31, 2 ** 32 - 1))
        if k < .5 and same: return b'\x20' + u(rnd.choice(same)) + const(I32, 63) + b'\x71', rnd.choice((0, 1, 8, 65500, end - 63 - size))
        at = rnd.choice((rnd.randrange(72), end - size - rnd.randrange(9), 65536 - size - rnd.randrange(3))); off = rnd.choice((0, at, rnd.randrange(at + 1)))
        return const(I32, at - off), off
    def memory(self, stack):
        k = rnd.random(); t = rnd.choice((I32, I64)); G = self.store.globals
        if k < .4:
            op, size = rnd.choice(list(LOADS[t].items())); code, off = self.address(size)
            self.out += code + bytes([op, 0]) + u(off); stack.append(t); self.uses['load'] += 1
        elif k < .75:
            op, size = rnd.choice(list(STORES[t].items())); code, off = self.address(size); self.out += code
            if t in self.names and rnd.random() < .7: self.out += b'\x20' + u(rnd.choice([i for i, n in enumerate(self.names) if n == t]))
            else: self.out += const(t, value(t))
            self.out += bytes([op, 0]) + u(off); self.uses['store'] += 1
        elif k > .9: self.whole()
        elif k < .8: self.out += b'\x3f\0'; stack.append(I32); self.uses['size'] += 1
        elif k < .84: self.out += const(I32, rnd.choice((0, 1, 1, 2, 3, 65535, 65536, 2 ** 31, 2 ** 32 - 1))) + b'\x40\0'; stack.append(I32); self.uses['grow'] += 1
        elif G:
            n = rnd.randrange(len(G)); self.uses['global'] += 1
            if stack and stack[-1] == G[n][0] and rnd.random() < .6: stack.pop(); self.out += b'\x24' + u(n)
            else: self.out += b'\x23' + u(n); stack.append(G[n][0])
    def whole(self):
        """memory.copy or memory.fill. The ranges often overlap by a part, end at the memory's end, or are empty, and some do not fit."""
        end = self.store.pages * 65536; n = rnd.choice((0, 1, 2, 7, 8, 9, 16, 33, 64, 200, 65536)); copy = rnd.random() < .65
        def at(): return max(0, min(end - n, rnd.choice((rnd.randrange(72), rnd.randrange(72), end - n - rnd.randrange(20), 65536 - rnd.randrange(80)))))
        d = at(); p = max(0, min(end - n, d + rnd.choice((-1, 1, -7, 8, -n, n, 0, rnd.randrange(-40, 41))))) if rnd.random() < .7 else at()
        if rnd.random() < .08:
            far = rnd.choice((end - n + 1, end + 1, 2 ** 31, 2 ** 32 - 1, 2 ** 32 - n)) % 2 ** 32
            if rnd.random() < .5: d = far
            else: p = far
        elif rnd.random() < .03: n = rnd.choice((end - min(d, p) + 1, 2 ** 31, 2 ** 32 - 1))
        same = [i for i, t in enumerate(self.names) if t == I32]
        def low(v):
            """The same number, at times from one of 64 bits whose high half is not zero."""
            return const(I64, v + (rnd.getrandbits(32) << 32)) + b'\xa7' if rnd.random() < .2 else const(I32, v)
        if same and rnd.random() < .1: length = b'\x20' + u(rnd.choice(same)) + const(I32, 63) + b'\x71'
        else: length = low(n)
        byte = b'\x20' + u(rnd.choice(same)) if same and rnd.random() < .5 else const(I32, value(I32))
        self.out += low(d) + (low(p) if copy else byte) + length + (b'\xfc\x0a\0\0' if copy else b'\xfc\x0b\0'); self.uses['copy' if copy else 'fill'] += 1
    def call(self, stack):
        """`sigs` has the functions that this one may call: (number, params, result or None)."""
        n, params, result = rnd.choice(self.sigs); own = len(params); places = [k for k, f in enumerate(self.table) if f == n]
        by_table = bool(places) and rnd.random() < .6; self.uses['call_indirect' if by_table else 'call'] += 1
        while own and len(stack) >= own and stack[-own:] == params[:own] and rnd.random() < .5 and own == len(params): break
        else: own = 0
        if own: del stack[-own:]
        else:
            for t in params:
                same = [i for i, k in enumerate(self.names) if k == t]
                self.out += b'\x20' + u(rnd.choice(same)) if same and rnd.random() < .7 else const(t, value(t))
        if by_table:
            place = rnd.choice(places); alike = [k for k, it in enumerate(self.types) if it == (params, result)]; ty = rnd.choice(alike)
            if rnd.random() < .04: place = rnd.choice((rnd.randrange(len(self.table)), len(self.table), 2 ** 31, 2 ** 32 - 1, rnd.randrange(300)))
            I = [i for i, k in enumerate(self.names) if k == I32]
            if I and rnd.random() < .3: self.out += const(I32, place) + b'\x22' + u(rnd.choice(I))
            else: self.out += const(I32, place)
            self.out += b'\x11' + u(ty) + b'\0'
        else: self.out += b'\x10' + u(n)
        if result: stack.append(result)
    def told(self, result):
        """After the result: mixes what the memory and the globals have now into it."""
        wide = b'' if result == I64 else b'\xa7'; mix = b'\x85' if result == I64 else b'\x73'; end = self.store.pages * 65536
        for at in range(0, 72, 8): self.out += const(I32, at) + b'\x29\0\0' + const(I64, 2 * at + 3) + b'\x7e' + wide + mix
        for at in (65528, end - 8, end - 16): self.out += const(I32, at) + b'\x29\0\0' + wide + mix
        self.out += b'\x3f\0' + (b'\xad' if result == I64 else b'') + mix
        for n, (t, _) in enumerate(self.store.globals):
            self.out += b'\x23' + u(n) + (b'' if t == result else b'\xad' if result == I64 else b'\xa7') + mix
    def seq(self, result, labels):
        """Code from an empty stack that leaves `result` (a type or None), inside blocks whose branches take `labels`."""
        stack = []
        for _ in range(rnd.choice((1, 4, 12, 40))):
            if self.left <= 0: break
            self.left -= 1; k = rnd.random()
            if self.sigs and rnd.random() < .12: self.call(stack)
            elif k < .22: self.memory(stack)
            elif k < .72: self.plain(stack)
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
                if n == len(labels) or rnd.random() < .1: labels[-1] and self.need(stack, labels[-1]); self.out += b'\x0f'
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
def shape(): return [rnd.choice((I32, I64)) for _ in range(rnd.choice((0, 1, 1, 2, 3, 4, 12)))], rnd.choice((None, I32, I64)), [rnd.choice((I32, I64)) for _ in range(rnd.choice((0, 1, 3, 14)))]
def program():
    """f may call the others, and each of them those after it. Some of them call any, and so maybe themselves."""
    global TABLES
    params = [rnd.choice((I32, I64)) for _ in range(rnd.randrange(5))]; local = [rnd.choice((I32, I64)) for _ in range(rnd.choice((0, 1, 3, 14)))]
    kept = store(); r = rnd.choice((I32, I64)); shapes = [shape() for _ in range(rnd.choice((0, 0, 1, 2, 4)))]
    if len(shapes) > 1 and rnd.random() < .5: shapes[-1] = (*shapes[0][:2], shapes[-1][2])
    sigs = [(k + 2, p, q) for k, (p, q, _) in enumerate(shapes)]; types = [(params, r), ([], I32)] + [(p, q) for p, q, _ in shapes]
    table = [rnd.choice([None, 0] + [n for n, _, _ in sigs] * 3) for _ in range(rnd.choice((1, 5, 12, 40)))] if sigs and rnd.random() < .7 else []
    body = Body(params, local, kept, sigs, 150, table, types); body.seq(r, [r]); bodies = [body]; others = []
    around_again = rnd.random() < .25
    for k, (p, q, l) in enumerate(shapes):
        b = Body(p, l, kept, sigs + [(0, params, r)] if around_again else sigs[k + 1:], 40, table, types); b.seq(q, [q]); bodies.append(b); others.append((p, q, l, b.out))
    for b in bodies: TABLES += b.tables; USES.update(b.uses)
    if rnd.random() < .8: body.told(r)
    return wrapped(params, r, local, body.out, kept, others, table), [(t, value(t)) for t in params], r
def compiled(k, m, args, gas=GAS, left=False):
    head = b'f %d %d' % (gas, left) + b''.join(b' %d' % v for _, v in args) + b'\n'
    p = subprocess.run([compiler], input=head + m, capture_output=True, timeout=60)
    if p.returncode: return f'refused {p.returncode}'
    path = f'{work}/run{k}'; open(path, 'wb').write(p.stdout); os.chmod(path, 0o755)
    q = subprocess.run([path], capture_output=True, timeout=60); os.unlink(path)
    if q.returncode in (2, 3, 4, 5) and not q.stdout: return ('trap', 'spent', 'deep', 'outside')[q.returncode - 2]
    return str(int(q.stdout) % 2 ** 64) if q.returncode == 0 else f'status {q.returncode} {q.stdout!r}'
def interpreted(m, args):
    p = subprocess.run([interpreter], input=W.job(m, [('invoke', 'f', args, 10 ** 9)]), capture_output=True, timeout=60)
    line = p.stdout.decode().split('\n')[1]
    if line.startswith('trap'): return 'trap' if 'fuel' not in line else 'fuel'
    got = re.match(r'ok i(32|64):(-?\d+)$', line)
    return str(int(got[2]) % 2 ** int(got[1])) if got else 'interpreter: ' + line
def entered(m, gas):
    """How `run` ends in the interpreter with this gas, and the gas left. After f it gives a region of zeros, which the host always refuses."""
    p = subprocess.run([interpreter], input=sequences.jobs(m, [sequences.call('run', [], 2 ** 62, gas)], {}, priced=True), capture_output=True, timeout=60)
    lines = p.stdout.decode().split('\n'); assert lines[0] == 'module: ok' and lines[2].startswith('gas '), lines
    return {'trap: out of gas': 'spent', 'trap: refused by the host': 'done', 'trap: call stack exhausted': 'deep', 'trap: value stack exhausted': 'deep'}.get(lines[1], lines[1]), int(lines[2][4:])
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
        least, most = -1, GAS  # It may trap before it has to pay anything.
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
        # Both count the stack of calls by the same rule, but the interpreter runs the function from a few calls of its own, so it can stop slightly earlier.
        if end == 'deep': return k, 'interpreter too deep, compiled ' + kind, [], m, args
        if kind == 'value':
            differs('result', got, interpreted(m, args)); differs('end', 'done', end)
            differs('gas', compiled(k, m, args, GAS, True), str(GAS - spent))
            differs('all of the gas', compiled(k, m, args, spent, True), '0')
            if spent: differs('1 less', compiled(k, m, args, spent - 1), 'spent')
        else: differs('end', got, end if end in ('spent', 'done', 'deep') else 'trap')
        for part in [0.0] + parts:
            some = int(part * (min(spent, GAS) if kind == 'value' else rnd_gas(part)))
            if kind == 'value' and some >= spent: continue
            e = entered(m, before + some)[0]
            if e != 'deep': differs(f'with {some}', compiled(k, m, args, some), e if e in ('spent', 'done') else 'trap')
        return k, kind, said, m, args
    rnd_gas = lambda part: 10 ** (3 + int(part * 997) % 6)
    with cf.ThreadPoolExecutor(8) as pool:
        for k, kind, said, m, args in pool.map(check, enumerate(programs)):
            tally[kind] += 1
            if said:
                bad += 1
                if bad < 6: print('DIFFERS', k, said, args, m.hex())
    print('gas of the call before and after:', around)
    print('br_tables in them:', TABLES, 'and', dict(USES))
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
