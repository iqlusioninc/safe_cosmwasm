# safe_cosmwasm

Safe CosmWasm execution engine.

## RIR prototype

RIR is a small register-based instruction set for on-chain contracts. This prototype translates
existing CosmWasm bytecode to RIR and runs it in an interpreter. It is a research prototype: do not
use it on a chain.

| Crate | Contents |
| --- | --- |
| `crates/rir` | Instruction set, module format, validator, two interpreters, Wasm translator. No unsafe code. |
| `crates/softfloat` | Float library in integer arithmetic. Compiled to Wasm, then translated and linked on demand. |
| `crates/cosmwasm` | `env.*` host functions, on top of the `Backend` traits of `cosmwasm-vm`. |
| `crates/conformance` | Wasm spec suite and differential fuzzing against Wasmtime. |

### Two interpreters

- The reference interpreter (`crates/rir/src/interp.rs`) follows the specification one instruction at
  a time. It defines the correct behavior.
- The fast interpreter (`fast.rs`) is the default. It runs a lowered form of the code (`lower.rs`)
  that the validator makes: operands name frame cells directly, values that nothing reads are not
  stored, and common sequences are merged into one step.

Results, gas, traps, globals and memory must be identical. The tests compare both on random modules
and on real contracts. They also run the spec suite on each, and check both against Wasmtime.

Median time per call, on one cloud machine (5 runs):

| Call | First interpreter | Fast interpreter | wasmi | Singlepass |
| --- | --- | --- | --- | --- |
| cyberpunk `noop` | 70 µs | 36 µs | 31 µs | 11 µs |
| cw20 `transfer` | 167 µs | 92 µs | not measured | 29 µs |
| argon2, 256 KiB x 4 | 64 ms | 19.5 ms | 17.4 ms | 6.2 ms |

Times vary by 10 to 20% between runs. The wasmi harness has stub host functions.

### Run

```sh
cargo test --release         # core crates only, needs no downloads beyond crates.io
scripts/run-heavy.sh         # spec suite, fuzzer and contract tests; downloads test data
cargo run --release -p rir-cosmwasm --example bench
cargo run --release -p rir --example inspect -- file.wasm [function index]
```

`ENGINE_MODULES` sets how many random modules compare the two interpreters. `FUZZ_MODULES` and `FUZZ_SEED` control the fuzzer. Modules that fail are saved in `target/`.
After changing `crates/softfloat`, run `scripts/build-softfloat.sh`.

### Known gaps

- The fast interpreter is about 3 times slower than Singlepass, and still 10 to 20% slower than
  wasmi, which uses unsafe code. What remains is mostly mispredicted jumps between instructions.
- Safe Rust cannot guarantee tail calls yet. The fast interpreter bounds its chains of calls instead,
  so native stack use stays small even if the compiler does not turn them into jumps.
- Gas prices for instructions and host functions are placeholders.
- Running out of host memory aborts the process. The design requires a retry.
- The fuzzer leaves out modules that convert between f32 and f64, because Wasmtime canonicalizes
  NaNs there and `cosmwasm-vm` does not. The softfloat and contract tests cover those conversions.
- Start functions, bulk memory and reference-type instructions are rejected.
- No chain history has been replayed.
