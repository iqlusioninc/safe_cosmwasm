#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# goals.sh [ARG...], in the jail: proves the host, or shows what is left to prove. OUT and CRATE are for tools/host_bugs.py.
set -euo pipefail
. "$(dirname "$0")/common.sh"
# The library is proved again if the interpreter isn't the one that it was made from.
made=$(cd /w/wasm; find . -type f | sort | xargs sha256sum | sha256sum)
if [ "$(cat /w/lib/made 2>/dev/null)" != "$made" ]; then
    rm -f /w/lib/made; bash "$(dirname "$0")/library.sh"; echo "$made" > /w/lib/made
fi
d=/w/${CRATE:-host} out=${OUT:-/w/out}; mkdir -p $out
mapfile -t logic < <(logic_args "$LOGIC/logic_roots.txt")
o=(); for c in core std; do o+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
for c in "${ORDER[@]}"; do o+=(--contracts "$RLIB/$c.contracts"); done
o+=(--interface /w/lib/wasm.rti --codegen-interface /w/lib/wasm.rtc --contracts /w/lib/wasm.contracts)
f=(); while read -r x; do f+=(--spec "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
s=$(date +%s)
"$RATTLE" theorem --crate-name host --output $out/host.theorem --threads "$THREADS" --checked-logic "$LOGIC/checked-logic" \
  --logic-hashes "$LOGIC/logic.hashes" "${logic[@]}" "${o[@]}" "${f[@]}" "$@" --untracked $d/src/main.rt
echo "done $(( $(date +%s) - s ))s"
