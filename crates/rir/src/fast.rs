//! The fast interpreter. Runs the code that `lower.rs` produces.
//!
//! Every operation is a function that ends by calling the next one. The compiler turns that call
//! into a jump, and because each operation has a jump of its own, the processor predicts them much
//! better than the single jump of a loop around a `match`. That is where most of the speed is.
//!
//! Rust does not promise to turn the call into a jump, so correctness must not depend on it. A
//! chain of calls therefore ends after about [`CHAIN`] instructions and returns to the loop in
//! [`run`]. If the calls are real calls, for example in a debug build, stack use stays bounded.

use crate::interp::{charge, grow, load, range, store, trap_code, Host, Instance, Trap};
use crate::isa::NUM_REGS;
use crate::lower::{FastFunc, WINDOW, X};
use crate::module::{NULL_FUNC, PAGE};
use crate::validate::Program;

const REGS: usize = NUM_REGS as usize;

/// A chain stops at the first block it enters after this many instructions.
const CHAIN: i32 = 1024;

/// The cells an instruction can address. A 16-bit index is always in range.
type Window = [u64; WINDOW];

/// An operation: the instruction, the code after it, the frame, the last result, and the rest.
/// All of these fit in registers.
pub(crate) type Run = for<'a> fn(&'a Inst, &'a [Inst], &mut Window, u64, &mut Context<'a>) -> Next;

/// An instruction ready to run. Operands are frame cells unless the operation says otherwise.
#[derive(Clone, Copy)]
pub(crate) struct Inst {
    run: Run,
    pub op: X,
    pub a: u16,
    pub b: u16,
    pub c: u16,
    pub imm: u32,
    pub t: u32,
}

impl Inst {
    pub fn new(op: X, [a, b, c]: [u16; 3], imm: u32, t: u32) -> Self {
        Inst { run: operation(op), op, a, b, c, imm, t }
    }

    pub fn with(self, op: X) -> Self {
        Inst { run: operation(op), op, ..self }
    }

    fn wide(&self) -> u64 {
        self.imm as u64 | (self.t as u64) << 32
    }
}

impl std::fmt::Debug for Inst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {} {} {} {:x} {}", self.op, self.a, self.b, self.c, self.imm, self.t)
    }
}

/// Why a chain returned.
pub(crate) enum Next {
    /// Enter the block at this position, and charge for it.
    Enter(u32),
    /// Run the instruction at this position in the loop, because it changes the frame.
    Outside(u32),
    Stop(Trap),
}

/// State that few instructions need. It goes back into the instance around host calls, which may
/// re-enter, and when the run ends.
pub(crate) struct Context<'a> {
    prog: &'a Program,
    code: &'a [Inst],
    memory: Vec<u8>,
    globals: Vec<u64>,
    gas: u64,
    /// Instructions left before the chain must end.
    chain: i32,
}

/// The arguments of an operation, which every method passes on to the next one.
struct S<'a, 'b, 'c> {
    i: &'a Inst,
    rest: &'a [Inst],
    f: &'b mut Window,
    last: u64,
    x: &'c mut Context<'a>,
}

// Every method is inlined into the operation, so that nothing is left on the stack at the call.
impl<'a> S<'a, '_, '_> {
    #[inline(always)]
    fn b(&self) -> u64 {
        self.f[self.i.b as usize]
    }

    #[inline(always)]
    fn c(&self) -> u64 {
        self.f[self.i.c as usize]
    }

    #[inline(always)]
    fn simm(&self) -> u64 {
        self.i.imm as i32 as i64 as u64
    }

    /// Runs the next instruction.
    #[inline(always)]
    fn next(self) -> Next {
        // Blocks end in a terminator, so there always is one.
        let Some((i, rest)) = self.rest.split_first() else { unreachable!() };
        (i.run)(i, rest, self.f, self.last, self.x)
    }

    /// Writes the result and runs the next instruction, which can read it from `last`. That saves
    /// the trip through memory, which limits chains of dependent instructions.
    #[inline(always)]
    fn set(mut self, v: u64) -> Next {
        self.f[self.i.a as usize] = v;
        self.last = v;
        self.next()
    }

    #[inline(always)]
    fn try_set(self, v: Result<u64, Trap>) -> Next {
        match v {
            Ok(v) => self.set(v),
            Err(t) => Next::Stop(t),
        }
    }

    #[inline(always)]
    fn try_next(self, r: Result<(), Trap>) -> Next {
        match r {
            Ok(()) => self.next(),
            Err(t) => Next::Stop(t),
        }
    }

