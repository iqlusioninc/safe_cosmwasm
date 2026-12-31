//! What a node says to the launcher, and hears from it.

use std::fmt;

/// A SHA-256
pub type Hash = [u8; 32];

/// The keys that a run wrote or removed, in order and each once, with their last values. `None`: it was removed.
pub type Changes = Vec<(Vec<u8>, Option<Vec<u8>>)>;

/// Entries of the storage: keys and values
pub type Entries = Vec<(Vec<u8>, Vec<u8>)>;

macro_rules! entries {
    ($($name:ident $export:literal,)*) => {
        /// The entry points of a contract. Their numbers in the protocol are 0 to 13, in this order.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(u8)]
        #[allow(missing_docs)]
        pub enum Entry { $($name,)* }
        impl Entry {
            /// All of them
            pub const ALL: [Entry; 14] = [$(Entry::$name,)*];
            /// The name of the contract's export
            pub const fn name(self) -> &'static str { match self { $(Entry::$name => $export,)* } }
        }
    };
}
entries! {
    Instantiate "instantiate", Execute "execute", Migrate "migrate", Sudo "sudo", Reply "reply", Query "query",
    IbcChannelOpen "ibc_channel_open", IbcChannelConnect "ibc_channel_connect", IbcChannelClose "ibc_channel_close",
    IbcPacketReceive "ibc_packet_receive", IbcPacketAck "ibc_packet_ack", IbcPacketTimeout "ibc_packet_timeout",
    IbcSourceCallback "ibc_source_callback", IbcDestinationCallback "ibc_destination_callback",
}

impl Entry {
    /// The entry point with this number
    pub fn from_code(code: u8) -> Option<Entry> {
        Self::ALL.get(usize::from(code)).copied()
    }
    /// Whether it may not write to the storage
    pub const fn read_only(self) -> bool {
        matches!(self, Entry::Query)
    }
}

/// Execution concurrency lane, isolating consensus from RPC/simulated queries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Lane {
    /// Block/tx execution (and consensus-internal smart queries). Never starved by RPC queries.
    #[default]
    Consensus = 0,
    /// RPC queries and simulated transactions (`CheckTx`/`Simulate`).
    Query = 1,
}

impl Lane {
    /// Decodes a lane byte from the wire protocol.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Consensus),
            1 => Some(Self::Query),
            _ => None,
        }
    }

    /// Default lane for an entry point (`Query` for read-only `query`, `Consensus` otherwise).
    pub const fn for_entry(entry: Entry) -> Self {
        if entry.read_only() {
            Self::Query
        } else {
            Self::Consensus
        }
    }
}

/// One message for a contract
#[derive(Clone, Debug)]
pub struct Job {
    /// The hash of the contract's bytes
    pub code: Hash,
    /// The entry point
    pub entry: Entry,
    /// JSON, which the launcher passes on unread. Instantiate and execute: env, info, message. Migrate: env, message and perhaps the
    /// migrate info. The others: env, message.
    pub args: Vec<Vec<u8>>,
    /// The most CosmWasm gas that the run may use
    pub gas_limit: u64,
    /// How many bytes the chain puts before each key of this contract. They count in the prices.
    pub prefix_len: u32,
    /// Concurrency pool for this run (consensus vs RPC/simulated query).
    pub lane: Lane,
}

impl Job {
    /// Creates a job routed to [`Lane::for_entry`].
    pub fn new(code: Hash, entry: Entry, args: Vec<Vec<u8>>, gas_limit: u64, prefix_len: u32) -> Self {
        Self {
            code,
            entry,
            args,
            gas_limit,
            prefix_len,
            lane: Lane::for_entry(entry),
        }
    }
}

/// Where the gas of a run went, as cosmwasm-vm's report has it
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GasReport {
    /// What the run could use
    pub limit: u64,
    /// What is left of it
    pub remaining: u64,
    /// The storage, and queries of the chain
    pub used_externally: u64,
    /// Everything else
    pub used_internally: u64,
}

