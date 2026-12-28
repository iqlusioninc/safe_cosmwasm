"""libraries.py HOST WASMC OUT: the crates of the host and of the compiler as libraries, without their command lines."""
import os, re, shutil, sys
host, wasmc, out = sys.argv[1:]
def library(source, name, without, keep):
    d = f'{out}/{name}'; shutil.rmtree(d, ignore_errors=True); shutil.copytree(source, d)
    text = open(f'{d}/src/main.rt').read(); mods = [m for m in re.findall(r'^mod (\w+);', text, re.M) if m not in without]
    os.remove(f'{d}/src/main.rt')
    for m in without: os.remove(f'{d}/src/{m}.rt')
    open(f'{d}/src/lib.rt', 'w').write('// Copyright 2026 iqlusion\n// SPDX-License-Identifier: Apache-2.0\n\n//! The crate without its command line.\n\n' + keep + '\n' + ''.join(f'pub mod {m};\n' for m in mods))
library(host, 'host', ['io'], '#![targets("x86_64-linux")]\n#![never_panics]\n')
library(wasmc, 'wasmc', [], '#![targets("x86_64-linux")]\n#![total]\n')
# The host's proofs of its command line
def edit(path, *cuts):
    text = open(path).read()
    for cut in cuts:
        text, n = re.subn(cut, '', text, flags=re.S)
        if not n: sys.exit(f'{path}: no {cut}')
    open(path, 'w').write(text)
for f in ('Guarantee', 'Events', 'Io', 'Converse'): os.remove(f'{out}/host/proofs/{f}.antt')
edit(f'{out}/host/proofs/Lib.antt', *(rf'(?:--[^\n]*\n)*(?:pub )?mod {f}\n' for f in ('Guarantee', 'Events', 'Io', 'Converse')), r'use Rattle\.host\.crate\.needs.*')
edit(f'{out}/host/proofs/Invariants.antt', r'(?:--[^\n]*\n)*abbrev pub io-read_input.*?(?=-- What was put so far)')
