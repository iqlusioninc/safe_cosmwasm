//! The fast interpreter must behave exactly like the reference interpreter on every valid module.
//!
//! Translated Wasm uses registers only within a block. These modules are random RIR, so they also
//! keep values in registers across blocks, calls, returns and host calls, and read cells that a
//! callee left behind.

use rir::isa::{Fmt, Inst, Op};
use rir::module::*;
use rir::*;
use std::sync::Arc;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u32) -> u32 {
        (self.next() >> 20) as u32 % n
    }
    fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }
    /// A constant that is likely to hit an edge case, or to equal another one.
    fn imm(&mut self) -> u32 {
        match self.below(6) {
            0 => 0,
            1 => u32::MAX,
            2 => 1 << self.below(32),
            3 => (self.below(9) as i32 - 4) as u32,
            4 => 0x7fff_ffff,
            _ => self.next() as u32,
        }
    }
}

const TYPES: [Type; 4] = [
    Type { params: 0, results: 0, tag: 0 },
    Type { params: 1, results: 1, tag: 0 },
    Type { params: 1, results: 1, tag: 1 },
    Type { params: 3, results: 1, tag: 0 },
];

/// Picks instructions from a few registers and cells, so that they interfere a lot.
struct Gen<'a> {
    rng: &'a mut Rng,
    regs: u32,
    slots: u32,
    outs: u32,
}

