#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# rules.sh, in the jail: checks WasmThread alone, on the model that logic.sh has checked. A few seconds.
set -euo pipefail
. /tc/scripts/common.sh
cd /w; rm -rf checked logic; cp -R checked-x86 checked; mkdir logic
{ cat "$LOGIC/x86.hashes"; mapfile -t f < <(cd WasmThread; find . -name '*.antt' -printf '%P\n' | sort)
  bash /tc/scripts/hash_library.sh WasmThread /w/WasmThread "${f[@]}"; } > logic/hashes
{ cat "$LOGIC/x86_roots.txt"; echo "WasmThread /w/WasmThread"; } > logic/roots
mapfile -t l < <(logic_args logic/roots)
"$RATTLE" logic --crate-name logic --output checked --threads "$THREADS" --logic-hashes logic/hashes "${l[@]}"
