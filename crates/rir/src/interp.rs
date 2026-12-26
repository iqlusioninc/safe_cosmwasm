//! Contract instances, and the reference interpreter, whose behavior defines consensus results.
//!
//! The reference interpreter follows the instruction set one to one. Normal execution uses the
//! fast interpreter in `fast.rs`, which must give the same results.

use crate::fast;
use crate::isa::{Inst, Op};
use crate::lower::WINDOW;
use crate::module::{NULL_FUNC, PAGE};
use crate::validate::Program;
use std::sync::Arc;

/// Reasons a contract stops. The discriminants are the consensus trap codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Trap {
    OutOfGas = 1,
    CallDepth = 2,
    SlotStack = 3,
    MemoryOutOfBounds = 4,
    DivisionByZero = 5,
    IntegerOverflow = 6,
    Unreachable = 7,
    TableOutOfBounds = 8,
    NullFunction = 9,
    TypeMismatch = 10,
    InvalidConversion = 11,
    InvalidHandle = 12,
    HostFailed = 13,
}

impl std::fmt::Display for Trap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "trap {}: {:?}", *self as u8, self)
    }
}

impl std::error::Error for Trap {}

/// A running contract, as its host sees it. The interpreters and native code all implement this.
pub trait Vm {
    fn program(&self) -> &Arc<Program>;
    fn memory(&self) -> &[u8];
    fn memory_mut(&mut self) -> &mut [u8];
    fn globals(&self) -> &[u64];
    fn gas(&self) -> u64;
    fn set_gas(&mut self, gas: u64);
    /// Calls a function by index. Used by the embedder, and by hosts for re-entry.
    ///
    /// # Panics
    /// If the function does not exist or the argument count is wrong.
    fn call(&mut self, host: &mut dyn Host, func: u32, args: &[u64]) -> Result<Vec<u64>, Trap>;

    /// Deducts gas, or takes all that is left and traps.
    fn charge(&mut self, amount: u64) -> Result<(), Trap> {
        let mut gas = self.gas();
        let r = charge(&mut gas, amount);
        self.set_gas(gas);
        r
    }
}

impl Vm for Instance {
    fn program(&self) -> &Arc<Program> {
        self.program()
    }
    fn memory(&self) -> &[u8] {
        self.memory()
    }
    fn memory_mut(&mut self) -> &mut [u8] {
        self.memory_mut()
    }
    fn globals(&self) -> &[u64] {
        self.globals()
    }
    fn gas(&self) -> u64 {
        self.gas
    }
    fn set_gas(&mut self, gas: u64) {
        self.gas = gas;
    }
    fn call(&mut self, host: &mut dyn Host, func: u32, args: &[u64]) -> Result<Vec<u64>, Trap> {
        self.call(host, func, args)
    }
}

/// Host functions. A host may call back into the guest with [`Vm::call`].
pub trait Host {
    /// `args` holds the declared parameters, then zeros.
    /// Returns the value for r0. Ignored if the import declares no result.
    fn call(&mut self, vm: &mut dyn Vm, import: u32, args: [u64; 6]) -> Result<u64, Trap>;
}

/// A host for modules without imports.
pub struct NoHost;

impl Host for NoHost {
    fn call(&mut self, _: &mut dyn Vm, _: u32, _: [u64; 6]) -> Result<u64, Trap> {
        Err(Trap::HostFailed)
    }
}

#[derive(Clone, Copy)]
struct Frame {
    /// Global index of the block to continue at.
    block: u32,
    func: u32,
}

pub struct Instance {
    prog: Arc<Program>,
    reference: bool,
    pub(crate) memory: Vec<u8>,
    pub(crate) globals: Vec<u64>,
    /// The slot stack, and room for one window behind it.
    pub(crate) slots: Vec<u64>,
    /// First cell not used by an active frame. Only meaningful between guest runs.
    pub(crate) top: usize,
    pub(crate) depth: u32,
    pub gas: u64,
}

impl Instance {
    pub fn new(prog: Arc<Program>, gas: u64) -> Self {
        let m = &prog.module;
        let mut memory = vec![0; (m.min_pages as u64 * PAGE) as usize];
        for d in &m.data {
            let o = d.offset as usize;
            memory[o..o + d.bytes.len()].copy_from_slice(&d.bytes);
        }
        let globals = m.globals.clone();
        let slots = vec![0; prog.limits.stack_cells as usize + WINDOW];
        Instance { prog, reference: false, memory, globals, slots, top: 0, depth: 0, gas }
    }

