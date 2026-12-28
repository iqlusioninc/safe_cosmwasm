# The host of a compiled contract

`wasmc` compiles a contract to a Linux program that does nothing but compute and talk over a socket. This program is the other side: it holds the storage, the answers of the chain, the iterators and the gas limit, and answers the contract's host calls with the interpreter's own code. The messages are those of [HOST.md](../compiler/HOST.md), and `Messages.antt` there defines them.

    try TOOLCHAIN WORK prove        # proves the interpreter's crate as a library (once), then the host: WORK/out/host

## How to start it

The launcher makes a socket pair (`AF_UNIX`, `SOCK_STREAM`), and starts two processes, each in its own empty root and namespaces, without a network.

| descriptor of the host | what it is |
|---|---|
| 0 | the job, up to the end of the file. The host reads all of it before it says anything |
| 1 | the outcome, written once the run is over |
| 3 | its end of the socket pair. It uses `read` and `sendmsg` (with `MSG_NOSIGNAL`) on it, and no other system call but `write` on 1 and what memory takes |

- **The launcher has to close its own copies of both ends**, and neither process may have the other's. Otherwise the host doesn't see that the program has ended, and waits for ever.
- **The host has no clock.** A program that computes for ever, or stops in the middle of a message, keeps it waiting. The launcher needs a time limit for both.
- The compiled program begins with some gas of its own. The smaller of that and the job's limit holds. A contract's program from `wasmc` has the most there can be, so it is the job's.
- Start the compiled program with SIGPIPE ignored. Otherwise a write to a host that is gone ends it by that signal, and not with status 6. Its theorem assumes that no signal comes.
- The host exits with 0, or with 1 if a call on descriptor 0 or 1 failed. The outcome is in the output, not in the status.
- If the job has nothing to run (no module, no such function, no call), the host never uses the socket and exits. The program then finds its socket closed, and exits with 6.

### The job

It is the interpreter's (`job.rt` describes it: `WJOB`, the module, the limits and flags, the storage, the prefix, the answers, the prices, the calls), and so the same bytes can go to either. The host needs the module only for its exports: whether it has `allocate`, `deallocate` and the entry point, with which types. The launcher has to make sure that the program was compiled from this module and with this entry point, as the host can't tell. Of the calls it does:

- one of kind 4, an entry point with its arguments, at most three of them, as a message has room for three;
- kind 3, writing out the storage, before and after it.

Anything else gives `error: bad job`. A module with a start function gives `module: error: a start function`.

### The output

It is the interpreter's too: `module: ok`, then

| line | what happened | the program exits with |
|---|---|---|
| `ok HEX` | the reply | 0 |
| `trap: ...` | the host ended the run, with the interpreter's words | 2, or 3 after `trap: out of gas` |
| `ended` | the program ended by itself | 2 a trap, 3 out of gas, 4 its stack is full, 6 the messages or its socket were wrong |
| `error: the program broke the rules` | the host understood a message, but it can't be right | 6 |

then `gas N` if the job has gas limits, then the storage and so on. After a query without an answer, `gas N` and `query HEX` are the last lines, as in the interpreter: run it again with the answer. A hash to G1 or G2 or a pairing without its answer ends the same way, with `crypto HEX`.

In compiled code, if the contract hasn't yet shown the host the region for a sum of points of G1, the host may add the points up twice.

After `ended`, `gas N` is there only if the host was waiting for a part of the memory, as then it knows what was left. Otherwise only the program knew. After `error: the program broke the rules` there is no `gas` line. The storage is written out after every ending; as in the interpreter, it holds what was written before the end, and the caller decides whether that counts.

## What it does

`talk::next` takes a session and a message, and gives the next state, the bytes to send, and how many bytes come next. It does no input or output. A host function looks at the parts of the memory that have come so far. If one is missing, the host sends a `take`, keeps the part, and does the function again from the start with the gas it had then. Nothing has changed before all parts are there.

