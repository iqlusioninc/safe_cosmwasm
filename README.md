# safe_cosmwasm

An experiment in running [CosmWasm](https://github.com/CosmWasm/cosmwasm) contracts on an engine whose safety and correctness are proved by machine, as far as we can take that.

> **Not for production.** This is research, and nobody has audited it. Only a short sequence of Osmosis mainnet blocks has been replayed so far (no live P2P soak test yet). [Rattle](https://github.com/anthropics/rattle), the language the proved core is written in, is itself a research preview whose authors advise against using it in production or on untrusted code.

## Current status

`safe_cosmwasm` can compile all **1,760** Osmosis v33 mainnet contracts stored at height `79,255,001` (with zero dropped functions), execute them with zero `wasmer` / `cosmwasm-vm` dependencies inside a `seccomp-bpf` + empty-`chroot` sandbox, and reproduce exact mainnet-signed 39-store IAVL app hashes on blocks `79,255,002` and `79,255,003` (including a real 3-contract Skip router swap). It also proves explicit zero-new-axiom corollaries ruling out the classes of memory-safety vulnerabilities seen in Wasmer (`CWA-2026-006`, `GHSA-xv44-vp5v-pq59`, `u32` wraparound, `wasmvm #744`, `GHSA-w8cf-q8hp-4933`, `call_indirect` type confusion, and `Region` pointer overflow).

Companion integration branches:
- **Go `osmosisd` v33:** [`iqlusioninc/osmosis@feat/safe-cosmwasm`](https://github.com/iqlusioninc/osmosis/tree/feat/safe-cosmwasm) (commit `06c41df`) — adds `--safe-cosmwasm-socket` (`SAFE_COSMWASM_SOCKET`), `--safe-cosmwasm-code-dir`, and `--safe-cosmwasm-engine-hash` using `github.com/iqlusioninc/safe_cosmwasm/go/engine`.
- **Rust `osmosis-rs`:** [`iqlusioninc/osmosis-rs@feat/safe-cosmwasm`](https://github.com/iqlusioninc/osmosis-rs/tree/feat/safe-cosmwasm) (commit `49a329bc`) — adds `--features safe-wasm` using `safe-cosmwasm` with zero `wasmer` / `cosmwasm-vm` dependencies (preserving `--features wasm` for side-by-side comparison).

## Where the code is

The proved core lives in [`trial/`](trial) (written in Rattle, checked by AnTT with zero `postulate`/`admit`/`sorry`). The Rust workspace crates in [`crates/`](crates) and the Go adapter in [`go/engine/`](go/engine) are **not proved**.

### Proved Rattle / AnTT core (`trial/`)

| Part | What it does |
|---|---|
| [`trial/runtime`](trial/runtime) | Interpreter and shared module decoder, with storage, iterators (`ITERATOR_ROOM = 256 MiB`), chain queries, addresses, gas, proved `env.abort` (`ABORT = 30`), and `LEGACY_ED25519_BATCH = 128` |
| [`trial/compiler`](trial/compiler) | `wasmc`, which compiles a contract to a standalone x86-64 Linux ELF |
| [`trial/inside`](trial/inside) | A copy of `wasmc` emitting position-independent machine code to run in its host's process, with a proved **131-byte** `SWITCH` that saves remaining gas (`GAS_AT`) on every exit |
| [`trial/host`](trial/host) | Process holding storage, iterators, gas, and host functions (including proved `env.abort` and legacy `ed25519_batch_verify`), talking over a socket or `turn` |
| [`trial/joined`](trial/joined) | Zero-FFI theorem composing `trial/compiler` and `trial/host` over a Linux socket pair |
| [`trial/engine`](trial/engine) | In-process runner combining `trial/inside`, `trial/host`, and the decoder with bounded FIFO cache (`MAX_CONTRACTS = 128`) and trap-gas reporting |
| [`trial/arm64`](trial/arm64) | `wasmc` for ARM64 Linux: processor/Linux model (`ArmThread`), proved encoder, and proved ARM64 compiler producing a verified executable |
| [`trial/signatures`](trial/signatures) | `secp256k1`, `secp256r1`, `Ed25519` verify/recover and `BLS12-381` G1/G2 aggregation, proved down to the curve groups |
| [`trial/tools`](trial/tools), [`trial/harness`](trial/harness) | Comparisons with `cosmwasm-vm`, deliberate-bug mutation suites, and [`wasmer_safety_tests.py`](trial/tools/wasmer_safety_tests.py) |

### Unproved integration layer (`crates/` and `go/engine/`)

| Part | What it does |
|---|---|
| [`crates/safe-cosmwasm`](crates/safe-cosmwasm) | Public Rust facade (`#![forbid(unsafe_code)]`, zero `wasmer`) re-exporting `cw-admission` and `cw-launcher` |
| [`crates/admission`](crates/admission) | Static Wasm validator (`Limits::osmosis_v33()`: 3 MiB max Wasm, unlimited locals, `"osmosis"` capability; bulk memory/table ops rejected; tightened compile-bomb limits) |
| [`crates/jail`](crates/jail) | Linux sandbox runner (`unshare`, empty `chroot`, `no_new_privs`, rlimits, minimal per-role `seccomp-bpf` allowlists with W^X-only `mprotect` and no `PROT_EXEC` `mmap`) |
| [`crates/launcher`](crates/launcher) | Dual-mode daemon/engine (`#![forbid(unsafe_code)]`): `Inside` (default) and `--two-process` (lazy per-entry compile), complete `EngineHash`, O(1) `query_chain` change-digest, isolated consensus/query pools, Wire Protocol v2 (`lane` byte), native `ABORT = 30`, direct trap gas |
| [`go/engine`](go/engine) | `CGO_ENABLED=0` `wasmd v0.54.12` / `wasmvm/v2 v2.2.11` `WasmEngine` implementing Wire Protocol v2 with consensus/query lane routing and stricter `committing(ctx)` |

## Execution modes and trust boundaries

`cw-launcher` supports two proved backends behind the same interface:

- **`--two-process` (`BackendMode::TwoProcess`):** Runs the proved `trial/compiler/wasmc` and `trial/host` ELFs in separate `cw-jail` processes (`seccomp-bpf` ON, empty `chroot`, user namespace) with lazy per-entry compilation. **Zero C/FFI axioms** — Rattle's verdict covers the final linked executables, composed by `trial/joined`. This mode runs fully statically inside `cw-jail` today and is what passed the live Osmosis mainnet replay.
- **Default (`BackendMode::Inside`):** Runs the proved `trial/inside` machine code in-process inside `trial/engine` with a 131-byte proved `SWITCH` and bounded cache (`MAX_CONTRACTS = 128`). Much faster per call (~0.3 ms vs ~2–5 ms), **but** rests on 3 unproved C/FFI assumptions in `trial/engine/src/guest.c` (`mprotect`, `guest_begin`, `guest_resume`), and Rattle's verdict covers MIR rather than the final linked C/libc binary. Currently `trial/engine/out/engine` dynamically links `libc.so.6`, so running `Inside` mode inside `cw-jail`'s empty `chroot` still requires static libc / `musl`.

## What we know about Osmosis mainnet

All **1,760** `.wasm` contracts from the Osmosis mainnet snapshot at height `79,255,001` (`896.4 MB` total) were scanned and compiled:

- **100% compatibility with `safe_cosmwasm`:** `1,760 / 1,760` are `interface_version_8`, `0` start functions, `0` multi-value blocks/functions, `0` bulk-memory / SIMD / ref-types / saturating-trunc opcodes, `0` `bls12_381_*` or `secp256r1_*` imports, max `3` globals, max `857` table entries, max `20` initial memory pages (all without declared max), max `3` entry-point args, max `47` internal params.
- **All 17 imported `env.*` functions are proved:** `abort` (1,738 contracts), `db_read`/`db_write`/`db_remove`/`addr_*`/`debug`/`query_chain` (1,759), `db_next` (1,756), `db_scan`/`secp256k1_verify`/`ed25519_*` (1,749), `secp256k1_recover_pubkey` (1,752), `db_next_key`/`db_next_value` (22).
- **Osmosis-specific limits required (now in `Limits::osmosis_v33()`):**
  - Module size up to `1,552,529` bytes (`172` contracts > 800 KiB; `osmosis` allows 3 MiB).
  - Unlimited locals (`308` contracts > 100 locals/fn, max `283`; max `15,422` params+locals; `osmosis/app/keepers/keepers.go` disables `MaxFunctionLocals` / `MaxTotalFunctionLocals`).
  - `"osmosis"` capability (`4` contracts).
  - Floats (`178` contracts, `43` with `f64` in function signatures) and sign extension (`163` contracts, without relying on `target_features`).
  - `28` contracts export `commit_hash (1)->(0)`; `1` minimal 207-byte contract has `0` imports/tables/globals.
- **Zero silent-drop triggers:** `cw-admission` confirmed `has_start=0`, `mv_loop_branch=0`, `import_gt_4_params=0`, `entry_gt_3_params=0`, `entry_is_import=0`, `multi_result_fn=0`, `missing_alloc=0`, `exports_gt_1000=0`, `fn_words>65556=0`, `frame_words>65556=0`, `block_depth>1000=0`, `memarg_offset>=0x7fffffc0=0`.
- **Compile performance (`trial/inside/out/dev`):** `1,760 / 1,760` compiled cleanly; median `225.6 ms`, p95 `497.3 ms`, max `960.4 ms`; median output `4.5 MB`, max `15.5 MB` (`8.76 GB` total).
- **`08-wasm` light-client store:** Empty at height `79,255,001`.

### Live mainnet replay results (`https://rpc.osmosis.zone`)

Using `osmosis-rs --no-default-features --features rocksdb,safe-wasm` against a hardlinked copy of the height-`79,255,001` state, with the repo's `cw-jail` (`seccomp-bpf` ON, empty `chroot`, user namespace, zero `wasmer`/`cosmwasm-vm`):

| Check | Result |
|---|---|
| Pool 3497 `smart` query (`osmo147h5x9pcj7lm0cttlaefx6sqq5vdfnmwfcqxkmjd7exqm9gc7grqhr75m0`) | Byte-for-byte identical JSON to Wasmer (`app_hash=5B036FBB95E088E12D9434D6236845B77771A894BA476B40CA4E4CAA2F7523BA`) |
| Block `79,255,002` | `app_hash=177426EEBC8D35BE4256F13EA31BA4EE528B6FCA9181E5111CE40DC3D6901200` (`writes=31`, verified by `79,255,003`) |
| Block `79,255,003` (real `code=0`, 413,961-gas, 3-contract Skip router swap) | `app_hash=3DBA1C6F485AD59128203AA437688B011922D01EAED9AC1517860E382F8D6B1B` (`writes=39`, verified by `79,255,004`) |

`Inside` (`wasm-engine`) produced the exact same `smart` query JSON and app hashes (run via a diagnostic no-chroot shim due to dynamic `libc.so.6`).

## What is proved

Every proof in `trial/` passes AnTT with zero `postulate`, `admit`, or `sorry`:

- **Interpreter (`trial/runtime`):** No UB, no panic, every call ends, only stdin/stdout syscalls; numeric, memory, control, and import rules match our formal WebAssembly/CosmWasm specs. Includes proved `env.abort` (`ABORT = 30`, `ABORTED = 19`, `MAX_ABORT = 2 MiB`, unconditional `text_price`, unchanged `store`), `LEGACY_ED25519_BATCH = 128` (matching `wasmvm v2.2.11` gas), and `ITERATOR_ROOM = 256 MiB`.
- **x86-64 compiler (`trial/compiler`), host (`trial/host`), and `trial/joined`:** End-to-end machine-code theorem against Rattle's x86-64 Linux model for any message, storage, and gas, composed over a socket pair into a message-free `Contract_run` theorem (`together`). Final ELF executables verified by `rattle verdict`.
- **In-process compiler (`trial/inside`) and engine (`trial/engine`):** Guest code touches nothing outside its place, executes zero syscalls (`no_calls`), and returns only through the proved **131-byte** `SWITCH`, which restores host `rsp`/`rbx`/`rbp`/`r12`–`r15` and saves remaining gas (`GAS_AT`) on every exit.
- **Signatures & BLS12-381 (`trial/signatures`):** `secp256k1`, `secp256r1`, `Ed25519` verify/recover and `bls12_381_aggregate_g1` proved down to the curve groups in Mathlib (using excluded middle and choice in the second proof). `bls12_381_hash_to_g1`, `hash_to_g2`, and `pairing_equality` prove gas/checks/order around external `cosmwasm-crypto` answers.
- **ARM64 compiler (`trial/arm64`):** End-to-end theorem against `ArmThread` (standalone `compile` and hosted `hosted`), linked by `rattle verdict` into a verified executable.

### Wasmer-class memory-safety corollaries (33 zero-new-axiom theorems)

Exported in [`trial/inside/wasmc/proofs/WasmerSafety.antt`](trial/inside/wasmc/proofs/WasmerSafety.antt), [`trial/engine/proofs/WasmerSafety.antt`](trial/engine/proofs/WasmerSafety.antt), and [`trial/joined/proofs/WasmerSafety.antt`](trial/joined/proofs/WasmerSafety.antt):

| Vulnerability class | Theorem(s) | What is guaranteed |
|---|---|---|
| Codegen sandbox escape / arbitrary native exec (`CWA-2026-006`) | `no_sandbox_escape_or_wx_violation`, `code_region_not_writable`, `table_region_not_writable`, `no_syscalls_will_reply`, `no_syscalls_will_move` | Code and jump table are non-writable; zero syscalls in-process; returns only via `hears`/`leaves` |
| 0-page dynamic memory OOB (`GHSA-xv44-vp5v-pq59`) & `u32` wraparound | `no_zero_page_or_wrap_oob`, `access_loads_zero_page_oob`, `access_stores_zero_page_oob`, `access_loads_u32_wrap_oob`, `world_loads_zero_page_oob`, `world_copies_oob`, `world_fills_oob` | All accesses use exact `ℕ` bounds; 0-page and wrapping accesses always trap OOB with memory unchanged |
| Host memory / ABI corruption | `no_host_memory_corruption`, `no_stack_overflow_or_register_clobber` | Every byte outside the guest place, switch words, and 48 B below host `rsp` is unchanged; callee-saved GPRs and `rsp` restored |
| Native stack exhaustion (`wasmvm #744`) | `call_depth_overflow_ends_deep`, `asked_question_in_stack_bounds` | Deterministic `STACK_WORDS = 65_556` budget exits cleanly with status 4 |
| `call_indirect` OOB / null / wrong signature | `no_table_oob_or_null_dispatch` | Out-of-bounds, null, or mismatched indirect calls trap cleanly |
| Exit trap-gas omission | `gas_saved_on_every_exit`, `gas_saved_on_hearing_exit`, `switch_length_131` | 131-byte `SWITCH` saves `rbx` (`GAS_AT`) on every exit path |
| Engine / two-process composition | `engine_memory_safety_of_has_run`, `two_process_safety_of_together`, `no_spurious_reply_on_failure`, `failed_run_preserves_storage_to_contract_run` | Execution matches `Ruled_end` / `Contract_run` (with the 3 `Foreign.antt` axioms noted for `engine`) |

## What is tested

- **15,136 recorded calls** from `cosmwasm-vm` 2.3.7 (113 from 27 real contracts + generated programs) match between compiled programs and the interpreter.
- **1,760 Osmosis mainnet contracts:** `1,760 / 1,760` pass `cw-admission` (`admit(Limits::osmosis_v33())` and `describe`) and compile cleanly in `trial/inside/out/dev`.
- **Osmosis mainnet replay (`osmosis-rs --features rocksdb,safe-wasm`):** pool-3497 `smart` query and blocks `79,255,002`–`79,255,003` match mainnet signed app hashes inside `cw-jail` (`seccomp-bpf` ON, empty `chroot`).
- **[`trial/tools/wasmer_safety_tests.py`](trial/tools/wasmer_safety_tests.py):** **14 / 14 passed** (10 adversarial Wasmer-CVE exploits — `GHSA-xv44-vp5v-pq59`, `u32` wraparound, `memory.grow` > 512 pages, malformed Wasm, `GHSA-w8cf-q8hp-4933`, `wasmvm #744`, `call_indirect`, malicious `Region`, `abort`, trap gas — plus 4 AnTT proof mutations refused).
- **Proof mutation & FFI tests:** `trial/inside/switch_bugs.py` **27 / 27** (`wrong: 0`), `trial/engine/tests/guest.c` **15 / 15** (`wrong: 0`).
- **Rust & Go unit tests:** `cw-admission` (`10/10`), `cw-jail` (`3/3`), `cw-launcher` (`9/9`), `safe_cosmwasm/go/engine` (`CGO_ENABLED=0`, all unit tests passed), `osmosis-rs` (`327/327` workspace tests, `13/13` `safe-wasm` unit tests). Full `osmosisd` v33 binary built cleanly against the pushed `go/engine` module.
- **ARM64:** `qemu.sh` (41,040 single-instruction cases + 10,260 refused + 30 `echo` runs), `whole.py` (**100 / 100** programs from verified `WORK/out/wasmc`: 50 `FPCR=0`, 50 `FPCR=0x03C00000`), `tests/bugs.py` (**20 / 20** encoder bugs refused).
- **Speed (x86-64, argon2 `mem_cost=256, time_cost=20`):** 43–50 ms compiled (two-process) vs 34–35 ms Wasmer singlepass (without gas) vs ~1,050 ms interpreter.

## What is not proved and known gaps to production

- **Independent audit & research toolchain:** Neither the code nor the hand-written WebAssembly/CosmWasm specs (`Numerics.antt`, `Access.antt`, `Machine.antt`, `Gas.antt`, `ArmThread`, `Sha512.antt`) have had an independent audit. Proofs rest on AnTT's checker and Rattle's processor/Linux models.
- **Unproved glue & parsers:** `crates/{admission,jail,launcher,safe-cosmwasm}`, `go/engine`, `job.rt`, `start.rt`, import-name byte decoding, `address.rt` (bech32), `gas::price`, and `stack.rt` frame-size accuracy are only tested.
- **Static linking of `trial/engine`:** `trial/engine/out/engine` dynamically links `libc.so.6`, so running `Inside` mode inside `cw-jail`'s empty `chroot` requires static libc / `musl`. (`TwoProcess` already runs statically inside `cw-jail` with `seccomp-bpf`.)
- **Live P2P full-node sync soak test:** Only blocks `79,255,002`–`79,255,003` have been replayed through `osmosis-rs`. Full `osmosisd --safe-cosmwasm-socket` live mainnet sync across thousands of blocks has not been run yet.
- **`go/engine` caveats:** `sdk.ExecModeCheck` is also used during `InitChain`, and `wasmd`'s `WasmEngine.AnalyzeCode(checksum)` has no `sdk.Context` parameter. `08-wasm` in Osmosis has no `WithWasmEngine` hook yet (currently empty on mainnet).
- **Protocol / gas divergences:**
  - `STACK_WORDS = 65_556` (CosmWasm PR #2726) is ~7× tighter for mid-sized frames than `wasmvm v2.2.11`.
  - Default `ed25519_batch_verify` uses PR #2728 shared-message gas; pass `LEGACY_ED25519_BATCH` (bit `128`, enabled by `osmosis-rs` `safe-wasm`) for `wasmvm v2.2.11` parity.
  - `bls12_381_aggregate_g2` is proved but disconnected (~750 µs/point vs 24.5 µs priced). Pairing and hash-to-curve delegate to `cosmwasm-crypto`.
  - `memory.copy` / `memory.fill` are accepted by `wasmc` without per-byte metering; `cw-admission` rejects bulk-memory opcodes to match `cosmwasm-vm`.
- **Host / liveness limits:** `trial/host` and `trial/joined` allow the host to abort a run early as long as storage is preserved (liveness parity is tested). `trial/engine` proves termination only conditionally (`Has_run`), and assumes a single thread with no cache/speculative side-channel model. No whole-run bisimulation connects the interpreter and compiler.
- **ARM64 gaps:** Only standalone `wasmc` exists (`trial/arm64` — no ARM64 port of `inside`, `engine`, or `joined`), not compared with Arm's Sail model, not tested on real ARM64 hardware (qemu 10.0 only), and not yet run through `contracts.py` or an ARM64 `compiler_bugs.py`.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

Parts of `trial/` are adapted from [Rattle](https://github.com/anthropics/rattle) and [rattle-wasm](https://github.com/VarunChopra261/rattle-wasm), or include material from the WebAssembly specification. The `NOTICE` and `LICENSE-W3C` files there say which, and under what terms.
