//! The operator's settings. A client can't change them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::parts::{Admission, Signatures};
use crate::{Fault, Hash, Prices};

/// Execution backend mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BackendMode {
    /// Persistent pool of `cw-jail`-sandboxed proved `wasm-engine` workers (default).
    #[default]
    Inside = 0,
    /// Zero-FFI two-process mode: proved `wasmc` + proved `host` inside `cw-jail` with lazy per-entry compilation.
    TwoProcess = 1,
}

impl BackendMode {
    /// Parses a mode string from configuration files.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "inside" => Some(Self::Inside),
            "two_process" | "two-process" => Some(Self::TwoProcess),
            _ => None,
        }
    }
}

/// The operator's settings
#[derive(Clone)]
pub struct Config {
    /// Execution backend mode (`Inside` default, or `TwoProcess`).
    pub backend: BackendMode,
    /// The proved single-process engine (`wasm-engine`), and its SHA-256 (required in [`BackendMode::Inside`]).
    pub wasm_engine: Option<(PathBuf, Hash)>,
    /// The proved compiler (`wasmc`), and its SHA-256 (required in [`BackendMode::TwoProcess`]).
    pub wasmc: Option<(PathBuf, Hash)>,
    /// The proved host (`host`), and its SHA-256 (required in [`BackendMode::TwoProcess`]).
    pub host: Option<(PathBuf, Hash)>,
    /// This workspace's `cw-jail` binary.
    pub jail: PathBuf,
    /// Where the code and compiled programs are kept. Only this user may see it.
    pub cache: PathBuf,
    /// Enable Linux `seccomp-bpf` filtering inside `cw-jail` (default `true`).
    pub seccomp: bool,
    /// Bech32 address prefix used by `wasm-engine` in [`BackendMode::Inside`].
    pub address_prefix: String,
    /// What the storage costs, before the prefix of a job is counted in
    pub prices: Prices,
    /// The most pages of a contract's memory. It has to be 512, as `wasmc` puts that number into every program and nothing else limits it.
    pub max_pages: u32,
    /// The number of a run's first iterator: 0 as in wasmvm, or 1 as in cosmwasm-vm's mock
    pub first_iterator_id: u32,
    /// The most iterators in a run. wasmvm has 32,768.
    pub max_iterators: u32,
    /// How long one run may compute. A message may need several runs. The time of the chain's answers doesn't count.
    pub run_time: Duration,
    /// How long `wasmc` may take for one program
    pub compile_time: Duration,
    /// The memory that a program, a host/engine and `wasmc` may use, in bytes
    pub memory: (u64, u64, u64),
    /// How many consensus messages (and `store` calls) may compute at once.
    pub at_once_consensus: usize,
    /// How many RPC / simulated queries may compute at once (isolated from consensus).
    pub at_once_query: usize,
    /// How long a message may wait for its turn
    pub wait: Duration,
    /// How many hosts (or persistent `wasm-engine` workers) wait for work
    pub idle_hosts: usize,
    /// How many programs wait for work, two for each contract and entry point that ran last
    pub idle_programs: usize,
    /// Give the host the whole module, and not one that has only its entry points. That takes some milliseconds more for each run.
    pub whole_module: bool,
    /// Compile only requested entry points on demand in [`BackendMode::TwoProcess`] (default `true`).
    pub lazy_compile: bool,
    /// Admission limits included in the engine hash when configured.
    pub admission_limits: Option<cw_admission::Limits>,
    /// The signature functions. Without them, a contract that calls one gives a fault.
    pub signatures: Option<Arc<dyn Signatures>>,
    /// The checks of new code. Without them only [`crate::Engine::store`] with `checked: false` works.
    pub admission: Option<Arc<dyn Admission>>,
}

impl Config {
    /// Two-process settings as in wasmd (`wasmc` + `host`).
    pub fn new(
        wasmc: (PathBuf, Hash),
        host: (PathBuf, Hash),
        jail: PathBuf,
        cache: PathBuf,
    ) -> Self {
        Self::base(
            BackendMode::TwoProcess,
            None,
            Some(wasmc),
            Some(host),
            jail,
            cache,
        )
    }

    /// Single-process settings using proved `wasm-engine` workers inside `cw-jail`.
    pub fn inside(wasm_engine: (PathBuf, Hash), jail: PathBuf, cache: PathBuf) -> Self {
        Self::base(
            BackendMode::Inside,
            Some(wasm_engine),
            None,
            None,
            jail,
            cache,
        )
    }

