"""depth.py INTERPRETER ENGINE [N] [SEED]: how deeply calls can nest. Makes N contracts whose functions call each other in a ring, directly or
through the table, with random parameters, locals, operands and code that can't be reached. At the end of the ring the last call does nothing, or
calls the host, which may call the contract's `allocate`. For each contract this works out from the rule in ../runtime/wasm/src/stack.rt how many
calls fit. With so many both engines have to give the reply, and with one more both have to stop because of the stack. The storage has to be the same after it, and the gas left after a reply."""
import concurrent.futures as cf, os, random, shutil, struct, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import call, jobs
STACK, HOST, GAS = 65556, 20, 2 ** 62
I32, I64, F32, F64 = 0x7f, 0x7e, 0x7d, 0x7c

def u(n):
    out = b''
    while True:
        n, b = n >> 7, n & 127
        if not n: return out + bytes([b])
        out += bytes([b | 128])
def s(n):
    out = b''
    while True:
        b, n = n & 127, n >> 7
        if n == (-1 if b & 64 else 0): return out + bytes([b])
        out += bytes([b | 128])
def vec(items): return u(len(items)) + b''.join(items)
def section(k, items): b = vec(items); return bytes([k]) + u(len(b)) + b
def hand(params): return max(params + 2, 10)

class Code:
    """Code, with how many operands there are after each instruction and the most of that. `dead` follows a branch, where only what is pushed
    since then counts, as in WebAssembly's validation."""
    def __init__(self): self.b, self.now, self.most, self.open = b'', 0, 0, []
    def op(self, b, takes=0, gives=0):
        self.b += b; base = self.open[-1][0] if self.open else 0
        self.now = max(self.now - takes, base) + gives; self.most = max(self.most, self.now)
    def block(self, op, gives=None):
        if op == 4: self.now -= 1
        self.b += bytes([op, 0x40 if gives is None else gives]); self.open.append((self.now, gives is not None)); self.most = max(self.most, self.now)
    def other(self): self.b += b'\5'; self.now = self.open[-1][0]
    def end(self): base, one = self.open.pop(); self.b += b'\x0b'; self.now = base + one; self.most = max(self.most, self.now)
    def leave(self): self.b += b'\x0c\0'; self.now = self.open[-1][0]
    def const(self, t, v=0): self.op({I32: b'\x41' + s(v), I64: b'\x42' + s(v), F32: b'\x43' + struct.pack('<f', v), F64: b'\x44' + struct.pack('<d', v)}[t], 0, 1)
    def drop(self): self.op(b'\x1a', 1)

def contract(seed):
    """The contract for so many calls, and how many fit"""
    r = random.Random(seed); size = r.choice([1, 1, 2, 3, 5]); big = r.choice([2, 5, 12, 40, 300]); T = [I32, I64, F32, F64]
    sig = [([r.choice(T) for _ in range(r.randrange(big))], r.choice([None] + T)) for _ in range(size)]
    local = [[r.choice(T) for _ in range(r.randrange(big))] for _ in range(size)]
    table = [r.random() < .4 for _ in range(size)]   # Whether function k is called through the table
    leaf = r.choice(['none', 'none', 'missing', 'found', 'found', 'remove'])
    # Imports 0 db_read and 1 db_remove. Functions 2 allocate, 3 deallocate, 4 instantiate, and from 5 on the ring
    types = [([I32], I32), ([I32], None), ([I32] * 3, I32)] + sig; words = {}
    def body(k, c, n): c.op(b'', 0, 0); words[k] = 31 + n + 3 * c.most
    def pad(c):
        """Operands under a call, and how many"""
        k = r.choice([0, 0, 1, 3, 9, 30]); [c.const(r.choice(T), r.randrange(9)) for _ in range(k)]; return k
    def dead(c):
        c.block(2); [c.const(I32, 1) for _ in range(r.randrange(3))]; c.leave(); n = r.randrange(1, 60); [c.const(r.choice(T)) for _ in range(n)]
        [c.drop() for _ in range(r.randrange(n + 1, n + 5))]; [c.const(r.choice(T)) for _ in range(r.randrange(3))]; c.leave(); c.end()
    def calls(c, k):
        """Calls function k of the ring, and drops what it gives."""
        [c.const(t, r.randrange(9)) for t in sig[k][0]]
        if table[k]: c.const(I32, k); c.op(b'\x11' + u(3 + k) + b'\0', len(sig[k][0]) + 1, sig[k][1] is not None)
        else: c.op(b'\x10' + u(5 + k), len(sig[k][0]), sig[k][1] is not None)
        if sig[k][1] is not None: c.drop()
    bodies = []
    c = Code(); c.op(b'\x23\1', 0, 1); c.op(b'\x23\1', 0, 1); c.const(I32, 65536); c.op(b'\x6a', 2, 1); c.op(b'\x24\1', 1)
    # A region: where the bytes are, how many fit, and how many there are
    c.op(b'\x22\1', 1, 1); c.op(b'\x20\1', 0, 1); c.const(I32, 12); c.op(b'\x6a', 2, 1); c.op(b'\x36\2\0', 2); c.op(b'\x20\1', 0, 1); c.op(b'\x20\0', 0, 1); c.op(b'\x36\2\4', 2); c.op(b'\x20\1', 0, 1)
    words['allocate'] = 31 + 2 + 3 * c.most; bodies.append(([I32], c.b))
    c = Code(); bodies.append(([], c.b))
    c = Code(); calls(c, 0); c.const(I32, 1024); body('entry', c, 3); bodies.append(([], c.b))
    for k in range(size):
        params, gives = sig[k]; c = Code(); at = r.randrange(4)
        if at == 1: dead(c)
        n = pad(c); c.op(b'\x23\0', 0, 1); c.block(4); c.op(b'\x23\0', 0, 1); c.const(I32, 1); c.op(b'\x6b', 2, 1); c.op(b'\x24\0', 1); m = pad(c); calls(c, (k + 1) % size); [c.drop() for _ in range(m)]
        c.other()
        if leaf in ('missing', 'found'): c.const(I32, 1040 if leaf == 'found' else 1052); c.op(b'\x10\0', 1, 1); c.drop()
        if leaf == 'remove': c.const(I32, 1052); c.op(b'\x10\1', 1)
        c.end()
        if at == 2: dead(c)
        [c.drop() for _ in range(n)]
        if gives is not None: c.const(gives, 1)
        body(k, c, len(params) + len(local[k])); bodies.append((local[k], c.b))
    # The rule: the frames of the host, of the entry point, and of the calls of the ring until one doesn't fit.
    used, count = HOST + 1 + words['entry'] + 1, 0
    more = {'none': 0, 'missing': HOST, 'remove': HOST, 'found': HOST + 1 + words['allocate']}[leaf]
    while True:
        k = count % size; used += (hand(len(sig[k][0])) + 1 if table[k] else 0) + words[k]
        if used + (1 + more if more else 0) > STACK: break
        used += 1; count += 1
    # With one call more there may be room for the call and not for what the last one does, which has to stop as well.
    region = lambda at, n: struct.pack('<III', at, n, n)
    data = region(1100, len(REPLY)) + b'\0' * 4 + region(1200, 1) + region(1201, 1)
    def module(n):
        funcs = [0, 1, 2] + [3 + k for k in range(size)]
        return (b'\0asm\1\0\0\0' + section(1, [b'\x60' + vec([bytes([t]) for t in p]) + vec([] if g is None else [bytes([g])]) for p, g in types])
            + section(2, [b'\3env' + u(len(x)) + x + b'\0' + u(t) for x, t in ((b'db_read', 0), (b'db_remove', 1))]) + section(3, [u(t) for t in funcs])
            + section(4, [b'\x70\0' + u(size)]) + section(5, [b'\0' + u(100)])
            + section(6, [b'\x7f\1\x41' + s(n) + b'\x0b', b'\x7f\1\x41' + s(65536) + b'\x0b'])
            + section(7, [u(len(x)) + x + bytes([k]) + u(i) for x, k, i in ((b'memory', 2, 0), (b'allocate', 0, 2), (b'deallocate', 0, 3), (b'instantiate', 0, 4), (b'interface_version_8', 0, 3))])
            + section(9, [b'\0\x41\0\x0b' + vec([u(5 + k) for k in range(size)])])
            + section(10, [(lambda x: u(len(x)) + x)(vec([b'\1' + bytes([t]) for t in l]) + b + b'\x0b') for l, b in bodies])
            + section(11, [b'\0\x41' + s(1024) + b'\x0b' + u(len(data)) + data, b'\0\x41' + s(1100) + b'\x0b' + u(len(REPLY)) + REPLY, b'\0\x41' + s(1200) + b'\x0b\2kz']))
    return module, count, (size, sum(table), leaf, max(words.values()))
