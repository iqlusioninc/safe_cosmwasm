# Checking signatures

`secp256k1_verify` as `cosmwasm-crypto` 2.3.7 has it, proved from the bytes of a contract's call to the group of the curve. No engine here calls it yet:
in the interpreter and in compiled contracts a call of `secp256k1_verify` still ends the run.

## What is proved

There are two proofs. They meet in [`specs/Algorithm.antt`](specs/Algorithm.antt), which says on plain numbers what is computed.

1. **The program** (`src/`, `proofs/`): for any hash, signature and key, of any lengths, `ecdsa::verify` gives the code that `verdict` in
   [`specs/Verify.antt`](specs/Verify.antt) says, with the numbers of secp256k1. It ends, doesn't panic and has no undefined behaviour. This is Rattle's proof about the
   machine code, and it adds no axiom.
2. **The algorithm** (`curves/`): `accepts` is true just if hash/s · G + r/s · Q is a point other than zero whose x is r modulo the group's order. The points, their sum and the
   divisions are those of AnTT's port of Mathlib. `on_curve` is Mathlib's equation of the curve. For a key of 33 bytes, `root` and `with_parity` find the one point with that x and
   parity, or there is none. Both orders are shown to be prime, by certificates, and so is that G has the group's order.
   See `secp256k1_accepts`, `equation`, `secp256k1_no_key`, `secp256k1_the_key` and `secp256k1_generator` in [`curves/src/Ecdsa.antt`](curves/src/Ecdsa.antt).
   This proof rests on two axioms of that library, `Prim.Axiom.lem` (excluded middle) and `coded.Choice.eps` (choice).

The arithmetic and the formulas are proved for any odd modulus and any curve of this shape, so that secp256r1 can use them.

The codes: 0 valid, 1 not valid, 3 the hash isn't 32 bytes long, 4 the signature isn't 64, 5 the key is of neither form, 10 r or s is 0 or not below the order, or the key is no point
of the curve. They are checked in this order. As in CosmWasm, a high s is accepted.

## What is not proved

- That these are the rules of `cosmwasm-crypto`. `verdict` was written from its source, and is tested against it.
- The two proofs are separate runs of AnTT, with different libraries. Nothing but the shared file joins them, which `try` copies for the second.
- The time. It depends on the numbers, which are public here. Don't use this code with secret ones.
- `main`, which only reads test cases.

## Tests

- 5,916 signatures: CosmWasm's and Wycheproof's vectors, random ones, and ones with a changed bit, a wrong length or a number at its limit. All get the code that `cosmwasm-crypto` gives.
- 31 bugs put into the program one at a time, and 12 errors into the algorithm: the proofs refuse all.
- It takes about 190 µs for a signature here, and `cosmwasm-crypto` about 95. CosmWasm's price for the call stands for 96 µs.

## Running it

Heavy commands go through `den1-heavy` on the machine where this was made.

```
try TOOLCHAIN WORK prove                                   # the program's proof, and the program
ANTT=.../rattle/antt try TOOLCHAIN WORK curves             # the algorithm's proof
(cd reference && cargo build --release)
../tools/signatures.py PROGRAM .../cosmwasm/packages/crypto/testdata REFERENCE 1500
../tools/signature_bugs.py TOOLCHAIN WORK
ANTT=.../rattle/antt ../tools/curve_bugs.py TOOLCHAIN WORK
```
