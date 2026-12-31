//! Stands between a compiled contract and the proved host, and passes their messages on (`trial/compiler/HOST.md`). It answers what the
//! host can't: queries, addresses, signatures and `abort`. In a scouting run there is no host, and it answers everything.

use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::parts::{Admission, Arg, Price, Reply, Signatures};
use crate::process::{Broke, Clock, read_some, write_all};
use crate::state::{Lack, Load, Source, State, first_price, next_price, sum};
use crate::{
    AddressAnswer, AddressOp, Answer, Changes, Fault, Gas, Hash, LastAccess, Order, Prices,
    RunError,
};

type Words = [u64; 6];

// The messages of the program, and the host functions by their numbers in `host.rt`
const RETURNS: u64 = 0;
const BEGINS: u64 = 255;
const READ: u64 = 7;
const WRITE: u64 = 8;
const REMOVE: u64 = 9;
const VALIDATE: u64 = 10;
const DEBUG: u64 = 11;
const TWELVE: u64 = 12;
const QUERY: u64 = 13;
const CANONICALIZE: u64 = 14;
const HUMANIZE: u64 = 15;
const SCAN: u64 = 16;
const NEXT: u64 = 17;
const NEXT_KEY: u64 = 18;
const NEXT_VALUE: u64 = 19;
// Those of the host
const TAKE: u64 = 1;
const PUT: u64 = 2;
const CALL: u64 = 3;
const GIVE: u64 = 4;
const TRAP: u64 = 5;
const SPENT: u64 = 6;
// The program's own functions
const ALLOCATE: u64 = 0;
const ENTRY: u64 = 1;
const DEALLOCATE: u64 = 2;

const HOST_CALL: u64 = 18_000;
/// What the shim takes after its call, for its `end`. It is a part of [`Admission::shim_gas`].
const SHIM_END: u64 = 1_610;
const MAX_KEY: u32 = 1 << 16;
const MAX_VALUE: u32 = 1 << 17;
const MAX_REQUEST: u32 = 1 << 16;
const MAX_MESSAGE: u32 = 1 << 21;
const MAX_HUMAN: u32 = 256;
const MAX_CANONICAL: u32 = 64;
const MAX_REPLY: u32 = 1 << 26;
/// The contract's `debug` messages are only for people, so the rest is left out.
const MAX_LOGS: usize = 1 << 24;
/// cosmwasm-vm lets a host function call `allocate`, but not one that `allocate` called (`environment.rs`, `MAX_CALL_DEPTH`).
const MAX_DEPTH: usize = 2;

/// How a run ended, as far as the relay knows
#[derive(Debug)]
pub(crate) enum End {
    /// The host has the reply.
    Replied,
    /// The host ended the run, and its output says why.
    Host {
        /// It is because the job has more in a range than the iterators may hold. That depends on what the job has.
        crowded: bool,
    },
    /// The relay ended the run, with so much gas left.
    Relay(RunError, u64),
    /// The program ended.
    Program {
        /// The gas, if the relay knows it
        left: Option<u64>,
        /// It was asked for a part of its memory, which it doesn't have.
        asked: bool,
    },
    /// The job lacked something that the run read.
    Miss,
    /// Only a program with the shim tells which signature function it calls.
    NeedShim,
}

pub(crate) enum Stop {
    End(End),
    Fault(Fault),
}
impl From<Fault> for Stop {
    fn from(f: Fault) -> Self {
        Stop::Fault(f)
    }
}
impl From<Lack> for Stop {
    fn from(l: Lack) -> Self {
        match l {
            Lack::Miss => Stop::End(End::Miss),
            Lack::Fault(f) => Stop::Fault(f),
        }
    }
}
/// What a run says if an entry point takes other arguments
pub(crate) const MISFIT: &str = "the entry point takes other arguments";

type Go<T> = Result<T, Stop>;

fn broken<T>(why: &str) -> Go<T> {
    Err(Stop::Fault(Fault::Broken(why.into())))
}

/// A question to the chain, and its answer. A later run of the same message gets the same answers.
///
/// Queries store `(request, gas_left, changes_gen, changes_sha256)` instead of cloning the full
/// `Changes` snapshot, keeping memory O(1) even with tens of thousands of queries after a large write.
#[derive(Clone, PartialEq, Eq)]
enum Question {
    Query(Vec<u8>, u64, u64, Hash),
    Address(AddressOp, Vec<u8>),
}
#[derive(Clone)]
enum Said {
    Query(Answer),
    Address(AddressAnswer),
}
#[derive(Default)]
pub(crate) struct Kept(Vec<(Question, Said)>);

/// The chain, and the clock that stands still while it answers
pub(crate) trait Outside: crate::state::Ask {
    fn query(&mut self, request: &[u8], gas_left: u64, so_far: &Changes) -> Result<Answer, Fault>;
    fn address(&mut self, op: AddressOp, input: &[u8]) -> Result<AddressAnswer, Fault>;
    fn clock(&self) -> &Clock;
}

/// One side of the conversation. What it sent is read ahead, and what it gets is sent in one piece when it is its turn.
struct Line<'a> {
    socket: &'a UnixStream,
    got: Vec<u8>,
    at: usize,
    out: Vec<u8>,
    pub waited: Waited,
}

/// How long the relay waited for one side
#[derive(Clone, Copy, Default)]
pub(crate) struct Waited {
    /// Until it said something for the first time
    pub first: Duration,
    pub later: Duration,
    pub times: u64,
}

