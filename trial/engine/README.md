# The engine: compiled contracts in one process

`wasm-engine` runs contracts at machine speed in its own process. It has [the compiler](../inside/README.md), [the host](../host/README.md) and
[the interpreter's](../runtime) decoder as libraries, so there is no file of code to trust: it runs only what its own proved compiler gave.

For each job it decodes the contract and compiles it for the entry point, unless it did so before, makes a new place for the run, and goes back and forth between the contract's code and the host until the code ends. The jobs are the
interpreter's. Each comes on standard input after its length, a u32. For each, standard output gets a u32 length, one byte for the code's status (255 if no code ran), and what the interpreter would write.

## What is proved

The contract of `play` in `src/machine.rt`, which `specs/Playing.antt` spells out as `Has_run`. If a run ends, then there is a list of all that was said in it, such that

- each answer in it, and each change of the contract's memory, is what the host does by its own rules, `Turn`, from the state it was in, and the host's state at the end is the one that this leads to,
- the WebAssembly rules, with these answers and changes, ask the same questions with the same memory, and come to an end with the status that the run gave.

The engine also has no undefined behavior in its own code, never reads or writes past an array, and never runs code before its proof says that this comes back.

**This rests on three assumptions, which no proof checks.** They are the contracts of the three foreign functions in `src/machine.rt`, and the verdict prints them:

1. `mprotect`, Linux's own, changes no byte. It is called only for whole pages of the engine's own buffer, to make them readable and runnable, and writable again before they are freed.
2. `guest_begin` in `src/guest.c` is a run of the processor, by Rattle's model, from a state as the compiler's theorem asks for it. When that is back at its caller, the engine sees the number it gives and the bytes it left.
3. `guest_resume` is the same for each later call.

`specs/Foreign.antt` has the words of 2 and 3. Nothing in them says what compiled code does: that comes from the compiler's theorem, and the engine has to prove that each call comes back before it may make it.
`guest.c` is ~50 lines. It writes five words into a new place, checks SSE4.1 via `cpuid`, and calls the proved switch. It ends the process if the thread's float settings aren't the default, if the processor has no SSE4.1, or if the place or the code has moved. `runtime.c` is a minimal zero-libc freestanding x86-64 Linux shim (`_start`, `exit`, `abort`, `mprotect`, and single-threaded `pthread_*` TLS stubs) so `out/engine` links statically with `-static -no-pie -nostdlib` and runs inside an empty `chroot`.

## What isn't

- **The executable.** With foreign functions, Rattle's verdict is about the program as Rattle's compiler has it before it makes machine code (its MIR), and holds if the assumptions do. So the engine's own machine code, the link, the C shim (`guest.c`, `runtime.c`) and the C compiler
  are trusted here. For the separate programs in `../compiler` and `../host` the verdict covers the executable. The machine code of the *contracts* is proved in both.
- **That a run ends.** A run whose host answers and whose gas is finite does end by the compiler's theorem, but the engine's own contract speaks only of runs that did.
- **What comes in and goes out.** That the job is read right, that the code is of the module and the entry point in the job, and that the output says how the run ended are only tested. `main` has no contract, so the verdict on it says only that it is safe.
- **A theorem without the back and forth.** For the two separate programs, `../joined` shows that a reply is the one that the contract gives by rules that know no messages. There isn't one for the engine yet.
- **What it keeps.** It keeps every contract that it has seen, decoded and compiled, until it ends. Its caller has to bound how many those are. That what it finds again is the right contract is only tested.
- **Several threads.** It runs one job at a time. The model has one thread.
- **The gas after too many calls.** Compiled code that stops for lack of stack doesn't say how much gas is left.
- All that [the compiler](../inside/README.md) and [the host](../host/README.md) leave out, such as `abort`, timing and speculation.

## What is tested

The verified engine against the interpreter, with the tools of `../tools`. How a call ends, its reply, all of its storage and its gas were equal each time:

| what | calls | runs with exactly the gas, 1 less, or a random limit |
|---|---|---|
| recorded messages of 27 real contracts | 113 | 1,582 |
| random messages with scans, writes and removals | 3,000 | 6,000 |
| addresses and requests, good and bad | 12,023 | 3,000 |
| calls that compute much, of 4 contracts | 8 | 40 |
| signatures and batches, good and bad | 10,156 | 1,800 |
| signatures, by CosmWasm's contract `crypto-verify` | 1,066 | 3,180 |
| BLS12-381, good and bad | 334 | 668 |

`../tools/engine_many.py` gives one engine 764 jobs of 27 contracts, mixed, some of them bad, and each output is that of a new engine with only this job.

`tests/guest.c` tests `src/guest.c`, which no proof covers: a question and its answer, and 13 states that it has to refuse, such as another rounding mode, or a place or code that has moved.

`../tools/engine_bugs.py` puts 43 errors into the engine, its statement and its assumptions, one at a time, and the proof refuses each. A refusal that only says that a name is gone doesn't count.

`../tools/depth.py` tries [how deeply calls can nest](../README.md#how-deeply-calls-can-nest): 5,000 random contracts with as many calls as fit, and with one more. The engine and the interpreter stopped at the same call each time.

## Speed

On a shared machine that was busy with other work, so these are rough:

- A whole job of a recorded message, with the contract seen before, takes 0.3 ms (median of 29; 0.05 to 1.8 ms). Most of that is still in proportion to the module, which is in each job: the engine reads it
  and compares it with the ones that it keeps. A job that gave only the module's hash wouldn't need that. In a trial without proofs that got the module once, the same kind of message took about 0.03 ms.
- The first job of a contract in a new process, with compiling, takes 88 ms (median of 15; 62 to 129 ms).
- A call of the host takes about 0.3 us (100,001 of them in 30 ms). The switch there and back is a small part of it. The rest is the proved host.

## Check it

    ../compiler/scripts/setup.sh TOOLCHAIN RATTLE NEW
    ../inside/try NEW WORK logic && ../inside/try NEW WORK library
    ./try NEW WORK prove                      # WORK/out/engine. It needs a C compiler, which runs outside of the jail
    python3 ../tools/engine_bugs.py NEW WORK
    cd tests && python3 switch.py > switch.h && cc -O2 -Wall -Werror -I. -o guest guest.c && ./guest
