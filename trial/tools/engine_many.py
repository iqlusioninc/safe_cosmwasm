"""engine_many.py WORK ENGINE: gives one engine many jobs of different contracts, mixed, and some of them bad. What it keeps from one
job must not show in another, so each output has to be that of a new engine with only this job. WORK is as for contracts.py."""
import concurrent.futures as cf, random, struct, subprocess, sys
import runners as R
from inputs import read_inputs
from sequences import jobs, call
work, engine = sys.argv[1:]
def framed(d): return struct.pack('<I', len(d)) + d
def outputs(d):
    b = subprocess.run([engine], input=d, stdout=subprocess.PIPE, check=True).stdout; out = []
    while b: n = struct.unpack('<I', b[:4])[0]; out.append(b[4:5 + n]); b = b[5 + n:]
    return out
calls = [c for c, w in read_inputs(work, ['seq'])['seq']]
def job(c, wasm=None, entry=None): return jobs(wasm or c.wasm, [call(entry or c.entry, c.args, R.FUEL, c.gas), b'\3'], c.storage, c.read_only, c.chain, pages=512, priced=True)
good = [job(c) for c in calls]
# A byte more or less, one changed at the end, an entry point that isn't there, and no module at all
bad = [f(c) for c in calls[::9] for f in (lambda c: job(c, c.wasm[:-1]), lambda c: job(c, c.wasm + b'\0'), lambda c: job(c, c.wasm[:-1] + bytes([c.wasm[-1] ^ 1])), lambda c: job(c, entry='nosuch'), lambda c: job(c)[:-7], lambda c: b'')]
alone = good + bad
with cf.ThreadPoolExecutor(2) as pool: want = [o[0] for o in pool.map(lambda d: outputs(framed(d)), alone)]
order = [k for k in range(len(alone)) for _ in range(4)]; random.Random(1).shuffle(order)
got = outputs(b''.join(framed(alone[k]) for k in order)); wrong = [k for k, o in zip(order, got) if o != want[k]]
print(f'{len(order)} jobs in one engine: {len(good)} calls of {len({c.wasm for c in calls})} contracts and {len(bad)} bad jobs, 4 times each, mixed. '
      f'{len(set(want))} different outputs. Wrong: {len(wrong) + abs(len(got) - len(order))}'); sys.exit(bool(wrong) or len(got) != len(order))