impl<'a> Line<'a> {
    fn new(socket: &'a UnixStream) -> Self {
        Self {
            socket,
            got: Vec::new(),
            at: 0,
            out: Vec::new(),
            waited: Waited::default(),
        }
    }
    fn words(&mut self, w: Words) {
        for x in w {
            self.out.extend_from_slice(&x.to_le_bytes());
        }
    }
    fn send(&mut self, clock: &Clock) -> Result<(), Broke> {
        let done = write_all(self.socket, &self.out, clock);
        self.out.clear();
        done
    }
    /// Sends what is due, and waits for n bytes.
    fn hear(&mut self, n: usize, clock: &Clock) -> Result<&[u8], Broke> {
        if !self.out.is_empty() {
            // If the other side is gone, what it said before still counts.
            match self.send(clock) {
                Ok(()) | Err(Broke::Closed) => {}
                Err(e) => return Err(e),
            }
        }
        if self.at == self.got.len() {
            self.got.clear();
            self.at = 0;
        }
        if self.got.len() - self.at >= n {
            let from = self.at;
            self.at += n;
            return Ok(self.got.get(from..from + n).unwrap_or_default());
        }
        let since = Instant::now();
        while self.got.len() - self.at < n {
            let have = self.got.len();
            let more = (n - (have - self.at)).clamp(1 << 12, 1 << 20);
            self.got.resize(have + more, 0);
            let read = read_some(
                self.socket,
                self.got.get_mut(have..).unwrap_or_default(),
                clock,
            );
            self.got.truncate(have + read.as_ref().map_or(0, |n| *n));
            if read? == 0 {
                return Err(Broke::Closed);
            }
        }
        let w = &mut self.waited;
        *(if w.times == 0 {
            &mut w.first
        } else {
            &mut w.later
        }) += since.elapsed();
        w.times += 1;
        let from = self.at;
        self.at += n;
        Ok(self.got.get(from..from + n).unwrap_or_default())
    }
    fn hear_words(&mut self, clock: &Clock) -> Result<Words, Broke> {
        let mut w = [0; 6];
        for (x, b) in w.iter_mut().zip(self.hear(48, clock)?.as_chunks::<8>().0) {
            *x = u64::from_le_bytes(*b);
        }
        Ok(w)
    }
}

/// What follows once the program's `allocate` has made a region for the relay's bytes
#[derive(Clone, Copy)]
enum Then {
    /// The host function gives the region. The program has this much more gas than it should have, as the shim will take it (see [`SHIM_END`]).
    Give(u64),
    /// It is an argument of the entry point.
    Argument,
}

/// Who waits for a function of the program to return
enum Frame {
    Host(u64),
    Relay(Vec<u8>, Then),
    /// Scouting only
    Entry,
    Free,
}

/// What a run is, and doesn't change in it
pub(crate) struct Setting<'a> {
    pub prices: Prices,
    /// The prices without the prefix, and its length, as the SDK charges them
    pub plain: (Prices, u32),
    pub gas: u64,
    pub args: &'a [Vec<u8>],
    /// How many of `args` the entry point gets. If it is fewer than there are, all of them are put into the contract first, as cosmwasm-vm does it.
    pub takes: usize,
    /// Whether the entry point has the type for that
    pub fits: bool,
    pub read_only: bool,
    pub first_iterator: u32,
    pub max_iterators: usize,
    /// What a message 12 calls: a known function, or what its first argument says, or can't be told
    pub twelve: Twelve,
    pub signatures: Option<&'a dyn Signatures>,
    pub admission: Option<&'a dyn Admission>,
    pub mode: Mode<'a>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Twelve {
    Only(u8),
    Shimmed,
    Unknown,
}

#[derive(Clone, Copy)]
pub(crate) enum Mode<'a> {
    /// The relay answers everything, from the chain.
    Scout,
    /// The contract has no such entry point. The relay puts the arguments into it and stops, as cosmwasm-vm does it.
    NoEntry,
    /// The host has a job with this load.
    Host(&'a Load),
    /// The same with another gas limit, to see how it ends. It takes the kept answers in their order, and asks nothing.
    Again(&'a Load),
}

pub(crate) struct Relay<'a> {
    set: &'a Setting<'a>,
    program: Line<'a>,
    host: Option<Line<'a>>,
    outside: &'a mut dyn Outside,
    kept: &'a mut Kept,
    asked: usize,
    pub state: State<'a>,
    frames: Vec<Frame>,
    /// The regions of the arguments, where the relay puts them
    ptrs: Vec<u32>,
    /// The host's first message to the program, which waits until the relay has put the arguments
    first: Option<Words>,
    /// The gas that the program has, by the last message to or from it
    gas: u64,
    /// The gas, while the relay waits for a part of the memory
    waits: Option<u64>,
    pub external: u64,
    pub last: Option<LastAccess>,
    pub logs: Vec<Vec<u8>>,
    logged: usize,
}

/// The arguments of a host call, and the parts of the memory that the host took for it
struct Call {
    id: u64,
    a: u32,
    b: u32,
    c: u32,
    gas: u64,
    pieces: Vec<(u32, Vec<u8>)>,
}

/// A region's 12 bytes, if they make sense: offset, capacity, length
fn region(b: &[u8]) -> Option<(u32, u32, u32)> {
    let (words, _) = b.as_chunks::<4>();
    let [offset, capacity, length] = words else {
        return None;
    };
    let [offset, capacity, length] = [offset, capacity, length].map(|w| u32::from_le_bytes(*w));
    (offset != 0 && length <= capacity && offset.checked_add(capacity).is_some())
        .then_some((offset, capacity, length))
}

