#!/bin/sh
# Runs the spec suite, the fuzzer and the contract tests. Extra arguments go to cargo test.
set -eu
cd "$(dirname "$0")/.."
scripts/fetch-testsuite.sh
scripts/fetch-contracts.sh
cargo test --release -p conformance -p rir-cosmwasm "$@" -- --nocapture
# The spec suite again, on the reference interpreter.
SPEC_REFERENCE=1 cargo test --release -p conformance --test spec -- --nocapture
