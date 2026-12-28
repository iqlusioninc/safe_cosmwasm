#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# logic.sh, in the jail: checks ArmThread and what it stands on. ArmThread takes words and Linux's events from Rattle's model of
# x86-64, so that is below it.
set -euo pipefail
. /tc/scripts/common.sh
cd /w
if [ ! -e checked-x86/filed-modules ]; then
  rm -rf checked-x86; cp -R "$LOGIC/checked-linux" checked-x86; chmod -R u+w checked-x86
  mapfile -t l < <(logic_args "$LOGIC/x86_roots.txt")
  "$RATTLE" logic --crate-name logic --output checked-x86 --threads "$THREADS" --logic-hashes "$LOGIC/x86.hashes" "${l[@]}"
fi
rm -rf checked logic; cp -R checked-x86 checked; mkdir logic
{ cat "$LOGIC/x86.hashes"; mapfile -t f < <(cd ArmThread; find . -name '*.antt' -printf '%P\n' | sort)
  bash /tc/scripts/hash_library.sh ArmThread /w/ArmThread "${f[@]}"; } > logic/hashes
{ cat "$LOGIC/x86_roots.txt"; echo "ArmThread /w/ArmThread"; } > logic/roots
mapfile -t l < <(logic_args logic/roots)
"$RATTLE" logic --crate-name logic --output checked --threads "$THREADS" --logic-hashes logic/hashes "${l[@]}"
echo "logic done"
