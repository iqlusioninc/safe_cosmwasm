# safe_cosmwasm

Safe CosmWasm execution engine.

## RIR prototype

RIR is a small register-based instruction set for on-chain contracts. This prototype translates
existing CosmWasm bytecode to RIR and runs it in an interpreter or as native code. It is a research prototype: do not
use it on a chain.

| Crate | Contents |
| --- | --- |
| `crates/rir` | Instruction set, module format, validator, two interpreters, Wasm translator. No unsafe code. |
| `crates/softfloat` | Float library in integer arithmetic. Compiled to Wasm, then translated and linked on demand. |
| `crates/native` | Compiler from RIR to x86-64 machine code, and the runtime for it. All unsafe code of the engine is in `run.rs`. |
| `crates/check` | Checks machine code against its RIR program before it may run. No unsafe code, does not trust the compiler. |
| `crates/cosmwasm` | `env.*` host functions, on top of the `Backend` traits of `cosmwasm-vm`. |
| `crates/conformance` | Wasm spec suite and differential fuzzing against Wasmtime. |

### Engines

- The reference interpreter (`crates/rir/src/interp.rs`) follows the specification one instruction at
  a time. It defines the correct behavior.
- The fast interpreter (`fast.rs`) is the default. It runs a lowered form of the code (`lower.rs`)
  that the validator makes: operands name frame cells directly, values that nothing reads are not
  stored, and common sequences are merged into one step.

Results, gas, traps, globals and memory must be identical. The tests compare both on random modules
and on real contracts. They also run the spec suite on each, and check both against Wasmtime.

Median time per call, on one cloud machine (5 runs):

| Call | First interpreter | Fast interpreter | Native code | wasmi | Singlepass |
| --- | --- | --- | --- | --- | --- |
| cyberpunk `noop` | 70 µs | 38 µs | 3.0 µs | 28 µs | 11.4 µs |
| cw20 `transfer` | 167 µs | 92 µs | 8.5 µs | not measured | 28.8 µs |
| argon2, 256 KiB x 4 | 64 ms | 18.8 ms | 2.7 ms | 15.8 ms | 6.2 ms |

Times vary by 10 to 20% between runs. The first interpreter was measured earlier. The wasmi harness has
stub host functions. Calls reuse one instance.

### Native code

`rir-native` expands each RIR instruction to one fixed template. Nothing is optimized across
instructions, so compile time is linear and there is no register allocator to get wrong. The ten RIR
registers always live in the same ten machine registers.

`rir-check` then walks the program and the machine code together. It accepts only a small set of
instructions, and verifies for every RIR instruction that

- gas, stack and call depth checks are there, with the right amounts;
- branches, calls and returns go where the program says, on the condition it says;
- every access to memory, slots and globals is the one the program asks for, and stays in the sandbox.

Register arithmetic is not verified. A compiler bug there could give a wrong result, but no access
outside the sandbox. The tests compare every template with the reference interpreter for that.

Out-of-bounds memory accesses hit reserved address space, and a signal handler turns the fault into a
trap. A fault anywhere else ends the process as usual.

Storing cw20-base takes about 20 ms for translation and validation, 2 ms to compile and 6 ms to check.
Singlepass takes 36 ms. The machine code is about 3 times as large as the Wasm file.

### Run

```sh
cargo test --release         # core crates only, needs no downloads beyond crates.io
scripts/run-heavy.sh         # spec suite, fuzzer and contract tests; downloads test data
cargo run --release -p rir-cosmwasm --example bench
cargo run --release -p rir --example inspect -- file.wasm [function index]
```

`ENGINE_MODULES` sets how many random modules compare the engines. `FUZZ_MODULES` and `FUZZ_SEED` control the fuzzer. Modules that fail are saved in `target/`.
After changing `crates/softfloat`, run `scripts/build-softfloat.sh`.

### Known gaps

- Native code exists for x86-64 Linux only, and needs BMI1, BMI2, LZCNT and POPCNT. Elsewhere, use the
  interpreter.
- The checker is tested, not proven. Its rules have had no independent review.
- Native code runs in the process of the node, without a separate worker process and without
  mitigations for speculative execution attacks.
- Each native instance reserves 8 GiB of address space.
- The fast interpreter is about 3 times slower than Singlepass, and still 10 to 40% slower than
  wasmi, which uses unsafe code. What remains is mostly mispredicted jumps between instructions.
- Safe Rust cannot guarantee tail calls yet. The fast interpreter bounds its chains of calls instead,
  so native stack use stays small even if the compiler does not turn them into jumps.
- Gas prices for instructions and host functions are placeholders.
- Running out of host memory aborts the process. The design requires a retry.
- The fuzzer leaves out modules that convert between f32 and f64, because Wasmtime canonicalizes
  NaNs there and `cosmwasm-vm` does not. The softfloat and contract tests cover those conversions.
- Start functions, bulk memory and reference-type instructions are rejected.
- No chain history has been replayed.
