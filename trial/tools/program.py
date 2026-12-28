"""program.py: plays a program that `wasmc` compiled, for testing the host (`host/`) without one. It runs a module's integer
code slowly in Python, with cosmwasm-vm's gas, and takes its host functions to the host over a socket, in the messages of
compiler/wasmc/specs/Messages.antt. Its trap in a contract's own code ends it as the program would end."""
import os, shutil, socket, struct, subprocess, tempfile

HOSTS = dict(print=1, print_i32=2, print_i64=3, input_len=4, input_read=5, db_read=7, db_write=8, db_remove=9, addr_validate=10, debug=11,
             db_scan=16, db_next=17, db_next_key=18, db_next_value=19, query_chain=13, addr_canonicalize=14, addr_humanize=15,
             secp256k1_verify=20, secp256k1_recover_pubkey=21, secp256r1_verify=22, secp256r1_recover_pubkey=23, ed25519_verify=24, ed25519_batch_verify=25)
M32, M64 = 2**32 - 1, 2**64 - 1
CONTROL = {3, 4, 5, 11, 12, 13, 14, 15, 16, 17}

class Exit(Exception):
    """The program exits with this status: 2 trap, 3 out of gas, 4 too deep, 6 the host broke the rules."""

class Module:
    def __init__(m, b):
        m.b, m.p = b, 8
        m.types, m.imports, m.funcs, m.exports, m.globals, m.elems, m.datas, m.pages, m.most, m.table = [], [], [], {}, [], [], [], 0, 65536, 0
        kinds, bodies = [], []
        while m.p < len(b):
            id = m.byte(); size = m.u(); end = m.p + size
            if id == 1:
                for _ in range(m.u()): m.byte(); m.types.append((m.take(m.u()), m.take(m.u())))
            elif id == 2:
                for _ in range(m.u()):
                    mod, field, kind = m.take(m.u()), m.take(m.u()), m.byte()
                    assert kind == 0, 'only functions are imported'
                    m.imports.append((HOSTS.get(field.decode(), 12), m.types[m.u()]))
            elif id == 3: kinds = [m.u() for _ in range(m.u())]
            elif id == 4:
                m.u(); m.byte(); m.table = m.limits()[0]
            elif id == 5: m.u(); m.pages, m.most = m.limits()
            elif id == 6:
                for _ in range(m.u()): m.byte(); m.byte(); m.globals.append(m.init())
            elif id == 7:
                for _ in range(m.u()): name = m.take(m.u()).decode(); kind = m.byte(); i = m.u(); m.exports[name] = (kind, i)
            elif id == 9:
                for _ in range(m.u()):
                    assert m.u() == 0; m.elems.append((m.init(), [m.u() for _ in range(m.u())]))
            elif id == 10:
                for _ in range(m.u()): size = m.u(); at = m.p; bodies.append((at, at + size)); m.p = at + size
            elif id == 11:
                for _ in range(m.u()):
                    assert m.u() == 0; m.datas.append((m.init(), m.take(m.u())))
            m.p = end
        m.funcs = [[m.types[t], span, None] for t, span in zip(kinds, bodies)]
    def byte(m): m.p += 1; return m.b[m.p - 1]
    def take(m, n): m.p += n; return m.b[m.p - n:m.p]
    def u(m):
        v = s = 0
        while True:
            x = m.byte(); v |= (x & 127) << s; s += 7
            if x < 128: return v
    def s(m):
        v = s = 0
        while True:
            x = m.byte(); v |= (x & 127) << s; s += 7
            if x < 128: return v - (1 << s) if x & 64 else v
    def limits(m): f = m.u(); lo = m.u(); return lo, m.u() if f & 1 else 65536
    def init(m):
        op = m.byte(); v = m.s() if op in (0x41, 0x42) else m.globals[m.u()]; assert m.byte() == 11; return v & (M32 if op == 0x41 else M64)
    def body(m, f):
        """The code of a function as (op, a, b, cost), where a branch knows where it goes."""
        if f[2]: return f[2]
        (params, results), (at, end), _ = f; m.p = at; count = 0
        for _ in range(m.u()): count += m.u(); m.byte()
        code, opened, owed = [], [('func', None, len(results))], 0
        while m.p < end:
            op, a, b = m.byte(), None, None
            if op in (2, 3, 4):
                t = m.s(); ins, outs = (0, 0) if t == -64 else (0, 1) if t < 0 else tuple(map(len, m.types[t]))
                a = [None, None, ins, outs]; opened.append((op, len(code), a))
            elif op == 5: code[opened[-1][1]][1][1] = len(code) + 1; a = opened[-1][2]
            elif op == 11:
                kind, i, x = opened.pop()
                if kind == 'func': a = True
                else:
                    x[0] = len(code) + 1
                    if x[1] is None: x[1] = len(code)
            elif op in (12, 13): a = m.u()
            elif op == 14: a = [m.u() for _ in range(m.u() + 1)]
            elif op in (16, 32, 33, 34, 35, 36): a = m.u()
            elif op == 17: a = m.u(); m.u()
            elif 0x28 <= op <= 0x3e: m.u(); a = m.u()
            elif op in (0x3f, 0x40): m.byte()
            elif op == 0x41: a = m.s() & M32
            elif op == 0x42: a = m.s() & M64
            elif op == 0x43: a = struct.unpack('<I', m.take(4))[0]; op = 0x41
            elif op == 0x44: a = struct.unpack('<Q', m.take(8))[0]; op = 0x42
            elif op == 0xfc: op = 0xfc00 + m.u(); [m.u() for _ in range({0xfc0a: 2, 0xfc0b: 1}.get(op, 0))]
            cost = 0
            if op in CONTROL: cost = owed + 1610; owed = 0
            else: owed += 115
            if not code and count > 29: cost += 115 * (count - 29)
            code.append([op, a, b, cost])
        f[2] = (code, count, len(params), len(results)); return f[2]

