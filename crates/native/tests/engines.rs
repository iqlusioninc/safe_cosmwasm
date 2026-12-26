//! Native code must behave exactly like the reference interpreter on every valid module.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

#[path = "../../rir/tests/random/mod.rs"]
mod random;

use random::*;
use rir::isa::{Fmt, Inst, Op};
use rir::module::*;
use rir::*;
use rir_native::*;
use std::sync::Arc;

type Log = Vec<(u32, [u64; 6], u64, u64)>;
type Outcome = (Result<Vec<u64>, Trap>, Result<Vec<u64>, Trap>, u64, Vec<u64>, Log, Vec<u8>);

/// Runs a function twice, because an instance must stay usable after a trap.
fn run(vm: &mut dyn Vm, f: u32, args: &[u64]) -> Outcome {
    let mut host = Recorder { log: vec![], nested: 0 };
    let r = vm.call(&mut host, f, args);
    vm.set_gas(vm.gas() + 500);
    let again = vm.call(&mut host, f, args);
    (r, again, vm.gas(), vm.globals().to_vec(), host.log, vm.memory().to_vec())
}

fn compare(seed: u64) {
    let count = std::env::var("ENGINE_MODULES").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    let mut rng = Rng(seed);
    let mut outcomes = std::collections::BTreeMap::<String, u32>::new();
    for k in 0..count {
        let m = module(&mut rng);
        let text: String = (0..m.funcs.len() as u32).map(|f| m.disasm(f)).collect();
        let stack_cells = if k % 2 == 0 { 40 } else { 400 };
        let limits = Limits { call_depth: 20, stack_cells, ..Default::default() };
        let p = Arc::new(validate(m, &limits, &CostTable::default()).unwrap());
        let native = NativeModule::new(p.clone()).unwrap_or_else(|e| panic!("seed {seed} module {k}: {e}\n{text}"));
        let native = Arc::new(native);
        for f in 0..p.module().funcs.len() as u32 {
            let params = p.funcs()[f as usize].params;
            let args: Vec<u64> = (0..params).map(|_| rng.imm() as i32 as u64).collect();
            let gas = if rng.chance(30) { rng.below(400) as u64 } else { 20_000 };
            let got = run(&mut NativeInstance::new(native.clone(), gas).unwrap(), f, &args);
            let want = run(&mut Instance::new_reference(p.clone(), gas), f, &args);
            let name = got.0.as_ref().map_or_else(|t| format!("{t:?}"), |_| "returned".into());
            *outcomes.entry(name).or_default() += 1;
            if got != want {
                panic!(
                    "seed {seed} module {k} function {f} args {args:x?}\nnative {:x?}\nreference {:x?}\nmemory {:?}\n{text}",
                    (&got.0, &got.1, got.2, &got.3, &got.4),
                    (&want.0, &want.1, want.2, &want.3, &want.4),
                    got.5.iter().zip(&want.5).position(|(x, y)| x != y)
                );
            }
        }
    }
    println!("{outcomes:?}");
    assert!(outcomes["returned"] > count / 4);
}

#[test]
fn random_modules_1() {
    compare(0x9e37_79b9_7f4a_7c15);
}

#[test]
fn random_modules_2() {
    compare(0xdead_beef_1234_5678);
}

#[test]
fn random_modules_3() {
    compare(0x0123_4567_89ab_cdef);
}

#[test]
fn random_modules_4() {
    compare(0xfeed_face_cafe_f00d);
}

const EDGES: [u64; 14] = [
    0, 1, 2, 31, 63, 64, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 0x1_0000_0000,
    0x7fff_ffff_ffff_ffff, 0x8000_0000_0000_0000, 0xffff_ffff_ffff_fffe, 0xffff_ffff_ffff_ffff,
];

