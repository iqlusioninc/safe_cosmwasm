//! Real contracts, and thousands that were changed a little: each verdict and its kind has to be that of cosmwasm-vm.
#![allow(
    missing_docs,
    deprecated,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

mod common;

use common::{Both, Wasmc, all, compare, contracts, unchecked};
use cw_admission::{Entry, Limits, Reason, admit, describe, shim};
use std::collections::BTreeMap;
use wasm_encoder::Encode;
use wasmparser::{ExternalKind, Parser, Payload, TypeRef};

/// Numbers that look random and are the same in each run
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn of<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

/// A module as its sections
#[derive(Clone)]
struct Sections(Vec<(u8, Vec<u8>)>);

fn number(bytes: &[u8]) -> (u32, usize) {
    let mut r = wasmparser::BinaryReader::new(bytes, 0);
    (r.read_var_u32().unwrap(), r.original_position() as usize)
}

impl Sections {
    fn of(wasm: &[u8]) -> Self {
        let (mut out, mut at) = (Vec::new(), 8);
        while at < wasm.len() {
            let (size, used) = number(&wasm[at + 1..]);
            let from = at + 1 + used;
            out.push((wasm[at], wasm[from..from + size as usize].to_vec()));
            at = from + size as usize;
        }
        Self(out)
    }
    fn wasm(&self) -> Vec<u8> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        for (id, bytes) in &self.0 {
            out.push(*id);
            bytes.as_slice().encode(&mut out);
        }
        out
    }
    fn get(&mut self, id: u8) -> Option<&mut Vec<u8>> {
        self.0.iter_mut().find(|(i, _)| *i == id).map(|(_, b)| b)
    }
    /// Puts the section where its number belongs, in place of one that is there
    fn set(&mut self, id: u8, bytes: Vec<u8>) {
        if let Some(old) = self.get(id) {
            *old = bytes;
            return;
        }
        let at = self
            .0
            .iter()
            .position(|(i, _)| *i > id)
            .unwrap_or(self.0.len());
        self.0.insert(at, (id, bytes));
    }
    /// Adds an item to a list
    fn push(&mut self, id: u8, item: &[u8]) {
        let old = self.get(id).cloned().unwrap_or_else(|| vec![0]);
        let (n, used) = number(&old);
        let mut new = Vec::new();
        (n + 1).encode(&mut new);
        new.extend_from_slice(&old[used..]);
        new.extend_from_slice(item);
        self.set(id, new);
    }
    fn custom(&mut self, at: usize, name: &str, data: &[u8]) {
        let mut bytes = Vec::new();
        name.encode(&mut bytes);
        bytes.extend_from_slice(data);
        self.0.insert(at, (0, bytes));
    }
}

fn name(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    text.encode(&mut out);
    out
}

const NAMES: [&str; 24] = [
    "allocate",
    "deallocate",
    "interface_version_8",
    "interface_version_7",
    "interface_version_",
    "requires_staking",
    "requires_x",
    "requires_",
    "requires_ibc2",
    "instantiate",
    "execute",
    "query",
    "migrate",
    "reply",
    "sudo",
    "ibc_channel_open",
    "memory",
    "db_read",
    "db_scan",
    "abort",
    "ed25519_verify",
    "secp256k1_recover_pubkey",
    "bls12_381_hash_to_g1",
    "nothing",
];

