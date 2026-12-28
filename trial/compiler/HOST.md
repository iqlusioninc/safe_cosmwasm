# Calling the host from compiled code

This is the design for imported functions, with what is done of it. A contract needs all of them: storage, chain queries,
iterators, addresses, `abort` and `debug`. The aim is one theorem, from the WebAssembly rules through the host calls to the program's bytes.

## The shape

The compiled program stays an ordinary Linux process with one thread. It talks to a second process, the host, over a socket pair that
it gets as an open descriptor. The host is a Rattle program that uses the interpreter's own functions in `../runtime/wasm/src/host.rt`,
so what a host call means is written down once.

An import becomes a small function that the compiler makes, as it already does for the types of indirect calls. It sends the number of the
host function, its arguments, and the gas that is left. Then it does what the host asks, one message after another, until the host gives a
result and the gas that is left, or ends the run.

The program compares p and n with the size of its memory before it sends or stores anything, and traps if they don't fit. So the box
holds even if the host is wrong. The gas that comes back may not be more than was sent, and the program checks that too.
The host takes all gas for a host call, its flat price as well, so that these prices are in one place.

Functions that give the contract bytes (`db_read`, `query_chain`, `db_next`, and an address that is refused) need room that only
the contract can make. For them the compiled code calls the contract's `allocate` like any other function, and then asks the host to fill the
region. The interpreter does this in the same order (`give` and `finish_read` in `../runtime/wasm/src/exec.rt`).

`recvfrom` with `MSG_WAITALL` on a socket pair is the call for receiving. `read` would do, but Linux's `read` also takes records of signals from some files,
which the model follows with state of its own. A round trip between two processes takes about 10 us here.

## The messages

`wasmc/specs/Messages.antt` defines them, and both theorems are about its bytes. Each side sends and then waits for the other. A message begins with six
words of 64 bits, little-endian; words that aren't named here are 0, and the reader needn't check that they are.

| from the program | words |
|---|---|
| host function `id` was called | id, a, b, c, d, gas |
| the function that the host called gave r | 0, r, 0, 0, 0, gas |
| the program has begun | 255, 0, 0, 0, 0, gas |
| the bytes that the host asked for | just the bytes |

| from the host | words | what the program does |
|---|---|---|
| take | 1, p, n | sends n bytes of memory from p on |
| put | 2, p, n, then n bytes | stores them from p on, and waits for the next message |
| call | 3, which, a, b, c, gas | runs one of its functions, of which 0 is `allocate`, 1 the entry point and 2 `deallocate`, and says what it gave |
| give | 4, r, 0, 0, 0, gas | returns r from the host call; ends the run, if it had only begun |
| trap | 5 | exits with 2 |
| spent | 6 | exits with 3 |

- A range that isn't in the memory is a trap (2). The host isn't told, as in the interpreter this always ends the run.
- Anything else exits with a status of its own (6): another first word, a function that isn't there, more gas than was sent, a short message, an error
  of the socket, or a 65th message in one host call.
- A range of 0 bytes is checked like any other, and then nothing is sent or received for it. A host that has to know whether an empty region
  at p fits takes the byte at p - 1 instead; p isn't 0 in a region.
- Of the numbers of a message, the kind, the addresses, the lengths and the number of the function are read as 32 bits. The rest is ignored.
- `allocate` may call the host too. While the host waits for a function that it called, it takes a new host call as it comes, and goes on with the
  outer one after it. The gas in the last message is always the gas that is left.
- To run a contract, the host waits for the program to begin, has it call `allocate` and stores each argument, calls the entry point, takes the reply's region, calls `deallocate`, and
  gives. So this needs nothing besides.

The interpreter's functions, in these messages, with their numbers in `host.rt`. Reading a region takes 12 bytes at its address and then its data.
Giving a region calls `allocate`, takes the 12 bytes at what it gave, puts the data, and puts its length at the address + 8.

| function | messages from the host, the last included |
|---|---|
| `db_read` 7, `query_chain` 13 | reads one region, gives one: at most 7 |
| `db_write` 8 | reads two: 5 |
| `db_remove` 9, `debug` 11 | reads one: 3 |
| `addr_validate` 10 | reads one, gives one if the address is wrong: at most 7 |
| `addr_canonicalize` 14, `addr_humanize` 15 | reads one, and then fills one that the contract has made, or gives one: at most 7 |
| `db_scan` 16 | reads up to two: at most 5 |
| `secp256k1_verify` 20, `secp256r1_verify` 22, `ed25519_verify` 24, `ed25519_batch_verify` 25 | takes three regions, gives the code: at most 7 |
| `secp256k1_recover_pubkey` 21, `secp256r1_recover_pubkey` 23 | takes two regions, and gives one with the key, or else the code × 2^32: at most 9 |
| `db_next` 17, `db_next_key` 18, `db_next_value` 19 | gives one: at most 5 |
| `bls12_381_aggregate_g1` 26 | reads one, and fills one that the contract has made, or gives the code: at most 6 |
| `bls12_381_hash_to_g1` 27, `bls12_381_hash_to_g2` 28 | reads two, and fills one that the contract has made, or gives the code: at most 8 |
| `bls12_381_pairing_equality` 29 | reads four, gives the code: at most 9 |
| `print` 1 and the functions for a plugin's input 2 to 5 | at most 2 |
| the others 12, among them `abort` | trap: 1 |

