//! Starting processes and talking with them within a time limit.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use crate::{Fault, Watch};

/// How long a wait lasts before the clock and the client are looked at again.
const TICK: Duration = Duration::from_millis(50);
/// From this status on, `cw-jail` itself failed; from 128 on, it was a signal.
const JAIL_FAILED: u8 = 120;
/// No run sends the launcher more than this. The most is a reply of 64 MiB and the storage, in hexadecimal.
const MOST_OUTPUT: usize = 1 << 30;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The time that a run may still take. It stands still while the chain answers.
pub(crate) struct Clock {
    left: Duration,
    since: Option<Instant>,
    watch: Option<Watch>,
}

impl Clock {
    pub fn new(limit: Duration) -> Self {
        Self {
            left: limit,
            since: Some(Instant::now()),
            watch: None,
        }
    }
    pub fn watched(limit: Duration, watch: Option<Watch>) -> Self {
        Self {
            watch,
            ..Self::new(limit)
        }
    }
    pub fn pause(&mut self) {
        if let Some(t) = self.since.take() {
            self.left = self.left.saturating_sub(t.elapsed());
        }
    }
    pub fn resume(&mut self) {
        self.since = Some(Instant::now());
    }
    /// For after a wait that brought nothing
    fn check(&self) -> Result<(), Broke> {
        if self.watch.as_ref().is_some_and(|gone| gone()) {
            return Err(Broke::Unwanted);
        }
        self.late()
    }
    pub fn late(&self) -> Result<(), Broke> {
        match self.since {
            Some(t) if t.elapsed() >= self.left => Err(Broke::Late),
            _ => Ok(()),
        }
    }
}

/// Why a conversation with a process stopped.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Broke {
    /// The other end is closed.
    Closed,
    Late,
    /// Nobody waits for the outcome.
    Unwanted,
    Failed(String),
}

impl Broke {
    pub fn fault(self, who: &str) -> Fault {
        match self {
            Broke::Closed => Fault::Broken(format!("{who} closed its socket too early")),
            Broke::Late => Fault::Timeout,
            Broke::Unwanted => Fault::Client("it is gone".into()),
            Broke::Failed(why) => Fault::Io(format!("{who}: {why}")),
        }
    }
}

fn broke(e: &std::io::Error) -> Broke {
    match e.kind() {
        ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::UnexpectedEof => {
            Broke::Closed
        }
        _ => Broke::Failed(e.to_string()),
    }
}

/// Reads some bytes. 0 at the end.
pub(crate) fn read_some(mut s: &UnixStream, buf: &mut [u8], clock: &Clock) -> Result<usize, Broke> {
    loop {
        match s.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == ErrorKind::ConnectionReset => return Ok(0),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                clock.check()?
            }
            Err(e) => return Err(broke(&e)),
        }
    }
}

pub(crate) fn read_exact(s: &UnixStream, mut buf: &mut [u8], clock: &Clock) -> Result<(), Broke> {
    while !buf.is_empty() {
        let n = read_some(s, buf, clock)?;
        if n == 0 {
            return Err(Broke::Closed);
        }
        buf = buf.get_mut(n..).unwrap_or_default();
    }
    Ok(())
}

pub(crate) fn write_all(mut s: &UnixStream, mut data: &[u8], clock: &Clock) -> Result<(), Broke> {
    while !data.is_empty() {
        match s.write(data) {
            Ok(0) => return Err(Broke::Closed),
            Ok(n) => data = data.get(n..).unwrap_or_default(),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                clock.check()?
            }
            Err(e) => return Err(broke(&e)),
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// Gets its input from the launcher and gives it its output.
    Host,
    /// `wasmc` compiler: reads wasm on stdin and writes ELF on stdout.
    Wasmc,
    /// Compiled contract talking over fd 3.
    Program,
    /// Persistent `wasm-engine` worker speaking framed `WJOB`s on stdin/stdout.
    Engine,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::Host => "host",
            Role::Wasmc => "wasmc",
            Role::Program => "program",
            Role::Engine => "engine",
        }
    }
}

/// What a process may use.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    pub cpu_seconds: u64,
    pub memory: u64,
}

/// A running process. Dropping it kills it.
pub(crate) struct Process {
    child: Option<Child>,
    ctl: UnixStream,
    /// The launcher's end of its conversation.
    pub talk: UnixStream,
    reaper: Sender<Child>,
}

