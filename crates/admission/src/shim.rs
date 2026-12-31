//! Tells the signature functions apart. `wasmc` gives `abort` and all 11 of them the same number, so whoever serves them can't tell which was called.
//! The shim puts a function before each import of this kind, which writes the function's code into the upper half of its first argument.

use crate::parse::{Parsed, validate_as_wasmer};
use crate::{Function, Reason, Refusal};
use std::ops::Range;
use wasm_encoder::Encode;
use wasmparser::{
    BinaryReader, ElementItems, ExternalKind, Operator, Parser, Payload, TypeRef, ValType,
};

/// Goes up with every change of what `shim` makes. It is part of the key of a compiled program.
#[deprecated(note = "native ABORT = 30 replaces the signature shim; kept for legacy wasmc builds")]
pub const SHIM_VERSION: u32 = 1;

/// The gas that a shimmed call takes more, for a function with so many arguments
#[deprecated(note = "native ABORT = 30 replaces the signature shim; kept for legacy wasmc builds")]
pub const fn shim_gas(args: u64) -> u64 {
    // `args` times local.get, i64.extend_i32_u, i64.const and i64.or cost 115 each, and the call and the end 1,610 each.
    115 * (args + 3) + 2 * 1610
}

/// The module with a function before each signature function that it imports, or None if it imports none.
///
/// The new function has the type that the module gave the import. It calls the import, whose first argument is now an i64 with the code in its upper
/// half. All other uses, which are calls, places in the table and exports, go to the new function. `abort` stays as it is, and has 0 there. All other
/// bytes stay as they were, but for the sizes of sections and bodies. The new functions come after all others, so no other number changes.
#[deprecated(note = "native ABORT = 30 replaces the signature shim; kept for legacy wasmc builds")]
pub fn shim(wasm: &[u8]) -> Result<Option<Vec<u8>>, Refusal> {
    let parsed = Parsed::parse(wasm)?;
    validate_as_wasmer(wasm)?;
    let mut new = Vec::new();
    for (k, i) in parsed.imports.iter().enumerate() {
        let (Some(function), TypeRef::Func(ty)) = (Function::of(i.module, i.name), i.ty) else {
            continue;
        };
        let params = parsed
            .types
            .get(ty as usize)
            .map(|t| t.params())
            .unwrap_or_default();
        if params.first() != Some(&ValType::I32) {
            return Err(Refusal::new(
                Reason::Engine,
                format!("the import {} doesn't have the chain's type", i.name),
            ));
        }
        new.push(New {
            import: number(k)?,
            ty,
            function,
            params: number(params.len())?,
        });
    }
    if new.is_empty() {
        return Ok(None);
    }
    let first = number(parsed.imports.len() + parsed.functions.len())?;
    Rewriting {
        wasm,
        parsed: &parsed,
        new,
        first,
    }
    .run()
    .map(Some)
}

fn number(n: usize) -> Result<u32, Refusal> {
    u32::try_from(n).map_err(|e| Refusal::new(Reason::Invalid, e.to_string()))
}

fn invalid(e: wasmparser::Error) -> Refusal {
    Refusal::new(Reason::Invalid, e.to_string())
}

/// A function to add
struct New {
    /// The number of the import that it calls
    import: u32,
    /// The import's type before, and now its own
    ty: u32,
    function: Function,
    params: u32,
}

impl New {
    fn body(&self) -> Vec<u8> {
        let mut code = vec![0]; // No locals
        code.extend([0x20, 0, 0xad, 0x42]); // local.get 0, i64.extend_i32_u, i64.const
        (i64::from(self.function.code()) << 32).encode(&mut code);
        code.push(0x84); // i64.or
        for k in 1..self.params {
            code.push(0x20);
            k.encode(&mut code);
        }
        code.push(0x10); // call
        self.import.encode(&mut code);
        code.push(0x0b);
        code
    }
}

struct Rewriting<'a> {
    wasm: &'a [u8],
    parsed: &'a Parsed<'a>,
    new: Vec<New>,
    /// The number of the first new function
    first: u32,
}