    /// Like [`Instance::new`], but runs the slow reference interpreter.
    pub fn new_reference(prog: Arc<Program>, gas: u64) -> Self {
        Instance { reference: true, ..Self::new(prog, gas) }
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.prog
    }

    pub fn memory(&self) -> &[u8] {
        &self.memory
    }

    pub fn memory_mut(&mut self) -> &mut [u8] {
        &mut self.memory
    }

    pub fn globals(&self) -> &[u64] {
        &self.globals
    }

    /// Deducts gas, or takes all that is left and traps.
    pub fn charge(&mut self, amount: u64) -> Result<(), Trap> {
        charge(&mut self.gas, amount)
    }

    /// Calls a function by index. Used by the embedder, and by hosts for re-entry.
    ///
    /// # Panics
    /// If the function does not exist or the argument count is wrong.
    pub fn call(&mut self, host: &mut dyn Host, func: u32, args: &[u64]) -> Result<Vec<u64>, Trap> {
        let f = self.prog.funcs[func as usize];
        assert_eq!(args.len(), f.params as usize, "argument count");
        let (depth, top) = (self.depth, self.top);
        let prog = self.prog.clone();
        let r = if self.reference {
            self.run(&prog, host, func, args)
        } else {
            fast::run(self, &prog, host, func, args)
        };
        self.depth = depth;
        self.top = top;
        r?;
        Ok(self.slots[top..top + f.results as usize].to_vec())
    }

    fn run(&mut self, prog: &Program, host: &mut dyn Host, func: u32, args: &[u64]) -> Result<(), Trap> {
        let mut fp = self.top;
        if fp + args.len() > prog.limits.stack_cells as usize {
            return Err(if self.depth >= prog.limits.call_depth { Trap::CallDepth } else { Trap::SlotStack });
        }
        self.slots[fp..fp + args.len()].copy_from_slice(args);
        let mut func = func;
        let mut info = prog.funcs[func as usize];
        let mut pc = enter(prog, &mut self.slots, &mut self.gas, &mut self.depth, func, fp)? as usize;
        // The guest's state lives in locals while it runs. It goes back into `self` around host
        // calls, which may re-enter, and when the run ends.
        let mut gas = self.gas;
        let mut memory = std::mem::take(&mut self.memory);
        let mut slots = std::mem::take(&mut self.slots);
        // Global index of the current block.
        let mut cur = info.entry;
        // Sixteen entries so that a masked register number needs no bounds check.
        let mut r = [0u64; 16];
        let mut frames: Vec<Frame> = Vec::new();

        macro_rules! reg {
            ($i:expr) => {
                r[($i & 15) as usize]
            };
        }
        // Enters a block that is not a function entry.
        macro_rules! goto {
            ($b:expr) => {{
                cur = $b;
                let b = prog.blocks[cur as usize];
                if gas < b.cost {
                    gas = 0;
                    break Err(Trap::OutOfGas);
                }
                gas -= b.cost;
                pc = b.start as usize;
                continue;
            }};
        }
        // Blocks are stored in order, so falling through means the next index.
        macro_rules! next {
            () => {
                goto!(cur + 1)
            };
        }

        // Unwraps, or leaves the loop with the trap.
        macro_rules! check {
            ($e:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(t) => break Err(t),
                }
            };
        }

