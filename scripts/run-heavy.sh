#!/bin/sh
# Runs the spec suite, the fuzzer and the contract tests. Extra arguments go to cargo test.
set -eu
cd "$(dirname "$0")/.."
scripts/fetch-testsuite.sh
scripts/fetch-contracts.sh
cargo test --release -p conformance -p rir-cosmwasm "$@" -- --nocapture
# The spec suite again, on the other engines.
SPEC_ENGINE=reference cargo test --release -p conformance --test spec -- --nocapture
SPEC_ENGINE=native cargo test --release -p conformance --test spec -- --nocapture
