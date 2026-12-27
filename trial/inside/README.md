# Compiled contracts in the host's process

This is a copy of [`../compiler`](../compiler/README.md) that makes code for a contract that runs in its host's own process, and not in one of its own.
The rules, the slots, `tidy.rt` and the code for each instruction are the same. What is new is how the code begins, how it asks its
host, how it ends, and that it can run at any address.

    (echo execute; cat contract.wasm) | wasmc > code

The output is only machine code, without a file format. It isn't a program that Linux could start: a host has to load it and jump into it.
**This repository doesn't have such a host yet.** The one that the tests below used is a prototype in Rust, with `unsafe` code and a few lines of assembly, and nothing of it is proved.

## The place

The host gives each run a place, which `wasmc/specs/Place.antt` describes:

| from | bytes | what | the code may |
|---|---|---|---|
| `top` - 33,554,440 | 33,554,440 | the stack | read and write |
| `top` | 33,554,432 | the contract's memory, 512 pages | read and write |
| `top` + 0x2000000 | 65,536 | the memory's size and the globals | read and write |
| `top` + 0x2010000 | 16 | two addresses in the host: where to ask, and where to end | read |
| anywhere else | | the code | run |

It begins at the first byte of the code, with `r15` = `top`, `rsp` = `top` - 8, and zeros from `top` to the table.

- **To ask**, the code puts 48 bytes on its stack, their address into `rsi` and the way back into `r13`, and jumps to the first address. The words are those of [HOST.md](../compiler/HOST.md).
  The host puts its 48 bytes in the same place, may change the contract's memory, but not its size, and jumps to where `r13` says. It has to keep `rbx`, `rsp`, `r15` and the rest of the place.
- **To end**, the code puts its status into `rdi` and jumps to the second address. The statuses are those of [`../compiler`](../compiler/README.md).

The host reads and writes the contract's memory itself. So of the messages in HOST.md, `take` and `put` aren't used here, and one of them ends the run with status 6. So does a 33rd answer in one host call.

## What is proved

If `wasmc` gives code for a contract, then at any place that fits and that the host has prepared as above, whatever the host answers and does to the contract's memory, the code

- goes on until it asks or ends, and always ends in the end,
- asks and ends only by going to the two addresses,
- runs no system call and doesn't fault,
- reads and writes nothing outside of its place, and doesn't write its own code or the table,
- says and ends with what the WebAssembly rules say for the same gas, answers and changes.

This is `hosted`'s contract in `wasmc/src/body.rt`. `wasmc/specs/Inside.antt` and `Place.antt` have its words. It is about the bytes of the code, by Rattle's model of x86-64.

## What isn't

- **The host.** The theorem takes for granted that the host prepares the place, comes back as described, and keeps what it has to keep. The switch between the two, the host's own accesses to the contract's memory and its answers
  are outside of it. A mistake there isn't stopped by a process boundary, as it would be with [`../host`](../host/README.md).
- **The numbers of the layout.** `ROOM`, `SPACE` and `STACK` in `wasmc/src/elf.rt` are used in the theorem's statement too. With others the proof is about another layout. So the host has to use the same ones, and nothing checks that it does.
- **Other threads.** The model has one thread. That no other thread touches the place while the code runs is up to the host.
- **That there is such a place.** No theorem shows that a host can get to the state that the theorem begins with. The tests do it.
- **What the processor does beside its results.** The model has no caches and no speculation, so nothing is said of what a contract could learn of its host's memory by timing.
- **Which function runs, and which functions are compiled.** As in `../compiler`, that `job.rt` finds the right functions is only tested, and a function that isn't compiled ends the run with status 5 when it is called.
- Everything that `../compiler` leaves out: signatures, `abort`, the start function, imports with more than 4 arguments, and the rest of its list. There is also no theorem on this code and a host together.

## What is tested

With the prototype host, the verified `wasmc`'s code gives the same replies, storage and gas as the interpreter:

| | calls | again with just their gas, 1 less, and random limits |
|---|---|---|
| 27 real contracts | 113 | 1,582 |
| random programs of storage and iterators | 3,000 | 3,000 |
| addresses and requests to the chain | 12,023 | 1,200 |
| argon2 | 8 | 40 |

The interpreter's results for the first three are those of `cosmwasm-vm` 2.3.7. The 113 calls also gave the same on 1, 2, 4 and 8 threads at once that shared the code, and with 344 other runs inside of their host calls.

`bugs.py` puts 363 errors into the compiler one at a time, and the proof refused each. 28 of them are in what is new here.

## Speed

Measured with the prototype host on an Intel Xeon Gold 6334 CPU @ 3.60GHz that also did other work, so the longer times vary by a quarter and more. Both count gas. Singlepass is the one in `cosmwasm-vm` 2.3.7, with the
module already in memory. The times don't include compiling, or loading the code.

| | here | singlepass | two processes, with `../compiler` |
|---|---|---|---|
| one of the 113 small messages, median | 32 us (20 to 71) | 73 us (58 to 179) | 12,600 us |
| a `db_read` of a key that isn't there | 15 to 19 ns | 550 to 570 ns | 13,000 ns and more |
| argon2 with a `mem_cost` of 256 and a `time_cost` of 20 | 42 to 55 ms | 37 to 42 ms | 59 to 82 ms |

A small message takes 0.40 times as long as with singlepass in the median, and 0.17 to 0.95 times in all of them. About 7 us of it are for clearing the place.

## Checking it

    ../compiler/scripts/setup.sh TOOLCHAIN RATTLE NEW    # NEW: a toolchain with Rattle's model of x86-64
    ./try NEW WORK logic && ./try NEW WORK library && ./try NEW WORK prove
    python3 bugs.py NEW WORK
