//! Code by its hash, and the programs that `wasmc` made of it.

use std::collections::HashMap;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::config::to_hex;
use crate::module::{self, Facts};
use crate::parts::{COMPILE, ENGINE, Refusal};
use crate::process::{Bounds, Role, Starter, lock};
use crate::{BackendMode, Config, Fault, Hash, StoreError};

pub(crate) fn sha(parts: &[&[u8]]) -> Hash {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p);
    }
    h.finalize().into()
}

/// Computes the complete `engine_hash` covering every consensus-affecting setting and binary hash.
///
/// Includes: `BackendMode`, binary hashes (`wasmc`, `host`, `wasm_engine` when configured),
/// `shim_version`, `max_pages`, `first_iterator_id`, `max_iterators`, all `Prices` fields,
/// `no_empty_key`, `legacy_ed25519_batch`, `address_prefix`, and `admission_limits`
/// (`max_size`, `max_function_locals`, `max_total_function_locals`, `capabilities`, etc.).
pub(crate) fn compute_engine_hash(config: &Config, shim_version: u32) -> Hash {
    let mut h = Sha256::new();
    h.update(b"cw-engine-2\0");
    h.update([config.backend as u8]);
    let opt_hash = |h: &mut Sha256, pair: &Option<(PathBuf, Hash)>| match pair {
        Some((_, digest)) => {
            h.update([1u8]);
            h.update(digest);
        }
        None => h.update([0u8]),
    };
    opt_hash(&mut h, &config.wasmc);
    opt_hash(&mut h, &config.host);
    opt_hash(&mut h, &config.wasm_engine);
    h.update(shim_version.to_le_bytes());
    h.update(config.max_pages.to_le_bytes());
    h.update(config.first_iterator_id.to_le_bytes());
    h.update(config.max_iterators.to_le_bytes());
    let p = &config.prices;
    for x in [
        p.read_flat,
        p.read_key,
        p.read_value,
        p.write_flat,
        p.write_key,
        p.write_value,
        p.remove_flat,
        p.remove_key,
        p.scan,
        p.next_flat,
        p.next_key,
        p.next_value,
        p.end,
        p.scan_first_flat,
        p.scan_first_key,
        p.scan_first_value,
    ] {
        h.update(x.to_le_bytes());
    }
    h.update([u8::from(p.no_empty_key), u8::from(p.legacy_ed25519_batch)]);
    let prefix = config.address_prefix.as_bytes();
    h.update((prefix.len() as u32).to_le_bytes());
    h.update(prefix);
    match &config.admission_limits {
        None => h.update([0u8]),
        Some(l) => {
            h.update([1u8]);
            match l.max_size {
                Some(n) => {
                    h.update([1u8]);
                    h.update((n as u64).to_le_bytes());
                }
                None => h.update([0u8]),
            }
            h.update(l.max_table_elements.to_le_bytes());
            h.update(l.max_initial_memory_pages.to_le_bytes());
            h.update((l.max_imports as u64).to_le_bytes());
            h.update((l.max_functions as u64).to_le_bytes());
            h.update((l.max_function_params as u64).to_le_bytes());
            h.update((l.max_total_function_params as u64).to_le_bytes());
            h.update((l.max_function_results as u64).to_le_bytes());
            match l.max_function_locals {
                Some(n) => {
                    h.update([1u8]);
                    h.update(n.to_le_bytes());
                }
                None => h.update([0u8]),
            }
            match l.max_total_function_locals {
                Some(n) => {
                    h.update([1u8]);
                    h.update(n.to_le_bytes());
                }
                None => h.update([0u8]),
            }
            // `capabilities` is a `BTreeSet`, so iteration order is deterministic.
            h.update((l.capabilities.len() as u32).to_le_bytes());
            for cap in &l.capabilities {
                let b = cap.as_bytes();
                h.update((b.len() as u32).to_le_bytes());
                h.update(b);
            }
        }
    }
    h.finalize().into()
}

fn io(what: &Path) -> impl Fn(std::io::Error) -> Fault {
    let what = what.display().to_string();
    move |e| Fault::Io(format!("{what}: {e}"))
}

fn private_dir(path: &Path) -> Result<(), Fault> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(io(path))
}

/// Writes a file so that it is there whole or not at all.
fn write_whole(path: &Path, parts: &[&[u8]], mode: u32) -> Result<(), Fault> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("/"));
    let temporary = dir.join(format!(
        ".new-{}-{}",
        std::process::id(),
        NUMBER.fetch_add(1, Ordering::Relaxed)
    ));
    let done = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)?;
        for p in parts {
            f.write_all(p)?;
        }
        f.sync_all()?;
        drop(f);
        fs::rename(&temporary, path)?;
        File::open(dir)?.sync_all()
    })();
    if done.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    done.map_err(io(path))
}

