"""survey.py WASMC INTERPRETER CONTRACT.. [--ask all|out|none] [--json FILE]: what WASMC makes of real contracts (.wasm files).

For each contract: its imports, whether WASMC takes it, how many of its functions are compiled, and why the others aren't.
WASMC tells only by its exit status whether it takes a module, and doesn't say what it left out. So this repeats the
compiler's own rules (`depths` and `lines` in flow.rt, `one` in slots.rt, `functions` in functions.rt) on the module, which gives the reasons.
WASMC can confirm which functions are compiled: it refuses to run one that isn't. With `--ask all` (the default) it is asked that for each function,
in a copy of the module that exports them all; with `out` only for those that should be left out. So of the output
- known from WASMC: `takes`, and with --ask whether each function is compiled;
- known from the INTERPRETER, whose decoder WASMC has: why a module is refused;
- worked out here: the reason for each function, and what it would need.

If a module is refused for an import that the decoder doesn't know, it is tried again with the imports replaced by functions that trap.
A function that calls an import, or one that is left out, is compiled itself, and the program exits with 5 at that call. What comes after a call of an import can't
be reached, so WASMC doesn't look at it. That is so for a program without a host. `later` counts the functions that are left out besides when it has one.
WASMC and INTERPRETER are static binaries, which get an empty root and no network. It uses 8 processes. Run it with den1-heavy."""
import argparse, collections, concurrent.futures as cf, json, os, shutil, struct, subprocess, sys, tempfile

MOST_PAGES, MOST_GLOBALS, MOST_WORDS, MOST_DEPTH, MOST_PLACES, SAVED = 512, 8191, 400_000, 1_000_000, 100_000, 10

def leb(b, p):
    r = s = 0
    while True:
        x = b[p]; p += 1; r |= (x & 127) << s; s += 7
        if x < 128: return r, p

def signed(b, p):
    r = s = 0
    while True:
        x = b[p]; p += 1; r |= (x & 127) << s; s += 7
        if x < 128: return r - (1 << s) if x & 64 else r, p

def u(n):
    out = b''
    while True:
        out += bytes([n & 127 | (128 if n > 127 else 0)]); n >>= 7
        if not n: return out

section = lambda i, b: bytes([i]) + u(len(b)) + b

def sections(w):
    p = 8
    while p < len(w):
        n, q = leb(w, p + 1); yield w[p], w[q:q + n]; p = q + n

class Module:
    """What the survey needs of a module that WebAssembly's validation accepts."""
    def __init__(self, w):
        assert w[:8] == b'\0asm\1\0\0\0', 'not a module'
        self.types, self.imports, self.func_types, self.exports, self.bodies = [], [], [], {}, []
        self.table, self.elems, self.globals, self.pages, self.most, self.start = 0, [], [], 0, None, None
        for i, b in sections(w):
            if i in (1, 2, 3, 6, 7, 9, 10): n, p = leb(b, 0)
            if i == 1:
                for _ in range(n):
                    k, p = leb(b, p + 1); a = b[p:p + k]; k, p = leb(b, p + k); self.types.append((a, b[p:p + k])); p += k
            elif i == 2:
                for _ in range(n):
                    k, p = leb(b, p); where = b[p:p + k].decode(); k, p = leb(b, p + k); what = b[p:p + k].decode(); p += k
                    if b[p]: raise ValueError('an import that is no function')
                    t, p = leb(b, p + 1); self.imports.append((where + '.' + what, t))
            elif i == 3:
                for _ in range(n): t, p = leb(b, p); self.func_types.append(t)
            elif i == 4 and b[0]: self.table = leb(b, 3)[0]
            elif i == 5 and b[0]: self.pages, p = leb(b, 2); self.most = leb(b, p)[0] if b[1] else None
            elif i == 6:
                for _ in range(n):
                    op = b[p + 2]; p += 3
                    if op in (0x41, 0x42): v, p = signed(b, p)
                    elif op == 0x23: v, p = leb(b, p); v = self.globals[v]
                    else: v = 0; p += 4 if op == 0x43 else 8
                    self.globals.append(v); p += 1
            elif i == 7:
                for _ in range(n):
                    k, p = leb(b, p); name = b[p:p + k].decode(errors='replace'); p += k; kind = b[p]; x, p = leb(b, p + 1)
                    if not kind: self.exports.setdefault(name, x)
            elif i == 8: self.start = leb(b, 0)[0]
            elif i == 9:
                for _ in range(n):
                    if b[p] != 0: raise ValueError('an element segment of another kind')
                    op = b[p + 1]; v, p = signed(b, p + 2); at = self.globals[v] if op == 0x23 else v; k, p = leb(b, p + 1)
                    for j in range(k): f, p = leb(b, p); self.elems.append((at + j, f))
            elif i == 10:
                for _ in range(n): k, p = leb(b, p); self.bodies.append(b[p:p + k]); p += k
        self.all_types = [t for _, t in self.imports] + self.func_types