def signed(x, n): return x - (1 << n) if x >> (n - 1) else x
LOADS = {0x28: (4, 0, 0), 0x29: (8, 0, 0), 0x2a: (4, 0, 0), 0x2b: (8, 0, 0), 0x2c: (1, 8, 32), 0x2d: (1, 0, 0), 0x2e: (2, 16, 32), 0x2f: (2, 0, 0), 0x30: (1, 8, 64),
         0x31: (1, 0, 0), 0x32: (2, 16, 64), 0x33: (2, 0, 0), 0x34: (4, 32, 64), 0x35: (4, 0, 0)}
STORES = {0x36: 4, 0x37: 8, 0x38: 4, 0x39: 8, 0x3a: 1, 0x3b: 2, 0x3c: 1, 0x3d: 2, 0x3e: 4}

def divide(a, b, n, by_sign, rest):
    if b == 0: raise Exit(2)
    if by_sign:
        x, y = signed(a, n), signed(b, n)
        if x == -(1 << (n - 1)) and y == -1 and not rest: raise Exit(2)
        q = abs(x) // abs(y); q = -q if (x < 0) != (y < 0) else q
        return (x - q * y if rest else q) & ((1 << n) - 1)
    return a % b if rest else a // b

def binary(k, a, b, n):
    m = (1 << n) - 1
    if k == 0: return (a + b) & m
    if k == 1: return (a - b) & m
    if k == 2: return a * b & m
    if k in (3, 4, 5, 6): return divide(a, b, n, k in (3, 5), k > 4)
    if k == 7: return a & b
    if k == 8: return a | b
    if k == 9: return a ^ b
    c = b % n
    if k == 10: return a << c & m
    if k == 11: return (signed(a, n) >> c) & m
    if k == 12: return a >> c
    if k == 14: c = (n - c) % n
    return (a << c | a >> (n - c)) & m

def compare(k, a, b, n):
    if k in (2, 4, 6, 8): a, b = signed(a, n), signed(b, n)
    return int((a == b, a != b, a < b, a < b, a > b, a > b, a <= b, a <= b, a >= b, a >= b)[k])

