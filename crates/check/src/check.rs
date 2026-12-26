//! Compares machine code with the program it was made from.

use crate::abi::*;
use crate::decode::{cc, decode, Alu, Ext, Mem, Shift, Wide, I};
use rir::module::NULL_FUNC;
use rir::validate::FuncInfo;
use rir::{Inst, Op, Program};

/// What the runtime needs to know about accepted code.
#[derive(Debug)]
pub struct Checked {
    /// Entry point of each function.
    pub entries: Vec<u32>,
    /// Offsets of all instructions that access linear memory, in ascending order.
    /// A fault anywhere else is not a trap.
    pub sites: Vec<u32>,
}

type R<T> = Result<T, String>;

/// Accepts `code` only if it is a safe implementation of `prog`. See the crate documentation.
pub fn check(prog: &Program, code: &[u8]) -> R<Checked> {
    if code.len() > MAX_CODE {
        return Err("code too large".into());
    }
    let mut c = Checker {
        prog,
        code,
        at: 0,
        last: 0,
        blocks: Vec::with_capacity(prog.blocks().len()),
        jumps: vec![],
        calls: vec![],
        func_table: vec![],
        jump_tables: vec![],
        out: Checked { entries: vec![], sites: vec![] },
    };
    c.program().map_err(|e| format!("{e} at {:#x}", c.at))?;
    Ok(c.out)
}

struct Checker<'a> {
    prog: &'a Program,
    code: &'a [u8],
    /// Offset of the next instruction.
    at: usize,
    /// Offset of the instruction read last.
    last: usize,
    /// Start of each block of the program that has been reached.
    blocks: Vec<u32>,
    // Places that forward references point to. Compared once all code has been read.
    /// Target and the block it must be.
    jumps: Vec<(i64, u32)>,
    /// Target and the function it must be.
    calls: Vec<(i64, u32)>,
    /// Addresses used as the function table.
    func_table: Vec<i64>,
    /// Addresses used as jump tables, with the number of the table.
    jump_tables: Vec<(i64, u32)>,
    out: Checked,
}

/// What is known about a scratch register.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Known {
    /// It may hold a host address or a value from another block. Must not be read.
    Nothing,
    /// Only the low byte was written by this block.
    Byte,
    /// It holds some guest value.
    Value,
    /// It holds this constant.
    Const(u64),
    /// It holds the low 32 bits of a guest register, plus a constant.
    Address(Reg, u32),
}

/// State of straight-line code.
struct Line {
    /// rcx and rdx
    scratch: [Known; 2],
    /// The flags come from an instruction of this line.
    flags: bool,
    /// Instructions without side effects since the last one with side effects.
    recent: Vec<I>,
}

impl Line {
    fn new() -> Self {
        Line { scratch: [Known::Nothing; 2], flags: false, recent: vec![] }
    }
    /// Ends with these instructions.
    fn ends_with(&self, want: &[I]) -> bool {
        self.recent.ends_with(want)
    }
}

fn scratch(r: Reg) -> Option<usize> {
    match r {
        RCX => Some(0),
        RDX => Some(1),
        _ => None,
    }
}

fn is_guest(r: Reg) -> bool {
    GUEST.contains(&r)
}

/// `[base + disp]`
fn at(base: Reg, disp: i32) -> Mem {
    Mem { base, index: None, disp }
}

fn rr(op: Alu, w: bool, dst: Reg, src: Reg) -> I {
    I::RR { op, w, dst, src }
}

fn ri(op: Alu, w: bool, dst: Reg, imm: i32) -> I {
    I::RI { op, w, dst, imm }
}

fn mov(dst: Reg, src: Reg) -> I {
    rr(Alu::Mov, true, dst, src)
}

fn stub(trap: u32) -> i64 {
    trap as i64 * STUB_SIZE as i64
}

