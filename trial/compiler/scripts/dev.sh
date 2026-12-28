#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# dev.sh CRATE, in the jail: the compiler without proofs, to try it out
set -euo pipefail
. /tc/scripts/common.sh
d=/w/$1; mkdir -p /w/out
deps=(); for c in core os access heap global alloc std; do deps+=("$c=$RLIB/$c.rti"); done
C=/tc/crates
"$RATTLE" build --unproved --crate-name wasmc --output /w/out/dev "${deps[@]}" \
  std_lemmas=$C/std_lemmas/src/lib.rt,core,std goal_lemmas=$C/goal_lemmas/src/lib.rt,core,std,std_lemmas \
  machine=$C/machine/src/lib.rt,core,std x64=$C/x64/src/lib.rt,core,std,machine \
  x64_support=$C/x64_support/src/lib.rt,core,std,machine,x64 parts=$C/parts/src/lib.rt,core,std,machine,x64,x64_support \
  x64_encode=$C/x64_encode/src/lib.rt,core,std,machine,x64,x64_support,parts \
  sig=/w/sig/src/lib.rt,core,std wasm=/w/runtime/src/lib.rt,core,std,sig wasmc=$d/src/main.rt,core,std,machine,x64,x64_encode,sig,wasm