    #[inline(always)]
    fn bin(self, b: u64, g: impl Fn(u64, u64) -> u64) -> Next {
        let v = g(b, self.c());
        self.set(v)
    }

    #[inline(always)]
    fn binw(self, b: u64, g: impl Fn(u32, u32) -> u32) -> Next {
        let v = g(b as u32, self.c() as u32) as u64;
        self.set(v)
    }

    #[inline(always)]
    fn imm(self, b: u64, g: impl Fn(u64, u64) -> u64) -> Next {
        let v = g(b, self.simm());
        self.set(v)
    }

    #[inline(always)]
    fn immw(self, b: u64, g: impl Fn(u32, u32) -> u32) -> Next {
        let v = g(b as u32, self.i.imm) as u64;
        self.set(v)
    }

    #[inline(always)]
    fn cmp(self, b: u64, g: impl Fn(u64, u64) -> bool) -> Next {
        let v = g(b, self.c()) as u64;
        self.set(v)
    }

    #[inline(always)]
    fn cmpw(self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        let v = g(b as u32, self.c() as u32) as u64;
        self.set(v)
    }

    #[inline(always)]
    fn cmpi(self, b: u64, g: impl Fn(u64, u64) -> bool) -> Next {
        let v = g(b, self.simm()) as u64;
        self.set(v)
    }

    #[inline(always)]
    fn cmpiw(self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        let v = g(b as u32, self.i.imm) as u64;
        self.set(v)
    }

    #[inline(always)]
    fn un(self, b: u64, g: impl Fn(u64) -> u64) -> Next {
        self.set(g(b))
    }

    #[inline(always)]
    fn ld<const N: usize>(self, b: u64, g: impl Fn([u8; N]) -> u64) -> Next {
        let v = load(&self.x.memory, b, self.i.imm).map(g);
        self.try_set(v)
    }

    #[inline(always)]
    fn st<const N: usize>(self, b: u64, v: [u8; N]) -> Next {
        let r = store(&mut self.x.memory, b, self.i.imm, v);
        self.try_next(r)
    }

    // Pairs. See `lower.rs` for the meaning of the fields.

    /// Writes the result of the first half.
    #[inline(always)]
    fn first(&mut self, v: u64) -> u64 {
        self.f[self.i.a as usize] = v;
        v
    }

    /// Writes the result of the second half and runs the next instruction.
    #[inline(always)]
    fn second(mut self, cell: u16, v: u64) -> Next {
        self.f[cell as usize] = v;
        self.last = v;
        self.next()
    }

    #[inline(always)]
    fn mov2(mut self, b: u64, _: ()) -> Next {
        self.first(b);
        let v = self.f[self.i.imm as u16 as usize];
        let c = self.i.c;
        self.second(c, v)
    }

    #[inline(always)]
    fn add_mov(mut self, b: u64, _: ()) -> Next {
        self.first((b as u32).wrapping_add(self.i.imm) as u64);
        let v = self.f[self.i.t as u16 as usize];
        let c = self.i.c;
        self.second(c, v)
    }

    #[inline(always)]
    fn add_ld<const N: usize>(mut self, b: u64, g: impl Fn([u8; N]) -> u64) -> Next {
        let at = self.first((b as u32).wrapping_add(self.i.imm) as u64);
        let c = self.i.c;
        match load(&self.x.memory, at, self.i.t) {
            Ok(v) => self.second(c, g(v)),
            Err(t) => Next::Stop(t),
        }
    }

    #[inline(always)]
    fn index_ld<const N: usize>(mut self, b: u64, g: impl Fn([u8; N]) -> u64) -> Next {
        let c = self.c();
        let at = self.first((b as u32).wrapping_add(c as u32) as u64);
        let cell = self.i.imm as u16;
        match load(&self.x.memory, at, self.i.t) {
            Ok(v) => self.second(cell, g(v)),
            Err(t) => Next::Stop(t),
        }
    }

    #[inline(always)]
    fn copy<const N: usize>(mut self, b: u64, g: impl Fn([u8; N]) -> u64) -> Next {
        let v = match load(&self.x.memory, b, self.i.imm) {
            Ok(v) => v,
            Err(t) => return Next::Stop(t),
        };
        self.last = self.first(g(v));
        let c = self.c();
        let r = store(&mut self.x.memory, c, self.i.t, v);
        self.try_next(r)
    }

    #[inline(always)]
    fn xor_rotl(mut self, b: u64, _: ()) -> Next {
        let c = self.c();
        let v = self.first(b ^ c).rotate_left(self.i.t & 63);
        let cell = self.i.imm as u16;
        self.second(cell, v)
    }

