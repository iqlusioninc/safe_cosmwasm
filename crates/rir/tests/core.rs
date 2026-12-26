//! Tests for rules the Wasm suite does not reach: gas, limits, trap order, validation and robustness.

use rir::isa::{Inst, Op};
use rir::module::*;
use rir::*;
use std::sync::Arc;

fn i(op: Op, a: u8, b: u8, c: u8, imm: i32) -> Inst {
    Inst::new(op, a, b, c, imm as u32)
}

/// Builds a module with one function from its blocks.
fn module(ty: Type, slots: u32, outs: u32, blocks: &[&[Inst]]) -> Module {
    Module {
        min_pages: 1,
        max_pages: 2,
        types: vec![ty],
        funcs: vec![Func { ty: 0, slots, outs, blocks: blocks.iter().map(|b| b.len() as u32).collect() }],
        code: blocks.concat(),
        exports: vec![("f".into(), 0)],
        ..Default::default()
    }
}

const UNARY: Type = Type { params: 1, results: 1, tag: 0 };

/// The example from the spec: the sum of 1 to n.
fn sum() -> Module {
    module(UNARY, 1, 0, &[
        &[i(Op::SlotGet, 1, 0, 0, 0), i(Op::Li, 0, 0, 0, 0), i(Op::BrZ, 0, 1, 0, 2)],
        &[i(Op::Add, 0, 0, 1, 0), i(Op::AddI, 1, 1, 0, -1), i(Op::BrNz, 0, 1, 0, 1)],
        &[i(Op::SlotSet, 0, 0, 0, 0), i(Op::Ret, 0, 0, 0, 0)],
    ])
}

fn program(m: Module) -> Arc<Program> {
    Arc::new(validate(m, &Limits::default(), &CostTable::default()).unwrap())
}

fn reject(m: Module) -> String {
    validate(m, &Limits::default(), &CostTable::default()).unwrap_err()
}

fn from_wat(text: &str, limits: &Limits) -> Arc<Program> {
    let m = translate(&wat::parse_str(text).unwrap(), limits).unwrap();
    Arc::new(validate(m, limits, &CostTable::default()).unwrap())
}

/// Calls an export in both interpreters, which must agree on everything visible from outside.
fn call(p: &Arc<Program>, gas: u64, name: &str, args: &[u64]) -> (Result<Vec<u64>, Trap>, u64) {
    both(p, gas, p.module().export(name).unwrap(), args)
}

#[track_caller]
fn both(p: &Arc<Program>, gas: u64, func: u32, args: &[u64]) -> (Result<Vec<u64>, Trap>, u64) {
    let mut fast = Instance::new(p.clone(), gas);
    let mut slow = Instance::new_reference(p.clone(), gas);
    let got = fast.call(&mut NoHost, func, args);
    let want = slow.call(&mut NoHost, func, args);
    assert_eq!((&got, fast.gas), (&want, slow.gas), "result and gas");
    assert_eq!(fast.globals(), slow.globals());
    assert!(fast.memory() == slow.memory(), "memory differs");
    (got, fast.gas)
}

#[test]
fn spec_example_and_exact_gas() {
    let p = program(sum());
    let (r, left) = call(&p, 1_000_000, "f", &[1000]);
    assert_eq!(r, Ok(vec![500_500]));
    let used = 1_000_000 - left;
    // Entry 1+1+2, loop 1+1+2 per iteration, exit 1+6. The frame holds only the argument.
    assert_eq!(used, 4 + 1000 * 4 + 7);
    // Exactly enough succeeds with nothing left. One less traps, and gas is then 0.
    assert_eq!(call(&p, used, "f", &[1000]), (Ok(vec![500_500]), 0));
    assert_eq!(call(&p, used - 1, "f", &[1000]), (Err(Trap::OutOfGas), 0));
}