impl Gen<'_> {
    fn reg(&mut self) -> u8 {
        self.rng.below(self.regs) as u8
    }

    fn inst(&mut self) -> Inst {
        let (a, b, c, d) = (self.reg(), self.reg(), self.reg(), self.reg());
        let i = |op, a, b, c, imm| Inst { op, a, b, c, d: 0, imm };
        loop {
            match self.rng.below(20) {
                0..=4 if self.slots > 0 => return i(Op::SlotGet, a, 0, 0, self.rng.below(self.slots)),
                5..=9 if self.slots > 0 => return i(Op::SlotSet, 0, b, 0, self.rng.below(self.slots)),
                10 if self.outs > 0 => return i(Op::OutGet, a, 0, 0, self.rng.below(self.outs)),
                11 if self.outs > 0 => return i(Op::OutSet, 0, b, 0, self.rng.below(self.outs)),
                12 => return i(Op::Li, a, 0, 0, self.rng.imm()),
                13 => return i(Op::Lih, a, 0, 0, self.rng.imm()),
                14 => return i(Op::Mov, a, b, 0, 0),
                _ => {}
            }
            let op = Op::ALL[self.rng.below(Op::ALL.len() as u32) as usize];
            if op.is_terminator() {
                continue;
            }
            return match op {
                Op::SlotGet | Op::SlotSet | Op::OutGet | Op::OutSet => continue,
                Op::GlobalGet => i(op, a, 0, 0, self.rng.below(2)),
                Op::GlobalSet => i(op, 0, b, 0, self.rng.below(2)),
                // Most divisions and memory operations on random values trap. Keep them rare.
                Op::DivU | Op::DivS | Op::RemU | Op::RemS | Op::DivUW | Op::DivSW | Op::RemUW | Op::RemSW
                | Op::MemCopy | Op::MemFill | Op::MemGrow
                    if self.rng.chance(70) =>
                {
                    continue
                }
                _ => match op.fmt() {
                    Fmt::AI => i(op, a, 0, 0, self.rng.imm()),
                    Fmt::A => i(op, a, 0, 0, 0),
                    Fmt::AB => i(op, a, b, 0, 0),
                    Fmt::ABC | Fmt::UseABC => i(op, a, b, c, 0),
                    Fmt::ABI if (Op::Ld8U as u8..=Op::Ld64 as u8).contains(&(op as u8)) => {
                        i(op, a, b, 0, self.rng.below(64))
                    }
                    Fmt::ABI => i(op, a, b, 0, self.rng.imm()),
                    Fmt::ABCD => Inst { d, ..i(op, a, b, c, 0) },
                    Fmt::BCI => i(op, 0, b, c, self.rng.below(64)),
                    _ => unreachable!(),
                },
            };
        }
    }

    /// A sequence that the fast interpreter merges into one step, with operands that often overlap.
    fn idiom(&mut self) -> Vec<Inst> {
        let (a, b, c, d) = (self.reg(), self.reg(), self.reg(), self.reg());
        // Usually the second instruction uses the first one's result.
        let r = if self.rng.chance(80) { a } else { self.reg() };
        let i = |op, a, b, c, imm| Inst { op, a, b, c, d: 0, imm };
        let (k, near, far) = (self.rng.imm(), self.rng.below(200), self.rng.below(64));
        let pair = match self.rng.below(9) {
            0 => [i(Op::AddIW, a, b, 0, near), i(Op::Mov, c, d, 0, 0)],
            1 => [i(Op::AddIW, a, b, 0, near), i(Op::Ld32U, c, r, 0, far)],
            2 => [i(Op::AddIW, a, b, 0, k), i(Op::Ld64, c, r, 0, far)],
            3 => [i(Op::AddW, a, b, c, 0), i(Op::Ld8U, d, r, 0, far)],
            4 => [i(Op::Ld32U, a, b, 0, far), i(Op::St32, 0, c, r, near)],
            5 => [i(Op::Ld64, a, b, 0, far), i(Op::St64, 0, c, r, near)],
            6 => [i(Op::Xor, a, b, c, 0), i(Op::RotlI, d, r, 0, far)],
            7 => [i(Op::Mul, a, b, c, 0), if k % 2 == 0 { i(Op::Add, d, r, b, 0) } else { i(Op::Add, d, b, r, 0) }],
            _ => {
                // Known small addresses keep the memory pairs from trapping.
                return vec![i(Op::Li, a, 0, 0, near), i(Op::Li, b, 0, 0, far), i(Op::Ld64, c, a, 0, far)];
            }
        };
        pair.to_vec()
    }

    fn terminator(&mut self, target: impl Fn(&mut Rng) -> u32, tables: &mut Vec<Vec<u32>>, sigs: &[u32]) -> Inst {
        let (b, c) = (self.reg(), self.reg());
        let i = |op, b, c, imm| Inst { op, a: 0, b, c, d: 0, imm };
        let fits = |ty: u32, outs: u32| {
            let t = TYPES[ty as usize];
            t.params.max(t.results) <= outs
        };
        match self.rng.below(12) {
            0 | 9 if self.rng.chance(40) => i(Op::BrLtUW, b, c, target(self.rng)),
            0 => i(Op::Jmp, 0, 0, target(self.rng)),
            1 | 2 => {
                let f = self.rng.below(sigs.len() as u32);
                if fits(sigs[f as usize], self.outs) {
                    return i(Op::Call, 0, 0, f);
                }
                i(Op::Host, 0, 0, self.rng.below(3))
            }
            3 => {
                let ty = self.rng.below(TYPES.len() as u32);
                if fits(ty, self.outs) {
                    return i(Op::CallInd, b, 0, ty);
                }
                i(Op::Ret, 0, 0, 0)
            }
            4 | 5 => i(Op::Host, 0, 0, self.rng.below(3)),
            6 => {
                let n = 1 + self.rng.below(4);
                tables.push((0..n).map(|_| target(self.rng)).collect());
                i(Op::BrTable, b, 0, tables.len() as u32 - 1)
            }
            7 | 8 => i(if self.rng.chance(50) { Op::BrZ } else { Op::BrNz }, b, 0, target(self.rng)),
            _ => {
                let op = Op::BrEq as u32 + self.rng.below(12);
                i(Op::ALL[op as usize], b, c, target(self.rng))
            }
        }
    }
}

