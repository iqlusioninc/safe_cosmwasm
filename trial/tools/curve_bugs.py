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
 ('recovery_curve_test', [['specs/Recovery.antt', 'cond (on_curve c x y) (cond (eqb q.z 0) none (some (flat q))) none', 'cond (eqb q.z 0) none (some (flat q))'], ['curves/src/Recovered.antt', '≡ cond b (read (sum hash r s x odd)) none', '≡ read (sum hash r s x odd)'], ['curves/src/Recovered.antt', 'odd b e = ap (λ b. cond b (read (sum hash r s x odd)) none) e', 'odd b e = refl']]),
 ('recovery_parity', [['specs/Recovery.antt', 'with_parity c (root c x) odd', 'root c x'], ['curves/src/Recovered.antt', 'nonce_y x odd = with_parity c (root c x) odd', 'nonce_y x odd = root c x']]),
 ('recovery_factors_swapped', [['specs/Recovery.antt', '(times c.order (minus c.order 0 (hash % c.order)) w) (times c.order s w) 64', '(times c.order s w) (times c.order (minus c.order 0 (hash % c.order)) w) 64'], ['curves/src/Recovered.antt', '(times c.order (minus c.order 0 (hash % c.order)) (inverse c.order r)) (times c.order s (inverse c.order r)) 64', '(times c.order s (inverse c.order r)) (times c.order (minus c.order 0 (hash % c.order)) (inverse c.order r)) 64']]),
 ('r1_point_from_r', [['specs/Recovery.antt', 'record { x = x; y = y; z = 1 }', 'record { x = r; y = y; z = 1 }'], ['curves/src/Recovered.antt', 'record { x = x; y = nonce_y x odd; z = 1 }', 'record { x = r; y = nonce_y x odd; z = 1 }']]),
 ('r1_root_from_r', [['specs/Recovery.antt', 'root c x', 'root c r'], ['curves/src/Recovered.antt', 'record { x = x; y = nonce_y x odd; z = 1 }', 'record { x = x; y = nonce_y r odd; z = 1 }'], ['curves/src/Recovered.antt', 'odd b : Bool) → on_curve c x (nonce_y x odd) ≡ b', 'odd b : Bool) → on_curve c x (nonce_y r odd) ≡ b']]),
 ('r1_curve_test_of_r', [['specs/Recovery.antt', 'on_curve c x y', 'on_curve c r y'], ['curves/src/Recovered.antt', 'odd b : Bool) → on_curve c x (nonce_y x odd) ≡ b', 'odd b : Bool) → on_curve c r (nonce_y x odd) ≡ b']]),
 ('r1_w_from_x', [['specs/Recovery.antt', 'inverse c.order r', 'inverse c.order x'], ['curves/src/Recovered.antt', '(times c.order (minus c.order 0 (hash % c.order)) (inverse c.order r)) (times c.order s (inverse c.order r)) 64', '(times c.order (minus c.order 0 (hash % c.order)) (inverse c.order x)) (times c.order s (inverse c.order x)) 64']]),
 ('r1_any_x', [['curves/src/Recovered.antt', 'pub recovered_accepts : x % c.order ≡ r →', 'pub recovered_accepts : x ≡ x →']]),
 ('r1_x_is_r_twice', [['curves/src/Recovered.antt', '→ add r c.order % c.order ≡ r', '→ add r r % c.order ≡ r']]),
 ('r1_a_is_minus_2', [['specs/Algorithm.antt', 'a = 115792089210356248762697446949407573530086143415290314195533631308867097853948', 'a = 115792089210356248762697446949407573530086143415290314195533631308867097853949']]),
 ('r1_b_plus_1', [['specs/Algorithm.antt', '039467401291', '039467401292']]),
 ('r1_gx_plus_1', [['specs/Algorithm.antt', '082404635286', '082404635287']]),
 ('r1_gy_plus_1', [['specs/Algorithm.antt', '568414405109', '568414405110']]),
 ('r1_order_less_2', [['specs/Algorithm.antt', 'order = 115792089210356248762697446949407573529996955224135760342422259061068512044369', 'order = 115792089210356248762697446949407573529996955224135760342422259061068512044367']]),
 ('r1_order_less_2_both', [['specs/Algorithm.antt', 'order = 115792089210356248762697446949407573529996955224135760342422259061068512044369', 'order = 115792089210356248762697446949407573529996955224135760342422259061068512044367'], ['curves/src/Primes.antt', 'secp256r1_n = 115792089210356248762697446949407573529996955224135760342422259061068512044369', 'secp256r1_n = 115792089210356248762697446949407573529996955224135760342422259061068512044367']]),
 ('r1_field_plus_4', [['specs/Algorithm.antt', 'field = 115792089210356248762697446949407573530086143415290314195533631308867097853951', 'field = 115792089210356248762697446949407573530086143415290314195533631308867097853955']]),
 ('r1_inverse_changed', [['curves/src/FlatR1.antt', '086013549 }', '086013550 }']])]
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
