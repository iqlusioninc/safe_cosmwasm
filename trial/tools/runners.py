"""runners.py: the things that can run one message of a contract, behind one interface, for contracts.py.

A runner has
  name            for the output;
  prepare(wasm)   gets a contract ready, once, before its calls. It gives None, or why the runner can't run this contract at all;
  run(call)       runs one `Call` from its storage in a new instance, and gives a `Result`. Several threads may call it at once;
  idle(wasm)      the seconds that it takes to start and get to the point where a message would begin, or None;
  close()         removes its files.
`Interpreter` is ../runtime/wasm. `Compiled` is ../compiler with ../host. `Faulty` alters what another runner gives, to try the comparison."""
import collections, dataclasses, hashlib, os, shutil, socket, struct, subprocess, sys, tempfile, threading, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import program
from sequences import call as call_bytes, crypto_answer, jobs

GAS = 2 ** 62    # The gas of a call that isn't meant to run out
FUEL = 2 ** 62   # The interpreter's own limit of work, far more than GAS pays for
PAGES = 512      # The most pages of a contract's memory, for both

# How a call can end. A result has just one of these.
REPLY = 'reply'                    # The entry point returned, and `deallocate` after it
REFUSED = 'refused by the host'    # A host function refused, or a region was bad: the interpreter's `HOST`
TRAP = 'trap'                      # The contract's own code trapped
SPENT = 'out of gas'
ASKED = 'no answer'                # It asked the chain something that `Call.chain` has no answer to
MISSING = 'missing host function'  # It called a function that the interpreter's host doesn't have: `bls12_381_aggregate_g2`, `abort`
OUTSIDE = 'function left out'      # Compiled code only: it called a function that wasmc didn't compile (status 5)
DEEP = 'too many open calls'       # The limit of open calls or of the stack (the interpreter's, or status 4)
FUEL_GONE = 'out of fuel'          # The interpreter only
NO_ENTRY = 'no such entry point'
BROKEN = 'broken'                  # Anything else: a crash, a timeout, output that makes no sense. Never an expected end

@dataclasses.dataclass(frozen=True)
class Call:
    contract: str        # Its name, for the output
    step: str
    wasm: bytes
    entry: str           # The name of the export: instantiate, execute, query, migrate, ...
    args: tuple          # The bytes of each argument: env, info and message, or env and message
    storage: dict        # The whole storage before the call
    chain: dict          # The chain's answers, by request. sequences.cost says what gas each takes
    read_only: bool      # A query: writes are refused
    gas: int = GAS
    def key(self): return self.contract, self.step, self.entry

@dataclasses.dataclass(frozen=True)
class Result:
    end: str             # One of the above
    reply: bytes = None  # With REPLY only
    storage: dict = None # The whole storage after the call, however it ended, or None with ASKED and BROKEN. Nothing is rolled back
    left: int = None     # The gas that is left. 0 with SPENT
    asked: frozenset = frozenset()  # The requests that it made to the chain, each once
    why: str = None      # More about the end, or None if the runner can't tell. Compared only where both tell
    seconds: float = None  # How long the message took, starting processes included, and getting the contract ready not

