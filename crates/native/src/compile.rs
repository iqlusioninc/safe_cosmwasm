//! Expands RIR to x86-64 machine code with one fixed template per instruction.
//!
//! There is no register allocation and no optimization across instructions. A template may use rcx
//! and rdx freely, and leaves every guest register that it does not write unchanged.

use crate::asm::{cc, imm, op, shift, wide, Asm, Rel};
use rir::module::NULL_FUNC;
use rir::validate::FuncInfo;
use rir::{Inst, Op, Program, Trap as Code};
use rir_check::abi::*;

/// No template is longer. With the function entry, which is at most [`MAX_ENTRY`] bytes, and
/// [`MAX_CHARGE`] bytes per block, this bounds the size of the output before compilation starts.
pub const MAX_TEMPLATE: usize = 80;
pub const MAX_ENTRY: usize = 224;
pub const MAX_CHARGE: usize = 20;

/// Compiles a program. The result contains code, then its tables, and does not depend on its address.
pub fn compile(prog: &Program) -> Result<Vec<u8>, String> {
    let mut c = Compiler { prog, a: Asm::default(), entries: vec![], blocks: vec![], links: vec![] };
    c.stubs();
    for f in 0..prog.funcs().len() {
        c.function(f)?;
        // The largest function and the tables stay far below the rest of the 32-bit range.
        if c.a.pos() > MAX_CODE {
            return Err("native code too large".into());
        }
    }
    c.tables();
    if c.a.pos() > MAX_CODE {
        return Err("native code too large".into());
    }
    Ok(c.a.code)
}

/// What a relative address must point at.
enum Target {
    Block(u32),
    Func(u32),
    FuncTable,
    JumpTable(u32),
}

struct Compiler<'a> {
    prog: &'a Program,
    a: Asm,
    /// Offset of each function.
    entries: Vec<usize>,
    /// Offset of each block of the program.
    blocks: Vec<usize>,
    links: Vec<(Rel, Target)>,
}

fn stub(t: Code) -> usize {
    t as usize * STUB_SIZE
}

fn cell(k: u32) -> i32 {
    (k * 8) as i32
}

