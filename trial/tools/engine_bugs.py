"""engine_bugs.py TOOLCHAIN WORK [PATTERN] [WORKERS]: puts errors into the engine one at a time. Its proof has to refuse each. WORK is where engine/try did
`prove`. Names each error, what became of it, and the first two errors of the proof."""
import os, queue, re, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
here = os.path.dirname(os.path.abspath(__file__)); tc, work = map(os.path.realpath, sys.argv[1:3]); pattern = sys.argv[3] if len(sys.argv) > 3 else ''; workers = int(sys.argv[4]) if len(sys.argv) > 4 else 3
M, N, F, P = 'src/machine.rt', 'src/main.rt', 'specs/Foreign.antt', 'specs/Playing.antt'
BUGS = [
 ('no error at all', M, 'const PAGE: usize = 4096;', 'const PAGE: usize = 4096; '),
 ('a byte of the switch is another', M, '[u8; 124] = [83, ', '[u8; 124] = [84, '),
 ('the compiled code begins a byte late', M, 'buffer[from + SWITCH.len()..from + size].copy', 'buffer[from + SWITCH.len() + 1..from + size + 1].copy'),
 ('the code is taken from a byte further on', M, '&self.buffer[self.from..self.from + self.size]', '&self.buffer[self.from + 1..self.from + self.size + 1]'),
 ('the last byte of the code is left out', M, 'let code = Code { buffer, from, size };', 'let code = Code { buffer, from, size: size - 1 };'),
 ('the buffer has no room for the page', M, 'Vec::zeroed(size + 2 * PAGE)', 'Vec::zeroed(size + PAGE)'),
 ('the size of the pages is wrong', M, '(self.size / PAGE + 1) * PAGE]', '(self.size / PAGE + 1) * PAGE + 1]'),
 ('the pages may be written and run', M, 'const READ_RUN: i32 = 5;', 'const READ_RUN: i32 = 7;'),
 ('the place is not blank', M, 'let table = TOP', 'place[TOP] = 1;\n    let table = TOP'),
 ('the stack is not blank', M, 'let table = TOP', 'place[0] = 1;\n    let table = TOP'),
 ('the place is a word short', M, 'const WORDS: usize = 72;', 'const WORDS: usize = 64;'),
 ('the memory is taken to begin a word early', M, 'const TOP: usize = STACK as usize;', 'const TOP: usize = STACK as usize - 8;'),
 ('the question is sought in another word', M, 'const QUESTION: usize = 48;', 'const QUESTION: usize = 40;'),
 ('the status is sought in another word', M, 'const STATUS: usize = 56;', 'const STATUS: usize = 48;'),
 ('the question is taken from 8 bytes further on', M, 'place[at..at + 48].to_vec()', 'place[at + 8..at + 56].to_vec()'),
 ('the host sees less of the memory', M, '&mut place[TOP..TOP + size]', '&mut place[TOP..TOP + size / 2]'),
 ('the host sees all that the memory could be', M, '&mut place[TOP..TOP + size]', '&mut place[TOP..TOP + ROOM as usize]'),
 ('the host sees the memory from its second byte on', M, '&mut place[TOP..TOP + size]', '&mut place[TOP + 1..TOP + 1 + size]'),
 ('each answer is all zeros', M, 'answer_at(&mut place, at, answer)', 'answer_at(&mut place, at, [0; 6])'),
 ('the answer goes 8 bytes too low', M, 'answer_at(&mut place, at, answer)', 'answer_at(&mut place, at - 8, answer)'),
 ('the last word of the answer is left out', M, 'while k < 6 {', 'while k < 5 {'),
 ('the answer has its words in another order', M, '&answer[k].to_le_bytes()', '&answer[5 - k].to_le_bytes()'),
 ('the answer has its bytes in another order', M, '&answer[k].to_le_bytes()', '&answer[k].swap_bytes().to_le_bytes()'),
 ('two bytes of each word are read in another order', M, 'place[at + 6], place[at + 7]]', 'place[at + 7], place[at + 6]]'),
 ('the code gets another stack pointer after each question', M, '        how = guest_resume(code, &mut place);', '        place[table + 24] = 0;\n        how = guest_resume(code, &mut place);'),
 ('a run is over after the first question', M, 'while how != 0 {', 'while how > 1 {'),
 ('the engine changes the memory after the host', M, '        answer_at(&mut place, at, answer);\n', '        answer_at(&mut place, at, answer);\n        place[TOP + ROOM as usize] = 0;\n'),
 ('the stack above the question is changed', M, '        answer_at(&mut place, at, answer);\n', '        answer_at(&mut place, at, answer);\n        place[at + 48] = 0;\n'),
 ('the status is always 0', M, '    word(&place, table + STATUS)', '    word(&place, table + STATUS) & 0'),
 ('a compiled contract loses its last byte', N, 'Code::new(&file)?', 'Code::new(&file[..file.len() - 1])?'),
 ('a compiled contract gets a byte more', N, 'let file = wasmc::job::build(&input)?;', 'let mut file = wasmc::job::build(&input)?;\n    file.push(0);'),
 ('a contract that is not there is run', N, 'return Some(k);', 'return Some(k + 1);'),
 ('a contract that is not there is decoded', N, 'return Ok(k);', 'return Ok(k + 1);'),
 ('a job may be shorter than it says', N, '        if count == 0 {\n            return None;\n        }', '        if count == 0 {\n            return Some(buffer[..filled].to_vec());\n        }'),
 ('a run without code has status 0', N, 'const NOTHING: u64 = 255;', 'const NOTHING: u64 = 0;'),
 # The statement and what is assumed
 ('nothing is assumed of what is in the place', F, '(h ≡ how) × Shows_place x p r.mem', 'h ≡ how'),
 ('nothing is assumed of the number', F, '(h ≡ how) × Shows_place x p r.mem', 'Shows_place x p r.mem'),
 ('the first run may be from any state', F, '× Called x sw c process × Prepared x c.core × Ran', '× Called x sw c process × Ran'),
 ('a later run may be from any place', F, '× Called x sw c process × Shows_place x p c.core.mem × Ran', '× Called x sw c process × Ran'),
 ('a run need not go on', F, 'pub fair : Run-Fair run', 'pub fair : how ≡ how'),
 ('the place may move', F, 'r.mem\n  pub top : word_in p TOP_IN ≡ x.place.top', 'r.mem\n  pub top : word_in p TOP_IN ≡ word_in p TOP_IN'),
 ('the log has the memory after the host', P, 'exchanged message memory memory\' (words answer)', 'exchanged message memory\' memory\' (words answer)'),
 ('the log has another answer', P, 'exchanged message memory memory\' (words answer)', 'exchanged message memory memory\' (words message)'),
 ('the contract had twice the gas', P, 'Played (parts_of it) it.w it.gas s s\' status', 'Played (parts_of it) it.w (it.gas + it.gas) s s\' status'),
]
# An error that only says that a name of the proof is gone shows nothing of the bug.
NAMES = re.compile(r'has no field|is not a field of|can be named|not in scope|rests on module|: has errors')
free = queue.Queue(); [free.put(k) for k in range(workers)]
def one(bug):
    name, path, old, new = bug; k = free.get()
    try:
        crate = f'{work}/bug{k}'; shutil.rmtree(crate, ignore_errors=True); shutil.copytree(f'{here}/../engine', crate)
        text = open(f'{crate}/{path}').read()
        if text.count(old) != 1: return name, 'WRONG', f'{text.count(old)} places'
        open(f'{crate}/{path}', 'w').write(text.replace(old, new))
        r = subprocess.run([f'{here}/jail', tc, work, 'env', f'ENGINE=bug{k}', f'OUT=bugs{k}', 'bash', 'engine/scripts/goals.sh'], capture_output=True, text=True, env={**os.environ, 'THREADS': '2'})
        out = r.stdout + r.stderr; proved = 'engine: proved' in out; errors = [' '.join(e.split())[:230] for e in re.split(r'\n(?=error)', '\n' + out)[1:]]
        want = name == 'no error at all'
        real = [e for e in errors if not NAMES.search(e)]; right = proved if want else bool(real) and not proved
        return name, 'proved' if proved else 'refused', '' if right else 'WRONG', ' | '.join((real or errors)[:2])
    finally: free.put(k)
wrong = 0; todo = [b for b in BUGS if re.search(pattern, b[0])]
with ThreadPoolExecutor(workers) as pool:
    for r in pool.map(one, todo): wrong += 'WRONG' in r[1:3]; print('', r[0], '->', *r[1:], flush=True)
print('tried:', len(todo), 'wrong:', wrong); sys.exit(wrong > 0)