fn region_price(n: u32) -> u64 {
    if n > 8_000_000 {
        520 * u64::from(n)
    } else {
        200_000 + 115 * u64::from(n)
    }
}

fn low(x: u64) -> u32 {
    (x & 0xffff_ffff) as u32
}

impl Call {
    fn new(m: Words) -> Self {
        Self {
            id: m[0],
            a: low(m[1]),
            b: low(m[2]),
            c: low(m[3]),
            gas: m[5],
            pieces: Vec::new(),
        }
    }
    fn piece(&self, at: u32, n: u32) -> Option<&[u8]> {
        self.pieces
            .iter()
            .find(|(p, d)| *p == at && d.len() == n as usize)
            .map(|(_, d)| d.as_slice())
    }
    /// The bytes of the region at ptr, once they were taken and paid for. The host has refused, or will, where there are none.
    fn region(&self, ptr: u32, most: u32, gas: &mut u64) -> Option<&[u8]> {
        let (offset, _, n) = region(self.piece(ptr, 12)?)?;
        *gas = gas.checked_sub(region_price(n))?;
        if n > most {
            return None;
        }
        if n == 0 {
            self.piece(offset - 1, 1).map(|_| &[][..])
        } else {
            self.piece(offset, n)
        }
    }
    fn bound(&self, ptr: u32, gas: &mut u64) -> Option<Option<&[u8]>> {
        if ptr == 0 {
            Some(None)
        } else {
            self.region(ptr, MAX_KEY, gas).map(Some)
        }
    }
}

impl<'a> Relay<'a> {
    pub fn new(
        set: &'a Setting<'a>,
        program: &'a UnixStream,
        host: Option<&'a UnixStream>,
        outside: &'a mut dyn Outside,
        kept: &'a mut Kept,
        state: State<'a>,
    ) -> Self {
        Self {
            set,
            program: Line::new(program),
            host: host.map(Line::new),
            outside,
            kept,
            asked: 0,
            state,
            frames: Vec::new(),
            ptrs: Vec::new(),
            first: None,
            gas: u64::MAX,
            waits: None,
            external: 0,
            last: None,
            logs: Vec::new(),
            logged: 0,
        }
    }

    /// Passes messages on until the run ends.
    pub fn run(&mut self) -> Result<End, Fault> {
        loop {
            match self.turn() {
                Ok(()) => {}
                Err(Stop::End(e)) => return Ok(e),
                Err(Stop::Fault(f)) => return Err(f),
            }
        }
    }

    /// The gas at the program's last message
    pub fn gas(&self) -> u64 {
        self.gas
    }

    /// How much more gas the program has than it should have
    pub fn owed(&self) -> u64 {
        self.frames
            .iter()
            .map(|f| {
                if let Frame::Relay(_, Then::Give(owed)) = f {
                    *owed
                } else {
                    0
                }
            })
            .sum()
    }

    /// How long it waited for the program and for the host
    pub fn waited(&self) -> (Waited, Waited) {
        (
            self.program.waited,
            self.host.as_ref().map(|h| h.waited).unwrap_or_default(),
        )
    }

    fn scouts(&self) -> bool {
        self.host.is_none()
    }

    // ---- The program's memory

    fn take(&mut self, at: u32, n: u32) -> Go<Vec<u8>> {
        self.program.words([TAKE, at.into(), n.into(), 0, 0, 0]);
        self.waits = Some(self.gas);
        let data = self.memory(n)?;
        self.waits = None;
        Ok(data)
    }
    fn memory(&mut self, n: u32) -> Go<Vec<u8>> {
        match self.program.hear(n as usize, self.outside.clock()) {
            Ok(b) => Ok(b.to_vec()),
            Err(Broke::Closed) => Err(Stop::End(End::Program {
                left: self.waits,
                asked: true,
            })),
            Err(e) => Err(e.fault("the program").into()),
        }
    }
    fn fail<T>(&self, error: RunError) -> Go<T> {
        Err(Stop::End(End::Relay(error, self.gas)))
    }
    fn refuse<T>(&self, why: &str) -> Go<T> {
        self.fail(RunError::Refused(why.into()))
    }
    fn pay(&mut self, price: Option<u64>) -> Go<()> {
        match price.and_then(|p| self.gas.checked_sub(p)) {
            Some(left) => {
                self.gas = left;
                Ok(())
            }
            None => {
                self.gas = 0;
                self.fail(RunError::OutOfGas)
            }
        }
    }
    fn pay_chain(&mut self, price: Option<u64>) -> Go<()> {
        self.external = self.external.saturating_add(price.unwrap_or(u64::MAX));
        self.pay(price)
    }
    fn pay_both(&mut self, gas: Gas) -> Go<()> {
        self.external = self.external.saturating_add(gas.external);
        self.pay(gas.internal.checked_add(gas.external))
    }
    fn read(&mut self, ptr: u32, most: u32) -> Go<Vec<u8>> {
        let Some((offset, _, n)) = region(&self.take(ptr, 12)?) else {
            return self.refuse("a bad region");
        };
        self.pay(Some(region_price(n)))?;
        if n > most {
            return self.refuse("a region is too long");
        }
        if n == 0 {
            // Nothing is sent for 0 bytes, so this asks whether the byte before them is there.
            self.take(offset - 1, 1)?;
            return Ok(Vec::new());
        }
        self.take(offset, n)
    }
    /// Fills a region that the contract has made.
    fn fill(&mut self, ptr: u32, data: &[u8]) -> Go<()> {
        let Some((offset, capacity, _)) = region(&self.take(ptr, 12)?) else {
            return self.refuse("a bad region");
        };
        let n = data.len() as u64;
        if n > u64::from(capacity) {
            return self.refuse("a region is too small");
        }
        self.program.words([PUT, offset.into(), n, 0, 0, 0]);
        self.program.out.extend_from_slice(data);
        self.program.words([PUT, u64::from(ptr) + 8, 4, 0, 0, 0]);
        self.program.out.extend_from_slice(&low(n).to_le_bytes());
        Ok(())
    }
    /// Lets the host function give r, and the program run on.
    fn give(&mut self, r: u64) {
        self.program.words([GIVE, r, 0, 0, 0, self.gas]);
    }
    fn call(&mut self, which: u64, args: [u64; 3], frame: Frame) -> Go<()> {
        if self.frames.len() >= MAX_DEPTH {
            return self.refuse("too many calls into the contract are open");
        }
        self.program
            .words([CALL, which, args[0], args[1], args[2], self.gas]);
        self.frames.push(frame);
        Ok(())
    }
    /// Has the contract make a region for these bytes, and then goes on.
    fn put(&mut self, data: Vec<u8>, then: Then) -> Go<()> {
        self.call(
            ALLOCATE,
            [data.len() as u64, 0, 0],
            Frame::Relay(data, then),
        )
    }

