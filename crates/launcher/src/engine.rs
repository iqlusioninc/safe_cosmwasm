//! Runs messages: which processes with which job, how often, and what comes of it.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::cache::{Cache, Code, sha};
use crate::inside::InsidePool;
use crate::job::{self, Ended, Said};
use crate::module;
use crate::parts::{ENGINE, Refusal, Report};
use crate::process::{Bounds, Clock, Process, Starter, lock};
use crate::relay::{End, Kept, MISFIT, Mode, Outside, Relay, Setting, Twelve};
use crate::state::{Ask, Bytes, Load, Part, Range, Seen, State};
use crate::{
    AddressAnswer, AddressOp, Answer, BackendMode, Chain, Changes, Config, Entries, Entry, Fault,
    GasReport, Hash, Job, Lane, LastAccess, Outcome, RunError,
};

/// Code that was taken
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    /// The hash that names it from now on
    pub code: Hash,
    /// What is known of it
    pub report: Report,
}

/// Why code wasn't stored
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// The code is refused, on every node with these settings.
    Refused(Refusal),
    /// This node couldn't tell.
    Fault(Fault),
}
impl From<Fault> for StoreError {
    fn from(f: Fault) -> Self {
        StoreError::Fault(f)
    }
}

/// How many messages may still begin to compute
pub(crate) struct Turns {
    free: Mutex<usize>,
    more: Condvar,
}

impl Turns {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            free: Mutex::new(limit),
            more: Condvar::new(),
        }
    }
    pub(crate) fn enter(&self, wait: Option<Duration>) -> Result<(), Fault> {
        let until = wait.map(|w| Instant::now() + w);
        let mut free = lock(&self.free);
        while *free == 0 {
            free = match until.map(|u| u.saturating_duration_since(Instant::now())) {
                Some(Duration::ZERO) => return Err(Fault::Overloaded),
                Some(left) => {
                    self.more
                        .wait_timeout(free, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self.more.wait(free).unwrap_or_else(PoisonError::into_inner),
            };
        }
        *free -= 1;
        Ok(())
    }
    pub(crate) fn leave(&self) {
        *lock(&self.free) += 1;
        self.more.notify_one();
    }
}

/// A turn that is given back at the end
struct Turn<'a>(&'a Turns);
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.leave();
    }
}

/// The chain, asked with the clock standing still and without a turn, so that a query can run another contract
struct Paused<'a> {
    chain: &'a mut dyn Chain,
    clock: Clock,
    turns: &'a Turns,
}

impl Paused<'_> {
    fn ask<T>(
        &mut self,
        what: impl FnOnce(&mut dyn Chain) -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        self.clock.pause();
        self.turns.leave();
        let answer = what(self.chain);
        // The caller gives the turn back, so there has to be one again also after a fault. Others that run now end in time.
        self.turns.enter(None)?;
        self.clock.resume();
        answer
    }
}

impl Ask for Paused<'_> {
    fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault> {
        self.ask(|c| c.get(keys))
    }
    fn range(&mut self, r: &Range, after: Option<&[u8]>, limit: usize) -> Result<Entries, Fault> {
        let limit = u32::try_from(limit).unwrap_or(u32::MAX);
        // The first key after `after`, or the end before it
        let (start, end) = match (after, r.order) {
            (None, _) => (r.start.to_vec(), r.end.as_ref().map(|e| e.to_vec())),
            (Some(k), crate::Order::Up) => ([k, &[0]].concat(), r.end.as_ref().map(|e| e.to_vec())),
            (Some(k), crate::Order::Down) => (r.start.to_vec(), Some(k.to_vec())),
        };
        if end.as_ref().is_some_and(|e| *e <= start) {
            return Ok(Vec::new());
        }
        self.ask(|c| {
            c.range(
                (!start.is_empty()).then_some(&start),
                end.as_deref(),
                r.order,
                limit,
            )
        })
    }
}

impl Outside for Paused<'_> {
    fn query(&mut self, request: &[u8], gas_left: u64, so_far: &Changes) -> Result<Answer, Fault> {
        self.ask(|c| c.query(request, gas_left, so_far))
    }
    fn address(&mut self, op: AddressOp, input: &[u8]) -> Result<AddressAnswer, Fault> {
        self.ask(|c| c.address(op, input))
    }
    fn clock(&self) -> &Clock {
        &self.clock
    }
}