    #[inline(always)]
    fn mul_add(mut self, b: u64, _: ()) -> Next {
        let c = self.c();
        let v = self.first(b.wrapping_mul(c)).wrapping_add(self.f[self.i.imm as u16 as usize]);
        let cell = self.i.t as u16;
        self.second(cell, v)
    }

    #[inline(always)]
    fn add_br(mut self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        let v = self.first((b as u32).wrapping_add(self.i.imm) as u64);
        let c = self.c();
        self.jump_if(g(v as u32, c as u32))
    }

    #[inline(always)]
    fn step_br(mut self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        let a = self.f[self.i.a as usize];
        let steps = self.i.imm;
        self.first((a as u32).wrapping_add(steps as i16 as u32) as u64);
        // Cells a and b differ, so the first step did not change b.
        let v = (b as u32).wrapping_add((steps as i32 >> 16) as u32);
        self.f[self.i.b as usize] = v as u64;
        let c = self.c();
        self.jump_if(g(v, c as u32))
    }

    #[inline(always)]
    fn mov_jmp(mut self, b: u64, _: ()) -> Next {
        self.first(b);
        let t = self.i.t;
        self.goto(t)
    }

    #[inline(always)]
    fn add_jmp(mut self, b: u64, _: ()) -> Next {
        self.first((b as u32).wrapping_add(self.i.imm) as u64);
        let t = self.i.t;
        self.goto(t)
    }

    #[inline(always)]
    fn ld_br(mut self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        match load(&self.x.memory, b, self.i.imm) {
            Ok([v]) => {
                self.first(v as u64);
                let k = self.i.c as u32;
                self.jump_if(g(v as u32, k))
            }
            Err(t) => Next::Stop(t),
        }
    }

    /// An operation with a 64-bit constant.
    #[inline(always)]
    fn wide(self, b: u64, g: impl Fn(u64, u64) -> u64) -> Next {
        let v = g(b, self.i.wide());
        self.set(v)
    }

    #[inline(always)]
    fn div(self, g: impl Fn(u64, u64) -> Option<u64>) -> Next {
        let (b, c) = (self.b(), self.c());
        if c == 0 {
            return Next::Stop(Trap::DivisionByZero);
        }
        self.try_set(g(b, c).ok_or(Trap::IntegerOverflow))
    }

    #[inline(always)]
    fn divw(self, g: impl Fn(u32, u32) -> Option<u32>) -> Next {
        let (b, c) = (self.b() as u32, self.c() as u32);
        if c == 0 {
            return Next::Stop(Trap::DivisionByZero);
        }
        self.try_set(g(b, c).map(|v| v as u64).ok_or(Trap::IntegerOverflow))
    }

    /// Enters the block that starts the remaining code.
    #[inline(always)]
    fn enter(mut self) -> Next {
        let Some((block, rest)) = self.rest.split_first() else { unreachable!() };
        self.x.chain -= block.a as i32;
        if self.x.chain < 0 {
            return Next::Enter((self.x.code.len() - self.rest.len()) as u32);
        }
        if let Err(t) = charge(&mut self.x.gas, block.wide()) {
            return Next::Stop(t);
        }
        self.rest = rest;
        self.next()
    }

    #[inline(always)]
    fn goto(mut self, t: u32) -> Next {
        self.rest = &self.x.code[t as usize..];
        self.enter()
    }

    /// If the branch is not taken, the next block follows it.
    #[inline(always)]
    fn jump_if(self, cond: bool) -> Next {
        if cond {
            let t = self.i.t;
            self.goto(t)
        } else {
            self.enter()
        }
    }

    #[inline(always)]
    fn br(self, b: u64, g: impl Fn(u64, u64) -> bool) -> Next {
        let c = self.c();
        self.jump_if(g(b, c))
    }

    #[inline(always)]
    fn brw(self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        let c = self.c() as u32;
        self.jump_if(g(b as u32, c))
    }

    #[inline(always)]
    fn brk(self, b: u64, g: impl Fn(u64, u64) -> bool) -> Next {
        let k = self.simm();
        self.jump_if(g(b, k))
    }

    #[inline(always)]
    fn brwk(self, b: u64, g: impl Fn(u32, u32) -> bool) -> Next {
        let k = self.i.imm;
        self.jump_if(g(b as u32, k))
    }

    /// Leaves the chain at this instruction.
    #[inline(always)]
    fn outside(self) -> Next {
        Next::Outside((self.x.code.len() - self.rest.len() - 1) as u32)
    }
}

fn mem_grow(f: &mut Window, i: &Inst, x: &mut Context<'_>) -> Result<u64, Trap> {
    grow(x.prog, &mut x.memory, &mut x.gas, f[i.b as usize] as u32).map(|old| old as u64)
}

