//! Recorded calls, a chain that answers from a table, and the interpreter.
//!
//! CW_TRIAL names a folder with the trial's files: `wasmc`, `host` and `interpreter`, and `in`, which `harness` of `trial/` makes: `seq.txt`,
//! `limited.txt`, `probe.txt`, `probe.err`, `probe.wasm`, `contracts/` and `drive/`.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::type_complexity
)]

use std::collections::BTreeMap;
use std::io::Write;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use bech32::primitives::decode::CheckedHrpstring;
use bech32::{Bech32, Hrp};
use cw_launcher::*;
use sha2::{Digest, Sha256};

pub type Map = BTreeMap<Vec<u8>, Vec<u8>>;

pub fn trial(name: &str) -> PathBuf {
    let dir = std::env::var_os("CW_TRIAL")
        .expect("CW_TRIAL has to name the folder with the trial's files");
    PathBuf::from(dir).join(name)
}

pub fn sha(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}

pub fn hashed(path: PathBuf) -> (PathBuf, Hash) {
    let hash = sha(&std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
    (path, hash)
}

/// A new folder with a short path (fits within Linux `SUN_LEN` for Unix domain sockets).
pub struct Folder(pub PathBuf);
impl Folder {
    pub fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let base = std::env::temp_dir();
        let candidate = base.join(format!("cw-{pid}-{n}"));
        // Keep full socket path (`<dir>/socket`) comfortably below Linux `SUN_LEN` (108 bytes).
        let dir = if candidate.as_os_str().len() <= 90 {
            candidate
        } else {
            PathBuf::from(format!("/tmp/cw-{pid}-{n}"))
        };
        std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&dir)
            .unwrap();
        Self(dir)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Locates the `cw-jail` binary built in this workspace.
pub fn jail_bin() -> PathBuf {
    option_env!("CARGO_BIN_EXE_cw-jail")
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            let dir = exe.parent()?.parent()?;
            let p = dir.join("cw-jail");
            p.exists().then_some(p)
        })
        .unwrap_or_default()
}

/// Settings with the proved binaries and the mock chain's prices
pub fn config(cache: &Path) -> Config {
    let jail = jail_bin();
    let mut c = Config::new(
        hashed(trial("wasmc")),
        hashed(trial("host")),
        jail,
        cache.join("cache"),
    );
    c.prices = Prices::MOCK;
    c.first_iterator_id = 1;
    c.at_once_consensus = 6;
    c.at_once_query = 6;
    c
}

pub fn hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2));
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

pub fn pairs(text: &str) -> Map {
    if text == "-" {
        return Map::new();
    }
    text.split(',')
        .map(|e| e.split_once(':').unwrap())
        .map(|(k, v)| (hex(k), hex(v)))
        .collect()
}

/// The chain as cosmwasm-vm's mocks have it
#[derive(Clone, Default)]
pub struct Mock {
    pub storage: Map,
    pub answers: Map,
    /// How often it was asked for keys, ranges, queries and addresses
    pub asked: [usize; 4],
    pub seen: std::collections::BTreeSet<Vec<u8>>,
}

