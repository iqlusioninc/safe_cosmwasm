//! Decodes the small part of x86-64 that native code may use. Everything else is an error.

use crate::abi::Reg;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alu {
    Add,
    Or,
    And,
    Sub,
    Xor,
    Cmp,
    Test,
    Mov,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    Rol,
    Ror,
    Shl,
    Shr,
    Sar,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wide {
    Mul,
    Imul,
    Div,
    Idiv,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bits {
    Lzcnt,
    Tzcnt,
    Popcnt,
}

/// Conversion of a narrow value to a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ext {
    U8,
    S8,
    U16,
    S16,
    U32,
    S32,
    X64,
}

/// `[base + index * scale + disp]`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mem {
    pub base: Reg,
    pub index: Option<(Reg, u8)>,
    pub disp: i32,
}

/// Condition codes, as in instruction encodings.
pub mod cc {
    pub const B: u8 = 2;
    pub const AE: u8 = 3;
    pub const E: u8 = 4;
    pub const NE: u8 = 5;
    pub const BE: u8 = 6;
    pub const A: u8 = 7;
    pub const L: u8 = 12;
    pub const GE: u8 = 13;
    pub const LE: u8 = 14;
    pub const G: u8 = 15;
}

/// A decoded instruction. `w` is true for 64-bit operands and false for 32-bit ones.
/// Targets are offsets from the start of the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum I {
    /// dst = dst op src
    RR { op: Alu, w: bool, dst: Reg, src: Reg },
    /// dst = dst op imm
    RI { op: Alu, w: bool, dst: Reg, imm: i32 },
    /// Zero-extends imm if it came with a 32-bit instruction.
    MovImm { dst: Reg, imm: u64 },
    ShiftI { op: Shift, w: bool, dst: Reg, count: u8 },
    /// Shifts by cl.
    ShiftCl { op: Shift, w: bool, dst: Reg },
    /// dst = src op count, without flags
    ShiftX { op: Shift, w: bool, dst: Reg, src: Reg, count: Reg },
    Imul { w: bool, dst: Reg, src: Reg },
    ImulI { w: bool, dst: Reg, src: Reg, imm: i32 },
    /// Works on rdx:rax.
    Wide { op: Wide, w: bool, src: Reg },
    /// Fills rdx with the sign of rax.
    SignRdx { w: bool },
    Bits { op: Bits, w: bool, dst: Reg, src: Reg },
    Extend { ext: Ext, dst: Reg, src: Reg },
    SetCc { cc: u8, dst: Reg },
    CMov { cc: u8, w: bool, dst: Reg, src: Reg },
    Lea { w: bool, dst: Reg, mem: Mem },
    LeaCode { dst: Reg, target: i64 },
    Load { ext: Ext, dst: Reg, mem: Mem },
    /// Stores the low `size` bytes.
    Store { size: u8, src: Reg, mem: Mem },
    /// Compares a 64-bit register with memory.
    CmpMem { reg: Reg, mem: Mem },
    /// xmm0 = 0
    ZeroX,
    /// Stores the 16 bytes of xmm0.
    StoreX { mem: Mem },
    Jcc { cc: u8, target: i64 },
    Jmp { target: i64 },
    JmpReg { reg: Reg },
    JmpMem { mem: Mem },
    Call { target: i64 },
    CallReg { reg: Reg },
    CallMem { mem: Mem },
    Ret,
    Int3,
}

pub type R<T> = Result<T, &'static str>;

enum Rm {
    Reg(Reg),
    Mem(Mem),
    /// Relative to the next instruction.
    Rip(i32),
}

struct Cursor<'a> {
    code: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn bytes<const N: usize>(&mut self) -> R<[u8; N]> {
        let b = self.code.get(self.at..self.at + N).ok_or("code ends inside an instruction")?;
        self.at += N;
        Ok(b.try_into().unwrap())
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.bytes::<1>()?[0])
    }
    fn i8(&mut self) -> R<i32> {
        Ok(self.u8()? as i8 as i32)
    }
    fn i32(&mut self) -> R<i32> {
        Ok(i32::from_le_bytes(self.bytes()?))
    }
    /// Target of a relative branch whose displacement comes next and is last.
    fn target(&mut self) -> R<i64> {
        let d = self.i32()?;
        Ok(self.at as i64 + d as i64)
    }

    /// Reads ModRM and what belongs to it. Returns the reg field and the operand.
    fn modrm(&mut self, r: u8, x: u8, b: u8) -> R<(Reg, Rm)> {
        let m = self.u8()?;
        let (mode, reg, rm) = (m >> 6, (m >> 3 & 7) | r << 3, m & 7);
        if mode == 3 {
            return Ok((reg, Rm::Reg(rm | b << 3)));
        }
        if mode == 0 {
            // Without a displacement, some base registers mean something else. Only the one form
            // that is needed, rip-relative, is accepted.
            if rm != 5 {
                return Err("address form");
            }
            return Ok((reg, Rm::Rip(self.i32()?)));
        }
        let (base, index) = if rm == 4 {
            let s = self.u8()?;
            let index = (s >> 3 & 7) | x << 3;
            ((s & 7) | b << 3, if index == 4 { None } else { Some((index, 1 << (s >> 6))) })
        } else {
            (rm | b << 3, None)
        };
        let disp = if mode == 1 { self.i8()? } else { self.i32()? };
        Ok((reg, Rm::Mem(Mem { base, index, disp })))
    }
}

