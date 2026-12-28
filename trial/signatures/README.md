# Checking signatures

`secp256k1_verify`, `secp256k1_recover_pubkey`, `secp256r1_verify`, `secp256r1_recover_pubkey`, `ed25519_verify` and `ed25519_batch_verify` as `cosmwasm-crypto` 2.3.7 has them,
proved from the bytes of a contract's call to the group of the curve. The interpreter, the host of compiled contracts and the engine
call all of them. `bls12_381_aggregate_g1` and `bls12_381_aggregate_g2` are written and proved here too. They call the first; the second is too slow yet. `scripts/library.py` makes the library that they are proved with.

## What is proved

There are two proofs. They meet in [`specs/Algorithm.antt`](specs/Algorithm.antt), [`specs/Recovery.antt`](specs/Recovery.antt), [`specs/Edwards.antt`](specs/Edwards.antt) and [`specs/Bls.antt`](specs/Bls.antt), which say on plain numbers what is computed.

1. **The program** (`src/`, `proofs/`): for any hash, signature and key, of any lengths, `ecdsa::verify` gives the code that `verdict` in
   [`specs/Verify.antt`](specs/Verify.antt) says, with the numbers of secp256k1 or secp256r1, and `ecdsa::recover` the key or code that `recovery` says. For Ed25519, `edwards::verify` and `edwards::batch` give what `verdict` and `batch` in
   [`specs/Eddsa.antt`](specs/Eddsa.antt) say, with SHA-512 as [`specs/Sha512.antt`](specs/Sha512.antt) has it. They end, don't panic and have no undefined behaviour. This is Rattle's proof about the
   machine code, and it adds no axiom.
2. **The algorithm** (`curves/`): `accepts` is true just if hash/s · G + r/s · Q is a point other than zero whose x is r modulo the group's order. The points, their sum and the
   divisions are those of AnTT's port of Mathlib. `on_curve` is Mathlib's equation of the curve. For a key of 33 bytes, `root` and `with_parity` find the one point with that x and
   parity, or there is none. Both orders are shown to be prime, by certificates, and so is that G has the group's order.
   See `secp256k1_accepts`, `equation`, `secp256k1_no_key`, `secp256k1_the_key`, `secp256k1_generator` and the same names with `secp256r1` in [`curves/src/Ecdsa.antt`](curves/src/Ecdsa.antt).
   For recovery, x is r, or r plus the order for secp256r1's parameters 2 and 3. The point R with that x and the asked parity is the only one, or there is none, and the result is the coordinates of -hash/r · G + s/r · R, or none if that is zero:
   `secp256k1_recovers_some`, `secp256k1_recovers_none`, `secp256k1_the_nonce`, `secp256k1_not_on_curve` and their `secp256r1` forms in [`curves/src/Recovered.antt`](curves/src/Recovered.antt).
   Both curves have no point with y = 0, which the parity needs. For secp256r1 [`curves/src/FlatR1.antt`](curves/src/FlatR1.antt) computes that x³ + a x + b has no root.
   This proof rests on two axioms of that library, `Prim.Axiom.lem` (excluded middle) and `coded.Choice.eps` (choice).

The arithmetic is proved for any odd modulus, and all four curves use it. The formulas are proved for any curve of their shape.

### Ed25519

Its check is the one of ZIP 215: s is below the order, both R and the key A decode to points of the curve, and 8 s · B = 8 R + 8 k · A, where k is the SHA-512 hash of R, A and the message.
A y that isn't below the field's order is taken, and so are points of small order. In [`curves/src/Eddsa.antt`](curves/src/Eddsa.antt):

- `accepts_iff`: the program's numbers say yes just if that equation holds in Mathlib's group of the curve v² = u³ + 486662 u² + u, to which the points of -x² + y² = 1 + d x² y² go one to one
  (`phi_injective`) with their sums (`phi_add`).
- `decode_some` and `decode_none` in [`curves/src/Decoding.antt`](curves/src/Decoding.antt): 32 bytes give the point with that y and the parity of x, or there is none.
- `base_order`, `order_is_prime`: B has the order that the check uses, and it is prime.

`ed25519_batch_verify` here checks each signature by itself, so its answer is 0 just if every one is valid. `cosmwasm-crypto` checks one sum of all the equations with random weights
of 128 bits. If each signature is valid, that sum is right with any weights (`batch`), so what we take it takes too. If one isn't, it could still say yes, by a chance of about 1 in 2^128.

### BLS12-381

So far these are the sums of points of G1 and G2, `bls12_381_aggregate_g1` and `bls12_381_aggregate_g2`. `bls::aggregate_g1` gives what `aggregate` in [`specs/Bls.antt`](specs/Bls.antt) says, and `curves/` says what that means in Mathlib's group of
the points of y² = x³ + 4:

- `in_group_is` in [`curves/src/BlsG1.antt`](curves/src/BlsG1.antt): the quick test for the group, which multiplies twice by the curve's parameter, finds just the points that the group's order times give zero. These are the multiples of the generator (`only_multiples`).
  One half follows from the map (x, y) ↦ (βx, y), which is additive ([`curves/src/Turning.antt`](curves/src/Turning.antt)). The other half counts: with one more such point the curve would have more points than there are x and y for ([`curves/src/Cyclic.antt`](curves/src/Cyclic.antt)).