    // ---- What the program says

    fn turn(&mut self) -> Go<()> {
        let m = match self.program.hear_words(self.outside.clock()) {
            Ok(m) => m,
            Err(Broke::Closed) => {
                return Err(Stop::End(End::Program {
                    left: None,
                    asked: false,
                }));
            }
            Err(e) => return Err(e.fault("the program").into()),
        };
        self.outside
            .clock()
            .late()
            .map_err(|e| e.fault("the run"))?;
        let [kind, a, b, c, d, gas] = m;
        if kind == BEGINS {
            if self.gas != u64::MAX || !self.frames.is_empty() {
                return broken("the program began twice");
            }
            self.gas = gas.min(self.set.gas);
            return self.begin(m);
        }
        if gas > self.gas || kind > NEXT_VALUE {
            return broken("the program broke the rules");
        }
        self.gas = gas;
        match kind {
            RETURNS => match self.frames.pop() {
                None => broken("a function returned that nobody called"),
                Some(Frame::Host(which)) => self.host_turn(m, which == DEALLOCATE),
                Some(Frame::Relay(data, then)) => self.has_room(low(a), &data, then),
                Some(Frame::Entry) => {
                    // The reply doesn't matter in a scouting run, but reading it and `deallocate` take gas, and may use the storage.
                    self.read(low(a), MAX_REPLY)?;
                    self.call(DEALLOCATE, [u64::from(low(a)), 0, 0], Frame::Free)
                }
                Some(Frame::Free) => Err(Stop::End(End::Replied)),
            },
            QUERY => self.query(low(a)),
            VALIDATE => self.address(AddressOp::Validate, low(a), 0),
            CANONICALIZE => self.address(AddressOp::Canonicalize, low(a), low(b)),
            HUMANIZE => self.address(AddressOp::Humanize, low(a), low(b)),
            TWELVE => self.twelve([a, b, c, d]),
            _ if self.scouts() => self.scout(kind, low(a), low(b), low(c)),
            _ => self.host_turn(m, false),
        }
    }

    fn begin(&mut self, m: Words) -> Go<()> {
        let whole = self.scouts();
        if !whole {
            // The host's first message is a call of `allocate`. It is kept back if the relay has something to do before.
            let host = self.host_line()?;
            host.words(m);
            let first = self.host_words()?;
            match first[0] {
                CALL if self.set.takes < self.set.args.len() => self.first = Some(first),
                CALL => return self.pass_call(first),
                TRAP | SPENT => {
                    self.program.words(first);
                    let _ = self.program.send(self.outside.clock());
                    return Err(Stop::End(End::Host { crowded: false }));
                }
                _ => return broken("the host began with something else than a call"),
            }
        }
        self.argument()
    }

    /// Puts the next argument into the contract, or goes on with the call if all are there.
    fn argument(&mut self) -> Go<()> {
        let (all, takes, i) = (self.set.args, self.set.takes, self.ptrs.len());
        // cosmwasm-vm sees only after it has put them all that there is one too many, and begins again with the right number.
        let again = if takes < all.len() && matches!(self.set.mode, Mode::Scout) {
            all.get(..takes)
        } else {
            None
        };
        if let Some(arg) = all.iter().chain(again.unwrap_or_default()).nth(i) {
            return self.put(arg.clone(), Then::Argument);
        }
        if matches!(self.set.mode, Mode::NoEntry) {
            return self.fail(RunError::NoSuchEntry);
        }
        if let Some(first) = self.first.take() {
            return self.pass_call(first);
        }
        if !self.set.fits {
            return self.refuse(MISFIT);
        }
        let p = |k: usize| self.ptrs.get(i - takes + k).copied().unwrap_or(0).into();
        self.call(ENTRY, [p(0), p(1), p(2)], Frame::Entry)
    }

