#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# verdict.sh CRATE, in the jail: links the compiler's theorem with those below it, and writes the verified executable /w/out/wasmc
set -euo pipefail
. /tc/scripts/common.sh
d=/w/$1 o=/w/out
crates=(std_lemmas goal_lemmas machine x64 x64_support parts x64_encode x64_theory x64_performs sig wasm)
mapfile -t logic < <(logic_args /w/logic/roots)
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
for c in "${crates[@]}"; do i+=(--interface /w/clib/$c.rti --codegen-interface /w/clib/$c.rtc); done
"$RATTLE" bodies --crate-name wasmc --library-crates $LIBS --output $o/wasmc.rtb "${i[@]}" $d/src/main.rt
b=() u=(); for c in "${ORDER[@]}"; do b+=(--bodies "$RLIB/$c.rtb"); u+=("$RLIB/$c.untyped"); done
for c in "${crates[@]}"; do b+=(--bodies /w/clib/$c.rtb); u+=(/w/clib/$c.untyped); done
"$RATTLE" verdict --crate-name wasmc --output $o/wasmc --threads "$THREADS" --checked-logic /w/checked --logic-hashes /w/logic/hashes \
  "${logic[@]}" -O3 "${b[@]}" --bodies $o/wasmc.rtb "${u[@]}" $o/wasmc.theorem
echo "verified executable"
