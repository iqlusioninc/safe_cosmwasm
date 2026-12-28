"""ANTT=... den1-heavy curve_bugs.py TOOLCHAIN WORK [WORKERS]: puts one error at a time into `Algorithm.antt` or `Recovery.antt`, and shows what the proof says that they
are ECDSA. Where the proof only restates the program, the error is made in the restatement too, so that a later step has to refuse it.
Every error has to be refused, and the control proved. WORK is a new folder for its files."""
import concurrent.futures as cf, os, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); workers = int((sys.argv[3:] + ['3'])[0])
crate = os.path.dirname(os.path.abspath(__file__)) + '/../signatures'
BUGS = [('control', []),
 ('eight', [['specs/Algorithm.antt', '(t 8 (t yy yy))', '(t 4 (t yy yy))']]),
 ('no_double', [['specs/Algorithm.antt', '(cond (eqb r 0) (double p) nothing)', 'nothing']]),
 ('digit', [['specs/Algorithm.antt', '63 - k', '62 - k']]),
 ('zero_ok', [['specs/Algorithm.antt', 'not (eqb p.z 0) && (eqb', '(eqb']]),
 ('no_r_plus_order', [['specs/Algorithm.antt', ' || ltb (r + c.order) c.field && eqb (times c.field (r + c.order) zz) p.x)', ')']]),
 ('minus_swapped', [['specs/Algorithm.antt', 'minus x y = (x + (m - y)) % m', 'minus x y = (y + (m - x)) % m']]),
 ('inverse', [['specs/Algorithm.antt', '(m - 2)', '(m - 1)']]),
 ('factors_swapped', [['specs/Algorithm.antt', '(times c.order (hash % c.order) w) (times c.order r w) 64', '(times c.order r w) (times c.order (hash % c.order) w) 64']]),
 ('three_doublings', [['specs/Algorithm.antt', '(double (double (double (double (combine p q u v k)))))', '(double (double (double (combine p q u v k))))']]),
 ('parity', [['specs/Algorithm.antt', 'cond (eqb (y % 2) (cond odd 1 0)) y', 'cond (eqb (y % 2) (cond odd 0 1)) y']]),
 ('root', [['specs/Algorithm.antt', '(c.field + 1) / 4', '(c.field + 1) / 2']]),
 ('no_range', [['specs/Algorithm.antt', 'ltb (r + c.order) c.field && ', '']]),
 ('recovery_hash_sign', [['specs/Recovery.antt', '(minus c.order 0 (hash % c.order))', '(hash % c.order)'], ['curves/src/Recovered.antt', '(minus c.order 0 (hash % c.order))', '(hash % c.order)']]),
 ('recovery_hash_whole', [['specs/Recovery.antt', '(minus c.order 0 (hash % c.order))', '(minus c.order 0 hash)'], ['curves/src/Recovered.antt', '(minus c.order 0 (hash % c.order))', '(minus c.order 0 hash)']]),
 ('recovery_w_from_s', [['specs/Recovery.antt', 'inverse c.order r', 'inverse c.order s'], ['curves/src/Recovered.antt', '(inverse c.order r)', '(inverse c.order s)']]),
 ('recovery_y_factor', [['specs/Recovery.antt', 't p.y (t ii i)', 't p.y ii']]),
 ('recovery_x_factor', [['specs/Recovery.antt', 't p.x ii', 't p.x i']]),
 ('recovery_flat_modulus', [['specs/Recovery.antt', 'inverse c.field p.z', 'inverse c.order p.z']]),
 ('recovery_zero_test', [['specs/Recovery.antt', '(cond (eqb q.z 0) none (some (flat q)))', '(some (flat q))'], ['curves/src/Recovered.antt', 'read q = cond (eqb q.z 0) none (some (flat c q))', 'read q = some (flat c q)'], ['curves/src/Recovered.antt', 'cond b none (some (flat c q))', 'some (flat c q)']]),
 ('recovery_curve_test', [['specs/Recovery.antt', 'cond (on_curve c r y) (cond (eqb q.z 0) none (some (flat q))) none', 'cond (eqb q.z 0) none (some (flat q))'], ['curves/src/Recovered.antt', '≡ cond b (read (sum hash r s odd)) none', '≡ read (sum hash r s odd)'], ['curves/src/Recovered.antt', 'odd b e = ap (λ b. cond b (read (sum hash r s odd)) none) e', 'odd b e = refl']]),
 ('recovery_parity', [['specs/Recovery.antt', 'with_parity c (root c r) odd', 'root c r'], ['curves/src/Recovered.antt', 'nonce_y r odd = with_parity c (root c r) odd', 'nonce_y r odd = root c r']]),
 ('recovery_factors_swapped', [['specs/Recovery.antt', '(times c.order (minus c.order 0 (hash % c.order)) w) (times c.order s w) 64', '(times c.order s w) (times c.order (minus c.order 0 (hash % c.order)) w) 64'], ['curves/src/Recovered.antt', '(times c.order (minus c.order 0 (hash % c.order)) (inverse c.order r)) (times c.order s (inverse c.order r)) 64', '(times c.order s (inverse c.order r)) (times c.order (minus c.order 0 (hash % c.order)) (inverse c.order r)) 64']])]
lost = [n for n, edits in BUGS for f, old, _ in edits if open(f'{crate}/{f}').read().count(old) < 1 or f.startswith('specs') and open(f'{crate}/{f}').read().count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
def tried(bug):
    name, edits = bug; at = f'{work}/{name}'; shutil.copytree(crate, f'{at}/signatures', ignore=shutil.ignore_patterns('target')); began = time.time()
    for f, old, new in edits:
        f = f'{at}/signatures/{f}'; text = open(f).read(); open(f, 'w').write(text.replace(old, new))
    p = subprocess.run([f'{at}/signatures/try', toolchain, f'{at}/work', 'curves'], capture_output=True, text=True); said = p.stdout + p.stderr
    errors = [e for e in re.findall(r'^\S+\.antt:\d+:\d+: (?!note|warning).*', said, re.M)]
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or bool(errors))
    print('' if fine else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(errors[:2])[:300], flush=True)
    return not fine
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, BUGS))
print('tried:', len(BUGS), 'wrong:', bad); sys.exit(bool(bad))