/// What earlier runs of an entry point read, with a score for each. It only saves time.
#[derive(Clone, Default)]
struct Hint {
    keys: HashMap<Bytes, u8>,
    ranges: HashMap<Range, (Part, u8)>,
    shimmed: bool,
    /// Whether the last runs would have had enough with it: 0 if not. A run that then lacks something costs more than a scouting run.
    trust: u8,
}

impl Hint {
    const MOST_KEYS: usize = 256;
    const MOST_RANGES: usize = 16;
    const LONGEST: usize = 1024;
    const NEW: u8 = 2;
    const BEST: u8 = 8;
    const MOST_TRUST: u8 = 3;

    fn load(&self) -> Load {
        Load {
            keys: self.keys.keys().cloned().collect(),
            ranges: self
                .ranges
                .iter()
                .map(|(r, (p, _))| (r.clone(), *p))
                .collect(),
        }
    }

    fn learn(&mut self, used: &Load, shimmed: bool) {
        self.shimmed = shimmed;
        let enough = |r, p: &Part| {
            self.ranges
                .get(r)
                .is_some_and(|(have, _)| have.entries >= p.entries && (have.whole || !p.whole))
        };
        let new = self.keys.is_empty() && self.ranges.is_empty();
        let covered = new
            || used.keys.iter().all(|k| self.keys.contains_key(k))
                && used.ranges.iter().all(|(r, p)| enough(r, p));
        self.trust = if covered {
            (self.trust + 1).min(Self::MOST_TRUST)
        } else {
            self.trust.saturating_sub(1)
        };
        self.keys.retain(|k, score| {
            *score = if used.keys.contains(k) {
                (*score + 1).min(Self::BEST)
            } else {
                *score - 1
            };
            *score > 0
        });
        self.ranges.retain(|r, (part, score)| {
            match used.ranges.get(r) {
                Some(p) => (*part, *score) = (*p, (*score + 1).min(Self::BEST)),
                None => *score -= 1,
            }
            *score > 0
        });
        for k in &used.keys {
            if self.keys.len() < Self::MOST_KEYS && k.len() <= Self::LONGEST {
                self.keys.entry(k.clone()).or_insert(Self::NEW);
            }
        }
        for (r, p) in &used.ranges {
            if self.ranges.len() < Self::MOST_RANGES
                && r.start.len() <= Self::LONGEST
                && r.end.as_ref().is_none_or(|e| e.len() <= Self::LONGEST)
            {
                self.ranges.entry(r.clone()).or_insert((*p, Self::NEW));
            }
        }
    }
}

/// Numbers of what an engine did, for its operator
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Messages with an outcome
    pub messages: u64,
    /// Runs of a program, those below included
    pub runs: u64,
    /// Runs that only looked for what a message reads
    pub scouts: u64,
    /// Runs of the host whose job lacked something
    pub misses: u64,
    /// Runs that only looked for the gas of a trap
    pub searches: u64,
    /// The time until the processes of a run were there and had their input, for all runs together
    pub starting: Duration,
    /// The time while they talked with each other and the chain
    pub talking: Duration,
    /// The part of it before the program said something, and then until the host did
    pub beginning: Duration,
    /// The part after that in which the launcher waited for programs, for hosts, and how often it did
    pub in_programs: Duration,
    /// See above
    pub in_hosts: Duration,
    /// See above
    pub waits: u64,
    /// The time until they had ended
    pub ending: Duration,
}

/// Runs contracts. It may be used by many threads at once.
pub struct Engine {
    config: Config,
    cache: Cache,
    starter: Starter,
    inside: Option<InsidePool>,
    /// Dedicated concurrency budget for block/tx execution and `store` (never starved by RPC queries).
    consensus_turns: Turns,
    /// Dedicated concurrency budget for RPC / simulated queries.
    query_turns: Turns,
    hints: Mutex<HashMap<(Hash, Entry), Hint>>,
    counts: Mutex<Counts>,
}

