"""contracts.py: runs the same messages of real contracts in two runners (runners.py), and compares or times them.

  contracts.py compare WORK INTERPRETER [--second control|compiled|FAULT] [--inputs seq,drive,probe] [--exact N] [--cuts N] [--wasmc W --host H]
  contracts.py selftest WORK INTERPRETER       the control has to give no difference, and each fault of runners.FAULTS has to be found
  contracts.py time WORK INTERPRETER [--second ...] [--inputs seq] [--runs 9] [--json FILE]

WORK has what `harness` makes, and an input that isn't there is an error:
  seq     WORK/seq.txt from `harness seq WORK/contracts`, and the contracts
  drive   WORK/drive/seq.txt and contracts/ from `harness drive WORK/drive`: random programs of storage and iterators
  probe   WORK/probe.txt, probe.err and probe.wasm from `harness probe WORK`: addresses and requests to the chain

`compare` compares for each call how it ended, the reply, every entry of the storage after it, the gas that is left, and what it asked the chain. Then it runs
N calls (by default all of seq and 200 of the others) again with exactly the gas that they took, with 1 less, and with --cuts random amounts below that (0). The verdicts:
  equal      all of that is the same
  expected   the runners can't agree, for a reason that is known beforehand, and that is checked as far as it can be:
             - both came to a host function that neither has (`bls12_381_*`, `ed25519_batch_verify`, `abort`), and all is the same up to there;
             - the compiled code called a function that wasmc left out, or wasmc refused the whole module. survey.py has to find such a function where the
               call can reach it, or a reason for refusing. Otherwise it is a mismatch;
             - the first runner, the interpreter, came to the end of its fuel. The limit of open calls is the same for both, so that isn't an excuse.
  not told   the second runner couldn't tell the gas that is left, and the rest is the same
  MISMATCH   anything else, with the fields that differ
The first runner is also compared with what cosmwasm-vm gave when the inputs were made, so that a mistake that both runners share shows.
`time` includes starting the processes and, for the interpreter, decoding the contract, which is nearly all of its time for these messages. So it also times
that alone, and gives the difference of the least times. A difference between runners that the control shows too is noise.
It exits with 1 if anything is a MISMATCH. Run it with den1-heavy. It uses 6 threads, and one when it times."""
import argparse, collections, concurrent.futures as cf, dataclasses, json, os, random, statistics, sys, threading
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import runners as R, survey
from inputs import read_inputs

EQUAL, EXPECTED, UNTOLD, MISMATCH = 'equal', 'expected', 'not told', 'MISMATCH'
THREADS = 6

class Plans:
    """survey.py's view of each contract, worked out when it is first needed."""
    def __init__(self): self.known, self.lock = {}, threading.Lock()
    def of(self, wasm):
        with self.lock:
            if wasm not in self.known: self.known[wasm] = survey.Plan(wasm, imports_return=True)
            return self.known[wasm]
    def left_out(self, call):
        """The functions left out that this call may come to"""
        plan = self.of(call.wasm); return set(plan.out) & plan.reached([call.entry, 'allocate', 'deallocate'])

def fields(a, b):
    out = []
    if a.end != b.end or a.why is not None and b.why is not None and a.why != b.why: out.append('ending')
    if a.reply != b.reply: out.append('reply')
    if a.storage != b.storage: out.append('storage')
    if a.left != b.left: out.append('gas')
    if a.asked != b.asked: out.append('requests')
    return out

def judge(plans, call, a, b):
    """The verdict on one call, and the reason or the fields that differ."""
    if R.BROKEN in (a.end, b.end): return MISMATCH, ['ending']
    if a.end == R.FUEL_GONE: return EXPECTED, "the interpreter's fuel"
    if b.end == R.OUTSIDE: return (EXPECTED, 'a function that wasmc left out') if plans.left_out(call) else (MISMATCH, ['ending'])
    differ = fields(a, b)
    if differ == ['gas'] and b.left is None: return UNTOLD, 'the gas that is left'
    if differ: return MISMATCH, differ
    if a.end == R.MISSING: return EXPECTED, 'a host function that neither has'
    return EQUAL, a.end

