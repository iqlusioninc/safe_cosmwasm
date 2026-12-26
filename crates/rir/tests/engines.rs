//! The fast interpreter must behave exactly like the reference interpreter on every valid module.
//!
//! Translated Wasm uses registers only within a block. These modules are random RIR, so they also
//! keep values in registers across blocks, calls, returns and host calls, and read cells that a
//! callee left behind.

mod random;

use random::*;
use rir::*;
use std::sync::Arc;

fn compare(seed: u64, count: u32) {
    let mut rng = Rng(seed);
    let mut outcomes = std::collections::BTreeMap::<String, u32>::new();
    for k in 0..count {
        let m = module(&mut rng);
        let text: String = (0..m.funcs.len() as u32).map(|f| m.disasm(f)).collect();
        // Sometimes the slot stack runs out first, sometimes the call depth.
        let stack_cells = if k % 2 == 0 { 40 } else { 400 };
        let limits = Limits { call_depth: 20, stack_cells, ..Default::default() };
        let p = Arc::new(validate(m, &limits, &CostTable::default()).unwrap());
        for f in 0..p.module().funcs.len() as u32 {
            let params = TYPES[p.module().funcs[f as usize].ty as usize].params;
            let args: Vec<u64> = (0..params).map(|_| rng.imm() as i32 as u64).collect();
            // A small budget also checks where gas runs out.
            let gas = if rng.chance(30) { rng.below(400) as u64 } else { 20_000 };
            let run = |mut vm: Instance| {
                let mut host = Recorder { log: vec![], nested: 0 };
                let r = vm.call(&mut host, f, &args);
                // The instance must stay usable after a trap.
                vm.gas += 500;
                let again = vm.call(&mut host, f, &args);
                (r, again, vm.gas, vm.globals().to_vec(), host.log, vm.memory().to_vec())
            };
            let got = run(Instance::new(p.clone(), gas));
            let want = run(Instance::new_reference(p.clone(), gas));
            let name = got.0.as_ref().map_or_else(|t| format!("{t:?}"), |_| "returned".into());
            *outcomes.entry(name).or_default() += 1;
            if got != want {
                let first = |a: &[u8], b: &[u8]| a.iter().zip(b).position(|(x, y)| x != y);
                panic!(
                    "seed {seed} module {k} function {f} args {args:x?}\nfast {:x?}\nreference {:x?}\nmemory {:?}\n{text}",
                    (&got.0, &got.1, got.2, &got.3, &got.4),
                    (&want.0, &want.1, want.2, &want.3, &want.4),
                    first(&got.5, &want.5)
                );
            }
        }
    }
    println!("{outcomes:?}");
    assert!(outcomes["returned"] > count / 4);
}

/// The random modules must reach every operation of the fast interpreter, including merged ones.
#[test]
fn random_modules_cover_the_fast_operations() {
    let mut rng = Rng(3);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..60_000 {
        let m = module(&mut rng);
        let p = validate(m, &Limits::default(), &CostTable::default()).unwrap();
        for f in 0..p.module().funcs.len() as u32 {
            seen.extend(p.lowered(f).lines().map(|l| l.split_whitespace().nth(1).unwrap().to_string()));
        }
    }
    let missing: Vec<_> = Program::lowered_operations().into_iter().filter(|o| !seen.contains(o)).collect();
    assert!(missing.is_empty(), "never generated: {missing:?}");
}

/// `ENGINE_MODULES` sets how many modules each of the four tests runs.
fn count() -> u32 {
    std::env::var("ENGINE_MODULES").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000)
}

#[test]
fn random_modules_1() {
    compare(0x9e37_79b9_7f4a_7c15, count());
}

#[test]
fn random_modules_2() {
    compare(0xdead_beef_1234_5678, count());
}

#[test]
fn random_modules_3() {
    compare(0x0123_4567_89ab_cdef, count());
}

#[test]
fn random_modules_4() {
    compare(0xfeed_face_cafe_f00d, count());
}
