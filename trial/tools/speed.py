"""speed.py WASMC INTERPRETER HARNESS DIR: how fast functions run when compiled by WASMC, in Wasmer's singlepass and in
the interpreter: argon2's mixing of 16 words, 40 times over in a straight line and in a loop, the same with its
words loaded from memory and stored back, a small loop with a branch, and a loop with floats. WASMC's code is cut out
of the program that it writes and called in a loop here, so starting a process isn't counted. DIR needs wasmjob.py."""
import ctypes, mmap, os, random, struct, subprocess, sys, time
wasmc, interpreter, harness, work = sys.argv[1:]
sys.path.insert(0, work); sys.path.insert(1, os.path.dirname(os.path.abspath(__file__)))
import wasmjob as W
from compiled import module, sec, u, I32, I64
get = lambda k: b'\x20' + u(k)
put = lambda k: b'\x21' + u(k)
low = b'\x42\xff\xff\xff\xff\x0f\x83'
count = 0
def mix(a, b, c, d):
    def add(a, b): return get(a) + get(b) + b'\x7c' + get(a) + low + get(b) + low + b'\x7e' + b'\x42\x01\x86' + b'\x7c' + put(a)
    def turn(d, a, n): return get(d) + get(a) + b'\x85' + b'\x42' + (bytes([n]) if n < 64 else bytes([n & 127 | 128, 0]) if n < 128 else b'') + b'\x8a' + put(d)
    return add(a, b) + turn(d, a, 32) + add(c, d) + turn(b, c, 24) + add(a, b) + turn(d, a, 16) + add(c, d) + turn(b, c, 63)
# add: 14 instructions and turn: 6
round_ = b''.join(mix(*q) for q in [(0, 4, 8, 12), (1, 5, 9, 13), (2, 6, 10, 14), (3, 7, 11, 15), (0, 5, 10, 15), (1, 6, 11, 12), (2, 7, 8, 13), (3, 4, 9, 14)])
ends = get(0) + b''.join(get(k) + b'\x85' for k in range(1, 16))
small = (b'\x42\xe8\x07\x21\x01' + b'\x03\x40' + get(0) + b'\x42\x0d\x7e\x42\x07\x7c' + b'\x22\x00' + b'\x42\x01\x83\x50' + b'\x04\x40' + get(0) + get(1) + b'\x85' + put(0) + b'\x0b'
    + get(1) + b'\x42\x01\x7d\x22\x01\x42\x00\x52\x0d\x00\x0b' + get(0))
# 8 times: it loads 16 words from one place and stores them to another, so that each call finds the same memory.
at = get(16)
words = (b'\x41\0' + put(16) + b'\x03\x40' + b''.join(at + b'\x29\3' + u(8 * k) + get(k) + b'\x85' + put(k) for k in range(16)) + round_
    + b''.join(at + get(k) + b'\x37\3' + u(1024 + 8 * k) for k in range(16))
    + at + b'\x41\x80\x01\x6a\x22\x10\x41\x80\x08\x49\x0d\0\x0b' + ends)
# x = max(sqrt(x * 1.5 + 2) / 0.75, 1), 1,000 times, from a number below 65536
real = lambda v: b'\x44' + struct.pack('<d', v)
floats = (b'\x42\xe8\x07\x21\x01' + get(0) + b'\x42\xff\xff\x03\x83\xba' + put(2) + b'\x03\x40' + get(2) + real(1.5) + b'\xa2' + real(2) + b'\xa0\x9f' + real(0.75) + b'\xa3'
    + real(1) + b'\xa5' + put(2) + get(1) + b'\x42\x01\x7d\x22\x01\x42\x00\x52\x0d\x00\x0b' + get(2) + b'\xbd')
# In the small loop: 18 instructions, and 4 more every other time
KINDS = [('straight line', [I64] * 16, [], round_ * 40 + ends, 40 * 8 * 4 * 20 + 31, b''),
    ('mixing in a loop', [I64] * 16, [I64], b'\x42\x28' + put(16) + b'\x03\x40' + round_ + get(16) + b'\x42\x01\x7d\x22\x10\x42\x00\x52\x0d\x00\x0b' + ends, 40 * (8 * 4 * 20 + 7) + 34, b''),
    ('mixing in memory', [I64] * 16, [I32], words, 8 * (16 * 8 + 8 * 4 * 20 + 7) + 34, sec(5, b'\1\0\1')),
    ('small loop', [I64], [I64], small, 1000 * 20 + 4, b''),
    ('floats', [I64], [I64, 0x7c], floats, 1000 * 18 + 8, b'')]
