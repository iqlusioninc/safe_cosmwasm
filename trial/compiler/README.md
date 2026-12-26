# wasmc: a small proved compiler

`wasmc` compiles one WebAssembly function, with its arguments, to a Linux program for x86-64 that prints its result.
So far it takes straight-line integer code. It is a first step to running contracts as machine code instead of
interpreting them, held to the same rules as the interpreter.

    (echo "NAME 1 2"; cat module.wasm) | wasmc > program && chmod +x program && ./program

The arguments and the result are the numbers' bits. The result is printed as a signed 64-bit number. A trap prints
nothing and exits with 2.

## What is proved

If `wasmc` compiles a function, then whatever the function's code and arguments are, the program it writes

- prints the number that the code leaves, as `specs/Straight.antt` defines it, and exits with 0, or
- prints nothing and exits with 2, if the code traps.

This is `compile`'s contract in `wasmc/src/body.rt`. It is about the bytes of the program: how Linux loads them,
how the processor decodes them, and what each instruction does, by Rattle's model of x86-64. The program could also be
stopped from outside or fail to write its output, and then it exits with another status or by a signal.

`specs/Straight.antt` takes the meaning of every numeric instruction from the interpreter's `specs/Numerics.antt`.
`proofs/Agrees.antt` proves that one step of it is what the interpreter's theorems say of the same instruction. That
is proved for the outermost function, whose locals are at the bottom of the stack.

**Only tested:** that `job.rt` finds the function that was named, and reads the arguments and the number of
locals right. The decoder is the interpreter's, and what is proved of it is in `../README.md`.

**Not done:** signed division and remainder, `clz`, `ctz` and `popcnt`, for which it refuses the function, and floats,
blocks, branches, calls, memory, globals and gas. There is no gas here because this code can't loop: the program's size
bounds its work. The runtime doesn't check types, and neither does this: for an invalid module the program still does what
`specs/Straight.antt` says.

## How it works

`slots.rt` gives every local and every place on the operand stack a fixed slot. `pieces.rt` makes instructions for one
operation at a time: load the slots into scratch registers, compute, store. The first 12 slots are registers, and the others are
words below the stack pointer. `assemble.rt` encodes them with Rattle's own encoder, and `link.rt` adds the code that
prints and makes the ELF file. There is no other optimization.

## Speed

`../tools/speed.py` runs argon2's mixing of 16 words, 40 times over in a straight line, 25,631 instructions, on one core
of an Intel Xeon Gold 6334 CPU @ 3.60GHz. It counts the code alone, without starting a process:

| | one call | against singlepass |
|---|---|---|
| Wasmer 7.6.0's singlepass, without gas | 3.0 us | 1 |
| `wasmc` | 12.1 us | 4.1 times as long |
| the interpreter | 99.0 us | 33 times as long |

Singlepass keeps operands in registers and puts constants into the instructions. `wasmc` moves every operand through
its slot, and here most slots are in memory.

## Building and checking

    scripts/setup.sh TOOLCHAIN RATTLE NEW    # NEW: a toolchain with Rattle's model of x86-64
    ./try NEW WORK dev                       # without proofs
    ./try NEW WORK logic && ./try NEW WORK library && ./try NEW WORK prove

- `../tools/compiled.py` compares compiled programs with the interpreter, and with WebAssembly's own tests.
- `../tools/compiler_bugs.py` puts bugs into the compiler one at a time. The proof has to refuse each.
