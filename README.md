# safe_cosmwasm

Safe CosmWasm execution engine.

## RIR prototype

RIR is a small register-based instruction set for on-chain contracts. This prototype translates
existing CosmWasm bytecode to RIR and runs it in an interpreter. It is a research prototype: do not
use it on a chain.

| Crate | Contents |
| --- | --- |
| `crates/rir` | Instruction set, module format, validator, interpreter, Wasm translator. No unsafe code. |
| `crates/softfloat` | Float library in integer arithmetic. Compiled to Wasm, then translated and linked on demand. |
| `crates/cosmwasm` | `env.*` host functions, on top of the `Backend` traits of `cosmwasm-vm`. |
| `crates/conformance` | Wasm spec suite and differential fuzzing against Wasmtime. |

### Run

```sh
cargo test --release         # core crates only, needs no downloads beyond crates.io
scripts/run-heavy.sh         # spec suite, fuzzer and contract tests; downloads test data
cargo run --release -p rir-cosmwasm --example bench
cargo run --release -p rir --example inspect -- file.wasm [function index]
```

`FUZZ_MODULES` and `FUZZ_SEED` control the fuzzer. Modules that fail are saved in `target/`.
After changing `crates/softfloat`, run `scripts/build-softfloat.sh`.

### Known gaps

- The interpreter is slow: about 6 to 8 times slower than Singlepass on ordinary contract calls, and
  about 4 times slower than wasmi on argon2.
- Gas prices for instructions and host functions are placeholders.
- Running out of host memory aborts the process. The design requires a retry.
- The fuzzer leaves out modules that convert between f32 and f64, because Wasmtime canonicalizes
  NaNs there and `cosmwasm-vm` does not. The softfloat and contract tests cover those conversions.
- Start functions, bulk memory and reference-type instructions are rejected.
- No chain history has been replayed.
