//! What the compiled engine can't run, though cosmwasm-vm can or only fails later. These are the limits of `wasmc` (`trial/compiler/wasmc/src`) and of
//! the interpreter's decoder and `instantiate` that it uses (`trial/runtime/wasm/src`), worked out here without starting it.
//!
//! `wasmc` itself refuses only some of this. It leaves a function out if it can't compile it, and says nothing. A program that comes to such a function
//! exits with status 5, which is a fault of the node and not of the contract, so no module with one may be stored.

use crate::parse::{FEATURES, Import, Parsed};
use crate::{Entry, Reason, Refusal, names};
use std::collections::BTreeSet;
use wasmparser::{
    BlockType, ConstExpr, DataKind, ElementItems, ElementKind, FuncValidatorAllocations, Operator,
    Parser, Payload, TypeRef, ValType, ValidPayload, Validator,
};

/// `MAX_MODULE` in job.rt
const MAX_MODULE: usize = 1 << 26;
/// `MOST_PAGES` and `MOST_GLOBALS` in body.rt
const MAX_PAGES: u64 = 512;
const MAX_GLOBALS: usize = 8190;
/// `MAX_TABLE` in module.rt
const MAX_TABLE: u64 = 1 << 20;
/// `MOST_PLACES` in functions.rt, for a table that is called through
const MAX_CALLED_TABLE: u64 = 100_000;
/// `MOST_WORDS` in emit.rt (`wasm::stack::STACK_WORDS` in `trial/runtime/wasm/src/stack.rt`).
/// A frame has a word for each parameter, local and operand, and one for the gas.
const MAX_FRAME: usize = 65_556;
/// The host's messages have room for three arguments (serve.rt).
const MAX_ARGUMENTS: usize = 3;
const PAGE: u64 = 65536;

/// The next four are this crate's own, see `Work` and `README.md`. `wasmc` writes code for each place of the table once for every type that is called
/// through it, about 59 bytes each. Tightened against `slowstore`-class compile bombs while staying well above all 1,760 Osmosis mainnet contracts
/// (max observed: places*types = 11,141; types*ins = 41,268,992; slots*ins = 35,824,155; br_table = 395).
const MAX_PLACES: u64 = 100_000;
/// It looks through all code for each type.
const MAX_SCAN: u64 = 250_000_000;
/// It keeps where the number of each slot is, and goes through that at most instructions.
const MAX_SLOTS: u64 = 500_000_000;
/// A `br_table` compares its index with each number in turn, for the gas of one branch.
const MAX_BRANCHES: u32 = 1024;

fn refuse(text: String) -> Result<(), Refusal> {
    Err(Refusal::new(Reason::Engine, text))
}

fn invalid(e: wasmparser::Error) -> Refusal {
    Refusal::new(Reason::Invalid, e.to_string())
}

/// Whether the engine can run this module, which has to be valid
pub(crate) fn check(wasm: &[u8], p: &Parsed<'_>) -> Result<(), Refusal> {
    if wasm.len() > MAX_MODULE {
        return refuse(format!("{} bytes, more than {MAX_MODULE}", wasm.len()));
    }
    imports(p)?;
    memory_and_table(p)?;
    offers(p)?;
    if let Some(k) = p.functions.iter().position(|ty| {
        p.types
            .get(*ty as usize)
            .is_none_or(|t| t.results().len() > 1)
    }) {
        return refuse(format!("function {k} of the code has several results"));
    }
    let mut validator = Validator::new_with_features(FEATURES);
    let mut allocations = FuncValidatorAllocations::default();
    let mut number = 0u32;
    let mut work = Work::default();
    for payload in Parser::new(0).parse_all(wasm) {
        let payload = payload.map_err(invalid)?;
        if let ValidPayload::Func(f, body) = validator.payload(&payload).map_err(invalid)? {
            let mut f = f.into_validator(allocations);
            if let Some(why) = body_trouble(wasm, &mut f, &body, p, &mut work)? {
                return refuse(format!("function {number} of the code {why}"));
            }
            allocations = f.into_allocations();
            number += 1;
        }
        match payload {
            Payload::StartSection { .. } => return refuse("it has a start function".into()),
            Payload::GlobalSection(globals) if globals.count() as usize > MAX_GLOBALS => {
                return refuse(format!(
                    "{} globals, more than {MAX_GLOBALS}",
                    globals.count()
                ));
            }
            Payload::DataSection(datas) => {
                let size = p.memories.first().map_or(0, |m| m.initial) * PAGE;
                for data in datas {
                    let data = data.map_err(invalid)?;
                    if let DataKind::Active { offset_expr, .. } = data.kind {
                        fits(
                            &offset_expr,
                            data.data.len(),
                            size,
                            "the data in the memory",
                        )?;
                    }
                }
            }
            Payload::ElementSection(elements) => {
                let size = p.tables.first().map_or(0, |t| t.initial);
                for element in elements {
                    let element = element.map_err(invalid)?;
                    let count = match &element.items {
                        ElementItems::Functions(f) => f.count(),
                        ElementItems::Expressions(_, e) => e.count(),
                    };
                    if let ElementKind::Active { offset_expr, .. } = element.kind {
                        fits(
                            &offset_expr,
                            count as usize,
                            size,
                            "the functions in the table",
                        )?;
                    }
                }
            }
            _ => {}
        }
    }
    work.check(p)
}

