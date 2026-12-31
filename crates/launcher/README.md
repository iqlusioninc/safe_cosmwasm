# cw-launcher

Runs CosmWasm contracts for a chain's node: it keeps code by its hash, has `wasmc` compile it once, and runs each message with the compiled
program and the host as two processes.

**Nothing in this crate is proved.** The compiler (`trial/compiler`) and the host (`trial/host`) are, each for itself. This crate decides what
they are given, passes their messages on, answers what the host can't, and reads the result. A mistake here gives a wrong outcome, whatever is
proved of the other two. So what is said of this crate below rests on tests alone.

## Use

```text
let engine = Engine::open(Config::new((wasmc, wasmc_sha256), (host, host_sha256), cw_jail, cache_folder))?;
let code = engine.store(&wasm, false)?.code;
let job = Job { code, entry: Entry::Execute, args: vec![env, info, message], gas_limit, prefix_len };
match engine.run(&job, &mut chain)? {
    Outcome::Ok { reply, changes, gas, .. } => { /* the same on every node */ }
    Outcome::Failed { error, gas, .. } => { /* this too */ }
}
```

`chain` implements `Chain`: single keys, ranges, contract queries and addresses. Nothing is written to it. The writes are in `changes`.

An `Err(Fault)` means that *this node* couldn't tell: a process died, hung or talked nonsense, the machine refused something, or the client
went away. **A node must never commit a fault as a failed transaction.** It has to run the message again, or halt.

`cw-launcher SETTINGS SOCKET` serves the same on a Unix socket, and `Client` speaks to it. The socket's folder must belong to this user with mode
0700, since whoever reaches the socket can use it. A contract's query that runs another contract needs a second connection. It doesn't need a
second turn: a message gives its turn (`at_once`) back while the chain answers. The settings are lines `name = value`:

```text
wasmc = /opt/cw/wasmc
wasmc_sha256 = ...
host = /opt/cw/host
host_sha256 = ...
jail = /opt/cw/cw-jail
cache = /var/lib/cw/cache
# These have defaults. `Config` describes them and the others.
at_once = 4
run_time = 60
price.read_flat = 140000000
no_empty_key = 1
```

`no_empty_key` is on by default, as for wasmd: the SDK's stores panic when a key without bytes is written, so the message fails there at once, and
that write costs nothing. cosmwasm-vm's mock storage takes such keys.

If the gas ran out at a storage access, `RunError::OutOfGas` comes with a `LastAccess`: the price in the pieces in which the SDK charges it. A client
needs that to leave the chain's own gas meter as wasmvm does, when the meter runs out within the access.

Signature functions and the checks of new code are in `cw-signatures` and `cw-admission`. This crate only has the traits for them (`parts`),
so that it can be built and tested without them. `joined/` puts them in, and has the program to install. Without them, `store(wasm, true)` and a
contract's call of a signature function give a fault.

## How a message runs

The host needs all of the storage that the contract reads before it starts. The launcher finds out what that is:

1. If this entry point ran before, the host gets what the earlier runs read (a *hint*, at most 256 keys and 16 ranges).
2. If the run then reads something else, that run is dropped. A *scouting run* follows, in which the launcher answers the program itself, from
   the chain. Its result is dropped too. Only what it read is kept.
3. The host runs with exactly that. If something is still missing, the chain gave different answers to the same question: `Fault::Unstable`.

So the reply, the gas and the writes always come from a run with the proved host. While it passes messages on, the launcher works out the
gas of each storage call and all changes a second time. If the host's gas or its final storage differs, that is a fault.

The launcher itself answers `query_chain`, the three address functions, the signature functions and `abort`. The host never sees them. Queries
and addresses are asked once per message and the answers reused in later runs. `abort` and the signature functions all come as the same message
number 12. If a contract imports only one of them, that tells which. If it imports several, a copy of the module with a shim from `cw-admission`
is compiled. The shim costs gas, which the launcher takes off the price of the call. The shim's last 1,610 come after the call, so they are
given back only if the call returns.

A program that traps doesn't say how much gas it had. The launcher searches for the least limit with which the program still traps. That is
the same number, but takes about 40 runs, so **a trap costs far more time than its gas pays for**. See `Counts::searches`.

## The processes

