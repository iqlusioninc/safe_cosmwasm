#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# contracts.sh, in the jail: what the two libraries say of themselves. libraries.sh proves it.
set -euo pipefail
. "$(dirname "$0")/crates.sh"; mapfile -t logic < <(logic_args /w/logic/roots); mkdir -p /w/elib
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done; for c in "${CRATES[@]}"; do k+=(--contracts /w/clib/$c.contracts); done
for c in host wasmc; do (
  "$RATTLE" interface --crate-name $c --output /w/elib/$c.rti --codegen-output /w/elib/$c.rtc "${i[@]}" /w/$c/src/lib.rt
  cd /w/$c; f=(); while read -r x; do f+=(--antt "${x#specs/}=$x"); done < <(find specs -name '*.antt' | sort)
  "$RATTLE" contracts --library-crates $LIBS --crate-name $c --output /w/elib/$c.contracts --checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" \
    --threads "$THREADS" "${i[@]}" "${k[@]}" "${f[@]}" --untracked src/lib.rt ) & done
for p in $(jobs -p); do wait $p; done
