# wasmc: a small proved compiler

`wasmc` compiles a WebAssembly module, with one of its functions to run, the arguments and an amount of gas, to a Linux program for
x86-64 that prints the result. So far it takes all instructions on integers and floats, blocks, loops, branches, calls, also by a table, a memory
and globals. It also compiles whole contracts, to
programs that ask a [host](../host/README.md) for storage and the chain. Both are held to the same rules as the interpreter.

    (echo "NAME GAS 0 1 2"; cat module.wasm) | wasmc > program && chmod +x program && ./program

The arguments, here 1 and 2, and the result are the numbers' bits. The result is printed as a signed 64-bit number. With a
1 in place of the 0, the program prints the gas that is left instead, which it can also do for a function without a result.

| it exits with | when |
|---|---|
| 0 | it printed the number |
| 2 | the code trapped |
| 3 | the gas ran out |
| 4 | too many calls were open, by [the rule](../README.md#how-deeply-calls-can-nest) that the interpreter has too |
| 5 | the code called an imported function, or one that `wasmc` couldn't compile |

## Contracts

    (echo execute; cat contract.wasm) | wasmc > program

With just a name, `wasmc` makes a program for that entry point of a contract, whatever its message, its storage and its gas. The program gets a socket to its host as
descriptor 3. It says that it has begun, and then the host has it call `allocate`, the entry point and `deallocate`, and answers the calls of the
imported functions in between ([HOST.md](HOST.md)). It prints nothing, and exits with 0, or as in the table, but with 5 only for functions that `wasmc`
couldn't compile, and with 6 if the host is gone or asks for what it may not. Start it with SIGPIPE ignored, as [the host's README](../host/README.md) says.

`../tools/contracts.py` compares such programs, with the proved host, with the interpreter: how a call ends, its reply, all of its storage, the gas
that is left, and what it asks the chain. All are the same, also with the numbers left in place, constants in instructions and results made in registers (see below):

| | calls | again with just their gas, 1 less, and random limits |
|---|---|---|
| 27 real contracts | 113 | 1,582 |
| random programs of storage and iterators | 3,000 | 3,000 |
| addresses and requests to the chain | 12,023 | 1,200 |
| argon2, at two costs, in 4 versions of CosmWasm's cyberpunk contract | 8 | 40 |

The interpreter's results for the first three are those of cosmwasm-vm. `../tools/rogue_host.py` tries a compiled contract with a host that breaks the rules in 35 ways.

A message that computes much is much faster than in the interpreter: argon2 with a `mem_cost` of 256 and a `time_cost` of 20 takes 66 to 72 ms with the host,
and 1,088 to 1,098 ms there, with starting the processes. A small message takes longer than there, 1.2 times in the median of the 113 calls, since nearly all
of its time, about 15 ms, is for starting two processes and for the host to decode the contract. Compiling isn't in these times.

## What is proved

If `wasmc` compiles a module, then whatever its functions, the arguments, the memory and globals it begins with, and the gas are, the code comes to
one of the ends in this table, as `specs/Flow.antt` and `specs/Module.antt` define them, and the program that `wasmc` writes prints and
exits as the table says. It prints the number that the function gives, or if asked the gas that is left then.

The same is proved of a contract's program and its host's messages: whatever messages come in a run, the program makes the system calls that say what the rules say for these messages, no others, and exits as the
rules say. If the host is gone, it may have said only a beginning of that. This is `hosted`'s contract, and `specs/Served.antt` has its words. That the host's messages are right is the host's own theorem.
[`../joined`](../joined/README.md) has the theorem on the two processes together.

The first is `compile`'s contract in `wasmc/src/body.rt`, and `specs/Shows.antt` has its words. The theorem says that all this holds with
some of the functions and types of indirect calls compiled. It doesn't say that a given function is
compiled: that shows when a program exits with 5. It is about the bytes of the program: how Linux loads them,
how the processor decodes them, and what each instruction does, by Rattle's model of x86-64. The program could also be
stopped from outside or fail to write its output, and then it exits with another status or by a signal.

