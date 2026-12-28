"""host.py WORK HOST INTERPRETER [N]: tests the host for compiled contracts (`host/`) against the interpreter, with program.py as
the compiled program. WORK has seq.txt, contracts/, drive/, probe.txt, probe.wasm and probe.err, as for sequences.py and chain.py.
The outcome, the gas left and the whole storage have to be the same. Then come programs that break the rules, and the limits.
N is how many of the drive's and the probe's calls to run, or all."""
import collections, itertools, multiprocessing as mp, os, random, shutil, struct, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.setrecursionlimit(20000)
import program as P
from sequences import call, job, jobs, parse, sized

TRAPS = {2: {'unreachable', 'integer divide by zero', 'integer overflow', 'out of bounds memory access', 'undefined element',
             'uninitialized element', 'indirect call type mismatch', 'invalid conversion to integer', 'out of bounds table access'},
         3: {'out of gas'}, 4: {'call stack exhausted'}}
MODULES = {}

def module(wasm):
    if wasm not in MODULES: MODULES[wasm] = P.Module(wasm)
    return MODULES[wasm]

def compare(jails, wasm, entry, data, gas, begin=None):
    """Runs a job in both. Gives None if they agree, or what differs, and then the interpreter's lines and the host's messages."""
    want = P.interpret(jails[0], data)
    def play(sock):
        p = P.Program(module(wasm), entry, gas if begin is None else begin, sock); return p.run(), p.gas, p.log
    status, got, (left, spare, log) = P.host(jails[1], data, play)
    a, b = list(want[1]), list(got)
    if 'ended' in b:
        i = b.index('ended')
        if left not in TRAPS or not a[i].startswith('trap: ') or a[i][6:] not in TRAPS[left]: return f'{left} {a[i][:80]}', want[1], log
        # The host tells the gas only if it was waiting for memory. Otherwise the program knows it.
        told = b[i + 1:i + 2] and b[i + 1].startswith('gas ')
        if a[i + 1:i + 2] != [b.pop(i + 1) if told else f'gas {spare}']: return f'gas {spare} {a[i + 1]}', want[1], log
        del a[i:i + 2], b[i]
    elif left != (0 if any(l.startswith('ok ') for l in b) else 3 if 'trap: out of gas' in b else 2):
        return f'the program exits with {left}', want[1], log
    if (want[0], a) != (status, b): return f'{[l[:80] for l in a[:4]]} {status} {[l[:80] for l in b[:4]]}', want[1], log
    return None, want[1], log

def sequence(a):
    """A call with all the gas, and then with exactly enough, one less, and some other limits."""
    jails, folder, line, cuts = a
    name, step, entry, args, before, after, want, chain = line.split(' ')[:8]
    wasm = open(f'{folder}/contracts/{name}.wasm', 'rb').read(); found = collections.Counter(); G = 10**15
    make = lambda gas: job(wasm, entry, [bytes.fromhex(x) for x in args.split(',')], parse(before), read_only=entry == 'query', answers=parse(chain), gas=gas)
    bad, lines, log = compare(jails, wasm, entry, make(G), G)
    found['all the gas', 'same' if not bad else 'DIFF'] += 1
    if bad: print('DIFF', name, step, entry, bad, flush=True); return found
    used = G - int(next(l for l in lines if l.startswith('gas '))[4:]); rng = random.Random(line)
    # Where a host call begins and ends the gas is known, so these limits end the run there.
    marks = [G - m[5] for m in log if m[0] in (3, 4)]
    limits = [(used, 'exactly enough'), (used - 1, 'one less')] + [(max(0, g - d), 'within a host call') for g in rng.sample(marks, min(cuts, len(marks))) for d in (0, 1)] \
        + [(rng.randrange(used + 1), 'any less') for _ in range(cuts)] if cuts else []
    for limit, kind in limits:
        bad, lines, _ = compare(jails, wasm, entry, make(limit), limit)
        if kind == 'exactly enough' and lines[2] != 'gas 0' or kind == 'one less' and lines[1].startswith('ok '): bad = bad or lines[1:3]
        found[kind, 'same' if not bad else 'DIFF'] += 1
        if bad: print('DIFF', name, step, entry, limit, bad, flush=True)
    return found

