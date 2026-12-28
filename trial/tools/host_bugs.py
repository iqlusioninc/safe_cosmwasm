"""den1-heavy host_bugs.py TOOLCHAIN WORK [PATTERN] [K/N] [WORKERS]: puts one bug at a time into the host, and shows what its proof says.
WORK is where host/try proved it. Every bug has to be refused, and the control proved.
PATTERN is a regular expression for the names. K/N takes only every Nth bug from number K on, and the control.
It proves WORKERS (4) of them at once, with 8 threads in all."""
import concurrent.futures as cf, os, queue, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern, batch, workers = (sys.argv[3:] + [''] * 3)[:3]; workers = int(workers or 4)
here = os.path.dirname(os.path.abspath(__file__))
crate = f'{here}/../host'
W, K, C, T, I, M, S = 'wire.rt', 'known.rt', 'calls.rt', 'talk.rt', 'io.rt', 'main.rt', 'start.rt'
BUGS = [('control', W, '', ''),
 ('take has the number of put', W, 'push_words(&mut out, 1, p', 'push_words(&mut out, 2, p'),
 ('put says a byte less', W, 'bytes.len() as u64, 0', 'bytes.len() as u64 / 2, 0'),
 ('call swaps two arguments', W, '3, which, a, b, c, gas', '3, which, b, a, c, gas'),
 ('give has the gas in another word', W, '4, r, 0, 0, 0, gas', '4, r, 0, 0, gas, 0'),
 ('words are read from the wrong place', W, 'read_word(message, 40)', 'read_word(message, 32)'),
 ('any part of the memory will do', K, 'known[i].at == at && known', 'known'),
 ('a shorter part will do', K, ' && known[i].bytes.len() == n as usize', ' && known[i].bytes.len() <= n as usize'),
 ('an empty region is not checked', K, 'reaches(known, r.offset)?', 'reaches(known, 0)?'),
 ('a region is checked one byte short', K, 'piece(known, end - 1, 1)', 'piece(known, end / 2, 1)'),
 ('a region is free', K, '    or_ends(region::pay(r, max, gas))?;\n', ''),
 ('a null bound is read', K, 'if ptr == 0 {\n        return Ok(b"");', 'if ptr == 1 {\n        return Ok(b"");'),
 ('a host call is half price', C, 'gas::take(gas, gas::HOST_CALL)', 'gas::take(gas, gas::HOST_CALL / 2)'),
 ('db_write swaps key and value', C, 'host::set(h, key, value,', 'host::set(h, value, key,'),
 ('a query can write', C, """    if h.read_only {
        return Err(Stop::Ends { code: HOST });
    }
    let key = read(known, key_ptr, host::MAX_KEY, gas)?;
    let value""", """    let key = read(known, key_ptr, host::MAX_KEY, gas)?;
    let value"""),
 ('db_remove forgets to', C, 'or_ends(host::remove(h, key, &mut u64::MAX, gas))', 'or_ends(host::look_up(h, key, &mut u64::MAX, gas))?;\n    Ok(())'),
 ('db_remove uses another argument', C, 'db_remove(h, known, lo(a), gas)', 'db_remove(h, known, lo(b), gas)'),
 ('db_read gives an empty value for none', C, """    match or_ends(host::look_up(h, key, &mut u64::MAX, gas))? {
        Some(value) => Ok(Given::Bytes { value }),
        None => Ok(Given::Number { r: 0 }),""", """    match or_ends(host::look_up(h, key, &mut u64::MAX, gas))? {
        Some(value) => Ok(Given::Bytes { value }),
        None => Ok(Given::Bytes { value: Vec::new() }),"""),
 ('a scan ignores its end', C, 'end_ptr != 0, order', 'false, order'),
 ('a scan swaps its bounds', C, 'host::scan(h, start, end,', 'host::scan(h, end, start,'),
 ('db_next gives the wrong half', C, 'host::db_next(h, id, what,', 'host::db_next(h, id, host::DB_NEXT_KEY,'),
 ('the write comes before its value is there', C, """    let value = read(known, value_ptr, host::MAX_VALUE, gas)?;
""", """    or_ends(host::remove(h, key, &mut u64::MAX, gas))?;
    let value = read(known, value_ptr, host::MAX_VALUE, gas)?;
"""),
 ('running out of gas is a trap', T, 'if code == GAS { wire::spends() }', 'if code == GAS { wire::traps() }'),
 ('a value of any size asks for one byte', T, 'call(s, ALLOCATE, n, 0', 'call(s, ALLOCATE, 1, 0'),
 ('the length goes to the wrong word', T, 'ptr as u64 + 8, size', 'ptr as u64 + 4, size'),
 ('the data goes to the region itself', T, 'wire::put(&mut out, at as u64, bytes);', 'wire::put(&mut out, ptr as u64, bytes);'),
 ('the entry point is allocate', T, 'call(s, ENTRY, a, b, c', 'call(s, ALLOCATE, a, b, c'),
 ('the arguments are swapped', T, '(arg(&s.ptrs, 0), arg(&s.ptrs, 1)', '(arg(&s.ptrs, 1), arg(&s.ptrs, 0)'),
 ('a retry pays again', T, '            s.spare = gas.left;\n', '            s.spare = gas.left;\n            s.gas = gas.left;\n'),
 ('the gas used is not kept', T, """        Ok(done) => {
            s.gas = gas.left;""", '        Ok(done) => {'),
 ('it gives the pointer with old gas', T, 'wire::gives(&mut out, r, s.gas);', 'wire::gives(&mut out, r, s.spare);'),
 ('the high half of a pointer', T, 'let ptr = (r % 4294967296) as u32;', 'let ptr = (r / 4294967296) as u32;'),
 ('the program sets its own gas', T, 'if gas < s.gas {', 'if gas != s.gas {'),
 ('gas from the program is not looked at', T, '    s.gas = gas;\n    if id == 0', '    if id == 0'),
 ('the entry point is called to free the reply', T, 'call(s, DEALLOCATE, ptr', 'call(s, ENTRY, ptr'),
 # The theorems let the host end a run at any time, so they don't refuse this. The comparison with the interpreter is there for it.
 ('not refused: a run ends although all is well', T, 'if !s.frees {', 'if s.frees {'),
 ('the part that came is put elsewhere', T, 'pieces.push(Piece { at, bytes: message });', 'pieces.push(Piece { at: n, bytes: message });'),
 ('messages are not counted', T, '    s.left -= 1;\n', ''),
 ('it waits for a byte too few', T, 'wants: n as usize }', 'wants: n as usize / 2 }'),
 ('a late id reaches the interpreter', T, 'gas > s.gas || id > BLS_PAIRING as u64', 'gas > s.gas'),
 ('every argument is the first', T, 'known::fill(pieces, *ptr, &args[i])?;\n            return Ok(Done::Stored { out: puts(*ptr, at, &args[i], &size)', 'known::fill(pieces, *ptr, &args[0])?;\n            return Ok(Done::Stored { out: puts(*ptr, at, &args[0], &size)'),
 ('a part of a message is lost', I, 'waiting = &waiting[count..];\n    }\n    true', 'waiting = &waiting[waiting.len()..];\n    }\n    true'),
 ('a short message is taken for a whole one', I, """        if count == 0 {
            return None;
        }""", """        if count == 0 {
            return Some(buffer);
        }"""),
 ('the outcome goes to the program', I, 'io::write(OUTPUT, waiting)', 'io::write(PROGRAM, waiting)'),
 ('a failed output is a success', I, """        let Ok(count) = io::write(OUTPUT, waiting) else {
            return CALL_FAILED""", """        let Ok(count) = io::write(OUTPUT, waiting) else {
            return DONE"""),
 ('a step is sent twice', M, 'if !io::send(&step.out) {', 'if !io::send(&step.out) || !io::send(&step.out) {'),
 ('only half of a step is sent', I, 'let mut waiting = bytes;', 'let mut waiting = &bytes[..bytes.len() / 2];'),
 ('it waits for whole messages only', M, 'wants = step.wants;', 'wants = if step.wants > 0 { WORDS } else { 0 };'),
 ('a run begins with a region', S, 'ptrs: Vec::new(),', 'ptrs: { let mut p = Vec::new(); p.push(8); p },'),
 ('a run begins after its end', S, 'plan.session.now = Now::Begin;', 'plan.session.now = Now::Runs;'),
 ('the signature and the key change places', C, 'signature::verify(id, signed, sign, key,', 'signature::verify(id, signed, key, sign,'),
 ('the key is read where the signature is', C, 'let key = read(known, key_ptr, signature::most_key(id), gas)?;', 'let key = read(known, signature_ptr, signature::most_key(id), gas)?;'),
 ('the code of a check is always 0', C, 'let code = verify(known, id, lo(a), lo(b), lo(c), gas)?;\n        return Ok(Given::Number { r: code as u64 });', 'let code = verify(known, id, lo(a), lo(b), lo(c), gas)?;\n        return Ok(Given::Number { r: 0 });'),
 ('the code of a batch is always 0', C, 'let code = batch(known, lo(a), lo(b), lo(c), gas)?;\n        return Ok(Given::Number { r: code as u64 });', 'let code = batch(known, lo(a), lo(b), lo(c), gas)?;\n        return Ok(Given::Number { r: 0 });'),
 ('the arguments of a batch are turned round', C, 'batch(known, lo(a), lo(b), lo(c), gas)', 'batch(known, lo(c), lo(b), lo(a), gas)'),
 ('the signatures and the keys of a batch change places', C, 'signature::batch(messages, signatures, keys,', 'signature::batch(messages, keys, signatures,'),
 ('the messages of a batch are read from the region of the keys', C, 'read(known, messages_ptr, signature::MOST_MESSAGES, gas)', 'read(known, keys_ptr, signature::MOST_MESSAGES, gas)'),
 ('a batch may have longer regions', C, 'read(known, messages_ptr, signature::MOST_MESSAGES, gas)', 'read(known, messages_ptr, signature::MOST_MESSAGES + 1, gas)'),
 ('the arguments of a check are turned round', C, 'verify(known, id, lo(a), lo(b), lo(c), gas)', 'verify(known, id, lo(c), lo(b), lo(a), gas)'),
 ('the parameter of a recovery is the hash', C, 'recover(known, id, lo(a), lo(b), lo(c), gas)', 'recover(known, id, lo(a), lo(b), lo(a), gas)'),
 ('why there is no key is in the low half', C, 'r: code as u64 * 4294967296 }', 'r: code as u64 }'),
 ('a key without its first byte', C, 'value: host::copied(&key) }', 'value: host::copied(&key[1..]) }'),
 ('the hash is taken for the signature', C, 'signature::recover(id, hash, sign,', 'signature::recover(id, sign, hash,'),
 ('more of the input than fits an address', C, 'if most > len as usize { len as usize } else { most }', 'most'),
 ('a run that gave its reply forgets its gas', T, '            return over(s, End::Reply { data }, out);', '            s.gas = 0;\n            return over(s, End::Reply { data }, out);'),
 ('a value goes to a region at 0', T, 'Task::Give { ptr, value }, Vec::new()', 'Task::Give { ptr: 0, value }, Vec::new()'),
 ('an argument goes to a region at 0', T, 'Task::Argument { ptr }, Vec::new()', 'Task::Argument { ptr: 0 }, Vec::new()'),
 ('the beginning takes any entry point', T, '        s.gas = gas;\n    }\n    enter(s)', '        s.gas = gas;\n    }\n    s.fits = true;\n    enter(s)'),
 ('the beginning forgets the regions', T, '        s.gas = gas;\n    }\n    enter(s)', '        s.gas = gas;\n    }\n    s.ptrs = Vec::new();\n    enter(s)'),
 ('turn: a part may end one byte past the memory', 'turn.rt', 'p <= size as u64 - n', 'p <= size as u64 - n + 1'),
 ('turn: any length fits', 'turn.rt', 'n <= size as u64 && p <= size as u64 - n', 'p <= size as u64'),
 ('turn: nothing fits', 'turn.rt', 'n <= size as u64 && p <= size as u64 - n', 'n < size as u64 && p <= size as u64 - n'),
 ('turn: a part is put where it was read', 'turn.rt', 'memory[p as usize..p as usize + n].copy', 'memory[n / 2..n / 2 + n / 2 + n % 2].copy'),
 ('turn: another part of the message is put', 'turn.rt', 'copy_from_slice(&out[at..at + n])', 'copy_from_slice(&out[at - n % 2..at + n - n % 2])'),
 ('turn: a part is put at 0', 'turn.rt', 'memory[p as usize..p as usize + n].copy', 'memory[0..n].copy'),
 ('turn: the host reads another part', 'turn.rt', 'memory[p as usize..p as usize + n as usize].to_vec()', 'memory[0..n as usize].to_vec()'),
 ('turn: the address and the length are swapped', 'turn.rt', 'let [kind, p, n, x, y, z] = words;', 'let [kind, n, p, x, y, z] = words;'),
 ('turn: the code gets a message to the host', 'turn.rt', 'if kind != 1 && kind != 2 {', 'if kind != 1 && kind != 3 {'),
 ('turn: a message is read again', 'turn.rt', '        at += n;\n', '        at += n / 2;\n'),
 ('turn: words that should be 0 are not looked at', 'turn.rt', 'if x != 0 || y != 0 || z != 0 {', 'if x != 0 || y != 0 {'),
 ('turn: a run that is refused begins again', 'turn.rt', '                talk::gone(s);\n                return', '                talk::gone(s);\n                s.now = crate::talk::Now::Begin;\n                return'),
 ('turn: the code goes on after a refusal', 'turn.rt', 'return [5, 0, 0, 0, 0, 0];\n            }\n            Done::Wants', 'return [4, 0, 0, 0, 0, 0];\n            }\n            Done::Wants'),
 ('turn: the code goes on after a run that is over', 'turn.rt', 'talk::gone(s);\n                    return [5,', 'talk::gone(s);\n                    return [4,'),
 ('turn: the host gets the first message again', 'turn.rt', 'message = bytes;', 'message = Vec::new();'),
 ('turn: the last message of a step is refused', 'turn.rt', 'while out.len() - at >= WORDS {', 'while out.len() - at >= WORDS + 1 {')]
