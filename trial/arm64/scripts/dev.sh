#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# dev.sh CRATE, in the jail: the ARM64 compiler without proofs, to try it out
set -euo pipefail
. /tc/scripts/common.sh
d=/w/$1; mkdir -p /w/out
deps=(); for c in core os access heap global alloc std; do deps+=("$c=$RLIB/$c.rti"); done
"$RATTLE" build --unproved --crate-name wasmc --output /w/out/dev "${deps[@]}" \
  arm64=/w/encoder/src/lib.rt,core,std \
  sig=/w/sig/src/lib.rt,core,std wasm=/w/runtime/src/lib.rt,core,std,sig \
  wasmc=$d/src/main.rt,core,std,arm64,sig,wasm
