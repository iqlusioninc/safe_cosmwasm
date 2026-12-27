#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# library.sh, in the jail: proves the interpreter's crate as a library, which the host runs functions of.
set -euo pipefail
. "$(dirname "$0")/common.sh"
d=/w/wasm o=/w/lib; mkdir -p $o
mapfile -t logic < <(logic_args "$LOGIC/logic_roots.txt")
L=(--checked-logic "$LOGIC/checked-logic" --logic-hashes "$LOGIC/logic.hashes" "${logic[@]}" --threads "$THREADS")
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done
"$RATTLE" interface --crate-name wasm --output $o/wasm.rti --codegen-output $o/wasm.rtc "${i[@]}" $d/src/lib.rt
"$RATTLE" bodies --library-crates $LIBS --crate-name wasm --output $o/wasm.rtb --export-output $o/wasm.rtg "${i[@]}" $d/src/lib.rt
f=(); while read -r x; do f+=(--antt "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
"$RATTLE" contracts --library-crates $LIBS --crate-name wasm --output $o/wasm.contracts "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked $d/src/lib.rt
f=(); while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
"$RATTLE" theorem --crate-name wasm --output $o/wasm.untyped "${L[@]}" "${i[@]}" "${k[@]}" --contracts $o/wasm.contracts "${f[@]}" --untracked $d/src/lib.rt
echo "library done"