/// Charges for a bulk operation on `len` bytes.
fn charge_bulk(x: &mut Context<'_>, len: u32) -> Result<(), Trap> {
    charge(&mut x.gas, (len as u64).div_ceil(64) * x.prog.costs.per_bulk_chunk)
}

fn mem_copy(f: &mut Window, i: &Inst, x: &mut Context<'_>) -> Result<(), Trap> {
    let len = f[i.c as usize] as u32;
    charge_bulk(x, len)?;
    let dst = range(&x.memory, f[i.a as usize] as u32, len)?;
    let src = range(&x.memory, f[i.b as usize] as u32, len)?;
    x.memory.copy_within(src, dst.start);
    Ok(())
}

fn mem_fill(f: &mut Window, i: &Inst, x: &mut Context<'_>) -> Result<(), Trap> {
    let len = f[i.c as usize] as u32;
    charge_bulk(x, len)?;
    let dst = range(&x.memory, f[i.a as usize] as u32, len)?;
    x.memory[dst].fill(f[i.b as usize] as u8);
    Ok(())
}

/// Makes a function from an expression over the arguments `S`.
macro_rules! run {
    (|$s:ident| $e:expr) => {{
        fn run<'a>(i: &'a Inst, rest: &'a [Inst], f: &mut Window, last: u64, x: &mut Context<'a>) -> Next {
            let $s = S { i, rest, f, last, x };
            $e
        }
        run
    }};
}

macro_rules! operations {
    (
        // Operations with two forms: operand b comes from a cell, or from the last result.
        table { $($kind:ident { $($cell:ident $last:ident $g:expr,)* })* }
        rest { $($op:ident => |$s:ident| $e:expr,)* }
    ) => {
        fn operation(op: X) -> Run {
            match op {
                $($(
                    X::$cell => run!(|s| {
                        let b = s.b();
                        s.$kind(b, $g)
                    }),
                    X::$last => run!(|s| {
                        let b = s.last;
                        s.$kind(b, $g)
                    }),
                )*)*
                $(X::$op => run!(|$s| $e),)*
            }
        }
    };
}