def recorded(call, want, a):
    """What of the first runner's result isn't what cosmwasm-vm gave."""
    if a.end == R.MISSING: return []
    out = [] if a.end == (R.REFUSED if want.reply is None else R.REPLY) else ['ending']
    if a.reply != want.reply: out.append('reply')
    if want.storage is not None and a.storage != want.storage: out.append('storage')
    if a.left != call.gas - want.gas: out.append('gas')
    if want.asked is not None and a.asked != want.asked: out.append('requests')
    return out

class Comparison:
    def __init__(self, first, second, plans=None, show=8):
        self.first, self.second, self.plans, self.show = first, second, plans or Plans(), show
        self.verdicts, self.exact, self.fields, self.wrong = (collections.Counter() for _ in range(4))
        self.bad, self.bad_exact, self.shown = {}, {}, 0; self.lock = threading.Lock(); self.refusals = {}
        self.cuts = 0; self.cache = None  # {key and gas: result} of the first runner, if it is run on the same calls again
    def first_run(self, call):
        if self.cache is None: return self.first.run(call)
        k = call.key(), call.gas
        if k not in self.cache: self.cache[k] = self.first.run(call)
        return self.cache[k]
    def note(self, counter, bad, call, verdict, why, a, b, what=''):
        with self.lock:
            counter[verdict, why if isinstance(why, str) else ' '.join(why)] += 1
            if verdict == MISMATCH:
                bad[call.key()] = bad.get(call.key(), set()) | set(why); self.fields.update(why)
                if self.shown < self.show:
                    self.shown += 1; print(f'MISMATCH{what} in {" and ".join(why)}:', *call.key()); print('   first ', brief(a)); print('   second', brief(b))
                    if 'storage' in why and None not in (a.storage, b.storage):
                        print('   entries', [(k.hex()[:60], (a.storage.get(k) or b'').hex()[:40], (b.storage.get(k) or b'').hex()[:40]) for k in sorted(a.storage.keys() | b.storage.keys()) if a.storage.get(k) != b.storage.get(k)][:4])
    def one(self, job):
        call, want, tight = job; a = self.first_run(call)
        if want is not None:
            for f in recorded(call, want, a):
                with self.lock: self.wrong[f] += 1; print('The first runner differs from cosmwasm-vm:', *call.key(), f, brief(a)) if self.wrong[f] < 4 else None
        refusal = self.refusals.get(call.wasm)
        if refusal is not None:
            known = self.plans.of(call.wasm).refused
            return self.note(self.verdicts, self.bad, call, *((EXPECTED, 'a module that wasmc refuses') if known else (MISMATCH, ['ending'])), a, R.Result(R.OUTSIDE, why=refusal))
        b = self.second.run(call); verdict, why = judge(self.plans, call, a, b); self.note(self.verdicts, self.bad, call, verdict, why, a, b)
        used = call.gas - (a.left if a.left is not None else call.gas)
        if not tight or not used or a.end not in (R.REPLY, R.REFUSED, R.TRAP) or b.end == R.OUTSIDE and verdict == EXPECTED: return
        cuts = random.Random(repr(call.key())); lesses = [0, 1] + [cuts.randrange(2, used) for _ in range(self.cuts if used > 2 else 0)]
        for less in lesses:
            c = dataclasses.replace(call, gas=used - less); x = self.first_run(c); y = self.second.run(c)
            # The first runner by itself: the same end with nothing left, and no other end than the gas's with 1 less.
            sane = x == dataclasses.replace(a, left=0, seconds=x.seconds) if not less else less > 1 or (x.end, x.left) == (R.SPENT, 0)
            if not sane:
                with self.lock: self.wrong['with little gas'] += 1; print('The first runner with', c.gas, 'gas:', *c.key(), brief(x))
            verdict, why = judge(self.plans, c, x, y); self.note(self.exact, self.bad_exact, c, verdict, why, x, y, f' with {f"{less} less than" if less else "just"} its gas')
    def run(self, jobs):
        for wasm in {c.wasm for c, _, _ in jobs}:
            why = self.second.prepare(wasm)
            if why is not None: self.refusals[wasm] = why
        with cf.ThreadPoolExecutor(THREADS) as pool:
            for _ in pool.map(self.one, jobs): pass
        return self
    def count(self, verdict): return sum(n for c in (self.verdicts, self.exact) for (v, _), n in c.items() if v == verdict)
    def report(self):
        for title, c in ('calls', self.verdicts), (f'runs with exactly the gas, with 1 less, and with {self.cuts} random limits below', self.exact):
            print(f'{sum(c.values())} {title}:'); [print(f'  {n:6} {v}: {w}') for (v, w), n in sorted(c.items())]
        if self.fields: print('  fields that differ:', dict(self.fields))
        print(f'The first runner differs from cosmwasm-vm or from itself in {sum(self.wrong.values())} fields. ' f'Mismatches: {self.count(MISMATCH)}')