/// A segment has to lie in what the module begins with. If it doesn't, every start of the contract fails in cosmwasm-vm, and `wasmc` refuses it.
fn fits(offset: &ConstExpr<'_>, count: usize, size: u64, what: &str) -> Result<(), Refusal> {
    // Validation leaves only constants, since all imports are functions.
    let Operator::I32Const { value } = offset.get_operators_reader().read().map_err(invalid)?
    else {
        return refuse(format!("{what} begin at an offset that isn't a constant"));
    };
    let from = u64::from(value.cast_unsigned());
    if from + count as u64 > size {
        return refuse(format!(
            "{what} would go from {from} to {}, past {size}",
            from + count as u64
        ));
    }
    Ok(())
}

fn imports(p: &Parsed<'_>) -> Result<(), Refusal> {
    for Import { module, name, ty } in &p.imports {
        let ty = if let TypeRef::Func(t) = ty {
            p.types.get(*t as usize)
        } else {
            None
        };
        if !ty.is_some_and(|ty| names::has_type(module, name, ty)) {
            return refuse(format!(
                "the import {module}.{name} is unknown or doesn't have the chain's type"
            ));
        }
    }
    Ok(())
}

fn memory_and_table(p: &Parsed<'_>) -> Result<(), Refusal> {
    if let Some(m) = p.memories.first() {
        let most = m.maximum.map_or(MAX_PAGES, |max| max.min(MAX_PAGES));
        if m.initial > most {
            return refuse(format!(
                "the memory begins with {} pages, more than {most}",
                m.initial
            ));
        }
    }
    match p.tables.first() {
        Some(t) if t.initial > MAX_TABLE => refuse(format!(
            "the table begins with {} places, more than {MAX_TABLE}",
            t.initial
        )),
        _ => Ok(()),
    }
}

/// The functions that the host may call
fn offers(p: &Parsed<'_>) -> Result<(), Refusal> {
    for name in ["allocate", "deallocate"] {
        if p.export(name).is_none() {
            return refuse(format!("no function {name} is exported"));
        }
    }
    for name in ["allocate", "deallocate"]
        .into_iter()
        .chain(Entry::ALL.map(Entry::name))
    {
        let Some(f) = p.export(name) else { continue };
        if (f as usize) < p.imports.len() {
            return refuse(format!(
                "the export {name} is an import, which the host can't call"
            ));
        }
        if p.type_of(f)
            .is_none_or(|t| t.params().len() > MAX_ARGUMENTS)
        {
            return refuse(format!(
                "the export {name} takes more than {MAX_ARGUMENTS} arguments"
            ));
        }
    }
    Ok(())
}

/// A block that is open
struct Open {
    /// How many values a branch to it carries
    carries: usize,
    /// Whether the code could get to its beginning
    live: bool,
}