`cw-jail` starts each process with its own user, network and process namespaces, an empty root folder, no new privileges, and limits on
memory, processor time, files and processes. The process has its end of one socket pair, and the host also one for its job and output. The far
ends are closed in it. SIGPIPE is ignored. Each run also has a time limit, which stands still while the chain answers.

Linux must allow user namespaces without privileges. A process has no filter for system calls: the programs come from the proved compiler, and
the host is proved, but `wasmc` reads untrusted input. A filter is still to do.

## The cache

`code/HASH.wasm` holds the code and `program/ENGINE/KEY` the programs. `ENGINE` covers the hashes of both binaries, the shim's version and the page limit, and
`KEY` the compiler, the code, the shim and the entry point. Each program file starts with a hash of its key and its content. A file that is
damaged, cut or swapped is compiled again. Damaged code can't be made again and gives a fault until it is stored again. What runs is a private copy
in `live/`, made after the check. Nothing is ever deleted from `code/` or `program/`.

The hashes find damage, not an attacker: whoever can write to the folder can also write matching hashes.

## Where it differs from cosmwasm-vm 2.3.7

- The words of an error are different. Only the kind of `RunError` should reach the chain.
- `RunError::StackFull` comes at another depth than wasmer's stack overflow.
- cosmwasm-vm allows two nested calls into the contract (`MAX_CALL_DEPTH`). The proved host has no such limit, so the launcher enforces it.
- `max_pages` has to be 512, because `wasmc` builds that into each program and the host doesn't limit it.
- The host holds at most 64 MiB of entries for iterators and 65,536 iterators. A run over that is refused.

## Where the time goes

`examples/measure.rs`, 300 calls one after the other with 8 ms between them, on a shared machine with 32 processors. The first three numbers are medians in
milliseconds for whole calls; the rest are for `cw20_base` `execute` (a transfer).

| | transfer | balance query |
|---|---|---|
| as it is | 4.7 | 2.1 |
| no processes that wait | 9.2 | 7.9 |
| the host reads the whole contract | 14.3 | 13.8 |
| nothing known of the contract yet (two runs) | 4.4 | 3.4 |
| none of these savings, nothing known | 24.2 | 23.2 |

The same transfer took 3.2 and 3.5 ms in earlier runs of the same program, so differences of a millisecond mean nothing.

In a transfer as it is, the launcher waits 65 times: 1.8 ms for the program and 1.3 ms for the host, most of which is waking up the other process. About
0.3 ms goes by before both have begun, and 0.8 ms until both have ended. Starting takes no time, because processes wait already.

The savings, none of which changes proved code:

- Two hosts and up to 16 programs wait for work. Starting one costs about 5 ms (`unshare`, `chroot` and two `exec`).
- `cw-jail` does alone what a shell and `unshare` did.
- The host gets a small module with only the exported functions that it looks up, and no code. `whole_module = true` gives it the contract.
- Hints avoid the scouting run, and are left aside for an entry point where they weren't enough lately.
- Another thread takes ended processes down.

Keeping all processes of a run on one processor made each wait shorter only on a processor that was already busy, and made whole calls no faster. So that isn't here.

What is left is the conversation itself. Less of it needs changes to the proved protocol, such as taking a region and its bytes in one message.

## Tests

`cargo test -p cw-launcher` runs the unit tests. The others need the binaries and recorded calls of `trial/`; `tests/common/mod.rs` says which:

```text
CW_TRIAL=/folder cargo test --release -p cw-launcher -- --include-ignored --test-threads 1
```

- `recorded.rs`: 113 calls of 27 real contracts and 3,000 random programs of storage and iterators, each as `trial/harness` recorded it in
  cosmwasm-vm 2.3.7: reply, storage, requests to the chain, and gas, with and without hints. 452 calls with little gas. 12,023 addresses and
  requests. 270 messages to all contracts compared with the proved interpreter, with the gas of traps.
- `faults.rs`: 16 programs and 13 hosts that die, hang or talk nonsense, killed processes, a chain that lies, 7 kinds of damage to the cache, and
  programs of another compiler.
- `daemon.rs`: the recorded calls over the socket, queries inside queries, clients that leave or break the rules, and the installed program.

`joined/tests/against_vm.rs` runs the launcher with all its parts side by side with cosmwasm-vm 2.3.7: 38 calls of all 14 entry points for each contract
that cosmwasm-vm takes, all signature functions and `abort`, and 26 contracts that do odd things. Each call also runs with just enough gas, with one less, and
with some limits below.