- `aggregate_is` in [`curves/src/BlsBytes.antt`](curves/src/BlsBytes.antt): if there is an answer, each 48 bytes tell a point of the group, and the answer is the one number that tells their sum. `aggregate_not`: code 8 means that some 48 bytes tell no point of the group, 14 that there are none, and
  15 that the last ones are cut.

For G2, `bls2::aggregate_g2` gives what `aggregate2` in [`specs/Bls2.antt`](specs/Bls2.antt) says: points of y² = x³ + 4 + 4u, whose coordinates are pairs a + b u with u² = -1 ([`specs/Pairs.antt`](specs/Pairs.antt),
[`specs/Twist.antt`](specs/Twist.antt)), and the test for the group that the parameter times a point is the opposite of its image under (x, y) ↦ (c<sub>x</sub> x̄, c<sub>y</sub> ȳ). That proof is of the program only: nothing
proves in Mathlib that this spec is the group, as `curves/` does for G1. It is tested against `cosmwasm-crypto`. The pairing and hashing to the curves are not written here: [the engine asks `cosmwasm-crypto`](../README.md#bls12-381) for them.

Zero is told by the two highest bits. What comes after them may be anything, as in CosmWasm 2, and so in `cosmwasm-vm` 2.3.7. CosmWasm 3 uses a newer library that wants zeros there, and gives code 8 for all else.

The codes: 0 valid, 1 not valid, 3 the hash isn't 32 bytes long, 4 the signature isn't 64, 5 the key is of neither form, 7 a batch whose numbers of messages, signatures and keys don't match, 10 r or s is 0 or not below the order, or the key is no point
of the curve. They are checked in this order. As in CosmWasm, a high s is accepted.
Recovery has 3, 4 and 10 too, with 10 also where there is no key, and 6 for a parameter above 1 with secp256k1, or above 3 with secp256r1. Ed25519 has 0, 1, 4 and 5, and 7 for batches. All else that is wrong with a signature is 1.

## What is not proved

- That `specs/Bls2.antt` and the numbers in it are G2 of BLS12-381. It is tested against `cosmwasm-crypto`.
- That these are the rules of `cosmwasm-crypto`. `verdict`, `recovery` and `batch` were written from its source, and are tested against it.
- That `specs/Sha512.antt` is SHA-512. It was written from FIPS 180-4, and is tested against other implementations.
- The chance of 1 in 2^128 above. Nothing here speaks of random numbers.
- The two proofs are separate runs of AnTT, with different libraries. Nothing but the shared file joins them, which `try` copies for the second.
- That the group's order times any point of the curve is zero, which takes counting the points. `secp256k1_recovered_accepts` and `secp256r1_recovered_accepts`, that a recovered key accepts its signature, and
  `secp256k1_normalised`, that -s with the other parity gives the same key, have it for R as a hypothesis. For secp256k1 `cosmwasm-crypto` makes that change to a high s and we don't, so for a
  high s the agreement rests on it, and on the tests.
- The time. It depends on the numbers, which are public here. Don't use this code with secret ones.
- `main`, which only reads test cases.

## Tests

- 48,199 calls, 24,060 with secp256k1 and 24,139 with secp256r1: CosmWasm's and Wycheproof's vectors, random signatures, and ones with a changed bit, a wrong length or a number at
  its limit, also some whose x is not below the order. 16,974 of them recover a key. All get the code or key that `cosmwasm-crypto` gives.
- 3,802 Ed25519 signatures and 1,344 batches: CosmWasm's vectors, random ones, ones with a changed bit, a wrong length or an s at its limit, and all the ways to write points of small
  order. All get the code that `cosmwasm-crypto` gives.
- 9,270 sums of points of G1, with damaged ones, points outside the group and all forms of zero. All get the point or code that `cosmwasm-crypto` gives.
- 3,858 sums of points of G2, with damaged ones, points outside the group, points of small order and x with only one of its two numbers. All get the point or code that `cosmwasm-crypto` gives.
- 180 bugs put into the program one at a time, and 77 errors into the algorithms and the curves' numbers: the proofs refuse all.
- A call that computes takes about 215 µs here on average, and `cosmwasm-crypto` about 340 µs for the same calls of both curves. With secp256k1 alone it is the faster one, with
  about 170 µs. CosmWasm's prices stand for 96 µs to check and 194 µs to recover with secp256k1, and for 279 µs and 592 µs with secp256r1.
- An Ed25519 signature takes about 120 µs here and 37 µs in `cosmwasm-crypto`, for a price that stands for 35 µs. In a batch it is about 190 µs a signature against 40.
- A point of G1 takes about 100 µs to read and add, and about 90 µs in `cosmwasm-crypto`, for a price that stands for 12 µs.
- A point of G2 takes about 750 µs, and 120 to 190 µs in `cosmwasm-crypto`, for a price that stands for 24.5 µs. Before contracts can call it, it has to be faster, or the price higher.

## Running it

Heavy commands go through `den1-heavy` on the machine where this was made.

```
try TOOLCHAIN WORK prove                                   # the program's proof, and the program
ANTT=.../rattle/antt try TOOLCHAIN WORK curves             # the algorithms' proof
(cd reference && cargo build --release)
../tools/signatures.py PROGRAM .../cosmwasm/packages/crypto/testdata REFERENCE 1500
../tools/eddsa.py PROGRAM .../cosmwasm/packages/crypto/testdata REFERENCE
../tools/bls.py PROGRAM REFERENCE 1500
../tools/signature_bugs.py TOOLCHAIN WORK
ANTT=.../rattle/antt ../tools/curve_bugs.py TOOLCHAIN WORK
```