        let result = loop {
            let i: Inst = prog.code[pc];
            macro_rules! bin {
                ($f:expr) => {{
                    let f: fn(u64, u64) -> u64 = $f;
                    reg!(i.a) = f(reg!(i.b), reg!(i.c));
                }};
            }
            macro_rules! binw {
                ($f:expr) => {{
                    let f: fn(u32, u32) -> u32 = $f;
                    reg!(i.a) = f(reg!(i.b) as u32, reg!(i.c) as u32) as u64;
                }};
            }
            macro_rules! imm {
                ($f:expr) => {{
                    let f: fn(u64, u64) -> u64 = $f;
                    reg!(i.a) = f(reg!(i.b), i.imm as i32 as i64 as u64);
                }};
            }
            macro_rules! immw {
                ($f:expr) => {{
                    let f: fn(u32, u32) -> u32 = $f;
                    reg!(i.a) = f(reg!(i.b) as u32, i.imm) as u64;
                }};
            }
            macro_rules! un {
                ($f:expr) => {{
                    let f: fn(u64) -> u64 = $f;
                    reg!(i.a) = f(reg!(i.b));
                }};
            }
            macro_rules! ld {
                ($t:ty, $wide:ty) => {{
                    let v = <$t>::from_le_bytes(check!(load(&memory, reg!(i.b), i.imm)));
                    reg!(i.a) = v as $wide as u64;
                }};
            }
            macro_rules! st {
                ($t:ty) => {
                    check!(store(&mut memory, reg!(i.b), i.imm, (reg!(i.c) as $t).to_le_bytes()))
                };
            }
            macro_rules! br {
                ($c:expr) => {{
                    if $c {
                        goto!(i.imm)
                    } else {
                        next!()
                    }
                }};
            }
            macro_rules! brc {
                ($f:expr) => {{
                    let f: fn(u64, u64) -> bool = $f;
                    br!(f(reg!(i.b), reg!(i.c)))
                }};
            }
            macro_rules! brcw {
                ($f:expr) => {{
                    let f: fn(u32, u32) -> bool = $f;
                    br!(f(reg!(i.b) as u32, reg!(i.c) as u32))
                }};
            }
            match i.op {
                Op::Li => reg!(i.a) = i.imm as i32 as i64 as u64,
                Op::Lih => reg!(i.a) = (reg!(i.a) & 0xffff_ffff) | (i.imm as u64) << 32,
                Op::Mov => un!(|b| b),

                Op::Add => bin!(u64::wrapping_add),
                Op::Sub => bin!(u64::wrapping_sub),
                Op::Mul => bin!(u64::wrapping_mul),
                Op::And => bin!(|b, c| b & c),
                Op::Or => bin!(|b, c| b | c),
                Op::Xor => bin!(|b, c| b ^ c),
                Op::Shl => bin!(|b, c| b << (c & 63)),
                Op::ShrU => bin!(|b, c| b >> (c & 63)),
                Op::ShrS => bin!(|b, c| (b as i64 >> (c & 63)) as u64),
                Op::Rotl => bin!(|b, c| b.rotate_left((c & 63) as u32)),
                Op::Rotr => bin!(|b, c| b.rotate_right((c & 63) as u32)),
                Op::AddW => binw!(u32::wrapping_add),
                Op::SubW => binw!(u32::wrapping_sub),
                Op::MulW => binw!(u32::wrapping_mul),
                Op::AndW => binw!(|b, c| b & c),
                Op::OrW => binw!(|b, c| b | c),
                Op::XorW => binw!(|b, c| b ^ c),
                Op::ShlW => binw!(|b, c| b << (c & 31)),
                Op::ShrUW => binw!(|b, c| b >> (c & 31)),
                Op::ShrSW => binw!(|b, c| (b as i32 >> (c & 31)) as u32),
                Op::RotlW => binw!(|b, c| b.rotate_left(c & 31)),
                Op::RotrW => binw!(|b, c| b.rotate_right(c & 31)),

                Op::AddI => imm!(u64::wrapping_add),
                Op::MulI => imm!(u64::wrapping_mul),
                Op::AndI => imm!(|b, c| b & c),
                Op::OrI => imm!(|b, c| b | c),
                Op::XorI => imm!(|b, c| b ^ c),
                Op::ShlI => imm!(|b, c| b << (c & 63)),
                Op::ShrUI => imm!(|b, c| b >> (c & 63)),
                Op::ShrSI => imm!(|b, c| (b as i64 >> (c & 63)) as u64),
                Op::RotlI => imm!(|b, c| b.rotate_left((c & 63) as u32)),
                Op::AddIW => immw!(u32::wrapping_add),
                Op::MulIW => immw!(u32::wrapping_mul),
                Op::AndIW => immw!(|b, c| b & c),
                Op::OrIW => immw!(|b, c| b | c),
                Op::XorIW => immw!(|b, c| b ^ c),
                Op::ShlIW => immw!(|b, c| b << (c & 31)),
                Op::ShrUIW => immw!(|b, c| b >> (c & 31)),
                Op::ShrSIW => immw!(|b, c| (b as i32 >> (c & 31)) as u32),
                Op::RotlIW => immw!(|b, c| b.rotate_left(c & 31)),

                Op::DivU | Op::RemU | Op::DivS | Op::RemS => {
                    let (b, c) = (reg!(i.b), reg!(i.c));
                    if c == 0 {
                        break Err(Trap::DivisionByZero);
                    }
                    reg!(i.a) = match i.op {
                        Op::DivU => b / c,
                        Op::RemU => b % c,
                        Op::DivS => check!((b as i64).checked_div(c as i64).ok_or(Trap::IntegerOverflow)) as u64,
                        _ => (b as i64).wrapping_rem(c as i64) as u64,
                    };
                }
                Op::DivUW | Op::RemUW | Op::DivSW | Op::RemSW => {
                    let (b, c) = (reg!(i.b) as u32, reg!(i.c) as u32);
                    if c == 0 {
                        break Err(Trap::DivisionByZero);
                    }
                    reg!(i.a) = match i.op {
                        Op::DivUW => b / c,
                        Op::RemUW => b % c,
                        Op::DivSW => check!((b as i32).checked_div(c as i32).ok_or(Trap::IntegerOverflow)) as u32,
                        _ => (b as i32).wrapping_rem(c as i32) as u32,
                    } as u64;
                }
                Op::MulHU => bin!(|b, c| ((b as u128 * c as u128) >> 64) as u64),
                Op::MulHS => bin!(|b, c| ((b as i64 as i128 * c as i64 as i128) >> 64) as u64),

                Op::Clz => un!(|b| b.leading_zeros() as u64),
                Op::Ctz => un!(|b| b.trailing_zeros() as u64),
                Op::Popcnt => un!(|b| b.count_ones() as u64),
                Op::ClzW => un!(|b| (b as u32).leading_zeros() as u64),
                Op::CtzW => un!(|b| (b as u32).trailing_zeros() as u64),
                Op::PopcntW => un!(|b| (b as u32).count_ones() as u64),
                Op::Sext8 => un!(|b| b as i8 as i64 as u64),
                Op::Sext16 => un!(|b| b as i16 as i64 as u64),
                Op::Sext32 => un!(|b| b as i32 as i64 as u64),

                Op::Eq => bin!(|b, c| (b == c) as u64),
                Op::Ne => bin!(|b, c| (b != c) as u64),
                Op::LtU => bin!(|b, c| (b < c) as u64),
                Op::LtS => bin!(|b, c| ((b as i64) < c as i64) as u64),
                Op::LeU => bin!(|b, c| (b <= c) as u64),
                Op::LeS => bin!(|b, c| (b as i64 <= c as i64) as u64),
                Op::EqI => imm!(|b, c| (b == c) as u64),
                Op::NeI => imm!(|b, c| (b != c) as u64),
                Op::LtUI => imm!(|b, c| (b < c) as u64),
                Op::LtSI => imm!(|b, c| ((b as i64) < c as i64) as u64),
                Op::GtUI => imm!(|b, c| (b > c) as u64),
                Op::GtSI => imm!(|b, c| (b as i64 > c as i64) as u64),
                Op::EqW => binw!(|b, c| (b == c) as u32),
                Op::NeW => binw!(|b, c| (b != c) as u32),
                Op::LtUW => binw!(|b, c| (b < c) as u32),
                Op::LtSW => binw!(|b, c| ((b as i32) < c as i32) as u32),
                Op::LeUW => binw!(|b, c| (b <= c) as u32),
                Op::LeSW => binw!(|b, c| (b as i32 <= c as i32) as u32),
                Op::EqIW => immw!(|b, c| (b == c) as u32),
                Op::NeIW => immw!(|b, c| (b != c) as u32),
                Op::LtUIW => immw!(|b, c| (b < c) as u32),
                Op::LtSIW => immw!(|b, c| ((b as i32) < c as i32) as u32),
                Op::GtUIW => immw!(|b, c| (b > c) as u32),
                Op::GtSIW => immw!(|b, c| (b as i32 > c as i32) as u32),
                Op::Select => reg!(i.a) = if reg!(i.d) != 0 { reg!(i.b) } else { reg!(i.c) },

                Op::Ld8U => ld!(u8, u64),
                Op::Ld8S => ld!(i8, i64),
                Op::Ld16U => ld!(u16, u64),
                Op::Ld16S => ld!(i16, i64),
                Op::Ld32U => ld!(u32, u64),
                Op::Ld32S => ld!(i32, i64),
                Op::Ld64 => ld!(u64, u64),
                Op::St8 => st!(u8),
                Op::St16 => st!(u16),
                Op::St32 => st!(u32),
                Op::St64 => st!(u64),

                Op::MemSize => reg!(i.a) = memory.len() as u64 / PAGE,
                Op::MemGrow => reg!(i.a) = check!(grow(prog, &mut memory, &mut gas, reg!(i.b) as u32)) as u64,
                Op::MemCopy => {
                    let len = reg!(i.c) as u32;
                    check!(charge(&mut gas, (len as u64).div_ceil(64) * prog.costs.per_bulk_chunk));
                    let dst = check!(range(&memory, reg!(i.a) as u32, len));
                    let src = check!(range(&memory, reg!(i.b) as u32, len));
                    memory.copy_within(src, dst.start);
                }
                Op::MemFill => {
                    let len = reg!(i.c) as u32;
                    check!(charge(&mut gas, (len as u64).div_ceil(64) * prog.costs.per_bulk_chunk));
                    let dst = check!(range(&memory, reg!(i.a) as u32, len));
                    memory[dst].fill(reg!(i.b) as u8);
                }

                Op::SlotGet => reg!(i.a) = slots[fp + i.imm as usize],
                Op::SlotSet => slots[fp + i.imm as usize] = reg!(i.b),
                Op::OutGet => reg!(i.a) = slots[fp + (info.slots + i.imm) as usize],
                Op::OutSet => slots[fp + (info.slots + i.imm) as usize] = reg!(i.b),
                Op::GlobalGet => reg!(i.a) = self.globals[i.imm as usize],
                Op::GlobalSet => self.globals[i.imm as usize] = reg!(i.b),

                Op::Jmp => goto!(i.imm),
                Op::BrZ => br!(reg!(i.b) == 0),
                Op::BrNz => br!(reg!(i.b) != 0),
                Op::BrTable => {
                    let t = &prog.jump_tables[i.imm as usize];
                    let k = (reg!(i.b) as u32 as usize).min(t.len() - 1);
                    goto!(t[k])
                }
                Op::BrEq => brc!(|b, c| b == c),
                Op::BrNe => brc!(|b, c| b != c),
                Op::BrLtU => brc!(|b, c| b < c),
                Op::BrLtS => brc!(|b, c| (b as i64) < c as i64),
                Op::BrLeU => brc!(|b, c| b <= c),
                Op::BrLeS => brc!(|b, c| b as i64 <= c as i64),
                Op::BrEqW => brcw!(|b, c| b == c),
                Op::BrNeW => brcw!(|b, c| b != c),
                Op::BrLtUW => brcw!(|b, c| b < c),
                Op::BrLtSW => brcw!(|b, c| (b as i32) < c as i32),
                Op::BrLeUW => brcw!(|b, c| b <= c),
                Op::BrLeSW => brcw!(|b, c| b as i32 <= c as i32),

                Op::Call | Op::CallInd => {
                    let callee = if i.op == Op::Call {
                        i.imm
                    } else {
                        let k = reg!(i.b) as u32 as usize;
                        let f = *check!(prog.module.table.get(k).ok_or(Trap::TableOutOfBounds));
                        if f == NULL_FUNC {
                            break Err(Trap::NullFunction);
                        }
                        // The type table has no duplicates, so equal types have equal indexes.
                        if prog.funcs[f as usize].ty != i.imm {
                            break Err(Trap::TypeMismatch);
                        }
                        f
                    };
                    let new_fp = fp + info.slots as usize;
                    let start = check!(enter(prog, &mut slots, &mut gas, &mut self.depth, callee, new_fp));
                    frames.push(Frame { block: cur + 1, func });
                    fp = new_fp;
                    func = callee;
                    info = prog.funcs[callee as usize];
                    cur = info.entry;
                    pc = start as usize;
                    continue;
                }
                Op::Host => {
                    self.top = fp + (info.slots + info.outs) as usize;
                    let import = &prog.module.imports[i.imm as usize];
                    // Registers past the declared parameters are hidden from the host.
                    let args = std::array::from_fn(|k| if k < import.params as usize { r[k] } else { 0 });
                    self.gas = gas;
                    self.memory = memory;
                    self.slots = slots;
                    let v = host.call(self, i.imm, args);
                    gas = self.gas;
                    memory = std::mem::take(&mut self.memory);
                    slots = std::mem::take(&mut self.slots);
                    let v = check!(v);
                    r[0] = if import.results == 1 { v } else { 0 };
                    next!()
                }
                Op::Ret => {
                    self.depth -= 1;
                    let Some(f) = frames.pop() else { break Ok(()) };
                    func = f.func;
                    info = prog.funcs[func as usize];
                    fp -= info.slots as usize;
                    goto!(f.block)
                }
                Op::Trap => {
                    break Err(trap_code(i.imm))
                }
            }
            pc += 1;
        };
        self.gas = gas;
        self.memory = memory;
        self.slots = slots;
        result
    }
}