impl Chain for Mock {
    fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault> {
        self.asked[0] += 1;
        Ok(keys.iter().map(|k| self.storage.get(k).cloned()).collect())
    }
    fn range(
        &mut self,
        start: Option<&[u8]>,
        end: Option<&[u8]>,
        order: Order,
        limit: u32,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>, Fault> {
        self.asked[1] += 1;
        let bound = |b: Option<&[u8]>, f: fn(Vec<u8>) -> Bound<Vec<u8>>| {
            b.map_or(Bound::Unbounded, |b| f(b.to_vec()))
        };
        let all = self
            .storage
            .range((bound(start, Bound::Included), bound(end, Bound::Excluded)))
            .map(|(k, v)| (k.clone(), v.clone()));
        Ok(if order == Order::Up {
            all.take(limit as usize).collect()
        } else {
            all.rev().take(limit as usize).collect()
        })
    }
    fn query(&mut self, request: &[u8], _: u64, _: &Changes) -> Result<Answer, Fault> {
        self.asked[2] += 1;
        self.seen.insert(request.to_vec());
        let a = self
            .answers
            .get(request)
            .cloned()
            .ok_or(Fault::Client("the chain has no answer".into()))?;
        let gas = Gas {
            internal: 0,
            external: 100_000 + 100 * a.len() as u64,
        };
        Ok(Answer::Ok(a, gas))
    }
    fn address(&mut self, op: AddressOp, input: &[u8]) -> Result<AddressAnswer, Fault> {
        self.asked[3] += 1;
        Ok(mock_address(op, input))
    }
}

/// `MockApi` of cosmwasm-vm 2.3.7
pub fn mock_address(op: AddressOp, input: &[u8]) -> AddressAnswer {
    let gas = |internal| Gas {
        internal,
        external: 0,
    };
    let long = |b: &[u8]| match b.len() {
        1..=255 => None,
        _ => Some("Invalid canonical address length"),
    };
    let human = |b: &[u8]| {
        long(b).map_or_else(
            || {
                bech32::encode::<Bech32>(Hrp::parse("cosmwasm").unwrap(), b)
                    .map_err(|_| "Invalid data to be encoded to bech32")
            },
            Err,
        )
    };
    let canonical = |s: &str| {
        let h = CheckedHrpstring::new::<Bech32>(s).map_err(|_| "Error decoding bech32")?;
        if !h.hrp().as_bytes().eq_ignore_ascii_case(b"cosmwasm") {
            return Err("Wrong bech32 prefix");
        }
        let b: Vec<u8> = h.byte_iter().collect();
        long(&b).map_or(Ok(b), Err)
    };
    let (answer, gas) = match op {
        AddressOp::Humanize => (human(input).map(String::into_bytes), gas(560_000)),
        AddressOp::Canonicalize => (canonical(std::str::from_utf8(input).unwrap()), gas(700_000)),
        AddressOp::Validate => {
            let s = std::str::from_utf8(input).unwrap();
            match canonical(s) {
                Err(e) => (Err(e), gas(700_000)),
                Ok(b) => {
                    let r = human(&b).and_then(|h| {
                        if h == s {
                            Ok(Vec::new())
                        } else {
                            Err("Invalid input: address not normalized")
                        }
                    });
                    (r, gas(1_260_000))
                }
            }
        }
    };
    match answer {
        Ok(b) => AddressAnswer::Ok(b, gas),
        Err(e) => AddressAnswer::Text(e.as_bytes().to_vec(), gas),
    }
}

/// A call as `harness` recorded it in cosmwasm-vm 2.3.7
#[derive(Clone)]
pub struct Call {
    pub name: String,
    pub code: Hash,
    pub entry: Entry,
    pub args: Vec<Vec<u8>>,
    pub before: Map,
    pub after: Map,
    /// The reply, or nothing if it failed
    pub reply: Option<Vec<u8>>,
    pub chain: Map,
    pub internal: u64,
    pub external: u64,
}

pub fn entry(name: &str) -> Entry {
    Entry::ALL.into_iter().find(|e| e.name() == name).unwrap()
}

/// The calls of FOLDER/seq.txt, and their contracts by hash
pub fn recorded(folder: &Path) -> (Vec<Call>, BTreeMap<Hash, Vec<u8>>) {
    let mut codes = BTreeMap::new();
    let mut names: BTreeMap<String, Hash> = BTreeMap::new();
    let text = std::fs::read_to_string(folder.join("seq.txt")).unwrap();
    let calls = text
        .lines()
        .map(|line| {
            let f: Vec<&str> = line.split(' ').collect();
            let code = *names.entry(f[0].into()).or_insert_with(|| {
                let wasm = std::fs::read(folder.join(format!("contracts/{}.wasm", f[0]))).unwrap();
                let hash = sha(&wasm);
                codes.insert(hash, wasm);
                hash
            });
            Call {
                name: format!("{} {} {}", f[0], f[1], f[2]),
                code,
                entry: entry(f[2]),
                args: f[3].split(',').map(hex).collect(),
                before: pairs(f[4]),
                after: pairs(f[5]),
                reply: (f[6] != "error").then(|| hex(f[6])),
                chain: pairs(f[7]),
                internal: f[8].parse().unwrap(),
                external: f[9].parse().unwrap(),
            }
        })
        .collect();
    (calls, codes)
}

pub const GAS: u64 = 1 << 62;

impl Call {
    pub fn job(&self, gas_limit: u64) -> Job {
        Job::new(self.code, self.entry, self.args.clone(), gas_limit, 0)
    }
    pub fn chain(&self) -> Mock {
        Mock {
            storage: self.before.clone(),
            answers: self.chain.clone(),
            ..Mock::default()
        }
    }
    /// Whether only the entries of iterators make the gas of the chain more than recorded. `free` is an engine where they cost nothing.
    pub fn split(&self, outcome: &Outcome, free: &Engine) -> bool {
        let gas = |o: &Outcome| match o {
            Outcome::Ok { gas, .. } | Outcome::Failed { gas, .. } => {
                (gas.used_externally, gas.used_internally)
            }
        };
        let (with, without) = (
            gas(outcome),
            gas(&free.run(&self.job(GAS), &mut self.chain()).unwrap()),
        );
        // The entries' price is in the first run's external gas, and in the recorded internal gas.
        let entries = with.0.saturating_sub(without.0);
        entries > 0 && without == (self.external, self.internal - entries) && with.1 == without.1
    }
    /// What isn't as recorded
    pub fn differs(&self, outcome: &Outcome, chain: &Mock) -> Vec<&'static str> {
        let mut out = Vec::new();
        let gas = match (outcome, &self.reply) {
            (
                Outcome::Ok {
                    reply,
                    changes,
                    gas,
                    ..
                },
                Some(want),
            ) => {
                if reply != want {
                    out.push("reply");
                }
                if applied(&self.before, changes) != self.after {
                    out.push("storage");
                }
                gas
            }
            (
                Outcome::Failed {
                    error: RunError::Refused(_) | RunError::Aborted(_),
                    gas,
                    ..
                },
                None,
            ) => gas,
            (Outcome::Ok { gas, .. } | Outcome::Failed { gas, .. }, _) => {
                out.push("ending");
                gas
            }
        };
        if gas.used_internally + gas.used_externally != self.internal + self.external {
            out.push("gas");
        }
        // The mock storage counts an entry of an iterator as work of cosmwasm-vm itself, and wasmd as work of the chain. The launcher does as
        // wasmd, so a call that has such entries differs here. `split` checks these.
        if gas.used_externally != self.external {
            out.push("split");
        }
        if !chain.seen.iter().eq(self.chain.keys()) {
            out.push("requests");
        }
        out
    }
}