def brief(r): return ' '.join(str(x) for x in (r.end, r.why or '', (r.reply or b'')[:70], 'gas', r.left, 'entries', None if r.storage is None else len(r.storage), 'requests', len(r.asked)))

def chosen(inputs, exact):
    """Which calls run with exactly their gas too"""
    out = []
    for name, calls in inputs.items():
        n = exact if exact is not None else len(calls) if name == 'seq' else 200
        some = set(random.Random(1).sample(range(len(calls)), min(n, len(calls)))); out += [(c, w, i in some) for i, (c, w) in enumerate(calls)]
    return out

def second_runner(a):
    if a.second == 'control': return R.Interpreter(a.interpreter, name='interpreter again')
    if a.second == 'compiled': return R.Compiled(a.wasmc, a.host)
    if a.second in R.FAULTS: return R.Faulty(R.Interpreter(a.interpreter), a.second)
    sys.exit(f'--second: control, compiled or one of {list(R.FAULTS)}')

def compare(a):
    inputs = read_inputs(a.work, a.inputs.split(',')); first, second = R.Interpreter(a.interpreter), second_runner(a)
    print(f'{first.name} and {second.name}:', ', '.join(f'{len(c)} calls of {len({x.contract for x, _ in c})} contracts from {n}' for n, c in inputs.items()))
    c = Comparison(first, second); c.cuts = a.cuts
    try: c.run(chosen(inputs, a.exact)); c.report()
    finally: first.close(); second.close()
    return bool(c.count(MISMATCH) or c.wrong)

# ---- Trying the tool itself

def tiny(body, imports=(), extra=(), data=False):
    """A contract with `allocate`, which `execute` with this body, an i32 on the stack at the end. Function 0 is the import, if there is one.
    With `data` it has a segment of data for `memory.init`."""
    u, sec = survey.u, survey.section; n = len(imports); func = lambda local, code: (lambda b: u(len(b)) + b)(local + code + b'\x0b')
    store = lambda off, value: b'\x20\1' + value + b'\x36\2' + u(off)
    allocate = b'\x23\0\x22\1\x41\x0c\x6a\x20\0\x6a\x24\0' + store(0, b'\x20\1\x41\x0c\x6a') + store(4, b'\x20\0') + store(8, b'\x41\0') + b'\x20\1'
    codes = [func(b'\1\1\x7f', allocate), func(b'\0', b''), func(b'\0', body), *(func(b'\0', x) for x in extra)]; name = lambda s: u(len(s)) + s
    return (b'\0asm\1\0\0\0' + sec(1, b'\3\x60\1\x7f\1\x7f\x60\1\x7f\0\x60\3\x7f\x7f\x7f\1\x7f') + (sec(2, u(n) + b''.join(name(b'env') + name(i) + b'\0\0' for i in imports)) if n else b'')
        + sec(3, u(len(codes)) + b'\0\1\2' + b'\0' * len(extra)) + sec(5, b'\1\0\2') + sec(6, b'\1\x7f\1\x41\x80\x08\x0b')
        + sec(7, b'\3' + name(b'allocate') + b'\0' + u(n) + name(b'deallocate') + b'\0' + u(n + 1) + name(b'execute') + b'\0' + u(n + 2)) + (sec(12, b'\1') if data else b'') + sec(10, u(len(codes)) + b''.join(codes)) + (sec(11, b'\1\1\1x') if data else b''))

class Says:
    """A runner that ends each call as told, for trying `judge`."""
    name = 'says'
    def __init__(self, inner, refusal=None, **change): self.inner, self.refusal, self.change = inner, refusal, change
    def prepare(self, wasm): return self.refusal
    def run(self, call): return dataclasses.replace(self.inner.run(call), **self.change)
    def close(self): pass

