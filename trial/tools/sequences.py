"""sequences.py WORK RUNNER: runs WORK/seq.txt (from `harness seq WORK/contracts`, or `harness drive WORK`) in the
Rattle runtime. For each
call, from the same storage, the response and every entry of the storage after it have to equal cosmwasm-vm's.
RUNNER is a static binary, which gets an empty root and no network."""
import collections, concurrent.futures as cf, os, shutil, struct, subprocess, sys, tempfile

def sized(b): return struct.pack('<I', len(b)) + b

def table(entries): return struct.pack('<I', len(entries)) + b''.join(sized(k) + sized(v) for k, v in entries.items())

def call(entry, args, fuel=2**62):
    return (b'\4' + sized(entry.encode()) + struct.pack('<I', len(args)) + b''.join(map(sized, args))
            + struct.pack('<Q', fuel))

def jobs(wasm, calls, storage, read_only=False, answers={}, prefix=b'cosmwasm', pages=512):
    return (b'WJOB' + sized(wasm) + sized(b'') + struct.pack('<IBQ', pages, 4 | 16 | (8 if read_only else 0), 0)
            + table(storage) + sized(prefix) + table(answers) + struct.pack('<I', len(calls)) + b''.join(calls))

def job(wasm, entry, args, storage, fuel=2**62, read_only=False, answers={}):
    return jobs(wasm, [call(entry, args, fuel), b'\3'], storage, read_only, answers)

def parse(s): return {} if s == '-' else {bytes.fromhex(k): bytes.fromhex(v) for k, v in (e.split(':') for e in s.split(','))}

def run(jail, data):
    p = subprocess.run(['unshare', '-Urnpf', '--root=' + jail, '/run'], input=data, capture_output=True, timeout=60)
    lines = p.stdout.decode().splitlines()
    if not p.returncode and lines[:1] == ['module: ok'] and lines[-1].startswith('query '): return lines[-1], None
    if p.returncode or lines[:1] != ['module: ok'] or lines[-1:] != ['ok']:
        return f'rc={p.returncode} {lines[-1:]}', None
    entries = [l.split(' ') for l in lines[2:-1]]
    after = {bytes.fromhex(k): bytes.fromhex(v) for _, k, v in entries}
    assert len(after) == len(entries), 'a key twice'
    return lines[1], after

def main(work, runner):
    jail = tempfile.mkdtemp()
    shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755)
    def one(line):
        name, step, entry, args, before, after, want, chain = line.split(' ')[:8]
        wasm = open(f'{work}/contracts/{name}.wasm', 'rb').read()
        chain, answers = parse(chain), {}
        # As a caller does it: run, and run again with the answer whenever the contract asks something.
        while True:
            got, store = run(jail, job(wasm, entry, [bytes.fromhex(a) for a in args.split(',')], parse(before),
                                       read_only=entry == 'query', answers=answers))
            request = bytes.fromhex(got[6:]) if got.startswith('query ') else None
            if request is None or request in answers or request not in chain: break
            answers[request] = chain[request]
        if answers != chain: return name, step, entry, 'DIFF', 'asked the chain something else', before != after
        if got.startswith('trap: host function not done yet'): return name, step, entry, 'NOT YET', '', before != after
        fits = got.startswith('trap: refused by the host') if want == 'error' else got == 'ok ' + want
        if fits and store == parse(after): return name, step, entry, 'MATCH', '', before != after
        return name, step, entry, 'DIFF', f'{got[:200]} storage {"equal" if store == parse(after) else "differs"}', before != after
    count = collections.Counter()
    with cf.ThreadPoolExecutor(6) as pool:
        for name, step, entry, verdict, why, changed in pool.map(one, open(work + '/seq.txt').read().splitlines()):
            count[verdict, 'writes' if changed else 'no writes'] += 1
            if verdict != 'MATCH': print(verdict, name, step, entry, why)
    shutil.rmtree(jail)
    for k, n in sorted(count.items()): print(n, *k)
    return any(k[0] == 'DIFF' for k in count)

if __name__ == '__main__': sys.exit(main(*sys.argv[1:]))