def measure(kind, params, local, code, instructions, memory):
  m = module(params, [I64], local, code, memory); path = f'{work}/speed.wasm'; open(path, 'wb').write(m)
  rnd = random.Random(5); args = [rnd.getrandbits(64) for _ in params]
  t = time.perf_counter(); p = subprocess.run([wasmc], input=b'f %d 0 ' % 10 ** 12 + ' '.join(map(str, args)).encode() + b'\n' + m, capture_output=True, check=True); took = time.perf_counter() - t
  exe = p.stdout; program = f'{work}/speed'; open(program, 'wb').write(exe); os.chmod(program, 0o755)
  want = int(subprocess.run([program], capture_output=True, check=True).stdout)
  # The body lies between `mov rsp, STACK_TOP; mov r15, STACK_TOP` and the code that prints, which starts by pushing a newline.
  start = exe.index(b'\x48\xbc') + 20; assert exe[start - 10:start - 8] == b'\x49\xbf'
  end = exe.rindex(b'\x48\xc7\xc2\x0a\0\0\0\x52')
  body = exe[start:end]
  save = bytes.fromhex('53 55 41 54 41 55 41 56 41 57'); load = bytes.fromhex('41 5f 41 5e 41 5d 41 5c 5d 5b c3')
  # push rdi (the count); mov r15, room; sub rsp, 8; body; dec qword [rsp]; jnz to the sub; pop rdi. The body begins with an add
  # of 8 to rsp and a call of the function. The room is for the memory, its size and the globals.
  room = mmap.mmap(-1, (512 + 1) * 65536); place = ctypes.addressof(ctypes.c_char.from_buffer(room))
  loop = b'\x57\x49\xbf' + struct.pack('<Q', place) + b'\x48\x83\xec\x08' + body + b'\x48\xff\x0c\x24' + b'\x0f\x85' + struct.pack('<i', -(4 + len(body) + 4 + 6)) + b'\x5f'
  area = mmap.mmap(-1, len(save + loop + load) + 4096, prot=mmap.PROT_READ | mmap.PROT_WRITE | mmap.PROT_EXEC)
  area.write(save + loop + load)
  f = ctypes.CFUNCTYPE(ctypes.c_int64, ctypes.c_int64)(ctypes.addressof(ctypes.c_char.from_buffer(area)))
  calls = 2000; best = 1e9
  for _ in range(9):
      t = time.perf_counter(); got = f(calls); best = min(best, (time.perf_counter() - t) / calls * 1e9)
  assert got == want, (got, want)
  r = subprocess.run([harness, 'singlepass', path, str(calls), *map(str, args)], capture_output=True, text=True, check=True).stdout.split()
  assert int(r[0]) == want, (r, want)
  call = ('invoke', 'f', [(I64, a) for a in args], 10 ** 9)
  def interpreted(n):
      data = W.job(m, [call] * n); times = []
      for _ in range(9):
          t = time.perf_counter(); p = subprocess.run([interpreter], input=data, capture_output=True); times.append(time.perf_counter() - t)
      assert f'ok i64:{want % 2 ** 64}' in p.stdout.decode() or f'ok i64:{want}' in p.stdout.decode(), p.stdout[:200]
      return min(times)
  slow = (interpreted(201) - interpreted(1)) / 200 * 1e9
  print(f'{kind}: {instructions} instructions, {len(m)} bytes; wasmc took {took * 1e3:.0f} ms and made {len(body)} bytes of code')
  for name, ns in (('wasmc', best), ('singlepass', float(r[1])), ('interpreter', slow)):
      print(f'{name:12} {ns / 1e3:9.2f} us a call, {ns / instructions:6.3f} ns an instruction, {ns / float(r[1]):6.2f} x singlepass')
for kind in KINDS: measure(*kind)
