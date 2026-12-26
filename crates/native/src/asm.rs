//! Encodes the x86-64 instructions that the templates use.

use rir_check::abi::Reg;

/// Opcodes of `op r/m, r`.
pub mod op {
    pub const ADD: u8 = 0x01;
    pub const OR: u8 = 0x09;
    pub const AND: u8 = 0x21;
    pub const SUB: u8 = 0x29;
    pub const XOR: u8 = 0x31;
    pub const CMP: u8 = 0x39;
    pub const TEST: u8 = 0x85;
    pub const MOV: u8 = 0x89;
}

/// Opcode extensions for `op r/m, imm`.
pub mod imm {
    pub const ADD: u8 = 0;
    pub const OR: u8 = 1;
    pub const AND: u8 = 4;
    pub const SUB: u8 = 5;
    pub const XOR: u8 = 6;
    pub const CMP: u8 = 7;
}

/// Opcode extensions for shifts and rotates.
pub mod shift {
    pub const ROL: u8 = 0;
    pub const ROR: u8 = 1;
    pub const SHL: u8 = 4;
    pub const SHR: u8 = 5;
    pub const SAR: u8 = 7;
}

/// Opcode extensions for one-operand multiplication and division.
pub mod wide {
    pub const MUL: u8 = 4;
    pub const IMUL: u8 = 5;
    pub const DIV: u8 = 6;
    pub const IDIV: u8 = 7;
}

pub mod cc {
    pub const B: u8 = 2;
    pub const AE: u8 = 3;
    pub const E: u8 = 4;
    pub const NE: u8 = 5;
    pub const BE: u8 = 6;
    pub const A: u8 = 7;
    pub const L: u8 = 12;
    pub const LE: u8 = 14;
    pub const G: u8 = 15;
}

/// Place of a 32-bit value that is relative to the byte after it.
#[derive(Clone, Copy)]
pub struct Rel(pub usize);

#[derive(Default)]
pub struct Asm {
    pub code: Vec<u8>,
}

impl Asm {
    pub fn pos(&self) -> usize {
        self.code.len()
    }

    fn put(&mut self, b: &[u8]) {
        self.code.extend_from_slice(b);
    }

    /// REX prefix. Always present, which also gives access to the low byte of every register.
    fn rex(&mut self, w: bool, r: Reg, x: Reg, b: Reg) {
        self.code.push(0x40 | (w as u8) << 3 | (r >> 3) << 2 | (x >> 3) << 1 | b >> 3);
    }

    fn mod_reg(&mut self, r: Reg, b: Reg) {
        self.code.push(0xc0 | (r & 7) << 3 | b & 7);
    }

    /// ModRM, SIB and displacement for `[base + index * scale + disp]`.
    fn mod_mem(&mut self, r: Reg, base: Reg, index: Option<(Reg, u8)>, disp: i32) {
        let short = i8::try_from(disp);
        let mode = if short.is_ok() { 0x40 } else { 0x80 };
        match index {
            None if base & 7 != 4 => self.code.push(mode | (r & 7) << 3 | base & 7),
            _ => {
                self.code.push(mode | (r & 7) << 3 | 4);
                let (i, scale) = index.unwrap_or((4, 1));
                self.code.push((scale.trailing_zeros() as u8) << 6 | (i & 7) << 3 | base & 7);
            }
        }
        match short {
            Ok(d) => self.code.push(d as u8),
            Err(_) => self.put(&disp.to_le_bytes()),
        }
    }

    fn mem(&mut self, w: bool, opcode: &[u8], r: Reg, base: Reg, index: Option<(Reg, u8)>, disp: i32) {
        self.rex(w, r, index.map_or(0, |i| i.0), base);
        self.put(opcode);
        self.mod_mem(r, base, index, disp);
    }

    /// `op dst, src`
    pub fn rr(&mut self, op: u8, w: bool, dst: Reg, src: Reg) {
        self.rex(w, src, 0, dst);
        self.code.push(op);
        self.mod_reg(src, dst);
    }

    pub fn mov(&mut self, dst: Reg, src: Reg) {
        self.rr(op::MOV, true, dst, src);
    }