class Interpreter:
    """The verified interpreter, a static binary, which gets an empty root and no network. As a caller does it, it runs a job, and runs it again
    with the answer whenever the contract asks the chain something. `seconds` is the time of the last run, which has all the answers."""
    def __init__(self, path, fuel=FUEL, timeout=60, name='interpreter'):
        self.name, self.fuel, self.timeout = name, fuel, timeout
        self.jail = tempfile.mkdtemp(); shutil.copy(path, self.jail + '/run'); os.chmod(self.jail + '/run', 0o755)
    def close(self): shutil.rmtree(self.jail)
    def prepare(self, wasm): return None
    def start(self, data):
        t = time.perf_counter()
        try: p = subprocess.run(['unshare', '-Urnpf', '--kill-child', '--root=' + self.jail, '/run'], input=data, capture_output=True, timeout=self.timeout)
        except subprocess.TimeoutExpired: return ['timeout'], self.timeout
        t = time.perf_counter() - t
        return ([f'status {p.returncode}'] if p.returncode else p.stdout.decode().splitlines()), t
    def idle(self, wasm): return self.start(jobs(wasm, [], {}, pages=PAGES, priced=True))[1]
    def run(self, call):
        answers, crypto = {}, {}
        while True:
            lines, seconds = self.start(jobs(call.wasm, [call_bytes(call.entry, call.args, self.fuel, call.gas), b'\3'], call.storage, call.read_only, answers, pages=PAGES, priced=True, crypto=crypto))
            if lines[0] != 'module: ok' or len(lines) < 2: return Result(BROKEN, why=lines[0][:200], asked=frozenset(answers))
            if lines[-1].startswith('crypto '):
                request = bytes.fromhex(lines[-1][7:])
                if request in crypto: return Result(BROKEN, why='asked cosmwasm-crypto again', asked=frozenset(answers))
                crypto[request] = crypto_answer(request); continue
            if not lines[-1].startswith('query '): break
            request = bytes.fromhex(lines[-1][6:])
            if request not in call.chain or request in answers: return Result(ASKED, asked=frozenset(answers) | {request}, seconds=seconds)
            answers[request] = call.chain[request]
        asked = frozenset(answers)
        if lines[1] == 'error: no such function': return Result(NO_ENTRY, storage=self.entries(lines[2:]), asked=asked, left=call.gas, seconds=seconds)
        if len(lines) < 4 or not lines[2].startswith('gas ') or lines[-1] != 'ok': return Result(BROKEN, why=repr(lines[1:3])[:200], asked=asked)
        end, _, rest = lines[1].partition(' '); end = end.rstrip(':')
        more = dict(storage=self.entries(lines[3:]), left=int(lines[2][4:]), asked=asked, seconds=seconds)
        if end == 'ok': return Result(REPLY, reply=bytes.fromhex(rest), **more)
        if end != 'trap': return Result(BROKEN, why=lines[1][:200], asked=asked)
        special = {'refused by the host': REFUSED, 'out of gas': SPENT, 'out of fuel': FUEL_GONE, 'host function not done yet': MISSING,
            'call stack exhausted': DEEP, 'value stack exhausted': DEEP}
        return Result(special.get(rest, TRAP), why=rest, **more)
    def entries(self, lines):
        pairs = [l.split(' ') for l in lines[:-1]]; out = {bytes.fromhex(k): bytes.fromhex(v) for _, k, v in pairs}
        assert len(out) == len(pairs), 'a key twice'
        return out

