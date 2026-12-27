"""rule_bugs.py TOOLCHAIN WORK: puts one error at a time into what WasmThread's rules say of `recvfrom` and of what the kernel
stores, and shows what the proof says. WORK is where compiler/try checked the logic. Every error has to be refused, and the
control proved."""
import os, re, shutil, subprocess, sys, tempfile
toolchain, work = map(os.path.realpath, sys.argv[1:3])
trial = os.path.realpath(f'{os.path.dirname(os.path.abspath(__file__))}/..')
I, K, R = 'Instructions.antt', 'Kernel.antt', 'Proofs/Rules.antt'
BUGS = [('control', I, '', ''),
        ('bytes land one place on', I, '→ new (first + index) ≡ Bits.toNat byte', '→ new (first + index + 1) ≡ Bits.toNat byte'),
        ('the last byte is as it was', I, '(first + List.length text ≤ address)', '(first + List.length text ≤ address + 1)'),
        ('nothing is said of permission to write', I, 'can_write (setup.permissions (Bits.toNat (Table.get gpr Gpr.rsi) + index)) ≡ true', 'can_read (setup.permissions (Bits.toNat (Table.get gpr Gpr.rsi) + index)) ≡ true'),
        ('the last byte may be read-only', I, '      → index < size\n', '      → index + 1 < size\n'),
        ('replies always fill the buffer', I, 'pub fits : List.length bytes ≤ size', 'pub fits : List.length bytes ≡ size'),
        ('the count is what was stored', I, '(Bits.toNat reply.result ≤ List.length bytes) × ', '(Bits.toNat reply.result ≡ List.length bytes) × '),
        ('another call number', I, 'Gpr.rax ≡ 45 # 64', 'Gpr.rax ≡ 44 # 64'),
        ('the flags are not sent', I, 'Arg.value count, Arg.value (256 # 64)', 'Arg.value count, Arg.value (0 # 64)'),
        ('an address may be wanted', I, '  pub nameless : Table.get gpr Gpr.r8 ≡ 0 # 64', '  pub nameless : Table.get gpr Gpr.r8 ≡ 1 # 64'),
        ('the kernel stores nothing', K, 'Then tt (Contents-write memory (List.zip places bytes)) state trace', 'Then tt memory state trace'),
        ('the kernel may store anywhere', K, '      × Every places Writable\n', '      × Unit {0}\n'),
        ('memory is as it was', R, '        × IsReady setup end after new\n        × IsReceived', '        × IsReady setup end after bytes\n        × IsReceived')]
bad = 0
with tempfile.TemporaryDirectory(dir=os.path.dirname(work)) as box:
    shutil.copytree(f'{work}/checked-x86', f'{box}/checked-x86')
    shutil.copytree(f'{trial}/compiler/scripts', f'{box}/scripts')
    for name, file, old, new in BUGS:
        shutil.rmtree(f'{box}/WasmThread', ignore_errors=True); shutil.copytree(f'{trial}/compiler/WasmThread', f'{box}/WasmThread')
        if old:
            path = f'{box}/WasmThread/{file}'; text = open(path).read()
            assert text.count(old) == 1, (name, text.count(old))
            open(path, 'w').write(text.replace(old, new))
        run = subprocess.run(['den1-heavy', f'{trial}/tools/jail', toolchain, box, 'bash', 'scripts/rules.sh'], capture_output=True, text=True)
        errors = re.findall(r'^.*error.*(?:\n(?!.*error|\n).*)*', run.stdout + run.stderr, re.M); error = errors[0].split('\n')[0] if errors else ''
        # An error that only removes a name shows nothing.
        weak = bool(errors) and all(re.search('has no field|projects from a|not in scope(?! here)|can be named', e) for e in errors)
        ok = (run.returncode == 0) == (name == 'control') and (name == 'control' or bool(error)) and not weak
        bad += not ok
        print('ok ' if ok else 'BAD', name, '|', error[:200], flush=True)
print(f'{len(BUGS) - 1} errors, {bad} not refused as they should be')
sys.exit(bad > 0)
