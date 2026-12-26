"""gas.py WORK RUNNER: runs WORK/limited.txt (from `harness limited WORK N`) in the Rattle runtime. With the same gas, each
call has to end in the same way, with the same gas left and the same storage. A write that the gas doesn't cover is
in cosmwasm-vm's mock storage and not in ours; those are counted apart."""
import collections, concurrent.futures as cf, os, shutil, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import job, parse
work, runner = sys.argv[1:]
jail = tempfile.mkdtemp(); shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755)
def one(line):
    name, step, entry, args, before, after, want, chain, used, limit = line.split(' ')
    wasm = open(f'{work}/contracts/{name}.wasm', 'rb').read()
    data = job(wasm, entry, [bytes.fromhex(a) for a in args.split(',')], parse(before), read_only=entry == 'query',
               answers=parse(chain), gas=int(limit))
    p = subprocess.run(['unshare', '-Urnpf', '--root=' + jail, '/run'], input=data, capture_output=True, timeout=60)
    lines = p.stdout.decode().splitlines()
    if p.returncode or len(lines) < 4 or lines[-1] != 'ok': return 'DIFF', line, (p.returncode, [l[:80] for l in lines[:3]])
    end = {'gas': 'trap: out of gas', 'error': 'trap: refused by the host'}.get(want, 'ok ' + want)
    if lines[1] != end or lines[2] != f'gas {int(limit) - int(used)}':
        return 'DIFF', line, (lines[1][:60], lines[2], 'want', end[:60], int(limit) - int(used))
    got = {bytes.fromhex(k): bytes.fromhex(v) for _, k, v in (l.split(' ') for l in lines[3:-1])}
    after = parse(after)
    kind = {'gas': 'out of gas', 'error': 'error'}.get(want, 'ok')
    if got == after: return 'MATCH', kind, None
    apart = [k for k in {**got, **after} if got.get(k) != after.get(k)]
    if want == 'gas' and len(apart) == 1: return 'MATCH', 'out of gas at a write', None
    return 'DIFF', line, 'storage'
count, shown = collections.Counter(), 0
with cf.ThreadPoolExecutor(6) as pool:
    for verdict, kind, why in pool.map(one, open(work + '/limited.txt').read().splitlines()):
        if verdict == 'DIFF':
            count['DIFF'] += 1; f = kind.split(' ')
            if count['DIFF'] <= 8: print('DIFF', *f[:3], 'limit', f[9], why)
        else: count[verdict + ' ' + kind] += 1
shutil.rmtree(jail)
for k, n in sorted(count.items()): print(n, k)
sys.exit(count['DIFF'] > 0)