/// The trap that a `trap` instruction raises.
pub(crate) fn trap_code(imm: u32) -> Trap {
    match imm {
        6 => Trap::IntegerOverflow,
        11 => Trap::InvalidConversion,
        _ => Trap::Unreachable,
    }
}

/// The checks every call makes, in consensus order: depth, slot space, gas.
/// Then zeroes the cells that hold no arguments.
#[inline(always)]
fn enter(prog: &Program, slots: &mut [u64], gas: &mut u64, depth: &mut u32, func: u32, fp: usize) -> Result<u32, Trap> {
    let f = &prog.funcs[func as usize];
    if *depth >= prog.limits.call_depth {
        return Err(Trap::CallDepth);
    }
    let end = fp + (f.slots + f.outs) as usize;
    if end > prog.limits.stack_cells as usize {
        return Err(Trap::SlotStack);
    }
    let b = &prog.blocks[f.entry as usize];
    charge(gas, b.cost)?;
    *depth += 1;
    slots[fp + f.params as usize..end].fill(0);
    Ok(b.start)
}

#[inline(always)]
pub(crate) fn charge(gas: &mut u64, amount: u64) -> Result<(), Trap> {
    match gas.checked_sub(amount) {
        Some(g) => {
            *gas = g;
            Ok(())
        }
        None => {
            *gas = 0;
            Err(Trap::OutOfGas)
        }
    }
}