/// Why `wasmc` leaves this function out or refuses the module for it. `depths` and `lines` in flow.rt, for code that is valid: they follow only the
/// code that can be reached, and there a branch may carry one value at most.
fn body_trouble<R: wasmparser::WasmModuleResources>(
    wasm: &[u8],
    f: &mut wasmparser::FuncValidator<R>,
    body: &wasmparser::FunctionBody<'_>,
    p: &Parsed<'_>,
    work: &mut Work,
) -> Result<Option<String>, Refusal> {
    for local in body.get_locals_reader().map_err(invalid)? {
        if !is_number(local.map_err(invalid)?.1) {
            return Ok(Some("has a local that is no number".into()));
        }
    }
    f.read_locals(&mut body.get_binary_reader())
        .map_err(invalid)?;
    let locals = f.len_locals() as usize;
    let mut open: Vec<Open> = Vec::new();
    let mut live = true;
    let mut most = 0;
    let mut instructions = 0u64;
    let mut ops = body.get_operators_reader().map_err(invalid)?;
    while !ops.eof() {
        let offset = ops.original_position();
        let op = ops.read().map_err(invalid)?;
        if is_long(wasm, offset as usize, ops.original_position() as usize) {
            return Ok(Some(
                "names the memory in a way that the decoder doesn't know".into(),
            ));
        }
        if let Operator::Block {
            blockty: BlockType::Type(t),
        }
        | Operator::If {
            blockty: BlockType::Type(t),
        }
        | Operator::Loop {
            blockty: BlockType::Type(t),
        } = op
            && !is_number(t)
        {
            return Ok(Some("has a block whose result is no number".into()));
        }
        if live {
            most = most.max(locals + f.operand_stack_height() as usize + 1);
        }
        instructions += 1;
        match &op {
            Operator::Block { blockty } | Operator::If { blockty } => open.push(Open {
                carries: arity(*blockty, p).1,
                live,
            }),
            Operator::Loop { blockty } => open.push(Open {
                carries: arity(*blockty, p).0,
                live,
            }),
            Operator::Else => live = open.last().is_none_or(|o| o.live),
            Operator::End => live = open.pop().is_none_or(|o| o.live),
            Operator::CallIndirect { type_index, .. } => {
                if live
                    && p.tables
                        .first()
                        .is_some_and(|t| t.initial > MAX_CALLED_TABLE)
                {
                    return Ok(Some(format!(
                        "calls through a table of more than {MAX_CALLED_TABLE} places"
                    )));
                }
                work.called.insert(*type_index);
            }
            Operator::BrTable { targets } if targets.len() > MAX_BRANCHES => {
                return Ok(Some(format!(
                    "has a br_table of {} branches, more than {MAX_BRANCHES}",
                    targets.len()
                )));
            }
            Operator::Br { relative_depth } | Operator::BrIf { relative_depth }
                if live && carries(&open, *relative_depth) > 1 =>
            {
                return Ok(Some("has a branch that carries several values".into()));
            }
            Operator::BrTable { targets } if live => {
                for target in targets.targets().chain([Ok(targets.default())]) {
                    if carries(&open, target.map_err(invalid)?) > 1 {
                        return Ok(Some("has a branch that carries several values".into()));
                    }
                }
            }
            _ => {}
        }
        if matches!(
            op,
            Operator::Unreachable
                | Operator::Br { .. }
                | Operator::BrTable { .. }
                | Operator::Return
        ) {
            live = false;
        }
        f.op(offset, &op).map_err(invalid)?;
    }
    work.instructions += instructions;
    work.slots = work
        .slots
        .saturating_add(instructions.saturating_mul(most as u64));
    if most > MAX_FRAME {
        return Ok(Some(format!(
            "has a frame of {most} words, more than {MAX_FRAME}"
        )));
    }
    Ok(None)
}

/// These can only come up in a module that wasn't checked when it was stored, as can `is_long`.
fn is_number(ty: ValType) -> bool {
    matches!(
        ty,
        ValType::I32 | ValType::I64 | ValType::F32 | ValType::F64
    )
}

/// Whether the instruction names memory 0 as if there could be others: a load or store with bit 6 of its alignment set, or a `memory.size` or
/// `memory.grow` with more than one byte for the number. The interpreter's decoder takes neither.
fn is_long(wasm: &[u8], from: usize, to: usize) -> bool {
    match wasm.get(from..to) {
        Some([0x28..=0x3e, flags, ..]) => flags & 0x40 != 0,
        Some([0x3f | 0x40, rest @ ..]) => rest.len() != 1,
        _ => false,
    }
}

/// How many values a branch out of so many blocks carries. One out of the function carries its result, and there is one at most.
fn carries(open: &[Open], levels: u32) -> usize {
    open.iter()
        .rev()
        .nth(levels as usize)
        .map_or(0, |o| o.carries)
}

/// How many values a block takes and gives
fn arity(ty: BlockType, p: &Parsed<'_>) -> (usize, usize) {
    match ty {
        BlockType::Empty => (0, 0),
        BlockType::Type(_) => (0, 1),
        BlockType::FuncType(t) => p
            .types
            .get(t as usize)
            .map_or((0, 0), |t| (t.params().len(), t.results().len())),
    }
}

/// How much `wasmc` has to do. Three of its steps take time or room that a small module can make very large, so that every node would come to its time
/// limit when the module is stored. `README.md` has the measurements, and how far the real contracts stay below these limits.
#[derive(Default)]
struct Work {
    /// The types that indirect calls use
    called: BTreeSet<u32>,
    instructions: u64,
    /// The words of each frame times the function's instructions, summed up
    slots: u64,
}

impl Work {
    fn check(&self, p: &Parsed<'_>) -> Result<(), Refusal> {
        let table = p.tables.first().map_or(0, |t| t.initial);
        let limits = [
            (
                "the table's places for each type that is called through it",
                table.saturating_mul(self.called.len() as u64),
                MAX_PLACES,
            ),
            (
                "types times instructions",
                self.instructions.saturating_mul(p.types.len() as u64),
                MAX_SCAN,
            ),
            ("words of frames times instructions", self.slots, MAX_SLOTS),
        ];
        for (what, value, limit) in limits {
            if value > limit {
                return refuse(format!(
                    "it takes too long to compile: {what} are {value}, more than {limit}"
                ));
            }
        }
        Ok(())
    }
}
