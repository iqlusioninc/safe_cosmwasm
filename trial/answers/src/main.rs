// Copyright 2026 iqlusion
// SPDX-License-Identifier: Apache-2.0

//! The chain's side of `crypto` lines: reads requests of the interpreter's `curves.rt`, one in each line in hexadecimal, and writes
//! cosmwasm-crypto's answer to each, in hexadecimal, in the same order. A line that isn't a request ends the program with status 1.
//! Nothing here is proved: this is cosmwasm-crypto, which the proved code trusts for hashing to a curve and for the pairing.

#![forbid(unsafe_code)]

use cosmwasm_crypto::{HashFunction, bls12_381_hash_to_g1, bls12_381_hash_to_g2, bls12_381_pairing_equality};
use std::io::{BufRead, Write};

/// A u32 length, little-endian, and then so many bytes.
fn sized<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (n, after) = rest.split_first_chunk::<4>()?;
    let (part, after) = after.split_at_checked(u32::from_le_bytes(*n) as usize)?;
    *rest = after;
    Some(part)
}

fn answer(request: &[u8]) -> Option<Vec<u8>> {
    let (&tag, mut rest) = request.split_first()?;
    match tag {
        2 | 3 => {
            let msg = sized(&mut rest)?;
            Some(if tag == 2 {
                bls12_381_hash_to_g1(HashFunction::Sha256, msg, rest).to_vec()
            } else {
                bls12_381_hash_to_g2(HashFunction::Sha256, msg, rest).to_vec()
            })
        }
        4 => {
            let ps = sized(&mut rest)?;
            let qs = sized(&mut rest)?;
            let r = sized(&mut rest)?;
            let code = match bls12_381_pairing_equality(ps, qs, r, rest) {
                Ok(true) => 0,
                Ok(false) => 1,
                Err(e) => e.code(),
            };
            Some(vec![u8::try_from(code).ok()?])
        }
        _ => None,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let t = text.as_bytes();
    if t.len() % 2 != 0 {
        return None;
    }
    t.chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()).collect()
}

fn main() {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Some(said) = line.ok().as_deref().and_then(unhex).and_then(|r| answer(&r)) else {
            eprintln!("answers: not a request");
            std::process::exit(1);
        };
        writeln!(out, "{}", hex(&said)).unwrap();
        out.flush().unwrap();
    }
}
