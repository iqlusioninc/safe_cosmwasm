# imports_spec.py OUT (runtime/wasm/specs/Imports.antt): writes specs/Imports.antt, the table of host functions that a module may import, with the types of each.
import sys
NAMES = [("print", 1), ("print_i32", 2), ("print_i64", 3), ("input_len", 4), ("input_read", 5), ("db_read", 7), ("db_write", 8),
         ("db_remove", 9), ("addr_validate", 10), ("debug", 11), ("db_scan", 16), ("db_next", 17), ("db_next_key", 18),
         ("db_next_value", 19), ("query_chain", 13), ("addr_canonicalize", 14), ("addr_humanize", 15), ("secp256k1_verify", 20),
         ("secp256k1_recover_pubkey", 21), ("secp256r1_verify", 22), ("secp256r1_recover_pubkey", 23), ("ed25519_verify", 24),
         ("ed25519_batch_verify", 25), ("bls12_381_aggregate_g1", 26), ("bls12_381_hash_to_g1", 27), ("bls12_381_hash_to_g2", 28),
         ("bls12_381_pairing_equality", 29), ("abort", 30), ("bls12_381_aggregate_g2", 12)]
SPECTEST = ["print", "print_i32", "print_i64", "print_i32_i32", "print_i64_i64"]
I32, I64 = 127, 126
T = {I32: 'i32', I64: 'i64'}
# The parameters and results of each function. 6, spectest's print, has no results and any parameters; 12 may have any type.
SIG = {1: ([I32, I32], []), 2: ([I32], []), 3: ([I64], []), 4: ([], [I32]), 5: ([I32, I32, I32], [I32]), 7: ([I32], [I32]),
       8: ([I32, I32], []), 9: ([I32], []), 10: ([I32], [I32]), 11: ([I32], []), 13: ([I32], [I32]), 14: ([I32, I32], [I32]),
       15: ([I32, I32], [I32]), 16: ([I32, I32, I32], [I32]), 17: ([I32], [I32]), 18: ([I32], [I32]), 19: ([I32], [I32]),
       20: ([I32, I32, I32], [I32]), 21: ([I32, I32, I32], [I64]), 22: ([I32, I32, I32], [I32]), 23: ([I32, I32, I32], [I64]),
       24: ([I32, I32, I32], [I32]), 25: ([I32, I32, I32], [I32]), 26: ([I32, I32], [I32]), 27: ([I32] * 4, [I32]),
       28: ([I32] * 4, [I32]), 29: ([I32] * 4, [I32]), 30: ([I32], [])}
by = lambda s: '[ ' + ', '.join(str(c) for c in s.encode()) + ' ]'
ls = lambda l: '[ ' + ', '.join(map(str, l)) + ' ]' if l else '[]'
o = ["-- Copyright 2026 iqlusion", "-- SPDX-License-Identifier: Apache-2.0", "",
     "-- The host functions that a module may import: which function each name is, and the types that an import of it may have.",
     "-- `decode` gives each import of a module the number that `host_of` gives its two names, and only if `allowed` says yes to its type.",
     "-- A name is its bytes; the comments show them as text. 12 is a function that ends the run. Types are 127 for i32 and 126 for i64.",
     "-- tools/imports_spec.py writes this file from its table.", "",
     "from Prim.Native.Nat use ℕ", "from RattleGenerated.Prelude use Bool, List, Some, [], cond, eqb, false, refl, true, ◌∷◌, ◌≡◌, ◌≢◌",
     "from native.List use get_elem?", "from Rattle.wasm.types use module-FuncType, module-Import",
     "from Rattle.wasm.specs.Region use Bytes", "",
     "-- Whether two strings of bytes are the same.",
     "unfoldable pub same_bytes : Bytes → Bytes → Bool",
     "same_bytes [] [] = true", "same_bytes [] (y ∷ ys) = false", "same_bytes (x ∷ xs) [] = false",
     "same_bytes (x ∷ xs) (y ∷ ys) = cond (eqb x y) (same_bytes xs ys) false", "",
     "pub same_bytes_is : (a b : Bytes) → same_bytes a b ≡ true → a ≡ b", "unfolding same_bytes",
     "same_bytes_is [] [] _ = refl", "same_bytes_is [] (y ∷ ys) is = absurd (grind_qf (is))", "same_bytes_is (x ∷ xs) [] is = absurd (grind_qf (is))",
     "same_bytes_is (x ∷ xs) (y ∷ ys) is =", "    let both : (eqb x y ≡ true) × (same_bytes xs ys ≡ true) = grind_qf (is) in",
     "    grind_qf (both.0, same_bytes_is xs ys both.1)", "",
     "pub same_bytes_self : (a : Bytes) → same_bytes a a ≡ true", "unfolding same_bytes",
     "same_bytes_self [] = refl", "same_bytes_self (x ∷ xs) = grind_qf (same_bytes_self xs)", "",
     "pub same_bytes_not : (a b : Bytes) → a ≢ b → same_bytes a b ≡ false",
     "same_bytes_not a b differs = grind_qf (λ (is : same_bytes a b ≡ true). differs (same_bytes_is a b is))", "",
     "-- \"env\", and \"spectest\" for the tests of the WebAssembly standard.",
     "abbrev pub env : Bytes", f"env = {by('env')}", "", "abbrev pub spectest : Bytes", f"spectest = {by('spectest')}", "",
          "abbrev pub names : Bytes → ℕ", "names field ="]
for n, k in NAMES:
    o.append(f"    cond (same_bytes field {by(n)}) {k} (  -- {n}")
o.append("    0" + ")" * len(NAMES))
o += ["", "abbrev pub spectest_of : Bytes → ℕ", "spectest_of field ="]
for n in SPECTEST:
    o.append(f"    cond (same_bytes field {by(n)}) 6 (  -- {n}")
o.append("    0" + ")" * len(SPECTEST))
o += ["", "-- The function that the field `field` of the module `place` is, or 0 for none.", "abbrev pub host_of : (place field : Bytes) → ℕ",
      "host_of place field = cond (same_bytes place env) (names field) (cond (same_bytes place spectest) (spectest_of field) 0)"]
o += ["", "-- Whether an import of function `id` may have these parameters and results.",
      "abbrev pub allowed : (id : ℕ) (params results : Bytes) → Bool", "allowed id params results ="]
for k in sorted(SIG):
    p, r = SIG[k]
    o.append(f"    cond (eqb id {k}) (cond (same_bytes params {ls(p)}) (same_bytes results {ls(r)}) false) (  -- ({', '.join(T[x] for x in p)}) -> ({', '.join(T[x] for x in r)})")
o.append("    cond (eqb id 6) (same_bytes results []) (cond (eqb id 12) true false)" + ")" * len(SIG))
o += ["", "-- An import is a function of the table, with a type that it allows.",
      "abbrev pub Entry : (types : List module-FuncType) (i : module-Import) → Type 0",
      "Entry types i = (place field : Bytes) × (host_of place field ≡ i.host) × (i.host ≢ 0)",
      "    × (ty : module-FuncType) × (get_elem? types i.ty ≡ Some ty) × (allowed i.host ty.params ty.results ≡ true)", "",
      "-- All imports of a module are.",
      "abbrev pub Imported : (types : List module-FuncType) (imports : List module-Import) → Type 0",
      "Imported types imports = (k : ℕ) (i : module-Import) → get_elem? imports k ≡ Some i → Entry types i"]
o.append("")
open(sys.argv[1], 'w').write('\n'.join(o))
