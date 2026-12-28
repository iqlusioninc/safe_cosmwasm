"""library.py SIGNATURES OUT: the check of signatures as a library, for the interpreter, without its command line for the tests."""
import os, re, shutil, sys
signatures, out = sys.argv[1:]
shutil.rmtree(out, ignore_errors=True)
for d in ('src', 'specs', 'proofs'): shutil.copytree(f'{signatures}/{d}', f'{out}/{d}')
main = open(f'{out}/src/main.rt').read()
for f in ('src/main.rt', 'proofs/Main.antt'): os.remove(f'{out}/{f}')
mods = re.findall(r'^mod (\w+);', main, re.M)
open(f'{out}/src/lib.rt', 'w').write('// Copyright 2026 iqlusion\n// SPDX-License-Identifier: Apache-2.0\n\n//! The crate without its command line.\n\n#![targets("x86_64-linux")]\n#![total]\n\n'
    + ''.join(f'pub mod {m};\n' for m in mods))
lib = open(f'{out}/proofs/Lib.antt').read()
lib, n = re.subn(r'-- The goals of `main\.rt`\.\npub mod Main\n', '', lib)
inv = open(f'{out}/proofs/Invariants.antt').read()
inv, k = re.subn(r'abbrev pub items : .*?\n(?:\n|\Z)(?=--|abbrev|\Z)', '', inv, flags=re.S)
if (n, k) != (1, 1) or not mods: sys.exit('library.py: the command line is not where it was')
open(f'{out}/proofs/Lib.antt', 'w').write(lib); open(f'{out}/proofs/Invariants.antt', 'w').write(inv)
