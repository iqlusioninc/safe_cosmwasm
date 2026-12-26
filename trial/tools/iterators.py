"""iterators.py WORK RUNNER: limits of iterators that random runs don't reach, with the contract from `harness drive WORK`."""
import os, shutil, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import call, jobs
work, runner = sys.argv[1:]
jail = tempfile.mkdtemp(); shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755)
wasm = open(work + '/contracts/driver.wasm', 'rb').read()
small = {b'a': b'1', b'b': b'2'}
large = {b'%03d' % i: b'x' * 131072 for i in range(100)}
every, first = bytes([1, 0, 1, 0, 0]), bytes([4, 1])
write = bytes([5, 1, 99, 1, 51])
def check(what, want, programs, storage, **k):
    data = jobs(wasm, [call('execute', [b'{}', b'{}', p]) for p in programs], storage, **k)
    p = subprocess.run(['unshare', '-Urnpf', '--root=' + jail, '/run'], input=data, capture_output=True, timeout=60)
    got = [l if l.startswith('trap') else l.split(' ')[0] for l in p.stdout.decode().splitlines()[1:]]
    ok = p.returncode == 0 and got == want
    print('pass' if ok else 'FAIL', what, '' if ok else (p.returncode, [g[:100] for g in got[:5]])); return ok
trap = 'trap: refused by the host'
results = [
    check('a scan while read-only', ['ok'], [every + first], small, read_only=True),
    check('a write after a scan while read-only', [trap], [every + write], small, read_only=True),
    check("an iterator of an earlier call", ['ok', trap], [every + first, first], small),
    check('a later call numbers its own from 1', ['ok', 'ok'], [every + first, every + first], small),
    check('5 iterators over 12.5 MiB', ['ok'], [every * 5], large),
    check('6 iterators over 12.5 MiB', [trap], [every * 6], large),
    check('a call has all the room again', ['ok', 'ok'], [every * 5, every * 5], large),
    check('65,536 iterators', ['ok'], [every * 65536], {}),
    check('65,537 iterators', [trap], [every * 65537], {}),
]
shutil.rmtree(jail); sys.exit(not all(results))
