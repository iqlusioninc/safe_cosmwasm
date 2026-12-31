# engine: wasmd's WasmEngine on the compiled contracts

**Nothing in this package is proved.** It is ordinary Go, and so are the launcher's daemon and what sits between them. The proofs of this
repository are about the compiler and the host (`trial/compiler`, `trial/host`), each for itself. What is said below rests on tests.

The package implements the interface `WasmEngine` of wasmd (`x/wasm/types/wasmer_engine.go`) without cgo. It talks to the daemon of
`crates/launcher` over a Unix socket, answers its questions from the chain's state, and applies the changes of a message that succeeded.

## Versions

- wasmd **v0.60.11** and wasmvm **v2.3.7**, which uses cosmwasm-vm 2.3.7. That is the version whose gas the compiler and the host reproduce.
- This is the newest release of the 2.x line, not the newest release of all: that is wasmd v0.80.0 with wasmvm v3.0.10. Its interface has four
  more entry points (`IBC2Packet...`), for which the launcher has nothing.
- `go get github.com/CosmWasm/wasmd@latest` gives v1.0.0, a tag of 2019. Name the version.

## Use

```go
e, err := engine.New(engine.Config{
	Socket:   "/run/cw/socket",
	CodeDir:  "/var/lib/node/wasm-code",
	StoreKey: func() storetypes.StoreKey { return app.GetKey(wasmtypes.StoreKey) },
	OnFault:  engine.Halt,
})
wasmOpts = append(wasmOpts, wasmkeeper.WithWasmEngine(e))
```

**Faults.** A fault is what only this node has: the launcher is gone, a process hangs, the prices don't fit. If wasmd got an error for it, the
message would count as failed here and maybe not elsewhere, and the chain would split. A panic doesn't help either, as the SDK turns it into
a failed transaction. So `OnFault` must stop the process if the outcome would be committed. `Halt` does that. It is tried again a few times before
that, and code that the launcher has lost is given to it again.

**Storage and gas.** wasmd gives an engine a store that charges for each access, and a gas meter that can only be read. The launcher reads
ahead, reads everything twice and prices by itself, so the engine must read without charging, and charge once at the end. It gets both
from wasmd's `QueryHandler`, whose field `Ctx` is the message's context: the raw store with `StoreKey`, and the meter. So it works
only with wasmd's own `QueryHandler`, whose caller is the contract. Anything else is a fault. A store key that is wrapped, or a tracing
store in between, isn't tested.

The launcher has a copy of the chain's prices for the storage and of the gas multiplier. The engine checks its own copy (`GasConfig`,
`GasMultiplier`) against the context at every message, but the protocol has no way to ask the launcher for its copy. `EngineHash` should be set, if the
launcher's hash covers its prices.

## What isn't supported

| Method | What it does |
|---|---|
| `SimulateStoreCode` | `ErrUnsupported`. The launcher can't check code without keeping it. **So the gas of a transaction that stores code can't be estimated on this node.** |
| `GetMetrics`, `GetPinnedMetrics` | `ErrUnsupported`. The protocol has no numbers of the cache. |
| `Pin`, `SyncPinnedCodes` | Only check that the code is there. Nothing is kept in memory for it. wasmd charges less gas for pinned code all the same, as on other nodes. |
| `Unpin` | Does nothing. |
| `GetCode`, `AnalyzeCode` | Work, but from the engine's own `CodeDir`, as the protocol has no question for them. |

All other methods of the interface work: `StoreCode`, `StoreCodeUnchecked`, `Instantiate`, `Execute`, `Query`, `Migrate`, `MigrateWithInfo`, `Sudo`,
`Reply`, `IBCChannelOpen`, `IBCChannelConnect`, `IBCChannelClose`, `IBCPacketReceive`, `IBCPacketAck`, `IBCPacketTimeout`, `IBCSourceCallback`,
`IBCDestinationCallback` and `Cleanup`.

## Known differences from libwasmvm

Each of these could split a chain on which some nodes run this engine, or stop this node. The tests show 1, 2, 3 and 5; the others follow from the code.