def probe(a):
    jails, folder, case, chain = a
    entry, m, want, gas = case; wasm = open(folder + '/probe.wasm', 'rb').read(); m = bytes.fromhex(m[1:]); G = 2**62
    args = [b'{}', m] if entry in ('query', 'migrate') else [b'{}', b'{}', m]
    bad, _, _ = compare(jails, wasm, entry, jobs(wasm, [call(entry, args, 2**62, G), b'\3'], {}, answers=chain, pages=1000, priced=True), G)
    if bad: print('DIFF', entry, m[:60], bad, flush=True)
    return collections.Counter({('probe ' + entry, 'DIFF' if bad else 'same'): 1})

# ---- Small modules

def leb(n):
    out = b''
    while True:
        x = n & 127; n >>= 7
        if not n: return out + bytes([x])
        out += bytes([x | 128])

def sleb(n):
    out = b''
    while True:
        x = n & 127; n >>= 7
        if n == (-1 if x & 64 else 0): return out + bytes([x])
        out += bytes([x | 128])

const = lambda n: b'\x41' + sleb(n)
vec = lambda items: leb(len(items)) + b''.join(items)
name = lambda s: leb(len(s)) + s.encode()
section = lambda id, b: bytes([id]) + leb(len(b)) + b

def build(imports, functions, globals=(), data=(), start=None):
    """imports: (name, params, result), functions: (export, params, result, locals, code). All types are i32."""
    types = sorted({(p, r) for _, p, r, *_ in [*imports, *functions]}); kind = lambda p, r: leb(types.index((p, r)))
    return (b'\0asm\1\0\0\0' + section(1, vec([b'\x60' + vec([b'\x7f'] * p) + vec([b'\x7f'] * r) for p, r in types]))
        + section(2, vec([name('env') + name(n) + b'\0' + kind(p, r) for n, p, r in imports]))
        + section(3, vec([kind(p, r) for _, p, r, *_ in functions])) + section(5, b'\1\0\2')
        + section(6, vec([b'\x7f\1' + const(v) + b'\x0b' for v in globals]))
        + section(7, vec([name(f[0]) + b'\0' + leb(len(imports) + i) for i, f in enumerate(functions)]))
        + (section(8, leb(start)) if start is not None else b'')
        + section(10, vec([(lambda b: leb(len(b)) + b)((vec([leb(f[3]) + b'\x7f']) if f[3] else b'\0') + f[4] + b'\x0b') for f in functions]))
        + section(11, vec([b'\0' + const(at) + b'\x0b' + leb(len(d)) + d for at, d in data])))

region = lambda at, room, size: struct.pack('<3I', at, room, size)
get, put, gget, gput = (lambda op: lambda i: bytes([op, i]))(0x20), (lambda op: lambda i: bytes([op, i]))(0x21), (lambda i: bytes([0x23, i])), (lambda i: bytes([0x24, i]))
add, store32 = b'\x6a', lambda at: b'\x36\2' + leb(at)
# Makes a region of $0 bytes at the end of the heap, global 0.
BUMP = (gget(0) + put(1) + gget(0) + const(12) + add + get(0) + add + gput(0) + get(1) + get(1) + const(12) + add + store32(0)
        + get(1) + get(0) + store32(4) + get(1) + const(0) + store32(8))
FREE = ('deallocate', 1, 0, 0, b'')
KEYS = [(16, region(100, 3, 3)), (32, region(103, 3, 3)), (48, region(0, 0, 0)), (100, b'abcabd')]

def nested(depth):
    """`allocate` reads the storage too, as long as global 1 isn't 0, so that is `depth` calls within each other."""
    alloc = BUMP + gget(1) + b'\x04\x40' + gget(1) + const(-1) + add + gput(1) + const(16) + b'\x10\0\x1a' + b'\x0b' + get(1)
    return build([('db_read', 1, 1)], [('allocate', 1, 1, 1, alloc), FREE, ('run', 1, 1, 0, const(depth) + gput(1) + const(16) + b'\x10\0')], (1024, 0), KEYS)

def one_call(host, params, result, args, more=b''):
    """The entry point calls one host function, and gives its argument, or `more`."""
    code = b''.join(map(const, args)) + b'\x10\0' + (b'\x1a' if result else b'') + more + get(0)
    return build([(host, params, result)], [('allocate', 1, 1, 1, BUMP + get(1)), FREE, ('run', 1, 1, 0, code)], (1024,), KEYS)

