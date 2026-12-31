#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod admit;
mod engine;
mod gatekeeper;
mod names;
mod parse;
mod shim;

pub use admit::{Limits, Report, admit, describe};
pub use names::{Entry, Function};
#[allow(deprecated)]
pub use shim::{SHIM_VERSION, shim, shim_gas};

/// The SHA-256 of a module
pub type Hash = [u8; 32];

/// Why a module is refused. The numbers go into the answer to a client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// It has too many bytes.
    TooLarge = 1,
    /// It isn't valid WebAssembly with the features that cosmwasm-vm allows, or its migrate version isn't a number.
    Invalid,
    /// It has several tables, or one without a maximum, or with too large a one.
    Table,
    /// It has no memory or several, or one that begins too large, or has a maximum.
    Memory,
    /// It doesn't have exactly one `interface_version_*` export, or that is for another version.
    InterfaceVersion,
    /// It has no `allocate` or no `deallocate`.
    Exports,
    /// It has too many imports, or one that no chain has.
    Imports,
    /// It needs a capability that the chain doesn't have.
    Capabilities,
    /// It has too many functions, parameters, results or locals.
    Functions,
    /// It has an instruction that cosmwasm-vm's gatekeeper doesn't let through.
    Feature,
    /// cosmwasm-vm takes it, but the compiled engine can't.
    Engine,
    /// `wasmc` refused it. This crate never says so, as it doesn't start `wasmc`.
    Compile,
}

impl Reason {
    /// The number for a client
    pub const fn code(self) -> u16 {
        self as u16
    }
}

/// A module may not be stored, or can't be run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The first rule that it breaks
    pub reason: Reason,
    /// Words for people. They aren't those of cosmwasm-vm, and must stay out of a chain's state.
    pub text: String,
}

impl Refusal {
    /// A refusal for this reason
    pub fn new(reason: Reason, text: impl Into<String>) -> Self {
        Self {
            reason,
            text: text.into(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} ({}): {}",
            self.reason,
            self.reason.code(),
            self.text
        )
    }
}

impl std::error::Error for Refusal {}