/// Bodies' beginnings that are valid, or would be with some feature. Function type 0 is whatever the contract has.
const CODE: [&[u8]; 26] = [
    &[0x01],                                           // nop
    &[0x00],                                           // unreachable
    &[0x1a],                                           // drop
    &[0x41, 0, 0x1a],                                  // i32.const, drop
    &[0x41, 0, 0x41, 0, 0x41, 0, 0xfc, 10, 0, 0],      // memory.copy
    &[0x41, 0, 0x41, 0, 0x41, 0, 0xfc, 11, 0],         // memory.fill
    &[0xfc, 9, 0],                                     // data.drop
    &[0xd0, 0x70, 0x1a],                               // ref.null func, drop
    &[0xd2, 0, 0x1a],                                  // ref.func, drop
    &[0x41, 0, 0xfd, 0x11, 0x1a],                      // i32x4.splat, drop
    &[0xfe, 3, 0],                                     // atomic.fence
    &[0x41, 0, 0xfe, 0x10, 2, 0, 0x1a],                // i32.atomic.load, drop
    &[0x06, 0x40, 0x0b],                               // try
    &[0x12, 0],                                        // return_call
    &[0x14, 0],                                        // call_ref
    &[0x41, 0, 0x41, 0, 0x41, 0, 0x1c, 1, 0x7f, 0x1a], // select with a type, drop
    &[0x43, 0, 0, 0, 0, 0xfc, 0, 0x1a],                // i32.trunc_sat_f32_s, drop
    &[0x41, 0, 0xc0, 0x1a],                            // i32.extend8_s, drop
    &[0x02, 0x70, 0x00, 0x0b, 0x1a],                   // a block that gives a reference
    &[0x03, 0x40, 0x41, 0, 0x0d, 0, 0x0b],             // a loop
    &[0x02, 0x40, 0x41, 0, 0x0e, 2, 0, 0, 0, 0x0b],    // br_table
    &[0x41, 0, 0x11, 0, 0],                            // call_indirect
    &[0x41, 0, 0x11, 0, 0x80, 0],                      // call_indirect, with a longer 0
    &[0x3f, 0, 0x1a],                                  // memory.size, drop
    &[0x3f, 0x80, 0, 0x1a],                            // memory.size, with a longer 0
    &[0x41, 0, 0x28, 0x42, 0, 0, 0x1a],                // i32.load of a numbered memory
];

/// Makes one change to a contract, and says which
fn change(wasm: &[u8], r: &mut Random) -> (&'static str, Vec<u8>) {
    let mut s = Sections::of(wasm);
    let what = r.below(20);
    match what {
        0 => {
            let mut out = wasm.to_vec();
            for _ in 0..=r.below(3) {
                let at = r.below(out.len());
                out[at] ^= 1 << r.below(8);
            }
            ("bits", out)
        }
        1 => {
            // In front of the code, where most bytes matter
            let mut out = wasm.to_vec();
            let end = Parser::new(0).parse_all(wasm).find_map(|p| match p {
                Ok(Payload::CodeSectionStart {
                    unchecked_range, ..
                }) => Some(unchecked_range.start as usize),
                _ => None,
            });
            let at = r.below(end.unwrap_or(out.len()));
            out[at] = r.next() as u8;
            ("a byte before the code", out)
        }
        2 => {
            let mut out = wasm.to_vec();
            let at = r.below(out.len());
            if r.below(2) == 0 {
                out.insert(at, r.next() as u8);
            } else {
                out.remove(at);
            }
            ("a byte more or less", out)
        }
        3 => ("cut off", wasm[..r.below(wasm.len())].to_vec()),
        4 => {
            let at = r.below(s.0.len());
            match r.below(3) {
                0 => drop(s.0.remove(at)),
                1 => s.0.insert(at, s.0[at].clone()),
                _ => {
                    let other = r.below(s.0.len());
                    s.0.swap(at, other);
                }
            }
            ("sections", s.wasm())
        }
        5 => {
            let at = r.below(s.0.len() + 1);
            let (n, data): (&str, &[u8]) = r.of(&[
                ("cw_migrate_version", b"3".as_slice()),
                ("cw_migrate_version", b"3 "),
                ("cw_migrate_version", b"\xff"),
                ("name", b"\x01\xff\xff"),
                ("x", b""),
            ]);
            s.custom(at, n, data);
            ("a custom section", s.wasm())
        }
        6..=8 => ("exports", exports(wasm, s, r)),
        9 | 10 => ("imports", imports(wasm, s, r)),
        11 => {
            let first = r.of(&[0u32, 1, 17, 511, 512, 513, 65536, 65537]);
            let mut bytes = vec![1, u8::from(r.below(3) == 0)];
            first.encode(&mut bytes);
            if bytes[1] == 1 {
                r.of(&[0u32, 512, 600]).encode(&mut bytes);
            }
            if r.below(8) == 0 {
                bytes = vec![2, 0, 1, 0, 1];
            }
            s.set(5, bytes);
            ("the memory", s.wasm())
        }
        12 => {
            let least = r.of(&[0u32, 1, 100, 1000, 2500, 2501]);
            let mut bytes = vec![1, 0x70, u8::from(r.below(4) != 0)];
            least.encode(&mut bytes);
            if bytes[2] == 1 {
                r.of(&[0u32, 1000, 2499, 2500, 2501, 100_000])
                    .encode(&mut bytes);
            }
            s.set(4, bytes);
            ("the table", s.wasm())
        }
        13 => {
            let list = |n: usize| {
                let mut v = Vec::new();
                n.encode(&mut v);
                v.resize(v.len() + n, 0x7f);
                v
            };
            let mut ty = vec![0x60];
            ty.extend(list(r.of(&[0, 3, 99, 100, 101, 1000, 1001])));
            ty.extend(list(r.of(&[0, 1, 1, 1, 2])));
            s.push(1, &ty);
            ("a type", s.wasm())
        }
        14 => {
            let mut index = Vec::new();
            (r.below(60) as u32).encode(&mut index);
            s.set(8, index);
            ("a start function", s.wasm())
        }
        15 => {
            for _ in 0..r.of(&[1, 5, 8191]) {
                s.push(
                    6,
                    r.of(&[
                        &[0x7f, 0, 0x41, 0, 0x0b],
                        &[0x7e, 1, 0x42, 0, 0x0b],
                        &[0x7d, 0, 0x43, 0, 0, 0, 0, 0x0b],
                    ]),
                );
            }
            if r.below(4) == 0 {
                s.push(
                    6,
                    r.of(&[
                        [0x7f, 0, 0x23, 0, 0x0b],
                        [0x70, 0, 0xd0, 0x70, 0x0b],
                        [0x7f, 0, 0x41, 0, 0x41],
                    ])
                    .as_slice(),
                );
            }
            ("globals", s.wasm())
        }
        16 => {
            let mut segment = vec![0, 0x41];
            r.of(&[0i32, 1_048_576, 65_536 * 17, 65_536 * 18, -1, i32::MAX])
                .encode(&mut segment);
            segment.extend([0x0b, 1, 0]);
            if r.below(2) == 0 {
                s.push(11, &segment);
                ("a data segment", s.wasm())
            } else {
                s.push(9, &segment);
                ("an element segment", s.wasm())
            }
        }
        _ => ("a body", body(s, r)),
    }
}