impl Compiler<'_> {
    fn stubs(&mut self) {
        for k in 0..STUBS {
            if k > 0 {
                self.a.mov_imm(RCX, k as u64);
                if k == Code::OutOfGas as usize {
                    self.a.rr(op::XOR, false, GAS, GAS);
                }
                self.a.jmp_mem(BASE, EXIT);
            } else {
                self.a.code.push(0xcc);
            }
            self.a.align(STUB_SIZE);
        }
    }

    fn trap_if(&mut self, cc: u8, t: Code) {
        self.a.jcc_to(cc, stub(t));
    }

    fn function(&mut self, func: usize) -> Result<(), String> {
        let prog = self.prog;
        let f = prog.funcs()[func];
        let frame = f.slots + f.outs;
        self.entries.push(self.a.pos());
        for (k, b) in prog.func_blocks(func).enumerate() {
            self.blocks.push(self.a.pos());
            let start = self.a.pos();
            if k == 0 {
                self.a.cmp_mem(RSP, BASE, RSP_LIMIT);
                self.trap_if(cc::B, Code::CallDepth);
                self.a.lea(true, RCX, FRAME, None, cell(frame));
                self.a.cmp_mem(RCX, BASE, SLOTS_END);
                self.trap_if(cc::A, Code::SlotStack);
            }
            let cost = prog.blocks()[b].cost;
            match i32::try_from(cost) {
                Ok(c) => self.a.ri(imm::SUB, true, GAS, c),
                Err(_) => {
                    self.a.mov_imm(RCX, cost);
                    self.a.rr(op::SUB, true, GAS, RCX);
                }
            }
            self.trap_if(cc::B, Code::OutOfGas);
            if k == 0 {
                self.zero(f.params, frame);
            }
            if self.a.pos() - start > if k == 0 { MAX_ENTRY } else { MAX_CHARGE } {
                return Err("block start longer than its bound".into());
            }
            for i in prog.block_code(b) {
                let start = self.a.pos();
                self.inst(i, &f)?;
                if self.a.pos() - start > MAX_TEMPLATE {
                    return Err(format!("template of {i} longer than its bound"));
                }
            }
        }
        Ok(())
    }

    /// Zeroes the cells of a new frame that hold no arguments.
    fn zero(&mut self, from: u32, to: u32) {
        let a = &mut self.a;
        match to - from {
            0 => {}
            1 => {
                a.rr(op::XOR, false, RCX, RCX);
                a.store64(RCX, FRAME, cell(from));
            }
            n if n <= UNROLL => {
                a.zero_x();
                for k in (from..to - 2).step_by(2) {
                    a.store_x(FRAME, cell(k));
                }
                a.store_x(FRAME, cell(to - 2));
            }
            _ => {
                a.lea(true, RCX, FRAME, None, cell(from));
                a.lea(true, RDX, FRAME, None, cell(to - 2));
                a.zero_x();
                let top = a.pos();
                a.store_x(RCX, 0);
                a.ri(imm::ADD, true, RCX, 16);
                a.rr(op::CMP, true, RCX, RDX);
                a.jcc_to(cc::B, top);
                a.store_x(RDX, 0);
            }
        }
    }

    /// a = b op c
    fn bin(&mut self, op: u8, w: bool, i: &Inst, commutes: bool) {
        let (a, b, c) = regs(i);
        if a == b {
            self.a.rr(op, w, a, c);
        } else if a == c && commutes {
            self.a.rr(op, w, a, b);
        } else if a == c {
            self.a.mov(RCX, c);
            self.a.mov(a, b);
            self.a.rr(op, w, a, RCX);
        } else {
            self.a.mov(a, b);
            self.a.rr(op, w, a, c);
        }
    }

    fn bin_imm(&mut self, op: u8, w: bool, i: &Inst) {
        let (a, b, _) = regs(i);
        self.copy(a, b);
        self.a.ri(op, w, a, i.imm as i32);
    }

    fn copy(&mut self, a: Reg, b: Reg) {
        if a != b {
            self.a.mov(a, b);
        }
    }

    fn rotate(&mut self, op: u8, w: bool, i: &Inst) {
        let (a, b, c) = regs(i);
        self.a.mov(RCX, c);
        self.copy(a, b);
        self.a.shift_cl(op, w, a);
    }

    fn shift_imm(&mut self, op: u8, w: bool, i: &Inst) {
        let (a, b, _) = regs(i);
        self.copy(a, b);
        self.a.shift_imm(op, w, a, i.imm as u8 & if w { 63 } else { 31 });
    }

    /// Turns the flags into 0 or 1.
    fn flag(&mut self, cc: u8, a: Reg) {
        self.a.setcc(cc, RCX);
        self.a.movzx8(a, RCX);
    }

    fn compare(&mut self, cc: u8, w: bool, i: &Inst) {
        let (a, b, c) = regs(i);
        self.a.rr(op::CMP, w, b, c);
        self.flag(cc, a);
    }

    fn compare_imm(&mut self, cc: u8, w: bool, i: &Inst) {
        let (a, b, _) = regs(i);
        self.a.ri(imm::CMP, w, b, i.imm as i32);
        self.flag(cc, a);
    }

    /// Puts the address in rcx and returns the displacement that completes it.
    fn address(&mut self, i: &Inst) -> i32 {
        self.a.rr(op::MOV, false, RCX, GUEST[i.b as usize]);
        match i32::try_from(i.imm) {
            Ok(d) => d,
            Err(_) => {
                // Displacements are signed, so a large offset is added first.
                self.a.mov_imm(RDX, i.imm as u64);
                self.a.rr(op::ADD, true, RCX, RDX);
                0
            }
        }
    }

    fn load(&mut self, opcode: &[u8], w: bool, i: &Inst) {
        let d = self.address(i);
        self.a.load(opcode, w, GUEST[i.a as usize], BASE, Some((RCX, 1)), d);
    }

    fn store(&mut self, size: u32, i: &Inst) {
        let d = self.address(i);
        self.a.store(size, GUEST[i.c as usize], BASE, Some((RCX, 1)), d);
    }

    /// r0 lives in rax. Keeps it if the instruction writes another register.
    fn save(&mut self, i: &Inst) {
        if i.a != 0 {
            self.a.store64(RAX, BASE, SAVE);
        }
    }

    fn restore(&mut self, i: &Inst, result: Reg) {
        self.copy(GUEST[i.a as usize], result);
        if i.a != 0 {
            self.a.load64(RAX, BASE, SAVE);
        }
    }

    fn mul_high(&mut self, op: u8, i: &Inst) {
        let (_, b, c) = regs(i);
        self.save(i);
        self.a.mov(RCX, c);
        self.copy(RAX, b);
        self.a.wide(op, true, RCX);
        self.restore(i, RDX);
    }

    fn divide(&mut self, w: bool, signed: bool, rem: bool, i: &Inst) {
        let (_, b, c) = regs(i);
        self.a.rr(op::TEST, w, c, c);
        self.trap_if(cc::E, Code::DivisionByZero);
        if signed && !rem {
            // Zero if and only if b is the lowest value and c is -1.
            self.a.mov_imm(RDX, if w { 1 << 63 } else { 1 << 31 });
            self.a.rr(op::XOR, w, RDX, b);
            self.a.lea(w, RCX, c, None, 1);
            self.a.rr(op::OR, w, RCX, RDX);
            self.trap_if(cc::E, Code::IntegerOverflow);
        }
        self.a.mov(RCX, c);
        if signed && rem {
            // A remainder by -1 is 0, as by 1, but the instruction faults for the lowest value.
            self.a.mov_imm(RDX, 1);
            self.a.ri(imm::CMP, w, RCX, -1);
            self.a.cmov(cc::E, true, RCX, RDX);
        }
        self.save(i);
        self.copy(RAX, b);
        if signed {
            self.a.sign_rdx(w);
        } else {
            self.a.rr(op::XOR, false, RDX, RDX);
        }
        self.a.wide(if signed { wide::IDIV } else { wide::DIV }, w, RCX);
        self.restore(i, if rem { RDX } else { RAX });
    }

    fn branch(&mut self, cc: u8, w: bool, i: &Inst) {
        let (_, b, c) = regs(i);
        self.a.rr(op::CMP, w, b, c);
        self.jump(cc, i);
    }

    fn jump(&mut self, cc: u8, i: &Inst) {
        let r = self.a.jcc(cc);
        self.links.push((r, Target::Block(i.imm)));
    }

    fn service(&mut self, number: u32, operand: u32) {
        self.a.mov_imm(RCX, (number | operand << 8) as u64);
    }

    fn move_frame(&mut self, op: u8, f: &FuncInfo) {
        if f.slots > 0 {
            self.a.ri(op, true, FRAME, cell(f.slots));
        }
    }

    fn inst(&mut self, i: &Inst, f: &FuncInfo) -> Result<(), String> {
        use Op::*;
        let (a, b, c) = regs(i);
        match i.op {
            Li => match i.imm {
                0 => self.a.rr(op::XOR, false, a, a),
                v => self.a.mov_imm(a, v as i32 as i64 as u64),
            },
            Lih => {
                self.a.rr(op::MOV, false, a, a);
                self.a.mov_imm(RDX, (i.imm as u64) << 32);
                self.a.rr(op::OR, true, a, RDX);
            }
            Mov => self.copy(a, b),

            Add | AddW if a != b && a != c => self.a.lea(i.op == Add, a, b, Some((c, 1)), 0),
            Add => self.bin(op::ADD, true, i, true),
            Sub => self.bin(op::SUB, true, i, false),
            And => self.bin(op::AND, true, i, true),
            Or => self.bin(op::OR, true, i, true),
            Xor => self.bin(op::XOR, true, i, true),
            AddW => self.bin(op::ADD, false, i, true),
            SubW => self.bin(op::SUB, false, i, false),
            AndW => self.bin(op::AND, false, i, true),
            OrW => self.bin(op::OR, false, i, true),
            XorW => self.bin(op::XOR, false, i, true),
            Mul | MulW => {
                let other = if a == c { b } else { c };
                if a != c {
                    self.copy(a, b);
                }
                self.a.imul(i.op == Mul, a, other);
            }
            Shl => self.a.shiftx(shift::SHL, true, a, b, c),
            ShrU => self.a.shiftx(shift::SHR, true, a, b, c),
            ShrS => self.a.shiftx(shift::SAR, true, a, b, c),
            ShlW => self.a.shiftx(shift::SHL, false, a, b, c),
            ShrUW => self.a.shiftx(shift::SHR, false, a, b, c),
            ShrSW => self.a.shiftx(shift::SAR, false, a, b, c),
            Rotl => self.rotate(shift::ROL, true, i),
            Rotr => self.rotate(shift::ROR, true, i),
            RotlW => self.rotate(shift::ROL, false, i),
            RotrW => self.rotate(shift::ROR, false, i),

            AddI | AddIW if a != b => self.a.lea(i.op == AddI, a, b, None, i.imm as i32),
            AddI => self.bin_imm(imm::ADD, true, i),
            AndI => self.bin_imm(imm::AND, true, i),
            OrI => self.bin_imm(imm::OR, true, i),
            XorI => self.bin_imm(imm::XOR, true, i),
            AddIW => self.bin_imm(imm::ADD, false, i),
            AndIW => self.bin_imm(imm::AND, false, i),
            OrIW => self.bin_imm(imm::OR, false, i),
            XorIW => self.bin_imm(imm::XOR, false, i),
            MulI => self.a.imul_imm(true, a, b, i.imm as i32),
            MulIW => self.a.imul_imm(false, a, b, i.imm as i32),
            ShlI => self.shift_imm(shift::SHL, true, i),
            ShrUI => self.shift_imm(shift::SHR, true, i),
            ShrSI => self.shift_imm(shift::SAR, true, i),
            RotlI => self.shift_imm(shift::ROL, true, i),
            ShlIW => self.shift_imm(shift::SHL, false, i),
            ShrUIW => self.shift_imm(shift::SHR, false, i),
            ShrSIW => self.shift_imm(shift::SAR, false, i),
            RotlIW => self.shift_imm(shift::ROL, false, i),

            DivU => self.divide(true, false, false, i),
            DivS => self.divide(true, true, false, i),
            RemU => self.divide(true, false, true, i),
            RemS => self.divide(true, true, true, i),
            DivUW => self.divide(false, false, false, i),
            DivSW => self.divide(false, true, false, i),
            RemUW => self.divide(false, false, true, i),
            RemSW => self.divide(false, true, true, i),
            MulHU => self.mul_high(wide::MUL, i),
            MulHS => self.mul_high(wide::IMUL, i),

            Clz => self.a.bits(0xbd, true, a, b),
            Ctz => self.a.bits(0xbc, true, a, b),
            Popcnt => self.a.bits(0xb8, true, a, b),
            ClzW => self.a.bits(0xbd, false, a, b),
            CtzW => self.a.bits(0xbc, false, a, b),
            PopcntW => self.a.bits(0xb8, false, a, b),
            Sext8 => self.a.movsx8(a, b),
            Sext16 => self.a.movsx16(a, b),
            Sext32 => self.a.movsx32(a, b),

            Eq => self.compare(cc::E, true, i),
            Ne => self.compare(cc::NE, true, i),
            LtU => self.compare(cc::B, true, i),
            LtS => self.compare(cc::L, true, i),
            LeU => self.compare(cc::BE, true, i),
            LeS => self.compare(cc::LE, true, i),
            EqI => self.compare_imm(cc::E, true, i),
            NeI => self.compare_imm(cc::NE, true, i),
            LtUI => self.compare_imm(cc::B, true, i),
            LtSI => self.compare_imm(cc::L, true, i),
            GtUI => self.compare_imm(cc::A, true, i),
            GtSI => self.compare_imm(cc::G, true, i),
            EqW => self.compare(cc::E, false, i),
            NeW => self.compare(cc::NE, false, i),
            LtUW => self.compare(cc::B, false, i),
            LtSW => self.compare(cc::L, false, i),
            LeUW => self.compare(cc::BE, false, i),
            LeSW => self.compare(cc::LE, false, i),
            EqIW => self.compare_imm(cc::E, false, i),
            NeIW => self.compare_imm(cc::NE, false, i),
            LtUIW => self.compare_imm(cc::B, false, i),
            LtSIW => self.compare_imm(cc::L, false, i),
            GtUIW => self.compare_imm(cc::A, false, i),
            GtSIW => self.compare_imm(cc::G, false, i),
            Select => {
                let d = GUEST[i.d as usize];
                self.a.rr(op::TEST, true, d, d);
                if a == b {
                    self.a.cmov(cc::E, true, a, c);
                } else {
                    self.copy(a, c);
                    self.a.cmov(cc::NE, true, a, b);
                }
            }

            Ld8U => self.load(&[0x0f, 0xb6], false, i),
            Ld8S => self.load(&[0x0f, 0xbe], true, i),
            Ld16U => self.load(&[0x0f, 0xb7], false, i),
            Ld16S => self.load(&[0x0f, 0xbf], true, i),
            Ld32U => self.load(&[0x8b], false, i),
            Ld32S => self.load(&[0x63], true, i),
            Ld64 => self.load(&[0x8b], true, i),
            St8 => self.store(1, i),
            St16 => self.store(2, i),
            St32 => self.store(4, i),
            St64 => self.store(8, i),

            MemSize => self.a.load64(a, BASE, MEM_PAGES),
            MemGrow | MemCopy | MemFill => {
                let number = match i.op {
                    MemGrow => GROW,
                    MemCopy => COPY,
                    _ => FILL,
                };
                self.service(number, i.a as u32 | (i.b as u32) << 4 | (i.c as u32) << 8);
                self.a.call_mem(BASE, SERVICE);
            }

            SlotGet => self.a.load64(a, FRAME, cell(i.imm)),
            SlotSet => self.a.store64(b, FRAME, cell(i.imm)),
            OutGet => self.a.load64(a, FRAME, cell(f.slots + i.imm)),
            OutSet => self.a.store64(b, FRAME, cell(f.slots + i.imm)),
            GlobalGet | GlobalSet => {
                let d = global(i.imm as usize, self.prog.module().globals.len())?;
                if i.op == GlobalGet {
                    self.a.load64(a, BASE, d);
                } else {
                    self.a.store64(b, BASE, d);
                }
            }

            Jmp => {
                let r = self.a.jmp();
                self.links.push((r, Target::Block(i.imm)));
            }
            BrZ | BrNz => {
                self.a.rr(op::TEST, true, b, b);
                self.jump(if i.op == BrZ { cc::E } else { cc::NE }, i);
            }
            BrEq => self.branch(cc::E, true, i),
            BrNe => self.branch(cc::NE, true, i),
            BrLtU => self.branch(cc::B, true, i),
            BrLtS => self.branch(cc::L, true, i),
            BrLeU => self.branch(cc::BE, true, i),
            BrLeS => self.branch(cc::LE, true, i),
            BrEqW => self.branch(cc::E, false, i),
            BrNeW => self.branch(cc::NE, false, i),
            BrLtUW => self.branch(cc::B, false, i),
            BrLtSW => self.branch(cc::L, false, i),
            BrLeUW => self.branch(cc::BE, false, i),
            BrLeSW => self.branch(cc::LE, false, i),
            BrTable => {
                let last = self.prog.jump_tables()[i.imm as usize].len() as u64 - 1;
                self.a.rr(op::MOV, false, RCX, b);
                self.a.mov_imm(RDX, last);
                self.a.rr(op::CMP, false, RCX, RDX);
                self.a.cmov(cc::A, false, RCX, RDX);
                let r = self.a.lea_code(RDX);
                self.links.push((r, Target::JumpTable(i.imm)));
                // Entries are relative to the start of their table.
                self.a.load(&[0x63], true, RCX, RDX, Some((RCX, 4)), 0);
                self.a.rr(op::ADD, true, RCX, RDX);
                self.a.jmp_reg(RCX);
            }

            // The callee's frame starts at the caller's outs.
            Call => {
                self.move_frame(imm::ADD, f);
                let r = self.a.call();
                self.links.push((r, Target::Func(i.imm)));
                self.move_frame(imm::SUB, f);
            }
            CallInd => {
                let len = self.prog.module().table.len() as i32;
                self.a.rr(op::MOV, false, RCX, b);
                self.a.ri(imm::CMP, false, RCX, len);
                self.trap_if(cc::AE, Code::TableOutOfBounds);
                let r = self.a.lea_code(RDX);
                self.links.push((r, Target::FuncTable));
                self.a.lea(true, RDX, RDX, Some((RCX, TABLE_ENTRY as u8)), 0);
                self.a.load(&[0x8b], false, RCX, RDX, None, 0);
                self.a.ri(imm::CMP, false, RCX, NULL_TYPE as i32);
                self.trap_if(cc::E, Code::NullFunction);
                self.a.ri(imm::CMP, false, RCX, i.imm as i32);
                self.trap_if(cc::NE, Code::TypeMismatch);
                // Entries are relative to their own address.
                self.a.load(&[0x63], true, RCX, RDX, None, 4);
                self.a.rr(op::ADD, true, RCX, RDX);
                self.move_frame(imm::ADD, f);
                self.a.call_reg(RCX);
                self.move_frame(imm::SUB, f);
            }
            Host => {
                if i.imm >= 1 << 24 {
                    return Err("too many imports".into());
                }
                self.service(HOST, i.imm);
                self.a.mov_imm(RDX, (f.slots + f.outs) as u64);
                self.a.call_mem(BASE, SERVICE);
            }
            Ret => self.a.ret(),
            Trap => {
                let r = self.a.jmp();
                self.a.link(r, i.imm as usize * STUB_SIZE);
            }
        }
        Ok(())
    }

    /// Appends the tables and fills in all relative addresses.
    fn tables(&mut self) {
        self.a.align(8);
        let funcs = self.a.pos();
        for f in &self.prog.module().table {
            let (ty, offset) = match *f {
                NULL_FUNC => (NULL_TYPE, 0),
                f => {
                    let offset = self.entries[f as usize] as i64 - self.a.pos() as i64;
                    (self.prog.funcs()[f as usize].ty, offset as i32)
                }
            };
            self.a.code.extend(ty.to_le_bytes());
            self.a.code.extend(offset.to_le_bytes());
        }
        let mut jumps = vec![];
        for t in self.prog.jump_tables() {
            let start = self.a.pos();
            jumps.push(start);
            for b in t {
                let offset = self.blocks[*b as usize] as i64 - start as i64;
                self.a.code.extend((offset as i32).to_le_bytes());
            }
        }
        for (at, target) in std::mem::take(&mut self.links) {
            let t = match target {
                Target::Block(b) => self.blocks[b as usize],
                Target::Func(f) => self.entries[f as usize],
                Target::FuncTable => funcs,
                Target::JumpTable(k) => jumps[k as usize],
            };
            self.a.link(at, t);
        }
    }
}

/// Machine registers of a, b and c.
fn regs(i: &Inst) -> (Reg, Reg, Reg) {
    (GUEST[i.a as usize], GUEST[i.b as usize], GUEST[i.c as usize])
}