class Program:
    """Takes the host's messages over `sock`, and answers them. `tell` may change what it sends, to misbehave."""
    def __init__(p, wasm, entry, gas, sock, tell=None):
        m = p.m = wasm if isinstance(wasm, Module) else Module(wasm)
        p.mem = bytearray(m.pages << 16); p.globals = list(m.globals); p.gas, p.sock, p.depth, p.tell = gas, sock, 0, tell
        p.log = []
        p.table = [None] * m.table
        for at, items in m.elems: p.table[at:at + len(items)] = items
        for at, d in m.datas: p.mem[at:at + len(d)] = d
        p.callable = [m.exports.get(n, (0, None))[1] for n in ('allocate', entry, 'deallocate')]
    def pay(p, n):
        if p.gas < n: p.gas = 0; raise Exit(3)
        p.gas -= n
    def recv(p, n):
        # Not all at once: with a time limit, Python doesn't wait for all of it, even with MSG_WAITALL.
        b = bytearray()
        while len(b) < n:
            got = p.sock.recv(n - len(b))
            if not got: raise Exit(6)
            b += got
        return bytes(b)
    def send(p, b):
        try: p.sock.sendall(p.tell(b) if p.tell else b)
        except OSError: raise Exit(6)
    def inside(p, at, n):
        if at + n > len(p.mem): raise Exit(2)
    def listen(p, *words):
        """Says this, and does what the host asks until it gives."""
        p.send(struct.pack('<6Q', *words, *[0] * (5 - len(words)), p.gas))
        for _ in range(64):
            kind, a, b, c, d, gas = struct.unpack('<6Q', p.recv(48)); p.log.append((kind, a, b, c, d, gas))
            if kind == 1:
                p.inside(a, b)
                if b: p.send(bytes(p.mem[a:a + b]))
            elif kind == 2: p.inside(a, b); p.mem[a:a + b] = p.recv(b)
            elif kind == 3:
                if gas > p.gas or a > 2 or p.callable[a] is None: raise Exit(6)
                p.gas = gas; f = p.callable[a]
                r = p.call(f, [b, c, d][:len(p.m.funcs[f - len(p.m.imports)][0][0])])
                p.send(struct.pack('<6Q', 0, r[0] if r else 0, 0, 0, 0, p.gas))
            elif kind == 4:
                if gas > p.gas: raise Exit(6)
                p.gas = gas; return a
            elif kind == 5: raise Exit(2)
            elif kind == 6: raise Exit(3)
            else: raise Exit(6)
        raise Exit(6)
    def run(p):
        """The exit status."""
        try: p.listen(255); return 0
        except Exit as e: return e.args[0]
    def call(p, f, args):
        m = p.m
        if f < len(m.imports):
            id, (params, results) = m.imports[f]
            r = p.listen(id, *args); return [r] if results else []
        code, count, params, results = m.body(m.funcs[f - len(m.imports)])
        p.depth += 1
        if p.depth > 180: raise Exit(4)
        local, st, labels, pc, mem = args + [0] * count, [], [(len(code), 0, results)], 0, p.mem
        while True:
            op, a, b, cost = code[pc]; pc += 1
            if cost: p.pay(cost)
            if op == 0x20: st.append(local[a])
            elif op == 0x41 or op == 0x42: st.append(a)
            elif op == 0x21: local[a] = st.pop()
            elif op == 0x22: local[a] = st[-1]
            elif op in LOADS:
                n, sign, wide = LOADS[op]; at = st.pop() + a; p.inside(at, n)
                v = int.from_bytes(mem[at:at + n], 'little'); st.append(signed(v, sign) & ((1 << wide) - 1) if sign else v)
            elif op in STORES:
                n = STORES[op]; v = st.pop(); at = st.pop() + a; p.inside(at, n); mem[at:at + n] = (v & ((1 << 8 * n) - 1)).to_bytes(n, 'little')
            elif 0x6a <= op <= 0x78: b = st.pop(); st[-1] = binary(op - 0x6a, st[-1], b, 32)
            elif 0x7c <= op <= 0x8a: b = st.pop(); st[-1] = binary(op - 0x7c, st[-1], b, 64)
            elif 0x46 <= op <= 0x4f: b = st.pop(); st[-1] = compare(op - 0x46, st[-1], b, 32)
            elif 0x51 <= op <= 0x5a: b = st.pop(); st[-1] = compare(op - 0x51, st[-1], b, 64)
            elif op in (0x45, 0x50): st[-1] = int(st[-1] == 0)
            elif op in (12, 13, 14):
                if op == 13 and st.pop() == 0: continue
                if op == 14: i = st.pop(); a = a[min(i, len(a) - 1)]
                if a == len(labels) - 1: break
                if a: del labels[-a:]
                to, height, arity = labels[-1]; keep = st[len(st) - arity:]; del st[height:]; st += keep; pc = to
                if code[to - 1][0] != 3: labels.pop()
            elif op in (2, 3, 4):
                if op == 4 and st.pop() == 0:
                    if a[1] == a[0] - 1: pc = a[0]; continue
                    pc = a[1]
                labels.append((pc if op == 3 else a[0], len(st) - a[2], a[2] if op == 3 else a[3]))
            elif op == 5: labels.pop(); pc = a[0]
            elif op == 11:
                if a: break
                labels.pop()
            elif op == 15: break
            elif op == 16 or op == 17:
                if op == 17:
                    i = st.pop(); t = m.types[a]
                    if i >= len(p.table) or p.table[i] is None: raise Exit(2)
                    a = p.table[i]
                    if (m.imports[a][1] if a < len(m.imports) else m.funcs[a - len(m.imports)][0]) != t: raise Exit(2)
                n = len((m.imports[a][1] if a < len(m.imports) else m.funcs[a - len(m.imports)][0])[0])
                some = st[len(st) - n:]; del st[len(st) - n:]; st += p.call(a, some)
            elif op == 0x1a: st.pop()
            elif op == 0x1b:
                c = st.pop(); b = st.pop()
                if not c: st[-1] = b
            elif op == 0x23: st.append(p.globals[a])
            elif op == 0x24: p.globals[a] = st.pop()
            elif op == 0x3f: st.append(len(mem) >> 16)
            elif op == 0x40:
                n, old = st.pop(), len(mem) >> 16
                if old + n <= min(m.most, 512): mem.extend(bytes(n << 16)); st.append(old)
                else: st.append(M32)
            elif op == 0xa7: st[-1] &= M32
            elif op == 0xac: st[-1] = signed(st[-1], 32) & M64
            elif op in (0xad, 0xbc, 0xbd, 0xbe, 0xbf, 1): pass
            elif op == 0x67: st[-1] = 32 - st[-1].bit_length()
            elif op == 0x79: st[-1] = 64 - st[-1].bit_length()
            elif op in (0x68, 0x7a): st[-1] = (st[-1] & -st[-1]).bit_length() - 1 if st[-1] else 32 if op == 0x68 else 64
            elif op in (0x69, 0x7b): st[-1] = bin(st[-1]).count('1')
            elif op == 0xc0: st[-1] = signed(st[-1] & 255, 8) & M32
            elif op == 0xc1: st[-1] = signed(st[-1] & 65535, 16) & M32
            elif op == 0xc2: st[-1] = signed(st[-1] & 255, 8) & M64
            elif op == 0xc3: st[-1] = signed(st[-1] & 65535, 16) & M64
            elif op == 0xc4: st[-1] = signed(st[-1] & M32, 32) & M64
            elif op == 0xfc0a:
                n, s, d = st.pop(), st.pop(), st.pop(); p.inside(d, n); p.inside(s, n); mem[d:d + n] = mem[s:s + n]
            elif op == 0xfc0b:
                n, v, d = st.pop(), st.pop(), st.pop(); p.inside(d, n); mem[d:d + n] = bytes([v & 255]) * n
            elif op == 0: raise Exit(2)
            else: raise NotImplementedError(f'instruction {op:#x}')
        p.depth -= 1
        return st[len(st) - results:] if results else []

