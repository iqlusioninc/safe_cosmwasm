#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod cache;
mod config;
mod daemon;
mod engine;
mod inside;
mod job;
mod module;
pub mod parts;
mod process;
mod protocol;
mod relay;
mod state;
mod types;

pub use config::{BackendMode, Config};
pub use daemon::{Client, Daemon};
pub use engine::{Counts, Engine, StoreError, Stored};
pub use protocol::Taken;
pub use types::{
    AddressAnswer, AddressOp, Answer, Chain, Changes, Entries, Entry, Fault, Gas, GasReport, Hash,
    Job, Lane, LastAccess, Order, Outcome, Prices, RunError, Watch,
};

/// Opens a launcher and serves it on a socket, until the process ends.
pub fn serve(config: Config, socket: &std::path::Path) -> Result<(), Fault> {
    let engine = Engine::open(config)?;
    Daemon::listen(std::sync::Arc::new(engine), socket)?.wait();
    Ok(())
}
