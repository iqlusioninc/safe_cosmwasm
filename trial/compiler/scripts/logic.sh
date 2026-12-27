#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# logic.sh, in the jail: checks the model of x86-64, Rattle's crates for it, and WasmThread on top. Once, a minute or two.
set -euo pipefail
. /tc/scripts/common.sh
cd /w
if [ ! -e checked-x86/filed-modules ]; then
  rm -rf checked-x86; cp -R "$LOGIC/checked-linux" checked-x86; chmod -R u+w checked-x86
  mapfile -t l < <(logic_args "$LOGIC/x86_roots.txt")
  "$RATTLE" logic --crate-name logic --output checked-x86 --threads "$THREADS" --logic-hashes "$LOGIC/x86.hashes" "${l[@]}"
fi
rm -rf checked logic; cp -R checked-x86 checked; mkdir logic
{ cat "$LOGIC/x86.hashes"; mapfile -t f < <(cd WasmThread; find . -name '*.antt' -printf '%P\n' | sort)
  bash /tc/scripts/hash_library.sh WasmThread /w/WasmThread "${f[@]}"; } > logic/hashes
{ cat "$LOGIC/x86_roots.txt"; echo "WasmThread /w/WasmThread"; } > logic/roots
mapfile -t l < <(logic_args logic/roots)
"$RATTLE" logic --crate-name logic --output checked --threads "$THREADS" --logic-hashes logic/hashes "${l[@]}"
CHECKED=/w/checked-x86 bash /tc/scripts/crates.sh /w/clib std_lemmas goal_lemmas:std_lemmas machine:std_lemmas \
  x64:machine,goal_lemmas,std_lemmas x64_support:x64,machine,goal_lemmas parts:x64,machine,x64_support,goal_lemmas,std_lemmas \
  x64_encode:parts,x64,machine,x64_support,goal_lemmas,std_lemmas x64_theory:x64,machine \
  x64_performs:parts,x64,machine,x64_support,x64_theory
echo "logic done"
