//! Wasm to RIR. One forward pass, no optimization across blocks.
//!
//! Every live value has a fixed home slot: local `i` in slot `i`, operand-stack
//! position `k` in slot `locals + k`. Registers only cache values inside a block.
//! Before each terminator all live values are written home, so every path into a
//! block agrees on where values are.

use crate::isa::{Inst, Op, NUM_REGS};
use crate::module::*;
use std::collections::{BTreeMap, HashMap};
use wasmparser::{
    BlockType, ConstExpr, DataKind, ElementItems, ElementKind, ExternalKind, FuncToValidate, FunctionBody,
    Operator, Parser, TypeRef, ValType, ValidPayload, Validator, ValidatorResources, WasmFeatures,
};

type R<T> = Result<T, String>;

/// Instructions one Wasm operator may emit, besides writing the stack home and moving call operands.
const OP_MARGIN: usize = 40;

/// The Wasm features cosmwasm-vm accepts at upload.
pub fn wasm_features() -> WasmFeatures {
    WasmFeatures::MUTABLE_GLOBAL
        | WasmFeatures::SATURATING_FLOAT_TO_INT
        | WasmFeatures::SIGN_EXTENSION
        | WasmFeatures::MULTI_VALUE
        | WasmFeatures::FLOATS
        | WasmFeatures::REFERENCE_TYPES
        // Only the encoding of `call_indirect`, which the reference-types feature used to include.
        | WasmFeatures::CALL_INDIRECT_OVERLONG
        | WasmFeatures::GC_TYPES
}

/// The float library: Wasm compiled from `crates/softfloat`, which uses integers only.
pub const SOFTFLOAT_WASM: &[u8] = include_bytes!("softfloat.wasm");

/// Translates a Wasm module. The output still has to pass [`crate::validate`].
pub fn translate(wasm: &[u8], limits: &Limits) -> R<Module> {
    let mut t = Translator::new(limits);
    t.module(wasm)?;
    if !t.float_calls.is_empty() {
        t.link_softfloat()?;
    }
    if t.m.code.len() > limits.module_insts as usize {
        return Err("translated code exceeds the module instruction limit".into());
    }
    Ok(t.m)
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct Sig {
    params: Vec<ValType>,
    results: Vec<ValType>,
}

struct Translator<'l> {
    limits: &'l Limits,
    m: Module,
    /// Distinct signatures, in order of first use. The position is the RIR type index and tag.
    sigs: Vec<Sig>,
    sig_index: HashMap<Sig, u32>,
    /// Wasm function types. Only those used by a function or an indirect call become RIR types.
    types: Vec<Sig>,
    /// Wasm type index of each Wasm function, imports first.
    func_types: Vec<u32>,
    num_imports: u32,
    /// Wasm-defined functions start at this RIR index.
    func_base: u32,
    jump_entries: usize,
    /// Float helper name to the code positions of the calls that need its index.
    float_calls: BTreeMap<&'static str, Vec<usize>>,
}

impl<'l> Translator<'l> {
    fn new(limits: &'l Limits) -> Self {
        Translator {
            limits,
            m: Module { max_pages: limits.memory_pages, ..Default::default() },
            sigs: vec![],
            sig_index: HashMap::new(),
            types: vec![],
            func_types: vec![],
            num_imports: 0,
            func_base: 0,
            jump_entries: 0,
            float_calls: BTreeMap::new(),
        }
    }

    fn sig(&mut self, s: Sig) -> R<u32> {
        if let Some(i) = self.sig_index.get(&s) {
            return Ok(*i);
        }
        let i = self.sigs.len() as u32;
        let (params, results) = (s.params.len() as u32, s.results.len() as u32);
        if params > self.limits.params || results > self.limits.results {
            return Err("function signature exceeds limits".into());
        }
        self.m.types.push(Type { params, results, tag: i });
        self.sig_index.insert(s.clone(), i);
        self.sigs.push(s);
        Ok(i)
    }

    fn func_sig(&mut self, func: u32) -> R<u32> {
        let s = self.types[self.func_types[func as usize] as usize].clone();
        self.sig(s)
    }

    /// Translates one Wasm module.
    fn module(&mut self, wasm: &[u8]) -> R<()> {
        let mut validator = Validator::new_with_features(wasm_features());
        let mut bodies: Vec<(FuncToValidate<ValidatorResources>, FunctionBody)> = vec![];
        let mut exports = vec![];
        let mut elems: Vec<(u32, Vec<u32>)> = vec![];
        let mut table_size = 0u32;
        for payload in Parser::new(0).parse_all(wasm) {
            let payload = payload.map_err(|e| e.to_string())?;
            if let ValidPayload::Func(f, b) = validator.payload(&payload).map_err(|e| e.to_string())? {
                bodies.push((f, b));
            }
            use wasmparser::Payload::*;
            match payload {
                TypeSection(s) => {
                    for t in s.into_iter_err_on_gc_types() {
                        let t = t.map_err(|e| e.to_string())?;
                        let sig = Sig { params: t.params().to_vec(), results: t.results().to_vec() };
                        if sig.params.iter().chain(&sig.results).any(|t| !is_num(*t)) {
                            return Err("reference types are not supported".into());
                        }
                        self.types.push(sig);
                    }
                }
                ImportSection(s) => {
                    for i in s.into_imports() {
                        let i = i.map_err(|e| e.to_string())?;
                        let TypeRef::Func(t) = i.ty else { return Err("only functions can be imported".into()) };
                        let sig = &self.types[t as usize];
                        let (params, results) = (sig.params.len() as u32, sig.results.len() as u32);
                        if params > 6 || results > 1 {
                            return Err("unsupported import signature".into());
                        }
                        self.func_types.push(t);
                        self.num_imports += 1;
                        self.m.imports.push(Import {
                            name: format!("{}.{}", i.module, i.name),
                            params,
                            results,
                        });
                    }
                }
                FunctionSection(s) => {
                    for t in s {
                        self.func_types.push(t.map_err(|e| e.to_string())?);
                    }
                }
                TableSection(s) => {
                    if s.count() > 1 {
                        return Err("more than one table".into());
                    }
                    for t in s {
                        let t = t.map_err(|e| e.to_string())?;
                        if !matches!(t.init, wasmparser::TableInit::RefNull) || !t.ty.element_type.is_func_ref() {
                            return Err("unsupported table".into());
                        }
                        if t.ty.initial > self.limits.table_entries as u64 {
                            return Err("table limit".into());
                        }
                        table_size = t.ty.initial as u32;
                    }
                }
                MemorySection(s) => {
                    for m in s {
                        let m = m.map_err(|e| e.to_string())?;
                        if m.initial > self.limits.memory_pages as u64 {
                            return Err("memory limit".into());
                        }
                        self.m.min_pages = m.initial as u32;
                        self.m.max_pages = m.maximum.unwrap_or(u64::MAX).min(self.limits.memory_pages as u64) as u32;
                    }
                }
                GlobalSection(s) => {
                    for g in s {
                        let g = g.map_err(|e| e.to_string())?;
                        if !is_num(g.ty.content_type) {
                            return Err("reference types are not supported".into());
                        }
                        let v = self.const_expr(&g.init_expr)?;
                        self.m.globals.push(v);
                    }
                }
                ExportSection(s) => {
                    for e in s {
                        let e = e.map_err(|e| e.to_string())?;
                        if e.kind == ExternalKind::Func {
                            exports.push((e.name.to_string(), e.index));
                        }
                    }
                }
                StartSection { .. } => return Err("start functions are not supported".into()),
                ElementSection(s) => {
                    for e in s {
                        let e = e.map_err(|e| e.to_string())?;
                        let ElementKind::Active { offset_expr, .. } = e.kind else {
                            return Err("only active element segments are supported".into());
                        };
                        let offset = self.const_expr(&offset_expr)? as u32;
                        let ElementItems::Functions(fs) = e.items else {
                            return Err("element expressions are not supported".into());
                        };
                        let fs = fs.into_iter().collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
                        elems.push((offset, fs));
                    }
                }
                DataSection(s) => {
                    for d in s {
                        let d = d.map_err(|e| e.to_string())?;
                        let DataKind::Active { offset_expr, .. } = d.kind else {
                            return Err("only active data segments are supported".into());
                        };
                        let offset = self.const_expr(&offset_expr)? as u32;
                        if offset as u64 + d.data.len() as u64 > self.m.min_pages as u64 * PAGE {
                            return Err("data segment outside initial memory".into());
                        }
                        self.m.data.push(Data { offset, bytes: d.data.to_vec() });
                    }
                }
                _ => {}
            }
        }
        self.func_base = self.m.funcs.len() as u32;
        let mut allocs = Default::default();
        for (n, (f, body)) in bodies.into_iter().enumerate() {
            let ty = self.func_sig(self.num_imports + n as u32)?;
            let mut v = f.into_validator(allocs);
            FuncTranslator::translate(self, ty, &mut v, body)?;
            allocs = v.into_allocations();
        }

        // Imports that are exported or stored in the table need a real function.
        let mut wrappers = BTreeMap::new();
        self.m.table = vec![NULL_FUNC; table_size as usize];
        for (offset, fs) in elems {
            let end = offset as u64 + fs.len() as u64;
            if end > table_size as u64 {
                return Err("element segment out of range".into());
            }
            for (k, f) in fs.into_iter().enumerate() {
                self.m.table[offset as usize + k] = self.func_ref(f, &mut wrappers)?;
            }
        }
        for (name, f) in exports {
            let f = self.func_ref(f, &mut wrappers)?;
            self.m.exports.push((name, f));
        }
        Ok(())
    }

