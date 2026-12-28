//! Answers the same questions as `signatures`, with `cosmwasm-crypto`.
#![forbid(unsafe_code)]
use std::io::{Read, Write};

fn main() {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    let mut out = String::new();
    let mut rest = &input[..];
    while let [curve, a, b, c, tail @ ..] = rest {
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
