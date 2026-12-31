//! What two other crates do, as the launcher sees it: the signature functions, and the admission of code. `../joined` puts them in.

use crate::{Entry, Hash};

/// An argument of a signature function
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arg {
    /// A region with at most so many bytes, which is read
    Region(u32),
    /// A number
    Number,
    /// The region for the result
    Out,
}

/// What a signature function costs, once its regions are paid for
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Price {
    /// This much gas, and then there is an answer
    Pay(u64),
    /// Nothing, and this is the answer
    Free(Reply),
}

/// What a signature function gives
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// This number
    Code(u32),
    /// A public key, in a new region
    Pubkey([u8; 65]),
    /// This number, in the upper half of the result
    HighCode(u32),
    /// A point, for the region of [`Arg::Out`]. The result is 0.
    Point(Vec<u8>),
}

/// The signature functions, by their numbers 1 to 11. `regions` are in the order of the arguments, without the numbers. An error ends the run.
pub trait Signatures: Send + Sync {
    /// The arguments in the import's order
    fn args(&self, function: u8) -> &[Arg];
    /// The price, once all regions are read and paid for
    fn price(&self, function: u8, regions: &[&[u8]], number: u32) -> Result<Price, String>;
    /// The answer, once the price is paid
    fn answer(&self, function: u8, regions: &[&[u8]], number: u32) -> Result<Reply, String>;
}

/// What is known of a contract that is stored
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The SHA-256 of its bytes
    pub code: Hash,
    /// Its entry points, and how many arguments each takes
    pub entries: Vec<(Entry, u8)>,
    /// What it needs of the chain
    pub capabilities: Vec<String>,
    /// Whether it has the six IBC entry points
    pub has_ibc: bool,
    /// Its `cw_migrate_version`
    pub migrate_version: Option<u64>,
}

/// Why code isn't taken. The numbers are those of the admission's reasons; 11 and 12 are the engine's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The number of the reason
    pub reason: u16,
    /// More about it, for people
    pub text: String,
}

/// This engine can't run the module.
pub const ENGINE: u16 = 11;
/// `wasmc` refused it.
pub const COMPILE: u16 = 12;

/// Which code a chain takes, and the module that tells the signature functions apart
pub trait Admission: Send + Sync {
    /// All checks, for new code
    fn admit(&self, wasm: &[u8]) -> Result<Report, Refusal>;
    /// Only what is needed to run it, for code that the chain already has
    fn describe(&self, wasm: &[u8]) -> Result<Report, Refusal>;
    /// The module with a function before each signature function, or `None` if it imports none
    fn shim(&self, wasm: &[u8]) -> Result<Option<Vec<u8>>, Refusal>;
    /// The version of `shim`. It counts in the cache.
    fn shim_version(&self) -> u32;
    /// The gas that such a function takes for `args` arguments
    fn shim_gas(&self, args: u64) -> u64;
}
