#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# verdict.sh, in the jail: checks all theorems together, and writes the engine. The foreign functions' contracts are its axioms.
set -euo pipefail
. "$(dirname "$0")/crates.sh"; mapfile -t logic < <(logic_args /w/logic/roots); o=/w/out
b=() u=(); for c in "${ORDER[@]}"; do b+=(--bodies "$RLIB/$c.rtb"); u+=("$RLIB/$c.untyped"); done
for c in "${CRATES[@]}"; do b+=(--bodies /w/clib/$c.rtb); u+=(/w/clib/$c.untyped); done; for c in host wasmc; do b+=(--bodies /w/elib/$c.rtb); u+=(/w/elib/$c.untyped); done
"$RATTLE" verdict --crate-name engine --output $o/engine --threads "$THREADS" --checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" -O3 --image $o/image \
  --axiom engine::machine::mprotect --axiom engine::machine::guest_begin --axiom engine::machine::guest_resume "${b[@]}" --bodies $o/engine.rtb "${u[@]}" $o/engine.theorem
