"""refusals.py WORK RUNNER: what the runtime has to refuse, tried on a real contract."""
import os, shutil, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import job, parse, run
work, runner = sys.argv[1:]
jail = tempfile.mkdtemp(); shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755)
line = next(l.split() for l in open(work + '/seq.txt') if l.startswith('cw_template') and l.split()[1] == '1')
wasm = open(f'{work}/contracts/{line[0]}.wasm', 'rb').read()
args, before = [bytes.fromhex(a) for a in line[3].split(',')], parse(line[4])
state = next(k for k in before if k == b'state')
def check(what, want, data, store):
    got, after = run(jail, data)
    ok = got == want and after == store
    print('pass' if ok else 'FAIL', what, '' if ok else (got[:100], after == store)); return ok
big = {**before, state: b'x' * 131073}
most = {**before, state: b'x' * 131072}
trap = 'trap: refused by the host'
results = [
    check('a write while read-only', trap, job(wasm, 'execute', args, before, read_only=True), before),
    check('a value over 128 KiB', trap, job(wasm, 'execute', args, big), big),
    check('no fuel', 'trap: out of fuel', job(wasm, 'execute', args, before, fuel=0), before),
    check('fuel that ends midway', 'trap: out of fuel', job(wasm, 'execute', args, before, fuel=9000), before),
    check('an unknown entry point', 'error: no such function', job(wasm, 'nope', args, before), before),
    check('too few arguments', 'trap: indirect call type mismatch', job(wasm, 'execute', args[:2], before), before),
]
got, after = run(jail, job(wasm, 'execute', args, most))
results.append(got.startswith('ok 7b226572726f72') and after == most)
print('pass' if results[-1] else 'FAIL', 'a value of 128 KiB reaches the contract, which refuses it', '' if results[-1] else got[:200])
shutil.rmtree(jail); sys.exit(not all(results))