    /// RIR index of a Wasm function, making a wrapper if it is an import.
    fn func_ref(&mut self, f: u32, wrappers: &mut BTreeMap<u32, u32>) -> R<u32> {
        if f >= self.num_imports {
            return Ok(self.func_base + f - self.num_imports);
        }
        if let Some(w) = wrappers.get(&f) {
            return Ok(*w);
        }
        let ty = self.func_sig(f)?;
        let Type { params, results, .. } = self.m.types[ty as usize];
        let start = self.m.code.len();
        for p in 0..params {
            self.m.code.push(Inst::new(Op::SlotGet, p as u8, 0, 0, p));
        }
        self.m.code.push(Inst::new(Op::Host, 0, 0, 0, f));
        let b0 = (self.m.code.len() - start) as u32;
        if results == 1 {
            self.m.code.push(Inst::new(Op::SlotSet, 0, 0, 0, 0));
        }
        self.m.code.push(Inst::new(Op::Ret, 0, 0, 0, 0));
        self.m.funcs.push(Func { ty, slots: params.max(results), outs: 0, blocks: vec![b0, results + 1] });
        let w = self.m.funcs.len() as u32 - 1;
        wrappers.insert(f, w);
        Ok(w)
    }

    fn const_expr(&self, e: &ConstExpr) -> R<u64> {
        let mut r = e.get_operators_reader();
        let v = match r.read().map_err(|e| e.to_string())? {
            Operator::I32Const { value } => value as u32 as u64,
            Operator::I64Const { value } => value as u64,
            Operator::F32Const { value } => value.bits() as u64,
            Operator::F64Const { value } => value.bits(),
            Operator::GlobalGet { global_index } => self.m.globals[global_index as usize],
            _ => return Err("unsupported constant expression".into()),
        };
        match r.read().map_err(|e| e.to_string())? {
            Operator::End => Ok(v),
            _ => Err("unsupported constant expression".into()),
        }
    }

    /// Appends the float functions that are used, and points the calls at them.
    fn link_softfloat(&mut self) -> R<()> {
        let mut lib = Translator::new(self.limits);
        lib.module(SOFTFLOAT_WASM)?;
        let base = self.m.funcs.len() as u32;
        let code_base = self.m.code.len();
        let table_base = self.m.jump_tables.len() as u32;
        // Library functions never call each other, so each can be linked alone.
        let mut starts = vec![(0usize, 0usize)];
        let mut tables = 0;
        let mut pc = 0;
        for f in &lib.m.funcs {
            let end = pc + f.blocks.iter().sum::<u32>() as usize;
            tables += lib.m.code[pc..end].iter().filter(|i| i.op == Op::BrTable).count();
            pc = end;
            starts.push((pc, tables));
        }
        let calls = std::mem::take(&mut self.float_calls);
        let mut table_shift = table_base;
        for (k, (name, sites)) in calls.into_iter().enumerate() {
            let f = lib.m.export(name).ok_or_else(|| format!("float library lacks {name}"))? as usize;
            let sig = lib.sigs[lib.m.funcs[f].ty as usize].clone();
            let ty = self.sig(sig)?;
            self.m.funcs.push(Func { ty, ..lib.m.funcs[f].clone() });
            let ((c0, t0), (c1, t1)) = (starts[f], starts[f + 1]);
            for inst in &lib.m.code[c0..c1] {
                let mut inst = *inst;
                match inst.op {
                    Op::BrTable => inst.imm = inst.imm - t0 as u32 + table_shift,
                    // The functions share the caller's instance, so they must not touch its state.
                    Op::Call | Op::CallInd | Op::Host | Op::GlobalGet | Op::GlobalSet => {
                        return Err(format!("{name} is not self-contained"));
                    }
                    op if op as u8 >= Op::Ld8U as u8 && op as u8 <= Op::MemFill as u8 => {
                        return Err(format!("{name} uses memory"));
                    }
                    _ => {}
                }
                self.m.code.push(inst);
            }
            self.m.jump_tables.extend_from_slice(&lib.m.jump_tables[t0..t1]);
            table_shift += (t1 - t0) as u32;
            for s in sites {
                debug_assert!(s < code_base);
                self.m.code[s].imm = base + k as u32;
            }
        }
        Ok(())
    }
}

fn is_num(t: ValType) -> bool {
    matches!(t, ValType::I32 | ValType::I64 | ValType::F32 | ValType::F64)
}

/// Where the value of an operand-stack entry is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Val {
    /// In its home slot.
    Home,
    Reg(u8),
    /// Not materialized yet.
    Const(u64),
    /// Still equal to this local.
    Local(u32),
}

#[derive(Clone, Copy, Default)]
struct Reg {
    /// Stack entries that live here, plus uses by the operator being translated.
    refs: u32,
    /// Local whose current value this register also holds.
    local: Option<u32>,
    last_use: u32,
}