- **A region with no data** is checked by a `take` of the byte before its end. A range of 0 bytes has no answer, so the host couldn't tell that it was bad.
- **`deallocate` is function 2.** HOST.md names only 0, `allocate`, and 1, the entry point, but the interpreter frees the reply's region after it has read it, and that costs gas and can trap.

### Limits

| limit | what happens |
|---|---|
| 32 messages for each unit of the job's fuel, and 32 more | `trap: out of fuel` |
| 2,000 calls that wait for `allocate`, which is more than a contract's stack has room for, and 256 MiB of values in them | `trap: call stack exhausted` |
| 256 MiB of keys and values written in a run, counting 64 bytes more for each write | `trap: refused by the host` |
| those of the interpreter: keys, values, requests, iterators, the reply | as there |

The interpreter's fuel has no counterpart in a compiled program. The host gives the interpreter's functions 2^64 - 1 units in each call, which none can use up with data that fits in memory. So a run that ends for lack of fuel in the interpreter may go on here. The first three limits are the host's own. At the chain's prices gas should end a run long before them.

## What is proved

No proof uses an axiom beyond Rattle's own.

**Every system call** (`proofs/Guarantee.antt`), whatever the program sends: the host only reads descriptor 0 up to its end, then reads and sends on 3 and writes on 1. It never panics. It exits with 0 unless a call on 0 or 1 failed. What came on 3 and what went out on it are those of one run of `next`, message by message, or both are empty (`Conversation` in `specs/Talk.antt`). If the program ends early, the last message may have come or gone in part.

**One message** (`Next` in `specs/Talk.antt`): what the host does with it, for each of the program's messages in each state. The number of messages left goes down with every one, and at 0 the run ends. What it sends is always whole messages. In a query the storage stays as it is.

**A whole host call** (`host_call` in `proofs/Whole.antt`): if the program answers every `take` from a memory `m`, then after the last answer either the run has ended with the storage as it was, or `Does` holds: the result, gas, storage and iterators are those of the interpreter's contract for that function on `m`, and the host sends that result. `gives_region` says the same of the messages after `allocate` returns: applied to the memory then, they leave the value in the region that it gave.

A whole run is proved too: `Whole_run` in `specs/Talk.antt` says how the host goes from step to step for any messages. [`../joined`](../joined/README.md) puts it together with the theorem on the compiled program.

**One turn of a host in the contract's own process** (`Turn` in `specs/Turn.antt`): `turn.rt` takes the six words that code from [`../inside`](../inside/README.md) asks with, does the steps of `Next`, and reads and writes the contract's memory itself. What it reads
is what the memory has at that place, and each `put` is written where it says and nowhere else. A part that isn't in the memory ends the run. It always ends and never panics. **Nothing calls `turn` yet**: this program doesn't use it, and the host in one process that will isn't written in Rattle yet.

**Not proved**, and only tested:

- `start.rt`, which reads the job and writes the outcome, is proved to end and not to panic. No theorem says that the session it makes is that of the job, or that the output says how the run ended.
- An ending isn't shown to be the interpreter's. If the host ends a run, the theorem only says that the storage stays. That the interpreter ends there too, with the same words and gas, is tested. A host that wrongly ended every run would still be proved, and `host_bugs.py` shows it with one such bug.
- What the address functions answer has no contract in the interpreter either, but for the gas, the region and the length.
- `debug`, `print` and the input's functions have only what `Does` says of them.

## Tests

    python3 ../tools/host.py WORK HOST INTERPRETER [N]
    den1-heavy python3 ../tools/host_bugs.py TOOLCHAIN WORK [PATTERN] [K/N] [WORKERS]

`host.py` runs jobs in the interpreter and in the host, with `program.py` as the compiled program: a small interpreter in Python that counts gas and sends the messages. Outcome, gas and storage have to be the same, with all the gas, exactly enough, one less, and limits at each host call. Then it breaks the rules in about 30 ways, and sends random messages. `host_bugs.py` puts one bug at a time into the host, and the proof has to refuse it, but for the one named `not refused`. It tries 4 at once, and K/N takes only a part of them. `den1-heavy` is our queue for heavy commands. Leave it out elsewhere.
