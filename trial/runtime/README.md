# The runtime

`wasm/` starts as an exact copy of [VarunChopra261/rattle-wasm](https://github.com/VarunChopra261/rattle-wasm)
at 369181e (Apache-2.0, see `LICENSE` and `NOTICE`). The commit that added this file has it unchanged, so
`git log -p trial/runtime` shows everything that we changed.

`tools/jail TOOLCHAIN WORK bash scripts/prove-program.sh wasm wasm out` proves and builds it, without network.
From the unchanged copy, that gave the binary that upstream publishes, byte for byte.