/// A place that needs the index of a block that does not exist yet.
#[derive(Clone, Copy)]
enum Patch {
    Inst(usize),
    Table(usize, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Block,
    Loop { header: u32 },
    If,
}

struct Label {
    kind: Kind,
    /// Operand-stack height below the block's parameters.
    height: usize,
    params: usize,
    results: usize,
    patches: Vec<Patch>,
    /// The branch taken when an `if` condition is false.
    else_patch: Option<Patch>,
}

struct FuncTranslator<'t, 'l> {
    t: &'t mut Translator<'l>,
    locals: u32,
    results: usize,
    outs: u32,
    max_height: usize,
    stack: Vec<Val>,
    /// Entries below this height are known to be home. Keeps scans of the stack short:
    /// the entries above it are bounded by the block instruction limit.
    clean: usize,
    regs: [Reg; NUM_REGS as usize],
    clock: u32,
    labels: Vec<Label>,
    /// Finished blocks.
    blocks: Vec<u32>,
    /// Code position where the open block starts.
    block_start: usize,
    reachable: bool,
    /// Nesting depth of blocks opened inside unreachable code.
    skipped: u32,
}

impl<'t, 'l> FuncTranslator<'t, 'l> {
    fn translate(
        t: &'t mut Translator<'l>,
        ty: u32,
        v: &mut wasmparser::FuncValidator<ValidatorResources>,
        body: FunctionBody,
    ) -> R<()> {
        let err = |e: wasmparser::BinaryReaderError| e.to_string();
        let mut reader = body.get_binary_reader();
        v.read_locals(&mut reader).map_err(err)?;
        let locals = v.len_locals();
        if locals > t.limits.frame_cells {
            return Err("too many locals".into());
        }
        let Type { params, results, .. } = t.m.types[ty as usize];
        let block_start = t.m.code.len();
        let mut f = FuncTranslator {
            t,
            locals,
            results: results as usize,
            outs: 0,
            max_height: 0,
            stack: vec![],
            clean: 0,
            regs: Default::default(),
            clock: 0,
            labels: vec![Label {
                kind: Kind::Block,
                height: 0,
                params: 0,
                results: results as usize,
                patches: vec![],
                else_patch: None,
            }],
            blocks: vec![],
            block_start,
            reachable: true,
            skipped: 0,
        };
        let mut ops = body.get_operators_reader().map_err(err)?;
        while !ops.eof() {
            let (op, offset) = ops.read_with_offset().map_err(err)?;
            v.op(offset, &op).map_err(err)?;
            f.op(&op)?;
            f.check_size()?;
            f.max_height = f.max_height.max(f.stack.len());
            debug_assert!(!f.reachable || f.stack.len() == v.operand_stack_height() as usize);
        }
        ops.finish().map_err(err)?;
        let slots = (f.locals as usize + f.max_height).max(params.max(results) as usize);
        let (outs, blocks) = (f.outs, f.blocks);
        if slots + outs as usize > t.limits.frame_cells as usize {
            return Err("frame limit".into());
        }
        t.m.funcs.push(Func { ty, slots: slots as u32, outs, blocks });
        Ok(())
    }

    // ---- Emission ----

    fn emit(&mut self, i: Inst) {
        self.t.m.code.push(i);
    }

    fn cur_len(&self) -> usize {
        self.t.m.code.len() - self.block_start
    }

    fn check_size(&self) -> R<()> {
        if self.t.m.code.len() > self.t.limits.module_insts as usize {
            return Err("translated code exceeds the module instruction limit".into());
        }
        if self.stack.len() > self.t.limits.frame_cells as usize {
            return Err("frame limit".into());
        }
        Ok(())
    }

    /// Index the block being built will get.
    fn cur_block(&self) -> u32 {
        self.blocks.len() as u32
    }

    /// Ends the open block. The caller has already written live values home.
    fn terminate(&mut self, i: Inst) {
        debug_assert!(i.op.is_terminator());
        self.emit(i);
        self.blocks.push(self.cur_len() as u32);
        self.block_start = self.t.m.code.len();
        // Registers carry nothing across blocks.
        self.regs = Default::default();
        debug_assert!(self.stack.iter().all(|v| *v == Val::Home));
    }

    fn patch(&mut self, p: Patch, block: u32) {
        match p {
            Patch::Inst(i) => self.t.m.code[i].imm = block,
            Patch::Table(t, k) => self.t.m.jump_tables[t][k] = block,
        }
    }

    /// Starts a new block if the open one might overflow while emitting `extra` more instructions.
    fn reserve(&mut self, extra: usize) {
        let pending = self.stack[self.clean..].iter().filter(|v| **v != Val::Home).count();
        if self.cur_len() + 3 * pending + extra + OP_MARGIN > self.t.limits.block_insts as usize {
            self.flush();
            self.jump_next();
        }
    }

    fn jump_next(&mut self) {
        let next = self.cur_block() + 1;
        self.terminate(Inst::new(Op::Jmp, 0, 0, 0, next));
    }

    // ---- Registers ----

    fn home(&self, k: usize) -> u32 {
        self.locals + k as u32
    }

    fn touch(&mut self, r: u8) {
        self.clock += 1;
        self.regs[r as usize].last_use = self.clock;
    }

    /// Returns a register with one reference held by the caller.
    fn alloc(&mut self) -> u8 {
        let free = (0..NUM_REGS)
            .filter(|r| self.regs[*r as usize].refs == 0)
            // An empty register first, then the least recently used cached local.
            .min_by_key(|r| (self.regs[*r as usize].local.is_some(), self.regs[*r as usize].last_use, *r));
        let r = free.unwrap_or_else(|| self.spill());
        self.regs[r as usize] = Reg { refs: 1, ..Default::default() };
        self.touch(r);
        r
    }

    /// Frees a register by writing the deepest stack entries that use it home.
    fn spill(&mut self) -> u8 {
        for k in self.clean..self.stack.len() {
            let Val::Reg(r) = self.stack[k] else { continue };
            let users: Vec<usize> = (k..self.stack.len()).filter(|j| self.stack[*j] == Val::Reg(r)).collect();
            if users.len() as u32 != self.regs[r as usize].refs {
                continue; // also used by the current operator
            }
            for j in users {
                self.write_home(j);
            }
            return r;
        }
        unreachable!("an operator uses fewer than ten registers");
    }

    fn release(&mut self, r: u8) {
        self.regs[r as usize].refs -= 1;
    }

    fn load_const(&mut self, r: u8, v: u64) {
        self.emit(Inst::new(Op::Li, r, 0, 0, v as u32));
        if v as u32 as i32 as i64 as u64 != v {
            self.emit(Inst::new(Op::Lih, r, 0, 0, (v >> 32) as u32));
        }
    }

    /// Brings a value popped from (or at) stack position `k` into a register. The caller holds a reference.
    fn to_reg(&mut self, v: Val, k: usize) -> u8 {
        match v {
            Val::Reg(r) => {
                self.touch(r);
                r
            }
            Val::Home => {
                let r = self.alloc();
                let s = self.home(k);
                self.emit(Inst::new(Op::SlotGet, r, 0, 0, s));
                r
            }
            Val::Const(c) => {
                let r = self.alloc();
                self.load_const(r, c);
                r
            }
            Val::Local(l) => {
                if let Some(r) = self.cached(l) {
                    self.regs[r as usize].refs += 1;
                    self.touch(r);
                    return r;
                }
                let r = self.alloc();
                self.emit(Inst::new(Op::SlotGet, r, 0, 0, l));
                self.regs[r as usize].local = Some(l);
                r
            }
        }
    }

    fn cached(&self, l: u32) -> Option<u8> {
        (0..NUM_REGS).find(|r| self.regs[*r as usize].local == Some(l))
    }

    /// Writes stack entry `k` to its home slot.
    fn write_home(&mut self, k: usize) {
        let v = self.stack[k];
        if v == Val::Home {
            return;
        }
        let s = self.home(k);
        self.write_slot(v, k, s);
        self.stack[k] = Val::Home;
    }