/// One run of the program
struct Ran {
    end: End,
    /// The gas at the program's last message
    gas: u64,
    external: u64,
    last: Option<LastAccess>,
    /// See [`Relay::owed`]
    owed: u64,
    logs: Vec<Vec<u8>>,
    used: Load,
    touched: BTreeMap<Bytes, Option<Bytes>>,
    /// What the host says, if it had the run to its end
    said: Option<Said>,
    /// The program's status, if it ended by itself
    status: u8,
}

/// A message, and what stays the same in its runs
struct Message<'a> {
    job: &'a Job,
    code: Arc<Code>,
    /// The export whose program runs. It is another one if the contract doesn't have the entry point that is called.
    offer: &'static str,
    missing: bool,
    takes: usize,
    fits: bool,
}

impl Engine {
    /// Checks the binaries, and begins.
    pub fn open(config: Config) -> Result<Engine, Fault> {
        config.check()?;
        let (cache, primary_dir) = Cache::open(&config)?;
        // A process waits without computing, so only its runs count.
        let cpu_seconds = config.run_time.as_secs().saturating_add(1);
        let host_bounds = Bounds {
            cpu_seconds,
            memory: config.memory.1,
        };
        let idle_hosts = if config.backend == BackendMode::TwoProcess {
            config.idle_hosts
        } else {
            0
        };
        let idle_programs = if config.backend == BackendMode::TwoProcess {
            config.idle_programs
        } else {
            0
        };
        let inside = (config.backend == BackendMode::Inside)
            .then(|| InsidePool::new(primary_dir.clone(), host_bounds, config.idle_hosts.max(1)));
        let starter = Starter::new(
            std::path::absolute(&config.jail)?,
            primary_dir,
            host_bounds,
            Bounds {
                cpu_seconds,
                memory: config.memory.0,
            },
            config.seccomp,
            idle_hosts,
            idle_programs,
        );
        let consensus_turns = Turns::new(config.at_once_consensus);
        let query_turns = Turns::new(config.at_once_query);
        Ok(Engine {
            config,
            cache,
            starter,
            inside,
            consensus_turns,
            query_turns,
            hints: Mutex::default(),
            counts: Mutex::default(),
        })
    }

    fn turns_for(&self, lane: Lane) -> &Turns {
        match lane {
            Lane::Consensus => &self.consensus_turns,
            Lane::Query => &self.query_turns,
        }
    }

    /// Names the compiler, the host and the settings that programs depend on. It changes if any of them does.
    pub fn hash(&self) -> Hash {
        self.cache.engine
    }

    /// What it did so far
    pub fn counts(&self) -> Counts {
        *lock(&self.counts)
    }

    /// Forgets what earlier messages have read. The outcomes stay the same; the next run of each entry point needs a scouting run again.
    pub fn forget(&self) {
        lock(&self.hints).clear();
    }

    /// Checks code and keeps it. In `TwoProcess` mode with `lazy_compile == true` (default),
    /// entry points compile lazily on first run. `checked: false` is for code the chain already has.
    pub fn store(&self, wasm: &[u8], checked: bool) -> Result<Stored, StoreError> {
        self.consensus_turns.enter(Some(self.config.wait))?;
        let _turn = Turn(&self.consensus_turns);
        let report = match (&self.config.admission, checked) {
            (Some(a), true) => a.admit(wasm).map_err(StoreError::Refused)?,
            (Some(a), false) => a.describe(wasm).map_err(StoreError::Refused)?,
            (None, true) => {
                return Err(
                    Fault::Broken("this launcher has no checks for new code".into()).into(),
                );
            }
            (None, false) => plain_report(wasm)?,
        };
        if let Some(pool) = &self.inside {
            let clock = Clock::new(self.config.run_time);
            pool.check_module(wasm, &self.starter, &clock)
                .map_err(|text| {
                    StoreError::Refused(Refusal {
                        reason: ENGINE,
                        text,
                    })
                })?;
        }
        self.cache.store(wasm, &self.starter)?;
        Ok(Stored {
            code: report.code,
            report,
        })
    }

