"""ANTT=... den1-heavy curve_bugs.py TOOLCHAIN WORK [WORKERS] [PATTERN]: puts one error at a time into `Algorithm.antt`, `Recovery.antt`, `Edwards.antt` or `Bls.antt`, and shows what the proof
says that they are ECDSA, Ed25519's check and the sum of points of BLS12-381. Where the proof only restates the program, the error is made in the restatement too, so that a later step has to refuse it.
Every error has to be refused, and the control proved. WORK is a new folder for its files."""
import concurrent.futures as cf, os, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); workers = int((sys.argv[3:] + ['3'])[0]); pattern = (sys.argv[4:] + [''])[0]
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
 ('r1_inverse_changed', [['curves/src/FlatR1.antt', '086013549 }', '086013550 }']]),
 ('ed_d_plus_1', [['specs/Edwards.antt', '533085940283555', '533085940283556']]),
 ('ed_imaginary_plus_1', [['specs/Edwards.antt', '073123829784752', '073123829784753']]),
 ('ed_base_y_plus_1', [['specs/Edwards.antt', '603165251855960', '603165251855961']]),
 ('ed_base_t_plus_1', [['specs/Edwards.antt', '829533817101731', '829533817101732']]),
 ('ed_sum_x_f_h', [['specs/Edwards.antt', 'record { x = t f g; y = t h i;', 'record { x = t f h; y = t h i;']]),
 ('ed_c_not_doubled', [['specs/Edwards.antt', 'let c = t (t p.t (s d d)) q.t in', 'let c = t (t p.t d) q.t in'], ['curves/src/Extended.antt', 'C = times field (times field p.t (plus field d d)) q.t', 'C = times field (times field p.t d) q.t'], ['curves/src/Extended.antt', "* ℕ↑ p.z * (d' + d') * (t.x", "* ℕ↑ p.z * d' * (t.x"], ['curves/src/Extended.antt', 's.t_is (plus_is field d d)) t.t_is', 's.t_is refl) t.t_is'], ['curves/src/Extended.antt', "(z₁ + z₁) * z₂ - x₁ * y₁ * z₁ * (d' + d')", "(z₁ + z₁) * z₂ - x₁ * y₁ * z₁ * d'"], ['curves/src/Extended.antt', "(z₁ + z₁) * z₂ + x₁ * y₁ * z₁ * (d' + d')", "(z₁ + z₁) * z₂ + x₁ * y₁ * z₁ * d'"]]),
 ('ed_opposite_keeps_t', [['specs/Edwards.antt', 't = minus field 0 p.t }', 't = p.t }']]),
 ('ed_digit_place_62', [['specs/Edwards.antt', 'let place = 63 - n in', 'let place = 62 - n in'], ['curves/src/Extended.antt', 'let place : sub 63 k ≡ j', 'let place : sub 62 k ≡ j']]),
 ('ed_nothing_y_0', [['specs/Edwards.antt', 'nothing = record { x = 0; y = 1; z = 1; t = 0 }', 'nothing = record { x = 0; y = 0; z = 1; t = 0 }']]),
 ('ed_is_nothing_x_only', [['specs/Edwards.antt', 'is_nothing p = eqb p.x 0 && eqb p.y p.z', 'is_nothing p = eqb p.x 0 && eqb p.z p.z']]),
 ('ed_decode_no_final_check', [['specs/Edwards.antt', 'cond (eqb (t v (t x x)) u) (some (record { x = x; y = y; z = 1; t = t x y })) none', 'some (record { x = x; y = y; z = 1; t = t x y })'], ['curves/src/Decoding.antt', 'check = eqb (times field v (times field x2 x2)) u', 'check = true'], ['curves/src/Decoding.antt', 'check_true x h = same_of _ _ (times_fits field positive _ _) u_fits\n    (times_is field v _ ∙ ap (λ t. V * t) (times_is field x2 x2 ∙ x2_square) ∙ x1_root x h)', 'check_true x h = refl']]),
 ('ed_decode_exponent_quarter', [['specs/Edwards.antt', '((field - 5) / 8)', '((field - 5) / 4)'], ['curves/src/Decoding.antt', '(sub field 5 / 8))', '(sub field 5 / 4))'], ['curves/src/Decoding.antt', 'eighth = (field - 5) / 8', 'eighth = (field - 5) / 4'], ['curves/src/Decoding.antt', 'eighth_is : sub field 5 / 8', 'eighth_is : sub field 5 / 4']]),
 ('ed_decode_sign_ignored', [['specs/Edwards.antt', 'let x = cond (eqb (x % 2) (number / 2 ^ 255)) x (minus field 0 x) in', 'let x = x in'], ['curves/src/Decoding.antt', 'x2 = cond (eqb (x1 % 2) bit) x1 (minus field 0 x1)', 'x2 = x1'], ['curves/src/Decoding.antt', 'x2_fits = pick (eqb (x1 % 2) bit) where', 'x2_fits = x1_fits where'], ['curves/src/Decoding.antt', 'x2_square = pick (eqb (x1 % 2) bit) where', 'x2_square = refl where']]),
 ('ed_s_unchecked', [['specs/Edwards.antt', 'ltb s order && is_nothing (double', 'is_nothing (double'], ['curves/src/Eddsa.antt', 'body a r = ltb s order && is_nothing (double (double (double (add (combine base (opposite a) s k 64) (opposite r)))))', 'body a r = is_nothing (double (double (double (add (combine base (opposite a) s k 64) (opposite r)))))']]),
 ('ed_two_doublings', [['specs/Edwards.antt', 'is_nothing (double (double (double sum)))', 'is_nothing (double (double sum))'], ['curves/src/Eddsa.antt', 'body a r = ltb s order && is_nothing (double (double (double (add (combine base (opposite a) s k 64) (opposite r)))))', 'body a r = ltb s order && is_nothing (double (double (add (combine base (opposite a) s k 64) (opposite r))))'], ['curves/src/Eddsa.antt', '(opposite r))))) ((s • B + k • - A + - R) + (s • B + k • - A + - R) + ((s • B + k • - A + - R) + (s • B + k • - A + - R)) + ((s • B + k • - A + - R) + (s • B + k • - A + - R) + ((s • B + k • - A + - R) + (s • B + k • - A + - R))))', '(opposite r)))) ((s • B + k • - A + - R) + (s • B + k • - A + - R) + ((s • B + k • - A + - R) + (s • B + k • - A + - R)))'], ['curves/src/Eddsa.antt', 'Is (double (double (double (add (combine', 'Is (double (double (add (combine'], ['curves/src/Eddsa.antt', 'sum_is h = double_is _ _ (double_is _ _ (double_is _ _ (add_is', 'sum_is h = double_is _ _ (double_is _ _ (add_is'], ['curves/src/Eddsa.antt', '(opposite_is r R ir))))', '(opposite_is r R ir)))'], ['curves/src/Eddsa.antt', '(s • B + k • - A + - R) + (s • B + k • - A + - R) + ((s • B + k • - A + - R) + (s • B + k • - A + - R))\n        + ((s • B + k • - A + - R) + (s • B + k • - A + - R) + ((s • B + k • - A + - R) + (s • B + k • - A + - R))) ≡ 𝟘', '(s • B + k • - A + - R) + (s • B + k • - A + - R) + ((s • B + k • - A + - R) + (s • B + k • - A + - R)) ≡ 𝟘'], ['curves/src/Eddsa.antt', 'ap (λ T. T + T + (T + T) + (T + T + (T + T)))', 'ap (λ T. T + T + (T + T))'], ['curves/src/Eddsa.antt', 'let S = X + - Y + - Z in S + S + (S + S) + (S + S + (S + S))', 'let S = X + - Y + - Z in S + S + (S + S)']]),
 ('ed_r_not_negated', [['specs/Edwards.antt', '64) (opposite r) in', '64) r in'], ['curves/src/Eddsa.antt', 'body a r = ltb s order && is_nothing (double (double (double (add (combine base (opposite a) s k 64) (opposite r)))))', 'body a r = ltb s order && is_nothing (double (double (double (add (combine base (opposite a) s k 64) r))))'], ['curves/src/Eddsa.antt', '(s • B + k • - A + - R)', '(s • B + k • - A + R)'], ['curves/src/Eddsa.antt', '(opposite_is r R ir)', 'ir'], ['curves/src/Eddsa.antt', '64) (opposite r))))) (', '64) r)))) ('], ['curves/src/Eddsa.antt', 'ap (λ t. s • B + t + - R)', 'ap (λ t. s • B + t + R)'], ['curves/src/Eddsa.antt', 'let S = X + - Y + - Z in S + S + (S + S) + (S + S + (S + S))', 'let S = X + - Y + Z in S + S + (S + S) + (S + S + (S + S))']]),
 ('ed_order_minus_8_both', [['specs/Edwards.antt', 'order = 7237005577332262213973186563042994240857116359379907606001950938285454250989', 'order = 7237005577332262213973186563042994240857116359379907606001950938285454250981'], ['curves/src/Primes.antt', 'ed25519_l = 7237005577332262213973186563042994240857116359379907606001950938285454250989', 'ed25519_l = 7237005577332262213973186563042994240857116359379907606001950938285454250981']]),
 ('bls_b_plus_1', [['specs/Bls.antt', 'b = 4;', 'b = 5;']]),
 ('bls_order_less_2', [['specs/Bls.antt', '938581184513', '938581184511']]),
 ('bls_field_plus_4', [['specs/Bls.antt', '894272559787', '894272559791']]),
 ('bls_gy_plus_1', [['specs/Bls.antt', '391756441569', '391756441570']]),
 ('bls_beta_plus_1', [['specs/Bls.antt', '731620350', '731620351']]),
 ('bls_beta_is_1', [['specs/Bls.antt', 'beta = 793479390729215512621379701633421447060886740281060493010456487427281649075476305620758731620350', 'beta = 1']]),
 ('bls_beta_squared', [['specs/Bls.antt', 'beta = 793479390729215512621379701633421447060886740281060493010456487427281649075476305620758731620350', 'beta = 4002409555221667392624310435006688643935503118305586438271171395842971157480381377015405980053539358417135540939436']]),
 ('bls_parameter_plus_1', [['specs/Bls.antt', '15132376222941642752', '15132376222941642753']]),
 ('bls_digit', [['specs/Bls.antt', '2 ^ (63 - i)', '2 ^ (62 - i)'], ['curves/src/BlsG1.antt', 'let place : sub 63 i ≡ j', 'let place : sub 62 i ≡ j']]),
 ('bls_climb_once', [['specs/Bls.antt', 'climb (climb (record { x = x; y = y; z = 1 }) parameter 64) parameter 64', 'climb (record { x = x; y = y; z = 1 }) parameter 64'], ['curves/src/BlsG1.antt', 'q = climb (climb (record { x = x; y = y; z = 1 }) parameter 64) parameter 64', 'q = climb (record { x = x; y = y; z = 1 }) parameter 64']]),
 ('bls_group_any_sign', [['specs/Bls.antt', '(t (minus g1.field 0 y) (t zz q.z))', '(t y (t zz q.z))'], ['curves/src/BlsG1.antt', 'times g1.field (minus g1.field 0 y) (times g1.field zz q.z)', 'times g1.field y (times g1.field zz q.z)']]),
 ('bls_group_x_only', [['specs/Bls.antt', '(eqb q.x (t (t beta x) zz) && eqb q.y (t (minus g1.field 0 y) (t zz q.z)))', 'eqb q.x (t (t beta x) zz)'], ['curves/src/BlsG1.antt', '(eqb q.x new_x && eqb q.y new_y)\n', 'eqb q.x new_x\n']]),
 ('bls_group_not_tested', [['specs/Bls.antt', 'on_curve g1 x (root g1 x) && in_group x y', 'on_curve g1 x (root g1 x)'], ['curves/src/BlsBytes.antt', 'on_curve g1 x z && in_group x y ≡ true', 'on_curve g1 x z ≡ true']]),
 ('bls_curve_not_tested', [['specs/Bls.antt', 'on_curve g1 x (root g1 x) && in_group x y', 'in_group x y'], ['curves/src/BlsBytes.antt', 'on_curve g1 x z && in_group x y ≡ true', 'in_group x y ≡ true']]),
 ('bls_large_is_small', [['specs/Bls.antt', 'ltb ((g1.field - 1) / 2) y', 'ltb y ((g1.field - 1) / 2)']]),
 ('bls_size_ignored', [['specs/Bls.antt', 'cond (eqb (cond (large y) 1 0) (cond larger 1 0)) y (minus g1.field 0 y)', 'y']]),
 ('bls_form_7_refused', [['specs/Bls.antt', 'eqb form 6 || eqb form 7', 'eqb form 6']]),
 ('bls_x_past_the_field', [['specs/Bls.antt', ' || not (ltb x g1.field)', ''], ['curves/src/BlsBytes.antt', 'not (eqb form 4 || eqb form 5) || not (ltb x g1.field) ≡ false', 'not (eqb form 4 || eqb form 5) ≡ false']]),
 ('bls_zero_written_7', [['specs/Bls.antt', '(6 * 2 ^ 381)', '(7 * 2 ^ 381)']]),
 ('bls_written_other_y', [['specs/Bls.antt', 'cond (large y) 5 4 * 2', 'cond (large y) 4 5 * 2'], ['curves/src/BlsBytes.antt', "(cond (large y') 5 4)", "(cond (large y') 4 5)"]]),
 ('bls_written_y_factor', [['specs/Bls.antt', 't p.y (t square by)', 't p.y square'], ['curves/src/BlsBytes.antt', "y' = times g1.field p.y (times g1.field square by_z)", "y' = times g1.field p.y square"]]),
 ('bls_sum_of_the_last', [['specs/Bls.antt', 'some (add g1 sum p)', 'some p'], ['curves/src/BlsBytes.antt', 'some p ↦ some (A.add g1 sum p)', 'some p ↦ some p']]),
 ('bls_cut_point_left_out', [['specs/Bls.antt', '(cond (not (eqb (length bytes % 48) 0)) (inl 15)', '(cond false (inl 15)']]),
 ('bls_part_49', [['specs/Bls.antt', 'number_at bytes (48 * i) 48', 'number_at bytes (49 * i) 48']])]