/// The effect of an RIR instruction that the checker compares, if it has one.
/// All other instructions only compute registers from registers.
fn has_effect(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        DivU | DivS | RemU | RemS | DivUW | DivSW | RemUW | RemSW | MulHU | MulHS | Ld8U | Ld8S | Ld16U | Ld16S
            | Ld32U | Ld32S | Ld64 | St8 | St16 | St32 | St64 | MemSize | MemGrow | MemCopy | MemFill | SlotGet
            | SlotSet | OutGet | OutSet | GlobalGet | GlobalSet
    ) || op.is_terminator()
}

impl Checker<'_> {
    fn next(&mut self) -> R<I> {
        let (i, end) = decode(self.code, self.at)?;
        self.last = self.at;
        self.at = end;
        Ok(i)
    }

    fn expect(&mut self, want: I) -> R<()> {
        let start = self.at;
        let got = self.next()?;
        if got != want {
            self.at = start;
            return Err(format!("expected {want:x?}, found {got:x?}"));
        }
        Ok(())
    }

    fn expect_all(&mut self, want: &[I]) -> R<()> {
        want.iter().try_for_each(|i| self.expect(*i))
    }

    /// Reads the rest of a sequence whose first instruction was already read.
    fn rest(&mut self, first: I, want: &[I]) -> R<()> {
        if first != want[0] {
            return Err(format!("expected {:x?}, found {first:x?}", want[0]));
        }
        self.expect_all(&want[1..])
    }

    fn pad(&mut self, align: usize) -> R<()> {
        while self.at % align != 0 {
            self.expect(I::Int3)?;
        }
        Ok(())
    }

    fn program(&mut self) -> R<()> {
        self.stubs()?;
        for f in 0..self.prog.funcs().len() {
            self.function(f)?;
        }
        self.pad(8)?;
        self.tables()
    }

    /// One exit for each trap code. Running out of gas also takes what is left.
    fn stubs(&mut self) -> R<()> {
        for k in 0..STUBS {
            if k > 0 {
                self.expect(I::MovImm { dst: RCX, imm: k as u64 })?;
                if k == rir::Trap::OutOfGas as usize {
                    self.expect(rr(Alu::Xor, false, GAS, GAS))?;
                }
                self.expect(I::JmpMem { mem: at(BASE, EXIT) })?;
            } else {
                self.expect(I::Int3)?;
            }
            self.pad(STUB_SIZE)?;
        }
        Ok(())
    }

    /// Everything after the last function: the function table, then the jump tables.
    fn tables(&mut self) -> R<()> {
        let word = |at: usize| -> R<i32> {
            let b = self.code.get(at..at + 4).ok_or("code ends inside a table")?;
            Ok(i32::from_le_bytes(b.try_into().unwrap()))
        };
        let funcs = self.at;
        let mut pos = funcs;
        for f in &self.prog.module().table {
            let (ty, offset) = (word(pos)? as u32, word(pos + 4)? as i64);
            let want = match *f {
                NULL_FUNC => (NULL_TYPE, 0),
                f => (self.prog.funcs()[f as usize].ty, self.out.entries[f as usize] as i64 - pos as i64),
            };
            if (ty, offset) != want {
                return Err("function table entry".into());
            }
            pos += TABLE_ENTRY;
        }
        let mut starts = vec![];
        for t in self.prog.jump_tables() {
            starts.push(pos as i64);
            let start = pos;
            for b in t {
                if start as i64 + word(pos)? as i64 != self.blocks[*b as usize] as i64 {
                    return Err("jump table entry".into());
                }
                pos += 4;
            }
        }
        if pos != self.code.len() {
            return Err("bytes after the tables".into());
        }
        // Now every address is known.
        if self.jumps.iter().any(|(t, b)| *t != self.blocks[*b as usize] as i64) {
            return Err("branch target".into());
        }
        if self.calls.iter().any(|(t, f)| *t != self.out.entries[*f as usize] as i64) {
            return Err("call target".into());
        }
        if self.func_table.iter().any(|t| *t != funcs as i64) {
            return Err("function table address".into());
        }
        if self.jump_tables.iter().any(|(t, k)| *t != starts[*k as usize]) {
            return Err("jump table address".into());
        }
        Ok(())
    }

    fn function(&mut self, func: usize) -> R<()> {
        let f = self.prog.funcs()[func];
        self.out.entries.push(self.at as u32);
        let frame = f.slots + f.outs;
        for (k, b) in self.prog.func_blocks(func).enumerate() {
            self.blocks.push(self.at as u32);
            if k == 0 {
                // The checks of a call, in the order that decides the trap.
                self.expect_all(&[
                    I::CmpMem { reg: RSP, mem: at(BASE, RSP_LIMIT) },
                    I::Jcc { cc: cc::B, target: stub(rir::Trap::CallDepth as u32) },
                    I::Lea { w: true, dst: RCX, mem: at(FRAME, cell(frame)?) },
                    I::CmpMem { reg: RCX, mem: at(BASE, SLOTS_END) },
                    I::Jcc { cc: cc::A, target: stub(rir::Trap::SlotStack as u32) },
                ])?;
            }
            self.charge(self.prog.blocks()[b].cost)?;
            if k == 0 {
                self.zero(f.params, frame)?;
            }
            self.block(b as u32, &f)?;
        }
        Ok(())
    }

    fn charge(&mut self, cost: u64) -> R<()> {
        match i32::try_from(cost) {
            Ok(c) => self.expect(ri(Alu::Sub, true, GAS, c))?,
            Err(_) => {
                self.expect(I::MovImm { dst: RCX, imm: cost })?;
                self.expect(rr(Alu::Sub, true, GAS, RCX))?;
            }
        }
        self.expect(I::Jcc { cc: cc::B, target: stub(rir::Trap::OutOfGas as u32) })
    }

    /// Code that zeroes the cells `from..to` of the frame.
    fn zero(&mut self, from: u32, to: u32) -> R<()> {
        let n = to - from;
        if n == 0 {
            return Ok(());
        }
        if n == 1 {
            self.expect(rr(Alu::Xor, false, RCX, RCX))?;
            return self.expect(I::Store { size: 8, src: RCX, mem: at(FRAME, cell(from)?) });
        }
        // Two cells at a time. The last pair overlaps the one before if the number is odd.
        let last = cell(to - 2)?;
        if n <= UNROLL {
            self.expect(I::ZeroX)?;
            for k in (from..to - 2).step_by(2) {
                self.expect(I::StoreX { mem: at(FRAME, cell(k)?) })?;
            }
            return self.expect(I::StoreX { mem: at(FRAME, last) });
        }
        self.expect_all(&[
            I::Lea { w: true, dst: RCX, mem: at(FRAME, cell(from)?) },
            I::Lea { w: true, dst: RDX, mem: at(FRAME, last) },
            I::ZeroX,
        ])?;
        let top = self.at as i64;
        self.expect_all(&[
            I::StoreX { mem: at(RCX, 0) },
            ri(Alu::Add, true, RCX, 16),
            rr(Alu::Cmp, true, RCX, RDX),
            I::Jcc { cc: cc::B, target: top },
            I::StoreX { mem: at(RDX, 0) },
        ])
    }

    fn block(&mut self, b: u32, f: &FuncInfo) -> R<()> {
        let mut line = Line::new();
        let prog = self.prog;
        for i in prog.block_code(b as usize).iter().filter(|i| has_effect(i.op)) {
            // Everything before the next effect may only compute registers.
            let first = loop {
                let start = self.at;
                let m = self.next()?;
                if !pure(&m, &mut line).map_err(|e| {
                    self.at = start;
                    format!("{e} in {m:x?}")
                })? {
                    break m;
                }
                line.recent.push(m);
            };
            self.effect(i, first, &line, f).map_err(|e| format!("{i}: {e}"))?;
            // An effect may change registers that addresses were made from, and may leave host
            // addresses in the scratch registers. Nothing known before it holds afterwards.
            line = Line::new();
        }
        Ok(())
    }

    /// Checks the instruction or sequence that starts with `m` against RIR instruction `i`.
    fn effect(&mut self, i: &Inst, m: I, line: &Line, f: &FuncInfo) -> R<()> {
        use Op::*;
        let reg = |r: u8| GUEST[r as usize];
        let ok = |c: bool, m: I| if c { Ok(()) } else { Err(format!("found {m:x?}")) };
        let load = |mem| I::Load { ext: Ext::X64, dst: reg(i.a), mem };
        let store = |mem| I::Store { size: 8, src: reg(i.b), mem };
        let count = self.prog.module().globals.len();
        let global = |k: u32| global(k as usize, count).map(|d| at(BASE, d));
        match i.op {
            SlotGet => ok(m == load(at(FRAME, cell(i.imm)?)), m),
            SlotSet => ok(m == store(at(FRAME, cell(i.imm)?)), m),
            OutGet => ok(m == load(at(FRAME, cell(f.slots + i.imm)?)), m),
            OutSet => ok(m == store(at(FRAME, cell(f.slots + i.imm)?)), m),
            GlobalGet => ok(m == load(global(i.imm)?), m),
            GlobalSet => ok(m == store(global(i.imm)?), m),
            MemSize => ok(m == load(at(BASE, MEM_PAGES)), m),

            Ld8U | Ld8S | Ld16U | Ld16S | Ld32U | Ld32S | Ld64 => {
                let want = match i.op {
                    Ld8U => Ext::U8,
                    Ld8S => Ext::S8,
                    Ld16U => Ext::U16,
                    Ld16S => Ext::S16,
                    Ld32U => Ext::U32,
                    Ld32S => Ext::S32,
                    _ => Ext::X64,
                };
                match m {
                    I::Load { ext, dst, mem } if ext == want && dst == reg(i.a) => self.access(mem, i, line),
                    _ => Err(format!("found {m:x?}")),
                }
            }
            St8 | St16 | St32 | St64 => {
                let want = match i.op {
                    St8 => 1,
                    St16 => 2,
                    St32 => 4,
                    _ => 8,
                };
                match m {
                    I::Store { size, src, mem } if size == want && src == reg(i.c) => self.access(mem, i, line),
                    _ => Err(format!("found {m:x?}")),
                }
            }

            DivU | DivS | RemU | RemS | DivUW | DivSW | RemUW | RemSW => self.division(i, m, line),
            MulHU | MulHS => {
                let op = if i.op == MulHU { Wide::Mul } else { Wide::Imul };
                let mut want = vec![];
                save(&mut want, i);
                want.push(mov(RCX, reg(i.c)));
                if i.b != 0 {
                    want.push(mov(RAX, reg(i.b)));
                }
                want.push(I::Wide { op, w: true, src: RCX });
                restore(&mut want, i, RDX);
                // Without a save, the sequence starts with moves that were already read.
                let skip = want.iter().position(|w| *w == m).ok_or_else(|| format!("found {m:x?}"))?;
                ok(line.ends_with(&want[..skip]), m)?;
                self.expect_all(&want[skip + 1..])
            }

            MemGrow | MemCopy | MemFill => {
                let service = match i.op {
                    MemGrow => GROW,
                    MemCopy => COPY,
                    _ => FILL,
                };
                let word = service | (i.a as u32) << 8 | (i.b as u32) << 12 | (i.c as u32) << 16;
                let set = I::MovImm { dst: RCX, imm: word as u64 };
                ok(line.ends_with(&[set]) && m == I::CallMem { mem: at(BASE, SERVICE) }, m)
            }

            Jmp => {
                let I::Jmp { target } = m else { return Err(format!("found {m:x?}")) };
                self.jumps.push((target, i.imm));
                Ok(())
            }
            BrZ | BrNz | BrEq | BrNe | BrLtU | BrLtS | BrLeU | BrLeS | BrEqW | BrNeW | BrLtUW | BrLtSW | BrLeUW
            | BrLeSW => {
                let (b, c) = (reg(i.b), reg(i.c));
                let (test, want) = match i.op {
                    BrZ => (rr(Alu::Test, true, b, b), cc::E),
                    BrNz => (rr(Alu::Test, true, b, b), cc::NE),
                    BrEq => (rr(Alu::Cmp, true, b, c), cc::E),
                    BrNe => (rr(Alu::Cmp, true, b, c), cc::NE),
                    BrLtU => (rr(Alu::Cmp, true, b, c), cc::B),
                    BrLtS => (rr(Alu::Cmp, true, b, c), cc::L),
                    BrLeU => (rr(Alu::Cmp, true, b, c), cc::BE),
                    BrLeS => (rr(Alu::Cmp, true, b, c), cc::LE),
                    BrEqW => (rr(Alu::Cmp, false, b, c), cc::E),
                    BrNeW => (rr(Alu::Cmp, false, b, c), cc::NE),
                    BrLtUW => (rr(Alu::Cmp, false, b, c), cc::B),
                    BrLtSW => (rr(Alu::Cmp, false, b, c), cc::L),
                    BrLeUW => (rr(Alu::Cmp, false, b, c), cc::BE),
                    _ => (rr(Alu::Cmp, false, b, c), cc::LE),
                };
                match m {
                    I::Jcc { cc, target } if cc == want && line.ends_with(&[test]) => {
                        self.jumps.push((target, i.imm));
                        Ok(())
                    }
                    _ => Err(format!("found {m:x?}")),
                }
            }
            BrTable => {
                let last = self.prog.jump_tables()[i.imm as usize].len() as u64 - 1;
                ok(
                    line.ends_with(&[
                        rr(Alu::Mov, false, RCX, reg(i.b)),
                        I::MovImm { dst: RDX, imm: last },
                        rr(Alu::Cmp, false, RCX, RDX),
                        I::CMov { cc: cc::A, w: false, dst: RCX, src: RDX },
                    ]),
                    m,
                )?;
                let I::LeaCode { dst: RDX, target } = m else { return Err(format!("found {m:x?}")) };
                self.jump_tables.push((target, i.imm));
                self.expect_all(&[
                    I::Load { ext: Ext::S32, dst: RCX, mem: Mem { base: RDX, index: Some((RCX, 4)), disp: 0 } },
                    rr(Alu::Add, true, RCX, RDX),
                    I::JmpReg { reg: RCX },
                ])
            }
            Call => {
                let size = cell(f.slots)?;
                let m = if size > 0 {
                    ok(m == ri(Alu::Add, true, FRAME, size), m)?;
                    self.next()?
                } else {
                    m
                };
                let I::Call { target } = m else { return Err(format!("found {m:x?}")) };
                self.calls.push((target, i.imm));
                self.leave(size)
            }
            CallInd => {
                let size = cell(f.slots)?;
                let len = i32::try_from(self.prog.module().table.len()).map_err(|_| "table size")?;
                ok(line.ends_with(&[rr(Alu::Mov, false, RCX, reg(i.b)), ri(Alu::Cmp, false, RCX, len)]), m)?;
                self.rest(m, &[I::Jcc { cc: cc::AE, target: stub(rir::Trap::TableOutOfBounds as u32) }])?;
                let I::LeaCode { dst: RDX, target } = self.next()? else { return Err("function table".into()) };
                self.func_table.push(target);
                let ty = i32::try_from(i.imm).map_err(|_| "type index")?;
                self.expect_all(&[
                    I::Lea { w: true, dst: RDX, mem: Mem { base: RDX, index: Some((RCX, 8)), disp: 0 } },
                    I::Load { ext: Ext::U32, dst: RCX, mem: at(RDX, 0) },
                    ri(Alu::Cmp, false, RCX, NULL_TYPE as i32),
                    I::Jcc { cc: cc::E, target: stub(rir::Trap::NullFunction as u32) },
                    ri(Alu::Cmp, false, RCX, ty),
                    I::Jcc { cc: cc::NE, target: stub(rir::Trap::TypeMismatch as u32) },
                    I::Load { ext: Ext::S32, dst: RCX, mem: at(RDX, 4) },
                    rr(Alu::Add, true, RCX, RDX),
                ])?;
                if size > 0 {
                    self.expect(ri(Alu::Add, true, FRAME, size))?;
                }
                self.expect(I::CallReg { reg: RCX })?;
                self.leave(size)
            }
            Host => {
                let word = crate::abi::HOST | i.imm << 8;
                let set = [
                    I::MovImm { dst: RCX, imm: word as u64 },
                    I::MovImm { dst: RDX, imm: (f.slots + f.outs) as u64 },
                ];
                ok(i.imm < 1 << 24 && line.ends_with(&set), m)?;
                ok(m == I::CallMem { mem: at(BASE, SERVICE) }, m)
            }
            Ret => ok(m == I::Ret, m),
            Trap => ok(m == I::Jmp { target: stub(i.imm) }, m),
            _ => Err("not an effect".into()),
        }
    }

    /// Moves the frame pointer back after a call.
    fn leave(&mut self, size: i32) -> R<()> {
        if size > 0 {
            self.expect(ri(Alu::Sub, true, FRAME, size))?;
        }
        Ok(())
    }

    /// The operand of a memory access must be exactly the address that `i` names.
    fn access(&mut self, mem: Mem, i: &Inst, line: &Line) -> R<()> {
        let (Mem { base: BASE, index: Some((RCX, 1)), disp }, Known::Address(r, off)) = (mem, line.scratch[0]) else {
            return Err("memory address".into());
        };
        if r != GUEST[i.b as usize] || disp < 0 || off as u64 + disp as u64 != i.imm as u64 {
            return Err("memory address".into());
        }
        // The access was the instruction read last.
        self.out.sites.push(self.last as u32);
        Ok(())
    }

    /// Divisions must not fault, so the whole sequence is fixed.
    fn division(&mut self, i: &Inst, m: I, line: &Line) -> R<()> {
        use Op::*;
        let (b, c) = (GUEST[i.b as usize], GUEST[i.c as usize]);
        let w = matches!(i.op, DivU | DivS | RemU | RemS);
        let signed = matches!(i.op, DivS | RemS | DivSW | RemSW);
        let rem = matches!(i.op, RemU | RemS | RemUW | RemSW);
        if !line.ends_with(&[rr(Alu::Test, w, c, c)]) {
            return Err("missing zero check".into());
        }
        let mut want = vec![I::Jcc { cc: cc::E, target: stub(rir::Trap::DivisionByZero as u32) }];
        if signed && !rem {
            // Zero if and only if b is the lowest value and c is -1.
            want.extend([
                I::MovImm { dst: RDX, imm: if w { 1 << 63 } else { 1 << 31 } },
                rr(Alu::Xor, w, RDX, b),
                I::Lea { w, dst: RCX, mem: at(c, 1) },
                rr(Alu::Or, w, RCX, RDX),
                I::Jcc { cc: cc::E, target: stub(rir::Trap::IntegerOverflow as u32) },
            ]);
        }
        want.push(mov(RCX, c));
        if signed && rem {
            // A remainder by -1 is 0, as by 1, but would fault for the lowest value.
            want.extend([
                I::MovImm { dst: RDX, imm: 1 },
                ri(Alu::Cmp, w, RCX, -1),
                I::CMov { cc: cc::E, w: true, dst: RCX, src: RDX },
            ]);
        }
        save(&mut want, i);
        if i.b != 0 {
            want.push(mov(RAX, b));
        }
        want.push(if signed { I::SignRdx { w } } else { rr(Alu::Xor, false, RDX, RDX) });
        want.push(I::Wide { op: if signed { Wide::Idiv } else { Wide::Div }, w, src: RCX });
        restore(&mut want, i, if rem { RDX } else { RAX });
        self.rest(m, &want)
    }
}

