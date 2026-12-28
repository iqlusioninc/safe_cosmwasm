#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# objects.sh, in the jail: the two libraries' code, and an object that names the foreign functions that the engine calls.
set -euo pipefail
. "$(dirname "$0")/crates.sh"
mkdir -p /w/elib /w/out
for c in host wasmc; do
  "$RATTLE" interface --crate-name $c --output /w/elib/$c.rti --codegen-output /w/elib/$c.rtc "${i[@]}" /w/$c/src/lib.rt &
done; wait
for c in host wasmc; do
  "$RATTLE" bodies --library-crates $LIBS --crate-name $c --output /w/elib/$c.rtb --export-output /w/elib/$c.rtg "${i[@]}" /w/$c/src/lib.rt &
done; wait
"$RATTLE" bodies --library-crates $LIBS --crate-name engine --output /w/out/engine.rtb "${j[@]}" /w/engine/src/main.rt
# Each crate's code, with copies of what it uses of the generic and inline functions below it.
below=() o=()
for c in "${ORDER[@]}"; do below+=("$RLIB/$c.rtg"); o+=("$RLIB/$c.rto"); done
object() { "$RATTLE" object --library-crates $LIBS --crate-name $1 --output /w/out/$1.o $2 "${below[@]}"; o+=(/w/out/$1.o); }
for c in "${CRATES[@]}"; do object $c /w/clib/$c.rtb; below+=(/w/clib/$c.rtg); done
for c in host wasmc; do object $c /w/elib/$c.rtb; below+=(/w/elib/$c.rtg); done
object engine /w/out/engine.rtb
printf '%s\n' "${o[@]}" > /w/out/objects
"$RATTLE" imports --crate-name engine --output /w/out/imports.o "${o[@]}"
