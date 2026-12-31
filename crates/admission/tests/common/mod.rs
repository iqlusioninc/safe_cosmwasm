//! What the tests share: cosmwasm-vm's verdict, modules made by hand, and `wasmc`.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cosmwasm_vm::internals::{Logger, check_wasm, compile_module};
use cosmwasm_vm::{VmError, WasmLimits};
use cw_admission::{Limits, Reason, Refusal, admit, describe};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What cosmwasm-vm says of a module
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Theirs {
    Takes,
    /// A check refused it, for this reason
    Checked(Reason, String),
    /// The checks took it, or were skipped, and it can't be compiled
    Uncompiled(Reason, String),
    /// Compiling it panicked
    Panicked,
}

/// The kind of a refusal, from its words. Unknown words fail the test.
fn kind(error: &VmError) -> (Reason, String) {
    let text = error.to_string();
    let has = |part: &str| text.contains(part);
    let reason = match error {
        VmError::StaticValidationErr { .. } => {
            if has("Wasm bytecode could not be deserialized") || has("Wasm bytecode error") {
                Reason::Invalid
            } else if has("table section") {
                Reason::Table
            } else if has("exactly one memory") || has("contract memory's") {
                Reason::Memory
            } else if has("interface_version_*") {
                Reason::InterfaceVersion
            } else if has("required export") {
                Reason::Exports
            } else if has("Import count") || has("unsupported import") || has("non-function import")
            {
                Reason::Imports
            } else if has("unavailable capabilities") {
                Reason::Capabilities
            } else if has("Wasm contract contains") {
                Reason::Functions
            } else if [
                "invalid digit",
                "cannot parse integer",
                "number too large",
                "invalid utf-8",
                "incomplete utf-8",
            ]
            .iter()
            .any(|p| has(p))
            {
                // The migrate version
                Reason::Invalid
            } else {
                panic!("cosmwasm-vm says something new: {text}")
            }
        }
        VmError::CompileErr { .. } if has("Gatekeeper") => Reason::Feature,
        VmError::CompileErr { .. } if has("Validation error") => Reason::Invalid,
        _ => panic!("cosmwasm-vm says something new: {error:?}"),
    };
    (reason, text)
}

fn compiled(wasm: &[u8]) -> Theirs {
    match catch_unwind(AssertUnwindSafe(|| compile_module(wasm, None).map(drop))) {
        Ok(Ok(())) => Theirs::Takes,
        Ok(Err(e)) => {
            let (reason, text) = kind(&e);
            Theirs::Uncompiled(reason, text)
        }
        Err(_) => Theirs::Panicked,
    }
}

/// `Cache::store_code` with `checked`, without its files. wasmd's limit of the size comes first.
pub fn theirs(wasm: &[u8], limits: &Limits) -> Theirs {
    if let Some(max_size) = limits.max_size
        && wasm.len() > max_size
    {
        return Theirs::Checked(Reason::TooLarge, String::new());
    }
    let capabilities: HashSet<String> = limits.capabilities.iter().cloned().collect();
    match check_wasm(wasm, &capabilities, &WasmLimits::default(), Logger::Off) {
        Ok(()) => compiled(wasm),
        Err(e) => {
            let (reason, text) = kind(&e);
            Theirs::Checked(reason, text)
        }
    }
}

/// `Cache::store_code` without `checked`
pub fn theirs_unchecked(wasm: &[u8]) -> Theirs {
    compiled(wasm)
}

/// How the two verdicts go together
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Both {
    Take,
    Refuse(Reason),
    /// They take it, and the compiled engine can't.
    OnlyTheyTake,
}

