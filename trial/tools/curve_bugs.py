"""ANTT=... den1-heavy curve_bugs.py TOOLCHAIN WORK [WORKERS]: puts one error at a time into `Algorithm.antt`, and shows what the proof says that it is ECDSA.
Every error has to be refused, and the control proved. WORK is a new folder for its files."""
import concurrent.futures as cf, os, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); workers = int((sys.argv[3:] + ['3'])[0])
crate = os.path.dirname(os.path.abspath(__file__)) + '/../signatures'
BUGS = [('control', '', ''),
 ('eight', '(t 8 (t yy yy))', '(t 4 (t yy yy))'),
 ('no_double', '(cond (eqb r 0) (double p) nothing)', 'nothing'),
 ('digit', '63 - k', '62 - k'),
 ('zero_ok', 'not (eqb p.z 0) && (eqb', '(eqb'),
 ('no_r_plus_order', ' || ltb (r + c.order) c.field && eqb (times c.field (r + c.order) zz) p.x)', ')'),
 ('minus_swapped', 'minus x y = (x + (m - y)) % m', 'minus x y = (y + (m - x)) % m'),
 ('inverse', '(m - 2)', '(m - 1)'),
 ('factors_swapped', '(times c.order (hash % c.order) w) (times c.order r w) 64', '(times c.order r w) (times c.order (hash % c.order) w) 64'),
 ('three_doublings', '(double (double (double (double (combine p q u v k)))))', '(double (double (double (combine p q u v k))))'),
 ('parity', 'cond (eqb (y % 2) (cond odd 1 0)) y', 'cond (eqb (y % 2) (cond odd 0 1)) y'),
 ('root', '(c.field + 1) / 4', '(c.field + 1) / 2'),
 ('no_range', 'ltb (r + c.order) c.field && ', '')]
text = open(f'{crate}/specs/Algorithm.antt').read()
lost = [n for n, old, new in BUGS if old and text.count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
def tried(bug):
    name, old, new = bug; at = f'{work}/{name}'; shutil.copytree(crate, f'{at}/signatures', ignore=shutil.ignore_patterns('target')); began = time.time()
    if old: open(f'{at}/signatures/specs/Algorithm.antt', 'w').write(text.replace(old, new))
    p = subprocess.run([f'{at}/signatures/try', toolchain, f'{at}/work', 'curves'], capture_output=True, text=True); said = p.stdout + p.stderr
    errors = [e for e in re.findall(r'^\S+\.antt:\d+:\d+: (?!note|warning).*', said, re.M)]
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or bool(errors))
    print('' if fine else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(errors[:2])[:300], flush=True)
    return not fine
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, BUGS))
print('tried:', len(BUGS), 'wrong:', bad); sys.exit(bool(bad))
