"""rogue_host.py [--only NAME] [--pages N] [--wasmc WASMC | PROGRAM [ARG..]]: a host that misbehaves as a script says, to try compiled programs with (../compiler/HOST.md).

With PROGRAM, a static binary that makes at least one host call, it runs that in an empty root without network, once for each scenario, with the socket as
descriptor `Format.DESCRIPTOR`, and says for each whether it ended as it has to. A program may make its host call at once, or say first that it has begun, as one
that runs a contract does. Then the host has it allocate three regions, stores `{}` in each, and calls the entry point. The script is for the first host call, wherever
that comes, and later ones get a plain answer. The scenarios assume a memory of --pages pages (1). Those that have to end well also assume a program that
takes 7 as the result of its host call and goes on; a real contract may trap on that.

With --wasmc it has that compile a small contract, whose entry point reads from the storage, and tries the program that it gets.

Without these it tries itself on a small client in this file, in three rounds (--round takes just one): `plain`, a careful client that calls the host at once, and `contract`, the
same one waiting to be called, which both have to come through every scenario, and `trusting`, which makes no checks and has to be caught.

The messages are those of "The messages" in HOST.md and of wasmc/specs/Messages.antt. Everything about their bytes is in `Format`.

A scenario is a script, a list of what the host does in the first host call, and the end that the program must come to:
  ('take', p, n)      asks for n bytes of memory from p on, and reads them    ('put', p, data)   puts data there
  ('call', which, a, more)  calls a function of the program with the argument a and `more` gas than is left, and waits until it returns
  ('give', v, more)   the host call is done, with the result v, and `more` gas than is left. `more` is mostly 0; 'most' is all the gas there can be, and
                      'before' what was left when the host call began
  ('trap',) ('spent',)  end the run                                           ('raw', bytes)     any bytes
  ('short', step, n)  only the first n bytes of the message that `step` sends, and then the socket is closed
  ('endless', step)   the same step again and again, until the program stops, or LIMIT times
  ('close',)          closes the socket                                       ('silent',)        sends nothing, and keeps the socket open"""
import argparse, os, shutil, socket, struct, subprocess, sys, tempfile

class Format:
    """The messages: six words of 64 bits, little-endian, and for `put` the bytes after them. What the program sends for a `take` is just the bytes."""
    KIND = socket.SOCK_STREAM  # With MSG_WAITALL a short message then shows as fewer bytes, when the other side is gone.
    DESCRIPTOR = 3
    WORDS = struct.Struct('<6Q')
    # The first word from the program is the number of a host function, or one of these: `returned`, r, 0, 0, 0, gas and `begun`, 0, 0, 0, 0, gas.
    RETURNED, BEGUN = 0, 255
    # The first word from the host
    TAKE, PUT, CALL, GIVE, TRAP, SPENT = 1, 2, 3, 4, 5, 6
    ALLOCATE, ENTRY, DEALLOCATE = 0, 1, 2  # What the host can call
    MOST = 64                              # The most messages from the host in one host call, the last included
    # How the program exits. BROKEN is for a lost connection and for a host that breaks the rules.
    EXIT_FINE, EXIT_TRAP, EXIT_SPENT, EXIT_BROKEN = 0, 2, 3, 6
    @classmethod
    def words(c, *w): return c.WORDS.pack(*w, *[0] * (6 - len(w)))

F = Format
LIMIT = 20_000          # So many requests are endless
PATIENCE = 10           # Seconds. A program that doesn't end is stopped after these
QUIET = 2               # So long a silent host watches that the program waits
FINE, TRAP, SPENT, GONE, WAITS = 'fine', 'trap', 'out of gas', 'host gone', 'still waiting'
give = ('give', 7, 0)