    /// Consumes a value and stores it in slot `s`.
    fn write_slot(&mut self, v: Val, k: usize, s: u32) {
        let r = self.to_reg(v, k);
        self.emit(Inst::new(Op::SlotSet, 0, r, 0, s));
        self.release(r);
    }

    /// Writes the whole operand stack home.
    fn flush(&mut self) {
        // Registers first: this frees them for loading constants and locals.
        for k in self.clean..self.stack.len() {
            if matches!(self.stack[k], Val::Reg(_)) {
                self.write_home(k);
            }
        }
        for k in self.clean..self.stack.len() {
            self.write_home(k);
        }
        self.clean = self.stack.len();
    }

    // ---- Operand stack ----

    fn push_reg(&mut self, r: u8) {
        self.stack.push(Val::Reg(r));
    }

    fn pop(&mut self) -> Val {
        let v = self.stack.pop().unwrap();
        self.clean = self.clean.min(self.stack.len());
        v
    }

    fn shrink(&mut self, height: usize) {
        self.stack.truncate(height);
        self.clean = self.clean.min(height);
    }

    fn pop_reg(&mut self) -> u8 {
        let v = self.pop();
        let k = self.stack.len();
        self.to_reg(v, k)
    }

    /// a = op(b, c)
    fn abc(&mut self, op: Op, b: u8, c: u8) {
        self.release(b);
        self.release(c);
        let a = self.alloc_dst();
        self.emit(Inst::new(op, a, b, c, 0));
        self.push_reg(a);
    }

    fn abi(&mut self, op: Op, b: u8, imm: u32) {
        self.release(b);
        let a = self.alloc_dst();
        self.emit(Inst::new(op, a, b, 0, imm));
        self.push_reg(a);
    }

    /// Allocates a destination. It may reuse an operand that was just released, because
    /// instructions read all operands before writing. Spills only read registers.
    fn alloc_dst(&mut self) -> u8 {
        self.alloc()
    }

    fn unary(&mut self, op: Op) {
        let b = self.pop_reg();
        self.abi(op, b, 0);
    }

    fn binary(&mut self, op: Op) {
        let c = self.pop_reg();
        let b = self.pop_reg();
        self.abc(op, b, c);
    }

    /// The constant on top of the stack as an immediate, if the instruction can encode it.
    fn top_imm(&self, wide: bool) -> Option<u32> {
        match self.stack.last() {
            Some(Val::Const(c)) if !wide || *c as u32 as i32 as i64 as u64 == *c => Some(*c as u32),
            _ => None,
        }
    }

    /// Binary operator with an immediate form. `commutes` allows a constant on either side.
    fn binary_imm(&mut self, op: Op, op_imm: Op, wide: bool, commutes: bool) {
        let n = self.stack.len();
        if commutes && matches!(self.stack[n - 2], Val::Const(_)) && !matches!(self.stack[n - 1], Val::Const(_) | Val::Home)
        {
            // Entries that are not home can trade places freely.
            self.stack.swap(n - 1, n - 2);
        }
        if let Some(imm) = self.top_imm(wide) {
            self.pop();
            let b = self.pop_reg();
            self.abi(op_imm, b, imm);
        } else {
            self.binary(op);
        }
    }

    /// Comparison. `swap` exchanges the operands, so `gt` and `ge` reuse `lt` and `le`.
    fn compare(&mut self, op: Op, swap: bool, op_imm: Option<Op>, wide: bool) {
        if let (Some(op_imm), Some(imm)) = (op_imm, self.top_imm(wide)) {
            self.pop();
            let b = self.pop_reg();
            return self.abi(op_imm, b, imm);
        }
        let c = self.pop_reg();
        let b = self.pop_reg();
        if swap {
            self.abc(op, c, b)
        } else {
            self.abc(op, b, c)
        }
    }

    fn zero_extend(&mut self) {
        let b = self.pop_reg();
        self.abi(Op::AddIW, b, 0);
    }

    fn load(&mut self, op: Op, off: u64, narrow: bool) {
        let b = self.pop_reg();
        self.abi(op, b, off as u32);
        if narrow {
            // Signed loads extend to 64 bits, but i32 values are kept zero-extended.
            self.zero_extend();
        }
    }

    fn store(&mut self, op: Op, off: u64) {
        let c = self.pop_reg();
        let b = self.pop_reg();
        self.emit(Inst::new(op, 0, b, c, off as u32));
        self.release(b);
        self.release(c);
    }

    fn local_set(&mut self, l: u32, keep: bool) {
        let v = self.pop();
        let k = self.stack.len();
        if v != Val::Local(l) {
            // Stack entries that still refer to the old value need their own copy.
            if self.stack[self.clean..].contains(&Val::Local(l)) {
                let old = self.to_reg(Val::Local(l), 0);
                for j in self.clean..k {
                    if self.stack[j] == Val::Local(l) {
                        self.regs[old as usize].refs += 1;
                        self.stack[j] = Val::Reg(old);
                    }
                }
                self.release(old);
            }
            let r = self.to_reg(v, k);
            if let Some(old) = self.cached(l) {
                self.regs[old as usize].local = None;
            }
            self.emit(Inst::new(Op::SlotSet, 0, r, 0, l));
            self.regs[r as usize].local = Some(l);
            self.release(r);
        }
        if keep {
            // The home slot of a kept value must still be written before a terminator.
            self.stack.push(Val::Local(l));
        }
    }

    // ---- Control ----

    fn block_type(&self, bt: BlockType) -> R<(usize, usize)> {
        let (p, r) = match bt {
            BlockType::Empty => (0, 0),
            BlockType::Type(_) => (0, 1),
            BlockType::FuncType(i) => {
                let t = &self.t.types[i as usize];
                (t.params.len(), t.results.len())
            }
        };
        if p.max(r) > self.t.limits.params as usize {
            return Err("too many block parameters or results".into());
        }
        Ok((p, r))
    }

    fn push_label(&mut self, kind: Kind, bt: BlockType) -> R<()> {
        let (params, results) = self.block_type(bt)?;
        let height = self.stack.len() - params;
        self.labels.push(Label { kind, height, params, results, patches: vec![], else_patch: None });
        Ok(())
    }

    /// Number of values a branch to the label carries, and the height they go to.
    fn branch_shape(&self, label: usize) -> (usize, usize) {
        let l = &self.labels[label];
        (if matches!(l.kind, Kind::Loop { .. }) { l.params } else { l.results }, l.height)
    }

    fn is_function_label(&self, label: usize) -> bool {
        label == 0
    }

    fn target(&mut self, label: usize, p: Patch) {
        match self.labels[label].kind {
            Kind::Loop { header } => self.patch(p, header),
            _ => self.labels[label].patches.push(p),
        }
    }

    /// Copies the top `n` values down to the home slots starting at `height`, and drops
    /// everything between. Copying in ascending order never overwrites a later source.
    /// Entries give up their registers as they are copied, so a spill cannot write to a
    /// slot that already holds a moved value.
    fn move_down(&mut self, n: usize, height: usize) {
        let from = self.stack.len() - n;
        for k in height.max(self.clean.min(from))..from {
            if let Val::Reg(r) = std::mem::replace(&mut self.stack[k], Val::Home) {
                self.release(r);
            }
        }
        for j in 0..n {
            let v = std::mem::replace(&mut self.stack[from + j], Val::Home);
            if v == Val::Home && from == height {
                continue;
            }
            let dst = self.home(height + j);
            self.write_slot(v, from + j, dst);
        }
    }

