//! The fast interpreter's code: a lowered form of a validated program.
//!
//! Lowering changes how a program runs, never what it does. The reference interpreter in
//! `interp.rs` defines the result, and tests compare the two on every kind of input.
//!
//! RIR moves values between registers and slots a lot, because translated code keeps every value
//! in a home slot between blocks. Here an instruction names frame cells directly. The ten registers
//! are cells too, placed behind the frame, and most registers disappear:
//!
//! * `slot.get` and `li` emit nothing. The register becomes an alias of the slot or constant.
//! * `slot.set` redirects the instruction that computed the value to write to the slot.
//! * A register that no later instruction can read is not written.
//!
//! Work is linear in the size of the module. What stays exactly as in RIR: the blocks and their
//! gas, the order of traps, memory accesses and calls, and every write to a slot or out cell.

use crate::fast::Inst as XInst;
use crate::isa::{Fmt, Inst, Op, NUM_REGS};
use crate::validate::{Block, FuncInfo};
use crate::module::Module;

/// The frame window that instructions can address. Every 16-bit operand is in range, so the
/// compiler needs no bounds checks. Cells behind the frame are never touched.
pub(crate) const WINDOW: usize = 1 << 16;

/// Largest frame that leaves room for the registers behind it.
pub(crate) const MAX_FRAME: u32 = WINDOW as u32 - NUM_REGS as u32;

/// How far back `slot.set` looks for the instruction that computed its value.
const REDIRECT_DISTANCE: usize = 48;

