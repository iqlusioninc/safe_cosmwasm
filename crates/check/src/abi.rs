//! What native code, the checker and the runtime agree on, for x86-64.
//!
//! Each instance has one reserved region of address space:
//!
//! ```text
//! guard | control stack | guard | slot stack | guard | globals, context | linear memory | guard
//!                                                                       ^ BASE
//! ```
//!
//! The context and globals lie below the memory base. Guest addresses are the base plus an unsigned
//! number, so no memory access can reach them.

/// Number of a machine register, as in instruction encodings.
pub type Reg = u8;

pub const RAX: Reg = 0;
pub const RCX: Reg = 1;
pub const RDX: Reg = 2;
pub const RSP: Reg = 4;

/// Machine registers of r0 to r9.
pub const GUEST: [Reg; 10] = [RAX, 6, 7, 3, 5, 8, 9, 10, 11, 12];
/// Frame pointer: address of slot 0.
pub const FRAME: Reg = 13;
/// Remaining gas.
pub const GAS: Reg = 14;
/// Start of linear memory.
pub const BASE: Reg = 15;
// RCX and RDX are scratch. RSP is the control stack, which holds only return addresses.

// Context cells, as offsets from BASE.

/// Lowest stack pointer that a function may have at entry.
pub const RSP_LIMIT: i32 = -8;
/// End of the slot stack.
pub const SLOTS_END: i32 = -16;
/// Size of linear memory in pages.
pub const MEM_PAGES: i32 = -24;
/// Holds rax during divisions and high multiplications.
pub const SAVE: i32 = -32;
/// Address of the runtime's exit routine. Expects a trap code in ecx.
pub const EXIT: i32 = -40;
/// Address of the runtime's service routine.
pub const SERVICE: i32 = -48;
/// Used only by the runtime.
pub const RETURN: i32 = -56;
pub const GUEST_RSP: i32 = -64;
pub const HOST_RSP: i32 = -72;
pub const ACTIVATION: i32 = -80;
/// Bytes below BASE that hold the context. Globals lie below it.
pub const CONTEXT: i32 = 128;

/// Offset from BASE of one of `count` globals.
pub fn global(index: usize, count: usize) -> Result<i32, &'static str> {
    let offset = -(CONTEXT as i64) - 8 * (count as i64 - index as i64);
    i32::try_from(offset).map_err(|_| "too many globals")
}

// Services, in the low byte of ecx. The other 24 bits are the operand.

/// Operand: import index. Also expects the frame size in cells in edx.
pub const HOST: u32 = 0;
/// Operand: registers a, b and c, four bits each.
pub const GROW: u32 = 1;
pub const COPY: u32 = 2;
pub const FILL: u32 = 3;

/// The code starts with one exit stub per trap code.
pub const STUBS: usize = 14;
pub const STUB_SIZE: usize = 16;

/// Highest number of cells that a function entry zeroes without a loop.
pub const UNROLL: u32 = 32;

/// Largest code size. Keeps every relative offset far from its 32-bit limit.
pub const MAX_CODE: usize = 1 << 28;

/// Address space after BASE that must be reserved. No access can go past it.
pub const REACH: u64 = (1 << 33) + (1 << 16);

/// Bytes of a function table entry: type index, then offset of the code from the entry itself.
pub const TABLE_ENTRY: usize = 8;
pub const NULL_TYPE: u32 = u32::MAX;