    /// Leaves for `label` from the open block, whose state is discarded.
    fn branch(&mut self, label: usize) {
        if self.is_function_label(label) {
            return self.ret();
        }
        let (n, height) = self.branch_shape(label);
        // Values below the label stay live at the target.
        for k in self.clean..height {
            self.write_home(k);
        }
        self.move_down(n, height);
        self.drop_registers();
        let at = self.t.m.code.len();
        self.terminate(Inst::new(Op::Jmp, 0, 0, 0, 0));
        self.target(label, Patch::Inst(at));
    }

    fn ret(&mut self) {
        let n = self.results;
        if n == 1 {
            let r = self.pop_reg();
            self.emit(Inst::new(Op::SlotSet, 0, r, 0, 0));
            self.release(r);
        } else if n > 1 {
            // Result slots can overlap locals that stack entries refer to.
            self.flush();
            let from = self.stack.len() - n;
            for j in 0..n {
                self.write_slot(Val::Home, from + j, j as u32);
            }
        }
        self.drop_registers();
        self.terminate(Inst::new(Op::Ret, 0, 0, 0, 0));
    }

    /// Forgets stack entries held in registers. Only used where the stack is about to be discarded.
    fn drop_registers(&mut self) {
        self.stack[self.clean..].fill(Val::Home);
        self.clean = self.stack.len();
    }

    fn set_unreachable(&mut self) {
        self.reachable = false;
        self.skipped = 0;
    }

    /// Pops a condition and flushes. Returns a branch instruction that is taken when the
    /// condition is `sense`. A comparison made by the last instruction is folded into it.
    fn condition(&mut self, sense: bool) -> Inst {
        let v = self.pop();
        let mut fused = None;
        if let Val::Reg(r) = v {
            let last = (self.cur_len() > 0).then(|| *self.t.m.code.last().unwrap());
            if let Some(i) = last {
                if i.a == r && self.regs[r as usize].refs == 1 {
                    fused = fuse(i, sense);
                }
            }
        }
        let mut br = match fused {
            Some(br) => {
                let Val::Reg(r) = v else { unreachable!() };
                self.t.m.code.pop();
                self.regs[r as usize] = Reg::default();
                // The operands are intact once the comparison is gone. Hold them during the flush.
                self.regs[br.b as usize].refs += 1;
                if br.op.fmt() == crate::isa::Fmt::BrBC {
                    self.regs[br.c as usize].refs += 1;
                }
                br
            }
            None => {
                let k = self.stack.len();
                let r = self.to_reg(v, k);
                Inst::new(if sense { Op::BrNz } else { Op::BrZ }, 0, r, 0, 0)
            }
        };
        self.flush();
        br.imm = 0;
        br
    }

    fn br_if(&mut self, label: usize) {
        let (n, height) = self.branch_shape(label);
        // Values already sit where the target expects them.
        let direct = !self.is_function_label(label) && (n == 0 || self.stack.len() - 1 - n == height);
        if direct {
            let br = self.condition(true);
            let at = self.t.m.code.len();
            self.terminate(br);
            self.target(label, Patch::Inst(at));
        } else {
            // Skip over a block that copies the values and jumps.
            let mut br = self.condition(false);
            br.imm = self.cur_block() + 2;
            self.terminate(br);
            let saved = self.stack.len();
            self.branch(label);
            self.stack.resize(saved, Val::Home);
        }
    }

    fn br_table(&mut self, targets: &[usize]) -> R<()> {
        let idx = self.pop_reg();
        self.flush();
        let table = self.t.m.jump_tables.len();
        self.t.jump_entries += targets.len();
        if self.t.jump_entries > self.t.limits.jump_entries as usize {
            return Err("jump table limit".into());
        }
        self.t.m.jump_tables.push(vec![0; targets.len()]);
        self.terminate(Inst::new(Op::BrTable, 0, idx, 0, table as u32));
        // Targets that need copies get one small block each.
        let mut copies: HashMap<usize, u32> = HashMap::new();
        for (k, &label) in targets.iter().enumerate() {
            let (n, height) = self.branch_shape(label);
            let p = Patch::Table(table, k);
            if !self.is_function_label(label) && (n == 0 || self.stack.len() - n == height) {
                self.target(label, p);
                continue;
            }
            let block = match copies.get(&label) {
                Some(b) => *b,
                None => {
                    let b = self.cur_block();
                    let saved = self.stack.len();
                    self.branch(label);
                    self.stack.resize(saved, Val::Home);
                    self.check_size()?;
                    copies.insert(label, b);
                    b
                }
            };
            self.patch(p, block);
        }
        Ok(())
    }

    /// Makes the current position the start of a block that other blocks can branch to.
    fn start_target(&mut self) -> u32 {
        // An empty open block can be used as is, unless it is the function entry.
        if self.cur_len() > 0 || self.blocks.is_empty() {
            self.flush();
            self.jump_next();
        } else {
            self.flush();
            if self.cur_len() > 0 {
                self.jump_next();
            }
        }
        self.cur_block()
    }

    fn reset_stack(&mut self, height: usize) {
        self.shrink(height);
        self.stack.resize(height, Val::Home);
        self.max_height = self.max_height.max(height);
    }

    fn else_(&mut self) {
        let label = self.labels.len() - 1;
        if self.reachable {
            self.branch(label);
        }
        let l = &mut self.labels[label];
        let (height, p) = (l.height + l.params, l.else_patch.take());
        self.reset_stack(height);
        let block = self.cur_block();
        // The patch is missing only if the `if` itself is unreachable, which is skipped before.
        self.patch(p.unwrap(), block);
        self.reachable = true;
    }

    fn end(&mut self) {
        let label = self.labels.len() - 1;
        if label == 0 {
            // Branches to the function label return directly.
            if self.reachable {
                self.ret();
            }
            self.labels.pop();
            self.reachable = false;
            return;
        }
        let mut l = self.labels.pop().unwrap();
        l.patches.extend(l.else_patch);
        if !l.patches.is_empty() {
            if self.reachable {
                self.flush();
                self.jump_next();
            }
            let block = self.cur_block();
            for p in l.patches {
                self.patch(p, block);
            }
            self.reset_stack(l.height);
            self.reset_stack(l.height + l.results);
            self.reachable = true;
        }
    }

    // ---- Calls ----

    fn call_args(&mut self, ty: u32) -> usize {
        let t = self.t.m.types[ty as usize];
        self.outs = self.outs.max(t.params).max(t.results);
        let from = self.stack.len() - t.params as usize;
        for j in 0..t.params as usize {
            let v = self.stack[from + j];
            let r = self.to_reg(v, from + j);
            self.emit(Inst::new(Op::OutSet, 0, r, 0, j as u32));
            self.release(r);
            self.stack[from + j] = Val::Home;
        }
        self.shrink(from);
        t.results as usize
    }

    fn call_results(&mut self, n: usize) {
        for j in 0..n {
            let r = self.alloc();
            self.emit(Inst::new(Op::OutGet, r, 0, 0, j as u32));
            self.push_reg(r);
        }
    }

    fn call(&mut self, func: u32, ty: u32) {
        let n = self.call_args(ty);
        self.flush();
        self.terminate(Inst::new(Op::Call, 0, 0, 0, func));
        self.call_results(n);
    }