/// Compares the two verdicts and kinds. Whatever isn't one of `Both` is an error.
pub fn compare(wasm: &[u8], limits: &Limits) -> Result<Both, String> {
    let (ours, theirs) = (admit(wasm, limits), theirs(wasm, limits));
    let both = match (&ours, &theirs) {
        (Ok(_), Theirs::Takes) => Both::Take,
        (
            Err(Refusal {
                reason: Reason::Engine,
                ..
            }),
            Theirs::Takes,
        ) => Both::OnlyTheyTake,
        // An invalid module has to have the same error at the same place. The migrate version has other words here.
        (
            Err(Refusal {
                reason: Reason::Invalid,
                text,
            }),
            Theirs::Checked(Reason::Invalid, said),
        ) if said.contains(text) || text.contains("cw_migrate_version") => {
            Both::Refuse(Reason::Invalid)
        }
        (Err(Refusal { reason, .. }), Theirs::Checked(r, _))
            if reason == r && *r != Reason::Invalid =>
        {
            Both::Refuse(*r)
        }
        _ => return Err(format!("new: we say {ours:?}, and cosmwasm-vm {theirs:?}")),
    };
    unchecked(wasm)?;
    if both == Both::Take && describe(wasm) != ours {
        return Err("describe differs from admit".into());
    }
    Ok(both)
}

/// The same for a module that the chain took before
pub fn unchecked(wasm: &[u8]) -> Result<Both, String> {
    match (describe(wasm), theirs_unchecked(wasm)) {
        (Ok(_), Theirs::Takes) => Ok(Both::Take),
        (
            Err(Refusal {
                reason: Reason::Engine,
                ..
            }),
            Theirs::Takes,
        ) => Ok(Both::OnlyTheyTake),
        (Err(Refusal { reason, .. }), Theirs::Uncompiled(r, _)) if reason == r => {
            Ok(Both::Refuse(r))
        }
        (ours, theirs) => Err(format!(
            "described: we say {ours:?}, and cosmwasm-vm {theirs:?}"
        )),
    }
}

/// A module made of parts, each of which a test can change. It has two types that it uses itself, 0 and 1.
#[derive(Clone)]
pub struct Parts {
    pub imports: String,
    pub table: String,
    pub memory: String,
    pub version: String,
    pub needed: String,
    pub capabilities: String,
    /// Types, functions, globals and segments
    pub more: String,
}

impl Default for Parts {
    fn default() -> Self {
        Parts {
            imports: String::new(),
            table: String::new(),
            memory: r#"(memory (export "memory") 1)"#.into(),
            version: r#"(export "interface_version_8" (func $none))"#.into(),
            needed:
                r#"(export "allocate" (func $allocate)) (export "deallocate" (func $deallocate))"#
                    .into(),
            capabilities: String::new(),
            more: r#"(func (export "execute") (param i32 i32 i32) (result i32) i32.const 0)"#
                .into(),
        }
    }
}

impl Parts {
    pub fn text(&self) -> String {
        let Parts {
            imports,
            table,
            memory,
            version,
            needed,
            capabilities,
            more,
        } = self;
        format!(
            "(module {imports} {table} {memory} (func $none) (func $allocate (param i32) (result i32) i32.const 0) (func $deallocate (param i32))
             {version} {needed} {capabilities} {more})"
        )
    }
    pub fn wasm(&self) -> Vec<u8> {
        wat::parse_str(self.text()).unwrap()
    }
    pub fn with(change: impl FnOnce(&mut Parts)) -> Vec<u8> {
        let mut parts = Parts::default();
        change(&mut parts);
        parts.wasm()
    }
    /// The usual module with something more
    pub fn and(more: &str) -> Vec<u8> {
        Parts::with(|p| p.more += more)
    }
}

/// The real contracts, from the folder in CW_CONTRACTS
pub fn contracts() -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(
        std::env::var_os("CW_CONTRACTS").expect("CW_CONTRACTS is the folder with the contracts"),
    );
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "wasm"))
        .map(|p| {
            (
                p.file_stem().unwrap().to_string_lossy().into_owned(),
                std::fs::read(p).unwrap(),
            )
        })
        .collect();
    out.sort();
    assert!(!out.is_empty(), "no contracts");
    out
}