def rewritten(w, trapping=False, export_all=False):
    """The module with its imports replaced by functions that trap, or with an export for each function, named by its number."""
    m = Module(w); out = w[:8]; done = False
    for i, b in sections(w):
        if i == 2 and trapping: continue
        if i == 3 and trapping: n, p = leb(b, 0); b = u(n + len(m.imports)) + b''.join(u(t) for _, t in m.imports) + b[p:]
        if i == 10 and trapping: n, p = leb(b, 0); b = u(n + len(m.imports)) + b'\3\0\0\x0b' * len(m.imports) + b[p:]
        if i == 7 and export_all: b = exports(len(m.all_types)); done = True
        out += section(i, b)
    assert done or not export_all, 'a module without exports'
    return out

def exports(n): return u(n) + b''.join(u(len(str(k))) + str(k).encode() + b'\0' + u(k) for k in range(n))

# ---- The compiler's rules

BLOCK, LOOP, IF, ELSE, END, BR, BR_IF, BR_TABLE, RETURN, CALL, INDIRECT = 2, 3, 4, 5, 11, 12, 13, 14, 15, 16, 17
COPY, FILL, INIT, DROP_DATA = 0xF0, 0xF1, 0xF2, 0xF3
# How many operands an instruction takes, and how many it leaves (`one` in slots.rt)
PLAIN = {1: (0, 0), 26: (1, 0), 27: (3, 1), 32: (0, 1), 33: (1, 0), 34: (1, 1), 35: (0, 1), 36: (1, 0), 63: (0, 1), 64: (1, 1),
    **{k: (1, 1) for k in range(40, 54)}, **{k: (2, 0) for k in range(54, 63)}, **{k: (0, 1) for k in range(65, 69)},
    **{k: (1, 1) for k in (69, 80, 103, 104, 105, 121, 122, 123, 167, 172, 173, 192, 193, 194, 195, 196)},
    **{k: (2, 1) for k in (*range(70, 80), *range(81, 91), *range(106, 121), *range(124, 139))},
    # The floats that it has: add, sub, mul, div, copysign, abs, neg and reinterpret
    **{k: (2, 1) for k in (*range(0x92, 0x96), 0x98, *range(0xa0, 0xa4), 0xa6)}, **{k: (1, 1) for k in (0x8b, 0x8c, 0x99, 0x9a, *range(0xbc, 0xc0))}}
def is_float(op): return op in range(0x5b, 0x67) or op in range(0x8b, 0xc0) and op not in PLAIN or op in range(0xE0, 0xE8)
def kind_of(op):
    return {COPY: 'memory.copy', FILL: 'memory.fill', INIT: 'memory.init', DROP_DATA: 'data.drop'}.get(op) or ('floats' if is_float(op) else f'instruction {op:#x}')