#[inline(always)]
pub(crate) fn load<const N: usize>(memory: &[u8], base: u64, off: u32) -> Result<[u8; N], Trap> {
    let ea = (base as u32 as u64 + off as u64) as usize;
    match memory.get(ea..ea + N) {
        Some(s) => Ok(s.try_into().unwrap()),
        None => Err(Trap::MemoryOutOfBounds),
    }
}

#[inline(always)]
pub(crate) fn store<const N: usize>(memory: &mut [u8], base: u64, off: u32, v: [u8; N]) -> Result<(), Trap> {
    let ea = (base as u32 as u64 + off as u64) as usize;
    match memory.get_mut(ea..ea + N) {
        Some(s) => {
            s.copy_from_slice(&v);
            Ok(())
        }
        None => Err(Trap::MemoryOutOfBounds),
    }
}

pub(crate) fn range(memory: &[u8], start: u32, len: u32) -> Result<std::ops::Range<usize>, Trap> {
    let end = start as u64 + len as u64;
    if end > memory.len() as u64 {
        return Err(Trap::MemoryOutOfBounds);
    }
    Ok(start as usize..end as usize)
}

/// Grows memory by `delta` pages. Returns the old size, or -1 if a limit forbids it.
pub(crate) fn grow(prog: &Program, memory: &mut Vec<u8>, gas: &mut u64, delta: u32) -> Result<u32, Trap> {
    let old = (memory.len() as u64 / PAGE) as u32;
    if delta as u64 + old as u64 > prog.module.max_pages as u64 {
        return Ok(u32::MAX);
    }
    charge(gas, delta as u64 * prog.costs.per_grown_page)?;
    memory.resize((old + delta) as usize * PAGE as usize, 0);
    Ok(old)
}