operations! {
    table {
        bin {
            Add AddA u64::wrapping_add,
            Sub SubA u64::wrapping_sub,
            Mul MulA u64::wrapping_mul,
            And AndA |b, c| b & c,
            Or OrA |b, c| b | c,
            Xor XorA |b, c| b ^ c,
            Shl ShlA |b, c| b << (c & 63),
            ShrU ShrUA |b, c| b >> (c & 63),
            ShrS ShrSA |b, c| (b as i64 >> (c & 63)) as u64,
            Rotl RotlA |b, c| b.rotate_left((c & 63) as u32),
            Rotr RotrA |b, c| b.rotate_right((c & 63) as u32),
            MulHU MulHUA |b, c| ((b as u128 * c as u128) >> 64) as u64,
            MulHS MulHSA |b, c| ((b as i64 as i128 * c as i64 as i128) >> 64) as u64,
        }
        binw {
            AddW AddWA u32::wrapping_add,
            SubW SubWA u32::wrapping_sub,
            MulW MulWA u32::wrapping_mul,
            AndW AndWA |b, c| b & c,
            OrW OrWA |b, c| b | c,
            XorW XorWA |b, c| b ^ c,
            ShlW ShlWA |b, c| b << (c & 31),
            ShrUW ShrUWA |b, c| b >> (c & 31),
            ShrSW ShrSWA |b, c| (b as i32 >> (c & 31)) as u32,
            RotlW RotlWA |b, c| b.rotate_left(c & 31),
            RotrW RotrWA |b, c| b.rotate_right(c & 31),
        }
        imm {
            AddI AddIA u64::wrapping_add,
            MulI MulIA u64::wrapping_mul,
            AndI AndIA |b, c| b & c,
            OrI OrIA |b, c| b | c,
            XorI XorIA |b, c| b ^ c,
            ShlI ShlIA |b, c| b << (c & 63),
            ShrUI ShrUIA |b, c| b >> (c & 63),
            ShrSI ShrSIA |b, c| (b as i64 >> (c & 63)) as u64,
            RotlI RotlIA |b, c| b.rotate_left((c & 63) as u32),
        }
        immw {
            AddIW AddIWA u32::wrapping_add,
            MulIW MulIWA u32::wrapping_mul,
            AndIW AndIWA |b, c| b & c,
            OrIW OrIWA |b, c| b | c,
            XorIW XorIWA |b, c| b ^ c,
            ShlIW ShlIWA |b, c| b << (c & 31),
            ShrUIW ShrUIWA |b, c| b >> (c & 31),
            ShrSIW ShrSIWA |b, c| (b as i32 >> (c & 31)) as u32,
            RotlIW RotlIWA |b, c| b.rotate_left(c & 31),
        }
        cmp {
            Eq EqA |b, c| b == c,
            Ne NeA |b, c| b != c,
            LtU LtUA |b, c| b < c,
            LtS LtSA |b, c| (b as i64) < c as i64,
            LeU LeUA |b, c| b <= c,
            LeS LeSA |b, c| (b as i64) <= c as i64,
        }
        cmpw {
            EqW EqWA |b, c| b == c,
            NeW NeWA |b, c| b != c,
            LtUW LtUWA |b, c| b < c,
            LtSW LtSWA |b, c| (b as i32) < c as i32,
            LeUW LeUWA |b, c| b <= c,
            LeSW LeSWA |b, c| (b as i32) <= c as i32,
        }
        cmpi {
            EqI EqIA |b, c| b == c,
            NeI NeIA |b, c| b != c,
            LtUI LtUIA |b, c| b < c,
            LtSI LtSIA |b, c| (b as i64) < c as i64,
            GtUI GtUIA |b, c| b > c,
            GtSI GtSIA |b, c| (b as i64) > c as i64,
        }
        cmpiw {
            EqIW EqIWA |b, c| b == c,
            NeIW NeIWA |b, c| b != c,
            LtUIW LtUIWA |b, c| b < c,
            LtSIW LtSIWA |b, c| (b as i32) < c as i32,
            GtUIW GtUIWA |b, c| b > c,
            GtSIW GtSIWA |b, c| (b as i32) > c as i32,
        }
        un {
            Clz ClzA |b| b.leading_zeros() as u64,
            Ctz CtzA |b| b.trailing_zeros() as u64,
            Popcnt PopcntA |b| b.count_ones() as u64,
            ClzW ClzWA |b| (b as u32).leading_zeros() as u64,
            CtzW CtzWA |b| (b as u32).trailing_zeros() as u64,
            PopcntW PopcntWA |b| (b as u32).count_ones() as u64,
            Sext8 Sext8A |b| b as i8 as i64 as u64,
            Sext16 Sext16A |b| b as i16 as i64 as u64,
            Sext32 Sext32A |b| b as i32 as i64 as u64,
        }
        br {
            BrEq BrEqA |b, c| b == c,
            BrNe BrNeA |b, c| b != c,
            BrLtU BrLtUA |b, c| b < c,
            BrLtS BrLtSA |b, c| (b as i64) < c as i64,
            BrLeU BrLeUA |b, c| b <= c,
            BrLeS BrLeSA |b, c| (b as i64) <= c as i64,
        }
        brw {
            BrEqW BrEqWA |b, c| b == c,
            BrNeW BrNeWA |b, c| b != c,
            BrLtUW BrLtUWA |b, c| b < c,
            BrLtSW BrLtSWA |b, c| (b as i32) < c as i32,
            BrLeUW BrLeUWA |b, c| b <= c,
            BrLeSW BrLeSWA |b, c| (b as i32) <= c as i32,
        }
        brk {
            BrEqK BrEqKA |b, c| b == c,
            BrNeK BrNeKA |b, c| b != c,
            BrLtUK BrLtUKA |b, c| b < c,
            BrLtSK BrLtSKA |b, c| (b as i64) < c as i64,
            BrLeUK BrLeUKA |b, c| b <= c,
            BrLeSK BrLeSKA |b, c| (b as i64) <= c as i64,
            BrGtUK BrGtUKA |b, c| b > c,
            BrGtSK BrGtSKA |b, c| (b as i64) > c as i64,
            BrGeUK BrGeUKA |b, c| b >= c,
            BrGeSK BrGeSKA |b, c| (b as i64) >= c as i64,
        }
        brwk {
            BrEqWK BrEqWKA |b, c| b == c,
            BrNeWK BrNeWKA |b, c| b != c,
            BrLtUWK BrLtUWKA |b, c| b < c,
            BrLtSWK BrLtSWKA |b, c| (b as i32) < c as i32,
            BrLeUWK BrLeUWKA |b, c| b <= c,
            BrLeSWK BrLeSWKA |b, c| (b as i32) <= c as i32,
            BrGtUWK BrGtUWKA |b, c| b > c,
            BrGtSWK BrGtSWKA |b, c| (b as i32) > c as i32,
            BrGeUWK BrGeUWKA |b, c| b >= c,
            BrGeSWK BrGeSWKA |b, c| (b as i32) >= c as i32,
        }
        ld {
            Ld8U Ld8UA |v| u8::from_le_bytes(v) as u64,
            Ld8S Ld8SA |v| i8::from_le_bytes(v) as i64 as u64,
            Ld16U Ld16UA |v| u16::from_le_bytes(v) as u64,
            Ld16S Ld16SA |v| i16::from_le_bytes(v) as i64 as u64,
            Ld32U Ld32UA |v| u32::from_le_bytes(v) as u64,
            Ld32S Ld32SA |v| i32::from_le_bytes(v) as i64 as u64,
            Ld64 Ld64A u64::from_le_bytes,
        }
        wide {
            AndK AndKA |b, k| b & k,
            AddK AddKA u64::wrapping_add,
            XorK XorKA |b, k| b ^ k,
        }
        mov2 { Mov2 Mov2A (), }
        add_mov { AddMov AddMovA (), }
        add_ld {
            AddLd32U AddLd32UA |v| u32::from_le_bytes(v) as u64,
            AddLd64 AddLd64A u64::from_le_bytes,
        }
        index_ld { IndexLd8U IndexLd8UA |v| u8::from_le_bytes(v) as u64, }
        copy {
            Copy32 Copy32A |v| u32::from_le_bytes(v) as u64,
            Copy64 Copy64A u64::from_le_bytes,
        }
        xor_rotl { XorRotl XorRotlA (), }
        mul_add { MulAdd MulAddA (), }
        mov_jmp { MovJmp MovJmpA (), }
        add_jmp { AddJmp AddJmpA (), }
        step_br { StepBrLtUW StepBrLtUWA |b, c| b < c, }
        add_br { AddBrLtUW AddBrLtUWA |b, c| b < c, }
        ld_br {
            Ld8UBrEqWK Ld8UBrEqWKA |b, c| b == c,
            Ld8UBrNeWK Ld8UBrNeWKA |b, c| b != c,
        }
    }
    rest {
        Const => |s| {
            let k = s.i.wide();
            s.set(k)
        },
        SetHigh => |s| {
            let v = s.b() & 0xffff_ffff | (s.i.imm as u64) << 32;
            s.set(v)
        },
        Mov => |s| {
            let v = s.b();
            s.set(v)
        },
        MovA => |s| {
            let v = s.last;
            s.set(v)
        },
        Select => |s| {
            let v = if s.f[s.i.imm as u16 as usize] != 0 { s.b() } else { s.c() };
            s.set(v)
        },
        SelectA => |s| {
            let v = if s.last != 0 { s.b() } else { s.c() };
            s.set(v)
        },

        DivU => |s| s.div(|b, c| Some(b / c)),
        RemU => |s| s.div(|b, c| Some(b % c)),
        DivS => |s| s.div(|b, c| (b as i64).checked_div(c as i64).map(|v| v as u64)),
        RemS => |s| s.div(|b, c| Some((b as i64).wrapping_rem(c as i64) as u64)),
        DivUW => |s| s.divw(|b, c| Some(b / c)),
        RemUW => |s| s.divw(|b, c| Some(b % c)),
        DivSW => |s| s.divw(|b, c| (b as i32).checked_div(c as i32).map(|v| v as u32)),
        RemSW => |s| s.divw(|b, c| Some((b as i32).wrapping_rem(c as i32) as u32)),

        St8 => |s| {
            let (b, c) = (s.b(), s.c());
            s.st(b, (c as u8).to_le_bytes())
        },
        St8A => |s| {
            let (b, c) = (s.last, s.c());
            s.st(b, (c as u8).to_le_bytes())
        },
        St8V => |s| {
            let (b, c) = (s.b(), s.last);
            s.st(b, (c as u8).to_le_bytes())
        },
        St16 => |s| {
            let (b, c) = (s.b(), s.c());
            s.st(b, (c as u16).to_le_bytes())
        },
        St16A => |s| {
            let (b, c) = (s.last, s.c());
            s.st(b, (c as u16).to_le_bytes())
        },
        St16V => |s| {
            let (b, c) = (s.b(), s.last);
            s.st(b, (c as u16).to_le_bytes())
        },
        St32 => |s| {
            let (b, c) = (s.b(), s.c());
            s.st(b, (c as u32).to_le_bytes())
        },
        St32A => |s| {
            let (b, c) = (s.last, s.c());
            s.st(b, (c as u32).to_le_bytes())
        },
        St32V => |s| {
            let (b, c) = (s.b(), s.last);
            s.st(b, (c as u32).to_le_bytes())
        },
        St64 => |s| {
            let (b, c) = (s.b(), s.c());
            s.st(b, c.to_le_bytes())
        },
        St64A => |s| {
            let (b, c) = (s.last, s.c());
            s.st(b, c.to_le_bytes())
        },
        St64V => |s| {
            let (b, c) = (s.b(), s.last);
            s.st(b, c.to_le_bytes())
        },

        MemSize => |s| {
            let v = s.x.memory.len() as u64 / PAGE;
            s.set(v)
        },
        MemGrow => |s| {
            let v = mem_grow(s.f, s.i, s.x);
            s.try_set(v)
        },
        MemCopy => |s| {
            let r = mem_copy(s.f, s.i, s.x);
            s.try_next(r)
        },
        MemFill => |s| {
            let r = mem_fill(s.f, s.i, s.x);
            s.try_next(r)
        },
        GlobalGet => |s| {
            let v = s.x.globals[s.i.imm as usize];
            s.set(v)
        },
        GlobalSet => |s| {
            s.x.globals[s.i.imm as usize] = s.b();
            s.next()
        },

        ConstJmp => |s| {
            let v = s.i.imm as u64;
            s.mov_jmp(v, ())
        },
        Jmp => |s| {
            let t = s.i.t;
            s.goto(t)
        },
        BrTable => |s| {
            let k = (s.b() as u32).min(s.i.t - 1);
            let t = s.x.prog.fast.targets[(s.i.imm + k) as usize];
            s.goto(t)
        },
        Trap => |s| Next::Stop(trap_code(s.i.imm)),
        Call => |s| s.outside(),
        CallInd => |s| s.outside(),
        Host => |s| s.outside(),
        Ret => |s| s.outside(),
        // Code always enters a block through `S::enter` or the loop, which skip the header.
        Block => |s| s.outside(),
    }
}

