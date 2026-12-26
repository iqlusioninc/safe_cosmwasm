#!/bin/sh
# Rebuilds the float library that the translator embeds. The result is part of consensus,
# so it is committed, and a change to it is a change to the spec version.
set -eu
cd "$(dirname "$0")/.."
RUSTFLAGS="-C target-cpu=mvp -C target-feature=+sign-ext,+mutable-globals -C link-arg=--strip-all -C link-arg=-zstack-size=0" \
  cargo build --release -p softfloat --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/softfloat.wasm crates/rir/src/softfloat.wasm
ls -l crates/rir/src/softfloat.wasm
