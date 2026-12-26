//! Instruction set and the 8-byte instruction encoding.

/// Which instruction fields an opcode uses. Unused fields must be zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fmt {
    /// a = f(imm)
    AI,
    /// a = f(b)
    AB,
    /// a = f(b, c)
    ABC,
    /// a = f(b, imm)
    ABI,
    /// a = d != 0 ? b : c
    ABCD,
    /// mem[b + imm] = c
    BCI,
    /// a
    A,
    /// a, b and c are all inputs
    UseABC,
    /// cell[imm] = b
    BI,
    /// branch on b, or b and c, to imm
    BrB,
    BrBC,
    /// imm only
    I,
    None,
}

macro_rules! ops {
    ($($name:ident $text:literal $fmt:ident $term:literal),* $(,)?) => {
        #[repr(u8)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Op { $($name),* }
        impl Op {
            pub const ALL: &'static [Op] = &[$(Op::$name),*];
            pub const fn text(self) -> &'static str { match self { $(Op::$name => $text),* } }
            pub const fn fmt(self) -> Fmt { match self { $(Op::$name => Fmt::$fmt),* } }
            /// True if the instruction ends a block.
            pub const fn is_terminator(self) -> bool { match self { $(Op::$name => $term),* } }
        }
    };
}

ops! {
    // Constants, moves
    Li "li" AI false, Lih "lih" AI false, Mov "mov" AB false,
    // Arithmetic
    Add "add" ABC false, Sub "sub" ABC false, Mul "mul" ABC false, And "and" ABC false,
    Or "or" ABC false, Xor "xor" ABC false, Shl "shl" ABC false, ShrU "shru" ABC false,
    ShrS "shrs" ABC false, Rotl "rotl" ABC false, Rotr "rotr" ABC false,
    AddW "add.w" ABC false, SubW "sub.w" ABC false, MulW "mul.w" ABC false, AndW "and.w" ABC false,
    OrW "or.w" ABC false, XorW "xor.w" ABC false, ShlW "shl.w" ABC false, ShrUW "shru.w" ABC false,
    ShrSW "shrs.w" ABC false, RotlW "rotl.w" ABC false, RotrW "rotr.w" ABC false,
    // Immediate arithmetic
    AddI "addi" ABI false, MulI "muli" ABI false, AndI "andi" ABI false, OrI "ori" ABI false,
    XorI "xori" ABI false, ShlI "shli" ABI false, ShrUI "shrui" ABI false, ShrSI "shrsi" ABI false,
    RotlI "rotli" ABI false,
    AddIW "addi.w" ABI false, MulIW "muli.w" ABI false, AndIW "andi.w" ABI false, OrIW "ori.w" ABI false,
    XorIW "xori.w" ABI false, ShlIW "shli.w" ABI false, ShrUIW "shrui.w" ABI false, ShrSIW "shrsi.w" ABI false,
    RotlIW "rotli.w" ABI false,
    // Division
    DivU "divu" ABC false, DivS "divs" ABC false, RemU "remu" ABC false, RemS "rems" ABC false,
    DivUW "divu.w" ABC false, DivSW "divs.w" ABC false, RemUW "remu.w" ABC false, RemSW "rems.w" ABC false,
    // High multiply
    MulHU "mulhu" ABC false, MulHS "mulhs" ABC false,
    // Bit counts
    Clz "clz" AB false, Ctz "ctz" AB false, Popcnt "popcnt" AB false,
    ClzW "clz.w" AB false, CtzW "ctz.w" AB false, PopcntW "popcnt.w" AB false,
    // Sign extension, always to 64 bits
    Sext8 "sext8" AB false, Sext16 "sext16" AB false, Sext32 "sext32" AB false,
    // Comparison
    Eq "eq" ABC false, Ne "ne" ABC false, LtU "ltu" ABC false, LtS "lts" ABC false,
    LeU "leu" ABC false, LeS "les" ABC false,
    EqI "eqi" ABI false, NeI "nei" ABI false, LtUI "ltui" ABI false, LtSI "ltsi" ABI false,
    GtUI "gtui" ABI false, GtSI "gtsi" ABI false,
    EqW "eq.w" ABC false, NeW "ne.w" ABC false, LtUW "ltu.w" ABC false, LtSW "lts.w" ABC false,
    LeUW "leu.w" ABC false, LeSW "les.w" ABC false,
    EqIW "eqi.w" ABI false, NeIW "nei.w" ABI false, LtUIW "ltui.w" ABI false, LtSIW "ltsi.w" ABI false,
    GtUIW "gtui.w" ABI false, GtSIW "gtsi.w" ABI false,
    // Selection
    Select "select" ABCD false,
    // Memory access
    Ld8U "ld8u" ABI false, Ld8S "ld8s" ABI false, Ld16U "ld16u" ABI false, Ld16S "ld16s" ABI false,
    Ld32U "ld32u" ABI false, Ld32S "ld32s" ABI false, Ld64 "ld64" ABI false,
    St8 "st8" BCI false, St16 "st16" BCI false, St32 "st32" BCI false, St64 "st64" BCI false,
    // Bulk memory
    MemSize "mem.size" A false, MemGrow "mem.grow" AB false,
    MemCopy "mem.copy" UseABC false, MemFill "mem.fill" UseABC false,
    // Slots and globals
    SlotGet "slot.get" AI false, SlotSet "slot.set" BI false, OutGet "out.get" AI false,
    OutSet "out.set" BI false, GlobalGet "global.get" AI false, GlobalSet "global.set" BI false,
    // Jumps
    Jmp "jmp" I true, BrZ "br.z" BrB true, BrNz "br.nz" BrB true, BrTable "brtable" BI true,
    // Compare and branch
    BrEq "br.eq" BrBC true, BrNe "br.ne" BrBC true, BrLtU "br.ltu" BrBC true,
    BrLtS "br.lts" BrBC true, BrLeU "br.leu" BrBC true, BrLeS "br.les" BrBC true,
    BrEqW "br.eq.w" BrBC true, BrNeW "br.ne.w" BrBC true, BrLtUW "br.ltu.w" BrBC true,
    BrLtSW "br.lts.w" BrBC true, BrLeUW "br.leu.w" BrBC true, BrLeSW "br.les.w" BrBC true,
    // Calls and exits
    Call "call" I true, CallInd "call.ind" BI true, Host "host" I true, Ret "ret" None true, Trap "trap" I true,
}