struct Frame {
    /// The block to continue at.
    pc: u32,
    fp: u32,
    /// Where the caller's registers start in its frame.
    regs: u32,
}

#[inline(always)]
fn window(slots: &mut [u64], fp: usize) -> &mut Window {
    (&mut slots[fp..fp + WINDOW]).try_into().unwrap()
}

/// Zeroes the cells of a new frame that hold no arguments.
#[inline(always)]
fn clear(f: &mut Window, g: &FastFunc) {
    let cells = &mut f[g.params as usize..g.frame as usize];
    // Most frames are small, and a call to `memset` costs more than a few direct stores. The compiler
    // would turn a loop back into that call, so this writes overlapping blocks instead.
    match cells.len() {
        0 => {}
        1..4 => {
            cells[0] = 0;
            let n = cells.len();
            cells[n / 2] = 0;
            cells[n - 1] = 0;
        }
        4..8 => clear_ends::<4>(cells),
        8..16 => clear_ends::<8>(cells),
        16..=32 => clear_ends::<16>(cells),
        _ => cells.fill(0),
    }
}

/// Zeroes the first and last `N` cells.
#[inline(always)]
fn clear_ends<const N: usize>(cells: &mut [u64]) {
    if let Some(c) = cells.first_chunk_mut::<N>() {
        *c = [0; N];
    }
    if let Some(c) = cells.last_chunk_mut::<N>() {
        *c = [0; N];
    }
}

