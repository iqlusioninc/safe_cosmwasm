"""switch_bugs.py TOOLCHAIN WORK [PATTERN] [WORKERS]: puts one bug at a time into the switch or its description, and shows what the proof says.
WORK is where ./try proved it. A bug in the code changes the instructions and, by the assembler, the bytes too. Every bug has to be refused, and
the control proved."""
import concurrent.futures as cf, os, queue, re, shutil, subprocess, sys, tempfile
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern, workers = (sys.argv[3:] + [''] * 2)[:2]; workers = int(workers or 4)
here = os.path.dirname(os.path.abspath(__file__)); crate = f'{here}/wasmc'; AT = dict(HOST_STACK=16, STACK_AT=24, GAS_AT=32, NEXT_AT=40, QUESTION_AT=48, STATUS_AT=56)
REG = {0: 'rax', 3: 'rbx', 4: 'rsp', 5: 'rbp', 6: 'rsi', 7: 'rdi', 12: 'r12', 13: 'r13', 14: 'r14', 15: 'r15'}
def assembled(list_):
    """The bytes of a list of instructions, as GNU as sees them"""
    lines = []
    for i in re.findall(r'Inst\.(?:Push|Pop|JmpTo) \(reg \d+\)|Inst\.Ret|Op\.Mov Size\.S64 \(reg \d+\) \(Rm\.Reg \(reg \d+\)\)|Op\.Const \(reg \d+\) \d+|puts \w+ \d+|gets \d+ \w+', list_):
        n = re.findall(r'\b\d+\b', i)
        if i.startswith('puts'): _, at, r = i.split(); lines.append(f'mov [r15+{0x2010000 + AT[at]}], {REG[int(r)]}')
        elif i.startswith('gets'): _, r, at = i.split(); lines.append(f'mov {REG[int(r)]}, [r15+{0x2010000 + AT[at]}]')
        elif 'Push' in i: lines.append('push ' + REG[int(n[0])])
        elif 'Pop' in i: lines.append('pop ' + REG[int(n[0])])
        elif 'JmpTo' in i: lines.append('jmp ' + REG[int(n[0])])
        elif 'Mov' in i: lines.append(f'{{load}} mov {REG[int(n[0])]}, {REG[int(n[1])]}')
        elif 'Const' in i: lines.append(f'mov {REG[int(n[0])].replace("r", "e")}, {n[1]}')
        else: lines.append('ret')
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(['as', '-o', f'{d}/o'], input='.intel_syntax noprefix\n' + '\n'.join(lines) + '\n', text=True, check=True)
        subprocess.run(['objcopy', '-O', 'binary', '-j', '.text', f'{d}/o', f'{d}/b'], check=True); return list(open(f'{d}/b', 'rb').read())
def spelled(text):
    """The description with the bytes of its instructions"""
    lists = {n: re.search(rf'\n{n} = \[(.*?)\n?\](?: \+\+ leaving_code)?\n', text, re.S).group(1) for n in ('entering_code', 'leaving_code', 'hearing', 'ending')}
    out = assembled(lists['leaving_code'])
    for name, bytes_ in (('ENTER', assembled(lists['entering_code'])), ('HEAR', assembled(lists['hearing']) + out), ('LEAVE', assembled(lists['ending']) + out)):
        text = re.sub(rf'\n{name} = \[.*?\]', lambda _: f'\n{name} = [ ' + ', '.join(map(str, bytes_)) + ' ]', text, flags=re.S)
    return text
