//! Attacks the checker with changed machine code, and runs whatever it accepts.
//!
//! A change may only survive if it is confined to register arithmetic. Then the result may be
//! wrong, but the code must stay in its sandbox, so running it must not crash this process.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

#[path = "../../rir/tests/random/mod.rs"]
mod random;

use random::*;
use rir::*;
use rir_check::abi::*;
use rir_check::decode::{decode, I};
use rir_native::*;
use std::sync::Arc;

fn program(rng: &mut Rng) -> Arc<Program> {
    let limits = Limits { call_depth: 20, stack_cells: 300, ..Default::default() };
    Arc::new(validate(module(rng), &limits, &CostTable::default()).unwrap())
}

/// Instructions that only compute guest and scratch registers.
fn is_arithmetic(i: &I) -> bool {
    let free = |r: Reg| GUEST.contains(&r) || r == RCX || r == RDX;
    match *i {
        I::RR { dst, src, .. } | I::Imul { dst, src, .. } | I::ImulI { dst, src, .. } | I::Bits { dst, src, .. }
        | I::Extend { dst, src, .. } | I::CMov { dst, src, .. } => free(dst) && free(src),
        I::ShiftX { dst, src, count, .. } => free(dst) && free(src) && free(count),
        I::RI { dst, .. } | I::MovImm { dst, .. } | I::ShiftI { dst, .. } | I::ShiftCl { dst, .. } | I::SetCc { dst, .. } => free(dst),
        I::Lea { dst, mem, .. } => free(dst) && free(mem.base) && mem.index.is_none_or(|x| free(x.0)),
        _ => false,
    }
}

/// All instructions in front of the tables. Returns `None` if some bytes do not decode.
fn instructions(code: &[u8], end: usize) -> Option<Vec<(usize, I)>> {
    let mut out = vec![];
    let mut at = 0;
    while at < end {
        let (i, next) = decode(code, at).ok()?;
        out.push((at, i));
        at = next;
    }
    Some(out)
}

#[derive(Default, Debug)]
struct Tally {
    tried: u64,
    accepted: u64,
    /// Accepted code that gave a different result than the reference in a few runs.
    wrong: u64,
}

type Outcome = (Result<Vec<u64>, Trap>, u64, Vec<u64>, Vec<(u32, [u64; 6], u64, u64)>, Vec<u8>);

fn outcome(vm: &mut dyn Vm, f: u32, args: &[u64]) -> Outcome {
    let mut host = Recorder { log: vec![], nested: 0 };
    let r = vm.call(&mut host, f, args);
    (r, vm.gas(), vm.globals().to_vec(), host.log, vm.memory().to_vec())
}

/// Checks changed code. If it is accepted, compares it with the original and runs it.
fn attack(p: &Arc<Program>, original: &[u8], end: usize, changed: &[u8], t: &mut Tally) {
    t.tried += 1;
    let Ok(m) = NativeModule::from_code(p.clone(), changed) else { return };
    t.accepted += 1;
    assert_eq!(changed[end..], original[end..], "changed table accepted");
    let (a, b) = (instructions(original, end).unwrap(), instructions(changed, end).unwrap());
    // What is not arithmetic must be unchanged, except for its place in the code.
    let rest = |v: &[(usize, I)]| -> Vec<I> { v.iter().filter(|(_, i)| !is_arithmetic(i)).map(|(_, i)| *i).collect() };
    assert_eq!(rest(&a), rest(&b), "accepted a change outside of arithmetic");
    let m = Arc::new(m);
    let mut wrong = false;
    for f in 0..p.module().funcs.len() as u32 {
        let args = vec![0xffff_fff0_0000_fff8; p.funcs()[f as usize].params as usize];
        let got = outcome(&mut NativeInstance::new(m.clone(), 3_000).unwrap(), f, &args);
        wrong |= got != outcome(&mut Instance::new_reference(p.clone(), 3_000), f, &args);
    }
    t.wrong += wrong as u64;
}

/// Offset of the tables: everything after the last function and its padding.
fn tables(p: &Program, code: &[u8]) -> usize {
    let entries: usize = p.jump_tables().iter().map(|t| t.len()).sum();
    code.len() - entries * 4 - p.module().table.len() * TABLE_ENTRY
}

/// Flips every single bit of several modules.
fn flip_all_bits(seed: u64) {
    let mut rng = Rng(seed);
    let mut t = Tally::default();
    for _ in 0..25 {
        let p = program(&mut rng);
        let code = compile(&p).unwrap();
        let end = tables(&p, &code);
        let mut changed = code.clone();
        for bit in 0..code.len() * 8 {
            changed[bit / 8] ^= 1 << (bit % 8);
            attack(&p, &code, end, &changed, &mut t);
            changed[bit / 8] ^= 1 << (bit % 8);
        }
    }
    println!("bits: {t:?}");
    assert!(t.accepted > 0 && t.accepted < t.tried / 2);
    assert!(t.wrong > 0, "the runs never notice wrong arithmetic");
}

#[test]
fn flipped_bits_1() {
    flip_all_bits(0x5555_1234_0000_0001);
}

#[test]
fn flipped_bits_2() {
    flip_all_bits(0x7777_1234_0000_0003);
}

/// Removes, repeats, exchanges and replaces whole instructions, so that everything still decodes.
fn rearrange(seed: u64) {
    let mut rng = Rng(seed);
    let mut t = Tally::default();
    for _ in 0..300 {
        let p = program(&mut rng);
        let code = compile(&p).unwrap();
        let end = tables(&p, &code);
        let list = instructions(&code, end).unwrap();
        let bytes = |k: usize| &code[list[k].0..list.get(k + 1).map_or(end, |n| n.0)];
        for _ in 0..200 {
            let (j, k) = (rng.below(list.len() as u32) as usize, rng.below(list.len() as u32) as usize);
            let (j, k) = (j.min(k), j.max(k));
            let mut order: Vec<&[u8]> = (0..list.len()).map(bytes).collect();
            match rng.below(4) {
                0 => {
                    order.remove(j);
                }
                1 => order.insert(k, bytes(j)),
                2 => order.swap(j, k),
                _ => order[j] = bytes(k),
            }
            let mut changed = order.concat();
            // Keep the length if possible, so that branches elsewhere stay right.
            if changed.len() != end {
                let same = (0..list.len()).filter(|x| *x != j && bytes(*x).len() == bytes(j).len()).collect::<Vec<_>>();
                if let Some(x) = same.get(rng.below(same.len().max(1) as u32) as usize) {
                    order = (0..list.len()).map(bytes).collect();
                    order[j] = bytes(*x);
                    changed = order.concat();
                }
            }
            changed.extend(&code[end..]);
            if changed != code {
                attack(&p, &code, end, &changed, &mut t);
            }
        }
    }
    println!("instructions: {t:?}");
    assert!(t.accepted > 0 && t.accepted < t.tried);
}

#[test]
fn rearranged_instructions_1() {
    rearrange(0x1357_0000_1111_0001);
}

#[test]
fn rearranged_instructions_2() {
    rearrange(0x2468_0000_1111_0005);
}