def small(jails):
    ok, G, held = True, 10**12, {b'abc': b'value of abc', b'abd': b'', b'b': b'2'}
    def check(what, wasm, entry='run', args=(b'x',), store=held, sweep=False, **k):
        nonlocal ok
        make = lambda gas: jobs(wasm, [call(entry, list(args), 2**40, gas), b'\3'], store, answers={b'abc': b'answer'}, priced=True, **k)
        bad, lines, log = compare(jails, wasm, entry, make(G), G); n = 1
        if sweep and not bad:
            used = G - int(next(l for l in lines if l.startswith('gas '))[4:]); marks = {G - m[5] for m in log if m[0] in (3, 4)} | {used}
            for limit in sorted({x for g in marks for d in (0, 1, 18000, 18001, 200000) for x in (g - d, g + d) if 0 <= x <= used}):
                bad = bad or compare(jails, wasm, entry, make(limit), limit)[0]; n += 1
        ok &= not bad; print('FAIL' if bad else 'pass', what, bad or f'({n} runs, {lines[1][:60]})', flush=True)
    for depth in (0, 1, 2, 7, 25): check(f'{depth} calls of db_read from allocate', nested(depth), sweep=depth < 8)
    for host, params, result, args in [('db_read', 1, 1, [16]), ('db_read', 1, 1, [32]), ('db_write', 2, 0, [16, 32]), ('db_remove', 1, 0, [16]), ('debug', 1, 0, [16]),
            ('query_chain', 1, 1, [16]), ('db_scan', 3, 1, [0, 0, 1]), ('db_scan', 3, 1, [16, 32, 2]), ('addr_validate', 1, 1, [16]),
            ('addr_canonicalize', 2, 1, [16, 32]), ('addr_humanize', 2, 1, [16, 32]), ('abort', 1, 0, [16])]:
        check(f'{host} {args}', one_call(host, params, result, args), sweep=True)
        check(f'{host} {args} in a query', one_call(host, params, result, args), read_only=True)
    for what, bytes_ in [('data at 0', region(0, 3, 3)), ('more data than room', region(100, 2, 3)), ('data past the memory', region(131070, 3, 3)),
            ('data that ends with the memory', region(131069, 3, 3)), ('no data, past the memory', region(131073, 0, 0)), ('no data, at the end of the memory', region(131072, 0, 0)),
            ('data past 4 GiB', region(2**32 - 2, 3, 3)), ('a key over the limit', region(100, 70000, 65537)), ('a key at the limit', region(100, 70000, 65536))]:
        for host, params, args in [('db_read', 1, [64]), ('db_write', 2, [64, 16]), ('db_write', 2, [16, 64]), ('db_remove', 1, [64]), ('db_scan', 3, [64, 0, 1])]:
            wasm = one_call(host, params, int(host in ('db_read', 'db_scan')), args); check(f'{host} {args}: {what}', patched(wasm, bytes_))
    for at in (131061, 131060, 2**31 - 1, -1, -12): check(f'db_remove of a region at {at}', one_call('db_remove', 1, 0, [at]))
    check('a query without an answer', one_call('query_chain', 1, 1, [32]))
    check('no allocate', build([('db_read', 1, 1)], [FREE, ('run', 0, 1, 0, const(16) + b'\x10\0')], (), KEYS), args=())
    check('no deallocate', build([('db_read', 1, 1)], [('run', 0, 1, 0, const(16))], (), KEYS), args=())
    check('another type', build([('db_read', 1, 1)], [('allocate', 1, 1, 1, BUMP + get(1)), FREE, ('run', 2, 1, 0, get(0))], (1024,), KEYS))
    check('allocate gives 0', build([('db_read', 1, 1)], [('allocate', 1, 1, 0, const(0)), FREE, ('run', 1, 1, 0, get(0))], (), KEYS))
    check('no argument', build([('db_read', 1, 1)], [('allocate', 1, 1, 1, BUMP + get(1)), FREE, ('run', 0, 1, 0, const(16))], (1024,), KEYS), args=())
    check('three arguments', build([('db_read', 1, 1)], [('allocate', 1, 1, 1, BUMP + get(1)), FREE, ('run', 3, 1, 0, get(2))], (1024,), KEYS), args=(b'a', b'', b'ccc'))
    return ok