macro_rules! ops {
    (same { $($same:ident)* } last { $($plain:ident $last:ident,)* } own { $($(#[$doc:meta])* $own:ident,)* }) => {
        #[repr(u16)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum X { $($same,)* $($last,)* $($(#[$doc])* $own,)* }
        impl X {
            pub const ALL: &'static [X] = &[$(X::$same,)* $(X::$last,)* $(X::$own,)*];

            /// The operation with the same meaning, if the instruction carries over directly.
            fn same(op: Op) -> Option<X> {
                match op {
                    $(Op::$same => Some(X::$same),)*
                    _ => None,
                }
            }

            /// The form that takes operand b from the last result. For `Select` it is the condition.
            fn from_last(self) -> Option<X> {
                match self {
                    $(X::$plain => Some(X::$last),)*
                    _ => None,
                }
            }
        }
    };
}

ops! {
    same {
        Add Sub Mul And Or Xor Shl ShrU ShrS Rotl Rotr AddW SubW MulW AndW OrW XorW ShlW ShrUW
        ShrSW RotlW RotrW DivU DivS RemU RemS DivUW DivSW RemUW RemSW MulHU MulHS Eq Ne LtU LtS
        LeU LeS EqW NeW LtUW LtSW LeUW LeSW
        AddI MulI AndI OrI XorI ShlI ShrUI ShrSI RotlI AddIW MulIW AndIW OrIW XorIW ShlIW ShrUIW
        ShrSIW RotlIW EqI NeI LtUI LtSI GtUI GtSI EqIW NeIW LtUIW LtSIW GtUIW GtSIW Ld8U Ld8S
        Ld16U Ld16S Ld32U Ld32S Ld64
        Clz Ctz Popcnt ClzW CtzW PopcntW Sext8 Sext16 Sext32 MemGrow
        St8 St16 St32 St64
        Select MemSize MemCopy MemFill GlobalGet GlobalSet
    }
    last {
        Add AddA, AddI AddIA, Sub SubA, Mul MulA, MulI MulIA, And AndA, AndI AndIA, Or OrA,
        OrI OrIA, Xor XorA, XorI XorIA, Shl ShlA, ShlI ShlIA, ShrU ShrUA, ShrUI ShrUIA,
        ShrS ShrSA, ShrSI ShrSIA, Rotl RotlA, RotlI RotlIA, Rotr RotrA, AddW AddWA, AddIW AddIWA,
        SubW SubWA, MulW MulWA, MulIW MulIWA, AndW AndWA, AndIW AndIWA, OrW OrWA, OrIW OrIWA,
        XorW XorWA, XorIW XorIWA, ShlW ShlWA, ShlIW ShlIWA, ShrUW ShrUWA, ShrUIW ShrUIWA,
        ShrSW ShrSWA, ShrSIW ShrSIWA, RotlW RotlWA, RotlIW RotlIWA, RotrW RotrWA, Eq EqA,
        EqW EqWA, Ne NeA, NeW NeWA, LtU LtUA, LtUW LtUWA, LtS LtSA, LtSW LtSWA, LeU LeUA,
        LeUW LeUWA, LeS LeSA, LeSW LeSWA, EqI EqIA, EqIW EqIWA, NeI NeIA, NeIW NeIWA, LtUI LtUIA,
        LtUIW LtUIWA, LtSI LtSIA, LtSIW LtSIWA, GtUI GtUIA, GtUIW GtUIWA, GtSI GtSIA,
        GtSIW GtSIWA, MulHU MulHUA, MulHS MulHSA, Clz ClzA, Ctz CtzA, Popcnt PopcntA, ClzW ClzWA,
        CtzW CtzWA, PopcntW PopcntWA, Sext8 Sext8A, Sext16 Sext16A, Sext32 Sext32A, Ld8U Ld8UA,
        Ld8S Ld8SA, Ld16U Ld16UA, Ld16S Ld16SA, Ld32U Ld32UA, Ld32S Ld32SA, Ld64 Ld64A,
        BrEq BrEqA, BrEqW BrEqWA, BrNe BrNeA, BrNeW BrNeWA, BrLtU BrLtUA, BrLtUW BrLtUWA,
        BrLtS BrLtSA, BrLtSW BrLtSWA, BrLeU BrLeUA, BrLeUW BrLeUWA, BrLeS BrLeSA, BrLeSW BrLeSWA,
        BrEqK BrEqKA, BrEqWK BrEqWKA, BrNeK BrNeKA, BrNeWK BrNeWKA, BrLtUK BrLtUKA,
        BrLtUWK BrLtUWKA, BrLtSK BrLtSKA, BrLtSWK BrLtSWKA, BrLeUK BrLeUKA, BrLeUWK BrLeUWKA,
        BrLeSK BrLeSKA, BrLeSWK BrLeSWKA, BrGtUK BrGtUKA, BrGtUWK BrGtUWKA, BrGtSK BrGtSKA,
        BrGtSWK BrGtSWKA, BrGeUK BrGeUKA, BrGeUWK BrGeUWKA, BrGeSK BrGeSKA, BrGeSWK BrGeSWKA,
        AndK AndKA, Mov MovA, Select SelectA, St8 St8A, St16 St16A, St32 St32A, St64 St64A,
        Mov2 Mov2A, AddMov AddMovA, AddLd32U AddLd32UA, AddLd64 AddLd64A, IndexLd8U IndexLd8UA, Copy32 Copy32A,
        Copy64 Copy64A, XorRotl XorRotlA, MulAdd MulAddA, AddK AddKA, XorK XorKA,
        MovJmp MovJmpA, AddJmp AddJmpA, StepBrLtUW StepBrLtUWA,
        AddBrLtUW AddBrLtUWA, Ld8UBrEqWK Ld8UBrEqWKA, Ld8UBrNeWK Ld8UBrNeWKA,
    }
    own {
        // Stores that take the value from the last result.
        St8V, St16V, St32V, St64V,
        /// Starts a block of `a` instructions and charges its cost, `imm | t << 32`.
        Block,
        /// a = `imm | t << 32`
        Const,
        /// a = low half of b, with `imm` as the high half
        SetHigh,
        Mov,
        // Operations with the constant `imm | t << 32`.
        AndK, AddK, XorK,

        // Pairs of instructions that are common in contracts, run in one step. Each does the first
        // half completely before it reads operands of the second.
        /// a = b; c = cell `imm`
        Mov2,
        /// a = b +w imm; c = cell t
        AddMov,
        /// a = b +w imm; c = mem[a + t]
        AddLd32U, AddLd64,
        /// a = b +w c; cell `imm` = mem[a + t]
        IndexLd8U,
        /// a = mem[b + imm]; mem[c + t] = a
        Copy32, Copy64,
        /// a = b ^ c; cell `imm` = a rotated left by t
        XorRotl,
        /// a = b * c; cell t = a + cell `imm`
        MulAdd,

        /// Jumps through entries `imm..imm + t` of the target list.
        BrTable,
        // Compare b with c and jump to t.
        BrEq, BrNe, BrLtU, BrLtS, BrLeU, BrLeS,
        BrEqW, BrNeW, BrLtUW, BrLtSW, BrLeUW, BrLeSW,
        // Compare b with the sign-extended imm and jump to t.
        BrEqK, BrNeK, BrLtUK, BrLtSK, BrLeUK, BrLeSK, BrGtUK, BrGtSK, BrGeUK, BrGeSK,
        BrEqWK, BrNeWK, BrLtUWK, BrLtSWK, BrLeUWK, BrLeSWK, BrGtUWK, BrGtSWK, BrGeUWK, BrGeSWK,
        /// a = b +w imm, then compares a with c.
        AddBrLtUW,
        /// a = a +w low half of imm; b = b +w high half, both sign-extended; then compares b with c.
        StepBrLtUW,
        /// a = mem[b + imm], then compares a with the constant c.
        Ld8UBrEqWK, Ld8UBrNeWK,
        /// a = b, then jumps to t.
        MovJmp,
        /// a = b +w imm, then jumps to t.
        AddJmp,
        /// a = imm, then jumps to t.
        ConstJmp,
        Jmp,
        /// Calls `imm`, then continues with the block at t. The callee's frame starts at c, the
        /// caller's registers at b.
        Call,
        /// As `Call`, through table entry a, checking type `imm`.
        CallInd,
        /// Calls import `imm`. The registers start at b and the frame ends at c.
        Host,
        /// Returns. The registers start at b.
        Ret,
        Trap,
    }
}

/// What a call needs to know about a function.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FastFunc {
    /// Position of the first block, and its cost.
    pub entry: u32,
    pub cost: u64,
    pub params: u32,
    /// Slots and out cells.
    pub frame: u32,
    /// First register cell.
    pub regs: u32,
}

#[derive(Debug, Default)]
pub(crate) struct Fast {
    pub code: Vec<XInst>,
    pub funcs: Vec<FastFunc>,
    /// Targets of all jump tables.
    pub targets: Vec<u32>,
    /// Registers that some block reads before writing. Their values must survive calls and returns.
    /// Compiled contracts have none.
    pub carried: u16,
}

/// Comparisons, in the order b ? c.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cond {
    Eq,
    Ne,
    LtU,
    LtS,
    LeU,
    LeS,
    GtU,
    GtS,
    GeU,
    GeS,
}

impl Cond {
    /// The condition with its operands exchanged.
    fn swap(self) -> Cond {
        use Cond::*;
        match self {
            Eq => Eq,
            Ne => Ne,
            LtU => GtU,
            LtS => GtS,
            LeU => GeU,
            LeS => GeS,
            GtU => LtU,
            GtS => LtS,
            GeU => LeU,
            GeS => LeS,
        }
    }

    fn not(self) -> Cond {
        use Cond::*;
        match self {
            Eq => Ne,
            Ne => Eq,
            LtU => GeU,
            LtS => GeS,
            LeU => GtU,
            LeS => GtS,
            GtU => LeU,
            GtS => LeS,
            GeU => LtU,
            GeS => LtS,
        }
    }

    /// Branch on two cells. Greater-than forms must be swapped first.
    fn cells(self, w: bool) -> Option<X> {
        use Cond::*;
        Some(match (self, w) {
            (Eq, false) => X::BrEq,
            (Ne, false) => X::BrNe,
            (LtU, false) => X::BrLtU,
            (LtS, false) => X::BrLtS,
            (LeU, false) => X::BrLeU,
            (LeS, false) => X::BrLeS,
            (Eq, true) => X::BrEqW,
            (Ne, true) => X::BrNeW,
            (LtU, true) => X::BrLtUW,
            (LtS, true) => X::BrLtSW,
            (LeU, true) => X::BrLeUW,
            (LeS, true) => X::BrLeSW,
            _ => return None,
        })
    }

    /// Branch on a cell and a constant.
    fn constant(self, w: bool) -> X {
        use Cond::*;
        match (self, w) {
            (Eq, false) => X::BrEqK,
            (Ne, false) => X::BrNeK,
            (LtU, false) => X::BrLtUK,
            (LtS, false) => X::BrLtSK,
            (LeU, false) => X::BrLeUK,
            (LeS, false) => X::BrLeSK,
            (GtU, false) => X::BrGtUK,
            (GtS, false) => X::BrGtSK,
            (GeU, false) => X::BrGeUK,
            (GeS, false) => X::BrGeSK,
            (Eq, true) => X::BrEqWK,
            (Ne, true) => X::BrNeWK,
            (LtU, true) => X::BrLtUWK,
            (LtS, true) => X::BrLtSWK,
            (LeU, true) => X::BrLeUWK,
            (LeS, true) => X::BrLeSWK,
            (GtU, true) => X::BrGtUWK,
            (GtS, true) => X::BrGtSWK,
            (GeU, true) => X::BrGeUWK,
            (GeS, true) => X::BrGeSWK,
        }
    }
}

/// The comparison that an RIR branch makes, and whether it is 32 bits wide.
fn branch_cond(op: Op) -> Option<(Cond, bool)> {
    Some(match op {
        Op::BrEq => (Cond::Eq, false),
        Op::BrNe => (Cond::Ne, false),
        Op::BrLtU => (Cond::LtU, false),
        Op::BrLtS => (Cond::LtS, false),
        Op::BrLeU => (Cond::LeU, false),
        Op::BrLeS => (Cond::LeS, false),
        Op::BrEqW => (Cond::Eq, true),
        Op::BrNeW => (Cond::Ne, true),
        Op::BrLtUW => (Cond::LtU, true),
        Op::BrLtSW => (Cond::LtS, true),
        Op::BrLeUW => (Cond::LeU, true),
        Op::BrLeSW => (Cond::LeS, true),
        _ => return None,
    })
}

/// The comparison that computes a 0 or 1: condition, 32 bits wide, second operand is `imm`.
fn compare_cond(op: X) -> Option<(Cond, bool, bool)> {
    Some(match op {
        X::Eq => (Cond::Eq, false, false),
        X::Ne => (Cond::Ne, false, false),
        X::LtU => (Cond::LtU, false, false),
        X::LtS => (Cond::LtS, false, false),
        X::LeU => (Cond::LeU, false, false),
        X::LeS => (Cond::LeS, false, false),
        X::EqW => (Cond::Eq, true, false),
        X::NeW => (Cond::Ne, true, false),
        X::LtUW => (Cond::LtU, true, false),
        X::LtSW => (Cond::LtS, true, false),
        X::LeUW => (Cond::LeU, true, false),
        X::LeSW => (Cond::LeS, true, false),
        X::EqI => (Cond::Eq, false, true),
        X::NeI => (Cond::Ne, false, true),
        X::LtUI => (Cond::LtU, false, true),
        X::LtSI => (Cond::LtS, false, true),
        X::GtUI => (Cond::GtU, false, true),
        X::GtSI => (Cond::GtS, false, true),
        X::EqIW => (Cond::Eq, true, true),
        X::NeIW => (Cond::Ne, true, true),
        X::LtUIW => (Cond::LtU, true, true),
        X::LtSIW => (Cond::LtS, true, true),
        X::GtUIW => (Cond::GtU, true, true),
        X::GtSIW => (Cond::GtS, true, true),
        _ => return None,
    })
}

const fn bit(r: u8) -> u16 {
    1 << r
}

/// Registers an instruction reads and writes. The result register of a host call is written
/// between blocks, so it is not included.
fn effects(m: &Module, i: &Inst) -> (u16, u16) {
    let (a, b, c, d) = (bit(i.a), bit(i.b), bit(i.c), bit(i.d));
    match i.op.fmt() {
        Fmt::AI if i.op == Op::Lih => (a, a),
        Fmt::AI | Fmt::A => (0, a),
        Fmt::AB | Fmt::ABI => (b, a),
        Fmt::ABC => (b | c, a),
        Fmt::ABCD => (b | c | d, a),
        Fmt::BCI | Fmt::BrBC => (b | c, 0),
        Fmt::UseABC => (a | b | c, 0),
        Fmt::BI | Fmt::BrB => (b, 0),
        Fmt::I if i.op == Op::Host => (bit(m.imports[i.imm as usize].params as u8) - 1, 0),
        Fmt::I | Fmt::None => (0, 0),
    }
}

/// Where the value of a register is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loc {
    /// In the register's own cell.
    Own,
    /// In a slot or out cell that has not changed since.
    Cell(u16),
    Const(u64),
}