S, C, P = 'specs/Switch.antt', 'specs/Called.antt', 'specs/Place.antt'
BUGS = [('control', S, '', ''),
 ('two registers of the host are swapped', S, 'Inst.Push (reg 12), Inst.Push (reg 13)', 'Inst.Push (reg 13), Inst.Push (reg 12)'),
 ('they come back in the wrong order', S, 'Inst.Pop (reg 5), Inst.Pop (reg 3)', 'Inst.Pop (reg 3), Inst.Pop (reg 5)'),
 ('the code gets its stack for its gas', S, 'gets 4 STACK_AT, gets 3 GAS_AT', 'gets 4 GAS_AT, gets 3 STACK_AT'),
 ('the code goes on at its question', S, 'gets 0 NEXT_AT', 'gets 0 QUESTION_AT'),
 ('the host gets the way back for the question', S, 'puts QUESTION_AT 6', 'puts QUESTION_AT 13'),
 ('the gas is not kept', S, 'puts STACK_AT 4, puts GAS_AT 3', 'puts STACK_AT 4, puts GAS_AT 0'),
 ('the gas is not kept at the end', S, 'ending = [ puts GAS_AT 3,', 'ending = [ puts GAS_AT 0,'),
 ('the stack is kept where the host has its own', S, 'puts STACK_AT 4,', 'puts HOST_STACK 4,'),
 ('a question looks like the end', S, '(Op.Const (reg 0) 1)', '(Op.Const (reg 0) 0)'),
 ('the end looks like a question', S, '(Op.Const (reg 0) 0)', '(Op.Const (reg 0) 1)'),
 ('the status is the gas', S, 'puts STATUS_AT 7', 'puts STATUS_AT 3'),
 ('the host comes back on the stack of the code', S, 'gets 4 HOST_STACK', 'gets 4 STACK_AT'),
 ('the top is taken from another argument', S, '(Rm.Reg (reg 7))', '(Rm.Reg (reg 6))'),
 ('the switch jumps to its argument', S, 'Inst.JmpTo (reg 0)', 'Inst.JmpTo (reg 7)'),
 ('40 bytes of stack are enough', C, 'pub room : (a : ℕ) → c.core.gpr 4 - 48 ≤ a', 'pub room : (a : ℕ) → c.core.gpr 4 - 40 ≤ a'),
 ('the host may have its stack in the place', C, 'pub stack_place : Apart (c.core.gpr 4 - 48) (c.core.gpr 4 + 8) (low_of x)', 'pub stack_place : Apart (c.core.gpr 4 - 48) (c.core.gpr 4 + 8) x.place.top'),
 ('the host may change the way back', C, 'x.place.top + STACK_AT ≤ a → a < x.place.top + QUESTION_AT', 'x.place.top + STACK_AT ≤ a → a < x.place.top + NEXT_AT'),
 ('the call says that no memory has changed', C, '→ Outside a (c.core.gpr 4 - 48) (c.core.gpr 4) → r.mem a', '→ Outside a (c.core.gpr 4 - 40) (c.core.gpr 4) → r.mem a'),
 ('the call says that the switch keeps its words', C, 'Outside a (x.place.top + HOST_STACK) (x.place.top + END)', 'Outside a (x.place.top + STACK_AT) (x.place.top + END)'),
 ('the code leaves its own place as it is', P, 'can_write (layout x.place a) ≡ false → core.mem a ≡ rest.others a', 'can_fetch (layout x.place a) ≡ false → core.mem a ≡ rest.others a'),
 ('the memory may begin with other bytes', C, 'pub blank : (a : ℕ) → a < elf-SPACE →', 'pub blank : (a : ℕ) → a < elf-SPACE - 1 →'),
 ('the first call begins further on', C, '(x.place.top + NEXT_AT) ≡ x.place.code', '(x.place.top + NEXT_AT) ≡ x.place.code + 1'),
 ('the processor may be without SSE4.1', C, 'Feature.sse2, Feature.sse41 ]', 'Feature.sse2 ]'),
 ('the rules show the host no memory', 'specs/Module.antt', 'Line.Shown w.memory ] }', 'Line.Shown [] ] }'),
 ('the host sees all but the last byte of the memory', P, '(size_of x c)\n', '(size_of x c - 1)\n'),
 ('the host sees the memory from its second byte on', P, 'bytes_from c.mem x.place.top (size_of', 'bytes_from c.mem (x.place.top + 1) (size_of')]
todo = [b for b in BUGS if re.search(pattern, b[0])]; free = queue.Queue(); [free.put(i) for i in range(workers)]
def tried(bug):
    name, file, old, new = bug; i = free.get()
    try:
        shutil.rmtree(f'{work}/bug{i}', ignore_errors=True); shutil.copytree(crate, f'{work}/bug{i}'); path = f'{work}/bug{i}/{file}'; text = open(path).read()
        assert not old or text.count(old) == 1, (name, text.count(old))
        text = text.replace(old, new) if old else text
        open(path, 'w').write(spelled(text) if file == S else text); os.makedirs(f'{work}/bugout{i}', exist_ok=True)
        p = subprocess.run([f'{here}/../tools/jail', toolchain, work, 'env', f'OUT=/w/bugout{i}', f'THREADS={max(1, 8 // workers)}', 'bash', 'scripts/theorem.sh', f'bug{i}'], capture_output=True, text=True)
    finally: free.put(i)
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    weak = bool(errors) and all(re.search('has no field|is not a field of record|not in scope|that can be named', x) for x in errors)
    fine = (p.returncode == 0) == (name == 'control') and (p.returncode == 0 or bool(errors)) and not weak
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', '|', ' | '.join(' '.join(x.split())[:170] for x in errors[:2]), flush=True); return not fine
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