pub(crate) struct Code {
    pub wasm: Arc<[u8]>,
    pub facts: Facts,
    /// The module for the host's job
    pub module: Arc<[u8]>,
}

pub(crate) struct Cache {
    dir: PathBuf,
    /// Private copies of what runs, for this process only
    live: PathBuf,
    programs: PathBuf,
    pub engine: Hash,
    wasmc_hash: Hash,
    wasmc_bounds: Bounds,
    shim_version: u32,
    config: Config,
    codes: Mutex<HashMap<Hash, Arc<Code>>>,
    /// The folder of each program that is ready to run. Whoever holds the inner lock is making it.
    ready: Mutex<HashMap<Hash, Arc<Mutex<Option<PathBuf>>>>>,
}

impl Cache {
    /// Opens the cache and installs the active backend binaries.
    ///
    /// Returns `(cache, host_or_engine_dir)`.
    pub fn open(config: &Config) -> Result<(Self, PathBuf), Fault> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let binary = |(path, want): &(PathBuf, Hash)| {
            let bytes = fs::read(path).map_err(io(path))?;
            if sha(&[&bytes]) == *want {
                Ok(bytes)
            } else {
                Err(Fault::Io(format!(
                    "{} isn't the file that the settings name",
                    path.display()
                )))
            }
        };
        let shim_version = config.admission.as_ref().map_or(0, |a| a.shim_version());
        let engine = compute_engine_hash(config, shim_version);
        let dir = config.cache.clone();
        private_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).map_err(io(&dir))?;
        // What launchers that are gone have left
        let all = dir.join("live");
        private_dir(&all)?;
        for old in fs::read_dir(&all).map_err(io(&all))?.flatten() {
            let name = old.file_name();
            let id = name
                .to_str()
                .and_then(|n| n.split('-').next())
                .unwrap_or_default();
            if !Path::new("/proc").join(id).exists() {
                let _ = fs::remove_dir_all(old.path());
            }
        }
        let live = all.join(format!(
            "{}-{}",
            std::process::id(),
            NUMBER.fetch_add(1, Ordering::Relaxed)
        ));
        let programs = dir.join("program").join(to_hex(&engine));
        for d in [&live, &programs, &dir.join("code")] {
            private_dir(d)?;
        }
        let wasmc_hash = config.wasmc.as_ref().map_or([0u8; 32], |(_, h)| *h);
        let it = Self {
            dir,
            live,
            programs,
            engine,
            wasmc_hash,
            shim_version,
            codes: Mutex::default(),
            ready: Mutex::default(),
            wasmc_bounds: Bounds {
                cpu_seconds: config.compile_time.as_secs() + 1,
                memory: config.memory.2,
            },
            config: config.clone(),
        };
        let primary_dir = match config.backend {
            BackendMode::Inside => {
                let pair = config.wasm_engine.as_ref().ok_or_else(|| {
                    Fault::Io("settings: wasm_engine is required for BackendMode::Inside".into())
                })?;
                let bytes = binary(pair)?;
                it.install("engine", &bytes)?
            }
            BackendMode::TwoProcess => {
                let wasmc_pair = config.wasmc.as_ref().ok_or_else(|| {
                    Fault::Io("settings: wasmc is required for BackendMode::TwoProcess".into())
                })?;
                let host_pair = config.host.as_ref().ok_or_else(|| {
                    Fault::Io("settings: host is required for BackendMode::TwoProcess".into())
                })?;
                let wasmc = binary(wasmc_pair)?;
                let host = binary(host_pair)?;
                it.install("wasmc", &wasmc)?;
                it.install("host", &host)?
            }
        };
        Ok((it, primary_dir))
    }

    /// Puts a program into a folder of its own, which will be its root.
    fn install(&self, name: &str, program: &[u8]) -> Result<PathBuf, Fault> {
        let dir = self.live.join(name);
        private_dir(&dir)?;
        let path = dir.join("run");
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o700)
            .open(&path)
            .map_err(io(&path))?;
        f.write_all(program).map_err(io(&path))?;
        Ok(dir)
    }

    fn code_path(&self, code: &Hash) -> PathBuf {
        self.dir.join("code").join(format!("{}.wasm", to_hex(code)))
    }

    fn wasm(&self, code: &Hash) -> Result<Vec<u8>, Fault> {
        let path = self.code_path(code);
        let wasm = match fs::read(&path) {
            Ok(w) => w,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Fault::UnknownCode),
            Err(e) => return Err(io(&path)(e)),
        };
        if sha(&[&wasm]) == *code {
            Ok(wasm)
        } else {
            Err(Fault::Io(format!(
                "{} is damaged: store the code again",
                path.display()
            )))
        }
    }

    fn keep(&self, code: Hash, wasm: &[u8], facts: Facts) -> Result<Arc<Code>, Refusal> {
        let Some(stub) = &facts.stub else {
            return Err(Refusal {
                reason: ENGINE,
                text: "`allocate` or `deallocate` is missing or has another type".into(),
            });
        };
        let module = if self.config.whole_module {
            wasm.into()
        } else {
            stub.as_slice().into()
        };
        let it = Arc::new(Code {
            wasm: wasm.into(),
            facts,
            module,
        });
        lock(&self.codes).insert(code, it.clone());
        Ok(it)
    }

    pub fn code(&self, code: &Hash) -> Result<Arc<Code>, Fault> {
        if let Some(it) = lock(&self.codes).get(code) {
            return Ok(it.clone());
        }
        let wasm = self.wasm(code)?;
        let facts = module::read(&wasm).map_err(Fault::Broken)?;
        self.keep(*code, &wasm, facts)
            .map_err(|r| Fault::Broken(r.text))
    }

    /// Validates and stores the code. In `TwoProcess` mode with `lazy_compile == true` (default),
    /// entry points are compiled lazily on first invocation instead of eagerly on `StoreCode`.
    pub fn store(&self, wasm: &[u8], starter: &Starter) -> Result<(), StoreError> {
        let code = sha(&[wasm]);
        let facts = module::read(wasm).map_err(|text| {
            StoreError::Refused(Refusal {
                reason: ENGINE,
                text,
            })
        })?;
        if let Some((entry, _)) = facts.entries.iter().find(|(_, args)| args.is_none()) {
            return Err(StoreError::Refused(Refusal {
                reason: ENGINE,
                text: format!("`{}` has a type that no entry point has", entry.name()),
            }));
        }
        if self.config.backend == BackendMode::TwoProcess {
            if !self.config.lazy_compile {
                let mut offers: Vec<_> = facts.entries.keys().map(|e| e.name()).collect();
                if offers.is_empty() {
                    offers.push(facts.some_offer());
                }
                // A contract whose message 12 can mean several functions may need the shim, and has to be refused here if that can't be compiled.
                let shimmed = facts.twelves.len() > 1 && self.config.admission.is_some();
                for offer in offers {
                    self.program_of(&code, offer, false, starter, Some(wasm))?;
                    if shimmed {
                        self.program_of(&code, offer, true, starter, Some(wasm))?;
                    }
                }
            }
            // The proved host has the last word on whether it can read the module.
            self.host_reads(wasm, starter)?;
        }
        let path = self.code_path(&code);
        if !fs::read(&path).is_ok_and(|old| old == wasm) {
            write_whole(&path, &[wasm], 0o600)?;
        }
        self.keep(code, wasm, facts).map_err(StoreError::Refused)?;
        Ok(())
    }

    fn host_reads(&self, wasm: &[u8], starter: &Starter) -> Result<(), StoreError> {
        let bounds = Bounds {
            cpu_seconds: self.config.run_time.as_secs() + 1,
            memory: self.config.memory.1,
        };
        let (said, status) = starter.tool(
            &self.live.join("host"),
            Role::Host,
            bounds,
            &crate::job::empty(wasm),
            self.config.run_time,
        )?;
        match (status, said.as_slice()) {
            (0, b"module: ok\n") => Ok(()),
            (0, said) => Err(StoreError::Refused(Refusal {
                reason: ENGINE,
                text: String::from_utf8_lossy(said).trim_end().to_string(),
            })),
            _ => Err(Fault::Broken(format!("the host ended with status {status}")).into()),
        }
    }

    /// The folder of the program for this entry point, compiled if it isn't there.
    pub fn program(
        &self,
        code: &Hash,
        offer: &str,
        shimmed: bool,
        starter: &Starter,
    ) -> Result<PathBuf, Fault> {
        self.program_of(code, offer, shimmed, starter, None)
            .map_err(|e| match e {
                StoreError::Fault(f) => f,
                StoreError::Refused(r) => Fault::Broken(r.text),
            })
    }

    fn program_of(
        &self,
        code: &Hash,
        offer: &str,
        shimmed: bool,
        starter: &Starter,
        wasm: Option<&[u8]>,
    ) -> Result<PathBuf, StoreError> {
        let version = if shimmed { self.shim_version } else { 0 };
        let mut key: Vec<u8> = b"cw-program-1\0".to_vec();
        key.extend_from_slice(&self.wasmc_hash);
        key.extend_from_slice(code);
        key.push(u8::from(shimmed));
        key.extend_from_slice(&version.to_le_bytes());
        key.extend_from_slice(&self.config.max_pages.to_le_bytes());
        key.extend_from_slice(&3u32.to_le_bytes());
        for offer in ["allocate", offer, "deallocate"] {
            key.extend_from_slice(&(offer.len() as u32).to_le_bytes());
            key.extend_from_slice(offer.as_bytes());
        }
        let key = sha(&[&key]);
        let slot = lock(&self.ready).entry(key).or_default().clone();
        let mut slot = lock(&slot);
        if let Some(dir) = &*slot {
            return Ok(dir.clone());
        }
        let name = to_hex(&key);
        let path = self.programs.join(&name);
        // The first 32 bytes are the hash of the name and the rest, so that a file under another's name is found out too. A file that is
        // damaged is made again.
        let kept = fs::read(&path).ok().and_then(|file| {
            let (hash, program) = file.split_first_chunk::<32>()?;
            (sha(&[&key, program]) == *hash).then(|| program.to_vec())
        });
        let program = match kept {
            Some(p) => p,
            None => {
                let read;
                let wasm = match wasm {
                    Some(w) => w,
                    None => {
                        read = self.wasm(code)?;
                        &read
                    }
                };
                let other;
                let wasm = match (&self.config.admission, shimmed) {
                    (_, false) => wasm,
                    (None, true) => {
                        return Err(Fault::Broken("this launcher has no shim".into()).into());
                    }
                    (Some(a), true) => {
                        other = a.shim(wasm).map_err(StoreError::Refused)?;
                        other.as_deref().unwrap_or(wasm)
                    }
                };
                let program = self.compile(wasm, offer, starter)?;
                write_whole(&path, &[&sha(&[&key, &program]), &program], 0o600)?;
                program
            }
        };
        let dir = self.install(&name, &program)?;
        *slot = Some(dir.clone());
        Ok(dir)
    }

    fn compile(&self, wasm: &[u8], offer: &str, starter: &Starter) -> Result<Vec<u8>, StoreError> {
        let mut input = offer.as_bytes().to_vec();
        input.push(b'\n');
        input.extend_from_slice(wasm);
        let (program, status) = starter.tool(
            &self.live.join("wasmc"),
            Role::Wasmc,
            self.wasmc_bounds,
            &input,
            self.config.compile_time,
        )?;
        match status {
            0 if program.starts_with(b"\x7fELF") => Ok(program),
            1 => Err(StoreError::Refused(Refusal {
                reason: COMPILE,
                text: format!("wasmc can't compile it for `{offer}`"),
            })),
            _ => Err(Fault::Broken(format!("wasmc ended with status {status}")).into()),
        }
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.live);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_config() -> Config {
        Config::new(
            ("wasmc".into(), [1u8; 32]),
            ("host".into(), [2u8; 32]),
            "cw-jail".into(),
            "cache".into(),
        )
    }

    #[test]
    fn engine_hash_covers_all_consensus_settings() {
        let base = base_config();
        let h0 = compute_engine_hash(&base, 0);
        assert_eq!(h0, compute_engine_hash(&base, 0));

        // Prices (TestReviewPrices)
        let mut c = base.clone();
        c.prices.write_flat += 1;
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // no_empty_key
        let mut c = base.clone();
        c.prices.no_empty_key = !c.prices.no_empty_key;
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // legacy_ed25519_batch
        let mut c = base.clone();
        c.prices.legacy_ed25519_batch = true;
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // first_iterator_id
        let mut c = base.clone();
        c.first_iterator_id = 1;
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // max_pages
        let mut c = base.clone();
        c.max_pages = 256;
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // BackendMode
        let mut c = base.clone();
        c.backend = BackendMode::Inside;
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // wasm_engine hash
        let mut c = base.clone();
        c.wasm_engine = Some(("engine".into(), [9u8; 32]));
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // wasmc hash
        let mut c = base.clone();
        c.wasmc = Some(("wasmc".into(), [8u8; 32]));
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // host hash
        let mut c = base.clone();
        c.host = Some(("host".into(), [7u8; 32]));
        assert_ne!(h0, compute_engine_hash(&c, 0));

        // admission_limits
        let mut c = base.clone();
        c.admission_limits = Some(cw_admission::Limits::default());
        let h_default = compute_engine_hash(&c, 0);
        assert_ne!(h0, h_default);

        let mut c_osm = base.clone();
        c_osm.admission_limits = Some(cw_admission::Limits::osmosis_v33());
        assert_ne!(h_default, compute_engine_hash(&c_osm, 0));

        let mut c_locals = base.clone();
        c_locals.admission_limits = Some(cw_admission::Limits {
            max_function_locals: Some(500),
            ..Default::default()
        });
        assert_ne!(h_default, compute_engine_hash(&c_locals, 0));

        let mut c_cap = base.clone();
        let mut l = cw_admission::Limits::default();
        l.capabilities.insert("extra".into());
        c_cap.admission_limits = Some(l);
        assert_ne!(h_default, compute_engine_hash(&c_cap, 0));

        // shim_version
        assert_ne!(h0, compute_engine_hash(&base, 1));
    }
}