BUGS += [
 ('bls: the sum is read from the region for it', C, 'return aggregate(known, lo(a), lo(b), gas);', 'return aggregate(known, lo(b), lo(a), gas);'),
 ('bls: the sum goes to the region of the points', C, 'let (at, size) = fill(known, out_ptr, &bytes)?;\n            Ok(Given::Fill { ptr: out_ptr,', 'let (at, size) = fill(known, points_ptr, &bytes)?;\n            Ok(Given::Fill { ptr: points_ptr,'),
 ('bls: a sum that is wrong says 0', C, 'Err(code) => Ok(Given::Number { r: code as u64 }),\n    }\n}', 'Err(_) => Ok(Given::Number { r: 0 }),\n    }\n}'),
 ('bls: the points of a sum may be more', C, 'let points = read(known, points_ptr, MOST_POINTS, gas)?;', 'let points = read(known, points_ptr, MOST_POINTS + 48, gas)?;'),
 ('bls: another hash function is not paid', C, '    or_ends(curves::pay_hash(id, gas))?;\n    if f != 0 {\n        return Ok(Given::Number { r: 9 });\n    }', '    if f != 0 {\n        return Ok(Given::Number { r: 9 });\n    }\n    or_ends(curves::pay_hash(id, gas))?;'),
 ('bls: the domain may be longer', C, 'let dst = read(known, dst_ptr, MOST_DST, gas)?;', 'let dst = read(known, dst_ptr, MOST_MESSAGE, gas)?;'),
 ('bls: the message and the domain of a hash change places', C, 'hash(h, known, id, lo(a), lo(b), lo(c), lo(d), gas)', 'hash(h, known, id, lo(a), lo(c), lo(b), lo(d), gas)'),
 ('bls: a hash goes to the region of the message', C, 'hash(h, known, id, lo(a), lo(b), lo(c), lo(d), gas)', 'hash(h, known, id, lo(a), lo(b), lo(c), lo(b), gas)'),
 ('bls: the hash function is the message', C, 'hash(h, known, id, lo(a), lo(b), lo(c), lo(d), gas)', 'hash(h, known, id, lo(b), lo(b), lo(c), lo(d), gas)'),
 ('bls: a point of any size will do', C, 'if point.len() != curves::point_size(id) {', 'if point.is_empty() {'),
 ('bls: the request for a hash is for G2', C, 'let request = curves::hash_request(id, msg, dst);', 'let request = curves::hash_request(host::BLS_HASH_G2, msg, dst);'),
 ('bls: a pairing of the wrong shape says equal', C, '        return Ok(wrong);', '        return Ok(0);'),
 ('bls: the shape is of the points the other way round', C, 'let wrong = curves::shape(ps, qs);', 'let wrong = curves::shape(qs, ps);'),
 ('bls: the shape is checked before it is paid', C, '    or_ends(curves::pay_pairing(ps, gas))?;\n    let wrong = curves::shape(ps, qs);\n    if wrong != 0 {\n        return Ok(wrong);\n    }', '    let wrong = curves::shape(ps, qs);\n    if wrong != 0 {\n        return Ok(wrong);\n    }\n    or_ends(curves::pay_pairing(ps, gas))?;'),
 ('bls: s may be as long as two points', C, 'let s = read(known, s_ptr, G2, gas)?;', 'let s = read(known, s_ptr, 2 * G2, gas)?;'),
 ('bls: r and s of a pairing change places', C, 'pairing(h, known, lo(a), lo(b), lo(c), lo(d), gas)', 'pairing(h, known, lo(a), lo(b), lo(d), lo(c), gas)'),
 ('bls: a pairing always says equal', C, 'let code = pairing(h, known, lo(a), lo(b), lo(c), lo(d), gas)?;\n        return Ok(Given::Number { r: code as u64 });', 'let code = pairing(h, known, lo(a), lo(b), lo(c), lo(d), gas)?;\n        return Ok(Given::Number { r: 0 * code as u64 });'),
 ('bls: a pairing gets the answer for its points alone', C, 'let request = curves::pair_request(ps, qs, r, s);', 'let request = curves::pair_request(ps, qs, r, r);'),
 ('bls: hashing to G1 is a sum', C, '    if id == host::BLS_AGGREGATE_G1 {\n        return aggregate', '    if id == host::BLS_AGGREGATE_G1 || id == host::BLS_HASH_G1 {\n        return aggregate'),
 ('bls: the last message is not heard', T, 'id > BLS_PAIRING as u64', 'id >= BLS_PAIRING as u64'),
 ('not refused: a message past the last ends the run as a trap, not as a broken rule', T, 'id > BLS_PAIRING as u64', 'id > BLS_PAIRING as u64 + 1'),
]
for name, file, old, new in BUGS:
    count = open(f'{crate}/src/{file}').read().count(old)
    if old and count != 1: sys.exit(f'{name}: found {count} times')
