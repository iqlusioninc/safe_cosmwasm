#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# Copied to the toolchain by setup.sh.
# crates.sh OUT CRATE[:DEP,..]...: for each crate of $TOOLCHAIN/crates, in order: interface, bodies, contracts, theorem.
set -euo pipefail
. "$(dirname "$0")/common.sh"
out=$1; shift; mkdir -p "$out"
mapfile -t logic < <(logic_args "$LOGIC/x86_roots.txt")
L=(--checked-logic "$CHECKED" --logic-hashes "$LOGIC/x86.hashes" "${logic[@]}" --threads "$THREADS")
std=(); for c in core std; do std+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
con=(); for c in "${ORDER[@]}"; do con+=(--contracts "$RLIB/$c.contracts"); done
for it in "$@"; do
  c=${it%%:*}; deps=(); [ "$c" = "$it" ] || IFS=, read -ra deps <<< "${it#*:}"
  d=$TOOLCHAIN/crates/$c; i=("${std[@]}"); k=("${con[@]}")
  for x in "${deps[@]}"; do i+=(--interface "$out/$x.rti" --codegen-interface "$out/$x.rtc"); k+=(--contracts "$out/$x.contracts"); done
  echo "[$(date -u +%T)] $c"
  "$RATTLE" interface --crate-name $c --output "$out/$c.rti" --codegen-output "$out/$c.rtc" "${i[@]}" "$d/src/lib.rt"
  "$RATTLE" bodies --library-crates $LIBS --crate-name $c --output "$out/$c.rtb" --export-output "$out/$c.rtg" "${i[@]}" "$d/src/lib.rt"
  f=(); while read -r x; do case $x in specs/*) n=${x#specs/};; lemmas/*) n=Lemmas/${x#lemmas/};; *) n=../$x;; esac; f+=(--antt "$n=$d/$x"); done < <(cd $d; find specs lemmas -name '*.antt' 2>/dev/null; find proofs -path 'proofs/Impls*' -name '*.antt' 2>/dev/null)
  "$RATTLE" contracts --library-crates $LIBS --crate-name $c --output "$out/$c.contracts" "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked "$d/src/lib.rt"
  f=(); while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt')
  "$RATTLE" theorem --crate-name $c --output "$out/$c.untyped" "${L[@]}" "${i[@]}" "${k[@]}" --contracts "$out/$c.contracts" "${f[@]}" --untracked "$d/src/lib.rt"
done
echo "[$(date -u +%T)] crates done"
