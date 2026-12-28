#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# library.sh OUT CRATE=DIR...: proves crates with a src/lib.rt as libraries, each on those before it, and writes OUT/CRATE.*. A crate that hasn't
# changed since, on libraries that haven't, isn't proved again.
set -euo pipefail
. "$(dirname "${BASH_SOURCE[0]}")/common.sh"
o=$1; shift; mkdir -p "$o"
mapfile -t logic < <(logic_args "$LOGIC/logic_roots.txt")
L=(--checked-logic "$LOGIC/checked-logic" --logic-hashes "$LOGIC/logic.hashes" "${logic[@]}" --threads "$THREADS")
i=(); for c in core std; do i+=(--interface "$RLIB/$c.rti" --codegen-interface "$RLIB/$c.rtc"); done
k=(); for c in "${ORDER[@]}"; do k+=(--contracts "$RLIB/$c.contracts"); done
below=
for it in "$@"; do
  c=${it%%=*} d=${it#*=}
  made=$(cd "$d"; { echo "$below"; find . -type f | sort | xargs sha256sum; } | sha256sum)
  if [ "$(cat "$o/$c.made" 2>/dev/null)" != "$made" ]; then
    rm -f "$o/$c.made"
    "$RATTLE" interface --crate-name $c --output $o/$c.rti --codegen-output $o/$c.rtc "${i[@]}" $d/src/lib.rt
    "$RATTLE" bodies --library-crates $LIBS --crate-name $c --output $o/$c.rtb --export-output $o/$c.rtg "${i[@]}" $d/src/lib.rt
    f=(); while read -r x; do f+=(--antt "${x#specs/}=$d/$x"); done < <(cd $d; find specs -name '*.antt' | sort)
    "$RATTLE" contracts --library-crates $LIBS --crate-name $c --output $o/$c.contracts "${L[@]}" "${i[@]}" "${k[@]}" "${f[@]}" --untracked $d/src/lib.rt
    f=(); while read -r x; do f+=(--antt "${x#proofs/}=$d/$x"); done < <(cd $d; find proofs -name '*.antt' | sort)
    "$RATTLE" theorem --crate-name $c --output $o/$c.untyped "${L[@]}" "${i[@]}" "${k[@]}" --contracts $o/$c.contracts "${f[@]}" --untracked $d/src/lib.rt
    echo "$made" > "$o/$c.made"; echo "library $c: proved"
  fi
  below=$made; i+=(--interface $o/$c.rti --codegen-interface $o/$c.rtc); k+=(--contracts $o/$c.contracts)
done
