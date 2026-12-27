"""argon2.py WASMC INTERPRETER HARNESS DIR CONTRACT WASM-TOOLS [MEM_COST TIME_COST]: runs the argon2 message of CosmWasm's cyberpunk contract
compiled by WASMC, in Wasmer's singlepass and in the interpreter, and compares the replies, the gas and the time.
To need no host, it replaces the contract's imports by functions that trap, and adds an export `f`: this allocates and fills the
regions for the message, calls `execute`, and hashes the reply (FNV-1a, 64 bits). DIR needs wasmjob.py."""
import json, os, re, subprocess, sys, time
wasmc, interpreter, harness, work, contract, tools = sys.argv[1:7]; cost = [int(x) for x in sys.argv[7:9]] or [256, 20]
sys.path.insert(0, work); sys.path.insert(1, os.path.dirname(os.path.abspath(__file__)))
import wasmjob, compiled as c
c.compiler, c.interpreter, c.work, c.W = wasmc, interpreter, work, wasmjob
text = subprocess.run([tools, 'print', contract], capture_output=True, text=True, check=True).stdout; count = 0
def trapping(m):
    global count; count += 1
    return f'\n  (func (;{count - 1};) (type {m[1]}){m[2]} unreachable)'
text = re.sub(r'\n\s*\(import "env" "\w+" \(func \(;\d+;\) \(type (\d+)\)([^\n]*)\)\)(?=\n)', trapping, text); assert '(import' not in text
exports = {a: int(b) for a, b in re.findall(r'\(export "(\w+)" \(func (\d+)\)\)', text)}
last = max(int(k) for k in re.findall(r'\n  \(func (?:\$\S+ )?\(;(\d+);\)', text))
said = lambda x: json.dumps(x, separators=(',', ':')).encode()
env = said({'block': {'height': 12345, 'time': '1571797419879305533', 'chain_id': 'cosmos-testnet-14002'}, 'transaction': {'index': 3},
    'contract': {'address': 'cosmwasm1jpev2csrppg792t22rn8z8uew8h3sjcpglcd0qv9g8gj8ky922tscp8avs'}})
info = said({'sender': 'cosmwasm1pgm8hyk0pvphmlvfjc8wsvk4daluz5tgrw6pu5mfpemk74uxnx9qlm3aqg', 'funds': []})
body = []
for k, b in enumerate((env, info, said({'argon2': {'mem_cost': cost[0], 'time_cost': cost[1]}}))):
    body.append(f'(local.set {k} (call {exports["allocate"]} (i32.const {len(b)}))) (local.set 3 (i32.load (local.get {k})))')
    body += [f'(i32.store8 offset={at} (local.get 3) (i32.const {v}))' for at, v in enumerate(b)]
    body.append(f'(i32.store offset=8 (local.get {k}) (i32.const {len(b)}))')
body.append(f'''(local.set 3 (call {exports["execute"]} (local.get 0) (local.get 1) (local.get 2)))
  (local.set 0 (i32.load (local.get 3))) (local.set 1 (i32.add (local.get 0) (i32.load offset=8 (local.get 3))))
  (local.set 4 (i64.const -3750763034362895579))
  (block (loop (br_if 1 (i32.ge_u (local.get 0) (local.get 1)))
    (local.set 4 (i64.mul (i64.xor (local.get 4) (i64.load8_u (local.get 0))) (i64.const 1099511628211)))
    (local.set 0 (i32.add (local.get 0) (i32.const 1))) (br 0)))
  (local.get 4)''')
own = '  (func (export "f") (result i64) (local i32 i32 i32 i32 i64)\n  ' + '\n  '.join(body) + ')\n'
# As compiled.py's `run`: it gives a region of zeros, which the host always refuses, and then the interpreter tells the gas that is left.
own += (f'  (func (export "run") (result i32) (drop (call {last + 1})) (i64.store (i32.const 0) (i64.const 0)) (i64.store offset=8 (i32.const 0) (i64.const 0))'
    ' (i32.const 0))\n')
path = f'{work}/argon2.wasm'; end = text.rindex(')')
subprocess.run([tools, 'parse', '-', '-o', path], input=text[:end] + own + ')\n', text=True, check=True); m = open(path, 'rb').read()
GAS = 10 ** 13; before, both = c.outside([]); how, left = c.entered(m, before + GAS); spent = before + GAS - left - both; assert how == 'done', how
t = time.perf_counter(); exe = subprocess.run([wasmc], input=b'f %d 0\n' % GAS + m, capture_output=True, check=True).stdout; took = time.perf_counter() - t
program = f'{work}/argon2'; open(program, 'wb').write(exe); os.chmod(program, 0o755)
def best(run):
    times = []
    for _ in range(9): t = time.perf_counter(); got = run(); times.append(time.perf_counter() - t)
    return got, min(times)
mine = best(lambda: int(subprocess.run([program], capture_output=True, check=True).stdout) % 2 ** 64)
r = subprocess.run([harness, 'singlepass', path, '1'], capture_output=True, text=True, check=True).stdout.split(); theirs = int(r[0]) % 2 ** 64, float(r[1]) / 1e9
slow = best(lambda: int(c.interpreted(m, [])))
print(f'argon2 with mem_cost {cost[0]} and time_cost {cost[1]}: {len(m)} bytes; wasmc took {took * 1e3:.0f} ms and made a program of {len(exe)} bytes')
for name, (got, s) in (('wasmc', mine), ('singlepass', theirs), ('interpreter', slow)): print(f'{name:12} {s * 1e3:8.1f} ms, {s / theirs[1]:6.2f} x singlepass, reply {got:016x}')
gas = c.compiled('argon2', m, [], GAS, True), c.compiled('argon2', m, [], spent, True), c.compiled('argon2', m, [], spent - 1)
print(f'gas {spent} in the interpreter; compiled {GAS - int(gas[0])}, with just that {gas[1]} left, and with 1 less: {gas[2]}')
fine = mine[0] == theirs[0] == slow[0] and gas == (str(GAS - spent), '0', 'spent'); print('the same' if fine else 'DIFFERENT'); sys.exit(not fine)