todo = [b for b in BUGS if re.search(pattern, b[0])]
if batch: k, n = map(int, batch.split('/')); todo = BUGS[:1] + [b for b in todo if b[0] != 'control'][k::n]
free = queue.Queue(); [free.put(i) for i in range(workers)]
def tried(bug):
    name, file, old, new = bug; i = free.get(); began = time.time()
    try:
        shutil.rmtree(f'{work}/bug{i}', ignore_errors=True); shutil.copytree(crate, f'{work}/bug{i}')
        shutil.copy(f'{here}/../compiler/wasmc/specs/Messages.antt', f'{work}/bug{i}/specs/')
        path = f'{work}/bug{i}/src/{file}'; text = open(path).read()
        if old: open(path, 'w').write(text.replace(old, new))
        p = subprocess.run([f'{here}/jail', toolchain, work, 'env', f'OUT=/w/bugout{i}', f'CRATE=bug{i}', f'THREADS={max(1, 8 // workers)}', 'bash', 'scripts/goals.sh'],
            capture_output=True, text=True)
    finally: free.put(i)
    said = re.findall(r'^error.*|^    goal [^,\n]*', p.stdout + p.stderr, re.M)
    # A proof that only names what isn't there any more says nothing of the bug: it has to be put another way.
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    weak = bool(errors) and all(re.search('has no field|is not a field of record|has no `|projects from a|not in scope(?! here)|that can be named', x) for x in errors) and not any('goal' in x[:9] for x in said)
    fine = (p.returncode == 0) == (name == 'control' or name.startswith('not refused')) and (p.returncode == 0 or bool(said)) and not weak
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(s.strip() for s in said[:3])[:260], flush=True)
    return not fine
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