impl GasReport {
    pub(crate) fn new(limit: u64, remaining: u64, used_externally: u64) -> Self {
        Self {
            limit,
            remaining,
            used_externally,
            used_internally: limit
                .saturating_sub(used_externally)
                .saturating_sub(remaining),
        }
    }
}

/// A storage access that the gas didn't suffice for. The SDK charges its price in pieces, and stops at the first one that is too much for the
/// chain's own meter. So a client needs them to leave the meter as wasmvm would.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastAccess {
    /// The external gas before it
    pub external: u64,
    /// The gas that was left before its price
    pub left: u64,
    /// The pieces of its price, in the SDK's order
    pub pieces: Vec<u64>,
}

/// Why a contract's run failed. This is the same on every node. The words in it aren't cosmwasm-vm's, and must stay out of the chain's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// The gas ran out.
    OutOfGas,
    /// The contract called `abort` with this message.
    Aborted(Vec<u8>),
    /// The contract's own code trapped.
    Trap,
    /// A host function refused.
    Refused(String),
    /// Too many calls were open. cosmwasm-vm has another limit.
    StackFull,
    /// The contract doesn't have this entry point.
    NoSuchEntry,
    /// The chain refused a question, with an error that the contract doesn't get to see.
    Chain(String),
}

/// How a message ended, the same on every node
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The contract replied.
    Ok {
        /// The contract's reply, unread
        reply: Vec<u8>,
        /// What the run wrote. Nothing is stored anywhere yet.
        changes: Changes,
        /// The gas
        gas: GasReport,
        /// The contract's `debug` messages
        logs: Vec<Vec<u8>>,
    },
    /// The message failed. There are no changes.
    Failed {
        /// Why
        error: RunError,
        /// The storage access whose price was more than the gas that was left, if it was one that ended the run
        last: Option<LastAccess>,
        /// The gas
        gas: GasReport,
        /// The contract's `debug` messages
        logs: Vec<Vec<u8>>,
    },
}

/// This node couldn't run the message. That says nothing about the message, so a node must not commit it as failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// No code with this hash is stored here.
    UnknownCode,
    /// A process took too long.
    Timeout,
    /// A process ended or answered in a way that it never should.
    Broken(String),
    /// Two runs of the same message didn't read the same.
    Unstable,
    /// Too many runs are waiting.
    Overloaded,
    /// The client went away, or its answers make no sense.
    Client(String),
    /// The machine refused something.
    Io(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::UnknownCode => f.write_str("no such code"),
            Fault::Timeout => f.write_str("a process took too long"),
            Fault::Broken(why) => write!(f, "a process is broken: {why}"),
            Fault::Unstable => f.write_str("two runs didn't read the same"),
            Fault::Overloaded => f.write_str("too many runs at once"),
            Fault::Client(why) => write!(f, "the client: {why}"),
            Fault::Io(why) => write!(f, "the machine: {why}"),
        }
    }
}
impl std::error::Error for Fault {}
impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self {
        Fault::Io(e.to_string())
    }
}

/// The order of an iterator
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Order {
    /// From the least key up
    Up = 1,
    /// From the greatest key down
    Down = 2,
}

/// Gas that the chain took for an answer
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gas {
    /// Of the launcher's kind of work
    pub internal: u64,
    /// Of the chain's own work
    pub external: u64,
}

/// The answer to a chain query
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The JSON of a `SystemResult<ContractResult<Binary>>`, for the contract
    Ok(Vec<u8>, Gas),
    /// This ends the run.
    Fatal(String, Gas),
}

/// A function on addresses
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
#[allow(missing_docs)]
pub enum AddressOp {
    Validate = 0,
    Canonicalize = 1,
    Humanize = 2,
}

/// The answer to a question about an address
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddressAnswer {
    /// The bytes or the text of the address. Nothing for `Validate`.
    Ok(Vec<u8>, Gas),
    /// What is wrong with it, for the contract
    Text(Vec<u8>, Gas),
    /// This ends the run.
    Fatal(String, Gas),
}

/// Whether the one who wanted an outcome is gone
pub type Watch = Box<dyn Fn() -> bool + Send>;

