# The compiled contract and its host together

A compiled contract runs as a process, and its host as another. `../compiler` proves what the program does for any messages from a host,
and `../host` what the host does for any messages from a program. The theorem here, `together` in `proofs/Whole.antt`, puts the two together.

## What it says

Take any run of a program that `wasmc` compiled and any run of the host, joined by a socket pair. Then nothing was said at all, or one of these holds:

- **The host has a reply.** Then the contract gave that reply, and the storage and the gas left are as the contract left them.
- **The host has no reply, and the program says that the contract failed.** Then the contract did fail so, and the storage has what the contract wrote until then.
- **The host has no reply, and the program says that it was cut off:** one of the two was gone, or was refused what it asked for.

"The contract gave" and "the contract failed" are said by `specs/Contract.antt`. It has the rules for a whole call of a contract: the regions for
the arguments, the entry point, the host functions, and the reply. There are no messages, sockets or processes in it.
`specs/Together.antt` has the statement itself.

## What it takes for granted

- **The socket pair.** Each side gets what the other one sent, in that order, and the last of it may be missing (`Socket_pair`). This is assumed of Linux.
- **The beginning.** The memory is whole pages within its limit, the gas fits 64 bits, and the contract's imports are the interpreter's host functions.
- What the two theorems take for granted: Rattle's models of the processor and of Linux, AnTT's checker, and our rules for WebAssembly, which we wrote by hand.

## What it doesn't say

- That the session the host begins with is that of the job it reads, or that what it writes at the end says how the run ended. This is only tested.
- That the program was compiled from the module and for the entry point in the host's job. The launcher has to see to that.
- That a run has to go on. The host's theorem lets it end a run at any time, as a trap or as out of gas, so a host that ended every run would do. That it ends only the runs that the interpreter ends is tested.
- That the interpreter in `../runtime` comes to the same over a whole run. The two are proved against the same rules instruction by instruction, and compared over whole runs by tests.
- What isn't supported: `ed25519_batch_verify`, `bls12_381_*` and `abort`, imports with more than 4 arguments, and start functions.

## Check it

    try TOOLCHAIN WORK
    den1-heavy python3 ../tools/joined_bugs.py TOOLCHAIN WORK

WORK is a folder where `../compiler/try` did `logic` and `library`. `try` ends with `joined: proved`. It takes the contracts of the two crates as they are:
that these hold is for `../compiler/try` and `../host/try` to prove.

`joined_bugs.py` puts 46 errors one at a time into the rules for a contract, the statement, and what the other two theorems give. The proof has to refuse each.
`den1-heavy` is our queue for heavy commands. Leave it out elsewhere.