fn exports(wasm: &[u8], mut s: Sections, r: &mut Random) -> Vec<u8> {
    let mut list: Vec<(String, u8, u32)> = Vec::new();
    for p in Parser::new(0).parse_all(wasm) {
        let Ok(Payload::ExportSection(e)) = p else {
            continue;
        };
        let kind = |k| match k {
            ExternalKind::Func => 0,
            ExternalKind::Table => 1,
            ExternalKind::Memory => 2,
            _ => 3,
        };
        list = e
            .into_iter()
            .map(|e| e.unwrap())
            .map(|e| (e.name.to_string(), kind(e.kind), e.index))
            .collect();
    }
    let at = r.below(list.len());
    match r.below(5) {
        0 => drop(list.remove(at)),
        1 => list[at].0 = r.of(&NAMES).into(),
        2 => list[at].1 = r.below(5) as u8,
        3 => list[at].2 = r.below(400) as u32,
        _ => list.push((r.of(&NAMES).into(), 0, r.below(400) as u32)),
    }
    let mut bytes = Vec::new();
    list.len().encode(&mut bytes);
    for (n, kind, index) in &list {
        bytes.extend(name(n));
        bytes.push(*kind);
        index.encode(&mut bytes);
    }
    s.set(7, bytes);
    s.wasm()
}

fn imports(wasm: &[u8], mut s: Sections, r: &mut Random) -> Vec<u8> {
    let mut list: Vec<(String, String, u32)> = Vec::new();
    for p in Parser::new(0).parse_all(wasm) {
        let Ok(Payload::ImportSection(i)) = p else {
            continue;
        };
        for i in i.into_imports() {
            let i = i.unwrap();
            let TypeRef::Func(t) = i.ty else { panic!() };
            list.push((i.module.into(), i.name.into(), t));
        }
    }
    let at = r.below(list.len());
    let mut kind = 0;
    if list.is_empty() {
        list.push(("env".into(), r.of(&NAMES).into(), 0));
    } else {
        match r.below(5) {
            0 | 1 => list[at].1 = r.of(&NAMES).into(),
            2 => list[at].2 = r.below(30) as u32,
            3 => list[at].0 = r.of(&["", "env2", "wasi"]).into(),
            _ => kind = 3,
        }
    }
    let mut bytes = Vec::new();
    list.len().encode(&mut bytes);
    for (k, (module, n, ty)) in list.iter().enumerate() {
        bytes.extend(name(module));
        bytes.extend(name(n));
        if k == at && kind == 3 {
            bytes.extend([3, 0x7f, 0]);
        } else {
            bytes.push(0);
            ty.encode(&mut bytes);
        }
    }
    s.set(2, bytes);
    s.wasm()
}