def prison(runner):
    jail = tempfile.mkdtemp(); shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755); return jail

def interpret(jail, job):
    p = subprocess.run(['unshare', '-Urnpf', '--root=' + jail, '/run'], input=job, capture_output=True, timeout=300)
    return p.returncode, p.stdout.decode().splitlines()

def host(jail, job, play, limit=300):
    """Runs the host on the job, with `play(sock)` as its program. Gives its status and output, and what play gave.
    It uses descriptor 3, so only one at a time in a process."""
    ours, theirs = socket.socketpair(); ours.settimeout(limit)
    kept = os.dup(3) if os.path.exists('/proc/self/fd/3') and theirs.fileno() != 3 and ours.fileno() != 3 else None
    if ours.fileno() == 3: ours = socket.socket(fileno=os.dup(ours.detach())); ours.settimeout(limit)
    os.dup2(theirs.fileno(), 3, inheritable=True)
    p = subprocess.Popen(['unshare', '-Urnpf', '--kill-child', '--root=' + jail, '/run'], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, pass_fds=(3,))
    if theirs.fileno() != 3: theirs.close(); os.close(3)
    else: theirs.close()
    if kept is not None: os.dup2(kept, 3); os.close(kept)
    try:
        try: p.stdin.write(job)
        except BrokenPipeError: pass
        try: p.stdin.close()
        except BrokenPipeError: pass
        gave = play(ours); ours.close()
        out = p.stdout.read(); err = p.stderr.read()
        return p.wait(limit), out.decode().splitlines() + [f'stderr: {l}' for l in err.decode(errors='replace').splitlines()], gave
    finally:
        p.kill(); p.wait(); p.stdout.close(); p.stderr.close()
