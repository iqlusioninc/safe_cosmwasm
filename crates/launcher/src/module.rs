//! What the launcher itself needs to know of a contract's module, and the small module that stands for it in the host's job.

use std::collections::BTreeMap;

use wasmparser::{ExternalKind, Parser, Payload, TypeRef, ValType};

use crate::Entry;

/// The functions of `env` that `wasmc` numbers 12: `abort`, and the signature functions by their numbers
pub(crate) const TWELVES: [&str; 12] = [
    "abort",
    "secp256k1_verify",
    "secp256k1_recover_pubkey",
    "secp256r1_verify",
    "secp256r1_recover_pubkey",
    "ed25519_verify",
    "ed25519_batch_verify",
    "bls12_381_aggregate_g1",
    "bls12_381_aggregate_g2",
    "bls12_381_pairing_equality",
    "bls12_381_hash_to_g1",
    "bls12_381_hash_to_g2",
];

#[derive(Clone, Debug)]
pub(crate) struct Facts {
    /// The entry points that it exports, and how many arguments they take. `None`: a type that no entry point has
    pub entries: BTreeMap<Entry, Option<u8>>,
    /// Which of [`TWELVES`] it imports
    pub twelves: Vec<u8>,
    pub capabilities: Vec<String>,
    /// What the section `cw_migrate_version` says
    pub migrate_version: Option<u64>,
    /// See [`stub`]. `None` if `allocate` or `deallocate` isn't as it has to be
    pub stub: Option<Vec<u8>>,
}

impl Facts {
    /// An export to compile the contract for, if only its `allocate` is to run. A contract without entry points still has that.
    pub fn some_offer(&self) -> &'static str {
        self.entries.keys().next().map_or("allocate", |e| e.name())
    }
}

pub(crate) fn read(wasm: &[u8]) -> Result<Facts, String> {
    let bad = |e: wasmparser::BinaryReaderError| e.to_string();
    let mut types = Vec::new();
    let (mut functions, mut imported) = (Vec::new(), 0);
    let mut twelves = Vec::new();
    let mut migrate_version = None;
    let mut exports = BTreeMap::new();
    for part in Parser::new(0).parse_all(wasm) {
        match part.map_err(bad)? {
            Payload::TypeSection(s) => {
                for t in s.into_iter_err_on_gc_types() {
                    types.push(t.map_err(bad)?);
                }
            }
            Payload::ImportSection(s) => {
                for import in s.into_imports() {
                    let import = import.map_err(bad)?;
                    if let TypeRef::Func(t) = import.ty {
                        functions.push(t);
                        imported += 1;
                    }
                    if import.module == "env"
                        && let Some(i) = TWELVES.iter().position(|n| *n == import.name)
                    {
                        twelves.push(u8::try_from(i).unwrap_or(0));
                    }
                }
            }
            Payload::FunctionSection(s) => {
                for t in s {
                    functions.push(t.map_err(bad)?);
                }
            }
            Payload::ExportSection(s) => {
                for export in s {
                    let export = export.map_err(bad)?;
                    if export.kind == ExternalKind::Func {
                        exports.insert(export.name.to_string(), export.index as usize);
                    }
                }
            }
            Payload::CustomSection(s) if s.name() == "cw_migrate_version" => {
                migrate_version = std::str::from_utf8(s.data())
                    .ok()
                    .and_then(|n| n.parse().ok());
            }
            Payload::StartSection { .. } => {
                return Err("it has a start function, which a compiled program doesn't run".into());
            }
            _ => {}
        }
    }
    // As the host does it, an export that is an import doesn't count.
    let shape = |name: &str| -> Option<(usize, usize)> {
        let i = *exports.get(name)?;
        let t = types.get(*functions.get(i).filter(|_| i >= imported)? as usize)?;
        let all = |list: &[ValType]| list.iter().all(|v| *v == ValType::I32);
        (all(t.params()) && all(t.results())).then_some((t.params().len(), t.results().len()))
    };
    let mut entries = BTreeMap::new();
    for e in Entry::ALL {
        if exports.contains_key(e.name()) {
            let n = shape(e.name())
                .filter(|(_, results)| *results == 1)
                .map(|(params, _)| u8::try_from(params).unwrap_or(u8::MAX));
            entries.insert(e, n);
        }
    }
    let stub = (shape("allocate") == Some((1, 1)) && shape("deallocate") == Some((1, 0)))
        .then(|| stub(&entries));
    let capabilities = exports
        .keys()
        .filter_map(|n| n.strip_prefix("requires_").map(str::to_string))
        .collect();
    Ok(Facts {
        entries,
        twelves,
        capabilities,
        migrate_version,
        stub,
    })
}

fn leb(out: &mut Vec<u8>, mut n: usize) {
    loop {
        let low = (n & 127) as u8;
        n >>= 7;
        if n == 0 {
            out.push(low);
            return;
        }
        out.push(low | 128);
    }
}

fn section(out: &mut Vec<u8>, id: u8, count: usize, body: &[u8]) {
    let mut whole = Vec::new();
    leb(&mut whole, count);
    whole.extend_from_slice(body);
    out.push(id);
    leb(out, whole.len());
    out.extend_from_slice(&whole);
}

/// A module that has nothing but the same `allocate`, `deallocate` and entry points, with their types and no code. The host only looks at
/// these, and it reads this much faster than a whole contract. An entry point with another type gets a type that the host refuses too.
fn stub(entries: &BTreeMap<Entry, Option<u8>>) -> Vec<u8> {
    let mut functions: Vec<(&str, usize, usize)> = vec![("allocate", 1, 1), ("deallocate", 1, 0)];
    functions.extend(
        entries
            .iter()
            .map(|(e, n)| (e.name(), n.map_or(9, usize::from), usize::from(n.is_some()))),
    );
    let (mut types, mut kinds, mut exports, mut codes) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, (name, params, results)) in functions.iter().enumerate() {
        types.push(0x60);
        for n in [*params, *results] {
            leb(&mut types, n);
            types.extend(std::iter::repeat_n(0x7f, n));
        }
        leb(&mut kinds, i);
        leb(&mut exports, name.len());
        exports.extend_from_slice(name.as_bytes());
        exports.push(0);
        leb(&mut exports, i);
        // No locals, `unreachable`
        codes.extend_from_slice(&[3, 0, 0, 0x0b]);
    }
    let n = functions.len();
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    section(&mut out, 1, n, &types);
    section(&mut out, 3, n, &kinds);
    section(&mut out, 7, n, &exports);
    section(&mut out, 10, n, &codes);
    out
}