#[test]
fn validation_rules() {
    let edit = |f: &dyn Fn(&mut Module)| {
        let mut m = sum();
        f(&mut m);
        reject(m)
    };
    assert_eq!(edit(&|m| m.code[5].imm = 0), "branch to entry block");
    assert_eq!(edit(&|m| m.code[5].imm = 3), "branch target out of range");
    assert_eq!(edit(&|m| m.code[0].imm = 1), "slot out of range");
    assert_eq!(edit(&|m| m.code[0].a = 10), "non-canonical instruction");
    assert_eq!(edit(&|m| m.code[0].b = 1), "non-canonical instruction");
    assert_eq!(edit(&|m| m.funcs[0].slots = 0), "slots smaller than signature");
    assert_eq!(edit(&|m| m.funcs[0].blocks = vec![3, 3, 0, 2]), "empty block");
    assert_eq!(edit(&|m| m.funcs[0].blocks = vec![6, 2]), "terminator must be last in block");
    // Turn the last block's exit into a conditional branch.
    assert_eq!(edit(&|m| m.code[7] = i(Op::BrZ, 0, 0, 0, 1)), "last block falls through");
    assert_eq!(edit(&|m| m.code.push(i(Op::Ret, 0, 0, 0, 0))), "code outside any function");
    assert_eq!(edit(&|m| m.code[7] = i(Op::Trap, 0, 0, 0, 1)), "trap code");
    assert_eq!(edit(&|m| m.code[7] = i(Op::Call, 0, 0, 0, 0)), "outs too small for call");
    assert_eq!(edit(&|m| m.types.push(UNARY)), "duplicate type");
    assert_eq!(edit(&|m| m.jump_tables.push(vec![1])), "unused jump table");
    assert_eq!(edit(&|m| m.data.push(Data { offset: 65535, bytes: vec![0; 2] })), "data segment outside initial memory");
    assert_eq!(edit(&|m| m.max_pages = 513), "memory limit");
    let mut bytes = sum().encode();
    assert_eq!(Module::decode(&bytes), Ok(sum()));
    bytes.push(0);
    assert_eq!(Module::decode(&bytes), Err("trailing bytes"));
}

#[test]
fn call_checks_run_in_order() {
    // f calls itself forever with an 8-cell frame.
    let m = module(Type { params: 0, results: 0, tag: 0 }, 8, 0, &[&[i(Op::Call, 0, 0, 0, 0)], &[i(Op::Ret, 0, 0, 0, 0)]]);
    let run = |depth, cells, gas| {
        let l = Limits { call_depth: depth, stack_cells: cells, ..Default::default() };
        call(&Arc::new(validate(m.clone(), &l, &CostTable::default()).unwrap()), gas, "f", &[])
    };
    let frame_gas = 6 + 8;
    // Depth, slots and gas all fail on the fifth call: depth wins, then slots.
    assert_eq!(run(4, 32, 4 * frame_gas), (Err(Trap::CallDepth), 0));
    assert_eq!(run(9, 32, 4 * frame_gas), (Err(Trap::SlotStack), 0));
    assert_eq!(run(9, 99, 4 * frame_gas), (Err(Trap::OutOfGas), 0));
}

#[test]
fn indirect_calls_compare_full_signatures() {
    // Both signatures use one cell in and one cell out. Wasm still tells them apart.
    let p = from_wat(
        r#"(module
            (type $i32 (func (param i32) (result i32)))
            (type $i64 (func (param i64) (result i64)))
            (table 3 funcref) (elem (i32.const 0) $f)
            (func $f (type $i32) (local.get 0))
            (func (export "same") (param i32) (result i32) (call_indirect (type $i32) (i32.const 7) (local.get 0)))
            (func (export "other") (param i32) (result i64) (call_indirect (type $i64) (i64.const 7) (local.get 0))))"#,
        &Limits::default(),
    );
    assert_eq!(call(&p, 1000, "same", &[0]).0, Ok(vec![7]));
    assert_eq!(call(&p, 1000, "other", &[0]).0, Err(Trap::TypeMismatch));
    assert_eq!(call(&p, 1000, "same", &[1]).0, Err(Trap::NullFunction));
    assert_eq!(call(&p, 1000, "same", &[3]).0, Err(Trap::TableOutOfBounds));
}

#[test]
fn if_without_else_in_a_loop_does_not_drift() {
    // The shape behind GHSA-v2h8-j899-r676: a typed `if` with a parameter and no `else`.
    let p = from_wat(
        r#"(module (func (export "f") (param $n i32) (result i32) (local $s i32)
            (loop $l
                (local.get $s) (i32.const 3) (local.get $n) (i32.and (local.get $n) (i32.const 1))
                (if (param i32 i32) (result i32 i32) (then (i32.const 1) (i32.add)))
                (i32.add) (i32.add) (local.set $s)
                (br_if $l (local.tee $n (i32.sub (local.get $n) (i32.const 1)))))
            (local.get $s)))"#,
        &Limits::default(),
    );
    let want: u32 = (1..=100_000u32).fold(0, |s, n| s.wrapping_add(3).wrapping_add(n + (n & 1)));
    assert_eq!(call(&p, u64::MAX, "f", &[100_000]).0, Ok(vec![want as u64]));
}

