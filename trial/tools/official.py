"""official.py COMPILER INTERPRETER DIR SUITE WASM-TOOLS [NAME..]: the assertions of WebAssembly's test suite about integer
functions of these files, compiled. Each compiled program starts from a fresh module, so an assertion that depends on
earlier calls is left out: one where the interpreter, from a fresh module too, doesn't give what is expected.
SUITE and WASM-TOOLS are the test suite's folder and the program that reads its text. DIR needs wasmjob.py."""
import sys, os, json, subprocess, tempfile, collections, concurrent.futures as cf
import compiled as c
NAMES = 'address align endianness memory memory_grow memory_size memory_redundancy memory_trap load store global data traps call call_indirect func_ptrs fac forward func return block loop if br br_if br_table labels nop unreachable select local_get local_set local_tee stack unwind switch int_exprs int_literals left-to-right'.split()
def cases(suite, tools, names, out):
    for name in names:
        subprocess.run([tools, 'json-from-wast', f'{suite}/{name}.wast', '-o', f'{out}/{name}.json', '--wasm-dir', out], check=True, capture_output=True)
        m = None
        for x in json.load(open(f'{out}/{name}.json'))['commands']:
            if x['type'] == 'module': m = open(f"{out}/{x['filename']}", 'rb').read() if x['filename'].endswith('.wasm') else None
            a = x.get('action') or {}
            if x['type'] not in ('assert_return', 'assert_trap') or a.get('type') != 'invoke' or a.get('module') or m is None: continue
            want = x.get('expected') or []
            if any(v['type'] not in ('i32', 'i64') for v in a['args'] + want) or x['type'] == 'assert_return' and len(want) > 1: yield name, None, 0, 0, 0; continue
            args = [(c.I32 if v['type'] == 'i32' else c.I64, int(v['value']) % 2 ** int(v['type'][1:])) for v in a['args']]
            yield name, m, a['field'], args, 'trap' if x['type'] == 'assert_trap' else 'nothing' if not want else str(int(want[0]['value']) % 2 ** int(want[0]['type'][1:]))
def fresh(m, f, args):
    p = subprocess.run([c.interpreter], input=c.W.job(m, [('invoke', f, args, 10 ** 9)]), capture_output=True, timeout=60)
    lines = p.stdout.decode().split('\n')
    if lines[0] != 'module: ok' or len(lines) < 2: return 'no module'
    if lines[1].startswith('trap'): return 'trap'
    if lines[1] == 'ok': return 'nothing'
    got = c.re.match(r'ok i(32|64):(-?\d+)$', lines[1]); return str(int(got[2]) % 2 ** int(got[1])) if got else lines[1]
def native(k, m, f, args, want):
    head = f.encode() + b' %d %d' % (10 ** 13, want == 'nothing') + b''.join(b' %d' % v for _, v in args) + b'\n'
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
    tally = collections.defaultdict(collections.Counter); wrong = 0
    def one(job):
        k, (name, m, f, args, want) = job
        if m is None: return name, 'not integers with at most one result', None
        if ' ' in f or fresh(m, f, args) != want: return name, 'depends on earlier calls or imports', None
        got = native(k, m, f, args, want)
        return name, got if got in ('refused', 'too deep', 'calls what is not compiled') else 'passed' if got == want else 'WRONG', (f, args, got, want)
    with tempfile.TemporaryDirectory(dir=c.work) as out, cf.ThreadPoolExecutor(8) as pool:
        for name, how, what in pool.map(one, enumerate(list(cases(suite, tools, sys.argv[6:] or NAMES, out)))):
            tally[name][how] += 1
            if how == 'WRONG': wrong += 1; print(how, name, *what)
    for name, t in tally.items(): print(name, dict(t))
    print('all:', dict(sum(tally.values(), collections.Counter()))); sys.exit(bool(wrong))
if __name__ == '__main__': main()