def selftest(a):
    inputs = read_inputs(a.work, ['seq']); jobs = chosen(inputs, None); first = R.Interpreter(a.interpreter); plans = Plans(); cache = {}; fine = []
    def check(what, ok, more=''): fine.append(ok); print('pass' if ok else 'FAIL', what, more)
    try:
        c = Comparison(first, R.Interpreter(a.interpreter), plans); c.cache = cache; c.run(jobs); c.second.close()
        check('control', not c.count(MISMATCH) and not c.count(EXPECTED) and not c.wrong, f'{sum(c.verdicts.values())} calls and {sum(c.exact.values())} with little gas, {c.count(EQUAL)} equal, {c.count(MISMATCH)} mismatches')
        # The recorded calls have no refusal, so for those faults the calls are repeated with a read-only storage.
        locked = [(dataclasses.replace(x, step=x.step + ' read-only', read_only=True), None, False) for x, _, _ in jobs if x.entry != 'query']
        for fault, (field, tight, _) in R.FAULTS.items():
            f = R.Faulty(first, fault); c = Comparison(first, f, plans, show=0); c.cache = cache; c.run(locked if 'of a refusal' in fault else jobs)
            found = c.bad_exact if tight else c.bad; other = c.bad if tight else {}
            check(f'planted: {fault}', bool(f.planted) and set(found) == f.planted and all(field in v for v in found.values()) and not other,
                f'in {len(f.planted)} calls, found in {len(found)}, blamed on {dict(collections.Counter(" and ".join(sorted(v)) for v in found.values()))}')
        # Differences that are expected, with contracts made for it, and the same excuses where they don't hold
        call = lambda wasm: R.Call('made', '0', wasm, 'execute', (b'{}', b'{}', b'{}'), {b'k': b'v'}, {}, False)
        reply = b'\x20\2'; missing = call(tiny(b'\x41\0\x10\0', [b'bls12_381_aggregate_g1'])); again = call(tiny(b'\x20\0\x20\1\x20\2\x10\2'))
        init = b'\x41\0' * 3 + b'\xfc\x08\0\0\x20\0'; left_out = call(tiny(b'\x41\1\x10\3\x1a' + reply, extra=[init], data=True)); plain = call(tiny(reply)); idle = call(tiny(reply, extra=[init], data=True))
        def verdict(call, one, two):
            c = Comparison(one, two, plans, show=0).run([(call, None, False)]); return next(iter(c.verdicts))
        slow = R.Interpreter(a.interpreter, fuel=1)
        try:
            for what, want, got in [
                ('a missing function in both', EXPECTED, verdict(missing, first, first)),
                ('a missing function, and then a reply in one', MISMATCH, verdict(missing, first, Says(first, end=R.REPLY, reply=b''))),
                ('a missing function, and another storage', MISMATCH, verdict(missing, first, Says(first, storage={}))),
                ("the interpreter's limit of open calls, and another end", MISMATCH, verdict(again, first, Says(first, end=R.SPENT, left=0))),
                ('the limit of open calls in both', UNTOLD, verdict(again, first, Says(first, left=None))),
                ("the interpreter's fuel", EXPECTED, verdict(plain, slow, first)),
                ('a function with `memory.init` is called', EXPECTED, verdict(left_out, first, Says(first, end=R.OUTSIDE, reply=None))),
                ('a function with `memory.init` is there and not reached', MISMATCH, verdict(idle, first, Says(first, end=R.OUTSIDE, reply=None))),
                ('a function with `memory.init` is called, and another reply', MISMATCH, verdict(left_out, first, Says(first, reply=b'x'))),
                ('the module is refused without a reason', MISMATCH, verdict(plain, first, Says(first, refusal='no'))),
                ('the module is refused for its 600 pages', EXPECTED, (verdict_pages(plans, first, plain))),
                ("the second runner's own limit of open calls", MISMATCH, verdict(plain, first, Says(first, end=R.DEEP))),
                ('the gas is not told', UNTOLD, verdict(plain, first, Says(first, left=None)))]:
                check(f'{want}: {what}', got[0] == want, got)
        finally: slow.close()
    finally: first.close()
    print(f'{sum(fine)} of {len(fine)} pass'); return not all(fine)

def verdict_pages(plans, first, call):
    """The interpreter's own run of a contract that wants 600 pages is broken too, so this asks only what is made of the refusal."""
    big = dataclasses.replace(call, wasm=call.wasm.replace(survey.section(5, b'\1\0\2'), survey.section(5, b'\1\0' + survey.u(600))))
    c = Comparison(Says(first), Says(first, refusal='no'), plans, show=0); c.first.run = lambda x: first.run(call)
    return next(iter(c.run([(big, None, False)]).verdicts))