#[test]
fn long_blocks_are_split() {
    let mut body = String::from("(local.get 0)");
    for k in 0..5_000 {
        body += &format!("(i32.const {k}) (local.get 0) (i32.xor) (i32.add)");
    }
    let text = format!(r#"(module (func (export "f") (param i32) (result i32) {body}))"#);
    let p = from_wat(&text, &Limits::default());
    let want = (0..5_000u32).fold(77, |s: u32, k| s.wrapping_add(k ^ 77));
    assert_eq!(call(&p, 1 << 20, "f", &[77]).0, Ok(vec![want as u64]));

    // The same with a deep operand stack, where splitting has to write many values home.
    let n = 900;
    let push: String = (0..n).map(|k| format!("(i32.add (local.get 0) (i32.const {k}))")).collect();
    let text = format!(r#"(module (func (export "f") (param i32) (result i32) {push} {}))"#, "(i32.sub)".repeat(n - 1));
    let p = from_wat(&text, &Limits::default());
    let want = (0..n as u32 - 1).rev().fold(5 + n as u32 - 1, |acc, k| (5 + k).wrapping_sub(acc));
    assert_eq!(call(&p, 1 << 20, "f", &[5]).0, Ok(vec![want as u64]));
}

/// A branch that carries many values over dropped ones, with more values than registers.
/// Spills during the copy must not overwrite values that were already copied.
#[test]
fn branch_values_survive_spills() {
    for n in 1..=24usize {
        let results = "i32 ".repeat(n);
        let values: String = (0..n).map(|k| format!("(i32.mul (local.get 0) (i32.const {}))", k + 3)).collect();
        // Weigh each result differently to notice any mix-up.
        let sets: String = (0..n).rev().map(|k| format!("(local.set 1) (local.set 2 (i32.add (i32.mul (local.get 2) (i32.const 31)) (i32.add (local.get 1) (i32.const {k}))))")).collect();
        for drop in 1..4 {
            let extra: String = (0..drop).map(|k| format!("(i32.add (local.get 0) (i32.const {}))", 1000 + k)).collect();
            for br in ["(br 0)", "(br_if 0 (local.get 0)) (unreachable)", "(br_table 0 0 (local.get 0))"] {
                let text = format!(
                    r#"(module (func (export "f") (param i32) (result i32) (local i32 i32)
                        (block (result {results}) {extra} {values} {br}) {sets} (local.get 2)))"#
                );
                let limits = Limits { results: 100, ..Default::default() };
                let p = from_wat(&text, &limits);
                let want = (0..n as u32).rev().fold(0u32, |acc, k| acc.wrapping_mul(31).wrapping_add(7 * (k + 3) + k));
                assert_eq!(call(&p, 1 << 20, "f", &[7]).0, Ok(vec![want as u64]), "n={n} drop={drop} {br}");
            }
        }
    }
}

/// Operands below a branch target stay live, although the branch leaves the block they are used after.
#[test]
fn branches_keep_operands_below_the_target() {
    let p = from_wat(
        r#"(module (func (export "f") (param i32) (result i32)
            (i32.add (i32.mul (local.get 0) (i32.const 3))
                (i32.add (i32.const 100) (block (result i32) (i32.add (i32.const 4) (br 0 (i32.const 8))))))))"#,
        &Limits::default(),
    );
    assert_eq!(call(&p, 1000, "f", &[7]).0, Ok(vec![129]));
}

/// The fast interpreter chains function calls that the compiler usually turns into jumps. Without
/// that, as in unoptimized builds, a chain must still end before it fills the stack.
#[test]
fn long_runs_use_little_native_stack() {
    let body = "(local.set 1 (i32.add (i32.xor (local.get 1) (local.get 0)) (i32.const 7)))".repeat(3000);
    let text = format!(
        r#"(module (func (export "f") (param i32) (result i32) (local i32)
            (loop $l {body} (br_if $l (local.tee 0 (i32.sub (local.get 0) (i32.const 1)))))
            (local.get 1)))"#
    );
    let p = from_wat(&text, &Limits::default());
    let run = move || {
        let want = (1..=20u32).rev().fold(0, |s, n| (0..3000).fold(s, |s: u32, _| (s ^ n).wrapping_add(7)));
        assert_eq!(call(&p, 1 << 30, "f", &[20]).0, Ok(vec![want as u64]));
    };
    std::thread::Builder::new().stack_size(1 << 20).spawn(run).unwrap().join().unwrap();
}