def scenarios(pages):
    end = pages * 65536; size = F.WORDS.size; put = ('put', 32, b'hello')
    return {
        'a good host': ([('take', 0, 16), put, give], FINE),
        'up to the last byte': ([('take', end - 1, 1), ('put', end - 1, b'x'), give], FINE),
        'nothing, at the end of memory': ([('take', end, 0), ('put', end, b''), give], FINE),
        'the call is refused': ([('trap',)], TRAP),
        'the gas is not enough': ([('spent',)], SPENT),
        'take: one byte past the end': ([('take', end - 7, 8), give], TRAP),
        'take: from past the end': ([('take', end + 1, 0), give], TRAP),
        'take: the address and length wrap at 2^32': ([('take', 2 ** 32 - 8, 16), give], TRAP),
        'take: the address wraps at 2^64': ([('take', 2 ** 64 - 8, 16), give], TRAP),
        'take: 4 GiB': ([('take', 0, 2 ** 32 - 1), give], TRAP),
        'put: one byte past the end': ([('put', end - 7, b'x' * 8), give], TRAP),
        'put: the address and length wrap at 2^32': ([('put', 2 ** 32 - 8, b'x' * 16), give], TRAP),
        'put: the address wraps at 2^64': ([('put', 2 ** 64 - 8, b'x' * 16), give], TRAP),
        'more gas than was left': ([('give', 7, 1)], GONE),
        'all the gas there can be': ([('give', 7, 'most')], GONE),
        'call: a good one in the middle': ([('take', 0, 16), ('call', F.ALLOCATE, 8, 0), put, give], FINE),
        'call: a function that is not there': ([('call', 3, 8, 0), give], GONE),
        'call: of the number just 32 bits count': ([('call', 2 ** 32, 8, 0), give], FINE),
        'call: more gas than was left': ([('call', F.ALLOCATE, 8, 1), give], GONE),
        'the gas from before a call, which used some': ([('call', F.ALLOCATE, 8, 0), ('give', 7, 'before')], GONE),
        'an order that there is not': ([('raw', F.words(99))], GONE),
        'of an order\'s number just 32 bits count, and this leaves no gas': ([('raw', F.words(2 ** 32 + F.GIVE, 7))], SPENT),
        'an order of all ones': ([('raw', b'\xff' * size)], GONE),
        'half an order': ([('short', ('take', 0, 8), size // 2)], GONE),
        'one byte': ([('short', give, 1)], GONE),
        'put: fewer bytes than it says': ([('short', ('put', 0, b'x' * 100), size + 40)], GONE),
        'closed at once': ([('close',)], GONE),
        'closed after a good order': ([('take', 0, 16), ('close',)], GONE),
        'closed in place of taking the bytes': ([('raw', F.words(F.TAKE, 0, end)), ('close',)], GONE),
        f'exactly {F.MOST} messages': ([put] * (F.MOST - 1) + [give], FINE),
        f'{F.MOST + 1} messages': ([put] * F.MOST + [give], GONE),
        'take without end': ([('endless', ('take', 0, 8))], GONE),
        'take nothing without end': ([('endless', ('take', 0, 0))], GONE),
        'put without end': ([('endless', ('put', 0, b'x' * 8))], GONE),
        'silence': ([('silent',)], WAITS),
    }

class Gone(Exception): pass
class Wrong(Exception): """The program broke the rules of the talk."""

class Host:
    """Plays a script on a socket. `orders` is how many whole orders were given, `asked` whether the program made a host call, and `wrong` what it did against the rules."""
    def __init__(self, sock, script): self.sock, self.script, self.orders, self.gas, self.before, self.asked, self.wrong = sock, script, 0, 0, 0, False, None
    def read(self, n):
        out = b''
        while len(out) < n:
            try: got = self.sock.recv(min(n - len(out), 1 << 16))
            except ConnectionResetError: got = b''
            if not got: raise Gone(f'after {len(out)} of {n} bytes')
            out += got
        return out
    def hear(self):
        what, *args, gas = F.WORDS.unpack(self.read(F.WORDS.size)); self.gas = gas; return what, args
    def with_gas(self, more): return 2 ** 64 - 1 if more == 'most' else self.before if more == 'before' else self.gas + more
    def message(self, step):
        what = step[0]
        if what == 'take': return F.words(F.TAKE, step[1], step[2])
        if what == 'put': return F.words(F.PUT, step[1], len(step[2])) + step[2]
        if what == 'call': return F.words(F.CALL, step[1], *step[2] if isinstance(step[2], list) else (step[2], 0, 0), self.with_gas(step[3]))
        if what == 'give': return F.words(F.GIVE, step[1], 0, 0, 0, self.with_gas(step[2]))
        return F.words({'trap': F.TRAP, 'spent': F.SPENT}[what]) if what != 'raw' else step[1]
    def play(self, step):
        """Gives what the program answered: the bytes, or what its function returned."""
        what = step[0]
        if what == 'close': raise Gone('closed by the script')
        if what == 'silent':
            self.sock.settimeout(QUIET)
            try: got = self.sock.recv(1)
            except TimeoutError: raise Gone(WAITS)
            if got: raise Wrong('it spoke out of turn')
            raise Gone('the program gave up')
        if what == 'endless':
            for _ in range(LIMIT): self.play(step[1])
            raise Gone(f'the program did as told {LIMIT} times')
        if what == 'short': self.sock.sendall(self.message(step[1])[:step[2]]); raise Gone('closed by the script')
        self.sock.sendall(self.message(step)); self.orders += 1
        if what == 'take': return self.read(step[2])
        if what == 'call':
            gas = self.with_gas(step[3])
            while True:
                said, args = self.hear()
                if self.gas > gas: raise Wrong('it says that more gas is left than it had')
                if said == F.RETURNED: return args[0]
                self.answer(said); gas = self.gas
    def answer(self, said):
        """A host call: the script for the first, and 7 for others."""
        if said in (F.RETURNED, F.BEGUN): raise Wrong(f'it said {said} out of turn')
        first, self.asked = not self.asked, True
        if first: self.before = self.gas
        for step in self.script if first else [give]: self.play(step)
    def contract(self):
        """Runs the entry point as HOST.md says, with `{}` for each argument."""
        regions = []
        for _ in range(3):
            r = self.play(('call', F.ALLOCATE, 2, 0)); at, room, _ = struct.unpack('<3I', self.play(('take', r, 12)))
            if room < 2: raise Wrong('its allocate gave a region without room')
            self.play(('put', at, b'{}')); self.play(('put', r + 8, struct.pack('<I', 2))); regions.append(r)
        self.play(('call', F.ENTRY, regions, 0)); self.play(('give', 0, 0))
    def serve(self):
        """Gives how the talk ended."""
        try:
            said, _ = self.hear()
            if said == F.BEGUN: self.contract()
            else: self.answer(said)
            while True: self.answer(self.hear()[0])
        except Wrong as e: self.wrong = str(e); return self.wrong
        except (Gone, BrokenPipeError, ConnectionResetError) as e: return str(e)
        except TimeoutError: return 'the program said nothing'
        finally: self.sock.close()

def run(command, script, patience=PATIENCE):
    """Starts a program with a socket to this host, and plays the script. Gives its exit status (None if it had to be stopped), its output and the host."""
    mine, its = socket.socketpair(socket.AF_UNIX, F.KIND); mine.settimeout(patience)
    # The shell moves the socket to the descriptor that the program expects.
    p = subprocess.Popen(['sh', '-c', f'trap "" PIPE; exec "$@" {F.DESCRIPTOR}<&{its.fileno()}', 'sh', *command], pass_fds=[its.fileno()], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    its.close(); host = Host(mine, script); host.how = host.serve()
    try: out, _ = p.communicate(timeout=patience); return p.returncode, out, host
    except subprocess.TimeoutExpired: p.kill(); out, _ = p.communicate(); return None, out, host

def ended(status, out, host):
    if host.wrong: return host.wrong
    if not host.asked: return f'made no host call, status {status}'
    if host.how == WAITS: return WAITS
    got = {None: 'had to be stopped', F.EXIT_FINE: FINE, F.EXIT_TRAP: TRAP, F.EXIT_SPENT: SPENT, F.EXIT_BROKEN: GONE}.get(status, f'status {status}')
    return got + ', and printed' if got != FINE and out else got  # Nothing may be printed unless all went well.

def tried(command, pages, only=None, patience=PATIENCE):
    """Each scenario: (name, what the program must do, what it did, the host)."""
    for name, (script, want) in scenarios(pages).items():
        if only and name != only: continue
        status, out, host = run(command, script, patience); yield name, want, ended(status, out, host), host

# ---- A client to try it with

def client(kind):
    """A program of one page. `plain` makes one host call and prints its result. `contract` says that it has begun, and makes the host call in its entry point.
    `trusting` is plain, and doesn't check what the host asks."""
    s = socket.socket(fileno=F.DESCRIPTOR); memory = bytearray(65536); gas = 10 ** 6; heap = 1024; trusting = kind == 'trusting'
    def end(status): sys.stdout.flush(); os._exit(status)
    def broken():
        if not trusting: end(F.EXIT_BROKEN)
    def read(n):
        out = b''
        while len(out) < n:
            got = s.recv(min(n - len(out), 1 << 16), socket.MSG_WAITALL)
            if not got: broken(); return out + bytes(min(n, 1 << 20) - len(out))
            out += got
        return out
    def function(which, a):
        nonlocal gas, heap
        gas -= 100
        if which == F.ENTRY: return talk(7, a)
        if which != F.ALLOCATE: return 0
        r = heap; heap += 12 + a; memory[r:r + 12] = struct.pack('<3I', r + 12, a, 0); return r
    def talk(*said):
        """Says this, and does what the host tells until it gives a result."""
        nonlocal gas
        s.sendall(F.words(*said, *[0] * (5 - len(said)), gas)); told = 0
        while True:
            what, a, b, c, d, left = F.WORDS.unpack(read(F.WORDS.size)); told += 1
            if told > F.MOST: broken()
            what %= 2 ** 32
            if what in (F.TAKE, F.PUT, F.CALL): a %= 2 ** 32
            if what in (F.TAKE, F.PUT): b %= 2 ** 32
            if what in (F.TAKE, F.PUT):
                if a + b > len(memory) and not trusting: end(F.EXIT_TRAP)
                if what == F.TAKE: s.sendall(memory[a:a + b])
                else: memory[a:a + b] = read(b)
            elif what in (F.CALL, F.GIVE):
                if left > gas or what == F.CALL and a > F.DEALLOCATE: broken()
                gas = left
                if gas <= 0: end(F.EXIT_SPENT)
                if what == F.GIVE: return a
                r = function(a, b); s.sendall(F.words(F.RETURNED, r, 0, 0, 0, max(gas, 0)))
            elif what == F.TRAP: end(F.EXIT_TRAP)
            elif what == F.SPENT: end(F.EXIT_SPENT)
            else: broken()
    try: print(talk(F.BEGUN) if kind == 'contract' else talk(7, 1)); end(F.EXIT_FINE)
    except OSError: end(F.EXIT_BROKEN)

def main():
    if sys.argv[1:2] == ['--client']: return client(sys.argv[2])
    p = argparse.ArgumentParser(); p.add_argument('--only'); p.add_argument('--pages', type=int, default=1); p.add_argument('--round', choices=('plain', 'contract', 'trusting'))
    p.add_argument('--wasmc'); p.add_argument('program', nargs='?'); p.add_argument('arg', nargs='*'); a = p.parse_args()
    if a.only and a.only not in scenarios(a.pages): sys.exit(f'--only: one of {list(scenarios(a.pages))}')
    def careful(command, pages):
        """Whether each scenario ends as it has to"""
        fine = all_ = 0
        for name, want, got, host in tried(command, pages, a.only):
            all_ += 1; fine += want == got; print('pass' if want == got else 'FAIL', f'{name}: {got}' + ('' if want == got else f', but it has to be: {want}'), f'({host.orders} orders; {host.how})')
        print(f'{fine} of {all_} as they have to be'); return fine == all_
    if a.wasmc:
        from host import BUMP, FREE, KEYS, build, const, get
        wasm = build([('db_read', 1, 1)], [('allocate', 1, 1, 1, BUMP + get(1)), FREE, ('run', 3, 1, 0, const(16) + b'\x10\0\x1a' + get(0))], (1024,), KEYS)
        with tempfile.NamedTemporaryFile(delete=False) as f: f.write(subprocess.run([a.wasmc], input=b'run\n' + wasm, capture_output=True, check=True).stdout)
        a.program, a.pages = f.name, 2
    if a.program:
        jail = tempfile.mkdtemp(); shutil.copy(a.program, jail + '/run'); os.chmod(jail + '/run', 0o755)
        try: return not careful(['unshare', '-Urnpf', '--kill-child', '--root=' + jail, '/run', *a.arg], a.pages)
        finally:
            shutil.rmtree(jail)
            if a.wasmc: os.unlink(a.program)
    ok = True
    for kind in [a.round] if a.round else ['plain', 'contract', 'trusting']:
        command = [sys.executable, '-I', os.path.abspath(__file__), '--client', kind]
        if kind != 'trusting': print(f'the careful client, {kind}:'); ok &= careful(command, 1); continue
        # It is caught where it doesn't end as it has to. It can come through where no check of its own is needed.
        caught = {name: (want, got) for name, want, got, _ in tried(command, 1, a.only, 2) if want != got}
        needed = [n for n, (_, want) in scenarios(1).items() if (n.startswith(('take:', 'put:')) and want == TRAP or 'gas' in n and want == GONE or 'call: ' in n and want == GONE or n.startswith(str(F.MOST + 1)))
            and (not a.only or n == a.only)]
        missed = [n for n in needed if n not in caught]; ok &= not missed
        print(f'the trusting client is caught in {len(caught)} scenarios:', '; '.join(f'{n} ({got})' for n, (_, got) in caught.items()))
        print(f'{len(needed)} scenarios are about a check that it lacks, and it is missed in {len(missed)} of them', *missed)
    return not ok

if __name__ == '__main__': sys.exit(main())