These are the interpreter's rules:

- `specs/Straight.antt` takes the meaning of every numeric instruction from the interpreter's `specs/Numerics.antt`.
  `proofs/Agrees.antt` proves that one step of it is what the interpreter's theorems say of the same instruction.
- `proofs/Controls.antt` proves the same of blocks, loops, `if`, branches, `br_table` and returns, from the interpreter's
  `specs/Machine.antt`. The interpreter may stop besides, when too many blocks are open or its fuel is gone.
- `specs/Module.antt` says how a call begins and returns, and what a call of the host does ([HOST.md](HOST.md)). A program without a host has no code for that. `proofs/Entries.antt` proves that it is what the interpreter's theorems say. The
  limit of open calls is the interpreter's too. That both stop at the same call is tested. A program for just one function, without a host, begins without the 21 words that a run in the interpreter begins with.
- It also says which function an indirect call finds in the table, or that it traps. `proofs/Indirects.antt` proves that this is what the
  interpreter's theorems say. The table is the one that `instantiate` gives.
- `specs/World.antt` says what loads, stores, `memory.size`, `memory.grow`, `memory.copy`, `memory.fill` and globals do. `proofs/Remembers.antt` proves that it is
  what the interpreter's theorems say, from its `specs/Access.antt`. WebAssembly lets any `memory.grow` fail. The compiled code grows
  the memory whenever it stays within its most pages.
- The prices are those that the decoder gives, which are proved to follow the runtime's `specs/Gas.antt`. The price of each
  instruction is paid before it runs. In code with these prices every loop costs gas, and every call takes some of the stack, so all code
ends.

These are proved for one instruction at a time, and those of plain instructions for a frame at the bottom of the interpreter's stack. There is no theorem that joins them to one about a whole run of the interpreter.

The interpreter also limits its own work with a second counter, its fuel, which `memory.grow` and accesses to many pages use up.
Compiled code has no fuel: only gas ends it. The gas of `memory.copy` and `memory.fill` doesn't depend on their length, so one of them can
write up to 32 MiB for the price of an addition, and the program has nothing else that limits this. cosmwasm-vm 2.3.7 refuses modules that have them.

**Only tested:** that `job.rt` finds the function that was named, and `allocate` and `deallocate`, and reads the gas, the arguments and the
memory's most pages right, and that the interpreter's `instantiate` gives the memory and globals that the module says. The decoder is the interpreter's, and what is proved of it is in `../README.md`.

**Not done:** imports with more than 4 arguments, `ed25519_batch_verify`, `bls12_381_*` and `abort`, which the host doesn't have either, tables that change, functions with more results than one, and branches that carry more than one number.
A function that has one of these isn't compiled, and the program exits with 5 if it is called. The start function isn't run by the program. Loads and stores of floats move their bits. The memory has at most 512 pages, whatever the module says, and there
are fewer than 8,191 globals. A table that indirect calls use has at most 100,000 places. If the frame of any function has more than
the 65,556 words that the stack has, the whole module is refused, and the interpreter's decoder refuses it before that. The runtime doesn't check types, and neither does this: for an invalid module the program still does what
`specs/Flow.antt` says.

## How it works

`slots.rt` gives every local and every place on the operand stack a fixed slot. `flow.rt` makes one line for each
instruction: its price, what it does to the slots, and which line comes next. A block's height is the same whenever the code
gets there, so labels need no code. `pieces.rt` makes instructions for one operation at a time: load the slots into
scratch registers, compute, store. If the result's slot is a register and doesn't have the second operand, integer arithmetic is done
right there, without the store, and it takes the second operand from its slot wherever that is. The first 11 slots are registers, and the others are words of the function's frame. The
first slot of all has the gas. `emit.rt` puts the lines one after another with the jumps, `assemble.rt` encodes them with Rattle's own encoder, and
`link.rt` adds the code that prints and makes the ELF file.

