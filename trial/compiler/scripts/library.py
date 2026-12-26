"""library.py RUNTIME OUT: the interpreter's crate as a library, for the compiler's decoder, without its command line."""
import os, re, shutil, sys
runtime, out = sys.argv[1:]; here = os.path.dirname(os.path.abspath(__file__))
shutil.copytree(runtime, out)
for f in ('src/main.rt', 'src/cli.rt', 'proofs/Cli.antt', 'proofs/Events.antt', 'proofs/Guarantee.antt'): os.remove(f'{out}/{f}')
shutil.copy(f'{here}/runtime.rt', f'{out}/src/lib.rt')
def change(path, *edits):
    t = open(path).read()
    for a, b in edits:
        t, n = re.subn(a, b, t, flags=re.S)
        if not n: sys.exit(f'{path}: no {a}')
    open(path, 'w').write(t)
change(f'{out}/proofs/Lib.antt', (r'mod Events\n', ''), (r'-- What the verdict claims\.\nmod Guarantee\n', ''),
  (r'-- The goals of `cli\.rt`\.\npub mod Cli\n', ''), (r'use Rattle\.wasm\.crate\.needs.*', ''))
change(f'{out}/proofs/Invariants.antt', (r'(?:--[^\n]*\n)*abbrev pub cli-\w+ :.*?\n\n(?=--|abbrev|pub|mod)', ''))