/// Cells an emitted instruction reads, by field: a, b, c, imm.
#[derive(Clone, Copy, Default)]
struct Use {
    writes: Option<u16>,
    reads: [Option<u16>; 4],
}

struct Lower<'a> {
    module: &'a Module,
    out: Fast,
    /// Effects of the instructions emitted for the current block, from `start` on.
    uses: Vec<Use>,
    start: usize,
    loc: [Loc; NUM_REGS as usize],
    /// The instruction that last wrote each register's own cell in this block.
    def: [Option<usize>; NUM_REGS as usize],
    /// First register cell of the current function.
    regs: u16,
}

/// Lowers validated code. Branch targets in `code` are global block indexes.
pub(crate) fn lower(module: &Module, code: &[Inst], blocks: &[Block], funcs: &[FuncInfo], tables: &[Vec<u32>]) -> Fast {
    let end = |b: usize| blocks.get(b + 1).map_or(code.len(), |n| n.start as usize);
    // Registers each block reads before writing them, and registers it writes.
    let summary: Vec<(u16, u16)> = (0..blocks.len())
        .map(|b| {
            code[blocks[b].start as usize..end(b)].iter().fold((0, 0), |(exposed, written), i| {
                let (r, w) = effects(module, i);
                (exposed | (r & !written), written | w)
            })
        })
        .collect();
    // A host call always writes r0. If that is the only way into a block, r0 does not have to
    // survive anything else for the block to read it.
    let mut is_target = vec![false; blocks.len()];
    for t in code.iter().filter(|i| i.op.is_terminator() && matches!(i.op.fmt(), Fmt::I | Fmt::BrB | Fmt::BrBC)) {
        if !matches!(t.op, Op::Call | Op::Host | Op::Trap) {
            is_target[t.imm as usize] = true;
        }
    }
    for t in tables.iter().flatten() {
        is_target[*t as usize] = true;
    }
    let carried = (0..blocks.len()).fold(0, |m, b| {
        // The instruction before a block ends the block before it.
        let after_host = b > 0 && code[blocks[b].start as usize - 1].op == Op::Host;
        m | if after_host && !is_target[b] { summary[b].0 & !bit(0) } else { summary[b].0 }
    });
    // What may be read at the start of a block or after it. One step of precision is enough.
    let live_in = |b: usize| summary[b].0 | (carried & !summary[b].1);

    let mut l = Lower {
        module,
        out: Fast { carried, ..Default::default() },
        uses: vec![],
        start: 0,
        loc: [Loc::Own; NUM_REGS as usize],
        def: [None; NUM_REGS as usize],
        regs: 0,
    };
    // A callee's frame starts at its caller's out cells. If it is smaller than those, the rest still
    // belongs to the caller, so registers go behind the largest out area any caller could have.
    let max_outs = funcs.iter().map(|f| f.outs).max().unwrap_or(0);
    let mut block_pc = Vec::with_capacity(blocks.len());
    let mut live = vec![];
    for (fi, f) in funcs.iter().enumerate() {
        let last = funcs.get(fi + 1).map_or(blocks.len(), |n| n.entry as usize);
        let regs = (f.slots + f.outs).max(max_outs);
        l.regs = regs as u16;
        l.out.funcs.push(FastFunc {
            entry: l.out.code.len() as u32,
            cost: blocks[f.entry as usize].cost,
            params: f.params,
            frame: f.slots + f.outs,
            regs,
        });
        for b in f.entry as usize..last {
            block_pc.push(l.out.code.len() as u32);
            let insts = &code[blocks[b].start as usize..end(b)];
            let term = insts[insts.len() - 1];
            let live_out = match term.op {
                Op::Trap => 0,
                Op::Jmp => live_in(term.imm as usize),
                Op::Host => live_in(b + 1),
                Op::Call | Op::CallInd | Op::Ret | Op::BrTable => carried,
                _ => live_in(term.imm as usize) | live_in(b + 1),
            };
            // Registers that may be read after each instruction.
            live.clear();
            let mut after = live_out;
            for i in insts.iter().rev() {
                live.push(after);
                let (r, w) = effects(module, i);
                after = (after & !w) | r;
            }
            l.block(blocks[b].cost);
            for (i, live) in insts[..insts.len() - 1].iter().zip(live.iter().rev()) {
                l.inst(i, f, *live);
            }
            l.terminator(&term, f, live_out, tables);
            fuse_pairs(&mut l.out.code, l.start);
            let len = l.out.code.len() - l.start;
            l.out.code[l.start - 1].a = len.min(u16::MAX as usize) as u16;
        }
    }
    for (k, i) in l.out.code.iter_mut().enumerate() {
        if is_branch(i.op) {
            i.t = block_pc[i.t as usize];
        } else if matches!(i.op, X::Call | X::CallInd) {
            i.t = k as u32 + 1;
        }
    }
    forward(&mut l.out.code);
    for t in &mut l.out.targets {
        *t = block_pc[*t as usize];
    }
    l.out
}