/// The chain, as a run sees it. It has to give the same answer to the same question all through a run, and a question changes nothing.
pub trait Chain {
    /// The values of these keys before the run. It charges no gas; the launcher does.
    fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault>;
    /// The first entries from `start` on and below `end`, in this order, at most `limit`. Fewer mean that there are no more.
    fn range(
        &mut self,
        start: Option<&[u8]>,
        end: Option<&[u8]>,
        order: Order,
        limit: u32,
    ) -> Result<Entries, Fault>;
    /// Answers a contract's query. It may depend on what the run has written so far.
    fn query(&mut self, request: &[u8], gas_left: u64, so_far: &Changes) -> Result<Answer, Fault>;
    /// Checks or converts an address.
    fn address(&mut self, op: AddressOp, input: &[u8]) -> Result<AddressAnswer, Fault>;
    /// Something that tells whether nobody waits for the outcome any more. The launcher asks it now and then, and then stops the run.
    fn watch(&self) -> Option<Watch> {
        None
    }
}

/// The prices of the storage: the job's 15 numbers (`trial/runtime/wasm/src/job.rt`), without those of addresses, and the first entry of a scan
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Prices {
    pub read_flat: u64,
    pub read_key: u64,
    pub read_value: u64,
    pub write_flat: u64,
    pub write_key: u64,
    pub write_value: u64,
    pub remove_flat: u64,
    pub remove_key: u64,
    pub scan: u64,
    pub next_flat: u64,
    pub next_key: u64,
    pub next_value: u64,
    pub end: u64,
    pub scan_first_flat: u64,
    pub scan_first_key: u64,
    pub scan_first_value: u64,
    /// Not a price: whether a write to the empty key fails before it costs anything, as in the SDK, whose stores panic at it
    pub no_empty_key: bool,
    /// Not a price: whether to use cosmwasm-vm 2.2.11 legacy `ed25519_batch_verify` gas pricing (WJOB flag bit 128).
    pub legacy_ed25519_batch: bool,
}

/// CosmWasm gas for one SDK gas, in wasmd
const M: u64 = 140_000;

impl Prices {
    /// Those of cosmwasm-vm's mock storage, which the recorded calls have
    pub const MOCK: Prices = Prices {
        read_flat: 0,
        read_key: 1,
        read_value: 0,
        write_flat: 0,
        write_key: 1,
        write_value: 1,
        remove_flat: 0,
        remove_key: 1,
        scan: 11,
        next_flat: 0,
        next_key: 1,
        next_value: 1,
        end: 37,
        scan_first_flat: 0,
        scan_first_key: 0,
        scan_first_value: 0,
        no_empty_key: false,
        legacy_ed25519_batch: false,
    };
    /// Those of wasmd with the SDK's own settings, before [`Prices::with_prefix`]
    pub const WASMD: Prices = Prices {
        read_flat: 1000 * M,
        read_key: 3 * M,
        read_value: 3 * M,
        write_flat: 2000 * M,
        write_key: 30 * M,
        write_value: 30 * M,
        remove_flat: 1000 * M,
        remove_key: 0,
        scan: 30 * M,
        next_flat: 30 * M,
        next_key: 3 * M,
        next_value: 3 * M,
        end: 0,
        scan_first_flat: 0,
        scan_first_key: 3 * M,
        scan_first_value: 3 * M,
        no_empty_key: true,
        legacy_ed25519_batch: false,
    };
    /// The prices where each key has `n` more bytes than the contract knows
    #[must_use]
    pub fn with_prefix(self, n: u32) -> Prices {
        let more = |flat: u64, each: u64| flat.saturating_add(each.saturating_mul(u64::from(n)));
        Prices {
            read_flat: more(self.read_flat, self.read_key),
            write_flat: more(self.write_flat, self.write_key),
            remove_flat: more(self.remove_flat, self.remove_key),
            next_flat: more(self.next_flat, self.next_key),
            scan_first_flat: more(self.scan_first_flat, self.scan_first_key),
            ..self
        }
    }
}