# ---- Time

def spread(times): return dict(least=min(times), median=statistics.median(times), most=max(times))

def timing(a):
    inputs = read_inputs(a.work, a.inputs.split(',')); both = [R.Interpreter(a.interpreter), second_runner(a)]; rows = []; refused = set()
    calls = [c for cs in inputs.values() for c, _ in cs]
    if a.calls: calls = random.Random(1).sample(calls, min(a.calls, len(calls)))
    ms = lambda s: f"{s['median'] * 1e3:8.2f} ({s['least'] * 1e3:.2f} to {s['most'] * 1e3:.2f})"
    try:
        for wasm in dict.fromkeys(c.wasm for c in calls):
            for r in both:
                if r.prepare(wasm) is not None: refused.add(wasm)
        print(f'ms a message, starting included: the median of {a.runs} runs, and the least and the most\n{"":54}{both[0].name:32}{both[1].name:32}second / first')
        for c in calls:
            if c.wasm in refused: continue
            times = [[], []]; ends = [set(), set()]; idles = [[], []]
            for k in range(a.runs):
                for i in ((0, 1) if k % 2 == 0 else (1, 0)):  # Taking turns, so that a slower spell of the machine hits both
                    r = both[i].run(c); times[i].append(r.seconds); ends[i].add(r.end); idles[i].append(both[i].idle(c.wasm))
            row = {'contract': c.contract, 'step': c.step, 'entry': c.entry, 'runners': [], 'ends': [sorted(e) for e in ends]}
            for i in 0, 1:
                if None in times[i]: sys.exit(f'{both[i].name} gave no time for {c.key()}: {ends[i]}')
                idle = idles[i]; idle = None if None in idle else spread(idle)
                row['runners'].append({'name': both[i].name, 'times': times[i], **spread(times[i]), 'idle': idle})
            rows.append(row); x, y = row['runners']; note = '' if ends[0] == ends[1] else f'  ENDS DIFFER {ends}'
            print(f"{c.contract + ' ' + c.step + ' ' + c.entry:54}{ms(x):32}{ms(y):32}{y['median'] / x['median']:.2f}{note}")
        for i in 0, 1:
            m = [r['runners'][i] for r in rows]; runs = [sum(x['times'][k] for x in m) for k in range(a.runs)]; s = spread(runs)
            wide = [x['most'] / x['least'] for x in m]
            print(f"{both[i].name}: all {len(m)} messages in {ms(s)} ms; for one message, most / least is {statistics.median(wide):.2f} in the median and {max(wide):.2f} at worst")
            if all(x['idle'] for x in m): print(f"  starting and decoding the contracts takes {sum(x['idle']['median'] for x in m) * 1e3:.2f} ms of that. By the least times, the messages themselves take {sum(x['least'] - x['idle']['least'] for x in m) * 1e3:.2f} ms")
        ratio = [r['runners'][1]['median'] / r['runners'][0]['median'] for r in rows]
        print(f'second / first: {statistics.median(ratio):.3f} in the median, {min(ratio):.3f} to {max(ratio):.3f}. {len(refused)} contracts left out as refused')
        if a.json: json.dump(rows, open(a.json, 'w'), indent=1)
    finally: [r.close() for r in both]
    return any(r['ends'][0] != r['ends'][1] for r in rows)

def main():
    p = argparse.ArgumentParser(); p.add_argument('mode', choices=('compare', 'selftest', 'time')); p.add_argument('work'); p.add_argument('interpreter')
    p.add_argument('--second', default='control'); p.add_argument('--inputs'); p.add_argument('--exact', type=int); p.add_argument('--cuts', type=int, default=0); p.add_argument('--runs', type=int, default=9)
    p.add_argument('--calls', type=int, help='time only so many calls'); p.add_argument('--wasmc'); p.add_argument('--host'); p.add_argument('--json')
    a = p.parse_args(); a.inputs = a.inputs or ('seq' if a.mode == 'time' else 'seq,drive,probe')
    try: return {'compare': compare, 'selftest': selftest, 'time': timing}[a.mode](a)
    except NotImplementedError as e: print('not yet:', e); return 2

if __name__ == '__main__': sys.exit(main())