`tidy.rt` leaves out moves before that. WebAssembly pushes a local before it computes with it and pops the result into another one, and with fixed slots each of these is
a move. So for each line `tidy.rt` keeps where the number of every slot is at that point, which may be another slot. Then a push only notes
that the number is still in the local, the operation reads it there, and it writes its result straight into the local that the next line would pop it into. Where code
is jumped to, and at a call for the arguments, all numbers have to be back in their own slots. If they aren't, or a function sends messages to the
host, its lines stay as they were. That is about 18 to 28 functions in a contract, most of them the ones that `wasmc` makes for the imports.
A constant that the next line computes with on the right is only noted, and goes into the instruction (`Op::Imm`) if it has room: 32 bits, or 31 for an `i64`.
What a line may read is checked by code with proofs. Which slot is best for a result is a guess that nothing is claimed of. `proofs/Remade.antt` proves that whatever holds
at each end of a run of the first lines, with its messages and its gas, holds at each end of a run of the new ones, so the theorem about the program is the same as before.

`functions.rt` compiles every function that it can. Leaving one out changes those that call it, so it starts again until none is left out.

For every type that an indirect call uses it makes one more function, which takes the arguments and then the index. It is made of the
same lines as the others: a `br_table` for the index, and for each place of the table a call and a return, or a trap. So the machine code
needs nothing new for it, and an indirect call takes the frame of this function on the stack too. The type is compared when compiling.
The index is compared with each place in turn.

Before a call the code compares the stack pointer with what the two frames need. It saves the caller's registers that are in use, puts the arguments into the
callee's first slots and zeros into its other locals, and calls it. The result comes back in a register. The gas stays in its register all the while.

The memory lies above the stack, with room for 512 pages, then its size and the globals. `r15` has where it begins. Before a load or
store the code compares the end of the access with the size. The program first writes the module's data and globals there,
a word at a time (`specs/Starts.antt`), and `proofs/Started.antt` proves that this leaves the module's memory and globals. An offset past every
memory always traps, so any such offset is made the same one.

`memory.copy` and `memory.fill` check their ranges like that before they write anything, and then go byte by byte, which is slow for long ranges.
`memory.copy` has two loops, one from the last byte down and one from the first byte up, and `rcx` begins so that only one of them has
work: down if the target is above the source, so that no byte is written before it is read. A loop is one piece (`Piece::Loop`) with a short
jump out and a short jump back.

Floats are kept as their bits. `add`, `sub`, `mul`, `div`, `sqrt` and the four roundings use the processor's instructions, and then a comparison of the result with itself
tells whether it is a NaN: x86 makes a negative one, and it is replaced by the one that the rules fix. The roundings (`ceil`, `floor`, `trunc`, `nearest`)
need SSE4.1, so the theorem assumes a processor that has it, besides `cmov`, SSE and SSE2. The other conversions and comparisons are SSE2.
x86 converts only from and to signed integers. A `u64` from 2^63 on is halved first, with the lowest bit kept so that it still rounds as the whole
number does, and then the exponent is made one more. A cast to an integer compares the float with the least and the first too large one, and traps or takes
the nearest integer. A float from 2^63 on becomes a `u64` by shifting its digits to the top. `proofs/Machine/Digits.antt` and `Casts.antt` prove the arithmetic of this.

`br_table` compares its index with each number in turn. The theorem assumes a processor without `lzcnt`, `tzcnt` and `popcnt`, so
`clz` and `ctz` halve the number in steps, and `popcnt` adds up the bits one at a time, which is slow.

`flow.rt` and `emit.rt` each find something out first, the depths and where each line begins, of which nothing is proved, and
then check it line by line.

## Speed

`../tools/speed.py` runs five functions on one core of an Intel Xeon Gold 6334 CPU @ 3.60GHz: argon2's mixing of 16 words, 40
times over, in a straight line and in a loop; the same mixing 8 times with its words loaded from memory and stored back; a small loop
with a branch in it, 1,000 times around; and a loop of 1,000 times five float operations, one of them `sqrt` and one a division. It counts the code alone, without starting a process:

| one call, and against singlepass | straight line | mixing in a loop | mixing in memory | small loop | floats |
|---|---|---|---|---|---|
| Wasmer 7.6.0's singlepass, without gas | 2.98 us | 2.79 us | 1.03 us | 1.78 us | 15.5 to 15.9 us |
| `wasmc`, with gas | 5.1 us, 1.7 times | 5.1 us, 1.8 times | 1.11 us, 1.1 times | 1.8 us, 1.03 times | 21.5 us, 1.4 times |
| `wasmc` before it put constants into instructions | 6.5 us, 2.2 times | 6.5 us, 2.3 times | 1.36 us, 1.3 times | 2.2 us, 1.3 times | 21.8 us, 1.4 times |
| `wasmc` before it computed in the slots' registers | 6.5 us, 2.2 times | 6.6 us, 2.4 times | 1.35 us, 1.3 times | 2.9 us, 1.7 times | 21.9 us, 1.4 times |
| `wasmc` before `tidy.rt` | 12.1 to 12.4 us, 4.1 times | 12.1 to 12.4 us, 4.4 times | 2.7 us, 2.6 times | 3.2 us, 1.8 times | 22.0 us, 1.4 times |
| the interpreter | 98 to 148 us | 139 to 142 us | 27 to 38 us | 108 to 121 us | 87 to 129 us |

`../tools/argon2.py` calls `execute` of CosmWasm's cyberpunk contract, for argon2 with a `mem_cost` of 256 and a `time_cost` of 20. The contract has
327 functions, and it is compiled as it is, but for its imports. They are replaced by functions that trap, and this message calls none.
All three give the same reply. `wasmc` and the interpreter take the same gas, 39,054,262,200.

| one message | time | against singlepass |
|---|---|---|
| Wasmer 7.6.0's singlepass, without gas | 34 to 35 ms | |
| `wasmc`, with gas and starting the process | 43 to 50 ms | 1.2 to 1.4 times |
| `wasmc` before it put constants into instructions | 48 to 56 ms | 1.4 to 1.6 times |
| `wasmc` before it computed in the slots' registers | 50 to 59 ms | 1.4 to 1.7 times |
| `wasmc` before `tidy.rt` | 75 to 82 ms | 2.2 to 2.3 times |
| the interpreter, with starting the process | 1,050 to 1,060 ms | 30 to 31 times |

`wasmc` takes about 70 ms to compile it, to a program of 2.1 MB.

`wasmc` has registers for the first 11 slots only, and in the mixing most slots are in memory.
Shifts by a count that isn't constant, comparisons, loads and stores still go through scratch registers, and a comparison is made into a number
before a branch tests it.

## Building and checking

    scripts/setup.sh TOOLCHAIN RATTLE NEW    # NEW: a toolchain with Rattle's model of x86-64
    ./try NEW WORK dev                       # without proofs
    ./try NEW WORK logic && ./try NEW WORK library && ./try NEW WORK prove

- `../tools/compiled.py` compares random compiled programs, some of which have several functions, with the interpreter: the result, the gas left, and where they
  stop with less gas. It runs WebAssembly's own tests for the integer instructions too.
- `../tools/official.py` runs its tests for the memory, control flow and calls, as far as they call functions that `wasmc` takes. Where a test first calls
  other functions, the program makes these calls too.
- `../tools/floats.py` compares the float instructions bit by bit with the interpreter, with Python's own results and with singlepass, and
  runs WebAssembly's own tests for floats: 12,513 assertions pass, and 46 aren't tried since they depend on earlier calls.
- `../tools/compiler_bugs.py` puts 371 bugs into the compiler one at a time. The proof has to refuse each, and not only because the bug
  removed something that a proof names. For some of them the compiler's own description of its code has the same error, so that the proofs about the processor have to refuse it.
- `../tools/talk_bugs.py` puts 14 errors into what the proofs and the last theorem say of messages to and from the host.
- `../tools/rule_bugs.py` puts 12 errors into what `WasmThread`, the rules for a Linux program with one thread, says of receiving bytes. The compiler doesn't use
  that rule yet.
- `../tools/argon2.py` runs argon2 in a real contract, as above.