REPLY = b'{"ok":{"messages":[],"attributes":[],"events":[],"data":null}}'

def main():
    interpreter, engine = sys.argv[1:3]; n = int(sys.argv[3]) if len(sys.argv) > 3 else 400; seed = int(sys.argv[4]) if len(sys.argv) > 4 else 1
    root = tempfile.mkdtemp(); shutil.copy(interpreter, f'{root}/run'); os.chmod(f'{root}/run', 0o755)
    def interpreted(d): return subprocess.run(['unshare', '-Urnpf', '--kill-child', f'--root={root}', '/run'], input=d, capture_output=True, timeout=60).stdout.decode()
    def compiled(d):
        p = subprocess.run([engine], input=struct.pack('<I', len(d)) + d, capture_output=True, timeout=60).stdout
        return p[4], p[5:].decode()
    def tried(k):
        module, count, shape = contract(seed * 1000003 + k); wrong = []; assert count > 0
        for calls_, fits in ((count, True), (count + 1, False)):
            # `n` is how many calls follow the first.
            d = jobs(module(calls_ - 1), [call('instantiate', [b'{}'] * 3, GAS, GAS), b'\3'], {b'k': b'v' * 5}, priced=True)
            a, (status, b) = interpreted(d), compiled(d); a, b = a.splitlines(), b.splitlines()
            good = 'ok ' + REPLY.hex() if fits else 'trap: call stack exhausted'
            if a[1:2] != [good]: wrong.append(f'{calls_} calls: the interpreter gives {a[:3]}')
            # Compiled code that stops by itself doesn't say how much gas is left. The storage has to be as it was all the same.
            same = a == b if fits else status == 4 and b == ['module: ok', 'ended'] + a[3:]
            if not same: wrong.append(f'{calls_} calls: the engine gives status {status}, {b[:3]}, the interpreter {a[:3]}')
        return k, count, shape, wrong
    with cf.ThreadPoolExecutor(4) as pool: got = list(pool.map(tried, range(n)))
    shutil.rmtree(root); bad = [g for g in got if g[3]]
    for k, count, shape, wrong in bad[:10]: print(f'contract {k}, {count} calls fit, {shape}:', '; '.join(wrong)[:600])
    depths = sorted(g[1] for g in got)
    print(f'{n} contracts, twice each: from {depths[0]} to {depths[-1]} calls fit. {sum(g[2][1] > 0 for g in got)} with indirect calls, {sum(g[2][2] != "none" for g in got)} with a call of the host. Wrong: {len(bad)}')
    sys.exit(bool(bad))
if __name__ == '__main__': main()
