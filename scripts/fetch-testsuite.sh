#!/bin/sh
# Fetches the official Wasm spec tests at a pinned commit.
set -eu
cd "$(dirname "$0")/.."
REV=8e2554a5363cfc97c12b99604cde12bd04c4e11c
[ -d target/testsuite/.git ] || git init -q target/testsuite
cd target/testsuite
git fetch -q --depth 1 https://github.com/WebAssembly/testsuite.git $REV
git checkout -q $REV
