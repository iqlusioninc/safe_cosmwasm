//! The checks, in cosmwasm-vm's order, with its limits

use crate::parse::{Parsed, validate_as_wasmer};
use crate::{Entry, Function, Hash, Reason, Refusal, engine, gatekeeper, names};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use wasmparser::TypeRef;

/// What a chain allows. The default is what wasmd 0.60.11 and cosmwasm-vm 2.3.7 allow if nothing is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes, once the client has unpacked the module (`None` disables the limit)
    pub max_size: Option<usize>,
    /// The largest maximum of the table
    pub max_table_elements: u32,
    /// The most pages that the memory may begin with
    pub max_initial_memory_pages: u32,
    /// The most imports
    pub max_imports: usize,
    /// The most functions, without imports
    pub max_functions: usize,
    /// The most parameters of one function type
    pub max_function_params: usize,
    /// The most parameters of all functions together, without imports
    pub max_total_function_params: usize,
    /// The most results of one function type
    pub max_function_results: usize,
    /// The most declared locals of one function (`None` disables the limit)
    pub max_function_locals: Option<u32>,
    /// The most declared locals of all functions together (`None` disables the limit)
    pub max_total_function_locals: Option<u32>,
    /// What the chain has
    pub capabilities: BTreeSet<String>,
}

impl Default for Limits {
    fn default() -> Self {
        let capabilities = [
            "iterator",
            "staking",
            "stargate",
            "cosmwasm_1_1",
            "cosmwasm_1_2",
            "cosmwasm_1_3",
            "cosmwasm_1_4",
            "cosmwasm_2_0",
            "cosmwasm_2_1",
            "cosmwasm_2_2",
        ];
        Self {
            max_size: Some(800 * 1024),
            max_table_elements: 2500,
            max_initial_memory_pages: 512,
            max_imports: 100,
            max_functions: 20_000,
            max_function_params: 100,
            max_total_function_params: 10_000,
            max_function_results: 1,
            max_function_locals: Some(100),
            max_total_function_locals: Some(10_000),
            capabilities: capabilities.map(String::from).into(),
        }
    }
}

impl Limits {
    /// Limits matching Osmosis v33 (`wasmd v0.54.12` / `wasmvm v2.2.11`).
    ///
    /// - `max_size`: `Some(3 * 1024 * 1024)` (`wasmtypes.MaxWasmSize` in `app/app.go`).
    /// - `max_function_locals` / `max_total_function_locals`: `None` (disabled in `app/keepers/keepers.go`).
    /// - `capabilities`: standard CosmWasm v2.2 built-ins plus `"osmosis"`.
    pub fn osmosis_v33() -> Self {
        let mut limits = Self {
            max_size: Some(3 * 1024 * 1024),
            max_function_locals: None,
            max_total_function_locals: None,
            ..Self::default()
        };
        limits.capabilities.insert("osmosis".into());
        limits
    }
}

/// What a module is, for whoever runs it
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The SHA-256 of the bytes
    pub code: Hash,
    /// The entry points, by their codes, with how many arguments each takes
    pub entries: Vec<(Entry, u8)>,
    /// What it needs of the chain, in order
    pub capabilities: Vec<String>,
    /// Whether it has all six entry points that IBC needs
    pub has_ibc: bool,
    /// The version in its `cw_migrate_version` section
    pub migrate_version: Option<u64>,
    /// The signature functions that it imports, each once, by their codes
    pub signatures: Vec<Function>,
    /// Whether it imports `abort`
    pub abort: bool,
}

/// Whether a new module may be stored: all rules of cosmwasm-vm, and that the engine can run it.
///
/// This doesn't start `wasmc`. Whoever stores the module still has to compile all its entry points, and to refuse it if that fails.
pub fn admit(wasm: &[u8], limits: &Limits) -> Result<Report, Refusal> {
    if let Some(max_size) = limits.max_size
        && wasm.len() > max_size
    {
        return Err(Refusal::new(
            Reason::TooLarge,
            format!("{} bytes, more than {max_size}", wasm.len()),
        ));
    }
    let mut parsed = Parsed::parse(wasm)?;
    tables(&parsed, limits)?;
    memories(&parsed, limits)?;
    interface_version(&parsed)?;
    exports(&parsed)?;
    imports(&parsed, limits)?;
    capabilities(&parsed, limits)?;
    functions(&parsed, limits)?;
    parsed.validate_bodies()?;
    gatekeeper::check(wasm)?;
    engine::check(wasm, &parsed)?;
    Ok(report(wasm, &parsed))
}

/// Whether the engine can run a module that the chain took before, and what it is.
///
/// This skips the limits, as cosmwasm-vm does then. It still refuses what cosmwasm-vm 2.3.7 itself can't compile: invalid modules and features
/// that it doesn't have.
pub fn describe(wasm: &[u8]) -> Result<Report, Refusal> {
    let parsed = Parsed::parse(wasm)?;
    validate_as_wasmer(wasm)?;
    gatekeeper::check(wasm)?;
    engine::check(wasm, &parsed)?;
    Ok(report(wasm, &parsed))
}

fn refuse(reason: Reason, text: String) -> Result<(), Refusal> {
    Err(Refusal::new(reason, text))
}

/// `value` may be at most `limit`.
fn at_most(reason: Reason, what: &str, value: usize, limit: usize) -> Result<(), Refusal> {
    if value > limit {
        return refuse(reason, format!("{what}: {value}, more than {limit}"));
    }
    Ok(())
}