    fn call_import(&mut self, import: u32) {
        let Import { params, results, .. } = self.t.m.imports[import as usize];
        self.flush();
        let from = self.stack.len() - params as usize;
        for j in 0..params as usize {
            let s = self.home(from + j);
            self.emit(Inst::new(Op::SlotGet, j as u8, 0, 0, s));
        }
        self.shrink(from);
        self.terminate(Inst::new(Op::Host, 0, 0, 0, import));
        if results == 1 {
            self.regs[0].refs = 1;
            self.touch(0);
            self.push_reg(0);
        }
    }

    fn float(&mut self, name: &'static str, params: &[ValType], result: ValType) -> R<()> {
        let ty = self.t.sig(Sig { params: params.to_vec(), results: vec![result] })?;
        self.call(0, ty);
        // The call is the last instruction before the result was fetched.
        let site = self.block_start - 1;
        self.t.float_calls.entry(name).or_default().push(site);
        Ok(())
    }

    fn op(&mut self, op: &Operator) -> R<()> {
        use Operator as W;
        if !self.reachable {
            match op {
                W::Block { .. } | W::Loop { .. } | W::If { .. } => self.skipped += 1,
                W::Else if self.skipped == 0 => self.else_(),
                W::End if self.skipped == 0 => self.end(),
                W::End => self.skipped -= 1,
                _ => {}
            }
            return Ok(());
        }
        let extra = match op {
            W::Call { function_index } => {
                self.t.types[self.t.func_types[*function_index as usize] as usize].params.len() as u32
            }
            W::CallIndirect { type_index, .. } => self.t.types[*type_index as usize].params.len() as u32,
            W::Br { relative_depth } => self.branch_shape(self.labels.len() - 1 - *relative_depth as usize).0 as u32,
            W::Return => self.results as u32,
            W::End | W::Else => self.labels.last().unwrap().results as u32,
            _ => 0,
        };
        self.reserve(3 * extra as usize);

        const I32: ValType = ValType::I32;
        const I64: ValType = ValType::I64;
        const F32: ValType = ValType::F32;
        const F64: ValType = ValType::F64;
        macro_rules! fl {
            ($name:literal, $($p:ident)*, $r:ident) => {
                self.float($name, &[$($p),*], $r)?
            };
        }
        match op {
            W::Nop => {}
            W::Unreachable => {
                self.drop_registers();
                self.terminate(Inst::new(Op::Trap, 0, 0, 0, 7));
                self.set_unreachable();
            }
            W::Block { blockty } => self.push_label(Kind::Block, *blockty)?,
            W::Loop { blockty } => {
                let header = self.start_target();
                self.push_label(Kind::Loop { header }, *blockty)?;
            }
            W::If { blockty } => {
                let br = self.condition(false);
                let at = self.t.m.code.len();
                self.terminate(br);
                self.push_label(Kind::If, *blockty)?;
                self.labels.last_mut().unwrap().else_patch = Some(Patch::Inst(at));
            }
            W::Else => self.else_(),
            W::End => self.end(),
            W::Br { relative_depth } => {
                self.branch(self.labels.len() - 1 - *relative_depth as usize);
                self.set_unreachable();
            }
            W::BrIf { relative_depth } => self.br_if(self.labels.len() - 1 - *relative_depth as usize),
            W::BrTable { targets } => {
                let mut ts = vec![];
                for t in targets.targets() {
                    ts.push(self.labels.len() - 1 - t.map_err(|e| e.to_string())? as usize);
                }
                ts.push(self.labels.len() - 1 - targets.default() as usize);
                self.br_table(&ts)?;
                self.set_unreachable();
            }
            W::Return => {
                self.ret();
                self.set_unreachable();
            }
            W::Call { function_index } => {
                let f = *function_index;
                if f < self.t.num_imports {
                    self.call_import(f);
                } else {
                    let ty = self.t.func_sig(f)?;
                    self.call(self.t.func_base + f - self.t.num_imports, ty);
                }
            }
            W::CallIndirect { type_index, .. } => {
                let s = self.t.types[*type_index as usize].clone();
                let ty = self.t.sig(s)?;
                let idx = self.pop_reg();
                let n = self.call_args(ty);
                self.flush();
                self.release(idx);
                self.terminate(Inst::new(Op::CallInd, 0, idx, 0, ty));
                self.call_results(n);
            }
            W::Drop => {
                if let Val::Reg(r) = self.pop() {
                    self.release(r);
                }
            }
            W::Select => {
                let d = self.pop_reg();
                let c = self.pop_reg();
                let b = self.pop_reg();
                for r in [b, c, d] {
                    self.release(r);
                }
                let a = self.alloc_dst();
                self.emit(Inst { d, ..Inst::new(Op::Select, a, b, c, 0) });
                self.push_reg(a);
            }
            W::LocalGet { local_index } => self.stack.push(Val::Local(*local_index)),
            W::LocalSet { local_index } => self.local_set(*local_index, false),
            W::LocalTee { local_index } => self.local_set(*local_index, true),
            W::GlobalGet { global_index } => {
                let a = self.alloc();
                self.emit(Inst::new(Op::GlobalGet, a, 0, 0, *global_index));
                self.push_reg(a);
            }
            W::GlobalSet { global_index } => {
                let b = self.pop_reg();
                self.emit(Inst::new(Op::GlobalSet, 0, b, 0, *global_index));
                self.release(b);
            }

            W::I32Load { memarg } | W::F32Load { memarg } | W::I64Load32U { memarg } => self.load(Op::Ld32U, memarg.offset, false),
            W::I64Load { memarg } | W::F64Load { memarg } => self.load(Op::Ld64, memarg.offset, false),
            W::I32Load8U { memarg } | W::I64Load8U { memarg } => self.load(Op::Ld8U, memarg.offset, false),
            W::I32Load16U { memarg } | W::I64Load16U { memarg } => self.load(Op::Ld16U, memarg.offset, false),
            W::I32Load8S { memarg } => self.load(Op::Ld8S, memarg.offset, true),
            W::I32Load16S { memarg } => self.load(Op::Ld16S, memarg.offset, true),
            W::I64Load8S { memarg } => self.load(Op::Ld8S, memarg.offset, false),
            W::I64Load16S { memarg } => self.load(Op::Ld16S, memarg.offset, false),
            W::I64Load32S { memarg } => self.load(Op::Ld32S, memarg.offset, false),
            W::I32Store { memarg } | W::F32Store { memarg } | W::I64Store32 { memarg } => self.store(Op::St32, memarg.offset),
            W::I64Store { memarg } | W::F64Store { memarg } => self.store(Op::St64, memarg.offset),
            W::I32Store8 { memarg } | W::I64Store8 { memarg } => self.store(Op::St8, memarg.offset),
            W::I32Store16 { memarg } | W::I64Store16 { memarg } => self.store(Op::St16, memarg.offset),
            W::MemorySize { .. } => {
                let a = self.alloc();
                self.emit(Inst::new(Op::MemSize, a, 0, 0, 0));
                self.push_reg(a);
            }
            W::MemoryGrow { .. } => self.unary(Op::MemGrow),

            W::I32Const { value } => self.stack.push(Val::Const(*value as u32 as u64)),
            W::I64Const { value } => self.stack.push(Val::Const(*value as u64)),
            W::F32Const { value } => self.stack.push(Val::Const(value.bits() as u64)),
            W::F64Const { value } => self.stack.push(Val::Const(value.bits())),

            W::I32Eqz => {
                let b = self.pop_reg();
                self.abi(Op::EqIW, b, 0);
            }
            W::I64Eqz => {
                let b = self.pop_reg();
                self.abi(Op::EqI, b, 0);
            }
            W::I32Eq => self.compare(Op::EqW, false, Some(Op::EqIW), false),
            W::I32Ne => self.compare(Op::NeW, false, Some(Op::NeIW), false),
            W::I32LtS => self.compare(Op::LtSW, false, Some(Op::LtSIW), false),
            W::I32LtU => self.compare(Op::LtUW, false, Some(Op::LtUIW), false),
            W::I32GtS => self.compare(Op::LtSW, true, Some(Op::GtSIW), false),
            W::I32GtU => self.compare(Op::LtUW, true, Some(Op::GtUIW), false),
            W::I32LeS => self.compare(Op::LeSW, false, None, false),
            W::I32LeU => self.compare(Op::LeUW, false, None, false),
            W::I32GeS => self.compare(Op::LeSW, true, None, false),
            W::I32GeU => self.compare(Op::LeUW, true, None, false),
            W::I64Eq => self.compare(Op::Eq, false, Some(Op::EqI), true),
            W::I64Ne => self.compare(Op::Ne, false, Some(Op::NeI), true),
            W::I64LtS => self.compare(Op::LtS, false, Some(Op::LtSI), true),
            W::I64LtU => self.compare(Op::LtU, false, Some(Op::LtUI), true),
            W::I64GtS => self.compare(Op::LtS, true, Some(Op::GtSI), true),
            W::I64GtU => self.compare(Op::LtU, true, Some(Op::GtUI), true),
            W::I64LeS => self.compare(Op::LeS, false, None, true),
            W::I64LeU => self.compare(Op::LeU, false, None, true),
            W::I64GeS => self.compare(Op::LeS, true, None, true),
            W::I64GeU => self.compare(Op::LeU, true, None, true),

            W::I32Clz => self.unary(Op::ClzW),
            W::I32Ctz => self.unary(Op::CtzW),
            W::I32Popcnt => self.unary(Op::PopcntW),
            W::I64Clz => self.unary(Op::Clz),
            W::I64Ctz => self.unary(Op::Ctz),
            W::I64Popcnt => self.unary(Op::Popcnt),
            W::I32Add => self.binary_imm(Op::AddW, Op::AddIW, false, true),
            W::I64Add => self.binary_imm(Op::Add, Op::AddI, true, true),
            W::I32Sub => match self.top_imm(false) {
                Some(c) => {
                    self.pop();
                    let b = self.pop_reg();
                    self.abi(Op::AddIW, b, c.wrapping_neg());
                }
                None => self.binary(Op::SubW),
            },
            W::I64Sub => match self.top_imm(true) {
                Some(c) if c != 1 << 31 => {
                    self.pop();
                    let b = self.pop_reg();
                    self.abi(Op::AddI, b, c.wrapping_neg());
                }
                _ => self.binary(Op::Sub),
            },
            W::I32Mul => self.binary_imm(Op::MulW, Op::MulIW, false, true),
            W::I64Mul => self.binary_imm(Op::Mul, Op::MulI, true, true),
            W::I32DivS => self.binary(Op::DivSW),
            W::I32DivU => self.binary(Op::DivUW),
            W::I32RemS => self.binary(Op::RemSW),
            W::I32RemU => self.binary(Op::RemUW),
            W::I64DivS => self.binary(Op::DivS),
            W::I64DivU => self.binary(Op::DivU),
            W::I64RemS => self.binary(Op::RemS),
            W::I64RemU => self.binary(Op::RemU),
            W::I32And => self.binary_imm(Op::AndW, Op::AndIW, false, true),
            W::I32Or => self.binary_imm(Op::OrW, Op::OrIW, false, true),
            W::I32Xor => self.binary_imm(Op::XorW, Op::XorIW, false, true),
            W::I64And => self.binary_imm(Op::And, Op::AndI, true, true),
            W::I64Or => self.binary_imm(Op::Or, Op::OrI, true, true),
            W::I64Xor => self.binary_imm(Op::Xor, Op::XorI, true, true),
            W::I32Shl => self.binary_imm(Op::ShlW, Op::ShlIW, false, false),
            W::I32ShrS => self.binary_imm(Op::ShrSW, Op::ShrSIW, false, false),
            W::I32ShrU => self.binary_imm(Op::ShrUW, Op::ShrUIW, false, false),
            W::I32Rotl => self.binary_imm(Op::RotlW, Op::RotlIW, false, false),
            W::I32Rotr => self.binary(Op::RotrW),
            W::I64Shl => self.binary_imm(Op::Shl, Op::ShlI, true, false),
            W::I64ShrS => self.binary_imm(Op::ShrS, Op::ShrSI, true, false),
            W::I64ShrU => self.binary_imm(Op::ShrU, Op::ShrUI, true, false),
            W::I64Rotl => self.binary_imm(Op::Rotl, Op::RotlI, true, false),
            W::I64Rotr => self.binary(Op::Rotr),

            W::I32WrapI64 => self.zero_extend(),
            W::I64ExtendI32S | W::I64Extend32S => self.unary(Op::Sext32),
            W::I64Extend8S => self.unary(Op::Sext8),
            W::I64Extend16S => self.unary(Op::Sext16),
            W::I32Extend8S => {
                self.unary(Op::Sext8);
                self.zero_extend();
            }
            W::I32Extend16S => {
                self.unary(Op::Sext16);
                self.zero_extend();
            }
            // i32 values are zero-extended and floats are stored as their bits.
            W::I64ExtendI32U
            | W::I32ReinterpretF32
            | W::I64ReinterpretF64
            | W::F32ReinterpretI32
            | W::F64ReinterpretI64 => {}

            // Sign-bit operations do not round, so they need no library call.
            W::F32Abs => self.with_const(0x7fff_ffff, Op::And),
            W::F32Neg => self.with_const(0x8000_0000, Op::Xor),
            W::F64Abs => self.with_const(!(1 << 63), Op::And),
            W::F64Neg => self.with_const(1 << 63, Op::Xor),
            W::F32Copysign => self.copysign(0x8000_0000, 0x7fff_ffff),
            W::F64Copysign => self.copysign(1 << 63, !(1 << 63)),

            W::F32Eq => fl!("f32_eq", F32 F32, I32),
            W::F32Ne => fl!("f32_ne", F32 F32, I32),
            W::F32Lt => fl!("f32_lt", F32 F32, I32),
            W::F32Gt => fl!("f32_gt", F32 F32, I32),
            W::F32Le => fl!("f32_le", F32 F32, I32),
            W::F32Ge => fl!("f32_ge", F32 F32, I32),
            W::F64Eq => fl!("f64_eq", F64 F64, I32),
            W::F64Ne => fl!("f64_ne", F64 F64, I32),
            W::F64Lt => fl!("f64_lt", F64 F64, I32),
            W::F64Gt => fl!("f64_gt", F64 F64, I32),
            W::F64Le => fl!("f64_le", F64 F64, I32),
            W::F64Ge => fl!("f64_ge", F64 F64, I32),
            W::F32Ceil => fl!("f32_ceil", F32, F32),
            W::F32Floor => fl!("f32_floor", F32, F32),
            W::F32Trunc => fl!("f32_trunc", F32, F32),
            W::F32Nearest => fl!("f32_nearest", F32, F32),
            W::F32Sqrt => fl!("f32_sqrt", F32, F32),
            W::F32Add => fl!("f32_add", F32 F32, F32),
            W::F32Sub => fl!("f32_sub", F32 F32, F32),
            W::F32Mul => fl!("f32_mul", F32 F32, F32),
            W::F32Div => fl!("f32_div", F32 F32, F32),
            W::F32Min => fl!("f32_min", F32 F32, F32),
            W::F32Max => fl!("f32_max", F32 F32, F32),
            W::F64Ceil => fl!("f64_ceil", F64, F64),
            W::F64Floor => fl!("f64_floor", F64, F64),
            W::F64Trunc => fl!("f64_trunc", F64, F64),
            W::F64Nearest => fl!("f64_nearest", F64, F64),
            W::F64Sqrt => fl!("f64_sqrt", F64, F64),
            W::F64Add => fl!("f64_add", F64 F64, F64),
            W::F64Sub => fl!("f64_sub", F64 F64, F64),
            W::F64Mul => fl!("f64_mul", F64 F64, F64),
            W::F64Div => fl!("f64_div", F64 F64, F64),
            W::F64Min => fl!("f64_min", F64 F64, F64),
            W::F64Max => fl!("f64_max", F64 F64, F64),
            W::I32TruncF32S => self.trunc("f32_to_i32_s", F32, I32)?,
            W::I32TruncF32U => self.trunc("f32_to_i32_u", F32, I32)?,
            W::I32TruncF64S => self.trunc("f64_to_i32_s", F64, I32)?,
            W::I32TruncF64U => self.trunc("f64_to_i32_u", F64, I32)?,
            W::I64TruncF32S => self.trunc("f32_to_i64_s", F32, I64)?,
            W::I64TruncF32U => self.trunc("f32_to_i64_u", F32, I64)?,
            W::I64TruncF64S => self.trunc("f64_to_i64_s", F64, I64)?,
            W::I64TruncF64U => self.trunc("f64_to_i64_u", F64, I64)?,
            W::I32TruncSatF32S => fl!("f32_sat_i32_s", F32, I32),
            W::I32TruncSatF32U => fl!("f32_sat_i32_u", F32, I32),
            W::I32TruncSatF64S => fl!("f64_sat_i32_s", F64, I32),
            W::I32TruncSatF64U => fl!("f64_sat_i32_u", F64, I32),
            W::I64TruncSatF32S => fl!("f32_sat_i64_s", F32, I64),
            W::I64TruncSatF32U => fl!("f32_sat_i64_u", F32, I64),
            W::I64TruncSatF64S => fl!("f64_sat_i64_s", F64, I64),
            W::I64TruncSatF64U => fl!("f64_sat_i64_u", F64, I64),
            W::F32ConvertI32S => fl!("f32_from_i32_s", I32, F32),
            W::F32ConvertI32U => fl!("f32_from_i32_u", I32, F32),
            W::F32ConvertI64S => fl!("f32_from_i64_s", I64, F32),
            W::F32ConvertI64U => fl!("f32_from_i64_u", I64, F32),
            W::F64ConvertI32S => fl!("f64_from_i32_s", I32, F64),
            W::F64ConvertI32U => fl!("f64_from_i32_u", I32, F64),
            W::F64ConvertI64S => fl!("f64_from_i64_s", I64, F64),
            W::F64ConvertI64U => fl!("f64_from_i64_u", I64, F64),
            W::F32DemoteF64 => fl!("f64_to_f32", F64, F32),
            W::F64PromoteF32 => fl!("f32_to_f64", F32, F64),
            other => return Err(format!("unsupported instruction {other:?}")),
        }
        Ok(())
    }

