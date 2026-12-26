//! Native code for RIR programs, for x86-64 Linux.
//!
//! [`compile`] expands each RIR instruction to one fixed template. `rir-check` then checks the
//! machine code, and only accepted code can run, in a [`NativeInstance`].
//!
//! Native code is a local optimization. It must give the same results, traps and gas as the
//! interpreter, and a node can always use the interpreter instead.
#![deny(unsafe_code)]

mod asm;
mod compile;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[allow(unsafe_code)]
mod run;

pub use compile::{compile, MAX_CHARGE, MAX_ENTRY, MAX_TEMPLATE};
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
pub use run::{NativeInstance, NativeModule};