/// Merges pairs of instructions in the block that starts at `start`.
fn fuse_pairs(code: &mut Vec<XInst>, start: usize) {
    let (mut from, mut to) = (start, start);
    while from < code.len() {
        let pair = code.get(from + 1).and_then(|second| fuse_pair(&code[from], second));
        from += if pair.is_some() { 2 } else { 1 };
        code[to] = pair.unwrap_or(code[from - 1]);
        to += 1;
        // The end of a copy loop is three instructions: two increments and a comparison.
        if to >= start + 2 {
            if let Some(i) = fuse_step(&code[to - 2], &code[to - 1]) {
                to -= 1;
                code[to - 1] = i;
            }
        }
    }
    code.truncate(to);
}

fn fuse_step(p: &XInst, q: &XInst) -> Option<XInst> {
    let small = |i: &XInst| i.a == i.b && i.imm as i32 == i.imm as i16 as i32;
    if p.op != X::AddIW || q.op != X::AddBrLtUW || p.a == q.a || !small(p) || !small(q) {
        return None;
    }
    Some(XInst::new(X::StepBrLtUW, [p.a, q.a, q.c], p.imm & 0xffff | q.imm << 16, q.t))
}

fn fuse_pair(p: &XInst, q: &XInst) -> Option<XInst> {
    use X::*;
    // The second instruction uses the result of the first as operand b.
    let chained = q.b == p.a;
    let new = |op, abc, imm, t| Some(XInst::new(op, abc, imm, t));
    match (p.op, q.op) {
        (Mov, Mov) => new(Mov2, [p.a, p.b, q.a], q.b as u32, 0),
        (AddIW, Mov) => new(AddMov, [p.a, p.b, q.a], p.imm, q.b as u32),
        (AddIW, Ld32U) if chained => new(AddLd32U, [p.a, p.b, q.a], p.imm, q.imm),
        (AddIW, Ld64) if chained => new(AddLd64, [p.a, p.b, q.a], p.imm, q.imm),
        (AddW, Ld8U) if chained => new(IndexLd8U, [p.a, p.b, p.c], q.a as u32, q.imm),
        // The address of the store is read after the load has written its result, as before.
        (Ld32U, St32) if q.c == p.a => new(Copy32, [p.a, p.b, q.b], p.imm, q.imm),
        (Ld64, St64) if q.c == p.a => new(Copy64, [p.a, p.b, q.b], p.imm, q.imm),
        (Xor, RotlI) if chained => new(XorRotl, [p.a, p.b, p.c], q.a as u32, q.imm),
        (Mul, Add) if chained => new(MulAdd, [p.a, p.b, p.c], q.c as u32, q.a as u32),
        (Mul, Add) if q.c == p.a => new(MulAdd, [p.a, p.b, p.c], q.b as u32, q.a as u32),
        (Mov, Jmp) => new(MovJmp, [p.a, p.b, 0], 0, q.t),
        (AddIW, Jmp) => new(AddJmp, [p.a, p.b, 0], p.imm, q.t),
        (Const, Jmp) if p.t == 0 => new(ConstJmp, [p.a, 0, 0], p.imm, q.t),
        (AddIW, BrLtUW) if chained => new(AddBrLtUW, [p.a, p.b, q.c], p.imm, q.t),
        (Ld8U, BrEqWK) if chained && q.imm <= 0xffff => {
            new(Ld8UBrEqWK, [p.a, p.b, q.imm as u16], p.imm, q.t)
        }
        (Ld8U, BrNeWK) if chained && q.imm <= 0xffff => {
            new(Ld8UBrNeWK, [p.a, p.b, q.imm as u16], p.imm, q.t)
        }
        _ => None,
    }
}

