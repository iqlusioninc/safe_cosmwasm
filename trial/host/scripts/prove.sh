#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# prove.sh, in the jail: proves the host, and links its theorem with those below it to the verified executable /w/out/host.
set -euo pipefail
. "$(dirname "$0")/common.sh"
bash "$(dirname "$0")/goals.sh"
d=/w/host o=/w/out
mapfile -t linux < <(logic_args "$LOGIC/linux_roots.txt")
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
i+=(--interface /w/lib/wasm.rti --codegen-interface /w/lib/wasm.rtc)
"$RATTLE" bodies --crate-name host --library-crates "$LIBS" --output $o/host.rtb "${i[@]}" $d/src/main.rt
b=() u=(); for c in "${ORDER[@]}"; do b+=(--bodies "$RLIB/$c.rtb"); u+=("$RLIB/$c.untyped"); done
"$RATTLE" verdict --crate-name host --output $o/host --threads "$THREADS" --checked-logic "$LOGIC/checked-linux" \
  --logic-hashes "$LOGIC/linux.hashes" "${linux[@]}" -O3 "${b[@]}" --bodies /w/lib/wasm.rtb --bodies $o/host.rtb "${u[@]}" /w/lib/wasm.untyped $o/host.theorem
echo "verified executable"