fn module(rng: &mut Rng) -> Module {
    let nfuncs = 1 + rng.below(4);
    let sigs: Vec<u32> = (0..nfuncs).map(|_| rng.below(TYPES.len() as u32)).collect();
    let regs = [3, 5, 10][rng.below(3) as usize];
    let (mut funcs, mut code, mut jump_tables) = (vec![], vec![], vec![]);
    for ty in &sigs {
        let t = TYPES[*ty as usize];
        let slots = t.params.max(t.results) + rng.below(5);
        let outs = rng.below(6);
        let n = 1 + rng.below(7);
        let mut blocks = vec![];
        let mut g = Gen { rng: &mut *rng, regs, slots, outs };
        for b in 0..n {
            let mut body = vec![];
            for _ in 0..g.rng.below(14) {
                if g.rng.chance(20) {
                    body.extend(g.idiom());
                } else {
                    body.push(g.inst());
                }
            }
            let end = if b + 1 == n || g.rng.chance(8) {
                if g.rng.chance(95) { Inst::new(Op::Ret, 0, 0, 0, 0) } else { Inst::new(Op::Trap, 0, 0, 0, 7) }
            } else {
                // Mostly forward, so that many runs finish.
                let target = move |r: &mut Rng| if r.chance(80) { b + 1 + r.below(n - b - 1) } else { 1 + r.below(n - 1) };
                g.terminator(target, &mut jump_tables, &sigs)
            };
            // Loops often end in an increment or a load, and a comparison of its result.
            if matches!(end.op, Op::BrLtUW | Op::BrEqW | Op::BrNeW) && g.rng.chance(60) {
                let b = g.reg();
                let k = g.rng.below(64);
                let (other, step) = (g.reg(), g.rng.imm());
                let step = if g.rng.chance(70) { step as i16 as u32 } else { step };
                let b = if end.op == Op::BrLtUW && g.rng.chance(50) {
                    body.push(Inst { op: Op::AddIW, a: other, b: other, c: 0, d: 0, imm: step });
                    end.b
                } else {
                    b
                };
                body.push(match end.op {
                    Op::BrLtUW => Inst { op: Op::AddIW, a: end.b, b, c: 0, d: 0, imm: k },
                    _ => Inst { op: Op::Ld8U, a: end.b, b, c: 0, d: 0, imm: k },
                });
                if end.op != Op::BrLtUW && end.c != end.b && g.rng.chance(70) {
                    let k = g.rng.below(3);
                    body.push(Inst { op: Op::Li, a: end.c, b: 0, c: 0, d: 0, imm: k });
                }
            }
            body.push(end);
            blocks.push(body.len() as u32);
            code.extend(body);
        }
        funcs.push(Func { ty: *ty, slots, outs, blocks });
    }
    let table = (0..4).map(|_| if rng.chance(85) { rng.below(nfuncs) } else { NULL_FUNC }).collect();
    Module {
        min_pages: 1,
        max_pages: 3,
        types: TYPES.to_vec(),
        imports: [(0, 1), (3, 0), (6, 1)]
            .iter()
            .enumerate()
            .map(|(k, (params, results))| Import { name: format!("h{k}"), params: *params, results: *results })
            .collect(),
        globals: vec![5, 0],
        funcs,
        code,
        jump_tables,
        table,
        exports: vec![],
        data: vec![],
    }
}

/// Records what the guest passes, and calls back into it.
struct Recorder {
    log: Vec<(u32, [u64; 6], u64, u64)>,
    nested: u32,
}

impl Host for Recorder {
    fn call(&mut self, vm: &mut Instance, import: u32, args: [u64; 6]) -> Result<u64, Trap> {
        let sum = vm.memory().iter().step_by(61).fold(0u64, |s, b| s.wrapping_mul(31).wrapping_add(*b as u64));
        self.log.push((import, args, vm.gas, sum));
        let n = self.log.len() as u64;
        if n % 3 == 0 && self.nested < 2 {
            self.nested += 1;
            let f = (n / 3) as u32 % vm.program().module().funcs.len() as u32;
            let params = TYPES[vm.program().module().funcs[f as usize].ty as usize].params;
            let r = vm.call(self, f, &vec![n; params as usize]);
            self.nested -= 1;
            // Even a failed nested call must leave the outer one intact.
            return Ok(r.map_or(77, |r| r.first().copied().unwrap_or(1)));
        }
        if n % 5 == 0 {
            vm.memory_mut()[n as usize] ^= 0xff;
        }
        if n > 200 {
            return Err(Trap::HostFailed);
        }
        Ok(n << 33 | n)
    }
}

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
