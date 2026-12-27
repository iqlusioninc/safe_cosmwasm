"""runners.py: the things that can run one message of a contract, behind one interface, for contracts.py.

A runner has
  name            for the output;
  prepare(wasm)   gets a contract ready, once, before its calls. It gives None, or why the runner can't run this contract at all;
  run(call)       runs one `Call` from its storage in a new instance, and gives a `Result`. Several threads may call it at once;
  idle(wasm)      the seconds that it takes to start and get to the point where a message would begin, or None;
  close()         removes its files.
`Interpreter` is ../runtime/wasm. `Faulty` alters what another runner gives, to try the comparison. `Compiled` is where compiled contracts
plug in: its docstring says what it has to do, and nothing else in tools/ needs to change for it."""
import collections, dataclasses, hashlib, os, shutil, struct, subprocess, sys, tempfile, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from sequences import call as call_bytes, jobs

GAS = 2 ** 62    # The gas of a call that isn't meant to run out
FUEL = 2 ** 62   # The interpreter's own limit of work, far more than GAS pays for
PAGES = 512      # The most pages of a contract's memory, for both

# How a call can end. A result has just one of these.
REPLY = 'reply'                    # The entry point returned, and `deallocate` after it
REFUSED = 'refused by the host'    # A host function refused, or a region was bad: the interpreter's `HOST`
TRAP = 'trap'                      # The contract's own code trapped
SPENT = 'out of gas'
ASKED = 'no answer'                # It asked the chain something that `Call.chain` has no answer to
MISSING = 'missing host function'  # It called a function that the interpreter's host doesn't have: checks of signatures, bls12_381_*, `abort`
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
        answers = {}
        while True:
            lines, seconds = self.start(jobs(call.wasm, [call_bytes(call.entry, call.args, self.fuel, call.gas), b'\3'], call.storage, call.read_only, answers, pages=PAGES, priced=True))
            if lines[0] != 'module: ok' or len(lines) < 2: return Result(BROKEN, why=lines[0][:200], asked=frozenset(answers))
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
    """STUB: contracts compiled by wasmc, once the compiled program can call its host with the messages of ../compiler/HOST.md. Until then `prepare` raises NotImplementedError.

    __init__(wasmc, host) gets the paths of the compiler and of the host program.

    prepare(wasm) compiles the contract, once, and keeps the program by the contract's hash. It gives None, or a string if wasmc refuses the
    whole module (exit status 1). contracts.py takes that as expected only if survey.py finds a reason too. Time spent here isn't in `seconds`.
    A program that runs a contract says first that it has begun, and gets everything of the call from the host. So one program does for all calls.

    run(call) starts the program and the host with a socket pair between them, the program's end as descriptor 3, and has the host do all that `enter` in ../runtime/wasm/src/job.rt does, all of it from the one amount `call.gas`:
    call `allocate` for each argument in order, fill the region that it gives, call the entry point with the regions' addresses, read the region of the
    reply (which has a price, `gas::region`; at most 2^26 bytes), and call `deallocate` on it. Writing an argument is free. A bad region, an address of 0 from
    `allocate`, or a missing `deallocate` is REFUSED. The memory begins as the module says and may have at most PAGES pages. The prices of the storage and of addresses
    are sequences.PRICES, in the order of `Prices` in gas.rt, the price of an answer is sequences.cost(answer), the chain's prefix is `cosmwasm`,
    and the host also takes the flat gas::HOST_CALL for each host call: the program pays only for its own instructions.
    `call.read_only` makes writes and removals REFUSED. It then gives a `Result` with
      end      from the program's exit status and what the host knows:
               0 REPLY; 2 TRAP, or REFUSED, MISSING or ASKED if the host ended the call for that reason, which only the host can tell;
               3 SPENT, also when the host said `spent`; 4 DEEP; 5 OUTSIDE. 6, for a host that broke the rules or was lost, a signal, a timeout or any other
               status: BROKEN with `why`;
      reply    the bytes of the reply, with REPLY only;
      storage  the host's whole storage after the call, a dict from bytes to bytes, also after a trap: what was written before it stays;
      left     the gas that is left at the end. With REPLY it is what the program said last, when `deallocate` returned, and with SPENT 0. A program that exits
               with 2 doesn't tell its gas, and the host only knows what was left at the last message. So give None then: contracts.py counts
               such a call as `not told` and not as equal, if the rest is the same;
      asked    each different request that came to `query_chain`. An answer comes from `call.chain`. If it has none, the end is ASKED and `storage` is None;
      why      the interpreter's words for a trap (`trap_message` in job.rt), or None: exit status 2 doesn't tell which trap it was;
      seconds  from starting the program (and the host, if each call starts one) to the end of both.
    Both processes have to run in an empty root without network and with a timeout, as `Interpreter.start` does it.

    idle(wasm) gives the seconds of a run that does nothing in the contract, or None.
    Two runs of one call have to give the same result, and calls may not see each other's memory or storage."""
    name = 'compiled'
    def __init__(self, wasmc=None, host=None): self.wasmc, self.host = wasmc, host
    def prepare(self, wasm): raise NotImplementedError('compiled contracts can\'t call their host yet: see Compiled in tools/runners.py')
    def run(self, call): raise NotImplementedError
    def idle(self, wasm): return None
    def close(self): pass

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
