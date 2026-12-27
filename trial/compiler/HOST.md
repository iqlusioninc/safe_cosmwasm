# Calling the host from compiled code

This is the design for imported functions, with what is done of it. A contract needs all of them: storage, chain queries,
iterators, addresses, `abort` and `debug`. The aim is one theorem, from the WebAssembly rules through the host calls to the program's bytes.

## The shape

The compiled program stays an ordinary Linux process with one thread. It talks to a second process, the host, over a socket pair that
it gets as an open descriptor. The host is a Rattle program that uses the interpreter's own functions in `../runtime/wasm/src/host.rt`,
so what a host call means is written down once.

An import becomes a small function that the compiler makes, as it already does for the types of indirect calls. It

1. pays the price of the call, `gas::HOST_CALL`, like any other instruction;
2. sends the number of the import, its arguments, and the gas that is left;
3. does what the host asks, one request after another:
   - *send me n bytes of memory from p on*,
   - *put these n bytes into memory from p on*,
   - *the call is done*, with its result and the gas that is left, or with a trap.

The program compares p and n with the size of its memory before it sends or stores anything, and traps if they don't fit. So the box
holds even if the host is wrong. The gas that comes back may not be more than was sent, and the program checks that too.

Functions that give the contract bytes (`db_read`, `query_chain`, `db_next`, and an address that is refused) need room that only
the contract can make. For them the compiled code calls the contract's `allocate` like any other function, and then asks the host to fill the
region. The interpreter does this in the same order (`give` and `finish_read` in `../runtime/wasm/src/exec.rt`).

`recvfrom` with `MSG_WAITALL` on a socket pair is the call for receiving. `read` would do, but Linux's `read` also takes records of signals from some files,
which the model follows with state of its own. A round trip between two processes takes about 10 us here.

## What has to be proved

| | state |
|---|---|
| Linux stores a reply's bytes where the program asked for them, and nowhere else: `receives` in `WasmThread/Proofs/Rules.antt` | proved |
| Sending a part of memory: `writes`, the same file | proved, used so far for one byte at a time |
| The machine code for a request and a reply, with a world in which the host may reply anything | not started |
| Host calls in `specs/Module.antt`, with the host's messages | not started |
| That the host program's messages come to the interpreter's host functions, by the specs in `../runtime/wasm/specs` | not started |
| Bodies for the imports, with `allocate` | not started |
| The host program | not started |

The theorem will not assume that the host is right. The world may give any reply to `recvfrom`: any bytes, fewer than were asked for, or an
error. The rules in `specs/Module.antt` get the host's messages as an argument, and the theorem says that whatever messages came in a run, the
program did what the rules say for those messages, and sent what the rules say. That the messages are those that a contract's host should send is
a second theorem, about the host program by itself. No theorem will be about the two processes together: Rattle's model runs
one process, with the rest of the world as an assumption. What is still assumed of the world is that it replies at all, without a signal.

Two things follow for the code:

- A host could ask for memory without end, and then the program wouldn't end either. So each call has a limit of requests. The interpreter's
  functions need only a few each.
- If fewer bytes come or go than were asked for, the host is gone. The program then exits with a status of its own, and needs no loop to
  try again: on a socket that blocks, Linux sends all, and with `MSG_WAITALL` it waits for all.

The interpreter also limits a host call by its fuel, which compiled code doesn't have. Contracts that check signatures need functions that the interpreter doesn't have either.
