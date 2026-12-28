#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# encoder.sh, in the jail: proves the encoder's crate, as a library.
set -euo pipefail
. /tc/scripts/common.sh
c=arm64 d=/w/encoder o=/w/clib; mkdir -p $o
mapfile -t logic < <(logic_args /w/logic/roots)
L=(--checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" --threads "$THREADS")
i=(); for x in core std; do i+=(--interface "$RLIB/$x.rti" --codegen-interface "$RLIB/$x.rtc"); done
k=(); for x in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$x.contracts"); done
"$RATTLE" interface --crate-name $c --output $o/$c.rti --codegen-output $o/$c.rtc "${i[@]}" $d/src/lib.rt
"$RATTLE" bodies --library-crates $LIBS --crate-name $c --output $o/$c.rtb --export-output $o/$c.rtg "${i[@]}" $d/src/lib.rt
f=(); while read -r x; do f+=(--antt "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
"$RATTLE" contracts --library-crates $LIBS --crate-name $c --output $o/$c.contracts "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked $d/src/lib.rt
f=(); while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
"$RATTLE" theorem --crate-name $c --output $o/$c.untyped "${L[@]}" "${i[@]}" "${k[@]}" --contracts $o/$c.contracts "${f[@]}" --untracked $d/src/lib.rt
echo "encoder proved"
