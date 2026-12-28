#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# joined.sh, in the jail: proves the theorem on the program and its host together, from the contracts of the two. CRATE, HOST, WASMC, LIB and OUT are
# folders under /w, for tools/joined_bugs.py.
set -euo pipefail
. /tc/scripts/common.sh
o=/w/${LIB:-jlib} out=/w/${OUT:-out}; mkdir -p "$o" "$out"
mapfile -t logic < <(logic_args /w/logic/roots)
L=(--checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" --threads "$THREADS")
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done
for c in std_lemmas goal_lemmas machine x64 x64_support parts x64_encode x64_theory x64_performs sig wasm; do i+=(--interface /w/clib/$c.rti --codegen-interface /w/clib/$c.rtc); k+=(--contracts /w/clib/$c.contracts); done
# What the two crates say of themselves. That it holds is for host/try and compiler/try to prove.
for c in host wasmc; do
  [ $c = host ] && d=/w/${HOST:-host} || d=/w/${WASMC:-wasmc}
  made=$(cd $d; find specs src -type f | sort | xargs sha256sum | sha256sum)
  if [ "$(cat $o/$c.made 2>/dev/null)" != "$made" ]; then
    echo unfinished > $o/$c.made
    "$RATTLE" interface --crate-name $c --output $o/$c.rti --codegen-output $o/$c.rtc "${i[@]}" $d/src/main.rt
    f=(); while read -r x; do f+=(--antt "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
    "$RATTLE" contracts --library-crates $LIBS --crate-name $c --output $o/$c.contracts "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked $d/src/main.rt
    echo "$made" > $o/$c.made
  fi
done
for c in host wasmc; do i+=(--interface $o/$c.rti --codegen-interface $o/$c.rtc); k+=(--contracts $o/$c.contracts); done
d=/w/${CRATE:-joined}; f=(); while read -r x; do f+=(--spec "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
"$RATTLE" theorem --crate-name joined --output "$out/joined.theorem" "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked $d/src/lib.rt
echo "joined: proved"