def patched(wasm, bytes_):
    """The module with one more region, at 64."""
    i = len(wasm) - len(section(11, vec([b'\0' + const(a) + b'\x0b' + leb(len(d)) + d for a, d in KEYS])))
    return wasm[:i] + section(11, vec([b'\0' + const(a) + b'\x0b' + leb(len(d)) + d for a, d in [*KEYS, (64, bytes_)]]))

# ---- Programs that break the rules

words = lambda *w: struct.pack('<6Q', *w, *[0] * (6 - len(w)))
BEGIN = lambda gas: words(255, 0, 0, 0, 0, gas)
PLAIN = one_call('db_read', 1, 1, [16])

class Fake:
    """Sends just what it is told to."""
    def __init__(f, sock): f.sock, f.memory = sock, bytearray(1 << 17)
    def send(f, b):
        try: f.sock.sendall(b); return True
        except OSError: return False
    def recv(f, n=48):
        b = b''
        while len(b) < n:
            try: c = f.sock.recv(n - len(b))
            except OSError: return None
            if not c: return None
            b += c
        return b
    def hear(f):
        """The next message, with the takes answered and the puts done."""
        while True:
            m = f.recv()
            if m is None: return None
            w = struct.unpack('<6Q', m)
            if w[0] == 1: f.send(bytes(f.memory[w[1]:w[1] + w[2]]))
            elif w[0] == 2:
                d = f.recv(w[2])
                if d is None: return None
                f.memory[w[1]:w[1] + w[2]] = d
            else: return w

def broken(jails):
    ok, G, WRONG = True, 10**12, 'error: the program broke the rules'
    def check(what, want, play, store={b'abc': b'v'}, fuel=1000, args=(b'x',), **k):
        nonlocal ok
        data = jobs(PLAIN, [call('run', list(args), fuel, G), b'\3'], store, priced=True, **k)
        status, lines, _ = P.host(jails[1], data, lambda s: play(Fake(s)), 120)
        i = 1 if len(lines) > 1 else 0
        good = status == 0 and lines[0] == 'module: ok' and lines[i] == want and lines[-1] == 'ok'
        ok &= good; print('pass' if good else 'FAIL', what, '' if good else (status, [l[:90] for l in lines[:5]]), flush=True)
    def opened(f):
        """Begins, and gives the argument a region at 64."""
        f.memory[64:76] = region(200, 100, 0); f.memory[16:28] = region(100, 3, 3); f.memory[100:103] = b'abc'
        f.send(BEGIN(G)); w = f.hear(); f.send(words(0, 64, 0, 0, 0, w[5])); return f.hear()
    check('it is gone at once', 'ended', lambda f: None)
    check('it is gone after it began', 'ended', lambda f: f.send(BEGIN(G)))
    check('it is gone in the middle of a message', 'ended', lambda f: f.send(BEGIN(G)[:20]))
    check('it begins with something else', WRONG, lambda f: (f.send(words(7, 16, 0, 0, 0, G)), f.recv()))
    check('it returns before anything was called', WRONG, lambda f: (f.send(words(0, 1, 0, 0, 0, G)), f.recv()))
    check('it begins twice', WRONG, lambda f: (f.send(BEGIN(G)), f.recv(), f.send(BEGIN(G)), f.recv()))
    check('its gas grows', WRONG, lambda f: (f.send(BEGIN(G)), f.recv(), f.send(words(0, 64, 0, 0, 0, G + 1)), f.recv()))
    check('it begins with too much gas, and keeps it', WRONG, lambda f: (f.send(BEGIN(2**64 - 1)), f.recv(), f.send(words(0, 64, 0, 0, 0, 2**64 - 1)), f.recv()))
    for id in (25, 100, 254, 256, 263, 2**32 + 7, 2**64 - 1):
        check(f'host function {id}', WRONG, lambda f: (opened(f), f.send(words(id, 16, 16, 16, 0, 1000)), f.recv()))
    check('host function 12', 'trap: host function not done yet', lambda f: (opened(f), f.send(words(12, 16, 0, 0, 0, 10**6)), f.recv()))
    check('host function 6 gives 0', 'ended', lambda f: (opened(f), f.send(words(6, 16, 0, 0, 0, 10**6)), f.recv()))
    check('it is gone while the host waits for memory', 'ended', lambda f: (opened(f), f.send(words(7, 16, 0, 0, 0, 10**6)), f.recv()))
    check('it sends too little memory', 'ended', lambda f: (opened(f), f.send(words(7, 16, 0, 0, 0, 10**6)), f.recv(), f.send(b'1234567')))
    check('the high half of a pointer does not matter', 'ended', lambda f: (opened(f), f.send(words(7, 2**32 + 16, 0, 0, 0, 10**6)), f.recv(), f.send(region(100, 3, 3)), f.recv()))
    check('allocate gives 0', 'trap: refused by the host', lambda f: (f.send(BEGIN(G)), f.hear(), f.send(words(0, 2**32, 0, 0, 0, G)), f.recv()))
    def full(f):
        f.memory[64:76] = region(200, 0, 0); f.send(BEGIN(G)); f.hear(); f.send(words(0, 64, 0, 0, 0, G)); f.hear()
    check('a region without room for the argument', 'trap: refused by the host', full)
    def endless(f):
        opened(f)
        while f.send(words(17, 1, 0, 0, 0, 0)) and f.recv(): pass
    check('its gas is gone in db_next', 'trap: out of gas', endless)
    def prints(f):
        opened(f); n = 0
        while f.send(words(2, 1, 0, 0, 0, 1000)) and (w := f.hear()) and w[0] == 4: n += 1
        f.count = n
    check('it calls a host function for ever', 'trap: out of fuel', prints)
    def takes(f):
        opened(f); gas = 10**11
        while f.send(words(11, 16, 0, 0, 0, gas)) and (w := f.hear()) and w[0] == 4: gas = w[5]
    check('it calls debug for ever', 'trap: out of fuel', takes)
    depth = []
    def nests(f, id=7):
        opened(f); n = 0; gas = 10**11
        while f.send(words(id, 16, 0, 0, 0, gas)) and (w := f.hear()) and w[0] == 3: n += 1; gas = w[5]
        depth.append(n)
    check('allocate calls db_read for ever', 'trap: call stack exhausted', nests, fuel=10**6)
    print('  so deep:', depth[-1]); ok &= depth[-1] == 1999
    check('and holds large values', 'trap: call stack exhausted', lambda f: nests(f, 13), fuel=10**6, answers={b'abc': bytes(20 << 20)})
    print('  so deep:', depth[-1]); ok &= depth[-1] == 12
    def writes(f):
        opened(f); f.memory[32:44] = region(1000, 1 << 16, 1 << 16); n = 0; gas = G - 10**9
        while f.send(words(8, 16, 32, 0, 0, gas)) and (w := f.hear()) and w[0] == 4: n += 1; gas = w[5]
        depth.append(n)
    check('it writes for ever', 'trap: refused by the host', writes, fuel=10**6)
    print('  so often:', depth[-1]); ok &= depth[-1] == (1 << 28) // (65536 + 3 + 64)
    check('a value that no program takes', 'ended', lambda f: (opened(f), f.send(words(7, 16, 0, 0, 0, 10**11)), f.recv(), f.send(region(100, 3, 3)), f.recv(), f.send(b'abc'), f.recv(48)), store={b'abc': bytes(1 << 17)})
    return ok