fn body(mut s: Sections, r: &mut Random) -> Vec<u8> {
    let Some(code) = s.get(10).cloned() else {
        return s.wasm();
    };
    let (n, mut at) = number(&code);
    let target = r.below(n as usize);
    let mut out = Vec::new();
    n.encode(&mut out);
    for k in 0..n as usize {
        let (size, used) = number(&code[at..]);
        let bytes = &code[at + used..at + used + size as usize];
        at += used + size as usize;
        if k != target {
            bytes.encode(&mut out);
            continue;
        }
        let (groups, mut p) = number(bytes);
        for _ in 0..groups {
            p += number(&bytes[p..]).1 + 1;
        }
        let mut new = Vec::new();
        let more = r.below(4) == 0;
        (groups + u32::from(more)).encode(&mut new);
        let first = number(bytes).1;
        new.extend_from_slice(&bytes[first..p]);
        if more {
            r.of(&[1u32, 80, 100, 101, 49_000, 50_001]).encode(&mut new);
            new.push(r.of(&[0x7f, 0x7e, 0x7d, 0x7c, 0x7b, 0x70, 0x6f]));
        }
        for _ in 0..=r.below(3) {
            new.extend_from_slice(r.of(&CODE));
        }
        new.extend_from_slice(&bytes[p..]);
        new.as_slice().encode(&mut out);
    }
    s.set(10, out);
    s.wasm()
}

/// Every contract as it is, also without the limit of the size
#[test]
#[ignore = "needs the contracts in CW_CONTRACTS"]
fn real_contracts() {
    let contracts = contracts();
    let usual = Limits::default();
    let any_size = Limits {
        max_size: None,
        ..Limits::default()
    };
    let mut wrong = 0;
    for limits in [&usual, &any_size] {
        let mut counts: BTreeMap<Both, Vec<&str>> = BTreeMap::new();
        for ((name, _), both) in contracts
            .iter()
            .zip(all(&contracts, |(_, w)| compare(w, limits)))
        {
            match both {
                Ok(both) => counts.entry(both).or_default().push(name),
                Err(e) => {
                    wrong += 1;
                    println!("{name}: {e}");
                }
            }
        }
        println!(
            "{} contracts, at most {:?} bytes:",
            contracts.len(),
            limits.max_size
        );
        for (both, names) in counts {
            println!(
                "  {both:?}: {} {}",
                names.len(),
                if both == Both::Take {
                    String::new()
                } else {
                    names.join(" ")
                }
            );
        }
    }
    let mut counts: BTreeMap<Both, Vec<&str>> = BTreeMap::new();
    for ((name, _), both) in contracts.iter().zip(all(&contracts, |(_, w)| unchecked(w))) {
        counts
            .entry(both.unwrap_or_else(|e| panic!("{name}: {e}")))
            .or_default()
            .push(name);
    }
    println!("as if the chain took them before:");
    for (both, names) in counts {
        println!(
            "  {both:?}: {} {}",
            names.len(),
            if both == Both::Take {
                String::new()
            } else {
                names.join(" ")
            }
        );
    }
    assert_eq!(wrong, 0);
}

fn many() -> usize {
    std::env::var("CW_MUTANTS").map_or(6200, |n| n.parse().unwrap())
}

/// The mutants, by their numbers, so that one can be made again
fn mutant(contracts: &[(String, Vec<u8>)], k: usize) -> (&'static str, Vec<u8>) {
    let mut r = Random(k as u64);
    let (mut what, mut wasm) = change(&contracts[k % contracts.len()].1, &mut r);
    // Some get a second change, if the first left sections to change.
    if r.below(4) == 0 && describe(&wasm).is_ok() {
        what = "two changes";
        wasm = change(&wasm, &mut r).1;
    }
    (what, wasm)
}