pub const NUM_REGS: u8 = 10;

/// A decoded instruction. `aux` is not represented because it must be zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inst {
    pub op: Op,
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub imm: u32,
}

impl Inst {
    pub const fn new(op: Op, a: u8, b: u8, c: u8, imm: u32) -> Self {
        Inst { op, a, b, c, d: 0, imm }
    }

    pub const fn encode(self) -> u64 {
        self.op as u64
            | (self.a as u64) << 8
            | (self.b as u64) << 12
            | (self.c as u64) << 16
            | (self.d as u64) << 20
            | (self.imm as u64) << 32
    }

    /// Decodes an instruction. Rejects unknown opcodes, register fields above 9,
    /// and nonzero unused fields, so each instruction has one encoding.
    pub fn decode(w: u64) -> Result<Self, &'static str> {
        let op = *Op::ALL.get((w & 0xff) as usize).ok_or("unknown opcode")?;
        let f = |s: u32| ((w >> s) & 0xf) as u8;
        let i = Inst { op, a: f(8), b: f(12), c: f(16), d: f(20), imm: (w >> 32) as u32 };
        if (w >> 24) & 0xff != 0 {
            return Err("nonzero aux field");
        }
        let (a, b, c, d, imm) = match op.fmt() {
            Fmt::AI => (true, false, false, false, true),
            Fmt::AB => (true, true, false, false, false),
            Fmt::ABC | Fmt::UseABC => (true, true, true, false, false),
            Fmt::ABI => (true, true, false, false, true),
            Fmt::ABCD => (true, true, true, true, false),
            Fmt::BCI | Fmt::BrBC => (false, true, true, false, true),
            Fmt::A => (true, false, false, false, false),
            Fmt::BI | Fmt::BrB => (false, true, false, false, true),
            Fmt::I => (false, false, false, false, true),
            Fmt::None => (false, false, false, false, false),
        };
        for (used, v) in [(a, i.a), (b, i.b), (c, i.c), (d, i.d)] {
            if used && v >= NUM_REGS {
                return Err("register out of range");
            }
            if !used && v != 0 {
                return Err("nonzero unused register field");
            }
        }
        if !imm && i.imm != 0 {
            return Err("nonzero unused immediate");
        }
        Ok(i)
    }
}

impl std::fmt::Display for Inst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Inst { op, a, b, c, d, imm } = *self;
        let t = op.text();
        let s = imm as i32;
        match op.fmt() {
            Fmt::AI => write!(f, "{t} r{a}, {s}"),
            Fmt::AB => write!(f, "{t} r{a}, r{b}"),
            Fmt::ABC | Fmt::UseABC => write!(f, "{t} r{a}, r{b}, r{c}"),
            Fmt::ABI => write!(f, "{t} r{a}, r{b}, {s}"),
            Fmt::ABCD => write!(f, "{t} r{a}, r{b}, r{c}, r{d}"),
            Fmt::BCI => write!(f, "{t} [r{b}+{imm}], r{c}"),
            Fmt::A => write!(f, "{t} r{a}"),
            Fmt::BI => write!(f, "{t} {imm}, r{b}"),
            Fmt::BrB => write!(f, "{t} r{b}, b{imm}"),
            Fmt::BrBC => write!(f, "{t} r{b}, r{c}, b{imm}"),
            Fmt::I if op == Op::Jmp => write!(f, "{t} b{imm}"),
            Fmt::I => write!(f, "{t} {imm}"),
            Fmt::None => write!(f, "{t}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opcode_count_matches_spec() {
        assert_eq!(Op::ALL.len(), 129);
        for (i, op) in Op::ALL.iter().enumerate() {
            assert_eq!(*op as usize, i);
        }
    }

    #[test]
    fn decode_is_the_inverse_of_encode_and_nothing_else_decodes() {
        // Every accepted word re-encodes to itself, so the encoding is canonical.
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut ok = 0;
        for i in 0..2_000_000u64 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            // Mostly known opcodes with some fields cleared, so that a good share decodes.
            let mut w = x;
            if i % 8 != 0 {
                w = w & !0xff & !(0xff << 24) | (x >> 40) % 129;
                for (bit, field) in [(0, 0xf << 8), (1, 0xf << 12), (2, 0xf << 16), (3, 0xf << 20), (4, !0 << 32)] {
                    if x >> (50 + bit) & 1 == 0 {
                        w &= !field;
                    }
                }
            }
            if let Ok(inst) = Inst::decode(w) {
                assert_eq!(inst.encode(), w);
                ok += 1;
            }
        }
        assert!(ok > 10_000);
    }
}
