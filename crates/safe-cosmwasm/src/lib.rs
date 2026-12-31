//! Safe CosmWasm execution engine.
//!
//! Provides a pure-Rust, `#![forbid(unsafe_code)]`, zero-`wasmer` public API for admission checking
//! and sandboxed execution of CosmWasm contracts via either proved `wasm-engine` workers
//! ([`BackendMode::Inside`]) or proved `wasmc` + `host` ([`BackendMode::TwoProcess`]).

#![forbid(unsafe_code)]

pub use cw_admission as admission;
pub use cw_launcher as launcher;

pub use cw_admission::{Limits, Reason, Refusal, Report, admit, describe};
pub use cw_launcher::{
    AddressAnswer, AddressOp, Answer, BackendMode, Chain, Changes, Client, Config, Counts, Daemon,
    Engine, Entries, Entry, Fault, Gas, GasReport, Hash, Job, Lane, LastAccess, Order, Outcome,
    Prices, RunError, StoreError, Stored, Taken, Watch, serve,
};
