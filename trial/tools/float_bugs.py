"""den1-heavy float_bugs.py TOOLCHAIN WORK [PATTERN] [WORKERS]: puts one bug at a time into what the interpreter does with floats, with the stack of
calls and with signatures, and shows what its proof says. Every bug has to be refused, but for those named `not refused`, and the control proved. WORK is a folder for its files."""
import concurrent.futures as cf, os, queue, re, shutil, subprocess, sys, time
toolchain, work = map(os.path.realpath, sys.argv[1:3]); pattern, workers = (sys.argv[3:] + [''] * 2)[:2]; workers = int(workers or 2)
here = os.path.dirname(os.path.abspath(__file__)); runtime = f'{here}/../runtime'
BUGS = [('control', '', ''),
 ('a call takes nothing of the stack', 'm.used = used + 1;', 'm.used = m.used;', 'exec.rt'),
 ('a call forgets its return address', 'm.used = used + 1;', 'm.used = used;', 'exec.rt'),
 ('a return gives nothing back', 'm.used = f.used;', '', 'exec.rt'),
 ('a return gives back what the caller has as well', 'm.used = f.used;', 'm.used = 0;', 'exec.rt'),
 ('the frame forgets what was in use', 'labels: m.label_base, used: m.used }', 'labels: m.label_base, used: 0 }', 'exec.rt'),
 ('nothing is too deep', 'let used = m.used.saturating_add(between).saturating_add(func.words);\n    if used > STACK_WORDS {', 'let used = m.used.saturating_add(between).saturating_add(func.words);\n    if false {', 'exec.rt'),
 ('two words too many fit', 'saturating_add(func.words);\n    if used > STACK_WORDS {', 'saturating_add(func.words);\n    if used > STACK_WORDS + 2 {', 'exec.rt'),
 ('an indirect call costs no more than another', 'm.used.saturating_add(between).saturating_add(func.words)', 'm.used.saturating_add(func.words)', 'exec.rt'),
 ('secp256k1_verify costs 1 us more', 'SECP256K1_VERIFY { 96 }', 'SECP256K1_VERIFY { 97 }', 'signature.rt'),
 ('ed25519_verify costs what secp256k1_verify does', 'ED25519_VERIFY { 35 }', 'ED25519_VERIFY { 96 }', 'signature.rt'),
 ('the two recoveries cost the same', '{ 194 } else { 592 }', '{ 194 } else { 194 }', 'signature.rt'),
 ('the two checks of ECDSA change curves', '    charge(fuel, SIGNATURE_FUEL + MESSAGE_FUEL * signed.len() as u64)?;', '    charge(fuel, SIGNATURE_FUEL + MESSAGE_FUEL * signed.len() as u64)?;\n    let id = id ^ 2;', 'signature.rt'),
 ('the two recoveries change curves', '    charge(fuel, SIGNATURE_FUEL)?;', '    charge(fuel, SIGNATURE_FUEL)?;\n    let id = id ^ 2;', 'signature.rt'),
 ('a parameter of 256 is taken', 'if parameter > 255 {', 'if parameter > 256 {', 'signature.rt'),
 ('a parameter that is no byte has the code of the hash', 'Ok(Err(6))', 'Ok(Err(3))', 'signature.rt'),
 ('the message and the key change places', 'edwards::verify(&edwards::ed25519(), signed, signature, key)', 'edwards::verify(&edwards::ed25519(), key, signature, signed)', 'signature.rt'),
 ('the pointers of a check are turned round', 'verify(mem, id, signed_ptr, signature_ptr, key_ptr,', 'verify(mem, id, signed_ptr, key_ptr, signature_ptr,', 'host.rt'),
 ('a check always says valid', 'signature_ptr, key_ptr, fuel, gas)?;\n        stack.push(code as u64);', 'signature_ptr, key_ptr, fuel, gas)?;\n        stack.push(0);', 'host.rt'),
 ('a batch always says valid', 'keys_ptr, fuel, gas)?;\n        stack.push(code as u64);', 'keys_ptr, fuel, gas)?;\n        stack.push(0);', 'host.rt'),
 ('the pointers of a batch are turned round', 'batch(mem, messages_ptr, signatures_ptr, keys_ptr,', 'batch(mem, messages_ptr, keys_ptr, signatures_ptr,', 'host.rt'),
 ('the signatures of a batch are its keys too', 'signature::batch(messages, signatures, keys,', 'signature::batch(messages, signatures, signatures,', 'host.rt'),
 ('a signature of a batch costs 1 us more', '} else { 24 + 21 * count }', '} else { 24 + 22 * count }', 'signature.rt'),
 ('a batch with one key costs what another does', '{ 36 + 10 * count } else', '{ 24 + 21 * count } else', 'signature.rt'),
 ('the price of a batch is for one signature, not one key', 'checks(ks.len(), count)', 'checks(ss.len(), count)', 'signature.rt'),
 ('hashing a shared message again is free', ' * MICROSECOND + again * HASHED_BYTE)?;', ' * MICROSECOND)?;', 'signature.rt'),
 ('a byte that is hashed again costs 1,999', 'const HASHED_BYTE: u64 = 2000;', 'const HASHED_BYTE: u64 = 1999;', 'signature.rt'),
 ('the first time counts as hashing again too', 'messages[0].len() as u64 * (count - 1)', 'messages[0].len() as u64 * count', 'signature.rt'),
 ('a message of a batch may be 1 byte longer', 'const MOST_MESSAGE: usize = 131072;', 'const MOST_MESSAGE: usize = 131073;', 'signature.rt'),
 ('the signatures and the keys of a batch change places', '&ms, &ss, &ks)', '&ms, &ks, &ss)', 'signature.rt'),
 ('the length of a section has its lowest byte first', '16777216 * (b[i] as usize) + 65536 * (b[i + 1] as usize) + 256 * (b[i + 2] as usize) + b[i + 3] as usize', '16777216 * (b[i + 3] as usize) + 65536 * (b[i + 2] as usize) + 256 * (b[i + 1] as usize) + b[i] as usize', 'sections.rt'),
 ('a section begins 1 byte late', '&data[end - size..end]', '&data[end - size + if size > 0 { 1 } else { 0 }..end]', 'sections.rt'),
 ('a section keeps its length', '&data[end - size..end]', '&data[end - size..at]', 'sections.rt'),
 ('every section is the last one', 'list.push(last_first[left]);', 'list.push(last_first[0]);', 'sections.rt'),
 ('a section takes one byte more', 'at = end - size;', 'at = end - size - if end - size > 0 { 1 } else { 0 };', 'sections.rt'),
 ('bytes may be left before the first section', '    if at != 0 {', '    at = at / 4;\n    if at != 0 {', 'sections.rt'),
 ('the hash and the signature of a recovery change places', 'recover(&inst.memory, id, hash_ptr, signature_ptr,', 'recover(&inst.memory, id, signature_ptr, hash_ptr,', 'exec.rt'),
 ('why there is no key is in the low half', 'code as u64 * 4294967296', 'code as u64', 'exec.rt'),
 ('a recovery gives no key', 'give(m, inst, host::copied(&key),', 'give(m, inst, Vec::new(),', 'exec.rt'),
 ('f32.lt is le', 'op == 0x5d { x < y }', 'op == 0x5d { x <= y }'),
 ('f64.ne is eq', 'op == 0x62 { x != y }', 'op == 0x62 { x == y }'),
 ('f64.ge is gt', 'op == 0x65 { x <= y } else { x >= y }', 'op == 0x65 { x <= y } else { x > y }'),
 ('min of the two zeros is the first', 'else { a >= 0x8000_0000 }', 'else { true }'),
 ('f64.max of the two zeros is the negative one', 'else { a >= 0x8000_0000_0000_0000 }', 'else { a < 0x8000_0000_0000_0000 }'),
 ('f32.min is max', 'minmax32(a, b, op == 0x96)', 'minmax32(a, b, op != 0x96)'),
 ('min ignores a NaN on the right', 'if x.is_nan() || y.is_nan() {\n        return NAN64;', 'if x.is_nan() || x.is_nan() {\n        return NAN64;'),
 ('f32.ceil is of another number', 'op == 0x8d { x.ceil() }', 'op == 0x8d { f32_of(a ^ 1).ceil() }'),
 ('f64.nearest is of another number', 'f64::from_bits(a).round_ties_even()', 'f64::from_bits(a ^ 1).round_ties_even()'),
 ('f64.sqrt of another number', 'f64::from_bits(a).round_ties_even()) } else { x.sqrt() }', 'f64::from_bits(a).round_ties_even()) } else { f64_of(a / 2).sqrt() }'),
 ('promote gives every NaN alike', 'return bits / 0x8000_0000 * 0x8000_0000_0000_0000 + NAN64 + bits % 0x40_0000 * 0x2000_0000;', 'return NAN64;'),
 ('demote loses the sign of a NaN', 'return a / 0x8000_0000_0000_0000 * 0x8000_0000 + NAN32', 'return NAN32'),
 ('i32 is converted without its sign', 'op == 0xb7 { FloatCast::cast(low.cast_signed()) }', 'op == 0xb7 { FloatCast::cast(low) }'),
 ('u64 is converted with a sign', 'op == 0xb9 { FloatCast::cast(a.cast_signed()) } else { FloatCast::cast(a) }', 'op == 0xb9 { FloatCast::cast(a.cast_signed()) } else { FloatCast::cast(a.cast_signed()) }'),
 ('i32 begins at -2^31 + 1', 'else { -0x8000_0000 };', 'else { -0x7fff_ffff };'),
 ('i64 is one number longer', 'let high = low + all - 1;', 'let high = low + all;'),
 ('a number too large saturates to 0', 'return if sat { Ok(high as u64) }', 'return if sat { Ok(0) }'),
 ('a number too small saturates to 0', 'Ok((if signed { low + all } else { 0 }) as u64)', 'Ok(0)'),
 ('a NaN is cast to 0 without a trap', 'return if sat { Ok(0) } else { Err(BAD_CONVERSION) };', 'return if sat { Ok(0) } else { Ok(0) };'),
 ('a negative number keeps its size', 'whole < 0 { whole + all }', 'whole < 0 { -whole }'),
 ('casts from f64 read an f32', 'whole_part(k % 4 < 2, a)', 'whole_part(k % 4 < 3, a)'),
 ('signed and unsigned casts change places', 'fitted(whole, k % 2 == 0,', 'fitted(whole, k % 2 == 1,'),
 ('a cast that saturates traps', 'k >= 4, sat)', 'k >= 4, false)'),
 ('the operands change places', 'let b = pop(stack)?;\n        let a = pop(stack)?;\n        let r = two', 'let a = pop(stack)?;\n        let b = pop(stack)?;\n        let r = two'),
 ('the result is there twice', '        stack.push(r);\n        return Ok(());', '        stack.push(r);\n        stack.push(r);\n        return Ok(());')]