1. **Code of old chains stops the node.** Contracts for CosmWasm 0.7 to 0.12 import functions that no longer exist. libwasmvm keeps such code
   (`StoreCodeUnchecked`), analyzes it, and lets every message to it fail with 0 gas. The launcher refuses the code, so a message to such a contract is a
   fault here, and so are its analysis when somebody migrates away from it, and the import of a genesis or snapshot that has it. On a chain with
   such a contract, **anybody can stop a node that runs this engine**. This is so for 7 of the 62 contracts in the tests.
2. **Size.** The launcher takes code up to 800 KiB, wasmd's default for `MsgStoreCode`. libwasmvm itself has no such limit. A chain that has
   raised it has to raise the launcher's.
3. **IBC messages that run out of gas.** wasmd passes them a gas meter that isn't multiplied, so libwasmvm counts 1 CosmWasm gas for 1 SDK gas of
   storage, and the launcher counts 140,000. Both run out of gas for the transaction, but `GasUsed` may differ, and that is part of the block's
   result. In the tests this happened in 1 of 343 such calls.
4. **Failed messages.** libwasmvm leaves what a contract wrote before it failed in the store that wasmd passed. This engine writes nothing. wasmd
   drops those writes itself, except where a native module calls a contract without a cached context and goes on after the error.
5. **Words of errors.** They are different, and an out-of-gas in a host function has the type `OutOfGasError` here, but not in libwasmvm. wasmd asks for
   the type nowhere, and replaces the words before a contract sees them. They are in the transaction's log, which nodes don't agree on.
6. **Deep recursion.** A contract that fills its stack fails at another depth than with wasmer (see the launcher's README).
7. **Other chains' own code.** An app that wraps wasmd's `QueryHandler`, or gives a contract another store than its own, gets faults here.


## Tests

They run libwasmvm and this package with a real daemon in the same process, so they need cgo. The package doesn't.

```
CW_LAUNCHER=/folder/cw-launcher-joined CW_TRIAL=/folder go test .
```

`CW_LAUNCHER` is the launcher with admission and signatures (`crates/launcher/joined`), with `cw-jail` beside it. `CW_TRIAL` is the folder of
the launcher's tests. Without them the tests are skipped, or fail if `CW_REQUIRE` is set.

In all of them both engines get the same message on the same state, and the tests compare the response, whether it failed and in which way,
the gas that the engine reports, the SDK's gas meter, and the storage if the contract came to its end.

| Test | What | Different |
|---|---|---|
| `TestRecordedMessages` | 113 recorded messages to 27 contracts, each also with little gas: 1,130 calls | 0 |
| `TestStoragePrograms` | 3,000 random programs of reads, writes and iterators, 300 of them also with little gas: 5,400 calls | 0 |
| `TestEveryEntryPoint` | all 14 entry points of the 54 contracts that both take: 15,606 calls. Also `GetCode` and `AnalyzeCode` | 0 |
| `TestIBCWithLittleGas` | 416 IBC messages with little gas | 1, as said above |
| `TestKeeper...` | wasmd's keeper with each engine: tokens, migrations, submessages, replies, queries of queries, custom queries with odd errors, pinned code, an IBC channel. 1,504 steps, with events, balances and the whole wasm store | 0 |
| `TestAppHashes` | wasmd's own app with each engine: 76 blocks with 208 signed transactions, 82 of which fail. The app hash, and code, data, gas and events of each transaction | 0 |
| `TestFaults`, `TestNestedFault`, `TestAppFault` | the launcher is killed, started again, loses its cache; code that isn't there; other prices | |
| `TestUnsupported`, `TestAtOnce`, `TestKeeperRefusedCode` | the methods above, 6 goroutines at once, code that is refused | |

The gas part needs two things that the launcher got for this package: the details of the access at which the gas ran out (without them 368 of
the 15,606 calls differ), and `no_empty_key`. An older launcher runs, but isn't right.

Not tested: a real network or state sync, wasmd's own test suite with this engine, other gas prices than the default ones, chains with their own
bindings, and Apple or ARM machines.