    /// `allocate` gave a region for the relay's bytes.
    fn has_room(&mut self, ptr: u32, data: &[u8], then: Then) -> Go<()> {
        let owed = if let Then::Give(owed) = then { owed } else { 0 };
        self.pay(Some(owed))?;
        if ptr == 0 {
            return self.refuse("allocate gave 0");
        }
        self.fill(ptr, data)?;
        self.gas += owed;
        match then {
            Then::Give(_) => self.give(ptr.into()),
            Then::Argument => {
                self.ptrs.push(ptr);
                return self.argument();
            }
        }
        Ok(())
    }

    // ---- What the host says

    fn host_line(&mut self) -> Go<&mut Line<'a>> {
        self.host
            .as_mut()
            .ok_or(Stop::Fault(Fault::Broken("there is no host".into())))
    }
    fn host_bytes(&mut self, n: usize) -> Go<Vec<u8>> {
        let clock = self.outside.clock();
        let Some(host) = self.host.as_mut() else {
            return broken("there is no host");
        };
        Ok(host
            .hear(n, clock)
            .map_err(|e| e.fault("the host"))?
            .to_vec())
    }
    fn host_words(&mut self) -> Go<Words> {
        let clock = self.outside.clock();
        let Some(host) = self.host.as_mut() else {
            return broken("there is no host");
        };
        Ok(host.hear_words(clock).map_err(|e| e.fault("the host"))?)
    }

    /// The host calls a function of the program. The relay may have taken gas that the host doesn't know of.
    fn pass_call(&mut self, mut m: Words) -> Go<()> {
        self.gas = self.gas.min(m[5]);
        if self.frames.len() >= MAX_DEPTH {
            return self.refuse("too many calls into the contract are open");
        }
        m[5] = self.gas;
        self.program.words(m);
        self.frames.push(Frame::Host(m[1]));
        Ok(())
    }

    /// Hands a message of the program to the host, and passes on what the host says until it is the program's turn.
    fn host_turn(&mut self, mut m: Words, last: bool) -> Go<()> {
        let mut call = Call::new(m);
        if (NEXT..=NEXT_VALUE).contains(&call.id) {
            // The host counts from 1. A number that isn't there becomes one that isn't there either.
            call.a = call.a.wrapping_sub(self.set.first_iterator).wrapping_add(1);
            m[1] = call.a.into();
        }
        self.host_line()?.words(m);
        loop {
            let mut head = self.host_words()?;
            match head[0] {
                TAKE => {
                    let (at, n) = (low(head[1]), low(head[2]));
                    if n == 0 || n > MAX_REPLY {
                        return broken("the host takes no bytes, or too many");
                    }
                    self.program.words(head);
                    let data = self.memory(n)?;
                    self.host_line()?.out.extend_from_slice(&data);
                    call.pieces.push((at, data));
                }
                PUT => {
                    if head[2] > MAX_REPLY.into() {
                        return broken("the host puts too many bytes");
                    }
                    let data = self.host_bytes(low(head[2]) as usize)?;
                    self.program.words(head);
                    self.program.out.extend_from_slice(&data);
                }
                CALL => {
                    if head[5] > self.gas {
                        return broken("the host gives gas away");
                    }
                    self.settle(&call, Some(head[5]))?;
                    return self.pass_call(head);
                }
                GIVE => {
                    if head[5] > self.gas {
                        return broken("the host gives gas away");
                    }
                    let first = self.settle(&call, Some(head[5]))?;
                    self.gas = head[5];
                    if call.id == SCAN {
                        if self.state.iterators() > self.set.max_iterators {
                            return self.refuse("too many iterators");
                        }
                        self.pay_chain(first)?;
                        head[1] = head[1]
                            .wrapping_sub(1)
                            .wrapping_add(self.set.first_iterator.into());
                        head[5] = self.gas;
                    }
                    self.program.words(head);
                    if last {
                        // The program ends now. It may already have, if it needs nothing more.
                        let _ = self.program.send(self.outside.clock());
                        return Err(Stop::End(End::Replied));
                    }
                    return Ok(());
                }
                TRAP | SPENT => {
                    let crowded = call.id == SCAN && head[0] == TRAP && self.is_crowded(&call);
                    if !crowded {
                        self.settle(&call, None)?;
                    }
                    self.program.words(head);
                    let _ = self.program.send(self.outside.clock());
                    return Err(Stop::End(End::Host { crowded }));
                }
                _ => return broken("the host said something unknown"),
            }
        }
    }

    /// Whether the host refused a scan that is right: then its iterators have no more room.
    fn is_crowded(&self, call: &Call) -> bool {
        let mut gas = call.gas.saturating_sub(HOST_CALL);
        call.bound(call.a, &mut gas).is_some()
            && call.bound(call.b, &mut gas).is_some()
            && matches!(call.c, 1 | 2)
            && self.state.iterators() < 65_536
    }

    /// Checks that the job had what this storage call read, before the program hears the result, and works out what of its price is the chain's.
    /// `left` is the gas that the host says is left, or nothing if it ended the run. For a scan, this gives the price of the first entry.
    fn settle(&mut self, call: &Call, left: Option<u64>) -> Go<Option<u64>> {
        let (Mode::Host(load) | Mode::Again(load)) = self.set.mode else {
            return broken("a host in a scouting run");
        };
        let mut source = Source::Job(load);
        if call.id == DEBUG && left.is_some() {
            let mut gas = u64::MAX;
            let data = call
                .region(call.a, MAX_MESSAGE, &mut gas)
                .unwrap_or_default()
                .to_vec();
            self.log(data);
        }
        if !matches!(call.id, READ | WRITE | REMOVE | SCAN | NEXT..=NEXT_VALUE) {
            return Ok(None);
        }
        let Some(mut gas) = call.gas.checked_sub(HOST_CALL) else {
            return Ok(None);
        };
        let (price, first) = match storage(self.set, &mut self.state, call, &mut gas, &mut source)?
        {
            Some(done) => {
                let empty = matches!(done.sizes, Some((0, _)));
                if call.id == WRITE && empty && self.set.plain.0.no_empty_key {
                    return Err(Stop::End(End::Relay(
                        RunError::Chain("a write to the empty key".into()),
                        gas,
                    )));
                }
                let both = done
                    .price
                    .zip(done.first)
                    .and_then(|(p, f)| p.checked_add(f));
                if both.is_none_or(|p| p > gas) {
                    self.last = Some(LastAccess {
                        external: self.external,
                        left: gas,
                        pieces: pieces(self.set, call.id, done.sizes),
                    });
                }
                (done.price, done.first)
            }
            None if left.is_none() => return Ok(None),
            None => return broken("the host took a call that has to be refused"),
        };
        self.external = self.external.saturating_add(price.unwrap_or(u64::MAX));
        let after = price.and_then(|p| gas.checked_sub(p));
        match left {
            Some(left) if after != Some(left) => {
                broken("the host and the relay don't agree on the gas")
            }
            _ => Ok(first),
        }
    }

    // ---- What the relay answers

    fn log(&mut self, message: Vec<u8>) {
        self.logged += message.len() + 1;
        if self.logged <= MAX_LOGS {
            self.logs.push(message);
        }
    }

    /// The kept answer to this question, or a new one.
    fn ask(&mut self, q: Question) -> Go<Said> {
        let i = self.asked;
        self.asked += 1;
        if let Some((k, said)) = self.kept.0.get(i)
            && (matches!(self.set.mode, Mode::Again(_)) || *k == q)
        {
            return Ok(said.clone());
        }
        if matches!(self.set.mode, Mode::Again(_)) {
            return broken("a run with less gas asks more");
        }
        let said = match &q {
            Question::Query(request, gas, _, _) => {
                let changes = self.state.changes();
                Said::Query(self.outside.query(request, *gas, &changes)?)
            }
            Question::Address(op, input) => Said::Address(self.outside.address(*op, input)?),
        };
        self.kept.0.truncate(i);
        self.kept.0.push((q, said.clone()));
        Ok(said)
    }

    fn query(&mut self, ptr: u32) -> Go<()> {
        self.pay(Some(HOST_CALL))?;
        let request = self.read(ptr, MAX_REQUEST)?;
        let left = self.gas.saturating_sub(self.owed());
        let (version, digest) = self.state.changes_digest();
        match self.ask(Question::Query(request, left, version, digest))? {
            Said::Query(Answer::Ok(data, gas)) => {
                self.pay_both(gas)?;
                self.put(data, Then::Give(0))
            }
            Said::Query(Answer::Fatal(why, gas)) => {
                self.pay_both(gas)?;
                self.fail(RunError::Chain(why))
            }
            Said::Address(_) => broken("a run with less gas asks something else"),
        }
    }

    fn address(&mut self, op: AddressOp, from: u32, to: u32) -> Go<()> {
        self.pay(Some(HOST_CALL))?;
        let input = self.read(
            from,
            if op == AddressOp::Humanize {
                MAX_CANONICAL
            } else {
                MAX_HUMAN
            },
        )?;
        if op != AddressOp::Humanize {
            if input.is_empty() {
                return self.put(b"Input is empty".to_vec(), Then::Give(0));
            }
            self.pay(Some(28_700 + 1_400 * input.len() as u64))?;
            if std::str::from_utf8(&input).is_err() {
                return self.put(b"Input is not valid UTF-8".to_vec(), Then::Give(0));
            }
        }
        match self.ask(Question::Address(op, input))? {
            Said::Address(AddressAnswer::Ok(data, gas)) => {
                self.pay_both(gas)?;
                if op != AddressOp::Validate {
                    self.fill(to, &data)?;
                }
                self.give(0);
                Ok(())
            }
            Said::Address(AddressAnswer::Text(why, gas)) => {
                self.pay_both(gas)?;
                self.put(why, Then::Give(0))
            }
            Said::Address(AddressAnswer::Fatal(why, gas)) => {
                self.pay_both(gas)?;
                self.fail(RunError::Chain(why))
            }
            Said::Query(_) => broken("a run with less gas asks something else"),
        }
    }

    /// `abort`, and the signature functions
    fn twelve(&mut self, args: [u64; 4]) -> Go<()> {
        let (which, shimmed) = match self.set.twelve {
            Twelve::Only(f) => (f, false),
            Twelve::Shimmed => ((args[0] >> 32) as u8, args[0] >> 32 != 0),
            Twelve::Unknown => return Err(Stop::End(End::NeedShim)),
        };
        if which == 0 {
            self.pay(Some(HOST_CALL))?;
            let message = self.read(low(args[0]), MAX_MESSAGE)?;
            self.pay(Some(28_700 + 1_400 * message.len() as u64))?;
            return self.fail(RunError::Aborted(message));
        }
        let Some(signatures) = self.set.signatures else {
            return broken("this launcher has no signature functions");
        };
        let kinds = signatures.args(which);
        if kinds.is_empty() || kinds.len() > args.len() {
            return broken("an unknown signature function");
        }
        // The shim itself has taken a part of the price, and takes the rest if the call returns.
        let owed = if shimmed { SHIM_END } else { 0 };
        let taken = if shimmed {
            self.set
                .admission
                .map_or(0, |a| a.shim_gas(kinds.len() as u64))
                .saturating_sub(owed)
        } else {
            0
        };
        self.pay(Some(HOST_CALL.saturating_sub(taken)))?;
        let (mut regions, mut number, mut out) = (Vec::new(), 0, 0);
        for (kind, arg) in kinds.iter().zip(args) {
            match kind {
                Arg::Region(most) => regions.push(self.read(low(arg), *most)?),
                Arg::Number => number = low(arg),
                Arg::Out => out = low(arg),
            }
        }
        let regions: Vec<&[u8]> = regions.iter().map(Vec::as_slice).collect();
        let reply = match signatures.price(which, &regions, number) {
            Ok(Price::Free(reply)) => reply,
            Ok(Price::Pay(price)) => {
                self.pay(Some(price))?;
                match signatures.answer(which, &regions, number) {
                    Ok(reply) => reply,
                    Err(why) => return self.refuse(&why),
                }
            }
            Err(why) => return self.refuse(&why),
        };
        match reply {
            Reply::Code(code) => {
                self.gas += owed;
                self.give(code.into());
            }
            Reply::HighCode(code) => {
                self.gas += owed;
                self.give(u64::from(code) << 32);
            }
            Reply::Pubkey(key) => {
                // The program takes no gas back once `allocate` has run, so it gets it now.
                self.gas += owed;
                return self.put(key.to_vec(), Then::Give(owed));
            }
            Reply::Point(point) => {
                self.fill(out, &point)?;
                self.gas += owed;
                self.give(0);
            }
        }
        Ok(())
    }

    /// In a scouting run: `debug` and the storage, as the proved host does them. Nothing that this gives counts in the end.
    fn scout(&mut self, id: u64, a: u32, b: u32, c: u32) -> Go<()> {
        let mut call = Call {
            id,
            a,
            b,
            c,
            gas: self.gas,
            pieces: Vec::new(),
        };
        if id >= NEXT {
            call.a = a.wrapping_sub(self.set.first_iterator).wrapping_add(1);
        }
        self.pay(Some(HOST_CALL))?;
        if matches!(id, WRITE | REMOVE) && self.set.read_only {
            return self.refuse("a write in a query");
        }
        if id == DEBUG {
            let message = self.read(a, MAX_MESSAGE)?;
            self.log(message);
            self.give(0);
            return Ok(());
        }
        // Takes the regions as the host does, and leaves the rest to the same code as in a host's run.
        let regions: &[(u32, u32)] = match id {
            READ | REMOVE => &[(a, MAX_KEY)],
            WRITE => &[(a, MAX_KEY), (b, MAX_VALUE)],
            SCAN => &[(a, MAX_KEY), (b, MAX_KEY)],
            NEXT..=NEXT_VALUE => &[],
            _ => return broken("a contract calls a function of plugins"),
        };
        let before = self.gas;
        for (ptr, most) in regions {
            if id == SCAN && *ptr == 0 {
                continue;
            }
            let head = self.take(*ptr, 12)?;
            let Some((offset, _, n)) = region(&head) else {
                return self.refuse("a bad region");
            };
            self.pay(Some(region_price(n)))?;
            if n > *most {
                return self.refuse("a region is too long");
            }
            let (at, n) = if n == 0 { (offset - 1, 1) } else { (offset, n) };
            let data = self.take(at, n)?;
            call.pieces.push((*ptr, head));
            call.pieces.push((at, data));
        }
        let mut gas = before;
        let done = {
            let mut source = Source::Chain(&mut *self.outside);
            storage(self.set, &mut self.state, &call, &mut gas, &mut source)?
        };
        let Some(Done {
            price,
            first,
            value,
            ..
        }) = done
        else {
            return self.refuse("a bad call");
        };
        self.pay_chain(price)?;
        if id == SCAN {
            if self.state.crowded() || self.state.iterators() > self.set.max_iterators {
                return self.refuse("too many iterators");
            }
            self.pay_chain(first)?;
            self.give(
                (self.state.iterators() as u64 - 1).wrapping_add(self.set.first_iterator.into()),
            );
            return Ok(());
        }
        match value {
            Some(value) => self.put(value, Then::Give(0)),
            None => {
                self.give(0);
                Ok(())
            }
        }
    }
}