impl Process {
    /// Starts `DIR/run`. All other descriptors here are closed in it, as `std` opens them so.
    pub fn start(
        jail: &Path,
        dir: &Path,
        role: Role,
        bounds: Bounds,
        seccomp: bool,
        reaper: Sender<Child>,
    ) -> std::io::Result<Self> {
        let (ctl, their_ctl) = UnixStream::pair()?;
        let (talk, their_talk) = UnixStream::pair()?;
        for s in [&ctl, &talk] {
            s.set_read_timeout(Some(TICK))?;
            s.set_write_timeout(Some(TICK))?;
        }
        let mut cmd = Command::new(jail);
        if !seccomp {
            cmd.arg("--no-seccomp");
        }
        let child = cmd
            .arg(role.as_str())
            .arg(dir)
            .arg(bounds.cpu_seconds.to_string())
            .arg(bounds.memory.to_string())
            .env_clear()
            .stdin(OwnedFd::from(their_ctl))
            .stdout(Stdio::null())
            .stderr(OwnedFd::from(their_talk))
            .process_group(0)
            .spawn()?;
        // Our copies of the far ends were in the `Command`, which is gone now.
        Ok(Self {
            child: Some(child),
            ctl,
            talk,
            reaper,
        })
    }

    /// Sends one length-prefixed request and reads one framed response from a persistent `wasm-engine` worker.
    pub fn exchange_frame(&self, payload: &[u8], clock: &Clock) -> Result<(u8, Vec<u8>), Broke> {
        let len = u32::try_from(payload.len())
            .map_err(|_| Broke::Failed("frame too large".into()))?;
        write_all(&self.ctl, &len.to_le_bytes(), clock)?;
        write_all(&self.ctl, payload, clock)?;
        let mut head = [0u8; 5];
        read_exact(&self.ctl, &mut head, clock)?;
        let resp_len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if resp_len > MOST_OUTPUT {
            return Err(Broke::Failed("engine response too large".into()));
        }
        let status = head[4];
        let mut body = vec![0u8; resp_len];
        read_exact(&self.ctl, &mut body, clock)?;
        Ok((status, body))
    }

    /// Gives the process all of its input.
    pub fn feed(&self, data: &[u8], clock: &Clock) -> Result<(), Broke> {
        write_all(&self.ctl, data, clock)?;
        self.ctl
            .shutdown(std::net::Shutdown::Write)
            .map_err(|e| broke(&e))
    }

    /// Waits for the end of the process, and gives its output and its status.
    pub fn finish(mut self, clock: &Clock) -> Result<(Vec<u8>, u8), Fault> {
        // What was sent stays there to be read. After it, the process sees that nobody talks to it any more.
        let _ = self.talk.shutdown(std::net::Shutdown::Both);
        let mut out = Vec::new();
        let mut buf = vec![0; 1 << 16];
        loop {
            match read_some(&self.ctl, &mut buf, clock) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(buf.get(..n).unwrap_or_default()),
                Err(e) => return Err(e.fault("a process")),
            }
            if out.len() > MOST_OUTPUT {
                return Err(Fault::Broken("a process has too much output".into()));
            }
        }
        let (Some(status), Some(255)) = (out.pop(), out.pop()) else {
            return Err(Fault::Broken("a process was killed".into()));
        };
        if (JAIL_FAILED..128).contains(&status) {
            return Err(Fault::Io(format!(
                "cw-jail failed in step {}",
                status - JAIL_FAILED
            )));
        }
        if status == 128 + 9 {
            return Err(Fault::Broken(
                "a process was killed, perhaps as it took too much processor time or memory".into(),
            ));
        }
        // `cw-jail` ends by itself now. Taking its namespaces down needn't hold up the run.
        if let Some(child) = self.child.take() {
            let _ = self.reaper.send(child);
        }
        Ok((out, status))
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.as_mut().map(Child::try_wait), Some(Ok(None)))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        // Nobody has waited for the child yet, so the number is still its own. The group has all of its processes.
        if let Ok(id) = i32::try_from(child.id()) {
            let _ = killpg(Pid::from_raw(id), Signal::SIGKILL);
        }
        let _ = child.kill();
        let _ = self.reaper.send(child);
    }
}

enum Order {
    Host,
    Program(PathBuf),
    Stop,
}

#[derive(Default)]
struct Idle {
    hosts: Vec<Process>,
    programs: Vec<(PathBuf, Process)>,
    closed: bool,
}

/// Starts processes, and keeps some that wait for work: hosts, and the programs that ran last.
pub(crate) struct Starter {
    parts: Arc<Parts>,
    orders: Sender<Order>,
    thread: Option<JoinHandle<()>>,
}

struct Parts {
    jail: PathBuf,
    host: PathBuf,
    host_bounds: Bounds,
    program_bounds: Bounds,
    seccomp: bool,
    idle_hosts: usize,
    idle_programs: usize,
    idle: Mutex<Idle>,
    reaper: Mutex<Sender<Child>>,
}

