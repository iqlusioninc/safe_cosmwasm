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

## Storage

The runtime has CosmWasm's `db_read`, `db_write` and `db_remove`. `db_read` calls the contract's `allocate` by
pushing an ordinary frame, so the interpreter still never recurses.

- `harness seq DIR` makes sequences of calls in `cosmwasm-vm`, with the storage before and after each.
- `tools/sequences.py WORK RUNNER` repeats each call in the runtime, and compares the response and every entry.
- `tools/refusals.py WORK RUNNER` tries what has to be refused, such as a write in a query.
- `tools/try TOOLCHAIN WORK dev|goals|prove` builds or proves the runtime in the jail.

WORK holds `contracts/` (from `scan.py`) and `seq.txt` (from `harness seq`). On 105 calls of 27 contracts,
94 are equal and 11 stop at a host function that isn't done yet.

**Proved**, for every contract:

- No undefined behaviour and no panic, every call ends within its fuel, and the only system calls read standard
  input and write standard output.
- The store in `store.rt` is a mapping from keys to values. After `set`, the key has the new value; after `remove`, it
  has none; both leave every other key as it was; and `get` gives what the mapping holds. `specs/Storage.antt` states
  this, and `proofs/Storage.antt` and `proofs/Store.antt` prove it.

- `region::read` gives just the bytes that a valid region describes. `region::write` changes just those bytes and the
  region's length, or nothing. `fills_holds` in `proofs/Region.antt`: the region then holds the data, unless the
  contract put the data over the region's own 12 bytes.
- `db_write` and `db_remove` change the store at the key in the contract's memory, to the value there.
- `db_read` looks up the key in the contract's memory. If it has a value, that waits for `allocate`, and the step that
  finishes the read writes the waiting value to the region that `allocate` gave.
- A call with a read-only store, as for a query, never changes the store, whatever the contract does.

`specs/Region.antt` and `specs/Database.antt` state these.

**Only tested:**

- The two halves of `db_read` as one: no theorem follows the value through the run of `allocate` between them.
- That an import's name reaches the right host function, and that a job's storage is read and written out correctly.
- That the limits and error cases are those of `cosmwasm-vm`, and that instructions compute the right values.

**Not done:** chain queries (8 of the 11 calls that stop), iterators (the other 3), cryptography, `addr_canonicalize`, `addr_humanize` and `abort`, which end the
run. `addr_validate` accepts every address. Fuel isn't CosmWasm's gas. A failed call's writes aren't rolled back;
that is left to the caller, as it is by `cosmwasm-vm`.