/// Lets instructions take operands from the last result where they can.
fn forward(code: &mut [XInst]) {
    // Cells known to hold the last result. A move adds one, so keep the latest two.
    let mut held: [Option<u16>; 2] = [None; 2];
    for i in code {
        if i.op == X::Block {
            held = [None; 2];
            continue;
        }
        let last = |x: u16| held.contains(&Some(x));
        let mov = i.op == X::Mov;
        let result = i.op.result(i);
        match i.op {
            X::Select => {
                if last(i.imm as u16) {
                    *i = i.with(X::SelectA);
                }
            }
            X::St8 | X::St16 | X::St32 | X::St64 if !last(i.b) && last(i.c) => {
                *i = i.with(match i.op {
                    X::St8 => X::St8V,
                    X::St16 => X::St16V,
                    X::St32 => X::St32V,
                    _ => X::St64V,
                });
            }
            op => {
                if let Some(x) = op.from_last() {
                    if !last(i.b) && op.commutes() && last(i.c) {
                        std::mem::swap(&mut i.b, &mut i.c);
                    }
                    if last(i.b) {
                        *i = i.with(x);
                    }
                }
            }
        }
        if mov {
            // Both cells hold the value now. An older copy may too, but two are enough.
            held = [Some(i.a), Some(i.b)];
        } else if result.is_some() {
            held = [result, None];
        }
    }
}

