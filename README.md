# safe_cosmwasm

An experiment in running [CosmWasm](https://github.com/CosmWasm/cosmwasm) contracts on an engine whose safety and correctness are proved by machine, as far as we can take that.

> **Not for production.** This is research, and nobody has audited it. It lacks parts that many contracts need, and no real chain's history has been replayed on it. [Rattle](https://github.com/anthropics/rattle), the language it is written in, is itself a research preview whose authors advise against using it in production or on untrusted code.

## Where the code is

The work is in [`trial/`](trial). The Cargo workspace in `crates/` is still empty.

| Part | What it does |
|---|---|
| [`trial/runtime`](trial/runtime) | An interpreter for contracts, with storage, iterators, chain queries, addresses and gas |
| [`trial/compiler`](trial/compiler) | `wasmc`, which compiles a contract to a Linux program for x86-64 |
| [`trial/inside`](trial/inside) | A copy of `wasmc` whose code runs in its host's own process. Its proof is done, and so is that of the switch between host and contract, but there is no whole host for it here yet |
| [`trial/arm64`](trial/arm64) | `wasmc` for ARM64 Linux: a model of the processor and of Linux, a proved encoder, and the proved ARM64 compiler |
| [`trial/host`](trial/host) | The process that holds the storage and answers a compiled contract's host calls |
| [`trial/joined`](trial/joined) | The theorem about a compiled contract and its host together |
| [`trial/signatures`](trial/signatures) | Checks secp256k1, secp256r1 and Ed25519 signatures, and recovers the keys of the first two. The interpreter, the host and the engine use it as a library |
| [`trial/tools`](trial/tools), [`trial/harness`](trial/harness) | Comparisons with `cosmwasm-vm`, and deliberate bugs that the proofs have to refuse |

All of these programs are written in Rattle, with contracts and proofs that Rattle's proof assistant, AnTT, checks. A contract that `trial/compiler` compiled and its host are two separate processes that talk over a socket.

## What is proved

- **The interpreter** has no undefined behaviour and doesn't panic, every call ends, and it only reads standard input and writes standard output. Its numeric, memory and control instructions do what our formal rules for WebAssembly say. Each import of a module that it accepts is the host function that a written table gives for its names, with a type that the table allows. The compiler and the host decode modules with the same code.
- **The compiler**: if it accepts a contract, the machine code it writes does what the same kind of rules say, for any message, storage and gas. This is about the bytes of the program, by Rattle's model of x86-64 Linux.
- **The compiler for code in the host's process**: the code touches nothing outside of the place that its host gives it, runs no system call, and does what the rules say. A host gets into the code and back through 124 bytes of machine code, which are proved too: each call returns to the host with its stack and registers as they were, and changes no memory but the place and 48 bytes of the host's stack. This takes for granted that the host prepares the place and answers as described. No host is proved to do that.
- **The host** makes only the system calls it should, and its host functions give what the interpreter's give, or it ends the run with the storage as it was.
- **The two together**: if the host has a reply, then the contract gave it, by rules that know nothing of messages or processes, and the storage and gas are as the contract left them. If the contract failed, the storage has what it wrote until then. This assumes that a Linux socket pair delivers in order.
- **BLS12-381**: `bls12_381_aggregate_g1` gives what our written rules for adding points of G1 say, and those rules are the group of Mathlib. `bls12_381_hash_to_g1`, `bls12_381_hash_to_g2` and `bls12_381_pairing_equality` take the gas and make the checks of `cosmwasm-vm`, in its order, and then give the contract what `cosmwasm-crypto` answered.
- **The check of secp256k1, secp256r1 and Ed25519 signatures and the recovery of the keys of the first two** give exactly what our written rules say for any bytes. A second proof shows that these rules are ECDSA, and the equation that Ed25519 checks, in each curve's group as Mathlib defines it. The second one rests on excluded middle and choice. SHA-512 is as we wrote it down from its standard.
- **For ARM64**: the compiler (`trial/arm64/wasmc`) is proved end-to-end against our own model of ARM64 and Linux (`ArmThread`), for both standalone functions (`compile`) and hosted contracts (`hosted`), and linked by `rattle verdict` into a verified executable. It has been tested with qemu 10.0, including 100 programs emitted by the verified executable (50 with FPCR zero and 50 with FPCR non-zero). It has not yet been compared with Arm's Sail model, run on real ARM64 hardware, or joined with `trial/host` in `trial/joined`.

## What is not proved

- We wrote the rules for WebAssembly by hand from the text of the standard. Tests check them, but they still need a second reader.
- The host may end a run at any time, as far as the theorems go. That it only does so where the interpreter does is tested.
- No theorem says that the compiler and the interpreter agree over a whole run, only instruction by instruction.
- Reading the job, finding the entry point and address encoding are only tested. So is decoding a module's bytes: that the names an import is checked under are the ones in the module, for instance.
- The proofs rest on AnTT's checker and on Rattle's models of the processor and of Linux. The ones for ARM64 rest on a model that we wrote. Tests compare it with qemu.

The READMEs of the parts have the exact statements and all the limits.

## What is tested

- 15,136 recorded calls end the same in the compiled programs and in the interpreter, with the same replies, storage and gas. The results were recorded from `cosmwasm-vm` 2.3.7. 113 of these calls are of 27 real contracts, and the others are of generated programs.
- An argon2 call of a real contract takes 43 to 50 ms compiled, against 34 to 35 ms with Wasmer's singlepass compiler and about 1,050 ms in the interpreter. The first and last include starting the process, and singlepass ran without counting gas.

## What is missing

- `bls12_381_aggregate_g2` and `abort`. A call that reaches one ends the run. The sum of points of G2 is written and proved, but it takes about 750 µs a point here, for a price that stands for 24.5 µs, so it isn't connected.
- The pairing and hashing to G1 and G2 aren't computed here. The engine asks `cosmwasm-crypto` for them, as it asks the chain for a query. Only what is around them is proved: the gas, the checks and their order, and what the contract gets.
- The gas and the limit of `ed25519_batch_verify` for a message that signatures share are those of [CosmWasm's pull request 2728](https://github.com/CosmWasm/cosmwasm/pull/2728), which isn't merged. Until it is, such a call takes more gas here than in `cosmwasm-vm`.
- ARM64 is proved against our own model rather than Arm's Sail model, and has only been tested on qemu 10.0 (not real ARM64 hardware). Joining the ARM64 compiler theorem with `trial/host` in `trial/joined`, running the full CosmWasm contract suites on ARM64, and porting `compiler_bugs.py` to ARM64 are not done yet.
- A way to use it from a chain.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

Parts of `trial/` are adapted from [Rattle](https://github.com/anthropics/rattle) and [rattle-wasm](https://github.com/VarunChopra261/rattle-wasm), or include material from the WebAssembly specification. The `NOTICE` and `LICENSE-W3C` files there say which, and under what terms.
