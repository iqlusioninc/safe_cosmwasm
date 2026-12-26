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
