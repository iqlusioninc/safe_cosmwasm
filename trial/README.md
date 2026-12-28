# Rattle trial

Can a Wasm engine written in [Rattle](https://github.com/anthropics/rattle) run CosmWasm contracts and agree
with `cosmwasm-vm`? This is an experiment. Rattle's authors say not to use it in production or on untrusted code.

- `harness/`: `harness vm DIR` runs contracts in `cosmwasm-vm` 2.3.7 and prints test vectors.
  `harness wasmi FILE` runs a rewritten contract in wasmi. It is its own Cargo workspace.
- `tools/scan.py DIR GLOB...` collects distinct contracts, `tools/rewrite.py` replaces a contract's imports
  with stubs, and `tools/compare.py` compares the engines' responses.

First result, with stubbed host functions, for VarunChopra261/rattle-wasm at 369181e: 49 of 49 responses equal,
34 of them successes and 15 of them the contract refusing the message. An argon2 call took about 1,150 ms,
against 208 ms in wasmi and 39 ms in Wasmer's singlepass.

`compiler/` is a small compiler to machine code, proved against the same rules as the interpreter in `runtime/`. So far
it takes instructions on integers and floats, blocks, loops, branches, calls, also by the table and of the host, a memory, globals and gas.
An argon2 call of a real contract that needs no host takes 43 to 50 ms in it. See its README.

`inside/` is a copy of it whose code runs in its host's own process, with its own proof. `engine/` is that process: it compiles a contract, runs it and
answers its host calls. Its proof rests on three assumptions about foreign functions, which its README lists.

`arm64/` is the compiler for ARM64: a model of the processor and of Linux, the encoder of the instructions, and the ARM64 `wasmc` compiler, proved end-to-end on that model for standalone functions and hosted contracts. See its README for what is tested and what is still missing.

`host/` is the process that holds the storage and answers a compiled contract's host calls. `joined/` has the theorem on the two together:
a reply that the host has is one that the contract gave, with that storage and that gas.

`signatures/` checks secp256k1, secp256r1 and Ed25519 signatures as `cosmwasm-crypto` does, and recovers the keys of the first two, proved down to the curve's group. The interpreter, the host and the engine take it as a library.

## Storage

The runtime has CosmWasm's `db_read`, `db_write` and `db_remove`. `db_read` calls the contract's `allocate` by
pushing an ordinary frame, so the interpreter still never recurses.

- `harness seq DIR` makes sequences of calls in `cosmwasm-vm`, with the storage before and after each.
- `tools/sequences.py WORK RUNNER` repeats each call in the runtime, and compares the response and every entry.
- `harness probe WORK` and `tools/chain.py WORK RUNNER` do the same for 12,023 addresses and requests, good and bad.
- `tools/refusals.py WORK RUNNER` tries what has to be refused, such as a write in a query.
- `tools/try TOOLCHAIN WORK dev|goals|prove` builds or proves the runtime in the jail.
- `tools/float_bugs.py TOOLCHAIN WORK` puts 25 bugs into its float instructions, 8 into how it counts the stack of calls 30 into its calls of the checks of signatures, 29 into those for BLS12-381 and 17 into the table of imports, one at a time, and the proof has to refuse each, but for one that is named `not refused`: no proof says that an import's names are those in the module's bytes.

WORK holds `contracts/` (from `scan.py`) and `seq.txt` (from `harness seq`). On 113 calls of 27 contracts,
all are equal.

## Iterators

`db_scan` copies the entries in the range, so later writes don't change what an iterator gives, as in `cosmwasm-vm`'s
`MockStorage`. A chain's own storage may behave differently there. The store is kept in the order of its keys.

- `harness drive WORK/drive` makes a contract that does what its message says, and 3,000 random messages with scans in
  both directions, writes and removals between steps, unknown iterators and bad orders. It prints them as `seq` does.
- `tools/iterators.py WORK/drive RUNNER` tries the limits.

Two limits are the runtime's own: a call can make 65,536 iterators, and they can hold 64 MiB
together, counting 64 bytes more for each entry. A call that goes over stops, where `cosmwasm-vm` would go on until its
gas ends. A scan pays fuel for every entry in the storage, also those out of its range.

## Chain queries and addresses

The runtime still only reads standard input and writes standard output, so it can't ask a chain. When a contract calls
`query_chain` with a request that the job has no answer to, the run ends with `query REQUEST`. The caller asks the
chain, and runs the job again with the answer. A run is deterministic, so it comes to the same request. The caller has
to answer from one fixed state of the chain, and to drop what a run that ended this way wrote. A call with n different
queries takes up to n + 1 runs, and nothing here limits n.

`addr_validate`, `addr_canonicalize` and `addr_humanize` do bech32 with the prefix that the job gives, and give the
contract the same messages as `cosmwasm-vm`'s `MockApi`. A real chain may use other messages or allow other lengths.

## Signatures

`secp256k1_verify`, `secp256k1_recover_pubkey`, `secp256r1_verify`, `secp256r1_recover_pubkey`, `ed25519_verify` and `ed25519_batch_verify` give the code or the key of [`signatures/`](signatures/README.md), at CosmWasm's price,
in the interpreter, in compiled contracts and in the engine. The proofs of both say which bytes of the contract's memory are the hash or message, the signature and the key, what the contract gets, and the gas.

A batch comes as three regions with lists of byte strings, each followed by its length. [`Sections.antt`](runtime/wasm/specs/Sections.antt) says what these are. The proof is that the bytes are
the lists that are checked, that no message is longer than 128 KiB, and that anything else ends the run. If all signatures share one message, `cosmwasm-vm` 2.3.7 hashes it once for each and takes gas for one time.
Here each further time costs 2,000 gas a byte, and the limit of 128 KiB is for each message, as in [CosmWasm's pull request 2728](https://github.com/CosmWasm/cosmwasm/pull/2728). That isn't merged, so for now this gas differs from CosmWasm's.
If it changes there, it will change here.

`harness signatures DIR FILE...` asks `cosmwasm-vm` about signatures from `tools/signatures.py` and `tools/eddsa.py` through a small contract, with some that have regions that are too long, lists that aren't any and parameters that aren't a byte. For the rules of the pull request it corrects what `cosmwasm-vm` says; a `cosmwasm-vm` with that change says the same by itself.
`tools/contracts.py --inputs signatures` repeats the calls: 10,156, of which 207 are batches, and 1,800 more with exactly the gas, 1 less, or a random limit. In the interpreter, in compiled programs with their host, and in the engine, all give the same reply and gas.
CosmWasm's own contract `crypto-verify` does too, on 1,066 queries of `tools/crypto_verify.py` (for `harness queries`) with the values of its tests, as they are and damaged, and 3,180 runs with little gas.
Of these, 270 are its checks of BLS signatures. Six of the 1,066 come to `abort`, which ends the run here.

## BLS12-381

`bls12_381_aggregate_g1` adds up points of G1 with [`signatures/`](signatures/README.md#bls12-381), at CosmWasm's price. `bls12_381_hash_to_g1`, `bls12_381_hash_to_g2` and `bls12_381_pairing_equality`
aren't computed here: their maths is left to `cosmwasm-crypto`, and only what is around them is proved. [`Curves.antt`](runtime/wasm/specs/Curves.antt) says what that is. Each reads its regions with
`cosmwasm-vm`'s limits, takes its gas, and only then looks at the hash function (9 if it isn't SHA-256) or at the shape of the points (11, 12 and 13, in that order). Then it asks for the answer
in the job, by the request that `Curves.antt` spells out. A point has to have the length of a point of its group and an answer of the pairing has to be 0, 1 or 8, or the run ends.

The job has the answers in a section of its own, which flag 64 says is there. When an answer isn't in it, the run ends with `crypto REQUEST`, as for a query: the caller asks
[`answers/`](answers), a small program around `cosmwasm-crypto` 2.3.7, and runs the job again with the answer. Each call can take a run more.

`harness bls DIR TESTDATA` asks `cosmwasm-vm` 334 questions through a small contract, from the files of `cosmwasm-crypto`'s `testdata/bls-tests` and with regions that are too long or too short,
other hash functions, points that aren't any and pairings of other shapes. In the interpreter, in compiled programs with their host and in the engine, all give the same reply and gas, also with
exactly the gas and 1 less. The tools ask `answers/` when `ANSWERS` names it.

## Gas

With prices in the job, each call of an entry point has a gas limit, and the runtime counts gas exactly as `cosmwasm-vm`
2.3.7 does. Fuel stays beside it: gas doesn't follow this runtime's own work, and argon2 does about 1.6 times as much
for the same gas as other calls.

An instruction costs 115, and one that branches or that a branch can go to 1,610. The price of plain ones waits until
the next of those, which pays for them all before it runs, so a trap between them leaves the last ones unpaid. Every
branch lands right after one that pays, so what is owed at an instruction doesn't depend on how the call got there.
`gas::price` therefore works it out once, when the module is decoded, and plain instructions do no work for gas.
`specs/Gas.antt` has the whole table. What a chain charges for storage, iterators and addresses comes with the job as
flat prices and prices for each byte, and each answer from the chain comes with its gas.

- `harness limited WORK N` repeats each call of WORK/seq.txt with just its gas, 1 less, and N random amounts below, and
  `tools/gas.py WORK RUNNER` compares: the outcome, the gas left and every entry of the storage.
- With N = 20 for the 113 calls and 3 for the 3,000 random programs, all 17,486 runs are equal. `tools/chain.py` compares
  the gas of its 12,023 addresses and requests too.

A real chain's prices don't all fit. The Cosmos SDK also charges for the first entry when an iterator is made, for one.
Nothing here has been compared with a real chain.

A branch now goes on after the `loop` or `end` that it goes to, where the vendored runtime ran that again.
WebAssembly's own tests (20,369, run with the vendored project's `tests/spec`) and 2,000 random modules against Wasmtime
agree.

## Comparing compiled contracts with the interpreter

A contract that [`wasmc`](compiler/README.md#contracts) compiled runs as a process that speaks to another one, its [`host`](host/README.md), in [these messages](compiler/HOST.md). Both are proved. All 15,136 calls that cosmwasm-vm's results were recorded for end
the same as in the interpreter, with the same replies, storage and gas.

- `tools/survey.py WASMC INTERPRETER CONTRACT..` says for each contract what it imports, how many of its functions `wasmc` compiles, and why not the others.
- `tools/contracts.py compare WORK INTERPRETER --second ...` runs the calls of `harness seq`, `drive` and `probe` in two runners, each from the same storage, and
  compares the end, the reply, the storage, the gas and the requests to the chain. It runs some again with just their gas and with 1 less.
  `--cuts N` adds N random limits of gas. What the two can't agree on for a known reason is counted apart from mismatches.
- `tools/contracts.py selftest WORK INTERPRETER` compares the interpreter with itself, and then with runners that are wrong on purpose in 18 ways.
- `tools/contracts.py time WORK INTERPRETER --second ...` times each message in both.
- `tools/rogue_host.py PROGRAM` is a host that sends short messages, bad addresses, too much gas, calls of functions that aren't there and requests without end, or goes away. It speaks the messages of `compiler/HOST.md`. With `--wasmc WASMC` it tries that on a compiled contract.

## What is proved

**Proved**, for every contract:

- No undefined behaviour and no panic, every call ends within its fuel, and the only system calls read standard
  input and write standard output.
- The store in `store.rt` is a mapping from keys to values. After `set`, the key has the new value; after `remove`, it
  has none; both leave every other key as it was; and `get` gives what the mapping holds. `specs/Storage.antt` states
  this, and `proofs/Storage.antt` and `proofs/Store.antt` prove it.
- `db_scan` makes an iterator over just the storage's entries with keys from the start on and below the end, in order.
  Each `db_next`, `db_next_key` or `db_next_value` gives the next one from the front or the back, in CosmWasm's
  encoding, moves that iterator by one and changes no other. `specs/Iterator.antt` states this.
- `region::read` gives just the bytes that a valid region describes. `region::write` changes just those bytes and the
  region's length, or nothing. `fills_holds` in `proofs/Region.antt`: the region then holds the data, unless the
  contract put the data over the region's own 12 bytes.
- `db_write` and `db_remove` change the store at the key in the contract's memory, to the value there.
- `db_read` looks up the key in the contract's memory. If it has a value, that waits for `allocate`, and the step that
  finishes the read writes the waiting value to the region that `allocate` gave.
- `query_chain` gives the contract the job's answer to the request in the contract's memory, or stops the run. It
  doesn't change the store.
- Each instruction takes just the gas that the table says for its place in the code, and no function runs before its
  instructions have those prices. The same goes for reading a region, `db_read`, `db_write`,
  `db_remove`, `query_chain`, `db_scan` and the `db_next` functions, apart from the flat 18,000 for any call of a host
  function. What a call has left never goes up, and a price that it can't pay stops it with none left.
- Integer instructions, constants, `drop`, `select`, `nop` and the instructions on locals do what the WebAssembly
  standard says, in one step of the interpreter: the values left on the stack, or a trap, and nothing else changed.
  So do loads and stores, `memory.size`, `memory.grow`, `memory.copy`, `memory.fill`, `global.get` and `global.set`.
  A step may instead stop where the stack is full or the fuel or gas is gone.
- So do all instructions on floats, bit for bit: arithmetic, `sqrt` and conversions give the exact result, rounded once to the nearest. Where the result is a NaN, the standard
  allows several, and this is always the positive one with nothing else in it, `7ff8000000000000` or `7fc00000`. `abs`, `neg`, `copysign` and
  `reinterpret` keep a NaN's other bits. `promote` and `demote` keep its sign and as much of the rest as there is room for, and make it quiet, as x86 does.
- A branch to a label keeps the values that the label takes, drops what lay under them, closes the blocks up to the
  label, and goes on where the label says. `br`, `br_if` and `br_table` choose the label that the standard says. A branch
  to the function's own label returns.
- `block`, `loop`, `if`, `else` and `end` do what the standard says: which arm runs, what the label carries, and what
  stays on the stack. So do `call`, `call_indirect` and `return`: which function runs, or which trap, its locals, and
  what the caller has when it returns. Where there are conditions, such as enough arguments on the stack, they are those
  that validation gives. The runtime doesn't validate types, so for an invalid module this can say nothing.
- In every module that `decode` accepts, each `block`, `if` and `else` has the place of its own `end`, each `loop` that of
  its start, and each `if` that of its `else`. Which blocks are open at an instruction is defined by the opcodes before it alone.
- While a contract runs, each call that is under way has one label for its body and one for each block that is open where
  it stands. Each of those goes just past that block's `end`, or for a loop to its first instruction. So a branch lands
  where the standard says. `specs/Blocks.antt` and `specs/Frames.antt` state these two.
- Calls nest only as deeply as [a rule](#how-deeply-calls-can-nest) says that depends on nothing but the module: each call takes what its function costs, a return
  gives it back, and a call that doesn't fit stops the run.
- A call with a read-only store, as for a query, never changes the store, whatever the contract does.
- Every import of a module that `decode` accepts is the host function that `host_of` in `specs/Imports.antt` gives for its two names, and its type is one that `allowed` there says yes to.
  `find` and `fits` in `host.rt` are just these two. `tools/imports_spec.py` writes the table, with each name as text beside its bytes.

`specs/Region.antt` and `specs/Database.antt` state these, and for the instructions `specs/Numerics.antt`,
`specs/Access.antt` and `specs/Machine.antt`. Those three were written by hand from the text of the standard, so they
are to be read against it. As a check, `tools/standard.py` turns 782 results of the official tests into theorems about
the integer definitions, in `proofs/Standard.antt`.

**Only tested:**

- That a function's cost is what the rule says. Both the interpreter and the compiled code take it from the decoder, so if it were wrong they would still agree.
- That `address.rt` is bech32.
- The two halves of `db_read`, `query_chain` and `db_next`, as one: no theorem follows the value through the run of `allocate` between them.
- That each call of a contract starts without iterators.
- The flat price of a host function, the prices of addresses, and that every branch
  lands right after an instruction that pays, which is what makes the price of a place that of a run.
- That the names that an import is looked up under are those in the module's bytes, and that a job's storage is read and written out correctly.
- That the limits and error cases are those of `cosmwasm-vm`, and that all other instructions do what the standard says:
  `memory.init` and `data.drop`, and filling the table. That the decoder reads each block's type right, and gives
  each function the type that its module declares.

One difference from `cosmwasm-vm` with floats is known: `f64.neg` right after an instruction that made a NaN gives `fff8000000000000` here, as the
standard asks, and `7ff8000000000000` there. Before, `0/0` differed too: it gave the processor's negative NaN here.

## How deeply calls can nest

Compiled code uses the processor's stack, which is finite. In `cosmwasm-vm` today the depth at which a contract is stopped depends on how much of that stack Wasmer's compiler happens to use, and that is another number on x86-64 than on ARM
([wasmvm #744](https://github.com/CosmWasm/wasmvm/issues/744)). Here it is a rule of its own, in `runtime/wasm/src/stack.rt`. All open calls together can have 65,536 words of 8 bytes, 512 KiB:

| an open call of | has so many words |
|---|---|
| a function of the module | 32, and 1 for each parameter and local, and 3 for each operand at the point where it has the most |
| the host | 21, also while the host has the contract's `allocate` run |
| a function through the table, besides what that function has | 3 and 1 for each parameter, and at least 11 |

The code that begins a run isn't counted. The interpreter and the compiled code stop at the same call, and this is the same on any processor. The compiled code's
frames have just these sizes, so the rule costs no time: it is the check that the code made before.

The first line is the rule of our [pull request to CosmWasm](https://github.com/CosmWasm/cosmwasm/pull/2726). The other two aren't in it yet. **This isn't what chains do now.** They allow about 7 times as many calls for a function in the middle, and
a chain would have to change to this at one height. None of the recorded calls of real contracts reached the limit. The contract of #744 stops after 377 nested calls, as with the pull request.

`tools/depth.py INTERPRETER ENGINE` makes random contracts whose functions call each other in a ring, works out by itself how many calls fit, and tries that many and one more in both. With 5,000 contracts, of 34 to 1,723 calls, both
stopped where they should each time.

A function that could never run by this rule, and one with more than 1,000 blocks open in one another, is refused when the module is decoded. The most in 63 real contracts was 178.

**Not done:** `bls12_381_aggregate_g2` and `abort`, which end the run. A failed call's
writes aren't rolled back; that is left to the caller, as it is by `cosmwasm-vm`.