    /// Checked float-to-integer conversion: a check that yields 0 or a trap code,
    /// then the saturating conversion.
    fn trunc(&mut self, name: &'static str, from: ValType, to: ValType) -> R<()> {
        let (check, sat) = match name {
            "f32_to_i32_s" => ("f32_chk_i32_s", "f32_sat_i32_s"),
            "f32_to_i32_u" => ("f32_chk_i32_u", "f32_sat_i32_u"),
            "f64_to_i32_s" => ("f64_chk_i32_s", "f64_sat_i32_s"),
            "f64_to_i32_u" => ("f64_chk_i32_u", "f64_sat_i32_u"),
            "f32_to_i64_s" => ("f32_chk_i64_s", "f32_sat_i64_s"),
            "f32_to_i64_u" => ("f32_chk_i64_u", "f32_sat_i64_u"),
            "f64_to_i64_s" => ("f64_chk_i64_s", "f64_sat_i64_s"),
            _ => ("f64_chk_i64_u", "f64_sat_i64_u"),
        };
        // Duplicate the operand. Its home slot is written, so both entries can read it.
        self.flush();
        let r = self.pop_reg();
        self.push_reg(r);
        self.regs[r as usize].refs += 1;
        self.push_reg(r);
        self.max_height = self.max_height.max(self.stack.len());
        self.float(check, &[from], ValType::I32)?;
        // 0: convertible, 1: NaN, 2: out of range.
        let code = self.pop_reg();
        self.flush();
        self.release(code);
        let b = self.cur_block();
        self.terminate(Inst::new(Op::BrZ, 0, code, 0, b + 4));
        // The code was in a register, so fetch it again: results stay in the out cells.
        self.emit(Inst::new(Op::OutGet, 0, 0, 0, 0));
        self.emit(Inst::new(Op::EqIW, 0, 0, 0, 1));
        self.terminate(Inst::new(Op::BrNz, 0, 0, 0, b + 3));
        self.terminate(Inst::new(Op::Trap, 0, 0, 0, 6));
        self.terminate(Inst::new(Op::Trap, 0, 0, 0, 11));
        self.float(sat, &[from], to)
    }