impl Parts {
    /// How many of a program wait. A message whose storage isn't known yet needs two, right after each other.
    const OF_EACH: usize = 2;
    fn start(&self, dir: &Path, role: Role, bounds: Bounds) -> Result<Process, Fault> {
        let reaper = lock(&self.reaper).clone();
        Process::start(&self.jail, dir, role, bounds, self.seccomp, reaper)
            .map_err(|e| Fault::Io(format!("can't start a process: {e}")))
    }
    fn keep_host(&self) {
        while lock(&self.idle).hosts.len() < self.idle_hosts {
            let Ok(p) = self.start(&self.host, Role::Host, self.host_bounds) else {
                return;
            };
            let mut idle = lock(&self.idle);
            if idle.closed {
                return;
            }
            idle.hosts.push(p);
        }
    }
    fn keep_program(&self, dir: PathBuf) {
        while lock(&self.idle)
            .programs
            .iter()
            .filter(|(d, _)| *d == dir)
            .count()
            < Self::OF_EACH.min(self.idle_programs)
        {
            let Ok(p) = self.start(&dir, Role::Program, self.program_bounds) else {
                return;
            };
            let mut idle = lock(&self.idle);
            if idle.closed {
                return;
            }
            if idle.programs.len() >= self.idle_programs {
                idle.programs.remove(0);
            }
            idle.programs.push((dir.clone(), p));
        }
    }
}

impl Starter {
    pub fn new(
        jail: PathBuf,
        host: PathBuf,
        host_bounds: Bounds,
        program_bounds: Bounds,
        seccomp: bool,
        idle_hosts: usize,
        idle_programs: usize,
    ) -> Self {
        let (reaper, children) = channel::<Child>();
        // Ends once every `Process` and `Parts` is gone.
        std::thread::spawn(move || {
            for mut child in children {
                let _ = child.wait();
            }
        });
        let parts = Arc::new(Parts {
            jail,
            host,
            host_bounds,
            program_bounds,
            seccomp,
            idle_hosts,
            idle_programs,
            idle: Mutex::default(),
            reaper: Mutex::new(reaper),
        });
        let (orders, inbox) = channel();
        let mine = parts.clone();
        // Processes that wait have to be this thread's children: they are killed when the thread that started them ends.
        let thread = std::thread::spawn(move || {
            for order in inbox {
                match order {
                    Order::Host => mine.keep_host(),
                    Order::Program(dir) => mine.keep_program(dir),
                    Order::Stop => return,
                }
            }
        });
        let it = Self {
            parts,
            orders,
            thread: Some(thread),
        };
        it.order(Order::Host);
        it
    }

    fn order(&self, order: Order) {
        let _ = self.orders.send(order);
    }

    /// A host, which waits for its job.
    pub fn host(&self) -> Result<Process, Fault> {
        loop {
            let Some(mut p) = lock(&self.parts.idle).hosts.pop() else {
                break;
            };
            self.order(Order::Host);
            if p.alive() {
                return Ok(p);
            }
        }
        self.parts
            .start(&self.parts.host, Role::Host, self.parts.host_bounds)
    }

    /// The program in this folder. It begins by itself, and waits for its host.
    pub fn program(&self, dir: &Path) -> Result<Process, Fault> {
        let kept = {
            let mut idle = lock(&self.parts.idle);
            let i = idle.programs.iter().position(|(d, _)| d == dir);
            i.map(|i| idle.programs.remove(i).1)
        };
        if let Some(mut p) = kept
            && p.alive()
        {
            return Ok(p);
        }
        self.parts
            .start(dir, Role::Program, self.parts.program_bounds)
    }

    /// Has a new process wait for the next run of this program.
    pub fn again(&self, dir: &Path) {
        if self.parts.idle_programs > 0 {
            self.order(Order::Program(dir.to_path_buf()));
        }
    }

    /// Runs a program that only turns input into output.
    pub fn tool(
        &self,
        dir: &Path,
        role: Role,
        bounds: Bounds,
        input: &[u8],
        limit: Duration,
    ) -> Result<(Vec<u8>, u8), Fault> {
        let p = self.parts.start(dir, role, bounds)?;
        let clock = Clock::new(limit);
        match p.feed(input, &clock) {
            // It may end without reading everything. Its status says more.
            Ok(()) | Err(Broke::Closed) => p.finish(&clock),
            Err(e) => Err(e.fault("a process")),
        }
    }

    /// Starts a persistent `wasm-engine` worker inside `cw-jail`.
    pub fn start_engine(&self, dir: &Path, bounds: Bounds) -> Result<Process, Fault> {
        self.parts.start(dir, Role::Engine, bounds)
    }
}

impl Drop for Starter {
    fn drop(&mut self) {
        {
            let mut idle = lock(&self.parts.idle);
            idle.closed = true;
            idle.hosts.clear();
            idle.programs.clear();
        }
        self.order(Order::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
