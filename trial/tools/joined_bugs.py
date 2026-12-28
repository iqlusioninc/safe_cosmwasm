"""den1-heavy joined_bugs.py TOOLCHAIN WORK [PATTERN] [WORKERS]: puts one error at a time into the rules that the theorem on the program and its host
together speaks of, or takes away something that the theorem of one of the two says for it. WORK is where joined/try proved it.
Every error has to be refused, and the control proved. It tries WORKERS (4) at once, with 8 threads in all."""
import concurrent.futures as cf, os, queue, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern, workers = (sys.argv[3:] + [''] * 2)[:2]; workers = int(workers or 4)
here = os.path.dirname(os.path.abspath(__file__)); trial = f'{here}/..'
C, T = 'joined/specs/Contract.antt', 'joined/specs/Together.antt'
HT, HC, WC = 'host/specs/Talk.antt', 'host/specs/Calls.antt', 'wasmc/specs/Conversation.antt'
BUGS = [('control', C, '', ''),
 # The rules for a contract
 ('the contract keeps the gas of its reply', C, '(left + region_price (length reply) ≡ gas)', '(left ≡ gas)'),
 ('the reply says another gas', T, "Result.Replies reply s'.gas", 'Result.Replies reply s.gas'),
 ('the reply says nothing', T, "Comes_to (Result.Replies reply s'.gas)", "Comes_to (Result.Replies [] s'.gas)"),
 ("the job's gas limit doesn't count", T, '(min gas s.gas)', 'gas'),
 ("the program's gas limit doesn't count", T, '(min gas s.gas)', 's.gas'),
 ('a contract that fails leaves the storage of the beginning', T, "(h.store ≡ s'.host.store)", '(h.store ≡ s.host.store)'),
 ('nothing is ever cut off', T, 'Cut_off = No_reply × (end ≡ Finish.Broken)', 'Cut_off = No_reply × (end ≡ Finish.Trapped)'),
 ('the arguments of a call are swapped', C, '[ word64 a, word64 b, word64 c ]', '[ word64 b, word64 a, word64 c ]'),
 ('a function that gives nothing gives what is left over', C, '(cond g.gives r 0)', 'r'),
 ('the entry point runs to free the reply', C, 'asks_for all go 2 p 0 0', 'asks_for all go 1 p 0 0'),
 ('the reply is freed at 0', C, 'asks_for all go 2 p 0 0', 'asks_for all go 2 0 0 0'),
 ('allocate runs as the entry point', C, 'asks_for all go 1 (get_or ptrs 0 0)', 'asks_for all go 0 (get_or ptrs 0 0)'),
 ('the arguments are in the other order', C, '(ptrs ++ [ address r ])', '([ address r ] ++ ptrs)'),
 ('an argument gets a region of another size', C, 'asks_for all go 0 (length arg) 0 0', 'asks_for all go 0 (length args) 0 0'),
 ('a value gets a region of another size', C, 'asks_for all go 0 (length value) 0 0', 'asks_for all go 0 0 0 0'),
 ('the contract gets another address for a value', C, "just (Finish.Gives (address r) w gas) h) e h'", "just (Finish.Gives 0 w gas) h) e h'"),
 ('a number from the host is cut to 32 bits', C, '(Given.Number r) words room w gas h = just (Finish.Gives (word64 r)', '(Given.Number r) words room w gas h = just (Finish.Gives (address r)'),
 ('the host writes one byte on', C, '(with_mem w.memory at bytes)', '(with_mem w.memory (at + 1) bytes)'),
 ('a write past the memory is no trap', C, 'cond (ltb (length w.memory) (at + length bytes))', 'cond (ltb (length w.memory) at)'),
 ('a host function gets its arguments in another order', C, '(word64 (get_or args 0 0)) (word64 (get_or args 1 0))', '(word64 (get_or args 1 0)) (word64 (get_or args 0 0))'),
 ('a host function gets what is under its arguments', C, 'drop (length s - it.params) s', 'drop 0 s'),
 ('a host function gets no gas', C, 'w.memory h h₁ gas gas₁ given', 'w.memory h h₁ 0 gas₁ given'),
 ('a host function is another one', C, 'Does it.id (word64', 'Does it.words (word64'),
 ('what a host function did is forgotten', C, "hands all go given it.words room w gas₁ h₁ e h'", "hands all go given it.words room w gas₁ h e h'"),
 ('a call back needs one word less of the stack', C, 'cond (ltb room (words + 1 + g.words))', 'cond (ltb room (words + g.words))'),
 ('an ending changes the storage', C, "× (h'.store ≡ h.store)", "× (h'.store ≡ λ _. None)"),
 ('the host never ends a run by itself', C, '((e ≡ Finish.Trapped) ⊎ (e ≡ Finish.Spent))', '((e ≡ Finish.Deep) ⊎ (e ≡ Finish.Deep))'),
 ("gas isn't taken for an instruction", C, 'let gas = m.gas - i.cost in', 'let gas = m.gas in'),
 # What the theorem asks for
 ('the memory may end within a page', T, '(length w.memory % 65536 ≡ 0)', '(length w.memory ≡ length w.memory)'),
 ('the memory may be larger than 4 GiB', T, '(w.most ≤ 65536)', '(w.most ≤ 65537)'),
 ('an import may have the number 0', T, '(1 ≤ id)', '(0 ≤ id)'),
 ('an import may have the number 26', T, '(id ≤ 25)', '(id ≤ 26)'),
 ('the host may hear what the program never said', T, '(heard ++ rest ≡ numbers (output HOST trace))', '(rest ≡ numbers (output HOST trace))'),
 ('the program may hear what the host never said', T, '(numbers (List.flatMap bytes_heard trace) ++ rest ≡ sent)', '(rest ≡ sent)'),
 # What the two theorems say for it
 ('the host may go on with a region at 0', HT, "Resumes (Waiting.Value value) r t s' step = (r ≢ 0)", "Resumes (Waiting.Value value) r t s' step = (r ≡ r)"),
 ('the host may put an argument at 0', HT, "Resumes Waiting.Room r t s' step = (r ≢ 0)", "Resumes Waiting.Room r t s' step = (r ≡ r)"),
 ('the host may ask for a part past 4 GiB', HT, '(at < 4294967296) × (n < 4294967296)', '(at ≡ at) × (n ≡ n)'),
 ('the host may write past 4 GiB', HC, '(at < 4294967296) × (length bytes < 4294967296)', '(at ≡ at) × (length bytes ≡ length bytes)'),
 ('the host may be gone when nothing is asked', HT, '(asked : _) × (w ≢ 0)', '(asked : _) × (w ≡ w)'),
 ('the beginning may change the session', HT, "(t.waiting ≡ s.waiting) × Same t s' ×", '(t.waiting ≡ s.waiting) × Same t t ×'),
 ('the beginning may make up regions', HT, "(s'.ptrs ≡ t.ptrs) × (Enters t", '(t.ptrs ≡ t.ptrs) × (Enters t'),
 ('the gas of a reply may be anything', HT, "(s'.host ≡ t.host) × (s'.gas ≡ t.gas)", "(s'.host ≡ t.host) × (t.gas ≡ t.gas)"),
 ('a run may begin with regions', HT, 'pub ptrs : s.ptrs ≡ []', 'pub ptrs : s.ptrs ≡ s.ptrs'),
 ('a run may begin with calls that wait', HT, 'pub waiting : s.waiting ≡ []', 'pub waiting : s.waiting ≡ s.waiting'),
 ('a message that goes in part may be any', WC, '(unsent ≡ Line.Said (numbers text) ∷ rest)', '(rest ≡ rest)'),
 ("the program may still say what it hears", WC, 'Only_said (Line.Told _ ∷ _) = ⊥', 'Only_said (Line.Told _ ∷ rest) = Only_said rest')]
