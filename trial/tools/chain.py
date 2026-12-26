"""chain.py WORK RUNNER: runs WORK/probe.txt (from `harness probe WORK`, which also writes probe.wasm and
probe.err) in the Rattle runtime: addresses and queries, good and bad, have to give what cosmwasm-vm gave, for the same gas."""
import collections, os, shutil, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import call, jobs, parse
work, runner = sys.argv[1:]
jail = tempfile.mkdtemp(); shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755)
wasm = open(work + '/probe.wasm', 'rb').read()
cases = [l.split() for l in open(work + '/probe.txt')]
chains = [parse(l.strip()) for l in open(work + '/probe.err')]
def lines(calls, answers={}):
    p = subprocess.run(['unshare', '-Urnpf', '--root=' + jail, '/run'], input=jobs(wasm, calls, {}, answers=answers, pages=1000, priced=True),
                       capture_output=True, timeout=60)
    assert not p.returncode, p
    out = p.stdout.decode().splitlines(); assert out[0] == 'module: ok', out[0]
    return out[1:]
def args(entry, m): return [b'{}', m] if entry in ('query', 'migrate') else [b'{}', b'{}', m]
count, bad = collections.Counter(), 0
for i in range(0, len(cases), 500):
    some = cases[i:i + 500]
    got = lines([call(e, args(e, bytes.fromhex(m[1:])), 2**62, 2**62) for e, m, _, _ in some], chains[i // 500])
    left, got = got[1::2], got[::2]
    assert len(got) == len(some), (len(got), got[-1][:200])
    for (e, m, want, gas), g, l in zip(some, got, left):
        same = g.startswith('trap: refused by the host') if want == 'error' else g == 'ok ' + want[3:]
        same = same and l == f'gas {2**62 - int(gas)}'
        count[e, 'refused' if want == 'error' else 'answered', 'MATCH' if same else 'DIFF'] += 1
        if not same:
            bad += 1
            if bad < 10: print('DIFF', e, bytes.fromhex(m[1:])[:120], 'want', want[:120], 'got', g[:120], 'gas', gas, l)
for k, n in sorted(count.items()): print(n, *k)
# A request with no answer ends the job, and nothing after it runs.
asks = lines([call('migrate', args('migrate', b'who?'), 2**62, 2**62), call('instantiate', args('instantiate', b''), 2**62, 2**62)])[1:]
print('pass' if asks == ['query ' + b'who?'.hex()] else 'FAIL', 'a request with no answer ends the job'); bad += asks != ['query ' + b'who?'.hex()]
asks = lines([call('migrate', args('migrate', b''), 2**62, 2**62)])[1:]
print('pass' if asks == ['query '] else 'FAIL', 'even an empty one'); bad += asks != ['query ']
shutil.rmtree(jail); sys.exit(bad > 0)