    fn base(
        backend: BackendMode,
        wasm_engine: Option<(PathBuf, Hash)>,
        wasmc: Option<(PathBuf, Hash)>,
        host: Option<(PathBuf, Hash)>,
        jail: PathBuf,
        cache: PathBuf,
    ) -> Self {
        Self {
            backend,
            wasm_engine,
            wasmc,
            host,
            jail,
            cache,
            seccomp: true,
            address_prefix: "cosmwasm".into(),
            prices: Prices::WASMD,
            max_pages: 512,
            first_iterator_id: 0,
            max_iterators: 32_768,
            run_time: Duration::from_secs(60),
            compile_time: Duration::from_secs(120),
            memory: (512 << 20, 4 << 30, 8 << 30),
            at_once_consensus: 4,
            at_once_query: 4,
            wait: Duration::from_secs(60),
            idle_hosts: 2,
            idle_programs: 16,
            whole_module: false,
            lazy_compile: true,
            admission_limits: None,
            signatures: None,
            admission: None,
        }
    }

    /// Reads settings from lines `name = value`. `#` begins a comment.
    ///
    /// `jail` and `cache` are always required. `BackendMode::Inside` (default) requires
    /// `wasm_engine` and `wasm_engine_sha256`; `BackendMode::TwoProcess` requires `wasmc`,
    /// `wasmc_sha256`, `host`, and `host_sha256`.
    pub fn read(path: &Path) -> Result<Config, Fault> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    fn parse(text: &str) -> Result<Config, Fault> {
        let bad = |what: &str| Fault::Io(format!("settings: {what}"));
        let mut all = BTreeMap::new();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let (name, value) = line.split_once('=').ok_or_else(|| bad(line))?;
            if all
                .insert(name.trim().to_string(), value.trim().to_string())
                .is_some()
            {
                return Err(bad(&format!("{} is there twice", name.trim())));
            }
        }
        let sha = |text: String| {
            from_hex(&text)
                .and_then(|b| Hash::try_from(b).ok())
                .ok_or_else(|| bad("a SHA-256 has 64 hexadecimal digits"))
        };
        let backend = match all.remove("mode") {
            Some(m) => BackendMode::parse(&m).ok_or_else(|| bad(&format!("mode = {m}")))?,
            None => BackendMode::default(),
        };
        let opt_pair = |all: &mut BTreeMap<String, String>,
                        path_key: &str,
                        hash_key: &str|
         -> Result<Option<(PathBuf, Hash)>, Fault> {
            match (all.remove(path_key), all.remove(hash_key)) {
                (Some(p), Some(h)) => Ok(Some((p.into(), sha(h)?))),
                (None, None) => Ok(None),
                (Some(_), None) => Err(bad(&format!("{hash_key} is missing"))),
                (None, Some(_)) => Err(bad(&format!("{path_key} is missing"))),
            }
        };
        let wasm_engine = opt_pair(&mut all, "wasm_engine", "wasm_engine_sha256")?;
        let wasmc = opt_pair(&mut all, "wasmc", "wasmc_sha256")?;
        let host = opt_pair(&mut all, "host", "host_sha256")?;
        let jail: PathBuf = all
            .remove("jail")
            .ok_or_else(|| bad("jail is missing"))?
            .into();
        let cache: PathBuf = all
            .remove("cache")
            .ok_or_else(|| bad("cache is missing"))?
            .into();
        let mut c = Self::base(backend, wasm_engine, wasmc, host, jail, cache);
        for (name, value) in &all {
            let wrong = || bad(&format!("{name} = {value}"));
            let n = || value.parse::<u64>().map_err(|_| wrong());
            let small = || value.parse::<u32>().map_err(|_| wrong());
            let count = || value.parse::<usize>().map_err(|_| wrong());
            let flag = || match value.as_str() {
                "1" | "true" => Ok(true),
                "0" | "false" => Ok(false),
                _ => Err(wrong()),
            };
            let p = &mut c.prices;
            match name.as_str() {
                "max_pages" => c.max_pages = small()?,
                "first_iterator_id" => c.first_iterator_id = small()?,
                "max_iterators" => c.max_iterators = small()?,
                "run_time" => c.run_time = Duration::from_secs(n()?),
                "compile_time" => c.compile_time = Duration::from_secs(n()?),
                "program_memory" => c.memory.0 = n()?,
                "host_memory" => c.memory.1 = n()?,
                "wasmc_memory" => c.memory.2 = n()?,
                "at_once" => c.at_once_consensus = count()?,
                "at_once_consensus" => c.at_once_consensus = count()?,
                "at_once_query" => c.at_once_query = count()?,
                "wait" => c.wait = Duration::from_secs(n()?),
                "idle_hosts" => c.idle_hosts = count()?,
                "idle_programs" => c.idle_programs = count()?,
                "whole_module" => c.whole_module = flag()?,
                "lazy_compile" => c.lazy_compile = flag()?,
                "seccomp" => c.seccomp = flag()?,
                "address_prefix" => c.address_prefix = value.clone(),
                "price.read_flat" => p.read_flat = n()?,
                "price.read_key" => p.read_key = n()?,
                "price.read_value" => p.read_value = n()?,
                "price.write_flat" => p.write_flat = n()?,
                "price.write_key" => p.write_key = n()?,
                "price.write_value" => p.write_value = n()?,
                "price.remove_flat" => p.remove_flat = n()?,
                "price.remove_key" => p.remove_key = n()?,
                "price.scan" => p.scan = n()?,
                "price.next_flat" => p.next_flat = n()?,
                "price.next_key" => p.next_key = n()?,
                "price.next_value" => p.next_value = n()?,
                "price.end" => p.end = n()?,
                "price.scan_first_flat" => p.scan_first_flat = n()?,
                "price.scan_first_key" => p.scan_first_key = n()?,
                "price.scan_first_value" => p.scan_first_value = n()?,
                "no_empty_key" => p.no_empty_key = flag()?,
                "legacy_ed25519_batch" => p.legacy_ed25519_batch = flag()?,
                _ => return Err(bad(&format!("{name} is unknown"))),
            }
        }
        Ok(c)
    }

    pub(crate) fn check(&self) -> Result<(), Fault> {
        let bad = |what: &str| Err(Fault::Io(format!("settings: {what}")));
        match self.backend {
            BackendMode::Inside => {
                if self.wasm_engine.is_none() {
                    return bad("wasm_engine is required for BackendMode::Inside");
                }
            }
            BackendMode::TwoProcess => {
                if self.wasmc.is_none() || self.host.is_none() {
                    return bad("wasmc and host are required for BackendMode::TwoProcess");
                }
            }
        }
        if self.max_pages != 512 {
            return bad("max_pages has to be 512, as each program allows itself so many");
        }
        if self.max_iterators > 65_536 {
            return bad("the host takes at most 65,536 iterators");
        }
        if self.at_once_consensus == 0
            || self.at_once_query == 0
            || self.run_time.is_zero()
            || self.compile_time.is_zero()
        {
            return bad("at_once_consensus, at_once_query, run_time and compile_time can't be 0");
        }
        Ok(())
    }
}