def decode(m, body):
    """As compile.rt: (op, a, b, x, v) for each instruction, and the targets of the tables. Gives the number of locals first."""
    n, p = leb(body, 0); locals_ = 0
    for _ in range(n): k, p = leb(body, p); locals_ += k; p += 1
    code, targets, open_, size = [], [], [], len(body)
    while p < size:
        op = body[p]; p += 1; a = b = x = v = 0
        if op in (BLOCK, LOOP, IF):
            t = body[p]
            if t == 0x40: p += 1
            elif t in (0x7f, 0x7e, 0x7d, 0x7c): b = 1; p += 1
            else: t, p = leb(body, p); a, b = map(len, m.types[t])
            x = len(code) if op == LOOP else 0; open_.append(len(code))
        elif op == ELSE: code[open_[-1]][4] = len(code) + 1
        elif op == END:
            here = len(code)
            if open_:
                first = code[open_.pop()]
                if first[0] != LOOP: first[3] = here
                if first[0] == IF:
                    if first[4]: code[first[4] - 1][3] = here
                    else: first[4] = here + 1
            else: a = 1
        elif op in (BR, BR_IF, CALL) or 0x20 <= op <= 0x24: a, p = leb(body, p)
        elif op == BR_TABLE:
            a, p = leb(body, p); x = len(targets)
            for _ in range(a + 1): d, p = leb(body, p); targets.append(d)
        elif op == INDIRECT: a, p = leb(body, p); _, p = leb(body, p)
        elif 0x28 <= op <= 0x3e: _, p = leb(body, p); a, p = leb(body, p)
        elif op in (0x3f, 0x40): p += 1
        elif op in (0x41, 0x42): _, p = leb(body, p)
        elif op == 0x43: p += 4
        elif op == 0x44: p += 8
        elif op == 0x1c: p += 2; op = 0x1b
        elif op == 0xfc:
            sub, p = leb(body, p)
            if sub < 8: op = 0xE0 + sub
            elif sub == 8: a, p = leb(body, p); p += 1; op = INIT
            elif sub == 9: a, p = leb(body, p); op = DROP_DATA
            elif sub == 10: p += 2; op = COPY
            elif sub == 11: p += 1; op = FILL
            else: raise ValueError(f'instruction 0xfc {sub}')
        code.append([op, a, b, x, v])
    return locals_, code, targets

def depths(code, count, calls, hands):
    out, open_, now = [], [], count + 1
    for op, a, b, x, v in code:
        out.append(now); it = PLAIN.get(op)
        if it is not None:
            if now: now = now - it[0] + it[1] if now > count and now - 1 - count >= it[0] else 0
        elif op in (BLOCK, LOOP, IF):
            live = now != 0
            if op == IF: now = max(now - 1, 0)
            open_.append((max(now - a, 0), a, b, live))
        elif op == ELSE: h, takes, _, live = open_[-1] if open_ else (0, 0, 0, False); now = h + takes if live else 0
        elif op == END: h, _, gives, live = open_.pop() if open_ else (0, 0, 0, False); now = h + gives if live else 0
        elif op in (0, BR, BR_TABLE, RETURN): now = 0
        elif op == BR_IF: now = max(now - 1, 0)
        elif op == CALL: g = calls[a]; now = now - g[0] + g[1] if g and now > g[0] else 0
        elif op == INDIRECT: h = hands[a]; now = now - 1 - h[0] + h[1] if h and now > h[0] and now - h[0] > 1 else 0
        else: now = 0
    return out

