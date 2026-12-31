//! The launcher as a server on a Unix socket, and its client. A connection has one request at a time.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::socket::{MsgFlags, Shutdown, recv, shutdown};
use std::os::fd::AsRawFd;

use crate::parts::Refusal;
use crate::protocol::{Frame, Taken, VERSION, Work, receive, send};
use crate::{
    AddressAnswer, AddressOp, Answer, Chain, Changes, Engine, Entries, Fault, Hash, Job, Order,
    Outcome, StoreError, Watch,
};

/// More connections at once are closed. Each has a thread. Queries of queries need one each.
const MOST_CONNECTIONS: usize = 1024;
/// A client that stops reading doesn't hold up a run for longer.
const WRITE_TIME: Duration = Duration::from_secs(60);

/// Serves a launcher on a socket until it is dropped.
pub struct Daemon {
    path: PathBuf,
    listener: UnixListener,
    /// The socket's device and file number, so that only this one is removed
    made: (u64, u64),
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Daemon {
    /// Listens on a new socket at `path`. Its folder has to belong to this user, and nobody else may enter it: whoever reaches the socket can use it.
    pub fn listen(engine: Arc<Engine>, path: &Path) -> Result<Daemon, Fault> {
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let about = fs::metadata(dir)?;
        if about.uid() != nix::unistd::geteuid().as_raw() || about.mode() & 0o077 != 0 {
            return Err(Fault::Io(format!(
                "{} has to be a folder of this user with mode 0700",
                dir.display()
            )));
        }
        // A socket on which nobody listens is left from a launcher that was killed.
        if UnixStream::connect(path).is_err_and(|e| e.kind() == ErrorKind::ConnectionRefused) {
            fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let about = fs::symlink_metadata(path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let mine = listener.try_clone()?;
        let thread = std::thread::spawn(move || {
            let open = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    return;
                }
                let Ok(stream) = stream else {
                    // Too many files are open, or the like.
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                };
                if open.fetch_add(1, Ordering::Relaxed) >= MOST_CONNECTIONS {
                    open.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let (engine, open) = (engine.clone(), open.clone());
                std::thread::spawn(move || {
                    let _ = serve(&engine, &stream);
                    open.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });
        Ok(Daemon {
            path: path.to_path_buf(),
            listener: mine,
            made: (about.dev(), about.ino()),
            stop,
            thread: Some(thread),
        })
    }

    /// Waits for ever, or until the socket fails.
    pub fn wait(mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // This wakes the thread up, also if the socket's file is gone.
        let _ = shutdown(self.listener.as_raw_fd(), Shutdown::Both);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if fs::symlink_metadata(&self.path).is_ok_and(|a| (a.dev(), a.ino()) == self.made) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn serve(engine: &Engine, stream: &UnixStream) -> Result<(), Fault> {
    stream.set_write_timeout(Some(WRITE_TIME))?;
    match receive(stream)? {
        Some(Frame::Hello(VERSION)) => send(stream, &Frame::Welcome(VERSION, engine.hash()))?,
        _ => return Ok(()),
    }
    while let Some(frame) = receive(stream)? {
        let answer = match frame {
            Frame::Store(checked, wasm) => match engine.store(&wasm, checked) {
                Ok(s) => Frame::Stored(Taken {
                    code: s.code,
                    entries: s
                        .report
                        .entries
                        .iter()
                        .map(|(e, _)| e.name().to_string())
                        .collect(),
                    capabilities: s.report.capabilities,
                    has_ibc: s.report.has_ibc,
                    migrate_version: s.report.migrate_version,
                }),
                Err(StoreError::Refused(r)) => Frame::Refused(r),
                Err(StoreError::Fault(f)) => Frame::Fault(f),
            },
            Frame::Run(work) => {
                let mut remote = Remote {
                    stream,
                    lost: false,
                };
                let outcome = engine.run(&Job::from(work), &mut remote);
                if remote.lost {
                    // The two sides no longer agree on whose turn it is.
                    return Ok(());
                }
                match outcome {
                    Ok(o) => Frame::Outcome(o),
                    Err(f) => Frame::Fault(f),
                }
            }
            _ => return Ok(()),
        };
        match send(stream, &answer) {
            Err(Fault::Client(why)) if why.contains("128 MiB") => {
                send(stream, &Frame::Fault(Fault::Client(why)))?
            }
            r => r?,
        }
    }
    Ok(())
}

/// The chain, at the other end of the connection
struct Remote<'a> {
    stream: &'a UnixStream,
    lost: bool,
}

impl Remote<'_> {
    fn ask<T>(&mut self, question: &Frame, read: impl Fn(Frame) -> Option<T>) -> Result<T, Fault> {
        let answer = send(self.stream, question).and_then(|()| receive(self.stream));
        let answer = answer.and_then(|a| a.ok_or(Fault::Client("it is gone".into())));
        let answer =
            answer.and_then(|a| read(a).ok_or(Fault::Client("it answers something else".into())));
        self.lost |= answer.is_err();
        answer
    }
}

impl Chain for Remote<'_> {
    fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault> {
        self.ask(&Frame::Get(keys.to_vec()), |f| {
            if let Frame::Values(v) = f {
                Some(v)
            } else {
                None
            }
        })
    }
    fn range(
        &mut self,
        start: Option<&[u8]>,
        end: Option<&[u8]>,
        order: Order,
        limit: u32,
    ) -> Result<Entries, Fault> {
        let question = Frame::Range(
            start.map(<[u8]>::to_vec),
            end.map(<[u8]>::to_vec),
            order,
            limit,
        );
        self.ask(&question, |f| {
            if let Frame::Entries(e) = f {
                Some(e)
            } else {
                None
            }
        })
    }
    fn query(&mut self, request: &[u8], gas_left: u64, so_far: &Changes) -> Result<Answer, Fault> {
        self.ask(
            &Frame::Query(request.to_vec(), gas_left, so_far.clone()),
            |f| {
                if let Frame::Answer(a) = f {
                    Some(a)
                } else {
                    None
                }
            },
        )
    }
    fn address(&mut self, op: AddressOp, input: &[u8]) -> Result<AddressAnswer, Fault> {
        self.ask(&Frame::Address(op, input.to_vec()), |f| {
            if let Frame::AddressAnswer(a) = f {
                Some(a)
            } else {
                None
            }
        })
    }
    fn watch(&self) -> Option<Watch> {
        let stream = self.stream.try_clone().ok()?;
        // The client has nothing to say while a run computes. So if there is something to read, it is the end, or a client that breaks the rules.
        Some(Box::new(move || {
            let mut b = [0; 1];
            recv(
                stream.as_raw_fd(),
                &mut b,
                MsgFlags::MSG_PEEK | MsgFlags::MSG_DONTWAIT,
            ) != Err(Errno::EAGAIN)
        }))
    }
}

/// A connection to a [`Daemon`]
pub struct Client {
    stream: UnixStream,
    engine: Hash,
}

impl Client {
    /// Connects to the socket at `path`.
    pub fn connect(path: &Path) -> Result<Client, Fault> {
        let stream = UnixStream::connect(path)?;
        send(&stream, &Frame::Hello(VERSION))?;
        match receive(&stream)? {
            Some(Frame::Welcome(VERSION, engine)) => Ok(Client { stream, engine }),
            _ => Err(Fault::Client("the launcher speaks another version".into())),
        }
    }

    /// See [`Engine::hash`]
    pub fn engine(&self) -> Hash {
        self.engine
    }

    /// Stores code. The inner error is a refusal, which is the same on every node with the same settings.
    pub fn store(&mut self, wasm: &[u8], checked: bool) -> Result<Result<Taken, Refusal>, Fault> {
        send(&self.stream, &Frame::Store(checked, wasm.to_vec()))?;
        match receive(&self.stream)? {
            Some(Frame::Stored(t)) => Ok(Ok(t)),
            Some(Frame::Refused(r)) => Ok(Err(r)),
            Some(Frame::Fault(f)) => Err(f),
            _ => Err(Fault::Client("the launcher answers something else".into())),
        }
    }

    /// Runs a message, and answers the launcher's questions from `chain`. For a query that runs another contract, `chain` needs another connection.
    pub fn run(&mut self, job: &Job, chain: &mut dyn Chain) -> Result<Outcome, Fault> {
        let outcome = self.talk(job, chain);
        if outcome.is_err() {
            // The launcher may still wait for an answer. This connection is of no more use.
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
        outcome?
    }

    /// The outer error ends the connection, and the inner one is what the launcher says.
    fn talk(&mut self, job: &Job, chain: &mut dyn Chain) -> Result<Result<Outcome, Fault>, Fault> {
        send(&self.stream, &Frame::Run(Work::from(job)))?;
        loop {
            let answer = match receive(&self.stream)? {
                Some(Frame::Outcome(o)) => return Ok(Ok(o)),
                Some(Frame::Fault(f)) => return Ok(Err(f)),
                Some(Frame::Get(keys)) => Frame::Values(chain.get(&keys)?),
                Some(Frame::Range(start, end, order, limit)) => {
                    Frame::Entries(chain.range(start.as_deref(), end.as_deref(), order, limit)?)
                }
                Some(Frame::Query(request, gas, so_far)) => {
                    Frame::Answer(chain.query(&request, gas, &so_far)?)
                }
                Some(Frame::Address(op, input)) => Frame::AddressAnswer(chain.address(op, &input)?),
                _ => return Err(Fault::Client("the launcher answers something else".into())),
            };
            send(&self.stream, &answer)?;
        }
    }
}