    /// `op dst, imm`
    pub fn ri(&mut self, op: u8, w: bool, dst: Reg, imm: i32) {
        self.rex(w, 0, 0, dst);
        match i8::try_from(imm) {
            Ok(i) => {
                self.code.push(0x83);
                self.mod_reg(op, dst);
                self.code.push(i as u8);
            }
            Err(_) => {
                self.code.push(0x81);
                self.mod_reg(op, dst);
                self.put(&imm.to_le_bytes());
            }
        }
    }

    pub fn mov_imm(&mut self, dst: Reg, v: u64) {
        if let Ok(v) = u32::try_from(v) {
            self.rex(false, 0, 0, dst);
            self.code.push(0xb8 | dst & 7);
            self.put(&v.to_le_bytes());
        } else if let Ok(v) = i32::try_from(v as i64) {
            self.rex(true, 0, 0, dst);
            self.code.push(0xc7);
            self.mod_reg(0, dst);
            self.put(&v.to_le_bytes());
        } else {
            self.rex(true, 0, 0, dst);
            self.code.push(0xb8 | dst & 7);
            self.put(&v.to_le_bytes());
        }
    }

    pub fn shift_imm(&mut self, op: u8, w: bool, dst: Reg, count: u8) {
        self.rex(w, 0, 0, dst);
        self.code.push(0xc1);
        self.mod_reg(op, dst);
        self.code.push(count);
    }

    /// Rotates by cl.
    pub fn shift_cl(&mut self, op: u8, w: bool, dst: Reg) {
        self.rex(w, 0, 0, dst);
        self.code.push(0xd3);
        self.mod_reg(op, dst);
    }

    /// shlx, shrx or sarx
    pub fn shiftx(&mut self, op: u8, w: bool, dst: Reg, src: Reg, count: Reg) {
        let pp = match op {
            shift::SHL => 1,
            shift::SAR => 2,
            _ => 3,
        };
        self.put(&[
            0xc4,
            (!dst >> 3 & 1) << 7 | 1 << 6 | (!src >> 3 & 1) << 5 | 2,
            (w as u8) << 7 | (!count & 15) << 3 | pp,
            0xf7,
        ]);
        self.mod_reg(dst, src);
    }

    /// Two-byte opcode with register operands.
    fn two(&mut self, w: bool, opcode: u8, dst: Reg, src: Reg) {
        self.rex(w, dst, 0, src);
        self.put(&[0x0f, opcode]);
        self.mod_reg(dst, src);
    }

    pub fn imul(&mut self, w: bool, dst: Reg, src: Reg) {
        self.two(w, 0xaf, dst, src);
    }

    pub fn imul_imm(&mut self, w: bool, dst: Reg, src: Reg, imm: i32) {
        self.rex(w, dst, 0, src);
        self.code.push(0x69);
        self.mod_reg(dst, src);
        self.put(&imm.to_le_bytes());
    }

    /// One-operand multiplication or division on rdx:rax.
    pub fn wide(&mut self, op: u8, w: bool, src: Reg) {
        self.rex(w, 0, 0, src);
        self.code.push(0xf7);
        self.mod_reg(op, src);
    }

    /// Fills rdx with the sign of rax.
    pub fn sign_rdx(&mut self, w: bool) {
        self.rex(w, 0, 0, 0);
        self.code.push(0x99);
    }

    /// lzcnt, tzcnt or popcnt, by last opcode byte
    pub fn bits(&mut self, opcode: u8, w: bool, dst: Reg, src: Reg) {
        self.code.push(0xf3);
        self.two(w, opcode, dst, src);
    }

    pub fn setcc(&mut self, cc: u8, dst: Reg) {
        self.two(false, 0x90 | cc, 0, dst);
    }

    pub fn cmov(&mut self, cc: u8, w: bool, dst: Reg, src: Reg) {
        self.two(w, 0x40 | cc, dst, src);
    }

    /// Zero-extends a byte.
    pub fn movzx8(&mut self, dst: Reg, src: Reg) {
        self.two(false, 0xb6, dst, src);
    }

    pub fn movsx8(&mut self, dst: Reg, src: Reg) {
        self.two(true, 0xbe, dst, src);
    }

