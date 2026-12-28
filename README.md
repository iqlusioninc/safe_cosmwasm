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
| [`trial/host`](trial/host) | The process that holds the storage and answers a compiled contract's host calls |
| [`trial/joined`](trial/joined) | The theorem about a compiled contract and its host together |
| [`trial/signatures`](trial/signatures) | Checks secp256k1, secp256r1 and Ed25519 signatures, and recovers the keys of the first two. The interpreter, the host and the engine use it as a library |
| [`trial/tools`](trial/tools), [`trial/harness`](trial/harness) | Comparisons with `cosmwasm-vm`, and deliberate bugs that the proofs have to refuse |

All of these programs are written in Rattle, with contracts and proofs that Rattle's proof assistant, AnTT, checks. A contract that `trial/compiler` compiled and its host are two separate processes that talk over a socket.

## What is proved

- **The interpreter** has no undefined behaviour and doesn't panic, every call ends, and it only reads standard input and writes standard output. Its numeric, memory and control instructions do what our formal rules for WebAssembly say.
- **The compiler**: if it accepts a contract, the machine code it writes does what the same kind of rules say, for any message, storage and gas. This is about the bytes of the program, by Rattle's model of x86-64 Linux.
- **The compiler for code in the host's process**: the code touches nothing outside of the place that its host gives it, runs no system call, and does what the rules say. A host gets into the code and back through 124 bytes of machine code, which are proved too: each call returns to the host with its stack and registers as they were, and changes no memory but the place and 48 bytes of the host's stack. This takes for granted that the host prepares the place and answers as described. No host is proved to do that.
- **The host** makes only the system calls it should, and its host functions give what the interpreter's give, or it ends the run with the storage as it was.
- **The two together**: if the host has a reply, then the contract gave it, by rules that know nothing of messages or processes, and the storage and gas are as the contract left them. If the contract failed, the storage has what it wrote until then. This assumes that a Linux socket pair delivers in order.
- **The check of secp256k1, secp256r1 and Ed25519 signatures and the recovery of the keys of the first two** give exactly what our written rules say for any bytes. A second proof shows that these rules are ECDSA, and the equation that Ed25519 checks, in each curve's group as Mathlib defines it. The second one rests on excluded middle and choice. SHA-512 is as we wrote it down from its standard.

## What is not proved

- We wrote the rules for WebAssembly by hand from the text of the standard. Tests check them, but they still need a second reader.
- The host may end a run at any time, as far as the theorems go. That it only does so where the interpreter does is tested.
- No theorem says that the compiler and the interpreter agree over a whole run, only instruction by instruction.
- Reading the job, finding the entry point and address encoding are only tested.
- The proofs rest on AnTT's checker and on Rattle's models of the processor and of Linux.

The READMEs of the parts have the exact statements and all the limits.

## What is tested

- 15,136 recorded calls end the same in the compiled programs and in the interpreter, with the same replies, storage and gas. The results were recorded from `cosmwasm-vm` 2.3.7. 113 of these calls are of 27 real contracts, and the others are of generated programs.
- An argon2 call of a real contract takes 43 to 50 ms compiled, against 34 to 35 ms with Wasmer's singlepass compiler and about 1,050 ms in the interpreter. The first and last include starting the process, and singlepass ran without counting gas.

## What is missing

- The functions for BLS12-381, and `abort`. A call that reaches one ends the run. Of the first, `bls12_381_aggregate_g1` and `bls12_381_aggregate_g2` are written and proved, but not connected. The pairing will call `cosmwasm-crypto` from the host.
- The gas and the limit of `ed25519_batch_verify` for a message that signatures share are those of [CosmWasm's pull request 2728](https://github.com/CosmWasm/cosmwasm/pull/2728), which isn't merged. Until it is, such a call takes more gas here than in `cosmwasm-vm`.
- Anything but x86-64 Linux.
- A way to use it from a chain.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

Parts of `trial/` are adapted from [Rattle](https://github.com/anthropics/rattle) and [rattle-wasm](https://github.com/VarunChopra261/rattle-wasm), or include material from the WebAssembly specification. The `NOTICE` and `LICENSE-W3C` files there say which, and under what terms.