    /// Runs one message. The chain is asked for what the contract reads, and gets nothing written: that is in the outcome.
    pub fn run(&self, job: &Job, chain: &mut dyn Chain) -> Result<Outcome, Fault> {
        let turns = self.turns_for(job.lane);
        turns.enter(Some(self.config.wait))?;
        let _turn = Turn(turns);
        if job.args.len() > 3 {
            return Err(Fault::Client(
                "an entry point has at most three arguments".into(),
            ));
        }
        let code = self.cache.code(&job.code)?;
        let n = job.args.len();
        let has = code.facts.entries.get(&job.entry).copied();
        let offer = if has.is_some() {
            job.entry.name()
        } else {
            code.facts.some_offer()
        };
        let arity = has.flatten().map(usize::from);
        // Only for `migrate` does cosmwasm-vm try again without the last argument.
        let short = job.entry == Entry::Migrate && n == 3 && arity == Some(2);
        let takes = if short { 2 } else { n };
        if let Some(pool) = &self.inside {
            let prices = self.config.prices.with_prefix(job.prefix_len);
            let mut clock = Clock::watched(self.config.run_time, chain.watch());
            let outcome = pool.run(
                &code.wasm,
                job,
                takes,
                &prices,
                &self.config.address_prefix,
                &self.starter,
                &mut clock,
                turns,
                chain,
            )?;
            let mut counts = lock(&self.counts);
            counts.messages += 1;
            counts.runs += 1;
            return Ok(outcome);
        }
        let message = Message {
            job,
            code,
            offer,
            missing: has.is_none(),
            takes,
            fits: arity == Some(takes),
        };
        let outcome = self.message(&message, turns, chain)?;
        lock(&self.counts).messages += 1;
        Ok(outcome)
    }

    fn message(
        &self,
        m: &Message<'_>,
        turns: &Turns,
        chain: &mut dyn Chain,
    ) -> Result<Outcome, Fault> {
        let (mut seen, mut kept) = (Seen::default(), Kept::default());
        let name = (m.job.code, m.job.entry);
        let hint = lock(&self.hints).get(&name).cloned();
        // With one import that has the number 12, that is the one. With several, only the shim tells.
        let several = m.code.facts.twelves.len() > 1;
        let mut shimmed = several && hint.as_ref().is_some_and(|h| h.shimmed);
        let limit = m.job.gas_limit;
        if m.missing {
            loop {
                let ran = self.attempt(
                    m,
                    shimmed,
                    Mode::NoEntry,
                    limit,
                    turns,
                    &mut seen,
                    &mut kept,
                    chain,
                )?;
                if matches!(ran.end, End::NeedShim) {
                    shimmed = true;
                    continue;
                }
                return self.outcome(m, shimmed, ran, None, turns, &mut seen, &mut kept, chain);
            }
        }
        let mut load = match &hint {
            Some(h) if h.trust > 0 => {
                let load = h.load();
                let mut ask = Paused {
                    chain,
                    clock: Clock::new(self.config.run_time),
                    turns,
                };
                seen.fetch(&mut ask, &load)?;
                Some(seen.trim(load))
            }
            _ => None,
        };
        let mut exact = false;
        loop {
            let Some(have) = &load else {
                let ran = self.attempt(
                    m,
                    shimmed,
                    Mode::Scout,
                    limit,
                    turns,
                    &mut seen,
                    &mut kept,
                    chain,
                )?;
                if matches!(ran.end, End::NeedShim) {
                    shimmed = true;
                } else {
                    // Just this, and nothing of the hint, so that every node's job is the same.
                    load = Some(ran.used);
                    exact = true;
                }
                continue;
            };
            let ran = self.attempt(
                m,
                shimmed,
                Mode::Host(have),
                limit,
                turns,
                &mut seen,
                &mut kept,
                chain,
            )?;
            match ran.end {
                End::NeedShim => shimmed = true,
                End::Miss if exact => return Err(Fault::Unstable),
                // The host counts all that the job has in a range, and a hint may have brought more than other nodes' jobs have.
                End::Miss | End::Host { crowded: true } if !exact => {
                    lock(&self.counts).misses += 1;
                    load = None;
                }
                _ => {
                    lock(&self.hints)
                        .entry(name)
                        .or_default()
                        .learn(&ran.used, shimmed);
                    return self.outcome(
                        m,
                        shimmed,
                        ran,
                        Some(have),
                        turns,
                        &mut seen,
                        &mut kept,
                        chain,
                    );
                }
            }
        }
    }

