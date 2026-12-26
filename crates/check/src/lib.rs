//! Checks native code for a RIR program before it may run.
//!
//! The checker does not trust the compiler. It decodes the machine code itself and compares it with
//! the validated RIR program. It takes no other input, and the runtime uses only what it returns.
//!
//! Accepted code has these properties:
//!
//! * Control flow is that of the RIR program. Every branch, call and jump table goes to the block
//!   or function that RIR names, under the condition RIR names.
//! * Every function entry checks call depth and slot space and zeroes its frame. Every block starts
//!   with its gas charge.
//! * Every access to memory, slots and globals is one that RIR makes, with the same address, size
//!   and value register, and in the same order. Memory addresses are the memory base plus a
//!   zero-extended 32-bit register plus a 32-bit offset.
//! * No other instruction touches memory, changes a reserved register or copies one. Divisions
//!   cannot fault.
//!
//! What it does not check: that the register arithmetic between those points computes the right
//! values. A mistake there gives a wrong result inside the sandbox. Tests cover that part.
#![forbid(unsafe_code)]

pub mod abi;
mod check;
pub mod decode;

pub use check::{check, Checked};
