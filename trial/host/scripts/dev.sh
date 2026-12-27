#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# dev.sh, in the jail: the host without proofs, to try it out
set -euo pipefail
. "$(dirname "$0")/common.sh"
mkdir -p /w/out; deps=(); for c in core os access heap global alloc std; do deps+=("$c=$RLIB/$c.rti"); done
"$RATTLE" build --unproved --crate-name host --output /w/out/dev "${deps[@]}" \
  wasm=/w/wasm/src/lib.rt,core,std host=/w/host/src/main.rt,core,std,wasm