/// What a storage call came to: what the chain takes for it, and for the first entry of a scan, and what it gives the contract
struct Done {
    price: Option<u64>,
    first: Option<u64>,
    value: Option<Vec<u8>>,
    /// The lengths of the key and the value that the chain charges for, or nothing if there is no entry
    sizes: Option<(usize, usize)>,
}

/// The price of an access in the pieces and the order in which the SDK's `gaskv` charges it
fn pieces(set: &Setting<'_>, id: u64, sizes: Option<(usize, usize)>) -> Vec<u64> {
    let (p, prefix) = &set.plain;
    let entry = |flat: u64, key: u64, value: u64| {
        sizes.map_or([0, 0], |(k, v)| {
            let k = (k as u64).saturating_add(u64::from(*prefix));
            [
                flat.saturating_add(key.saturating_mul(k)),
                value.saturating_mul(v as u64),
            ]
        })
    };
    match id {
        NEXT..=NEXT_VALUE if sizes.is_none() => vec![p.end],
        READ | WRITE => {
            let (flat, key, value) = if id == READ {
                (p.read_flat, p.read_key, p.read_value)
            } else {
                (p.write_flat, p.write_key, p.write_value)
            };
            let [key, value] = entry(0, key, value);
            vec![flat, key, value]
        }
        REMOVE => vec![p.remove_flat, entry(0, p.remove_key, 0)[0]],
        SCAN => {
            let [key, value] = entry(p.scan_first_flat, p.scan_first_key, p.scan_first_value);
            vec![key, value, p.scan]
        }
        _ => {
            let [key, value] = entry(0, p.next_key, p.next_value);
            vec![key, value, p.next_flat]
        }
    }
}