    fn with_const(&mut self, c: u64, op: Op) {
        let b = self.pop_reg();
        let t = self.alloc();
        self.load_const(t, c);
        self.abc(op, b, t);
    }

    fn copysign(&mut self, sign: u64, rest: u64) {
        self.with_const(sign, Op::And);
        let c = self.pop_reg();
        self.with_const(rest, Op::And);
        let b = self.pop_reg();
        self.abc(Op::Or, b, c);
    }
}

/// Turns a comparison and a branch on its result into one branch.
fn fuse(i: Inst, sense: bool) -> Option<Inst> {
    use Op::*;
    let zero = |taken_if_zero: bool| {
        Some(Inst::new(if taken_if_zero { BrZ } else { BrNz }, 0, i.b, 0, 0))
    };
    let (op, inverse, swap) = match i.op {
        // Operands are zero-extended, so a 32-bit zero test equals the 64-bit one.
        EqI | EqIW if i.imm == 0 => return zero(sense),
        NeI | NeIW if i.imm == 0 => return zero(!sense),
        Eq => (BrEq, BrNe, false),
        Ne => (BrNe, BrEq, false),
        LtU => (BrLtU, BrLeU, true),
        LtS => (BrLtS, BrLeS, true),
        LeU => (BrLeU, BrLtU, true),
        LeS => (BrLeS, BrLtS, true),
        EqW => (BrEqW, BrNeW, false),
        NeW => (BrNeW, BrEqW, false),
        LtUW => (BrLtUW, BrLeUW, true),
        LtSW => (BrLtSW, BrLeSW, true),
        LeUW => (BrLeUW, BrLtUW, true),
        LeSW => (BrLeSW, BrLtSW, true),
        _ => return None,
    };
    Some(match (sense, swap) {
        (true, _) => Inst::new(op, 0, i.b, i.c, 0),
        // not (b < c) is c <= b
        (false, true) => Inst::new(inverse, 0, i.c, i.b, 0),
        (false, false) => Inst::new(inverse, 0, i.b, i.c, 0),
    })
}
