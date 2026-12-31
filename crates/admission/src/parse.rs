//! Reads a module as `ParsedWasm::parse` in cosmwasm-vm 2.3.7 (`parsed_wasm.rs:87-231`) does: the same validator with the same features, the
//! same order, and the same counts. Function bodies are kept, and `Parsed::validate_bodies` checks them later, as there.

use crate::Reason::Invalid;
use crate::Refusal;
use wasmparser::{
    CompositeInnerType, ExternalKind, FuncToValidate, FuncType, FunctionBody, MemoryType, Parser,
    Payload, TableType, TypeRef, ValidPayload, Validator, ValidatorResources, WasmFeatures,
};

/// Everything that cosmwasm-vm lets a module use
pub(crate) const FEATURES: WasmFeatures = WasmFeatures::MUTABLE_GLOBAL
    .union(WasmFeatures::SATURATING_FLOAT_TO_INT)
    .union(WasmFeatures::SIGN_EXTENSION)
    .union(WasmFeatures::MULTI_VALUE)
    .union(WasmFeatures::FLOATS);

/// What wasmer 7.6.0 validates with when cosmwasm-vm compiles a module, whether or not it was checked before (`Compiler::validate_module`). The
/// gatekeeper then refuses the instructions of the features that aren't in `FEATURES`. What is left of them is a longer way to write the number 0
/// of the table or memory, which some contracts have that a chain took with an older cosmwasm-vm.
const WASMER_FEATURES: WasmFeatures = FEATURES
    .union(WasmFeatures::BULK_MEMORY)
    .union(WasmFeatures::THREADS)
    .union(WasmFeatures::REFERENCE_TYPES)
    .union(WasmFeatures::SIMD)
    .union(WasmFeatures::MULTI_MEMORY)
    .union(WasmFeatures::EXTENDED_CONST)
    .union(WasmFeatures::GC_TYPES);

/// Whether wasmer takes the module
pub(crate) fn validate_as_wasmer(wasm: &[u8]) -> Result<(), Refusal> {
    Validator::new_with_features(WASMER_FEATURES)
        .validate_all(wasm)
        .map(drop)
        .map_err(invalid)
}

pub(crate) struct Import<'a> {
    pub module: &'a str,
    pub name: &'a str,
    pub ty: TypeRef,
}

/// How many there are of something, in one function and in all
#[derive(Default)]
pub(crate) struct Count {
    pub most: usize,
    pub total: usize,
}

impl Count {
    fn add(&mut self, n: usize) {
        self.most = self.most.max(n);
        self.total = self.total.saturating_add(n);
    }
}

#[derive(Default)]
pub(crate) struct Parsed<'a> {
    pub types: Vec<FuncType>,
    pub imports: Vec<Import<'a>>,
    /// The types of the functions that the module defines
    pub functions: Vec<u32>,
    pub tables: Vec<TableType>,
    pub memories: Vec<MemoryType>,
    /// The exported functions, by their names
    pub exports: Vec<(&'a str, u32)>,
    pub migrate_version: Option<u64>,
    pub function_count: usize,
    /// `most` is over all types, used or not, and `total` over the functions that the module defines.
    pub params: Count,
    /// The most results of any type
    pub most_results: usize,
    /// Declared locals, without the parameters
    pub locals: Count,
    bodies: Vec<(FuncToValidate<ValidatorResources>, FunctionBody<'a>)>,
}

fn invalid(e: impl std::fmt::Display) -> Refusal {
    Refusal::new(Invalid, e.to_string())
}

impl<'a> Parsed<'a> {
    pub fn parse(wasm: &'a [u8]) -> Result<Self, Refusal> {
        let mut validator = Validator::new_with_features(FEATURES);
        let mut this = Self::default();
        for payload in Parser::new(0).parse_all(wasm) {
            let payload = payload.map_err(invalid)?;
            if let ValidPayload::Func(f, body) = validator.payload(&payload).map_err(invalid)? {
                let mut locals = 0usize;
                for local in body.get_locals_reader().map_err(invalid)? {
                    let (n, _) = local.map_err(invalid)?;
                    locals = locals.saturating_add(n as usize);
                }
                this.locals.add(locals);
                this.bodies.push((f, body));
                this.function_count += 1;
            }
            this.note(payload)?;
        }
        Ok(this)
    }

    fn note(&mut self, payload: Payload<'a>) -> Result<(), Refusal> {
        match payload {
            Payload::TypeSection(types) => {
                for group in types {
                    for ty in group.map_err(invalid)?.into_types() {
                        // Without the GC proposal there are only functions.
                        if let CompositeInnerType::Func(f) = ty.composite_type.inner {
                            self.params.most = self.params.most.max(f.params().len());
                            self.most_results = self.most_results.max(f.results().len());
                            self.types.push(f);
                        }
                    }
                }
            }
            Payload::FunctionSection(functions) => {
                for ty in functions {
                    let ty = ty.map_err(invalid)?;
                    let Some(f) = self.types.get(ty as usize) else {
                        return Err(invalid("a function has an unknown type"));
                    };
                    self.params.total = self.params.total.saturating_add(f.params().len());
                    self.functions.push(ty);
                }
            }
            Payload::ImportSection(imports) => {
                for import in imports.into_imports() {
                    let i = import.map_err(invalid)?;
                    self.imports.push(Import {
                        module: i.module,
                        name: i.name,
                        ty: i.ty,
                    });
                }
            }
            Payload::TableSection(tables) => {
                for table in tables {
                    self.tables.push(table.map_err(invalid)?.ty);
                }
            }
            Payload::MemorySection(memories) => {
                for memory in memories {
                    self.memories.push(memory.map_err(invalid)?);
                }
            }
            Payload::ExportSection(exports) => {
                for export in exports {
                    let e = export.map_err(invalid)?;
                    if e.kind == ExternalKind::Func {
                        self.exports.push((e.name, e.index));
                    }
                }
            }
            Payload::CustomSection(section) if section.name() == "cw_migrate_version" => {
                let text = std::str::from_utf8(section.data())
                    .map_err(|e| invalid(format!("cw_migrate_version: {e}")))?;
                let version = text
                    .parse::<u64>()
                    .map_err(|e| invalid(format!("cw_migrate_version: {e}")))?;
                // If there are several, the last one counts, as there.
                self.migrate_version = Some(version);
            }
            _ => {}
        }
        Ok(())
    }

    /// The expensive part, which cosmwasm-vm does after its other checks
    pub fn validate_bodies(&mut self) -> Result<(), Refusal> {
        let mut allocations = Default::default();
        for (f, body) in std::mem::take(&mut self.bodies) {
            let mut validator = f.into_validator(allocations);
            validator.validate(&body).map_err(invalid)?;
            allocations = validator.into_allocations();
        }
        Ok(())
    }

    /// The number of the exported function with this name
    pub fn export(&self, name: &str) -> Option<u32> {
        self.exports
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, f)| *f)
    }

    /// The type of a function, which may be imported. Imports that aren't functions were refused before.
    pub fn type_of(&self, function: u32) -> Option<&FuncType> {
        let f = function as usize;
        let ty = match self.imports.get(f) {
            Some(Import {
                ty: TypeRef::Func(t),
                ..
            }) => *t,
            Some(_) => return None,
            None => *self.functions.get(f - self.imports.len())?,
        };
        self.types.get(ty as usize)
    }
}
