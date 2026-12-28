#!/bin/bash
# Copyright 2026 iqlusion
# SPDX-License-Identifier: Apache-2.0
# dev.sh, in the jail: the host without proofs, to try it out
set -euo pipefail
. "$(dirname "$0")/common.sh"
mkdir -p /w/out; deps=(); for c in core os access heap global alloc std; do deps+=("$c=$RLIB/$c.rti"); done
"$RATTLE" build --unproved --crate-name host --output /w/out/dev "${deps[@]}" \
  sig=/w/sig/src/lib.rt,core,std wasm=/w/wasm/src/lib.rt,core,std,sig host=/w/host/src/main.rt,core,std,sig,wasm
