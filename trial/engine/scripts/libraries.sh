#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# libraries.sh, in the jail: proves what contracts.sh takes from the two libraries.
set -euo pipefail
. "$(dirname "$0")/crates.sh"; mapfile -t logic < <(logic_args /w/logic/roots)
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done; for c in "${CRATES[@]}"; do k+=(--contracts /w/clib/$c.contracts); done
for c in host wasmc; do (
  cd /w/$c; f=(); while read -r x; do f+=(--antt "${x#proofs/}=$x"); done < <(find proofs -name '*.antt' | sort)
  "$RATTLE" theorem --crate-name $c --output /w/elib/$c.untyped --checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" --threads "$THREADS" \
    "${i[@]}" "${k[@]}" --contracts /w/elib/$c.contracts "${f[@]}" --untracked src/lib.rt && echo "$c: proved" ) & done
for p in $(jobs -p); do wait $p; done