/// Reads the registers in `mask`, which start at cell `at`.
#[inline(always)]
fn read_regs(f: &Window, at: usize, mask: u16) -> [u64; REGS] {
    let mut r = [0; REGS];
    if mask != 0 {
        r.copy_from_slice(&f[at..at + REGS]);
    }
    r
}

/// Writes the registers in `mask`.
#[inline(always)]
fn write_regs(f: &mut Window, at: usize, mask: u16, r: &[u64; REGS]) {
    if mask != 0 {
        for (k, v) in r.iter().enumerate() {
            if mask >> k & 1 != 0 {
                f[at + k] = *v;
            }
        }
    }
}

/// The checks every call makes, in consensus order: depth, slot space, gas.
#[inline(always)]
fn enter(prog: &Program, gas: &mut u64, depth: &mut u32, f: &FastFunc, fp: usize) -> Result<(), Trap> {
    if *depth >= prog.limits.call_depth {
        return Err(Trap::CallDepth);
    }
    if fp + f.frame as usize > prog.limits.stack_cells as usize {
        return Err(Trap::SlotStack);
    }
    charge(gas, f.cost)?;
    *depth += 1;
    Ok(())
}

/// The function that a call goes to.
#[inline(always)]
fn callee(prog: &Program, i: &Inst, f: &Window) -> Result<u32, Trap> {
    if i.op == X::Call {
        return Ok(i.imm);
    }
    let k = f[i.a as usize] as u32 as usize;
    let g = *prog.module.table.get(k).ok_or(Trap::TableOutOfBounds)?;
    if g == NULL_FUNC {
        return Err(Trap::NullFunction);
    }
    // The type table has no duplicates, so equal types have equal indexes.
    if prog.funcs[g as usize].ty != i.imm {
        return Err(Trap::TypeMismatch);
    }
    Ok(g)
}