pub fn applied(before: &Map, changes: &Changes) -> Map {
    let mut all = before.clone();
    for (k, v) in changes {
        match v {
            Some(v) => all.insert(k.clone(), v.clone()),
            None => all.remove(k),
        };
    }
    all
}

/// Does this for all items with six threads, and gives what they found, in order.
pub fn in_parallel<T: Sync, R: Send>(items: &[T], one: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let mut all: Vec<(usize, R)> = std::thread::scope(|s| {
        let each: Vec<_> = (0..6)
            .map(|_| {
                s.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(x) = items.get(i) else { return mine };
                        mine.push((i, one(x)));
                    }
                })
            })
            .collect();
        each.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, r)| r).collect()
}

/// How the proved interpreter ends the same message, from the whole storage: the line after `module: ok`, the gas that is left, and the storage
pub fn interpret(wasm: &[u8], job: &Job, storage: &Map, answers: &Map) -> (String, u64, Map) {
    fn sized(o: &mut Vec<u8>, b: &[u8]) {
        o.extend((b.len() as u32).to_le_bytes());
        o.extend(b);
    }
    fn table(o: &mut Vec<u8>, m: &Map) {
        o.extend((m.len() as u32).to_le_bytes());
        for (k, v) in m {
            sized(o, k);
            sized(o, v);
        }
    }
    let mut o = b"WJOB".to_vec();
    sized(&mut o, wasm);
    sized(&mut o, b"");
    o.extend(512u32.to_le_bytes());
    o.push(4 | 16 | 32 | if job.entry == Entry::Query { 8 } else { 0 });
    o.extend(0u64.to_le_bytes());
    table(&mut o, storage);
    sized(&mut o, b"cosmwasm");
    table(&mut o, answers);
    for p in [0u64, 1, 0, 0, 1, 1, 0, 1, 11, 0, 1, 1, 37, 700_000, 560_000] {
        o.extend(p.to_le_bytes());
    }
    table(
        &mut o,
        &answers
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    (100_000 + 100 * v.len() as u64).to_le_bytes().to_vec(),
                )
            })
            .collect(),
    );
    o.extend(2u32.to_le_bytes());
    o.push(4);
    sized(&mut o, job.entry.name().as_bytes());
    o.extend((job.args.len() as u32).to_le_bytes());
    for a in &job.args {
        sized(&mut o, a);
    }
    o.extend((1u64 << 62).to_le_bytes());
    o.extend(job.gas_limit.to_le_bytes());
    o.push(3);
    let mut p = Command::new(trial("interpreter"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    p.stdin.take().unwrap().write_all(&o).unwrap();
    let out = String::from_utf8(p.wait_with_output().unwrap().stdout).unwrap();
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some("module: ok"));
    let end = lines.next().unwrap().to_string();
    let gas = lines
        .next()
        .and_then(|l| l.strip_prefix("gas "))
        .map_or(job.gas_limit, |n| n.parse().unwrap());
    let after = lines
        .filter_map(|l| l.strip_prefix("entry "))
        .map(|l| l.split_once(' ').unwrap())
        .map(|(k, v)| (hex(k), hex(v)))
        .collect();
    (end, gas, after)
}