const TYPE: u8 = 1;
const IMPORT: u8 = 2;
const FUNCTION: u8 = 3;
const EXPORT: u8 = 7;
const ELEMENT: u8 = 9;
const CODE: u8 = 10;
const DATA: u8 = 11;

impl Rewriting<'_> {
    /// What a use of function `f` becomes
    fn to(&self, f: u32) -> u32 {
        let at = self.new.iter().position(|n| n.import == f);
        at.map_or(f, |k| self.first + k as u32)
    }

    fn bytes(&self, range: Range<usize>) -> Result<&[u8], Refusal> {
        self.wasm
            .get(range)
            .ok_or_else(|| Refusal::new(Reason::Invalid, "a range past the end"))
    }

    /// The header stays, and then the sections one by one. A module may have no functions, or no code.
    fn run(&self) -> Result<Vec<u8>, Refusal> {
        let mut out = self.bytes(0..8)?.to_vec();
        let (mut functions, mut code) = (false, false);
        let mut at = 8;
        while at < self.wasm.len() {
            let mut reader = BinaryReader::new(self.wasm.get(at + 1..).unwrap_or_default(), 0);
            let size = reader.read_var_u32().map_err(invalid)? as usize;
            let from = at + 1 + reader.original_position() as usize;
            let id = self.bytes(at..at + 1)?[0];
            // The tag section (13) can't be in a module that validation takes, and all others up to the exports come in the order of their numbers.
            if id > FUNCTION && !functions {
                section(&mut out, FUNCTION, &self.functions(0..0)?);
                functions = true;
            }
            if id == DATA && !code {
                section(&mut out, CODE, &self.code()?);
                code = true;
            }
            match id {
                TYPE => section(&mut out, id, &self.types(from..from + size)?),
                IMPORT => section(&mut out, id, &self.imports()?),
                FUNCTION => {
                    section(&mut out, id, &self.functions(from..from + size)?);
                    functions = true;
                }
                EXPORT => section(&mut out, id, &self.exports()?),
                ELEMENT => section(&mut out, id, &self.elements()?),
                CODE => {
                    section(&mut out, id, &self.code()?);
                    code = true;
                }
                _ => out.extend_from_slice(self.bytes(at..from + size)?),
            }
            at = from + size;
        }
        if !functions {
            section(&mut out, FUNCTION, &self.functions(0..0)?);
        }
        if !code {
            section(&mut out, CODE, &self.code()?);
        }
        Ok(out)
    }

    fn payloads(&self) -> impl Iterator<Item = Result<Payload<'_>, Refusal>> {
        Parser::new(0)
            .parse_all(self.wasm)
            .map(|p| p.map_err(invalid))
    }

    /// A list with items more at its end
    fn longer(&self, range: Range<usize>) -> Result<Vec<u8>, Refusal> {
        let bytes = self.bytes(range)?;
        let mut out = Vec::new();
        if bytes.is_empty() {
            self.new.len().encode(&mut out);
            return Ok(out);
        }
        let mut reader = BinaryReader::new(bytes, 0);
        let count = reader.read_var_u32().map_err(invalid)?;
        (count as usize + self.new.len()).encode(&mut out);
        out.extend_from_slice(
            bytes
                .get(reader.original_position() as usize..)
                .unwrap_or_default(),
        );
        Ok(out)
    }

    /// For each new function the type of its import, with an i64 first
    fn types(&self, range: Range<usize>) -> Result<Vec<u8>, Refusal> {
        let mut out = self.longer(range)?;
        for new in &self.new {
            let Some(ty) = self.parsed.types.get(new.ty as usize) else {
                continue;
            };
            out.push(0x60);
            ty.params().len().encode(&mut out);
            out.push(byte(ValType::I64));
            out.extend(ty.params().iter().skip(1).map(|t| byte(*t)));
            ty.results().len().encode(&mut out);
            out.extend(ty.results().iter().map(|t| byte(*t)));
        }
        Ok(out)
    }

    fn imports(&self) -> Result<Vec<u8>, Refusal> {
        let types = number(self.parsed.types.len())?;
        let mut out = Vec::new();
        self.parsed.imports.len().encode(&mut out);
        for (k, i) in self.parsed.imports.iter().enumerate() {
            let TypeRef::Func(ty) = i.ty else {
                return Err(Refusal::new(
                    Reason::Engine,
                    format!("the import {}.{} isn't a function", i.module, i.name),
                ));
            };
            let at = self.new.iter().position(|n| n.import as usize == k);
            i.module.encode(&mut out);
            i.name.encode(&mut out);
            out.push(0);
            at.map_or(ty, |n| types + n as u32).encode(&mut out);
        }
        Ok(out)
    }

    fn functions(&self, range: Range<usize>) -> Result<Vec<u8>, Refusal> {
        let mut out = self.longer(range)?;
        for new in &self.new {
            new.ty.encode(&mut out);
        }
        Ok(out)
    }

    fn exports(&self) -> Result<Vec<u8>, Refusal> {
        let mut out = Vec::new();
        for payload in self.payloads() {
            let Payload::ExportSection(exports) = payload? else {
                continue;
            };
            exports.count().encode(&mut out);
            for export in exports {
                let e = export.map_err(invalid)?;
                let (kind, index) = match e.kind {
                    ExternalKind::Func => (0u8, self.to(e.index)),
                    ExternalKind::Table => (1, e.index),
                    ExternalKind::Memory => (2, e.index),
                    ExternalKind::Global => (3, e.index),
                    _ => return Err(Refusal::new(Reason::Invalid, "an export of another kind")),
                };
                e.name.encode(&mut out);
                out.push(kind);
                index.encode(&mut out);
            }
        }
        Ok(out)
    }

    fn elements(&self) -> Result<Vec<u8>, Refusal> {
        let mut out = Vec::new();
        for payload in self.payloads() {
            let Payload::ElementSection(elements) = payload? else {
                continue;
            };
            elements.count().encode(&mut out);
            for element in elements {
                let element = element.map_err(invalid)?;
                let ElementItems::Functions(items) = element.items else {
                    return Err(Refusal::new(Reason::Invalid, "a table of expressions"));
                };
                // What comes before the list stays: which kind it is, and its offset.
                out.extend_from_slice(
                    self.bytes(element.range.start as usize..items.range().start as usize)?,
                );
                items.count().encode(&mut out);
                for f in items {
                    self.to(f.map_err(invalid)?).encode(&mut out);
                }
            }
        }
        Ok(out)
    }

    fn code(&self) -> Result<Vec<u8>, Refusal> {
        let mut out = Vec::new();
        (self.parsed.functions.len() + self.new.len()).encode(&mut out);
        for payload in self.payloads() {
            let Payload::CodeSectionEntry(body) = payload? else {
                continue;
            };
            let range = body.range();
            let mut new = Vec::new();
            let mut done = range.start as usize;
            let mut ops = body.get_operators_reader().map_err(invalid)?;
            while !ops.eof() {
                let from = ops.original_position() as usize;
                let op = ops.read().map_err(invalid)?;
                if let Operator::Call { function_index } = op {
                    let to = self.to(function_index);
                    if to != function_index {
                        new.extend_from_slice(self.bytes(done..from + 1)?);
                        to.encode(&mut new);
                        done = ops.original_position() as usize;
                    }
                }
            }
            new.extend_from_slice(self.bytes(done..range.end as usize)?);
            new.as_slice().encode(&mut out);
        }
        for new in &self.new {
            new.body().as_slice().encode(&mut out);
        }
        Ok(out)
    }
}

fn byte(ty: ValType) -> u8 {
    match ty {
        ValType::I32 => 0x7f,
        ValType::I64 => 0x7e,
        ValType::F32 => 0x7d,
        // Validation leaves no others.
        _ => 0x7c,
    }
}

fn section(out: &mut Vec<u8>, id: u8, bytes: &[u8]) {
    out.push(id);
    bytes.encode(out);
}
