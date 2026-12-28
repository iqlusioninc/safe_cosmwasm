# Checking signatures

`secp256k1_verify`, `secp256k1_recover_pubkey`, `secp256r1_verify` and `secp256r1_recover_pubkey` as `cosmwasm-crypto` 2.3.7 has them, proved from the bytes of a contract's call to
the group of the curve. No engine here calls them yet: in the interpreter and in compiled contracts a call of any of them still ends the run.

## What is proved

There are two proofs. They meet in [`specs/Algorithm.antt`](specs/Algorithm.antt) and [`specs/Recovery.antt`](specs/Recovery.antt), which say on plain numbers what is computed.

1. **The program** (`src/`, `proofs/`): for any hash, signature and key, of any lengths, `ecdsa::verify` gives the code that `verdict` in
   [`specs/Verify.antt`](specs/Verify.antt) says, with the numbers of secp256k1 or secp256r1, and `ecdsa::recover` the key or code that `recovery` says. They end, don't panic and have no undefined behaviour. This is Rattle's proof about the
   machine code, and it adds no axiom.
2. **The algorithm** (`curves/`): `accepts` is true just if hash/s · G + r/s · Q is a point other than zero whose x is r modulo the group's order. The points, their sum and the
   divisions are those of AnTT's port of Mathlib. `on_curve` is Mathlib's equation of the curve. For a key of 33 bytes, `root` and `with_parity` find the one point with that x and
   parity, or there is none. Both orders are shown to be prime, by certificates, and so is that G has the group's order.
   See `secp256k1_accepts`, `equation`, `secp256k1_no_key`, `secp256k1_the_key`, `secp256k1_generator` and the same names with `secp256r1` in [`curves/src/Ecdsa.antt`](curves/src/Ecdsa.antt).
   For recovery, x is r, or r plus the order for secp256r1's parameters 2 and 3. The point R with that x and the asked parity is the only one, or there is none, and the result is the coordinates of -hash/r · G + s/r · R, or none if that is zero:
   `secp256k1_recovers_some`, `secp256k1_recovers_none`, `secp256k1_the_nonce`, `secp256k1_not_on_curve` and their `secp256r1` forms in [`curves/src/Recovered.antt`](curves/src/Recovered.antt).
   Both curves have no point with y = 0, which the parity needs. For secp256r1 [`curves/src/FlatR1.antt`](curves/src/FlatR1.antt) computes that x³ + a x + b has no root.
   This proof rests on two axioms of that library, `Prim.Axiom.lem` (excluded middle) and `coded.Choice.eps` (choice).

The arithmetic and the formulas are proved for any odd modulus and any curve of this shape, and both curves use the same code.

The codes: 0 valid, 1 not valid, 3 the hash isn't 32 bytes long, 4 the signature isn't 64, 5 the key is of neither form, 10 r or s is 0 or not below the order, or the key is no point
of the curve. They are checked in this order. As in CosmWasm, a high s is accepted.
Recovery has 3, 4 and 10 too, with 10 also where there is no key, and 6 for a parameter above 1 with secp256k1, or above 3 with secp256r1.

## What is not proved

- That these are the rules of `cosmwasm-crypto`. `verdict` and `recovery` were written from its source, and are tested against it.
- The two proofs are separate runs of AnTT, with different libraries. Nothing but the shared file joins them, which `try` copies for the second.
- That the group's order times any point of the curve is zero, which takes counting the points. `secp256k1_recovered_accepts` and `secp256r1_recovered_accepts`, that a recovered key accepts its signature, and
  `secp256k1_normalised`, that -s with the other parity gives the same key, have it for R as a hypothesis. For secp256k1 `cosmwasm-crypto` makes that change to a high s and we don't, so for a
  high s the agreement rests on it, and on the tests.
- The time. It depends on the numbers, which are public here. Don't use this code with secret ones.
- `main`, which only reads test cases.

## Tests

- 48,199 calls, 24,060 with secp256k1 and 24,139 with secp256r1: CosmWasm's and Wycheproof's vectors, random signatures, and ones with a changed bit, a wrong length or a number at
  its limit, also some whose x is not below the order. 16,974 of them recover a key. All get the code or key that `cosmwasm-crypto` gives.
- 54 bugs put into the program one at a time, and 36 errors into the algorithms and the curves' numbers: the proofs refuse all.
- A call that computes takes about 215 µs here on average, and `cosmwasm-crypto` about 340 µs for the same calls of both curves. With secp256k1 alone it is the faster one, with
  about 170 µs. CosmWasm's prices stand for 96 µs to check and 194 µs to recover with secp256k1, and for 279 µs and 592 µs with secp256r1.

## Running it

Heavy commands go through `den1-heavy` on the machine where this was made.

```
try TOOLCHAIN WORK prove                                   # the program's proof, and the program
ANTT=.../rattle/antt try TOOLCHAIN WORK curves             # the algorithms' proof
(cd reference && cargo build --release)
../tools/signatures.py PROGRAM .../cosmwasm/packages/crypto/testdata REFERENCE 1500
../tools/signature_bugs.py TOOLCHAIN WORK
ANTT=.../rattle/antt ../tools/curve_bugs.py TOOLCHAIN WORK
```