/// Runs every template on all pairs of edge values, with every way in which its registers can
/// coincide, and compares all ten registers afterwards.
#[test]
fn every_template_with_edge_values() {
    // Which of a, b, c and d are the same register. Includes r0, r9 and others whose machine
    // registers are special in some encodings.
    let mut rng = Rng(77);
    let mut shapes: Vec<[u8; 4]> = vec![
        [0, 1, 2, 3], [1, 0, 2, 3], [1, 2, 0, 3], [0, 0, 1, 1], [0, 1, 0, 0], [1, 0, 0, 2], [0, 0, 0, 0],
        [2, 2, 2, 2], [9, 4, 8, 9], [4, 9, 9, 4], [3, 3, 9, 0], [9, 3, 9, 1], [5, 6, 7, 5], [8, 8, 0, 9],
    ];
    shapes.extend((0..30).map(|_| std::array::from_fn(|_| rng.below(10) as u8)));
    let mut runs = 0;
    for op in Op::ALL.iter().copied().filter(|o| !matches!(o, Op::Call | Op::CallInd | Op::Host | Op::BrTable)) {
        for s in &shapes {
            let imms: Vec<u32> = match op.fmt() {
                Fmt::BrB | Fmt::BrBC => vec![2],
                Fmt::I if op == Op::Trap => vec![6, 7, 11],
                Fmt::I => vec![2],
                Fmt::BCI => vec![0, 5, 127, 128, 65530, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff],
                Fmt::ABI if (Op::Ld8U as u8..=Op::Ld64 as u8).contains(&(op as u8)) => {
                    vec![0, 5, 127, 128, 65530, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff]
                }
                _ if matches!(op, Op::SlotGet | Op::SlotSet) => vec![0, 9, 25, 26],
                _ if matches!(op, Op::OutGet | Op::OutSet) => vec![0, 3],
                _ if matches!(op, Op::GlobalGet | Op::GlobalSet) => vec![0, 2],
                Fmt::AI | Fmt::ABI => {
                    vec![0, 1, 31, 32, 63, 64, 127, 128, 0x7fff_ffff, 0x8000_0000, 0xffff_ff80, 0xffff_ff7f, 0xffff_ffff]
                }
                _ => vec![0],
            };
            for imm in imms {
                let keep = |used: bool, r: u8| if used { r } else { 0 };
                let (a, b, c, d) = match op.fmt() {
                    Fmt::AI | Fmt::A => (true, false, false, false),
                    Fmt::AB | Fmt::ABI => (true, true, false, false),
                    Fmt::ABC | Fmt::UseABC => (true, true, true, false),
                    Fmt::ABCD => (true, true, true, true),
                    Fmt::BCI | Fmt::BrBC => (false, true, true, false),
                    Fmt::BI | Fmt::BrB => (false, true, false, false),
                    Fmt::I | Fmt::None => (false, false, false, false),
                };
                let tested = Inst { op, a: keep(a, s[0]), b: keep(b, s[1]), c: keep(c, s[2]), d: keep(d, s[3]), imm };
                one_template(tested, &mut runs);
            }
        }
    }
    println!("{runs} runs");
}

/// Loads the ten registers from slots, runs the instruction and stores them again. Slot 10 tells
/// which way a branch went.
fn one_template(i: Inst, runs: &mut u32) {
    let get = |r: u8| Inst::new(Op::SlotGet, r, 0, 0, r as u32);
    let set = |r: u8| Inst::new(Op::SlotSet, 0, r, 0, r as u32);
    let ret = Inst::new(Op::Ret, 0, 0, 0, 0);
    let mut code: Vec<Inst> = (0..10).map(get).collect();
    let mut blocks = vec![];
    code.push(i);
    if i.op.is_terminator() {
        blocks.push(code.len() as u32);
        for way in 1..=2 {
            let start = code.len();
            code.extend((0..10).map(set));
            code.extend([Inst::new(Op::Li, 0, 0, 0, way), Inst::new(Op::SlotSet, 0, 0, 0, 10), ret]);
            blocks.push((code.len() - start) as u32);
        }
    } else {
        code.extend((0..10).map(set));
        code.push(ret);
        blocks.push(code.len() as u32);
    }
    let m = Module {
        min_pages: 1,
        max_pages: 4,
        types: vec![Type { params: 10, results: 11, tag: 0 }],
        imports: vec![],
        globals: vec![7, 8, 9],
        funcs: vec![Func { ty: 0, slots: 27, outs: 4, blocks }],
        code,
        jump_tables: vec![],
        table: vec![],
        exports: vec![],
        data: vec![Data { offset: 0, bytes: (0..=255).collect() }, Data { offset: 65500, bytes: (0..36).map(|k| 200 + k).collect() }],
    };
    let limits = Limits { results: 11, stack_cells: 100, ..Default::default() };
    let p = Arc::new(validate(m, &limits, &CostTable::default()).unwrap_or_else(|e| panic!("{i}: {e}")));
    let native = Arc::new(NativeModule::new(p.clone()).unwrap_or_else(|e| panic!("{i}: {e}")));
    let mut fast = NativeInstance::new(native, u64::MAX).unwrap();
    let mut slow = Instance::new_reference(p, u64::MAX);
    let memory = matches!(i.op.fmt(), Fmt::BCI | Fmt::UseABC)
        || (Op::Ld8U as u8..=Op::Ld64 as u8).contains(&(i.op as u8));
    // Addresses near the end of memory, and one that needs its upper half ignored.
    let addresses = [0, 3, 65528, 65529, 65535, 65536, 0xffff_ffff, 0x5_0000_0010];
    let left: &[u64] = if memory { &addresses } else { &EDGES };
    for x in left {
        for y in &EDGES {
            // Registers that the instruction does not read hold other values.
            let mut args: Vec<u64> = (0..10).map(|k| 0x1111_1111_1111_1111 * (k + 1)).collect();
            args[i.d as usize] = *y;
            args[i.c as usize] = *y;
            args[i.b as usize] = *x;
            if i.op.fmt() == Fmt::UseABC {
                args[i.a as usize] = *y;
            }
            let got = fast.call(&mut NoHost, 0, &args);
            let want = slow.call(&mut NoHost, 0, &args);
            assert_eq!(got, want, "{i} with {args:x?}");
            assert_eq!((fast.gas(), fast.globals()), (slow.gas, slow.globals()), "{i} with {args:x?}");
            assert!(fast.memory() == slow.memory(), "{i} with {args:x?}: memory");
            *runs += 1;
        }
    }
}