/// Decodes the instruction at `at`. Returns it and the offset of the next one.
pub fn decode(code: &[u8], at: usize) -> R<(I, usize)> {
    let mut c = Cursor { code, at };
    let i = one(&mut c)?;
    Ok((i, c.at))
}

fn one(c: &mut Cursor) -> R<I> {
    let mut op = c.u8()?;
    if op == 0xc4 {
        return shiftx(c);
    }
    // At most one of these prefixes, then an optional REX prefix.
    let mut prefix = 0;
    if op == 0x66 || op == 0xf3 {
        prefix = op;
        op = c.u8()?;
    }
    let mut rex = 0;
    if op & 0xf0 == 0x40 {
        rex = op;
        op = c.u8()?;
    }
    let (w, r, x, b) = (rex & 8 != 0, rex >> 2 & 1, rex >> 1 & 1, rex & 1);
    if op == 0x0f {
        return two(c, prefix, rex);
    }
    if prefix == 0xf3 || prefix == 0x66 && op != 0x89 {
        return Err("prefix");
    }
    let mov = |ext, dst, rm| match rm {
        Rm::Mem(mem) => Ok(I::Load { ext, dst, mem }),
        _ => Err("operand"),
    };
    Ok(match op {
        0x01 | 0x09 | 0x21 | 0x29 | 0x31 | 0x39 | 0x85 | 0x89 => {
            let alu = match op {
                0x01 => Alu::Add,
                0x09 => Alu::Or,
                0x21 => Alu::And,
                0x29 => Alu::Sub,
                0x31 => Alu::Xor,
                0x39 => Alu::Cmp,
                0x85 => Alu::Test,
                _ => Alu::Mov,
            };
            match (c.modrm(r, x, b)?, alu) {
                ((src, Rm::Mem(mem)), Alu::Mov) => {
                    let size = match (prefix, w) {
                        (0, true) => 8,
                        (0, false) => 4,
                        (_, false) => 2,
                        _ => return Err("prefix"),
                    };
                    I::Store { size, src, mem }
                }
                ((src, Rm::Reg(dst)), _) if prefix == 0 => I::RR { op: alu, w, dst, src },
                _ => return Err("operand"),
            }
        }
        0x88 => match c.modrm(r, x, b)? {
            // Without a REX prefix, registers 4 to 7 would mean ah to bh.
            (src, Rm::Mem(mem)) if rex != 0 => I::Store { size: 1, src, mem },
            _ => return Err("operand"),
        },
        0x8b => {
            let (dst, rm) = c.modrm(r, x, b)?;
            mov(if w { Ext::X64 } else { Ext::U32 }, dst, rm)?
        }
        0x63 if w => match c.modrm(r, x, b)? {
            (dst, Rm::Reg(src)) => I::Extend { ext: Ext::S32, dst, src },
            (dst, rm) => mov(Ext::S32, dst, rm)?,
        },
        0x3b if w => match c.modrm(r, x, b)? {
            (reg, Rm::Mem(mem)) => I::CmpMem { reg, mem },
            _ => return Err("operand"),
        },
        0x8d => match c.modrm(r, x, b)? {
            (dst, Rm::Mem(mem)) => I::Lea { w, dst, mem },
            (dst, Rm::Rip(d)) if w => I::LeaCode { dst, target: c.at as i64 + d as i64 },
            _ => return Err("operand"),
        },
        0x81 | 0x83 => {
            let (n, rm) = c.modrm(0, x, b)?;
            let Rm::Reg(dst) = rm else { return Err("operand") };
            let alu = match n {
                0 => Alu::Add,
                1 => Alu::Or,
                4 => Alu::And,
                5 => Alu::Sub,
                6 => Alu::Xor,
                7 => Alu::Cmp,
                _ => return Err("opcode"),
            };
            let imm = if op == 0x83 { c.i8()? } else { c.i32()? };
            I::RI { op: alu, w, dst, imm }
        }
        0xc7 if w => match c.modrm(0, x, b)? {
            (0, Rm::Reg(dst)) => I::MovImm { dst, imm: c.i32()? as i64 as u64 },
            _ => return Err("operand"),
        },
        0xb8..=0xbf => {
            let dst = (op & 7) | b << 3;
            let imm = if w { u64::from_le_bytes(c.bytes()?) } else { u32::from_le_bytes(c.bytes()?) as u64 };
            I::MovImm { dst, imm }
        }
        0x69 => match c.modrm(r, x, b)? {
            (dst, Rm::Reg(src)) => I::ImulI { w, dst, src, imm: c.i32()? },
            _ => return Err("operand"),
        },
        0xc1 | 0xd3 => {
            let (n, Rm::Reg(dst)) = c.modrm(0, x, b)? else { return Err("operand") };
            let shift = match n {
                0 => Shift::Rol,
                1 => Shift::Ror,
                4 => Shift::Shl,
                5 => Shift::Shr,
                7 => Shift::Sar,
                _ => return Err("opcode"),
            };
            if op == 0xc1 {
                I::ShiftI { op: shift, w, dst, count: c.u8()? }
            } else {
                I::ShiftCl { op: shift, w, dst }
            }
        }
        0xf7 => {
            let (n, Rm::Reg(src)) = c.modrm(0, x, b)? else { return Err("operand") };
            let wide = match n {
                4 => Wide::Mul,
                5 => Wide::Imul,
                6 => Wide::Div,
                7 => Wide::Idiv,
                _ => return Err("opcode"),
            };
            I::Wide { op: wide, w, src }
        }
        0x99 => I::SignRdx { w },
        0xe8 => I::Call { target: c.target()? },
        0xe9 => I::Jmp { target: c.target()? },
        0xff => match c.modrm(0, x, b)? {
            (2, Rm::Reg(reg)) => I::CallReg { reg },
            (4, Rm::Reg(reg)) => I::JmpReg { reg },
            (2, Rm::Mem(mem)) => I::CallMem { mem },
            (4, Rm::Mem(mem)) => I::JmpMem { mem },
            _ => return Err("opcode"),
        },
        0xc3 if rex == 0 => I::Ret,
        0xcc if rex == 0 => I::Int3,
        _ => return Err("opcode"),
    })
}