#[test]
fn memory_growth_stops_at_the_limit() {
    let p = from_wat(
        r#"(module (memory 1) (func (export "grow") (param i32) (result i32) (memory.grow (local.get 0))))"#,
        &Limits::default(),
    );
    let mut vm = Instance::new(p.clone(), u64::MAX);
    let mut grow = |n: u64| vm.call(&mut NoHost, 0, &[n]).unwrap()[0] as u32 as i32;
    assert_eq!((grow(511), grow(1), grow(0), grow(u32::MAX as u64)), (1, -1, 512, -1));
}

/// Host functions that call back into the guest must not disturb the frames below.
#[test]
fn host_reentry_preserves_the_caller() {
    struct Reenter(u32);
    impl Host for Reenter {
        fn call(&mut self, vm: &mut Instance, _: u32, args: [u64; 6]) -> Result<u64, Trap> {
            if args[0] == 0 {
                return Ok(0);
            }
            let f = self.0;
            Ok(vm.call(self, f, &[args[0] - 1])?[0] + 1)
        }
    }
    let p = from_wat(
        r#"(module (import "env" "h" (func $h (param i32) (result i32)))
            (func (export "f") (param i32) (result i32) (local i32)
                (local.set 1 (i32.mul (local.get 0) (i32.const 10)))
                (i32.add (i32.mul (local.get 0) (i32.const 100)) (call $h (local.get 0)))
                (i32.sub (i32.add (local.get 1)) (i32.mul (local.get 0) (i32.const 10)))))"#,
        &Limits::default(),
    );
    let f = p.module().export("f").unwrap();
    let mut vm = Instance::new(p.clone(), 1 << 20);
    // f(n) = 100n + h(n), h(n) = f(n - 1) + 1
    assert_eq!(vm.call(&mut Reenter(f), f, &[5]), Ok(vec![1505]));
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Damaged modules are either rejected or run safely. Nothing may panic.
#[test]
fn damaged_modules_never_panic() {
    let wasm = wat::parse_str(
        r#"(module (memory 1) (table 4 funcref) (elem (i32.const 0) $g $f)
            (global $x (mut i32) (i32.const 5)) (data (i32.const 8) "hello")
            (func $g (export "g") (param i32) (result i32) (global.set $x (local.get 0)) (i32.load (local.get 0)))
            (func $f (export "f") (param i32) (result i32) (local i64)
                (loop $l
                    (local.set 1 (i64.add (local.get 1) (i64.extend_i32_u (local.get 0))))
                    (i32.store offset=4 (local.get 0) (i32.wrap_i64 (local.get 1)))
                    (block $b (block $a (br_table $a $b $a (local.get 0))) (drop (call $g (local.get 0))))
                    (br_if $l (local.tee 0 (i32.sub (local.get 0) (i32.const 1)))))
                (call_indirect (param i32) (result i32) (global.get $x) (i32.const 0))))"#,
    )
    .unwrap();
    let good = translate(&wasm, &Limits::default()).unwrap().encode();
    let mut rng = Rng(42);
    let (mut decoded, mut valid) = (0, 0);
    for _ in 0..200_000 {
        let mut b = good.clone();
        for _ in 0..1 + rng.next() % 3 {
            let at = rng.next() as usize % b.len();
            b[at] = if rng.next() % 2 == 0 { b[at] ^ 1 << (rng.next() % 8) } else { rng.next() as u8 };
        }
        let Ok(m) = Module::decode(&b) else { continue };
        decoded += 1;
        // Decoding accepts one encoding per module.
        assert_eq!(m.encode(), b);
        let Ok(p) = validate(m, &Limits::default(), &CostTable::default()) else { continue };
        valid += 1;
        let p = Arc::new(p);
        for f in 0..p.module().funcs.len() as u32 {
            let ty = p.module().types[p.module().funcs[f as usize].ty as usize];
            let _ = both(&p, 2_000, f, &vec![3; ty.params as usize]);
        }
    }
    println!("decoded {decoded}, valid {valid}");
    assert!(valid > 1_000);
}

/// Damaged Wasm is rejected without a panic, or yields a valid module.
#[test]
fn damaged_wasm_never_panics() {
    let good = rir::translate::SOFTFLOAT_WASM;
    let mut rng = Rng(7);
    let mut ok = 0;
    for _ in 0..3_000 {
        let mut b = good.to_vec();
        for _ in 0..1 + rng.next() % 2 {
            let at = rng.next() as usize % b.len();
            b[at] = rng.next() as u8;
        }
        if let Ok(m) = translate(&b, &Limits::default()) {
            validate(m, &Limits::default(), &CostTable::default()).unwrap();
            ok += 1;
        }
    }
    assert!(ok > 100);
}