    /// Runs the program once.
    #[allow(clippy::too_many_arguments)]
    fn attempt(
        &self,
        m: &Message<'_>,
        shimmed: bool,
        mode: Mode<'_>,
        limit: u64,
        turns: &Turns,
        seen: &mut Seen,
        kept: &mut Kept,
        chain: &mut dyn Chain,
    ) -> Result<Ran, Fault> {
        {
            let mut counts = lock(&self.counts);
            counts.runs += 1;
            match mode {
                Mode::Scout => counts.scouts += 1,
                Mode::Again(_) => counts.searches += 1,
                _ => {}
            }
        }
        let prices = self.config.prices.with_prefix(m.job.prefix_len);
        let dir: PathBuf = self
            .cache
            .program(&m.job.code, m.offer, shimmed, &self.starter)?;
        let begun = Instant::now();
        let program = self.starter.program(&dir)?;
        // The next one can start while this one runs. Many messages need two runs, and a trap needs many.
        self.starter.again(&dir);
        let clock = Clock::watched(self.config.run_time, chain.watch());
        let load = match mode {
            Mode::Host(load) | Mode::Again(load) => Some(load),
            _ => None,
        };
        let host = match load {
            Some(load) => {
                let args = m.job.args.get(..m.takes).unwrap_or_default();
                let job = job::job(
                    &m.code.module,
                    m.job.entry,
                    args,
                    limit,
                    &prices,
                    &seen.entries(load),
                );
                let host = self.starter.host()?;
                host.feed(&job, &clock).map_err(|e| e.fault("the host"))?;
                Some(host)
            }
            None => None,
        };
        let twelve = match (shimmed, m.code.facts.twelves.as_slice()) {
            (true, _) => Twelve::Shimmed,
            (false, [only]) => Twelve::Only(*only),
            _ => Twelve::Unknown,
        };
        let set = Setting {
            prices,
            plain: (self.config.prices, m.job.prefix_len),
            gas: limit,
            args: &m.job.args,
            takes: m.takes,
            fits: m.fits,
            read_only: m.job.entry.read_only(),
            twelve,
            mode,
            first_iterator: self.config.first_iterator_id,
            max_iterators: self.config.max_iterators as usize,
            signatures: self.config.signatures.as_deref(),
            admission: self.config.admission.as_deref(),
        };
        let mut outside = Paused {
            chain,
            clock,
            turns,
        };
        let started = Instant::now();
        let mut relay = Relay::new(
            &set,
            &program.talk,
            host.as_ref().map(|h| &h.talk),
            &mut outside,
            kept,
            State::new(seen),
        );
        let end = relay.run();
        let (gas, external, logs, used) = (
            relay.gas(),
            relay.external,
            std::mem::take(&mut relay.logs),
            std::mem::take(&mut relay.state.used),
        );
        let touched = std::mem::take(&mut relay.state.touched);
        let (of_program, of_host) = relay.waited();
        let (owed, last) = (relay.owed(), relay.last.take());
        drop(relay);
        let talked = Instant::now();
        let end = match end {
            Ok(end) => end,
            Err(Fault::Broken(why)) => return Err(Fault::Broken(why + &last_words(host))),
            Err(f) => return Err(f),
        };
        let mut ran = Ran {
            end,
            gas,
            external,
            last,
            owed,
            logs,
            used,
            touched,
            said: None,
            status: 0,
        };
        let clock = &outside.clock;
        match ran.end {
            End::Replied | End::Host { .. } | End::Program { .. }
                if host.is_some() || matches!(ran.end, End::Program { .. }) =>
            {
                ran.status = program.finish(clock)?.1;
                if let Some(host) = host {
                    let (out, status) = host.finish(clock)?;
                    if status != 0 {
                        return Err(Fault::Broken(format!(
                            "the host ended with status {status}"
                        )));
                    }
                    ran.said = Some(job::read(&out)?);
                }
            }
            // The processes are stopped. What they would say doesn't count.
            _ => {}
        }
        {
            let mut counts = lock(&self.counts);
            counts.starting += started - begun;
            counts.talking += talked - started;
            counts.beginning += of_program.first + of_host.first;
            counts.in_programs += of_program.later;
            counts.in_hosts += of_host.later;
            counts.waits += of_program.times + of_host.times;
            counts.ending += talked.elapsed();
        }
        Ok(ran)
    }

