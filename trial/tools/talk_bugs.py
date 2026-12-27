"""den1-heavy talk_bugs.py TOOLCHAIN WORK [PATTERN]: puts one error at a time into what the compiler's proofs say of messages to and from the host, and
shows what the proof says. WORK is where compiler/try proved the compiler. Every error has to be refused, and the control proved.
It takes about a minute, and keeps its place in the queue for all of it."""
import os, re, shutil, subprocess, sys
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern = sys.argv[3] if len(sys.argv) > 3 else ''
here = os.path.dirname(os.path.realpath(__file__)); crate = f'{here}/../compiler/wasmc'
T, W, S = 'proofs/Machine/Talking.antt', 'specs/Process.antt', 'specs/Served.antt'
BUGS = [('control', T, '', ''),
        ('recvfrom may return early', T, 'c.gpr 10 ≡ 256 → c.gpr 8 ≡ 0\n', 'c.gpr 10 ≡ 0 → c.gpr 8 ≡ 0\n'),
        ('the last byte may be read-only', T, '      → ((index : ℕ) → index < size →', '      → ((index : ℕ) → index + 1 < size →'),
        ('another descriptor', T, 'c.gpr 0 ≡ 45 → c.gpr 7 ≡ 3', 'c.gpr 0 ≡ 45 → c.gpr 7 ≡ 4'),
        ('r11 is kept', T, 'n ≢ 1 → n ≢ 11 → d.gpr n', 'n ≢ 1 → n ≢ 12 → d.gpr n'),
        ('memory is as it was', T, '          → IsFilled c.mem first text d.mem\n', '          → ((a : ℕ) → d.mem a ≡ c.mem a)\n'),
        ('every byte always comes', T, 'text\n          → Kept c d (Bits.toNat reply.result)\n', 'text\n          → Kept c d size\n'),
        ('other bytes are sent', T, '(Bits.toNat b ≡ c.mem (first + index))', '(Bits.toNat b ≡ c.mem (first + index + 1))'),
        ('a reply may be a signal', W, '(raised_signal (Event.reply i q a) ≡ none);', '(raised_signal (Event.reply i q a) ≡ raised_signal (Event.reply i q a));'),
        ('the host may never reply', W, 'willReply = λ _ _ q. writes (1 # 64) q || (writes HOST q || receives q)', 'willReply = λ _ _ q. writes (1 # 64) q || writes HOST q'),
        ('all is said even if the host is gone', S, 'log = log ++ unsent })', 'log = log })'),
        ('no call is ever cut off', S, 'pub whole : end ≢ Finish.Broken →', 'pub whole : end ≢ Finish.Trapped →'),
        ('a program that is refused exits with 0', S, 'status_of Finish.Broken = BrokenStatus', 'status_of Finish.Broken = 0'),
        ('the program begins with another number', S, 'id = 255;', 'id = 254;'),
        ('the host is told that the stack is smaller', S, '(Part.Host starter) elf-STACK_WORDS [] w gas', '(Part.Host starter) 1000 [] w gas')]
lost = [name for name, file, old, new in BUGS if old and open(f'{crate}/{file}').read().count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
bad = ran = 0
for name, file, old, new in BUGS:
    if not re.search(pattern, name): continue
    shutil.rmtree(f'{work}/bug', ignore_errors=True); shutil.copytree(crate, f'{work}/bug'); path = f'{work}/bug/{file}'; text = open(path).read()
    if old: open(path, 'w').write(text.replace(old, new))
    p = subprocess.run([f'{here}/jail', toolchain, work, 'env', 'OUT=/w/bugout', 'bash', 'scripts/theorem.sh', 'bug'], capture_output=True, text=True)
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    # An error that only removes a name shows nothing.
    weak = bool(errors) and all(re.search('has no field|projects from a|not in scope(?! here)|can be named', e) for e in errors)
    ok = p.returncode == 0 if name == 'control' else p.returncode != 0 and bool(errors) and not weak
    ran += 1; bad += not ok
    print('ok ' if ok else 'BAD', name, '|', ' | '.join(e.split('\n')[0] for e in errors)[:230], flush=True)
print(f'{ran} tried, {bad} not as they should be'); sys.exit(bad > 0)