/// Instructions that start with 0f.
fn two(c: &mut Cursor, prefix: u8, rex: u8) -> R<I> {
    let (w, r, x, b) = (rex & 8 != 0, rex >> 2 & 1, rex >> 1 & 1, rex & 1);
    let op = c.u8()?;
    if prefix == 0xf3 {
        let bits = match op {
            0xb8 => Bits::Popcnt,
            0xbc => Bits::Tzcnt,
            0xbd => Bits::Lzcnt,
            _ => return Err("opcode"),
        };
        return match c.modrm(r, x, b)? {
            (dst, Rm::Reg(src)) => Ok(I::Bits { op: bits, w, dst, src }),
            _ => Err("operand"),
        };
    }
    if prefix != 0 {
        return Err("prefix");
    }
    if (0x80..=0x8f).contains(&op) {
        return Ok(I::Jcc { cc: op & 15, target: c.target()? });
    }
    let (reg, rm) = c.modrm(r, x, b)?;
    Ok(match (op, rm) {
        (0x11, Rm::Mem(mem)) if reg == 0 => I::StoreX { mem },
        (0x57, Rm::Reg(0)) if reg == 0 => I::ZeroX,
        (0x40..=0x4f, Rm::Reg(src)) => I::CMov { cc: op & 15, w, dst: reg, src },
        // The register is a byte register, see above.
        (0x90..=0x9f, Rm::Reg(dst)) if rex != 0 && reg & 7 == 0 => I::SetCc { cc: op & 15, dst },
        (0xaf, Rm::Reg(src)) => I::Imul { w, dst: reg, src },
        (0xb6 | 0xb7 | 0xbe | 0xbf, rm) => {
            // Zero extension uses the 32-bit form and sign extension the 64-bit form.
            let ext = match (op, w) {
                (0xb6, false) => Ext::U8,
                (0xb7, false) => Ext::U16,
                (0xbe, true) => Ext::S8,
                (0xbf, true) => Ext::S16,
                _ => return Err("operand size"),
            };
            match rm {
                Rm::Reg(_) if rex == 0 => return Err("byte register"),
                Rm::Reg(src) => I::Extend { ext, dst: reg, src },
                Rm::Mem(mem) => I::Load { ext, dst: reg, mem },
                Rm::Rip(_) => return Err("operand"),
            }
        }
        _ => return Err("opcode"),
    })
}

/// shlx, shrx and sarx, the only accepted instructions with a VEX prefix.
fn shiftx(c: &mut Cursor) -> R<I> {
    let [p, q, op] = c.bytes()?;
    if p & 0x1f != 2 || q & 4 != 0 || op != 0xf7 {
        return Err("opcode");
    }
    let shift = match q & 3 {
        1 => Shift::Shl,
        2 => Shift::Sar,
        3 => Shift::Shr,
        _ => return Err("opcode"),
    };
    // These fields are inverted.
    let (r, x, b) = (!p >> 7 & 1, !p >> 6 & 1, !p >> 5 & 1);
    match c.modrm(r, x, b)? {
        (dst, Rm::Reg(src)) => Ok(I::ShiftX { op: shift, w: q & 0x80 != 0, dst, src, count: !q >> 3 & 15 }),
        _ => Err("operand"),
    }
}
