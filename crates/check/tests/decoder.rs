//! The checker's decoder must never accept bytes that a processor reads differently. iced-x86 is an
//! independent decoder to compare with.

use iced_x86::{Code, ConditionCode, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use rir_check::decode::*;

/// Number and size in bytes of a general register.
fn gpr(r: Register) -> Option<(u8, usize)> {
    let high = matches!(r, Register::AH | Register::BH | Register::CH | Register::DH);
    (r.is_gpr() && !high).then(|| (r.full_register().number() as u8, r.size()))
}

fn mem(i: &Instruction) -> Option<Mem> {
    // Segment overrides and 32-bit addresses must not be accepted.
    if i.has_segment_prefix() || i.memory_base().size() != 8 || i.is_ip_rel_memory_operand() {
        return None;
    }
    let index = match i.memory_index() {
        Register::None => None,
        r => Some((r.number() as u8, i.memory_index_scale() as u8)),
    };
    Some(Mem { base: i.memory_base().number() as u8, index, disp: i.memory_displacement64() as i64 as i32 })
}

fn condition(i: &Instruction) -> Option<u8> {
    use ConditionCode::*;
    [o, no, b, ae, e, ne, be, a, s, ns, p, np, l, ge, le, g].iter().position(|c| *c == i.condition_code()).map(|c| c as u8)
}

/// Translates iced's view to the checker's. `None` for everything the checker should not know.
fn translate(i: &Instruction) -> Option<I> {
    use Mnemonic as M;
    if i.has_lock_prefix() || i.has_rep_prefix() || i.has_repne_prefix() {
        return None;
    }
    let reg = |k: u32| if i.op_kind(k) == OpKind::Register { gpr(i.op_register(k)) } else { None };
    let is_mem = |k: u32| k < i.op_count() && i.op_kind(k) == OpKind::Memory;
    let is_imm = |k: u32| {
        k < i.op_count()
            && !matches!(i.op_kind(k), OpKind::Register | OpKind::Memory | OpKind::NearBranch64)
    };
    let wide = |size: usize| match size {
        8 => Some(true),
        4 => Some(false),
        _ => None,
    };
    let branch = || (i.op_kind(0) == OpKind::NearBranch64).then(|| i.near_branch64() as i64);
    let alu = match i.mnemonic() {
        M::Add => Some(Alu::Add),
        M::Or => Some(Alu::Or),
        M::And => Some(Alu::And),
        M::Sub => Some(Alu::Sub),
        M::Xor => Some(Alu::Xor),
        M::Cmp => Some(Alu::Cmp),
        M::Test => Some(Alu::Test),
        M::Mov => Some(Alu::Mov),
        _ => None,
    };
    if let Some(op) = alu {
        if i.op0_kind() == OpKind::Register && i.op1_kind() == OpKind::Register {
            let ((dst, n), (src, m)) = (reg(0)?, reg(1)?);
            return (n == m).then_some(I::RR { op, w: wide(n)?, dst, src });
        }
        if is_mem(0) && op == Alu::Mov && i.op1_kind() == OpKind::Register {
            let (src, n) = reg(1)?;
            return Some(I::Store { size: n as u8, src, mem: mem(i)? });
        }
        let (dst, n) = reg(0)?;
        if is_mem(1) {
            let mem = mem(i)?;
            return match op {
                Alu::Mov => Some(I::Load { ext: if wide(n)? { Ext::X64 } else { Ext::U32 }, dst, mem }),
                Alu::Cmp => wide(n)?.then_some(I::CmpMem { reg: dst, mem }),
                _ => None,
            };
        }
        let v = i.immediate(1);
        return match op {
            Alu::Mov => Some(I::MovImm { dst, imm: if wide(n)? { v } else { v as u32 as u64 } }),
            _ => Some(I::RI { op, w: wide(n)?, dst, imm: v as i32 }),
        };
    }
    let shift = match i.mnemonic() {
        M::Rol => Some(Shift::Rol),
        M::Ror => Some(Shift::Ror),
        M::Shl | M::Shlx => Some(Shift::Shl),
        M::Shr | M::Shrx => Some(Shift::Shr),
        M::Sar | M::Sarx => Some(Shift::Sar),
        _ => None,
    };
    if let Some(op) = shift {
        let (dst, n) = reg(0)?;
        let w = wide(n)?;
        return if i.op_count() == 3 {
            Some(I::ShiftX { op, w, dst, src: reg(1)?.0, count: reg(2)?.0 })
        } else if is_imm(1) {
            Some(I::ShiftI { op, w, dst, count: i.immediate(1) as u8 })
        } else {
            (i.op1_register() == Register::CL).then_some(I::ShiftCl { op, w, dst })
        };
    }
    Some(match i.mnemonic() {
        M::Imul if i.op_count() == 2 => I::Imul { w: wide(reg(0)?.1)?, dst: reg(0)?.0, src: reg(1)?.0 },
        M::Imul if i.op_count() == 3 => {
            I::ImulI { w: wide(reg(0)?.1)?, dst: reg(0)?.0, src: reg(1)?.0, imm: i.immediate(2) as i32 }
        }
        M::Mul | M::Imul | M::Div | M::Idiv => {
            let op = match i.mnemonic() {
                M::Mul => Wide::Mul,
                M::Imul => Wide::Imul,
                M::Div => Wide::Div,
                _ => Wide::Idiv,
            };
            I::Wide { op, w: wide(reg(0)?.1)?, src: reg(0)?.0 }
        }
        M::Cqo => I::SignRdx { w: true },
        M::Cdq => I::SignRdx { w: false },
        M::Lzcnt | M::Tzcnt | M::Popcnt => {
            let op = match i.mnemonic() {
                M::Lzcnt => Bits::Lzcnt,
                M::Tzcnt => Bits::Tzcnt,
                _ => Bits::Popcnt,
            };
            I::Bits { op, w: wide(reg(0)?.1)?, dst: reg(0)?.0, src: reg(1)?.0 }
        }
        M::Movzx | M::Movsx | M::Movsxd => {
            let (dst, n) = reg(0)?;
            let from = if is_mem(1) { i.memory_size().size() } else { reg(1)?.1 };
            let ext = match (i.mnemonic(), from, wide(n)?) {
                (M::Movzx, 1, false) => Ext::U8,
                (M::Movzx, 2, false) => Ext::U16,
                (M::Movsx, 1, true) => Ext::S8,
                (M::Movsx, 2, true) => Ext::S16,
                (M::Movsxd, 4, true) => Ext::S32,
                _ => return None,
            };
            if is_mem(1) {
                I::Load { ext, dst, mem: mem(i)? }
            } else {
                I::Extend { ext, dst, src: reg(1)?.0 }
            }
        }
        M::Lea => {
            let (dst, n) = reg(0)?;
            if i.is_ip_rel_memory_operand() {
                if !wide(n)? || i.memory_base() != Register::RIP {
                    return None;
                }
                I::LeaCode { dst, target: i.ip_rel_memory_address() as i64 }
            } else {
                I::Lea { w: wide(n)?, dst, mem: mem(i)? }
            }
        }
        M::Xorps if i.op0_register() == Register::XMM0 && i.op1_kind() == OpKind::Register && i.op1_register() == Register::XMM0 => I::ZeroX,
        M::Movups if is_mem(0) && i.op1_register() == Register::XMM0 => I::StoreX { mem: mem(i)? },
        M::Jmp => match i.code() {
            Code::Jmp_rel32_64 => I::Jmp { target: branch()? },
            Code::Jmp_rm64 if is_mem(0) => I::JmpMem { mem: mem(i)? },
            Code::Jmp_rm64 => I::JmpReg { reg: reg(0)?.0 },
            _ => return None,
        },
        M::Call => match i.code() {
            Code::Call_rel32_64 => I::Call { target: branch()? },
            Code::Call_rm64 if is_mem(0) => I::CallMem { mem: mem(i)? },
            Code::Call_rm64 => I::CallReg { reg: reg(0)?.0 },
            _ => return None,
        },
        M::Ret if i.code() == Code::Retnq => I::Ret,
        M::Int3 => I::Int3,
        _ if i.is_jcc_near() => I::Jcc { cc: condition(i)?, target: branch()? },
        _ if condition(i).is_some() && i.op_count() == 1 => {
            let (dst, n) = reg(0)?;
            (n == 1).then_some(I::SetCc { cc: condition(i)?, dst })?
        }
        _ if condition(i).is_some() && i.op_count() == 2 => {
            I::CMov { cc: condition(i)?, w: wide(reg(0)?.1)?, dst: reg(0)?.0, src: reg(1)?.0 }
        }
        _ => return None,
    })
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

/// Compares both decoders. Returns true if the checker accepts the bytes.
fn agree(bytes: &[u8; 16], kinds: &mut std::collections::BTreeMap<String, u64>) -> bool {
    let Ok((ours, len)) = decode(bytes, 0) else { return false };
    let mut d = Decoder::with_ip(64, bytes, 0, DecoderOptions::NONE);
    let theirs = d.decode();
    assert_eq!(theirs.len(), len, "{bytes:02x?}: {ours:x?} but iced reads {theirs}");
    assert_eq!(translate(&theirs), Some(ours), "{bytes:02x?}: iced reads {theirs}");
    let text = format!("{ours:?}");
    let kind = text.split([' ', '{']).next().unwrap();
    // Variants like the operation matter too.
    let op = text.split_once("op: ").or(text.split_once("ext: ")).map_or("", |x| x.1.split(',').next().unwrap());
    *kinds.entry(format!("{kind} {op}")).or_default() += 1;
    true
}

#[test]
fn accepted_bytes_mean_what_the_checker_thinks() {
    let mut kinds = std::collections::BTreeMap::new();
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let mut fill = || {
        let (a, b) = (rng.next(), rng.next());
        let mut x = [0; 16];
        x[..8].copy_from_slice(&a.to_le_bytes());
        x[8..].copy_from_slice(&b.to_le_bytes());
        x
    };
    // All combinations of prefix, REX, opcode and ModRM, with random bytes after them.
    let mut accepted = 0u64;
    for prefix in [None, Some(0x66), Some(0xf3), Some(0xf2), Some(0x67), Some(0x2e), Some(0x64), Some(0xf0)] {
        for rex in (0x3f..=0x4f).map(|r| (r != 0x3f).then_some(r)) {
            for escape in [false, true] {
                for op in 0..=255u8 {
                    for modrm in 0..=255u8 {
                        let mut bytes = fill();
                        let head = prefix.into_iter().chain(rex).chain(escape.then_some(0x0f)).chain([op, modrm]);
                        head.enumerate().for_each(|(k, b)| bytes[k] = b);
                        accepted += agree(&bytes, &mut kinds) as u64;
                    }
                }
            }
        }
    }
    // The three-byte VEX prefix.
    for p in 0..=255u8 {
        for q in 0..=255u8 {
            for op in [0xf5, 0xf6, 0xf7, 0x58] {
                for _ in 0..8 {
                    let mut bytes = fill();
                    bytes[..4].copy_from_slice(&[0xc4, p, q, op]);
                    accepted += agree(&bytes, &mut kinds) as u64;
                }
            }
        }
    }
    // Anything at all.
    for _ in 0..3_000_000 {
        accepted += agree(&fill(), &mut kinds) as u64;
    }
    println!("{accepted} accepted: {kinds:?}");
    assert!(accepted > 100_000);
    for k in ["RR Mov", "RI Cmp", "MovImm ", "ShiftI Rol", "ShiftCl Ror", "ShiftX Sar", "Imul ", "ImulI ", "Wide Idiv",
        "SignRdx ", "Bits Popcnt", "Extend S8", "SetCc ", "CMov ", "Lea ", "LeaCode ", "Load S16", "Store ", "CmpMem ",
        "ZeroX ", "StoreX ", "Jcc ", "Jmp ", "JmpReg ", "JmpMem ", "Call ", "CallReg ", "CallMem ", "Ret ", "Int3 "] {
        assert!(kinds.contains_key(k), "never seen: {k}");
    }
}