/// `wasmc`, in an empty root without a network
pub struct Wasmc(PathBuf);

impl Wasmc {
    /// The binary in CW_WASMC. Each test has its own root.
    pub fn new(test: &str) -> Self {
        let from = PathBuf::from(std::env::var_os("CW_WASMC").expect("CW_WASMC is the compiler"));
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("wasmc-{test}"));
        std::fs::create_dir_all(&root).unwrap();
        // A binary that is there from another run can't be busy, as each test starts it only after this.
        std::fs::copy(from, root.join("run")).unwrap();
        Self(root)
    }

    /// Whether it compiles the module, for this line of its input
    pub fn takes(&self, line: &str, wasm: &[u8]) -> bool {
        use std::io::Write;
        let mut root = std::ffi::OsString::from("--root=");
        root.push(&self.0);
        let mut child = Command::new("timeout")
            .args(["--signal=KILL", "300", "unshare", "-Urnpf", "--kill-child"])
            .arg(root)
            .arg("/run")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(line.as_bytes()).unwrap();
        input.write_all(b"\n").unwrap();
        input.write_all(wasm).unwrap();
        drop(input);
        match child.wait().unwrap().code() {
            Some(0) => true,
            Some(1) => false,
            other => panic!("wasmc: status {other:?}"),
        }
    }

    /// It compiles the entry point, and by itself every function that `pick` takes of so many. A function that it leaves out can't be compiled by itself.
    pub fn takes_functions(
        &self,
        entry: &str,
        wasm: &[u8],
        pick: impl Fn(usize, usize) -> bool,
    ) -> Result<usize, String> {
        if !self.takes(entry, wasm) {
            return Err(entry.into());
        }
        let mut functions = Vec::new();
        let mut types = Vec::new();
        let mut imports = 0u32;
        let mut exports = wasm_encoder::ExportSection::new();
        for p in wasmparser::Parser::new(0).parse_all(wasm) {
            match p.unwrap() {
                wasmparser::Payload::TypeSection(t) => {
                    types = t
                        .into_iter_err_on_gc_types()
                        .map(|t| t.unwrap().params().len())
                        .collect()
                }
                wasmparser::Payload::ImportSection(i) => imports = i.count(),
                wasmparser::Payload::FunctionSection(f) => {
                    functions = f.into_iter().map(|t| types[t.unwrap() as usize]).collect()
                }
                _ => {}
            }
        }
        for k in 0..functions.len() as u32 {
            exports.export(&k.to_string(), wasm_encoder::ExportKind::Func, imports + k);
        }
        let mut every = wasm[..8].to_vec();
        for p in wasmparser::Parser::new(0).parse_all(wasm) {
            let p = p.unwrap();
            if let wasmparser::Payload::ExportSection(_) = p {
                wasm_encoder::Section::append_to(&exports, &mut every);
            } else if let Some((id, range)) = p.as_section()
                && id != 0
            {
                every.push(id);
                wasm_encoder::Encode::encode(
                    &wasm[range.start as usize..range.end as usize],
                    &mut every,
                );
            }
        }
        let n = functions.len();
        let mut tried = 0;
        for k in (0..n).filter(|k| pick(*k, n)) {
            if !self.takes(&format!("{k} 1 1{}", " 0".repeat(functions[k])), &every) {
                return Err(format!("function {k}"));
            }
            tried += 1;
        }
        Ok(tried)
    }
}

/// Runs `check` on all items with 8 threads, and gives the results in order.
pub fn all<T: Sync, R: Send>(items: &[T], check: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let work = || {
            let mut mine = Vec::new();
            loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(item) = items.get(k) else {
                    return mine;
                };
                mine.push((k, check(item)));
            }
        };
        let threads: Vec<_> = (0..8).map(|_| s.spawn(work)).collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    out.sort_by_key(|(k, _)| *k);
    out.into_iter().map(|(_, r)| r).collect()
}
