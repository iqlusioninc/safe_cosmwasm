"""official.py COMPILER INTERPRETER DIR SUITE WASM-TOOLS [NAME..]: the assertions of WebAssembly's test suite about integer
functions of these files, compiled. Each compiled program starts from a fresh module. Where the file calls functions first
(`invoke`), a function is added to the module that makes these calls and then the asserted one. An assertion that depends on other
earlier ones is left out: one where the interpreter, from the same module, doesn't give what is expected.
SUITE and WASM-TOOLS are the test suite's folder and the program that reads its text. DIR needs wasmjob.py."""
import sys, os, json, subprocess, tempfile, collections, concurrent.futures as cf
import compiled as c
NAMES = 'address align endianness memory bulk-memory/memory_copy bulk-memory/memory_fill memory_grow memory_size memory_redundancy memory_trap load store global data traps call call_indirect func_ptrs fac forward func return block loop if br br_if br_table labels nop unreachable select local_get local_set local_tee stack unwind switch int_exprs int_literals left-to-right'.split()
def number(b, at):
    n = shift = 0
    while True:
        n |= (b[at] & 127) << shift; shift += 7; at += 1
        if b[at - 1] < 128: return n, at
def after_calls(m, calls, f, args):
    """The module with a function `after_calls` that makes these calls and then f's. None if it isn't as plain as this needs."""
    at = 8; parts = []
    while at < len(m): size, start = number(m, at + 1); parts.append((m[at], m[start:start + size])); at = start + size
    there = dict(parts)
    if 2 in there or not {1, 3, 7, 10} <= set(there): return None
    count, at = number(there[1], 0); types = []
    for _ in range(count):
        if there[1][at] != 0x60: return None
        n, at = number(there[1], at + 1); at += n; n, at = number(there[1], at); types.append(there[1][at:at + n]); at += n
    funcs, at = number(there[3], 0); of = []
    for _ in range(funcs): n, at = number(there[3], at); of.append(n)
    exports, at = number(there[7], 0); names = {}
    for _ in range(exports):
        n, at = number(there[7], at); name = there[7][at:at + n].decode(); kind = there[7][at + n]; k, at = number(there[7], at + n + 1)
        if kind == 0: names[name] = k
    code = lambda f, args: b''.join(c.const(t, v) for t, v in args) + b'\x10' + c.u(names[f]); results = lambda f: types[of[names[f]]]
    body = b'\0' + b''.join(code(g, a) + b'\x1a' * len(results(g)) for g, a in calls) + code(f, args) + b'\x0b'; name = b'after_calls'
    new = {1: b'\x60\0' + c.u(len(results(f))) + results(f), 3: c.u(len(types)), 7: c.u(len(name)) + name + b'\0' + c.u(funcs), 10: c.u(len(body)) + body}
    def longer(b, more): n, at = number(b, 0); return c.u(n + 1) + b[at:] + more
    return m[:8] + b''.join(c.sec(i, longer(b, new[i]) if i in new else b) for i, b in parts)
def cases(suite, tools, names, out):
    for path in names:
        name = os.path.basename(path)
        subprocess.run([tools, 'json-from-wast', f'{suite}/{path}.wast', '-o', f'{out}/{name}.json', '--wasm-dir', out], check=True, capture_output=True)
        m = None; calls = []
        for x in json.load(open(f'{out}/{name}.json'))['commands']:
            if x['type'] == 'module': calls = []; m = open(f"{out}/{x['filename']}", 'rb').read() if x['filename'].endswith('.wasm') else None
            a = x.get('action') or {}
            if x['type'] == 'action' and a.get('type') == 'invoke' and not a.get('module') and all(v['type'] in ('i32', 'i64') for v in a['args']): calls.append((a['field'], given(a)))
            if x['type'] not in ('assert_return', 'assert_trap') or a.get('type') != 'invoke' or a.get('module') or m is None: continue
            want = x.get('expected') or []
            if any(v['type'] not in ('i32', 'i64') for v in a['args'] + want) or x['type'] == 'assert_return' and len(want) > 1: yield name, None, 0, 0, 0; continue
            f, args, whole = a['field'], given(a), m; joined = after_calls(m, calls, f, args) if calls else None
            if joined: whole, f, args = joined, 'after_calls', []
            yield name, whole, f, args, 'trap' if x['type'] == 'assert_trap' else 'nothing' if not want else str(int(want[0]['value']) % 2 ** int(want[0]['type'][1:]))
given = lambda a: [(c.I32 if v['type'] == 'i32' else c.I64, int(v['value']) % 2 ** int(v['type'][1:])) for v in a['args']]
def fresh(m, f, args):
    p = subprocess.run([c.interpreter], input=c.W.job(m, [('invoke', f, args, 10 ** 9)]), capture_output=True, timeout=60)
    lines = p.stdout.decode().split('\n')
    if lines[0] != 'module: ok' or len(lines) < 2: return 'no module'
    if lines[1].startswith('trap'): return 'trap'
    if lines[1] == 'ok': return 'nothing'
    got = c.re.match(r'ok i(32|64):(-?\d+)$', lines[1]); return str(int(got[2]) % 2 ** int(got[1])) if got else lines[1]
def native(k, m, f, args, want):
    # A function without a result can only be asked for the gas that is left. One that has to trap may be of either kind.
    got = run(k, m, f, args, want, want == 'nothing')
    return run(k, m, f, args, want, True) if got == 'refused' and want == 'trap' else got
def run(k, m, f, args, want, left):
    head = f.encode() + b' %d %d' % (10 ** 13, left) + b''.join(b' %d' % v for _, v in args) + b'\n'
    p = subprocess.run([c.compiler], input=head + m, capture_output=True, timeout=60)
    if p.returncode: return 'refused'
    path = f'{c.work}/off{k}'; open(path, 'wb').write(p.stdout); os.chmod(path, 0o755)
    q = subprocess.run([path], capture_output=True, timeout=60); os.unlink(path)
    if q.returncode == 2 and not q.stdout: return 'trap'
    if q.returncode in (4, 5) and not q.stdout: return ('too deep', 'calls what is not compiled')[q.returncode - 4]
    if want == 'nothing' and q.returncode == 0: return 'nothing'
    return str(int(q.stdout) % 2 ** 64) if q.returncode == 0 else f'status {q.returncode}'
def main():
    c.compiler, c.interpreter, c.work, suite, tools = sys.argv[1:6]; sys.path.insert(0, c.work); import wasmjob; c.W = wasmjob
    tally = collections.defaultdict(collections.Counter); wrong = joined = 0
    def one(job):
        k, (name, m, f, args, want) = job
        if m is None: return name, 'not integers with at most one result', None
        if ' ' in f or fresh(m, f, args) != want: return name, 'depends on earlier calls or imports', None
        got = native(k, m, f, args, want)
        return name, got if got in ('refused', 'too deep', 'calls what is not compiled') else 'passed' if got == want else 'WRONG', (f, args, got, want)
    with tempfile.TemporaryDirectory(dir=c.work) as out, cf.ThreadPoolExecutor(8) as pool:
        for name, how, what in pool.map(one, enumerate(list(cases(suite, tools, sys.argv[6:] or NAMES, out)))):
            tally[name][how] += 1; joined += how == 'passed' and what[0] == 'after_calls'
            if how == 'WRONG': wrong += 1; print(how, name, *what)
    for name, t in tally.items(): print(name, dict(t))
    print('passed after earlier calls:', joined)
    print('all:', dict(sum(tally.values(), collections.Counter()))); sys.exit(bool(wrong))
if __name__ == '__main__': main()
