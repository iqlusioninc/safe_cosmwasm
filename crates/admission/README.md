# cw-admission

Whether a CosmWasm module may be stored on a chain that runs contracts with `wasmc`. It checks the rules of cosmwasm-vm 2.3.7, and then that the
compiled engine can run the module.

**None of this is proved.** It is ordinary Rust, compared with cosmwasm-vm by tests. The proofs in this repository say nothing about it, and nothing
that they claim may rest on it. `unsafe` is forbidden.

- `admit(wasm, limits)` is for a new module, and does what `store_code` with `checked` does. `Limits::osmosis_v33()` matches Osmosis v33 (`max_size = Some(3 MiB)`, unlimited locals, and `"osmosis"` capability).
- `describe(wasm)` is for a module that the chain took before, and does what `store_code` without `checked` does: it skips the limits.
- `shim(wasm)` (deprecated; kept for legacy `wasmc` builds before native `ABORT = 30`) puts a function of the module's own in front of each signature function it imports, see `src/shim.rs`.

`admit` doesn't start `wasmc`. Whoever stores a module still has to compile its entry points, and refuse it if that fails.

## The order

The first rule that a module breaks gives the reason, as in cosmwasm-vm.

| Reason | Code | Rule |
|---|---|---|
| `TooLarge` | 1 | at most 819,200 bytes (wasmd's limit) |
| `Invalid` | 2 | it can be read, and `cw_migrate_version` is a number |
| `Table` | 3 | at most one table, with a maximum of 2500 or less |
| `Memory` | 4 | exactly one memory, at most 512 pages at first, without a maximum |
| `InterfaceVersion` | 5 | exactly one export `interface_version_*`, and it is `interface_version_8` |
| `Exports` | 6 | `allocate` and `deallocate` |
| `Imports` | 7 | at most 100, all functions, all known |
| `Capabilities` | 8 | the chain has each `requires_*` |
| `Functions` | 9 | 20,000 functions, 100 parameters and 1 result each, 10,000 parameters in all, 100 locals each, 10,000 in all |
| `Invalid` | 2 | the bodies are valid, with cosmwasm-vm's features |
| `Feature` | 10 | the gatekeeper knows each instruction |
| `Engine` | 11 | the compiled engine can run it |
| `Compile` | 12 | never given here; it is for whoever starts `wasmc` |

Bodies are checked late because cosmwasm-vm does so: a module with a bad body and no version is refused for the version. A newer feature in a new
module is `Invalid`, since validation comes before the gatekeeper. Only `describe` gives `Feature`.

## Where the verdicts differ

### cosmwasm-vm takes it, and `admit` refuses it with `Engine`

The engine can't do these:

- a start function;
- an import whose type isn't the chain's (cosmwasm-vm stores it, and every start of the contract fails);
- more than 8190 globals;
- a branch that can be reached and carries more than one value, which only a loop with several parameters can have;
- a function whose parameters, locals and deepest stack, and one more, are over 65,556 words (`wasm::stack::STACK_WORDS`);
- data or table functions outside the first memory or table (cosmwasm-vm stores it, and every start fails);
- `allocate`, `deallocate` or an entry point that is an import, or takes more than 3 arguments.

Only for a module stored without the checks: more than 512 pages at first, a table of more than 2^20 places or a called one of more than 100,000,
several results, more than 2^26 bytes, a missing `allocate` or `deallocate`, and memory 0 written as a numbered memory.

These it could do, but a small module could stop every node, so they are **limits of this crate's own**. Their values are a choice to be reviewed:

| Limit | Value | Largest real contract | Without it |
|---|---|---|---|
| places of the table × types called through it | 100,000 | 11,141 (Osmosis mainnet, 1,760 contracts) | 4000 types and 2500 places, 38 KB: 11.4 s, 5 GB of memory, a program of 589 MB |
| types × instructions | 250,000,000 | 41,268,992 (Osmosis mainnet) | 100,000 types and 100,000 instructions: 8.8 s |
| words of a frame × instructions, summed over functions | 500,000,000 | 35,824,155 (Osmosis mainnet) | 400,000 words and instructions: 134 s |
| branches of a `br_table` | 1,024 | 395 (Osmosis mainnet) | see below |

A `br_table` compares its index with each number in turn, for the gas of one branch. A loop with 10^9 gas took 0.01 s with no branches, 0.47 s with 2500,
97 s with 100,000, and was stopped after 300 s with 800,000. `call_indirect` does the same with the table: 0.34 s with 2500 places. Its places are
already limited to 2500 for new modules, but **not for one that `describe` takes**.

### cosmwasm-vm refuses it, and `wasmc` or the interpreter takes it

`admit` refuses all of these, as cosmwasm-vm does. They matter only if somebody gives
`wasmc` a module without asking here first. Of 87 such modules made by hand, `wasmc` compiled 49 whole:

- every limit of the chain: tables over 2500 or without a maximum, a memory with a maximum or none, 101 imports, 20,001 functions, and the limits of
  parameters, results of a type that nothing uses, locals and bytes;
- any interface version, or none, and any capability;
- a missing `allocate` or `deallocate`. The host then has nothing to call;
- a `cw_migrate_version` that isn't a number;
- newer features: `memory.copy`, `memory.fill`, `select` with a type, passive and declared segments, a global that takes the value of another;
- **invalid modules**: a body that gives an `i64` for an `i32`, and two exports of one name. `wasmc` checks heights of the stack and not types.

It compiled 3 more without the function in question, and said nothing: two results, `memory.init`, and a body that takes what isn't on the stack. A
program that comes to such a function exits with status 5. It refused the other 35.

`wasmc` also takes a start function without a word and doesn't run it, and takes any type for `abort` and the signature functions. `admit` refuses
both.

## Tests

```sh
cargo test -p cw-admission
CW_CONTRACTS=folder/with/contracts CW_WASMC=path/to/wasmc cargo test --release -p cw-admission -- --include-ignored --nocapture
```

The tests that need the contracts or `wasmc` are ignored without the second line. `wasmc` runs in an empty root and without a network, through `unshare`.

The verdict and its kind are compared with `check_wasm` and then `compile_module` of cosmwasm-vm 2.3.7 itself, and `describe` with `compile_module`
alone. For an invalid module the words of wasmparser have to be the same too. Last results:

- 144 modules made by hand, at and just past each limit, 45 pairs of broken rules, and 127 modules for `Engine`: no difference but `Engine` itself.
- 62 real contracts: 44 taken, 2 too large, 15 with a wrong interface version, 1 with a capability that the chain lacks. The same with any size, where
  46 are taken. As modules that the chain took before, 54 are taken; `corrupted` is invalid, and the 7 oldest (`escrow_0.7`, `hackatom_0.7` to
  `0.12`) have imports that cosmwasm-vm 2.3.7 doesn't give either.
- 6200 contracts with one or two changes, the same in each run: no difference. 943 are taken, 456 only by cosmwasm-vm, 4801 by neither, 3267 of them
  invalid.
- `wasmc` compiles all 500 programs of the 54 contracts (each entry point, with and without the shim), 2054
  functions of them by themselves, about 40 each, and one entry point of each of the 465 taken of the first 3100 changed contracts that have any.
- `wasmc` compiles by themselves the first and last 10 functions of each handmade module that is taken.

Not covered: `wasmc` leaves a function out without saying so. That the rules here find every such function was checked only for the functions above.
The changed contracts were compiled from one entry point, and their functions weren't compiled one by one. Nothing here runs a contract.