## What has to be proved

| | state |
|---|---|
| Linux stores a reply's bytes where the program asked for them, and nowhere else: `receives` in `WasmThread/Proofs/Rules.antt` | proved |
| Sending a part of memory: `writes`, the same file | proved |
| A world in which the host may reply anything, or an error: `writes_succeed` in `wasmc/specs/Process.antt` | done, and the compiler proves with it |
| What the two system calls do to the core that compiled code works on: `receive` and `send` in `wasmc/proofs/Machine/Talking.antt` | proved |
| The machine code for a request and a reply: the steps `Say`, `Hear`, `Send`, `Fetch`, `Settle`, `Spent` and `Lost` in `wasmc/src/flow.rt`, for any reply | proved |
| Host calls in the WebAssembly rules, with the host's messages: `answers` and `serves` in `wasmc/specs/Module.antt` | done. `wasmc/proofs/Hosted.antt` works out an example of each message by these rules |
| The compiler's proof for any messages that come while the program runs: `Answers` in `wasmc/proofs/Calling.antt` | proved, the bodies of the imports included |
| That the host program's messages come to the interpreter's host functions, by the specs in `../runtime/wasm/specs` | done for each host call and for what follows `allocate`: `../host/proofs/Whole.antt`. That an ending is the interpreter's is only tested |
| Bodies for the imports, with `allocate`: `wasmc/src/serve.rt` makes the lines of `wasmc/specs/Serving.antt`, and `wasmc/proofs/Serving.antt` has that they do what the rules say, whatever the host sends | proved, for imports with up to 4 arguments, when the host's functions take up to 3 |
| A program that begins with its host, so that a contract runs: `hosted` in `wasmc/src/body.rt`. One theorem from the module's bytes and the WebAssembly rules to the process's system calls and exit status: `wasmc/specs/Served.antt` | proved for whatever the host sends, and compared with the interpreter on real contracts ([README](README.md#contracts)) |
| The host program | done: [`../host`](../host/README.md). |

The theorem doesn't assume that the host is right. The world may give any reply to `recvfrom`: any bytes, fewer than were asked for, or an
error. The rules in `specs/Module.antt` get the host's messages as an argument, and the theorem says that whatever messages came in a run, the
program did what the rules say for those messages, and sent what the rules say. That the messages are those that a contract's host should send is
a second theorem, about the host program by itself. Rattle's model runs one process, with the rest of the world as an assumption, so neither
theorem is about both processes. [`../joined`](../joined/README.md) puts the two together, by what a socket pair does. What is still assumed of the world is that it replies at all, without a signal.

In the rules, the host's messages are a list with the bytes of each time that the program receives, and `run` takes them from it. When the list is at its end, the host is gone.
The rules say what was said until then. If the program couldn't send all of that, what went is a beginning of it.

Every run ends, whatever the host sends. `wasmc/proofs/Ending.antt` has a number of steps that is always enough, from the stack's room, the gas, and the length of the
longest function.

Two things follow for the code:

- A host could ask for memory without end, and then the program wouldn't end either. So each call has a limit of requests. The interpreter's
  functions need only a few each.
- If fewer bytes come or go than were asked for, the host is gone. The program then exits with a status of its own, and needs no loop to
  try again: on a socket that blocks, Linux sends all, and with `MSG_WAITALL` it waits for all.

## The lines that do it

The body of an import is made of lines like any other, and these are the ones that only it has. `wasmc/specs/Lines.antt` says what each does to the slots,
`wasmc/specs/Emitted.antt` what code it has, and `wasmc/specs/Conversation.antt` which system calls a trace has for what was said.

| step | what it does |
|---|---|
| `Say` | puts the gas in a slot and sends it and the five slots after it, the last first |
| `Hear` | receives six words into such slots |
| `Send`, `Fetch` | sends bytes of the memory, or receives some there. It traps if they aren't all inside, and does nothing for 0 bytes |
| `Settle` | the gas is what a slot says; the program ends with 6 if that is more than there was |
| `Spent`, `Lost` | the program ends with 3 or 6 |

- Six words lie in the frame's memory, never in registers, so a call can take them from there and put them there.
- The kernel destroys three registers, and the arguments of a call need more. All of these but the gas, the stack pointer and the place of the memory are only
  for slots 0 to 9 of the body or for work inside a line. So after each call the code sets all ten of these slots to 0, and the rules say so. A body of an import keeps nothing there.
- If fewer bytes went than were asked for, the program ends with 6. Its trace then has one more call than what was said, and the rules allow just that.
- The compiler makes this code only when it is told that the program has a host. The proof needs the socket and the right to receive only then.

The interpreter also limits a host call by its fuel, which compiled code doesn't have. Contracts that check signatures need functions that the interpreter doesn't have either.