    /// Makes an outcome of the run that counts.
    #[allow(clippy::too_many_arguments)]
    fn outcome(
        &self,
        m: &Message<'_>,
        shimmed: bool,
        ran: Ran,
        load: Option<&Load>,
        turns: &Turns,
        seen: &mut Seen,
        kept: &mut Kept,
        chain: &mut dyn Chain,
    ) -> Result<Outcome, Fault> {
        let limit = m.job.gas_limit;
        let odd = |what: &str| {
            Err(Fault::Broken(format!(
                "{what}: {:?}, status {}",
                ran.end, ran.status
            )))
        };
        let (error, left) = match (&ran.end, &ran.said, ran.status) {
            (
                End::Replied,
                Some(Said {
                    end: Ended::Reply(reply),
                    gas: Some(left),
                    storage,
                }),
                0,
            ) => {
                self.check(seen, load, &ran.touched, storage)?;
                let changes = ran
                    .touched
                    .iter()
                    .map(|(k, v)| (k.to_vec(), v.as_ref().map(|v| v.to_vec())))
                    .collect();
                return Ok(Outcome::Ok {
                    reply: reply.clone(),
                    changes,
                    gas: GasReport::new(limit, *left, ran.external),
                    logs: ran.logs,
                });
            }
            (
                End::Host { .. },
                Some(Said {
                    end: Ended::Abort(msg),
                    gas: Some(left),
                    ..
                }),
                _,
            ) => (RunError::Aborted(msg.clone()), *left),
            (
                End::Host { .. },
                Some(Said {
                    end: Ended::Trap(why),
                    gas: Some(left),
                    ..
                }),
                2 | 3,
            ) => match why.as_str() {
                "out of gas" => (RunError::OutOfGas, 0),
                "refused by the host" => {
                    (RunError::Refused("a host function refused".into()), *left)
                }
                "indirect call type mismatch" => (RunError::Refused(MISFIT.into()), *left),
                why => return odd(why),
            },
            (End::Relay(error, left), ..) => (error.clone(), *left),
            (End::Program { .. }, _, 3) => (RunError::OutOfGas, 0),
            (End::Program { left, asked }, said, status @ (2 | 4)) => {
                let left = match left.or(said.as_ref().and_then(|s| s.gas)) {
                    Some(left) => left,
                    None => {
                        limit
                            - self.search(
                                m,
                                shimmed,
                                limit - ran.gas.min(limit),
                                status,
                                load,
                                turns,
                                seen,
                                kept,
                                chain,
                            )?
                    }
                };
                let error = match (status, *asked) {
                    (2, true) => RunError::Refused("a region outside of the memory".into()),
                    (2, false) => RunError::Trap,
                    _ => RunError::StackFull,
                };
                (error, left)
            }
            _ => return odd("an end that makes no sense"),
        };
        // Within the last bit of the gas, the run without the shim would have ended before.
        let (error, left) = left
            .checked_sub(ran.owed)
            .map_or((RunError::OutOfGas, 0), |left| (error, left));
        Ok(Outcome::Failed {
            last: ran.last.filter(|_| error == RunError::OutOfGas),
            error,
            gas: GasReport::new(limit, left, ran.external),
            logs: ran.logs,
        })
    }

    /// The storage that the host ends with has to be the job's with the changes that the relay saw.
    fn check(
        &self,
        seen: &Seen,
        load: Option<&Load>,
        touched: &BTreeMap<Bytes, Option<Bytes>>,
        after: &BTreeMap<Vec<u8>, Vec<u8>>,
    ) -> Result<(), Fault> {
        let mut want = seen.entries(load.unwrap_or(&Load::default()));
        for (k, v) in touched {
            match v {
                Some(v) => want.insert(k.clone(), v.clone()),
                None => want.remove(k),
            };
        }
        let same = want.len() == after.len()
            && want
                .iter()
                .zip(after)
                .all(|((k, v), (l, w))| **k == **l && **v == **w);
        if same {
            Ok(())
        } else {
            Err(Fault::Broken(
                "the host and the relay don't agree on the storage".into(),
            ))
        }
    }