class Compiled:
    """Contracts compiled by `wasmc`, with the host program `../host`. Both are static binaries, and each gets an empty root and no network. The program
    has the host's socket as descriptor 3, and all of a call comes from the host. A program is for one contract and one entry point, and does for all calls of it.

    What the host can't tell is None in the result: which trap it was if the program's own code trapped, and in that case mostly also the gas that was left.
    `seconds` is from starting both to the end of both. Compiling isn't in it."""
    ENTRIES = ('instantiate', 'execute', 'query', 'migrate', 'sudo', 'reply')
    # Gives the socket the number 3, and has a write to a host that is gone fail, in place of ending the program with a signal.
    AS_3 = 'trap "" PIPE; n=$1; shift; if [ $n != 3 ]; then exec 3<&$n; eval "exec $n<&-"; fi; exec "$@"'
    def __init__(self, wasmc, host, timeout=60, name='compiled'):
        self.name, self.timeout, self.dir = name, timeout, tempfile.mkdtemp(); self.wasmc = self.jail(wasmc, 'wasmc'); self.host = self.jail(host, 'host')
        self.programs, self.exports, self.lock = {}, {}, threading.Lock()
    def jail(self, path, name):
        d = f'{self.dir}/{name}'; os.mkdir(d); shutil.copy(path, d + '/run'); os.chmod(d + '/run', 0o755); return d
    def close(self): shutil.rmtree(self.dir)
    def compile(self, wasm, entry):
        """The program's folder, or what wasmc says."""
        key = hashlib.sha256(wasm).hexdigest()[:24], entry
        with self.lock:
            if key not in self.programs:
                p = subprocess.run(['unshare', '-Urnpf', '--kill-child', '--root=' + self.wasmc, '/run'], input=entry.encode() + b'\n' + wasm, capture_output=True, timeout=300)
                if p.returncode: self.programs[key] = None, f'wasmc: status {p.returncode}'
                else:
                    path = f'{self.dir}/program'; open(path, 'wb').write(p.stdout); self.programs[key] = self.jail(path, '-'.join(key)), None
            return self.programs[key]
    def prepare(self, wasm):
        self.exports[wasm] = there = program.Module(wasm).exports
        return next((self.compile(wasm, e)[1] for e in self.ENTRIES if e in there), 'no entry point')
    def start(self, folder, data):
        """The host's status and lines, the program's status, and the seconds."""
        ours, theirs = socket.socketpair(); t = time.perf_counter(); limit = t + self.timeout; both = []
        try:
            for s, d, more in ((ours, self.host, dict(stdin=subprocess.PIPE, stdout=subprocess.PIPE)), (theirs, folder, dict(stdin=subprocess.DEVNULL, stdout=subprocess.PIPE))):
                n = s.fileno(); both.append(subprocess.Popen(['bash', '-c', self.AS_3, 'as_3', str(n), 'unshare', '-Urnpf', '--kill-child', '--root=' + d, '/run'],
                    stderr=subprocess.STDOUT, pass_fds=(n,), **more))
            # Each has to see when the other is gone.
            ours.close(); theirs.close()
            out = both[0].communicate(data, self.timeout)[0]; said = both[1].communicate(timeout=max(0.1, limit - time.perf_counter()))[0]
            t = time.perf_counter() - t
            return both[0].returncode, out.decode(errors='replace').splitlines() + [f'the program said {l}' for l in said.decode(errors='replace').splitlines()], both[1].returncode, t
        except subprocess.TimeoutExpired: return 'timeout', [], 'timeout', self.timeout
        finally:
            ours.close(); theirs.close()
            for p in both:
                if p.poll() is None: p.kill(); p.communicate()
    def run(self, call):
        if call.entry not in self.exports[call.wasm]: return Result(NO_ENTRY, storage=dict(call.storage), left=call.gas)
        folder, wrong = self.compile(call.wasm, call.entry)
        if wrong: return Result(BROKEN, why=wrong)
        answers, crypto = {}, {}
        while True:
            data = jobs(call.wasm, [call_bytes(call.entry, call.args, FUEL, call.gas), b'\3'], call.storage, call.read_only, answers, pages=PAGES, priced=True, crypto=crypto)
            status, lines, left, seconds = self.start(folder, data); broken = lambda: Result(BROKEN, why=f'host {status}, program {left}, {lines[:3]}'[:300], asked=frozenset(answers))
            if status != 0 or len(lines) < 2 or lines[0] != 'module: ok': return broken()
            if lines[-1].startswith('crypto '):
                request = bytes.fromhex(lines[-1][7:])
                if left != 2 or request in crypto: return broken()
                crypto[request] = crypto_answer(request); continue
            if not lines[-1].startswith('query '): break
            request = bytes.fromhex(lines[-1][6:])
            if left != 2: return broken()
            if request not in call.chain or request in answers: return Result(ASKED, asked=frozenset(answers) | {request}, seconds=seconds)
            answers[request] = call.chain[request]
        if lines[-1] != 'ok': return broken()
        gas = int(lines[2][4:]) if lines[2].startswith('gas ') else None
        more = dict(storage=Interpreter.entries(self, lines[2 if gas is None else 3:]), asked=frozenset(answers), seconds=seconds)
        end, _, rest = lines[1].partition(' ')
        if end == 'ok' and left == 0 and gas is not None: return Result(REPLY, reply=bytes.fromhex(rest), left=gas, **more)
        if end == 'trap:' and left == (3 if rest == 'out of gas' else 2) and gas is not None:
            return Result({'refused by the host': REFUSED, 'out of gas': SPENT, 'host function not done yet': MISSING}.get(rest, TRAP), why=rest, left=gas, **more)
        if lines[1] == 'ended' and left in (2, 3, 4, 5): return Result({2: TRAP, 3: SPENT, 4: DEEP, 5: OUTSIDE}[left], left=0 if left == 3 else gas, **more)
        return broken()
    def idle(self, wasm): return None

