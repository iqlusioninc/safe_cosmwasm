#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# library.sh, in the jail: proves sig and the interpreter's crate as libraries, which the compiler decodes modules with.
set -euo pipefail
. /tc/scripts/common.sh
o=/w/clib; mkdir -p "$o"
mapfile -t logic < <(logic_args /w/logic/roots)
L=(--checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" --threads "$THREADS")
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done
for c in sig wasm; do
  [ $c = sig ] && d=/w/sig || d=/w/runtime
  "$RATTLE" interface --crate-name $c --output $o/$c.rti --codegen-output $o/$c.rtc "${i[@]}" $d/src/lib.rt
  "$RATTLE" bodies --library-crates $LIBS --crate-name $c --output $o/$c.rtb --export-output $o/$c.rtg "${i[@]}" $d/src/lib.rt
  f=(); while read -r x; do f+=(--antt "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
  "$RATTLE" contracts --library-crates $LIBS --crate-name $c --output $o/$c.contracts "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked $d/src/lib.rt
  f=(); while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
  "$RATTLE" theorem --crate-name $c --output $o/$c.untyped "${L[@]}" "${i[@]}" "${k[@]}" --contracts $o/$c.contracts "${f[@]}" --untracked $d/src/lib.rt &
  i+=(--interface $o/$c.rti --codegen-interface $o/$c.rtc); k+=(--contracts $o/$c.contracts)
done
for p in $(jobs -p); do wait $p; done
echo "library done"
