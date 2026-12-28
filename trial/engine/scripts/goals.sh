#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# goals.sh, in the jail: proves the engine from the two libraries' contracts, or shows what is left to prove. ENGINE and OUT are folders under /w, for tools/engine_bugs.py.
set -euo pipefail
. "$(dirname "$0")/crates.sh"; mapfile -t logic < <(logic_args /w/logic/roots); o=/w/${OUT:-out}; mkdir -p "$o"
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done; for c in "${CRATES[@]}"; do k+=(--contracts /w/clib/$c.contracts); done
for c in host wasmc; do k+=(--contracts /w/elib/$c.contracts); done
cd /w/${ENGINE:-engine}; f=(); while read -r x; do f+=(--spec "${x#specs/}=$x"); done < <(find specs -name '*.antt' | sort)
while read -r x; do f+=(--antt "${x#proofs/}=$x"); done < <(find proofs -name '*.antt' | sort)
"$RATTLE" theorem --crate-name engine --output "$o/engine.theorem" --checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" --threads "$THREADS" "${j[@]}" "${k[@]}" "${f[@]}" --untracked src/main.rt
echo "engine: proved"
