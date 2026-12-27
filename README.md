# safe_cosmwasm

An experiment in running [CosmWasm](https://github.com/CosmWasm/cosmwasm) contracts on an engine whose safety and correctness are proved by machine, as far as we can take that.

> **Not for production.** This is research, and nobody has audited it. It lacks parts that many contracts need, and no real chain's history has been replayed on it. [Rattle](https://github.com/anthropics/rattle), the language it is written in, is itself a research preview whose authors advise against using it in production or on untrusted code.

## Where the code is

The work is on the [`rattle-trial`](https://github.com/iqlusioninc/safe_cosmwasm/tree/rattle-trial/trial) branch. `main` has only an empty Cargo workspace so far.

| Part | What it does |
|---|---|
| [`trial/runtime`](https://github.com/iqlusioninc/safe_cosmwasm/tree/rattle-trial/trial/runtime) | An interpreter for contracts, with storage, iterators, chain queries, addresses and gas |
| [`trial/compiler`](https://github.com/iqlusioninc/safe_cosmwasm/tree/rattle-trial/trial/compiler) | `wasmc`, which compiles a contract to a Linux program for x86-64 |
| [`trial/host`](https://github.com/iqlusioninc/safe_cosmwasm/tree/rattle-trial/trial/host) | The process that holds the storage and answers a compiled contract's host calls |
| [`trial/tools`](https://github.com/iqlusioninc/safe_cosmwasm/tree/rattle-trial/trial/tools), [`trial/harness`](https://github.com/iqlusioninc/safe_cosmwasm/tree/rattle-trial/trial/harness) | Comparisons with `cosmwasm-vm`, and deliberate bugs that the proofs have to refuse |

All three programs are written in Rattle, with contracts and proofs that Rattle's proof assistant, AnTT, checks. A compiled contract and its host are two separate processes that talk over a socket.

## What is proved

- **The interpreter** has no undefined behaviour and doesn't panic, every call ends, and it only reads standard input and writes standard output. Its numeric, memory and control instructions do what our formal rules for WebAssembly say.
- **The compiler**: if it accepts a contract, the machine code it writes does what the same kind of rules say, for any message, storage and gas. This is about the bytes of the program, by Rattle's model of x86-64 Linux.
- **The host** makes only the system calls it should, and its host functions give what the interpreter's give, or it ends the run with the storage as it was.

## What is not proved

- We wrote the rules for WebAssembly by hand from the text of the standard. Tests check them, but they still need a second reader.
- The theorems about the compiled contract and about its host are separate. No published theorem joins them yet.
- No theorem says that the compiler and the interpreter agree over a whole run, only instruction by instruction.
- Reading the job, finding the entry point and address encoding are only tested.
- The proofs rest on AnTT's checker and on Rattle's models of the processor and of Linux.

The READMEs of the parts have the exact statements and all the limits.

## What is tested

- 15,136 recorded calls end the same in the compiled programs and in the interpreter, with the same replies, storage and gas. The results were recorded from `cosmwasm-vm` 2.3.7. 113 of these calls are of 27 real contracts, and the others are of generated programs.
- An argon2 call of a real contract takes 43 to 50 ms compiled, against 34 to 35 ms with Wasmer's singlepass compiler and about 1,050 ms in the interpreter. The first and last include starting the process, and singlepass ran without counting gas.

## What is missing

- The functions that check signatures (secp256k1, secp256r1, ed25519, BLS12-381), and `abort`. Many contracts import some of these. A call that reaches one ends the run.
- Anything but x86-64 Linux.
- A way to use it from a chain.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](LICENSE).

Parts of `trial/` are adapted from [Rattle](https://github.com/anthropics/rattle) and [rattle-wasm](https://github.com/VarunChopra261/rattle-wasm), or include material from the WebAssembly specification. The `NOTICE` and `LICENSE-W3C` files there say which, and under what terms.