/// Does a storage call whose regions were taken, or gives nothing if it has to be refused, or if the gas ends with the regions.
fn storage(
    set: &Setting<'_>,
    state: &mut State<'_>,
    call: &Call,
    gas: &mut u64,
    source: &mut Source<'_>,
) -> Go<Option<Done>> {
    let p = &set.prices;
    let done = |price, value, sizes| {
        Ok(Some(Done {
            price,
            first: Some(0),
            value,
            sizes,
        }))
    };
    match call.id {
        READ => {
            let Some(key) = call.region(call.a, MAX_KEY, gas) else {
                return Ok(None);
            };
            let value = state.read(key, source)?;
            let n = value.as_ref().map_or(0, |v| v.len());
            done(
                sum(&[(p.read_flat, 1), (p.read_key, key.len()), (p.read_value, n)]),
                value.map(|v| v.to_vec()),
                Some((key.len(), n)),
            )
        }
        WRITE | REMOVE if set.read_only => Ok(None),
        WRITE => {
            let Some(key) = call.region(call.a, MAX_KEY, gas) else {
                return Ok(None);
            };
            let Some(value) = call.region(call.b, MAX_VALUE, gas) else {
                return Ok(None);
            };
            state.write(key, Some(value));
            done(
                sum(&[
                    (p.write_flat, 1),
                    (p.write_key, key.len()),
                    (p.write_value, value.len()),
                ]),
                None,
                Some((key.len(), value.len())),
            )
        }
        REMOVE => {
            let Some(key) = call.region(call.a, MAX_KEY, gas) else {
                return Ok(None);
            };
            state.write(key, None);
            done(
                sum(&[(p.remove_flat, 1), (p.remove_key, key.len())]),
                None,
                Some((key.len(), 0)),
            )
        }
        SCAN => {
            let Some(start) = call.bound(call.a, gas) else {
                return Ok(None);
            };
            let Some(end) = call.bound(call.b, gas) else {
                return Ok(None);
            };
            let order = match call.c {
                1 => Order::Up,
                2 => Order::Down,
                _ => return Ok(None),
            };
            let first = state.scan(start.unwrap_or_default(), end, order, source)?;
            Ok(Some(Done {
                price: Some(p.scan),
                first: first_price(p, first.as_ref()),
                value: None,
                sizes: first.as_ref().map(|(k, v)| (k.len(), v.len())),
            }))
        }
        _ => {
            let Some(i) = (call.a as usize)
                .checked_sub(1)
                .filter(|i| *i < state.iterators())
            else {
                return Ok(None);
            };
            let found = state.next(i, source)?;
            let price = next_price(p, found.as_ref());
            let sizes = found.as_ref().map(|(k, v)| (k.len(), v.len()));
            let value = match (call.id, found) {
                (NEXT, found) => {
                    let (k, v) = found.unzip();
                    Some(sections(&[
                        k.as_deref().unwrap_or_default(),
                        v.as_deref().unwrap_or_default(),
                    ]))
                }
                (NEXT_KEY, Some((k, _))) => Some(k.to_vec()),
                (_, Some((_, v))) => Some(v.to_vec()),
                (_, None) => None,
            };
            done(price, value, sizes)
        }
    }
}