lost = [n for n, edits in BUGS for f, old, _ in edits if open(f'{crate}/{f}').read().count(old) < 1 or f.startswith('specs') and open(f'{crate}/{f}').read().count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
def tried(bug):
    name, edits = bug; at = f'{work}/{name}'; shutil.copytree(crate, f'{at}/signatures', ignore=shutil.ignore_patterns('target')); began = time.time()
    for f, old, new in edits:
        f = f'{at}/signatures/{f}'; text = open(f).read(); open(f, 'w').write(text.replace(old, new))
    p = subprocess.run([f'{at}/signatures/try', toolchain, f'{at}/work', 'curves'], capture_output=True, text=True, env=os.environ | {'CHECK': 'Ecdsa Recovered Eddsa BlsBytes' if name == 'control' else 'Eddsa' if name.startswith('ed_') else 'BlsBytes' if name.startswith('bls_') else 'Ecdsa Recovered'}); said = p.stdout + p.stderr
    errors = [e for e in re.findall(r'^\S+\.antt:\d+:\d+: (?!note|warning).*', said, re.M)]
    fine = (p.returncode == 0) == (name == 'control') and (name == 'control' or bool(errors))
    print('' if fine else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(errors[:2])[:300], flush=True)
    return not fine
todo = [b for b in BUGS if b[0] == 'control' or re.search(pattern, b[0])]
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