fn tables(parsed: &Parsed<'_>, limits: &Limits) -> Result<(), Refusal> {
    let table = match parsed.tables.as_slice() {
        [] => return Ok(()),
        [table] => table,
        more => return refuse(Reason::Table, format!("{} tables, more than 1", more.len())),
    };
    match table.maximum {
        None => refuse(Reason::Table, "the table has no maximum".into()),
        Some(max) if max > u64::from(limits.max_table_elements) => refuse(
            Reason::Table,
            format!(
                "the table's maximum: {max}, more than {}",
                limits.max_table_elements
            ),
        ),
        Some(_) => Ok(()),
    }
}

fn memories(parsed: &Parsed<'_>, limits: &Limits) -> Result<(), Refusal> {
    let [memory] = parsed.memories.as_slice() else {
        return refuse(
            Reason::Memory,
            format!("{} memories, not 1", parsed.memories.len()),
        );
    };
    if memory.initial > u64::from(limits.max_initial_memory_pages) {
        return refuse(
            Reason::Memory,
            format!(
                "the memory begins with {} pages, more than {}",
                memory.initial, limits.max_initial_memory_pages
            ),
        );
    }
    if memory.maximum.is_some() {
        return refuse(
            Reason::Memory,
            "the memory has a maximum, which is the chain's to set".into(),
        );
    }
    Ok(())
}

fn interface_version(parsed: &Parsed<'_>) -> Result<(), Refusal> {
    let versions: Vec<&str> = parsed
        .exports
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.starts_with("interface_version_"))
        .collect();
    match versions.as_slice() {
        ["interface_version_8"] => Ok(()),
        [other] => refuse(
            Reason::InterfaceVersion,
            format!("{other:?}, not interface_version_8"),
        ),
        _ => refuse(
            Reason::InterfaceVersion,
            format!("{} exports interface_version_*, not 1", versions.len()),
        ),
    }
}

fn exports(parsed: &Parsed<'_>) -> Result<(), Refusal> {
    for name in ["allocate", "deallocate"] {
        if parsed.export(name).is_none() {
            return refuse(Reason::Exports, format!("no function {name} is exported"));
        }
    }
    Ok(())
}

fn imports(parsed: &Parsed<'_>, limits: &Limits) -> Result<(), Refusal> {
    at_most(
        Reason::Imports,
        "imports",
        parsed.imports.len(),
        limits.max_imports,
    )?;
    for i in &parsed.imports {
        let name = format!("{}.{}", i.module, i.name);
        if !names::is_import(&name) {
            return refuse(Reason::Imports, format!("the import {name:?} is unknown"));
        }
        if !matches!(i.ty, TypeRef::Func(_)) {
            return refuse(
                Reason::Imports,
                format!("the import {name:?} isn't a function"),
            );
        }
    }
    Ok(())
}

fn required(parsed: &Parsed<'_>) -> BTreeSet<String> {
    let of = |(name, _): &(&str, u32)| {
        name.strip_prefix("requires_")
            .filter(|x| !x.is_empty())
            .map(String::from)
    };
    parsed.exports.iter().filter_map(of).collect()
}

fn capabilities(parsed: &Parsed<'_>, limits: &Limits) -> Result<(), Refusal> {
    let required = required(parsed);
    let missing: Vec<&String> = required.difference(&limits.capabilities).collect();
    if !missing.is_empty() {
        return refuse(
            Reason::Capabilities,
            format!("the chain doesn't have {missing:?}"),
        );
    }
    Ok(())
}

fn functions(p: &Parsed<'_>, limits: &Limits) -> Result<(), Refusal> {
    let at_most = |what, value, limit| at_most(Reason::Functions, what, value, limit);
    at_most("functions", p.function_count, limits.max_functions)?;
    at_most(
        "parameters of one function",
        p.params.most,
        limits.max_function_params,
    )?;
    at_most(
        "results of one function",
        p.most_results,
        limits.max_function_results,
    )?;
    at_most(
        "parameters of all functions",
        p.params.total,
        limits.max_total_function_params,
    )?;
    if let Some(max_locals) = limits.max_function_locals {
        at_most("locals of one function", p.locals.most, max_locals as usize)?;
    }
    if let Some(max_total_locals) = limits.max_total_function_locals {
        at_most(
            "locals of all functions",
            p.locals.total,
            max_total_locals as usize,
        )?;
    }
    Ok(())
}

fn report(wasm: &[u8], parsed: &Parsed<'_>) -> Report {
    let entries: Vec<(Entry, u8)> = Entry::ALL
        .into_iter()
        .filter_map(|e| {
            let params = parsed.type_of(parsed.export(e.name())?)?.params().len();
            // `engine::check` refuses more than 3.
            Some((e, u8::try_from(params).unwrap_or(u8::MAX)))
        })
        .collect();
    let imports = |f: Function| {
        parsed
            .imports
            .iter()
            .any(|i| Function::of(i.module, i.name) == Some(f))
    };
    Report {
        code: Sha256::digest(wasm).into(),
        has_ibc: Entry::IBC.iter().all(|e| parsed.export(e.name()).is_some()),
        entries,
        capabilities: required(parsed).into_iter().collect(),
        migrate_version: parsed.migrate_version,
        signatures: Function::ALL.into_iter().filter(|f| imports(*f)).collect(),
        abort: parsed
            .imports
            .iter()
            .any(|i| i.module == "env" && i.name == "abort"),
    }
}
