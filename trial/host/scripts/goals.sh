#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# goals.sh [ARG...], in the jail: proves the host, or shows what is left to prove. OUT and CRATE are for tools/host_bugs.py.
set -euo pipefail
. "$(dirname "$0")/common.sh"
# The library is proved again if the interpreter isn't the one that it was made from.
bash "$(dirname "$0")/library.sh" /w/lib sig=/w/sig wasm=/w/wasm
d=/w/${CRATE:-host} out=${OUT:-/w/out}; mkdir -p $out
mapfile -t logic < <(logic_args "$LOGIC/logic_roots.txt")
o=(); for c in core std; do o+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
for c in "${ORDER[@]}"; do o+=(--contracts "$RLIB/$c.contracts"); done
for c in sig wasm; do o+=(--interface /w/lib/$c.rti --codegen-interface /w/lib/$c.rtc --contracts /w/lib/$c.contracts); done
f=(); while read -r x; do f+=(--spec "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
s=$(date +%s)
"$RATTLE" theorem --crate-name host --output $out/host.theorem --threads "$THREADS" --checked-logic "$LOGIC/checked-logic" \
  --logic-hashes "$LOGIC/logic.hashes" "${logic[@]}" "${o[@]}" "${f[@]}" "$@" --untracked $d/src/main.rt
echo "done $(( $(date +%s) - s ))s"
