//! Answers the same questions as `signatures`, with `cosmwasm-crypto`.
#![forbid(unsafe_code)]
use std::io::{Read, Write};

fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let mut out = String::new();
    let mut rest = &input[..];
    while let [curve, a, b, c, tail @ ..] = rest {
        // A sum of points of BLS12-381's G1, or G2
        if *curve >= 4 {
            let (points, tail) = tail.split_at(*a as usize + *b as usize * 256 + *c as usize * 65536);
            rest = tail;
            let sum = if *curve == 4 {
                cosmwasm_crypto::bls12_381_aggregate_g1(points).map(|found| found.to_vec())
            } else {
                cosmwasm_crypto::bls12_381_aggregate_g2(points).map(|found| found.to_vec())
            };
            match sum {
                Ok(found) => out.extend(found.iter().map(|byte| format!("{byte:02x}"))),
                Err(error) => out += &error.code().to_string(),
            }
            out += "\n";
            continue;
        }
        // Ed25519: one signature or a batch, each item after its length in two bytes.
        if *curve >= 2 {
            rest = tail;
            let mut lists = [const { Vec::new() }; 3];
            for (list, count) in lists.iter_mut().zip(if *curve == 2 { [1, 1, 1] } else { [*a, *b, *c] }) {
                for _ in 0..count {
                    let (bytes, tail) = rest[2..].split_at(rest[0] as usize + rest[1] as usize * 256);
                    list.push(bytes);
                    rest = tail;
                }
            }
            let answer = if *curve == 2 {
                cosmwasm_crypto::ed25519_verify(lists[0][0], lists[1][0], lists[2][0])
            } else {
                cosmwasm_crypto::ed25519_batch_verify(&mut rand_core::OsRng, &lists[0], &lists[1], &lists[2])
            };
            let code = match answer {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(error) => error.code(),
            };
            out += &format!("{code}\n");
            continue;
        }
        let (hash, tail) = tail.split_at(*a as usize);
        let (signature, tail) = tail.split_at(*b as usize);
        let (key, tail) = tail.split_at(*c as usize);
        // A key of one byte is the parameter of a recovery.
        if let [parameter] = key {
            let recover = if *curve == 0 { cosmwasm_crypto::secp256k1_recover_pubkey } else { cosmwasm_crypto::secp256r1_recover_pubkey };
            match recover(hash, signature, *parameter) {
                Ok(found) => out.extend(found.iter().map(|byte| format!("{byte:02x}"))),
                Err(error) => out += &error.code().to_string(),
            }
            out += "\n";
            rest = tail;
            continue;
        }
        let verify = if *curve == 0 { cosmwasm_crypto::secp256k1_verify } else { cosmwasm_crypto::secp256r1_verify };
        let code = match verify(hash, signature, key) {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(error) => error.code(),
        };
        out += &format!("{code}\n");
        rest = tail;
    }
    std::io::stdout().write_all(out.as_bytes()).unwrap();
}