    /// The gas that a run took whose program trapped by itself. The program doesn't say, but the least limit with which it still ends so is the same number.
    /// It took at least `least`.
    #[allow(clippy::too_many_arguments)]
    fn search(
        &self,
        m: &Message<'_>,
        shimmed: bool,
        least: u64,
        status: u8,
        load: Option<&Load>,
        turns: &Turns,
        seen: &mut Seen,
        kept: &mut Kept,
        chain: &mut dyn Chain,
    ) -> Result<u64, Fault> {
        let mut enough = |limit: u64| {
            let mode = load.map_or(Mode::NoEntry, Mode::Again);
            let ran = self.attempt(m, shimmed, mode, limit, turns, seen, kept, chain)?;
            match (&ran.end, ran.status) {
                (End::Program { .. }, s) if s == status => Ok(true),
                (End::Program { .. }, 3) | (End::Relay(RunError::OutOfGas, _), _) => Ok(false),
                (End::Host { .. }, 3) => Ok(false),
                _ => Err(Fault::Broken(format!(
                    "a run with less gas ends in another way: {:?}, status {}",
                    ran.end, ran.status
                ))),
            }
        };
        // Most traps come soon after the last message, so this goes up from there.
        let (mut below, mut above, mut step) = (least, least, 1 << 12);
        while above < m.job.gas_limit && !enough(above)? {
            below = above + 1;
            above = above.saturating_add(step).min(m.job.gas_limit);
            step = step.saturating_mul(16);
        }
        while below < above {
            let middle = below + (above - below) / 2;
            if enough(middle)? {
                above = middle
            } else {
                below = middle + 1
            }
        }
        Ok(above)
    }
}

/// What the host wrote when its conversation broke off, if it still says something
fn last_words(host: Option<Process>) -> String {
    let said = host.and_then(|h| h.finish(&Clock::new(Duration::from_secs(1))).ok());
    said.map_or(String::new(), |(out, status)| {
        format!(
            " (the host's status {status}, {:?})",
            String::from_utf8_lossy(out.get(..200).unwrap_or(&out))
        )
    })
}

/// What the launcher itself can tell of code, without the crate that checks it
fn plain_report(wasm: &[u8]) -> Result<Report, StoreError> {
    let facts = module::read(wasm).map_err(|text| {
        StoreError::Refused(Refusal {
            reason: ENGINE,
            text,
        })
    })?;
    let ibc = [
        Entry::IbcChannelOpen,
        Entry::IbcChannelConnect,
        Entry::IbcChannelClose,
        Entry::IbcPacketReceive,
        Entry::IbcPacketAck,
        Entry::IbcPacketTimeout,
    ];
    Ok(Report {
        code: sha(&[wasm]),
        entries: facts
            .entries
            .iter()
            .filter_map(|(e, n)| Some((*e, (*n)?)))
            .collect(),
        has_ibc: ibc.iter().all(|e| facts.entries.contains_key(e)),
        capabilities: facts.capabilities,
        migrate_version: facts.migrate_version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consensus_and_query_turns_are_isolated() {
        let consensus = Turns::new(2);
        let query = Turns::new(2);
        // Saturate the entire query pool (simulating 32 blocked RPC queries).
        query.enter(Some(Duration::ZERO)).ok().unwrap_or_else(|| unreachable!());
        query.enter(Some(Duration::ZERO)).ok().unwrap_or_else(|| unreachable!());
        assert_eq!(query.enter(Some(Duration::ZERO)), Err(Fault::Overloaded));
        // Consensus pool remains completely unblocked!
        assert_eq!(consensus.enter(Some(Duration::ZERO)), Ok(()));
        assert_eq!(consensus.enter(Some(Duration::ZERO)), Ok(()));
        consensus.leave();
        consensus.leave();
        query.leave();
        query.leave();
    }
}