def chaos(a):
    """Any numbers, mostly near what is right. The host may end the run as it likes, but has to end, with its output whole."""
    jails, seed = a; rng = random.Random(seed); G = 10**12
    def play(sock):
        f = Fake(sock); gas = G; f.memory = bytearray(rng.randbytes(1 << 16))
        for p in range(0, 4096, 16): f.memory[p:p + 12] = region(rng.choice([rng.randrange(1, 1 << 16), 0, 2**32 - 5]), rng.choice([100, 5, 2**31]), rng.randrange(40))
        odd = lambda: rng.choice([0, 1, 2**32 - 1, 2**64 - 1, rng.getrandbits(64), 16 * rng.randrange(256)])
        f.send(BEGIN(rng.choice([G, 0, 2**64 - 1, G - 1])) if rng.random() < .97 else rng.randbytes(48))
        for _ in range(rng.randrange(1, 200)):
            m = f.recv()
            if m is None: return 'over'
            w = struct.unpack('<6Q', m); kind = w[0]
            assert kind in (1, 2, 3, 4, 5, 6), w
            if kind == 1:
                assert 0 < w[2] < 1 << 32
                d = bytes(f.memory[w[1]:w[1] + w[2]]); d += bytes(min(w[2] - len(d), 1 << 20))
                f.send(d if rng.random() < .97 else rng.randbytes(len(d))); continue
            if kind == 2: d = f.recv(w[2]); f.memory[w[1]:w[1] + w[2]] = d[:max(0, len(f.memory) - w[1])] if d else b''; continue
            if kind in (3, 4): assert w[5] <= gas or gas == G; gas = w[5]
            if kind in (5, 6): assert f.recv() is None; return 'refused'
            gas = max(0, gas - rng.randrange(1000)) if rng.random() < .98 else odd()
            if rng.random() < .35: f.send(words(0, 16 * rng.randrange(1, 256) if rng.random() < .95 else odd(), 0, 0, 0, gas))
            else: f.send(words(rng.randrange(25) if rng.random() < .98 else odd(), *[16 * rng.randrange(256) if rng.random() < .8 else odd() for _ in range(4)], gas))
        return 'left'
    data = jobs(PLAIN, [b'\3', call('run', [b'x'] * rng.randrange(4), rng.choice([0, 3, 1000]), G), b'\3'], {b'a': b'1', b'b': b''}, read_only=rng.random() < .3, priced=True)
    status, lines, how = P.host(jails[1], data, play, 60)
    good = status == 0 and lines[0] == 'module: ok' and (lines[-1] == 'ok' or lines[-1].startswith('query ')) and not any(l.startswith('stderr') for l in lines)
    if not good: print('BAD', seed, status, [l[:80] for l in lines], how, flush=True)
    return collections.Counter({('any messages', ('same' if good else 'DIFF')): 1})