/// rax is r0. Keeps it if the instruction does not write r0.
fn save(want: &mut Vec<I>, i: &Inst) {
    if i.a != 0 {
        want.push(I::Store { size: 8, src: RAX, mem: at(BASE, SAVE) });
    }
}

fn restore(want: &mut Vec<I>, i: &Inst, result: Reg) {
    let a = GUEST[i.a as usize];
    if a != result {
        want.push(mov(a, result));
    }
    if i.a != 0 {
        want.push(I::Load { ext: Ext::X64, dst: RAX, mem: at(BASE, SAVE) });
    }
}

/// Offset of a cell in the frame.
fn cell(k: u32) -> R<i32> {
    i32::try_from(k as u64 * 8).map_err(|_| "frame too large".into())
}

/// Accepts instructions that only compute registers, and tracks the scratch registers.
/// Returns false if the instruction does something else.
fn pure(m: &I, line: &mut Line) -> R<bool> {
    // Guest registers can always be read, scratch registers only if this block wrote them.
    let known = line.scratch;
    let value = |r: Reg| match scratch(r) {
        Some(k) => known[k],
        None if is_guest(r) => Known::Value,
        None => Known::Nothing,
    };
    let reads = |rs: &[Reg]| rs.iter().all(|r| !matches!(value(*r), Known::Nothing | Known::Byte));
    let flags = line.flags;
    line.flags |= matches!(m, I::RR { op, .. } if *op != Alu::Mov) || matches!(m, I::RI { .. });
    // The result, and the registers read.
    let (dst, readable, result) = match *m {
        I::RR { op, w, dst, src } => {
            // Zeroing does not depend on the old value.
            let zero = op == Alu::Xor && dst == src;
            let ok = match op {
                _ if zero => is_guest(dst) || scratch(dst).is_some(),
                Alu::Mov => reads(&[src]),
                _ => reads(&[dst, src]),
            };
            let result = match (op, value(dst), value(src)) {
                (Alu::Mov, ..) if !w && is_guest(src) => Known::Address(src, 0),
                // Both are below 2^32, so the sum cannot wrap. The offset must stay a u32.
                (Alu::Add, Known::Address(r, off), Known::Const(k)) if w => {
                    match u32::try_from(k).ok().and_then(|k| off.checked_add(k)) {
                        Some(off) => Known::Address(r, off),
                        None => Known::Value,
                    }
                }
                _ => Known::Value,
            };
            if matches!(op, Alu::Cmp | Alu::Test) {
                return if ok { Ok(true) } else { Err("reads a register that may hold an address".into()) };
            }
            (dst, ok, result)
        }
        I::RI { op, dst, .. } => {
            if op == Alu::Cmp {
                return if reads(&[dst]) { Ok(true) } else { Err("reads a register that may hold an address".into()) };
            }
            // The frame pointer moves only in call sequences.
            if dst == FRAME {
                return Ok(false);
            }
            (dst, reads(&[dst]), Known::Value)
        }
        I::MovImm { dst, imm } => (dst, true, Known::Const(imm)),
        I::ShiftI { dst, .. } => (dst, reads(&[dst]), Known::Value),
        I::ShiftCl { op, dst, .. } => {
            if !matches!(op, Shift::Rol | Shift::Ror) {
                return Err("unexpected shift".into());
            }
            (dst, reads(&[dst, RCX]), Known::Value)
        }
        I::ShiftX { dst, src, count, .. } => (dst, reads(&[src, count]), Known::Value),
        I::Imul { dst, src, .. } => (dst, reads(&[dst, src]), Known::Value),
        I::ImulI { dst, src, .. } => (dst, reads(&[src]), Known::Value),
        I::Bits { dst, src, .. } => (dst, reads(&[src]), Known::Value),
        I::Extend { ext, dst, src } => {
            let byte = ext == Ext::U8 && value(src) == Known::Byte;
            (dst, byte || reads(&[src]), Known::Value)
        }
        I::SetCc { dst, .. } => (dst, flags && scratch(dst).is_some(), Known::Byte),
        I::CMov { dst, src, .. } => (dst, flags && reads(&[dst, src]), Known::Value),
        I::Lea { dst, mem, .. } => {
            let index = mem.index.is_none_or(|(r, _)| reads(&[r]));
            (dst, index && reads(&[mem.base]), Known::Value)
        }
        _ => return Ok(false),
    };
    if !readable {
        return Err("reads a register that may hold an address".into());
    }
    match scratch(dst) {
        Some(k) => line.scratch[k] = result,
        None if is_guest(dst) => {
            // Addresses made from the old value of this register no longer name it.
            for s in &mut line.scratch {
                if matches!(s, Known::Address(r, _) if *r == dst) {
                    *s = Known::Value;
                }
            }
        }
        None => return Err("writes a reserved register".into()),
    }
    Ok(true)
}
