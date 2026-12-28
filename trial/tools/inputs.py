"""inputs.py: reads the calls that `harness seq`, `harness drive` and `harness probe` recorded, for contracts.py."""
import collections, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import survey
from runners import Call
from sequences import parse

# What cosmwasm-vm gave: the reply, or None if it refused; the storage and the requests, or None if they weren't recorded; the gas that it took.
Want = collections.namedtuple('Want', 'reply storage gas asked')

def sequences_of(folder, path):
    code, out = {}, []
    for line in open(path):
        name, step, entry, args, before, after, want, chain, inside, outside = line.rstrip('\n').split(' ')  # An empty reply is an empty field
        if name not in code: code[name] = open(f'{folder}/contracts/{name}.wasm', 'rb').read()
        chain = parse(chain); reply = None if want == 'error' else bytes.fromhex(want)
        call = Call(name, step, code[name], entry, tuple(bytes.fromhex(a) for a in args.split(',')), parse(before), chain, entry == 'query')
        out.append((call, Want(reply, parse(after), int(inside) + int(outside), frozenset(chain))))
    return out

def probes(work):
    """harness and chain.py run 500 calls in one instance, whose memory of 900 pages is enough for them. Here each call has a new instance, and 40 pages are
    enough. wasmc takes at most 512, so the contract's memory is made that small. It never reads the memory's size, so nothing else changes."""
    wasm = open(work + '/probe.wasm', 'rb').read(); old = survey.section(5, b'\1\0' + survey.u(900)); assert wasm.count(old) == 1
    wasm = wasm.replace(old, survey.section(5, b'\1\0' + survey.u(40))); chains = [parse(l.strip()) for l in open(work + '/probe.err')]; out = []
    for i, line in enumerate(open(work + '/probe.txt')):
        entry, m, want, gas = line.split(); m = bytes.fromhex(m[1:])
        args = (b'{}', m) if entry in ('query', 'migrate') else (b'{}', b'{}', m)
        out.append((Call('probe', str(i), wasm, entry, args, {}, chains[i // 500], entry == 'query'), Want(None if want == 'error' else bytes.fromhex(want[3:]), {}, int(gas), None)))
    return out

def heavy(work):
    """Messages of CosmWasm's cyberpunk contract that compute much: argon2 at two costs. cosmwasm-vm's results weren't recorded for these."""
    import json
    said = lambda x: json.dumps(x, separators=(',', ':')).encode(); names = sorted(n for n in os.listdir(work + '/contracts') if n.startswith('cyberpunk'))
    env = said({'block': {'height': 12345, 'time': '1571797419879305533', 'chain_id': 'cosmos-testnet-14002'}, 'transaction': {'index': 3},
        'contract': {'address': 'cosmwasm1jpev2csrppg792t22rn8z8uew8h3sjcpglcd0qv9g8gj8ky922tscp8avs'}})
    info = said({'sender': 'cosmwasm1pgm8hyk0pvphmlvfjc8wsvk4daluz5tgrw6pu5mfpemk74uxnx9qlm3aqg', 'funds': []})
    return [(Call(n[:-5], f'argon2 {m} {t}', open(f'{work}/contracts/{n}', 'rb').read(), 'execute', (env, info, said({'argon2': {'mem_cost': m, 'time_cost': t}})), {}, {}, False), None)
        for n in names for m, t in ((64, 5), (256, 20))]

def read_inputs(work, names):
    read = {'seq': lambda: sequences_of(work, work + '/seq.txt'), 'drive': lambda: sequences_of(work + '/drive', work + '/drive/seq.txt'), 'probe': lambda: probes(work), 'heavy': lambda: heavy(work),
            'signatures': lambda: sequences_of(work + '/signatures', work + '/signatures/seq.txt'), 'bls': lambda: sequences_of(work + '/bls', work + '/bls/seq.txt')}
    return {n: read[n]() for n in names}
