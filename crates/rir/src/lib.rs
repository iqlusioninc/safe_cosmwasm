//! RIR: a register IR that defines contract execution for consensus.
//!
//! Pipeline: Wasm -> [`translate`] -> [`Module`] -> [`validate`] -> [`Program`] -> [`Instance`].
#![forbid(unsafe_code)]

mod fast;
pub mod interp;
pub mod isa;
mod lower;
pub mod module;
pub mod translate;
pub mod validate;

pub use interp::{Host, Instance, NoHost, Trap, Vm};
pub use isa::{Inst, Op};
pub use module::{Limits, Module};
pub use translate::translate;
pub use validate::{validate, CostTable, Program};