MANY = 'a branch with more than one number'
def trouble(m, f, gives, calls, hands):
    """Why `lines` gives nothing for this function, or None if it gives lines, and the words of its frame."""
    params, (locals_, code, targets) = f; count = params + locals_; at = depths(code, count, calls, hands); n = len(code)
    deep = lambda pc, d: pc < n and at[pc] == d + 1
    if not deep(0, count): return 'no code', 0
    open_ = []
    def way(levels, d):
        if levels >= len(open_): return 'home' if d or not gives else 'no result to return'
        o = open_[-1 - levels]; op, takes, results, x, _ = code[o]
        if not at[o]: return 'a branch to a dead block'
        height = max(max(at[o] - 1 - (op == IF), 0) - takes, 0); arity = takes if op == LOOP else results
        if arity > 1: return MANY
        return None if d >= arity and height <= d - arity and deep(x + 1, height + arity) else 'a branch whose depth is wrong'
    for pc, (op, a, b, x, v) in enumerate(code):
        why = None
        if at[pc]:
            d = at[pc] - 1; it = PLAIN.get(op)
            if d >= MOST_DEPTH: why = 'frame too large'
            elif it is not None: why = None if d >= count and d - count >= it[0] and deep(pc + 1, d - it[0] + it[1]) else 'operands missing'
            elif op == 0: pass
            elif op in (BLOCK, LOOP): why = None if a <= d and deep(pc + 1, d) else 'depth'
            elif op == ELSE: why = None if deep(x + 1, d) else 'depth'
            elif op == END and open_: why = None if deep(pc + 1, d) else 'depth'
            elif op == BR_TABLE:
                for t in targets[x:x + a + 1]:
                    why = why or way(t, d - 1)
                    if why == 'home': why = None
            elif op in (CALL, INDIRECT):
                g = (calls if op == CALL else hands)[a]; own = op == INDIRECT
                if g and not (g[0] + own <= d and deep(pc + 1, d - own - g[0] + g[1])): why = 'arguments missing'
            elif op == BR: why = way(a, d)
            elif op in (RETURN, END): why = 'home' if d or not gives else 'no result to return'
            elif op == IF: why = None if a <= d - 1 and deep(pc + 1, d - 1) and deep(v, d - 1) else 'depth'
            elif op == BR_IF: why = way(a, d - 1) if deep(pc + 1, d - 1) else 'depth'
            else: why = kind_of(op)
        if why not in (None, 'home'): return why, 0
        if op in (BLOCK, LOOP, IF): open_.append(pc)
        elif op == END and open_: open_.pop()
    return None, max(max(at), SAVED)  # The limit is one more than the largest of `at`, and the frame one less than that.

class Plan:
    """What the compiler does with a module: `refused`, why it takes none of it, or None; `out`, {function: why it is left out}."""
    def __init__(self, w, imports_return=False):
        self.m = m = Module(w); self.refused, self.out = None, {}; self.first = len(m.imports)
        sig = lambda t: (len(m.types[t][0]), len(m.types[t][1])) if len(m.types[t][1]) <= 1 else None
        self.code = [decode(m, b) for b in m.bodies]; self.largest = 0
        # Without a host imports have no body, so nothing can call them. With one (`imports_return`) they have, if they take at most 4 arguments.
        calls = [sig(t) if imports_return and len(m.types[t][0]) <= 4 else None for _, t in m.imports] + [sig(t) for t in m.func_types]
        used = {i[1] for _, code, _ in self.code for i in code if i[0] == INDIRECT}
        hands = [sig(t) if t in used and m.table <= MOST_PLACES else None for t in range(len(m.types))]
        for k, g in enumerate(calls):
            if g is None and k >= self.first: self.out[k] = 'more than one result'
        while True:
            fewer = list(calls)
            for k in range(self.first, len(calls)):
                if calls[k] is None: continue
                why, words = trouble(m, (calls[k][0], self.code[k - self.first]), calls[k][1], calls, hands)
                if why: self.out[k] = why; fewer[k] = None
                self.largest = max(self.largest, words)
            if fewer == calls: break
            calls = fewer
        most = MOST_PAGES if m.most is None else min(m.most, MOST_PAGES)
        if m.pages > most: self.refused = f'memory of {m.pages} pages, more than {most}'
        elif len(m.globals) >= MOST_GLOBALS: self.refused = f'{len(m.globals)} globals'
        elif self.largest > MOST_WORDS: self.refused = f'frame too large: {self.largest} words'
        self.compiled = [k for k in range(self.first, len(calls)) if calls[k]]
    def needs(self, k): return {kind_of(i[0]) for i in self.code[k - self.first][1] if i[0] > 17 and i[0] not in PLAIN}
    def callees(self, k):
        if k < self.first: return set()
        code = self.code[k - self.first][1]; out = {i[1] for i in code if i[0] == CALL}
        if any(i[0] == INDIRECT for i in code): out |= {f for _, f in self.m.elems}
        return out
    def reached(self, names):
        """Every function that a call of one of these exports may come to, imports too."""
        todo = [self.m.exports[n] for n in names if n in self.m.exports]; seen = set(todo)
        while todo:
            for f in self.callees(todo.pop()) - seen: seen.add(f); todo.append(f)
        return seen