/// `encode_sections` of cosmwasm-vm: each piece, and its length after it
fn sections(pieces: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in pieces {
        out.extend_from_slice(p);
        out.extend_from_slice(&(p.len() as u32).to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Seen;

    #[test]
    fn query_kept_uses_digest_not_full_changes() {
        let mut seen = Seen::default();
        let mut state = State::new(&mut seen);
        let big = vec![0xabu8; 128 * 1024];
        state.write(b"big", Some(&big));
        let (g1, d1) = state.changes_digest();
        let (g2, d2) = state.changes_digest();
        assert_eq!((g1, d1), (g2, d2));

        let mut kept = Kept::default();
        for i in 0..20_000u64 {
            let (version, digest) = state.changes_digest();
            kept.0.push((
                Question::Query(b"{}".to_vec(), 100_000 - i, version, digest),
                Said::Query(Answer::Ok(b"ok".to_vec(), Gas::default())),
            ));
        }
        assert_eq!(kept.0.len(), 20_000);
        // Each Question is tiny (~64 bytes + 2-byte vec), never cloning the 128 KiB write!
        assert!(std::mem::size_of::<Question>() <= 128);

        // Mutating storage changes both generation and digest.
        state.write(b"big", Some(&[0xcd]));
        let (g3, d3) = state.changes_digest();
        assert_ne!(g1, g3);
        assert_ne!(d1, d3);
    }
}
