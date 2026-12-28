//! Answers the same questions as `signatures`, with `cosmwasm-crypto`.
#![forbid(unsafe_code)]
use std::io::{Read, Write};

fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let mut out = String::new();
    let mut rest = &input[..];
    while let [a, b, c, tail @ ..] = rest {
        let (hash, tail) = tail.split_at(*a as usize);
        let (signature, tail) = tail.split_at(*b as usize);
        let (key, tail) = tail.split_at(*c as usize);
        let code = match cosmwasm_crypto::secp256k1_verify(hash, signature, key) {
            Ok(true) => 0,
            Ok(false) => 1,
            Err(error) => error.code(),
        };
        out += &format!("{code}\n");
        rest = tail;
    }
    std::io::stdout().write_all(out.as_bytes()).unwrap();
}