/// The bytes that this hexadecimal text stands for
pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| (c as char).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    rest.is_empty().then(|| {
        pairs
            .iter()
            .map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?))
            .collect()
    })?
}

pub(crate) fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(2 * bytes.len());
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAST_TWO: &str = "mode = two_process\nwasmc = /a\nwasmc_sha256 = 00000000000000000000000000000000000000000000000000000000000000ff\nhost=/b # the host\n\
        host_sha256 = 0000000000000000000000000000000000000000000000000000000000000001\njail = /c\ncache = /d\n";

    const LEAST_INSIDE: &str = "wasm_engine = /e\nwasm_engine_sha256 = 00000000000000000000000000000000000000000000000000000000000000aa\njail = /c\ncache = /d\n";

    #[test]
    fn settings() {
        let c = Config::parse(&format!(
            "{LEAST_TWO}at_once = 9\nat_once_query = 3\nprice.end = 7\nlegacy_ed25519_batch = 1\n"
        ))
        .ok();
        assert_eq!(
            c.as_ref().map(|c| (
                c.backend,
                c.wasmc.as_ref().map(|w| w.1[31]),
                c.host.as_ref().map(|h| h.0.clone()),
                c.at_once_consensus,
                c.at_once_query,
                c.prices.end,
                c.prices.legacy_ed25519_batch,
                c.seccomp,
                c.lazy_compile,
            )),
            Some((
                BackendMode::TwoProcess,
                Some(255),
                Some("/b".into()),
                9,
                3,
                7,
                true,
                true,
                true,
            ))
        );
        let inside = Config::parse(LEAST_INSIDE).ok();
        assert_eq!(inside.as_ref().map(|c| c.backend), Some(BackendMode::Inside));
        assert!(inside.as_ref().is_some_and(|c| c.check().is_ok()));
        for more in [
            "at_once = x",
            "nonsense = 1",
            "at_once",
            "jail = /e",
            "wasmc_sha256 = 00",
        ] {
            assert!(
                Config::parse(&format!("{LEAST_TWO}{more}")).is_err(),
                "{more}"
            );
        }
        assert!(Config::parse("wasmc = /a").is_err());
        assert!(c.is_some_and(|c| {
            c.check().is_ok()
                && Config {
                    max_pages: 256,
                    ..c
                }
                .check()
                .is_err()
        }));
    }
}