# ---- Asking the programs

def box(runner):
    jail = tempfile.mkdtemp(); shutil.copy(runner, jail + '/run'); os.chmod(jail + '/run', 0o755); return jail
def boxed(jail, data, timeout=120, **k):
    return subprocess.run(['unshare', '-Urnpf', '--kill-child', '--root=' + jail, '/run'], input=data, timeout=timeout, **k)

def takes(jail, w, name, params):
    """Whether WASMC compiles this function and all that goes with it."""
    p = boxed(jail, name.encode() + b' 1 1' + b' 0' * params + b'\n' + w, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if p.returncode not in (0, 1): raise RuntimeError(f'wasmc: status {p.returncode}')
    return p.returncode == 0

def decoded(jail, w):
    """What the interpreter's decoder and `instantiate` say of the module, with the compiler's most pages."""
    p = boxed(jail, b'WJOB' + struct.pack('<I', len(w)) + w + struct.pack('<IIBQI', 0, MOST_PAGES, 0, 0, 0), capture_output=True)
    return p.stdout.decode().strip().removeprefix('module: ') if not p.returncode else f'status {p.returncode}'

def survey(job):
    path, wasmc, interpreter, ask = job; w = open(path, 'rb').read(); name = os.path.basename(path)[:-5]
    r = {'contract': name, 'bytes': len(w), 'decoder': decoded(interpreter, w), 'trapping': False}
    try: m = Module(w)
    except (ValueError, AssertionError, IndexError) as e: return {**r, 'imports': [], 'takes': False, 'refused': str(e)}
    r['imports'] = [i for i, _ in m.imports]
    if r['decoder'] == 'error: unknown import': w = rewritten(w, trapping=True); r['trapping'] = True; r['decoder with trapping imports'] = decoded(interpreter, w)
    said = r.get('decoder with trapping imports', r['decoder'])
    plan, later = Plan(w), Plan(w, imports_return=True); m = plan.m
    r['takes'] = any(takes(wasmc, w, n, len(m.types[m.all_types[m.exports[n]]][0])) for n in ('allocate', 'deallocate') if n in m.exports)
    # The functions put in place of imports aren't counted.
    own = len(r['imports']) if r['trapping'] else 0
    r.update(functions=len(m.bodies) - own, refused=plan.refused if said == 'ok' else said, compiled=len(plan.compiled) - own, largest=plan.largest)
    r['out'] = {str(k): why for k, why in plan.out.items()}
    r['needs'] = {str(k): sorted(plan.needs(k)) for k in plan.out}; r['later'] = {str(k): why for k, why in later.out.items() if k not in plan.out}
    r['later needs'] = {str(k): sorted(plan.needs(k)) for k in later.out if k not in plan.out}
    r['call imports'] = sum(any(i[0] == CALL and i[1] < len(r['imports']) for i in plan.code[k - plan.first][1]) for k in range(plan.first + own, len(m.all_types)))
    seen = plan.reached(m.exports)
    r['out and reached'] = sorted(k for k in plan.out if k in seen); r['asked'] = 0; r['disagree'] = []
    if ask != 'none' and r['takes']:
        every = rewritten(w, export_all=True)
        for k in (range(plan.first + own, len(m.all_types)) if ask == 'all' else plan.out):
            r['asked'] += 1
            if takes(wasmc, every, str(k), len(m.types[m.all_types[k]][0])) == (k in plan.out): r['disagree'].append(k)
    return r

def main():
    a = argparse.ArgumentParser(); a.add_argument('wasmc'); a.add_argument('interpreter'); a.add_argument('contract', nargs='+')
    a.add_argument('--ask', choices=('all', 'out', 'none'), default='all'); a.add_argument('--json'); a = a.parse_args()
    boxes = box(a.wasmc), box(a.interpreter)
    try:
        with cf.ProcessPoolExecutor(8) as pool: all_ = list(pool.map(survey, [(c, *boxes, a.ask) for c in sorted(a.contract)]))
    finally:
        for b in boxes: shutil.rmtree(b)
    total = collections.Counter(); reasons, needs, later, imports = (collections.Counter() for _ in range(4))
    print('contract                                  taken  compiled / functions   left out, by the first reason (worked out)')
    for r in all_:
        total['contracts'] += 1; total['taken'] += r['takes']; total['imports replaced'] += r['trapping']; imports.update(set(r['imports']))
        if 'functions' not in r: print(f"{r['contract']:42}no     {r['refused']}"); continue
        why = collections.Counter(r['out'].values()); note = '' if r['takes'] else f"  REFUSED: {r['refused'] or 'reason not found'}"
        print(f"{r['contract']:42}{'yes' if r['takes'] else 'no':6}{r['compiled']:5} / {r['functions']:<5}{'(imports replaced) ' if r['trapping'] else ''}{', '.join(f'{n} {w}' for w, n in why.most_common()) or 'none'}{note}")
        print('  imports:', ' '.join(i.removeprefix('env.') for i in r['imports']) or 'none')
        if r['takes'] != (r['refused'] is None): total['modules where the working out is wrong'] += 1; print('  WRONG: worked out', r['refused'], 'and wasmc says', r['takes'])
        if r['disagree']: print('  WRONG: wasmc says otherwise of functions', r['disagree'])
        total['asked'] += r['asked']; total['disagreeing'] += len(r['disagree'])
        if not r['takes']: continue
        total['functions'] += r['functions']; total['compiled'] += r['compiled']; total['whole'] += not r['out']; total['whole later'] += not r['out'] and not r['later']
        total['call an import'] += r['call imports']; total['left out'] += len(r['out']); total['left out later'] += len(r['later']); total['largest frame'] = max(total['largest frame'], r['largest'])
        reasons.update(r['out'].values()); needs.update(' and '.join(v) or r['out'][k] for k, v in r['needs'].items())
        later.update(' and '.join(v) or r['later'][k] for k, v in r['later needs'].items())
    t = total
    print(f"\n{t['contracts']} contracts, {t['taken']} taken by wasmc (known from it), {t['imports replaced']} with imports replaced. In those taken, {t['functions']} functions: "
          f"{t['compiled']} compiled and {t['left out']} left out.\n{t['whole']} contracts have nothing left out now. The largest frame has {t['largest frame']} words.")
    print(f"{t['call an import']} functions call an import: that doesn't leave them out, but without a host the program exits with 5 at the call.")
    print('left out, by the first instruction that is in the way:', dict(reasons.most_common()))
    print('left out, by all that they have:', dict(needs.most_common()))
    print(f"left out too in a program with a host: {t['left out later']}", dict(later.most_common()), f"and then {t['whole later']} contracts have nothing left out")
    print('contracts that import each function:', dict(imports.most_common()))
    print(f"wasmc was asked about {t['asked']} functions, and says otherwise of {t['disagreeing']}. Modules where the working out is wrong: {t['modules where the working out is wrong']}")
    if a.json: json.dump(all_, open(a.json, 'w'), indent=1)
    return bool(t['disagreeing'] or t['modules where the working out is wrong'])

if __name__ == '__main__': sys.exit(main())
