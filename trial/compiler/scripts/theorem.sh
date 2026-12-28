#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# theorem.sh CRATE [ARG...], in the jail: proves the compiler, or shows what is left to prove.
set -euo pipefail
. /tc/scripts/common.sh
dir=/w/$1 name=${NAME:-wasmc}; shift; out=${OUT:-/w/out}; mkdir -p $out
mapfile -t logic < <(logic_args /w/logic/roots)
o=(); for c in core std; do o+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
for c in "${ORDER[@]}"; do o+=(--contracts "$RLIB/$c.contracts"); done
for c in std_lemmas goal_lemmas machine x64 x64_support parts x64_encode x64_theory x64_performs sig wasm; do o+=(--interface "/w/clib/$c.rti" --codegen-interface "/w/clib/$c.rtc" --contracts "/w/clib/$c.contracts"); done
f=(); while read -r x; do f+=(--spec "${x#specs/}=$dir/$x"); done < <(cd $dir; find specs -name '*.antt' | sort)
while read -r x; do f+=(--antt "${x#proofs/}=$dir/$x"); done < <(cd $dir; find proofs -name '*.antt' | sort)
s=$(date +%s)
"$RATTLE" theorem --crate-name $name --output $out/$name.theorem --threads "$THREADS" --checked-logic /w/checked --logic-hashes /w/logic/hashes "${logic[@]}" "${o[@]}" "${f[@]}" "$@" --untracked $dir/src/main.rt
echo "done $(( $(date +%s) - s ))s"