BUGS = [(*b, 'float.rt')[:4] for b in BUGS]
V, H, M = 'curves.rt', 'host.rt', 'module.rt'
BUGS += [
 ('imports: hash_to_g1 is hash_to_g2', 'else if same_is(field, b"bls12_381_hash_to_g1") { BLS_HASH_G1 }', 'else if same_is(field, b"bls12_381_hash_to_g1") { BLS_HASH_G2 }', H),
 ('imports: db_read is db_write', 'if same_is(field, b"db_read") { DB_READ }', 'if same_is(field, b"db_read") { DB_WRITE }', H),
 ('imports: a name has a typo', 'same_is(field, b"db_next_key")', 'same_is(field, b"db_next_kye")', H),
 ('imports: abort is not there', '        else if same_is(field, b"abort") { NOT_YET }\n', '', H),
 ('imports: the module is "enw"', 'if same_is(place, b"env") {', 'if same_is(place, b"enw") {', H),
 ("imports: spectest's print_i64 is not there", '        else if same_is(field, b"print_i64") { SPECTEST_PRINT }\n', '', H),
 ('imports: a sum of points takes three numbers', 'id == BLS_AGGREGATE_G1 { types(t, &TWO_I32, &ONE_I32) }', 'id == BLS_AGGREGATE_G1 { types(t, &THREE_I32, &ONE_I32) }', H),
 ('imports: a hash takes an i64 first', 'const FOUR_I32: [u8; 4] = [I32, I32, I32, I32];', 'const FOUR_I32: [u8; 4] = [I64, I32, I32, I32];', H),
 ('imports: a recovery gives an i32', 'SECP256K1_RECOVER || id == SECP256R1_RECOVER { types(t, &THREE_I32, &ONE_I64) }', 'SECP256K1_RECOVER || id == SECP256R1_RECOVER { types(t, &THREE_I32, &ONE_I32) }', H),
 ('imports: input_len takes a parameter', 'id == INPUT_LEN { types(t, &NO_TYPES, &ONE_I32) }', 'id == INPUT_LEN { types(t, &ONE_I32, &ONE_I32) }', H),
 ('imports: a function that ends the run may not be imported', 'else if id == NOT_YET { true }', 'else if id == NOT_YET { false }', H),
 ('imports: the results of a type are not looked at', 'same_is(&t.params, p) && same_is(&t.results, r)', 'same_is(&t.params, p)', H),
 ('imports: each name is the same as itself only', '    same(a, b)\n}', '    same(a, a)\n}', M),
 ('imports: an import has the first type', 'm.imports.push(Import { host: id, ty: t });', 'm.imports.push(Import { host: id, ty: 0 });', M),
 ('imports: any type will do', '!host::fits(id, &m.types[t])', '!host::fits(host::NOT_YET, &m.types[t])', M),
 ('imports: an import is of another function', 'm.imports.push(Import { host: id, ty: t });', 'm.imports.push(Import { host: id + 1, ty: t });', M),
 ('not refused: the two names of an import change places, as no proof says what the names in the bytes are', 'add_import(m, module, field, t)?;', 'add_import(m, field, module, t)?;', M),
]
V, H = 'curves.rt', 'host.rt'
BUGS += [
 ('bls: a point of a sum costs 1 us more', '(68 + 12 * count)', '(68 + 13 * count)', V),
 ('bls: a sum costs 1 us more', '(68 + 12 * count)', '(69 + 12 * count)', V),
 ('bls: hashing to G1 costs 1 us more', '{ 563 } else { 871 }', '{ 564 } else { 871 }', V),
 ('bls: the prices of hashing change places', '{ 563 } else { 871 }', '{ 871 } else { 563 }', V),
 ('bls: a pair costs 1 us less', '163 * ((ps.len() / 48) as u64 + 1)', '162 * ((ps.len() / 48) as u64 + 1)', V),
 ('bls: a pairing is priced for one pair less', '163 * ((ps.len() / 48) as u64 + 1)', '163 * ((ps.len() / 48) as u64)', V),
 ('bls: one point may be too many', 'pub const MOST_POINTS: u32 = 2097152;', 'pub const MOST_POINTS: u32 = 2097200;', V),
 ('bls: the request for a hash has another tag', 'r.push(id - 25);', 'r.push(id - 24);', V),
 ('bls: the request for a hash has no length', '    r.extend_from_slice(&word(msg.len()));\n', '', V),
 ('bls: the message and the domain change places', '    r.extend_from_slice(msg);\n    r.extend_from_slice(dst);', '    r.extend_from_slice(dst);\n    r.extend_from_slice(msg);', V),
 ('bls: a point of G1 is as long as one of G2', '{ 48 } else { 96 }', '{ 96 } else { 96 }', V),
 ('bls: the first code of the shape is the second', 'ps.len() % 48 != 0 {\n        11', 'ps.len() % 48 != 0 {\n        12', V),
 ('bls: as many points of each are not needed', 'ps.len() / 48 != qs.len() / 96', 'false', V),
 ('bls: the request for a pairing has no length of r', '    v.extend_from_slice(&word(r.len()));\n', '', V),
 ('bls: r and s change places', '    v.extend_from_slice(r);\n    v.extend_from_slice(s);', '    v.extend_from_slice(s);\n    v.extend_from_slice(r);', V),
 ('bls: the request for a pairing has the tag of a hash', 'v.push(4);', 'v.push(3);', V),
 ('bls: a pairing may answer 2', 'answer[0] != 1 && answer[0] != 8)', 'answer[0] != 1 && answer[0] != 2)', V),
 ('bls: another hash function is told before it is paid', '    curves::pay_hash(id, gas)?;\n    if f != 0 {\n        return Ok(None);\n    }', '    if f != 0 {\n        return Ok(None);\n    }\n    curves::pay_hash(id, gas)?;', H),
 ('bls: a point of the wrong size will do', 'if point.len() != curves::point_size(id) {', 'if false {', H),
 ('bls: another hash function gets another code', '{ return Ok(9) };', '{ return Ok(10) };', H),
 ('bls: the shape is checked before it is paid', '    curves::pay_pairing(ps, gas)?;\n    let wrong = curves::shape(ps, qs);', '    let wrong = curves::shape(ps, qs);\n    if wrong != 0 {\n        return Ok(Err(wrong));\n    }\n    curves::pay_pairing(ps, gas)?;', H),
 ('bls: r may be as long as a point of G2', 'let r = region::read(memory, r_ptr, G1, gas)?;', 'let r = region::read(memory, r_ptr, G2, gas)?;', H),
 ('bls: a sum that is written says 1', 'region::write(memory, out_ptr, &sum)?;\n            Ok(0)', 'region::write(memory, out_ptr, &sum)?;\n            Ok(1)', H),
 ('bls: the pointers of a sum change places', 'aggregate(mem, points_ptr, out_ptr,', 'aggregate(mem, out_ptr, points_ptr,', H),
 ('bls: the message and the domain of a hash change places', 'hash(h, mem, id, f, msg_ptr, dst_ptr,', 'hash(h, mem, id, f, dst_ptr, msg_ptr,', H),
 ('bls: hashing to G1 hashes to G2', 'hash(h, mem, id, f,', 'hash(h, mem, BLS_HASH_G2, f,', H),
 ('bls: r and s of a pairing change places', 'pairing(h, mem, ps_ptr, qs_ptr, r_ptr, s_ptr,', 'pairing(h, mem, ps_ptr, qs_ptr, s_ptr, r_ptr,', H),
 ('bls: a pairing always says equal', 'let code = pairing(h, mem, ps_ptr, qs_ptr, r_ptr, s_ptr, fuel, gas)?;\n        stack.push(code as u64);', 'let code = pairing(h, mem, ps_ptr, qs_ptr, r_ptr, s_ptr, fuel, gas)?;\n        stack.push(0);', H),
 ('bls: a missing answer is not asked for', '        h.wants = Some(copied(request));\n', '', H),
]
source = {f: open(f'{runtime}/wasm/src/{f}').read() for f in {b[3] for b in BUGS}}
lost = [name for name, old, new, f in BUGS if old and source[f].count(old) != 1]
if lost: sys.exit(f'not found once: {lost}')
# The library of signatures, which the bugs leave alone, is proved once.
shutil.rmtree(f'{work}/below', ignore_errors=True); shutil.copytree(f'{runtime}/scripts', f'{work}/below/scripts')
subprocess.run([sys.executable, f'{here}/../signatures/scripts/library.py', f'{here}/../signatures', f'{work}/below/sig'], check=True)
subprocess.run([f'{here}/jail', toolchain, f'{work}/below', 'bash', 'scripts/library.sh', '/w/slib', 'sig=/w/sig'], check=True)
free = queue.Queue(); [free.put(i) for i in range(workers)]
def tried(bug):
    name, old, new, file = bug; i = free.get(); at = f'{work}/float{i}'
    try:
        shutil.rmtree(at, ignore_errors=True); shutil.copytree(runtime, f'{at}/runtime'); shutil.copytree(f'{work}/below/slib', f'{at}/slib')
        if old: open(f'{at}/runtime/wasm/src/{file}', 'w').write(source[file].replace(old, new))
        script = open(f'{at}/runtime/scripts/prove-program.sh').read(); cut = script.index('echo "[$(date -u +%T)] $name: verdict"')
        open(f'{at}/runtime/scripts/theorem.sh', 'w').write(script[:cut]); began = time.time()
        p = subprocess.run([f'{here}/jail', toolchain, at, 'env', 'BELOW=/w/slib/sig', 'bash', '/w/runtime/scripts/theorem.sh', '/w/runtime/wasm', 'wasm', '/w/out'],
            capture_output=True, text=True, env={**os.environ, 'THREADS': str(8 // workers)})
        said = re.findall(r'^error.*|^    goal [^,\n]*', p.stdout + p.stderr, re.M)
    finally: free.put(i)
    errors = re.findall(r'^error.*(?:\n(?!error|\n).*)*', p.stdout + p.stderr, re.M)
    weak = bool(errors) and all(re.search('has no field|projects from a|not in scope(?! here)|that can be named', x) for x in errors) and not any('goal' in x[:9] for x in said)
    fine = (p.returncode == 0) == (name == 'control' or name.startswith('not refused')) and (p.returncode == 0 or bool(said)) and not weak
    print('' if fine else 'WEAK' if weak else 'WRONG', name, '->', 'proved' if p.returncode == 0 else 'refused', f'{time.time() - began:.0f}s', ' | '.join(s.strip() for s in said[:3])[:260], flush=True)
    return not fine
todo = [b for b in BUGS if b[0] == 'control' or re.search(pattern, b[0])]
with cf.ThreadPoolExecutor(workers) as pool: bad = sum(pool.map(tried, todo))
print('tried:', len(todo), 'wrong:', bad); sys.exit(bool(bad))