def where(file): return f'{trial}/compiler/{file}' if file.startswith('wasmc') else f'{trial}/{file}'
lost = [name for name, file, old, new in BUGS if old and old not in open(where(file)).read()]
if lost: sys.exit(f'not found: {lost}')
todo = [b for b in BUGS if re.search(pattern, b[0])]
free = queue.Queue(); [free.put(i) for i in range(workers)]
def tried(bug):
    name, file, old, new = bug; i = free.get(); crate = file.split('/')[0]; began = time.time()
    try:
        env = [f'OUT=bugout{i}', f'THREADS={max(1, 8 // workers)}']; copy = f'{work}/bug{i}'
        shutil.rmtree(copy, ignore_errors=True); shutil.copytree(f'{work}/{crate}', copy)
        if crate == 'joined': env.append(f'CRATE=bug{i}')
        else:
            shutil.rmtree(f'{work}/buglib{i}', ignore_errors=True); shutil.copytree(f'{work}/jlib', f'{work}/buglib{i}')
            env += [f'LIB=buglib{i}', f'{crate.upper()}=bug{i}']
        path = f'{copy}/{file.split("/", 1)[1]}'; text = open(path).read()
        if old: open(path, 'w').write(text.replace(old, new))
        p = subprocess.run([f'{here}/jail', toolchain, work, 'env', *env, 'bash', 'joined/scripts/joined.sh'], capture_output=True, text=True)
    finally: free.put(i)
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    # An error in the rules themselves, or one that only names what isn't there any more, says nothing of the proof.
    weak = bool(errors) and all(re.search('has no field|projects from a|not in scope(?! here)|that can be named|--> .*/specs/', x) for x in errors)
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or bool(errors)) and not weak
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(' '.join(e.split()) for e in errors[:2])[:260], flush=True)
    return not fine
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