impl X {
    /// True if swapping cells b and c changes nothing.
    fn commutes(self) -> bool {
        use X::*;
        matches!(
            self,
            Add | Mul | And | Or | Xor | Eq | Ne | AddW | MulW | AndW | OrW | XorW | EqW | NeW | BrEq | BrNe
                | BrEqW | BrNeW | IndexLd8U | XorRotl | MulAdd
        )
    }

    /// The cell of the last result that an instruction writes. Must not miss any result.
    fn result(self, i: &XInst) -> Option<u16> {
        use X::*;
        match self {
            Block | St8 | St16 | St32 | St64 | MemCopy | MemFill | GlobalSet | BrTable | Call | CallInd | Host
            | Ret | Trap => None,
            _ if is_branch(self) => None,
            Mov2 | AddMov | AddLd32U | AddLd64 => Some(i.c),
            IndexLd8U | XorRotl => Some(i.imm as u16),
            MulAdd => Some(i.t as u16),
            _ => Some(i.a),
        }
    }
}

fn is_branch(op: X) -> bool {
    (X::BrEq as u16..=X::Jmp as u16).contains(&(op as u16))
}

impl Lower<'_> {
    fn block(&mut self, cost: u64) {
        self.uses.clear();
        self.loc = [Loc::Own; NUM_REGS as usize];
        self.def = [None; NUM_REGS as usize];
        let i = XInst::new(X::Block, [0; 3], cost as u32, (cost >> 32) as u32);
        self.out.code.push(i);
        self.start = self.out.code.len();
    }

    fn own(&self, r: u8) -> u16 {
        self.regs + r as u16
    }

    fn emit(&mut self, op: X, abc: [u16; 3], imm: u32, t: u32, uses: Use) {
        self.out.code.push(XInst::new(op, abc, imm, t));
        self.uses.push(uses);
    }

    /// Emits an instruction that writes register `r`.
    fn emit_def(&mut self, op: X, r: u8, b: Option<u16>, c: Option<u16>, imm: u32, t: u32) {
        let a = self.own(r);
        let uses = Use { writes: Some(a), reads: [None, b, c, None] };
        self.emit(op, [a, b.unwrap_or(0), c.unwrap_or(0)], imm, t, uses);
        self.loc[r as usize] = Loc::Own;
        self.def[r as usize] = Some(self.uses.len() - 1);
    }

    /// Moves the value of a register into its own cell.
    fn settle(&mut self, r: u8) {
        match self.loc[r as usize] {
            Loc::Own => {}
            Loc::Cell(s) => self.emit_def(X::Mov, r, Some(s), None, 0, 0),
            Loc::Const(k) => self.emit_def(X::Const, r, None, None, k as u32, (k >> 32) as u32),
        }
    }

    /// The cell that holds the value of a register.
    fn cell(&mut self, r: u8) -> u16 {
        if let Loc::Cell(s) = self.loc[r as usize] {
            return s;
        }
        self.settle(r);
        self.own(r)
    }

    fn constant(&self, r: u8) -> Option<u64> {
        match self.loc[r as usize] {
            Loc::Const(k) => Some(k),
            _ => None,
        }
    }

    /// Writes a register to a slot or out cell.
    fn store(&mut self, s: u16, r: u8, live: u16) {
        if self.loc[r as usize] == Loc::Cell(s) {
            return;
        }
        // Registers that stand for the old value need it now, if anything still reads them.
        for q in 0..NUM_REGS {
            if self.loc[q as usize] == Loc::Cell(s) {
                if live & bit(q) != 0 {
                    self.settle(q);
                } else {
                    self.loc[q as usize] = Loc::Own;
                    self.def[q as usize] = None;
                }
            }
        }
        match self.loc[r as usize] {
            Loc::Own => {
                if !self.redirect(s, r) {
                    let b = self.own(r);
                    let uses = Use { writes: Some(s), reads: [None, Some(b), None, None] };
                    self.emit(X::Mov, [s, b, 0], 0, 0, uses);
                }
            }
            Loc::Cell(b) => {
                let uses = Use { writes: Some(s), reads: [None, Some(b), None, None] };
                self.emit(X::Mov, [s, b, 0], 0, 0, uses);
            }
            Loc::Const(k) => {
                let uses = Use { writes: Some(s), ..Default::default() };
                self.emit(X::Const, [s, 0, 0], k as u32, (k >> 32) as u32, uses);
            }
        }
    }

    /// Makes the instruction that computed register `r` write to `s` instead. This moves the write
    /// to `s` earlier, so nothing in between may read or write `s`. A trap in between is fine,
    /// because no one can read the frame afterwards.
    fn redirect(&mut self, s: u16, r: u8) -> bool {
        let Some(d) = self.def[r as usize] else { return false };
        if self.uses.len() - d > REDIRECT_DISTANCE {
            return false;
        }
        if self.uses[d + 1..].iter().any(|u| u.writes == Some(s) || u.reads.contains(&Some(s))) {
            return false;
        }
        let own = self.own(r);
        self.uses[d].writes = Some(s);
        self.out.code[self.start + d].a = s;
        for k in d + 1..self.uses.len() {
            for f in 0..4 {
                if self.uses[k].reads[f] == Some(own) {
                    self.uses[k].reads[f] = Some(s);
                    let i = &mut self.out.code[self.start + k];
                    match f {
                        0 => i.a = s,
                        1 => i.b = s,
                        2 => i.c = s,
                        _ => i.imm = s as u32,
                    }
                }
            }
        }
        self.loc[r as usize] = Loc::Cell(s);
        self.def[r as usize] = None;
        true
    }

    fn inst(&mut self, i: &Inst, f: &FuncInfo, live: u16) {
        match i.op {
            Op::Li => self.loc[i.a as usize] = Loc::Const(i.imm as i32 as i64 as u64),
            Op::Lih => match self.constant(i.a) {
                Some(k) => self.loc[i.a as usize] = Loc::Const(k & 0xffff_ffff | (i.imm as u64) << 32),
                None => {
                    let b = self.cell(i.a);
                    self.emit_def(X::SetHigh, i.a, Some(b), None, i.imm, 0);
                }
            },
            Op::Mov => match self.loc[i.b as usize] {
                Loc::Own if i.a == i.b => {}
                Loc::Own => {
                    let b = self.own(i.b);
                    self.emit_def(X::Mov, i.a, Some(b), None, 0, 0);
                }
                l => self.loc[i.a as usize] = l,
            },
            Op::SlotGet => self.loc[i.a as usize] = Loc::Cell(i.imm as u16),
            Op::OutGet => self.loc[i.a as usize] = Loc::Cell((f.slots + i.imm) as u16),
            Op::SlotSet => self.store(i.imm as u16, i.b, live),
            Op::OutSet => self.store((f.slots + i.imm) as u16, i.b, live),
            Op::And | Op::Add | Op::Xor if self.constant(i.b).or(self.constant(i.c)).is_some() => {
                let (k, other) = match self.constant(i.c) {
                    Some(k) => (k, i.b),
                    None => (self.constant(i.b).unwrap(), i.c),
                };
                let b = self.cell(other);
                let x = match i.op {
                    Op::And => X::AndK,
                    Op::Add => X::AddK,
                    _ => X::XorK,
                };
                self.emit_def(x, i.a, Some(b), None, k as u32, (k >> 32) as u32);
            }
            Op::Select => {
                let (b, c, d) = (self.cell(i.b), self.cell(i.c), self.cell(i.d));
                self.emit_def(X::Select, i.a, Some(b), Some(c), d as u32, 0);
                self.uses.last_mut().unwrap().reads[3] = Some(d);
            }
            op => {
                let x = X::same(op).unwrap();
                match op.fmt() {
                    Fmt::ABC => {
                        let (b, c) = (self.cell(i.b), self.cell(i.c));
                        self.emit_def(x, i.a, Some(b), Some(c), 0, 0);
                    }
                    Fmt::AB | Fmt::ABI => {
                        let b = self.cell(i.b);
                        self.emit_def(x, i.a, Some(b), None, i.imm, 0);
                    }
                    Fmt::A | Fmt::AI => self.emit_def(x, i.a, None, None, i.imm, 0),
                    Fmt::BCI => {
                        let (b, c) = (self.cell(i.b), self.cell(i.c));
                        let uses = Use { writes: None, reads: [None, Some(b), Some(c), None] };
                        self.emit(x, [0, b, c], i.imm, 0, uses);
                    }
                    Fmt::UseABC => {
                        let (a, b, c) = (self.cell(i.a), self.cell(i.b), self.cell(i.c));
                        let uses = Use { writes: None, reads: [Some(a), Some(b), Some(c), None] };
                        self.emit(x, [a, b, c], 0, 0, uses);
                    }
                    Fmt::BI => {
                        let b = self.cell(i.b);
                        let uses = Use { writes: None, reads: [None, Some(b), None, None] };
                        self.emit(x, [0, b, 0], i.imm, 0, uses);
                    }
                    _ => unreachable!("{op:?} ends a block"),
                }
            }
        }
    }

    /// Moves registers that later blocks may read into their own cells.
    fn settle_all(&mut self, live: u16) {
        for r in 0..NUM_REGS {
            if live & bit(r) != 0 {
                self.settle(r);
            }
        }
    }

    fn terminator(&mut self, i: &Inst, f: &FuncInfo, live: u16, tables: &[Vec<u32>]) {
        let regs = self.regs;
        let none = Use::default();
        if let Some((cond, w)) = branch_cond(i.op) {
            self.settle_all(live);
            return self.branch(cond, w, i.b, i.c, i.imm);
        }
        match i.op {
            Op::BrZ | Op::BrNz => {
                let cond = if i.op == Op::BrZ { Cond::Eq } else { Cond::Ne };
                if self.fuse(cond, i.b, live, i.imm) {
                    return;
                }
                self.settle_all(live);
                let b = self.cell(i.b);
                self.emit(cond.constant(false), [0, b, 0], 0, i.imm, none);
            }
            Op::Jmp => {
                self.settle_all(live);
                self.emit(X::Jmp, [0; 3], 0, i.imm, none);
            }
            Op::BrTable => {
                self.settle_all(live);
                let b = self.cell(i.b);
                let t = &tables[i.imm as usize];
                self.emit(X::BrTable, [0, b, 0], self.out.targets.len() as u32, t.len() as u32, none);
                self.out.targets.extend(t);
            }
            Op::Call => {
                self.settle_all(live);
                self.emit(X::Call, [0, regs, f.slots as u16], i.imm, 0, none);
            }
            Op::CallInd => {
                self.settle_all(live);
                let b = self.cell(i.b);
                self.emit(X::CallInd, [b, regs, f.slots as u16], i.imm, 0, none);
            }
            Op::Host => {
                self.settle_all(live | effects(self.module, i).0);
                self.emit(X::Host, [0, regs, (f.slots + f.outs) as u16], i.imm, 0, none);
            }
            Op::Ret => {
                self.settle_all(live);
                self.emit(X::Ret, [0, regs, 0], 0, 0, none);
            }
            Op::Trap => self.emit(X::Trap, [0; 3], i.imm, 0, none),
            op => unreachable!("{op:?} does not end a block"),
        }
    }

    fn branch(&mut self, cond: Cond, w: bool, b: u8, c: u8, target: u32) {
        // A 32-bit comparison sees only the low half. A 64-bit one needs a sign-extended half.
        let short = |k: Option<u64>| k.filter(|k| w || *k as i32 as i64 as u64 == *k).map(|k| k as u32);
        if let Some(k) = short(self.constant(c)) {
            let b = self.cell(b);
            return self.emit(cond.constant(w), [0, b, 0], k, target, Use::default());
        }
        if let Some(k) = short(self.constant(b)) {
            let c = self.cell(c);
            return self.emit(cond.swap().constant(w), [0, c, 0], k, target, Use::default());
        }
        let (b, c) = (self.cell(b), self.cell(c));
        self.emit(cond.cells(w).unwrap(), [0, b, c], 0, target, Use::default());
    }

    /// Merges a comparison with the branch that tests its result, if nothing else reads the result.
    fn fuse(&mut self, cond: Cond, r: u8, live: u16, target: u32) -> bool {
        let last = self.uses.len().wrapping_sub(1);
        if live & bit(r) != 0 || self.loc[r as usize] != Loc::Own || self.def[r as usize] != Some(last) {
            return false;
        }
        let i = *self.out.code.last().unwrap();
        let Some((mut test, w, imm)) = compare_cond(i.op) else { return false };
        // Settling a register must not change what the comparison reads.
        let overwritten = |x: u16| {
            (0..NUM_REGS).any(|q| live & bit(q) != 0 && self.loc[q as usize] != Loc::Own && self.own(q) == x)
        };
        if overwritten(i.b) || !imm && overwritten(i.c) {
            return false;
        }
        self.out.code.pop();
        self.uses.pop();
        self.def[r as usize] = None;
        self.settle_all(live);
        if cond == Cond::Eq {
            test = test.not();
        }
        if imm {
            self.emit(test.constant(w), [0, i.b, 0], i.imm, target, Use::default());
        } else if let Some(x) = test.cells(w) {
            self.emit(x, [0, i.b, i.c], 0, target, Use::default());
        } else {
            self.emit(test.swap().cells(w).unwrap(), [0, i.c, i.b], 0, target, Use::default());
        }
        true
    }
}