def odd_jobs(jails):
    """Jobs that the host refuses, or that have nothing to run."""
    ok = True; run = call('run', [b'x'], 100, 10**9)
    def check(what, want, data):
        nonlocal ok
        status, lines, _ = P.host(jails[1], data, lambda s: None)
        good = (status, lines) == (0, want); ok &= good; print('pass' if good else 'FAIL', what, '' if good else (status, lines))
    make = lambda calls, wasm=PLAIN, **k: jobs(wasm, calls, {}, priced=True, **k)
    check('no job', ['error: not a job'], b'')
    check('a job cut short', ['error: bad job'], make([run])[:50])
    check('no module', P.interpret(jails[0], make([run], b'xx'))[1], make([run], b'xx'))
    check('a call cut short', ['module: ok', 'error: bad job'], make([run])[:-3])
    check('nothing to run', P.interpret(jails[0], make([b'\3']))[1], make([b'\3']))
    check('no such function', P.interpret(jails[0], make([call('no', [], 100, 10**9), b'\3']))[1], make([call('no', [], 100, 10**9), b'\3']))
    check('four arguments', ['module: ok', 'error: bad job'], make([call('run', [b''] * 4, 100, 10**9)]))
    check('a call of another kind', ['module: ok', 'error: bad job'], make([b'\1']))
    check('a start function', ['module: error: a start function'], make([run], build([('db_read', 1, 1)], [('run', 0, 0, 0, b'')], start=1)))
    check('two calls', ['module: ok', 'ended', 'error: bad job'], make([run, run]))
    return ok

def tally(pool, f, items, total):
    for c in pool.imap_unordered(f, items, 4): total.update(c)

if __name__ == '__main__':
    folder, runner, interpreter = map(os.path.abspath, sys.argv[1:4]); most = int(sys.argv[4]) if len(sys.argv) > 4 else 10**9
    jails = P.prison(interpreter), P.prison(runner); total = collections.Counter(); ok = True
    ok &= odd_jobs(jails); ok &= small(jails); ok &= broken(jails)
    cases = [l.split() for l in open(folder + '/probe.txt')]; chains = [parse(l.strip()) for l in open(folder + '/probe.err')]
    with mp.Pool(8) as pool:
        tally(pool, chaos, ((jails, s) for s in range(min(4000, most * 4))), total)
        tally(pool, sequence, ((jails, folder, l, 12) for l in open(folder + '/seq.txt').read().splitlines()), total)
        tally(pool, sequence, ((jails, folder + '/drive', l, 1) for l in open(folder + '/drive/seq.txt').read().splitlines()[:most]), total)
        tally(pool, probe, ((jails, folder, c, chains[i // 500]) for i, c in list(enumerate(cases))[:most]), total)
    for j in jails: shutil.rmtree(j)
    for k, n in sorted(total.items()): print(n, *k)
    ok &= not any(k[1] == 'DIFF' for k in total); print('all as expected' if ok else 'NOT ALL AS EXPECTED'); sys.exit(not ok)