    pub fn movsx16(&mut self, dst: Reg, src: Reg) {
        self.two(true, 0xbf, dst, src);
    }

    pub fn movsx32(&mut self, dst: Reg, src: Reg) {
        self.rex(true, dst, 0, src);
        self.code.push(0x63);
        self.mod_reg(dst, src);
    }

    pub fn lea(&mut self, w: bool, dst: Reg, base: Reg, index: Option<(Reg, u8)>, disp: i32) {
        self.mem(w, &[0x8d], dst, base, index, disp);
    }

    /// Loads with the given opcode. `w` selects 64-bit results, for sign extension.
    pub fn load(&mut self, opcode: &[u8], w: bool, dst: Reg, base: Reg, index: Option<(Reg, u8)>, disp: i32) {
        self.mem(w, opcode, dst, base, index, disp);
    }

    pub fn load64(&mut self, dst: Reg, base: Reg, disp: i32) {
        self.mem(true, &[0x8b], dst, base, None, disp);
    }

    pub fn store64(&mut self, src: Reg, base: Reg, disp: i32) {
        self.mem(true, &[0x89], src, base, None, disp);
    }

    pub fn store(&mut self, size: u32, src: Reg, base: Reg, index: Option<(Reg, u8)>, disp: i32) {
        if size == 2 {
            self.code.push(0x66);
        }
        self.mem(size == 8, &[if size == 1 { 0x88 } else { 0x89 }], src, base, index, disp);
    }

    /// Compares a register with a 64-bit cell.
    pub fn cmp_mem(&mut self, r: Reg, base: Reg, disp: i32) {
        self.mem(true, &[0x3b], r, base, None, disp);
    }

    /// xmm0 = 0
    pub fn zero_x(&mut self) {
        self.put(&[0x0f, 0x57, 0xc0]);
    }

    /// Stores xmm0.
    pub fn store_x(&mut self, base: Reg, disp: i32) {
        self.mem(false, &[0x0f, 0x11], 0, base, None, disp);
    }

    fn rel(&mut self) -> Rel {
        self.put(&[0; 4]);
        Rel(self.pos() - 4)
    }

    /// Points a relative value at an offset in the code.
    pub fn link(&mut self, at: Rel, target: usize) {
        let d = target as i64 - (at.0 as i64 + 4);
        self.code[at.0..at.0 + 4].copy_from_slice(&(d as i32).to_le_bytes());
    }

    pub fn jcc(&mut self, cc: u8) -> Rel {
        self.put(&[0x0f, 0x80 | cc]);
        self.rel()
    }

    pub fn jcc_to(&mut self, cc: u8, target: usize) {
        let r = self.jcc(cc);
        self.link(r, target);
    }

    pub fn jmp(&mut self) -> Rel {
        self.code.push(0xe9);
        self.rel()
    }

    pub fn call(&mut self) -> Rel {
        self.code.push(0xe8);
        self.rel()
    }

    /// Loads the address of something in the code.
    pub fn lea_code(&mut self, dst: Reg) -> Rel {
        self.rex(true, dst, 0, 0);
        self.put(&[0x8d, (dst & 7) << 3 | 5]);
        self.rel()
    }

    pub fn call_reg(&mut self, r: Reg) {
        self.rex(false, 0, 0, r);
        self.code.push(0xff);
        self.mod_reg(2, r);
    }

    pub fn jmp_reg(&mut self, r: Reg) {
        self.rex(false, 0, 0, r);
        self.code.push(0xff);
        self.mod_reg(4, r);
    }

    pub fn call_mem(&mut self, base: Reg, disp: i32) {
        self.mem(false, &[0xff], 2, base, None, disp);
    }

    pub fn jmp_mem(&mut self, base: Reg, disp: i32) {
        self.mem(false, &[0xff], 4, base, None, disp);
    }

    pub fn ret(&mut self) {
        self.code.push(0xc3);
    }

    /// Fills with trapping bytes up to the next multiple of `n`.
    pub fn align(&mut self, n: usize) {
        while self.pos() % n != 0 {
            self.code.push(0xcc);
        }
    }
}