def flipped(b): return bytes([b[0] ^ 1]) + b[1:]
def first(d): return min(d)
SAID = dict(reply=None, why=None)
# Each fault: what the comparison has to blame, whether it is only there with little gas, and what becomes of a result, or None where it can't be planted.
FAULTS = {
    'a bit of the reply': ('reply', False, lambda r: r.reply and {'reply': flipped(r.reply)}),
    "the reply's last byte is gone": ('reply', False, lambda r: r.reply and {'reply': r.reply[:-1]}),
    'a value in the storage': ('storage', False, lambda r: r.storage and {'storage': {**r.storage, first(r.storage): r.storage[first(r.storage)] + b'x'}}),
    'an entry of the storage is gone': ('storage', False, lambda r: r.storage and {'storage': {k: v for k, v in r.storage.items() if k != first(r.storage)}}),
    'an entry too many in the storage': ('storage', False, lambda r: r.storage is not None and {'storage': {**r.storage, b'\xff planted': b''}}),
    '1 gas too much left': ('gas', False, lambda r: r.left is not None and {'left': r.left + 1}),
    '1 gas too little left': ('gas', False, lambda r: r.left and {'left': r.left - 1}),
    'refused in place of a reply': ('ending', False, lambda r: r.end == REPLY and {**SAID, 'end': REFUSED}),
    'a trap in place of a refusal': ('ending', False, lambda r: r.end == REFUSED and {**SAID, 'end': TRAP}),
    'a reply in place of a refusal': ('ending', False, lambda r: r.end == REFUSED and {'why': None, 'end': REPLY, 'reply': b'{}'}),
    'a crash': ('ending', False, lambda r: {**SAID, 'end': BROKEN, 'storage': None, 'left': None}),
    'a request to the chain is not told': ('requests', False, lambda r: r.asked and {'asked': frozenset()}),
    'an excuse: too many open calls': ('ending', False, lambda r: {**SAID, 'end': DEEP}),
    'an excuse: out of fuel': ('ending', False, lambda r: {**SAID, 'end': FUEL_GONE}),
    'an excuse: a missing host function': ('ending', False, lambda r: {**SAID, 'end': MISSING}),
    'an excuse: a function left out': ('ending', False, lambda r: {**SAID, 'end': OUTSIDE}),
    'gas runs out 1 too early': ('ending', True, None),
    'gas runs out 1 too late': ('ending', True, None),
}

class Faulty:
    """Another runner whose results are altered, on purpose, for a share of the calls. `planted` has the keys of the calls that were altered."""
    def __init__(self, inner, fault, share=0.3, seed=1):
        self.inner, self.fault, self.share, self.seed, self.planted = inner, fault, share, seed, set(); self.name = f'faulty ({fault})'
        self.blames, self.tight, self.change = FAULTS[fault]
    def prepare(self, wasm): return self.inner.prepare(wasm)
    def idle(self, wasm): return self.inner.idle(wasm)
    def close(self): self.inner.close()
    def chosen(self, call):
        h = hashlib.sha256(repr((self.seed, self.fault, call.key())).encode()).digest()
        return struct.unpack('<I', h[:4])[0] < self.share * 2 ** 32
    def run(self, call):
        if not self.chosen(call): return self.inner.run(call)
        if self.tight:
            if call.gas == GAS: return self.inner.run(call)
            early = self.fault.endswith('early'); true = self.inner.run(call)
            other = self.inner.run(dataclasses.replace(call, gas=call.gas + (-1 if early else 1)))
            if other.end != true.end: self.planted.add(call.key())
            return dataclasses.replace(other, left=0)
        r = self.inner.run(call); change = self.change(r)
        if not change: return r
        self.planted.add(call.key()); return dataclasses.replace(r, **change)