pub(crate) fn run(
    vm: &mut Instance,
    prog: &Program,
    host: &mut dyn Host,
    func: u32,
    args: &[u64],
) -> Result<(), Trap> {
    let mut fp = vm.top;
    if fp + args.len() > prog.limits.stack_cells as usize {
        return Err(if vm.depth >= prog.limits.call_depth { Trap::CallDepth } else { Trap::SlotStack });
    }
    vm.slots[fp..fp + args.len()].copy_from_slice(args);
    let carried = prog.fast.carried;
    let info = &prog.fast.funcs[func as usize];
    enter(prog, &mut vm.gas, &mut vm.depth, info, fp)?;

    let mut slots = std::mem::take(&mut vm.slots);
    let mut x = Context {
        prog,
        code: &prog.fast.code,
        memory: std::mem::take(&mut vm.memory),
        globals: std::mem::take(&mut vm.globals),
        gas: vm.gas,
        chain: 0,
    };
    let mut f = window(&mut slots, fp);
    clear(f, info);
    f[info.regs as usize..info.regs as usize + REGS].fill(0);
    // The first instruction after the header of a block that is already paid for.
    let mut pc = info.entry as usize + 1;
    let mut frames: Vec<Frame> = Vec::new();

    let result = loop {
        let i = &x.code[pc];
        x.chain = CHAIN;
        // The block to enter next.
        let block = match (i.run)(i, &x.code[pc + 1..], f, 0, &mut x) {
            Next::Stop(t) => break Err(t),
            Next::Enter(t) => t,
            Next::Outside(at) => {
                let i = &x.code[at as usize];
                match i.op {
                    X::Call | X::CallInd => {
                        let new_fp = fp + i.c as usize;
                        let g = match callee(prog, i, f) {
                            Ok(g) => &prog.fast.funcs[g as usize],
                            Err(t) => break Err(t),
                        };
                        if let Err(t) = enter(prog, &mut x.gas, &mut vm.depth, g, new_fp) {
                            break Err(t);
                        }
                        frames.push(Frame { pc: i.t, fp: fp as u32, regs: i.b as u32 });
                        let r = read_regs(f, i.b as usize, carried);
                        fp = new_fp;
                        f = window(&mut slots, fp);
                        clear(f, g);
                        write_regs(f, g.regs as usize, carried, &r);
                        pc = g.entry as usize + 1;
                        continue;
                    }
                    X::Ret => {
                        vm.depth -= 1;
                        let Some(caller) = frames.pop() else { break Ok(()) };
                        let r = read_regs(f, i.b as usize, carried);
                        fp = caller.fp as usize;
                        f = window(&mut slots, fp);
                        write_regs(f, caller.regs as usize, carried, &r);
                        caller.pc
                    }
                    X::Host => {
                        let import = &prog.module.imports[i.imm as usize];
                        let regs = i.b as usize;
                        let args =
                            std::array::from_fn(|k| if k < import.params as usize { f[regs + k] } else { 0 });
                        // A nested run uses the cells behind this frame, which include the registers.
                        let r = read_regs(f, regs, carried);
                        vm.top = fp + i.c as usize;
                        vm.gas = x.gas;
                        vm.memory = std::mem::take(&mut x.memory);
                        vm.globals = std::mem::take(&mut x.globals);
                        vm.slots = slots;
                        let v = host.call(vm, i.imm, args);
                        x.gas = vm.gas;
                        x.memory = std::mem::take(&mut vm.memory);
                        x.globals = std::mem::take(&mut vm.globals);
                        slots = std::mem::take(&mut vm.slots);
                        f = window(&mut slots, fp);
                        let v = match v {
                            Ok(v) if import.results == 1 => v,
                            Ok(_) => 0,
                            Err(t) => break Err(t),
                        };
                        write_regs(f, regs, carried, &r);
                        f[regs] = v;
                        at + 1
                    }
                    op => unreachable!("{op:?} runs in a chain"),
                }
            }
        };
        if let Err(t) = charge(&mut x.gas, x.code[block as usize].wide()) {
            break Err(t);
        }
        pc = block as usize + 1;
    };
    vm.gas = x.gas;
    vm.memory = x.memory;
    vm.globals = x.globals;
    vm.slots = slots;
    result
}