#[test]
#[ignore = "needs the contracts in CW_CONTRACTS"]
fn changed_contracts() {
    let contracts: Vec<_> = contracts()
        .into_iter()
        .filter(|(_, w)| Limits::default().max_size.is_none_or(|m| w.len() <= m) && describe(w).is_ok())
        .collect();
    let limits = Limits::default();
    let numbers: Vec<usize> = (0..many()).collect();
    let mut table: BTreeMap<(&str, String), usize> = BTreeMap::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut wrong = Vec::new();
    for (k, (what, both)) in all(&numbers, |k| {
        let (what, wasm) = mutant(&contracts, *k);
        (what, compare(&wasm, &limits))
    })
    .into_iter()
    .enumerate()
    {
        match both {
            Ok(both) => {
                *table.entry((what, format!("{both:?}"))).or_default() += 1;
                *kinds.entry(format!("{both:?}")).or_default() += 1;
            }
            Err(e) => wrong.push(format!(
                "mutant {k} of {}, {what}: {e}",
                contracts[k % contracts.len()].0
            )),
        }
    }
    println!(
        "{} mutants of {} contracts, {} wrong",
        numbers.len(),
        contracts.len(),
        wrong.len()
    );
    println!("{kinds:#?}\n{table:#?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What `admit` takes, `wasmc` compiles, for every entry point, with and without the shim. What is refused only for the engine is counted.
#[test]
#[ignore = "needs CW_CONTRACTS and the compiler in CW_WASMC"]
fn wasmc_takes_what_is_admitted() {
    let wasmc = Wasmc::new("contracts");
    let contracts = contracts();
    let compiles = |wasm: &[u8]| {
        let report = describe(wasm).unwrap();
        let shimmed = shim(wasm).unwrap();
        let mut tried = 0;
        for w in [Some(wasm), shimmed.as_deref()].into_iter().flatten() {
            for (entry, _) in &report.entries {
                tried += 1;
                if !wasmc.takes(entry.name(), w) {
                    return Err(entry.name());
                }
            }
        }
        Ok(tried)
    };
    let mut programs = 0;
    let mut taken = 0;
    for ((name, _), r) in contracts.iter().zip(all(&contracts, |(_, w)| {
        describe(w).is_ok().then(|| compiles(w))
    })) {
        if let Some(r) = r {
            taken += 1;
            programs += r.unwrap_or_else(|e| panic!("{name}: wasmc refuses {e}"));
        }
    }
    println!(
        "{taken} of {} contracts described, {programs} programs compiled from them",
        contracts.len()
    );

    // `wasmc` says nothing of a function that it leaves out, so some are compiled by themselves: about 40, evenly spread.
    let runnable: Vec<_> = contracts
        .iter()
        .filter(|(_, w)| describe(w).is_ok())
        .collect();
    let functions = all(&runnable, |(name, w)| {
        let entry = describe(w)
            .unwrap()
            .entries
            .first()
            .map_or("allocate", |(e, _)| e.name());
        wasmc
            .takes_functions(entry, w, |k, n| k % (n / 40 + 1) == 0)
            .unwrap_or_else(|e| panic!("{name}: wasmc leaves out {e}"))
    });
    println!(
        "{} functions of {} contracts compiled by themselves",
        functions.iter().sum::<usize>(),
        runnable.len()
    );

    let sound: Vec<_> = contracts
        .iter()
        .filter(|(_, w)| Limits::default().max_size.is_none_or(|m| w.len() <= m) && describe(w).is_ok())
        .cloned()
        .collect();
    let numbers: Vec<usize> = (0..many() / 2).collect();
    let limits = Limits::default();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut wrong = Vec::new();
    for (k, r) in all(&numbers, |k| {
        let (what, wasm) = mutant(&sound, *k);
        // `Entry::ALL` holds each name that can be asked for. Modules without any can't be compiled at all.
        let entry = |r: &cw_admission::Report| r.entries.first().map(|(e, _)| e.name());
        match admit(&wasm, &limits) {
            Ok(r) => entry(&r).map(|e| (what, "admitted", wasmc.takes(e, &wasm))),
            Err(e) if e.reason == Reason::Engine => {
                let any = Entry::ALL
                    .iter()
                    .map(|e| e.name())
                    .any(|e| wasmc.takes(e, &wasm));
                Some((
                    if e.text.contains("start") {
                        "a start function"
                    } else if e.text.contains("import") {
                        "an import"
                    } else {
                        "other"
                    },
                    "refused for the engine",
                    any,
                ))
            }
            Err(_) => None,
        }
    })
    .into_iter()
    .enumerate()
    {
        let Some((what, verdict, takes)) = r else {
            continue;
        };
        let key = if verdict == "admitted" {
            format!("admitted, wasmc compiles: {takes}")
        } else {
            format!("{verdict}: {what}, wasmc compiles an entry point: {takes}")
        };
        *counts.entry(key).or_default() += 1;
        if verdict == "admitted" && !takes {
            wrong.push(format!("mutant {k}, {what}"));
        }
    }
    println!("{} mutants: {counts:#?}", numbers.len());
    assert!(
        wrong.is_empty(),
        "admitted, but wasmc refuses: {}",
        wrong.join("\n")
    );
}
