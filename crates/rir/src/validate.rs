//! The validator. Only its output, [`Program`], can be executed.

use crate::isa::{Inst, Op};
use crate::lower::{lower, Fast, MAX_FRAME};
use crate::module::*;
use std::collections::HashSet;

/// Gas prices. Placeholder values: they need calibration against real hardware.
#[derive(Clone, Debug)]
pub struct CostTable {
    pub simple: u64,
    pub mul: u64,
    pub div: u64,
    pub memory: u64,
    pub branch: u64,
    pub call: u64,
    pub host: u64,
    pub per_frame_cell: u64,
    /// Per started 64 bytes for `mem.copy` and `mem.fill`.
    pub per_bulk_chunk: u64,
    pub per_grown_page: u64,
}

impl Default for CostTable {
    fn default() -> Self {
        CostTable {
            simple: 1,
            mul: 2,
            div: 12,
            memory: 2,
            branch: 2,
            call: 6,
            host: 50,
            per_frame_cell: 1,
            per_bulk_chunk: 2,
            per_grown_page: 4_096,
        }
    }
}

impl CostTable {
    pub fn op(&self, op: Op) -> u64 {
        use Op::*;
        match op {
            Mul | MulW | MulI | MulIW | MulHU | MulHS => self.mul,
            DivU | DivS | RemU | RemS | DivUW | DivSW | RemUW | RemSW => self.div,
            Ld8U | Ld8S | Ld16U | Ld16S | Ld32U | Ld32S | Ld64 | St8 | St16 | St32 | St64 => self.memory,
            MemGrow | MemCopy | MemFill => self.div,
            Call | CallInd | Ret => self.call,
            Host => self.host,
            o if o.is_terminator() => self.branch,
            _ => self.simple,
        }
    }

    fn min(&self) -> u64 {
        [self.simple, self.mul, self.div, self.memory, self.branch, self.call, self.host]
            .into_iter()
            .min()
            .unwrap()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Block {
    /// Position of the first instruction.
    pub start: u32,
    pub cost: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct FuncInfo {
    pub ty: u32,
    pub params: u32,
    pub results: u32,
    pub slots: u32,
    pub outs: u32,
    /// Index of the first block. The blocks of a function are consecutive.
    pub entry: u32,
}

/// A validated module with blocks resolved to code offsets.
#[derive(Debug)]
pub struct Program {
    pub(crate) module: Module,
    pub(crate) limits: Limits,
    pub(crate) costs: CostTable,
    /// Like `module.code`, with branch targets rewritten to global block indexes.
    pub(crate) code: Vec<Inst>,
    pub(crate) blocks: Vec<Block>,
    pub(crate) funcs: Vec<FuncInfo>,
    pub(crate) jump_tables: Vec<Vec<u32>>,
    pub(crate) fast: Fast,
}

impl Program {
    /// Names of all operations that lowered code can contain.
    #[doc(hidden)]
    pub fn lowered_operations() -> Vec<String> {
        crate::lower::X::ALL.iter().map(|x| format!("{x:?}")).collect()
    }

    /// The lowered code of one function, for debugging.
    #[doc(hidden)]
    pub fn lowered(&self, func: u32) -> String {
        let at = |f: usize| self.fast.funcs.get(f).map_or(self.fast.code.len(), |f| f.entry as usize);
        let (a, b) = (at(func as usize), at(func as usize + 1));
        self.fast.code[a..b]
            .iter()
            .enumerate()
            .map(|(k, i)| format!("{:>6} {i:?}\n", a + k))
            .collect()
    }

    pub fn module(&self) -> &Module {
        &self.module
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn costs(&self) -> &CostTable {
        &self.costs
    }

    pub fn funcs(&self) -> &[FuncInfo] {
        &self.funcs
    }

    /// Range of block indexes of a function.
    pub fn func_blocks(&self, func: usize) -> std::ops::Range<usize> {
        let end = self.funcs.get(func + 1).map_or(self.blocks.len(), |f| f.entry as usize);
        self.funcs[func].entry as usize..end
    }

    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Instructions of a block. Branch targets are block indexes in the whole program.
    pub fn block_code(&self, block: usize) -> &[Inst] {
        let end = self.blocks.get(block + 1).map_or(self.code.len(), |b| b.start as usize);
        &self.code[self.blocks[block].start as usize..end]
    }

    /// Jump tables, with targets as block indexes in the whole program.
    pub fn jump_tables(&self) -> &[Vec<u32>] {
        &self.jump_tables
    }
}

type R<T> = Result<T, String>;

fn ensure(c: bool, msg: &str) -> R<()> {
    if c {
        Ok(())
    } else {
        Err(msg.to_string())
    }
}

/// Checks every rule of the spec's validation section in one pass.
pub fn validate(module: Module, limits: &Limits, costs: &CostTable) -> R<Program> {
    let m = &module;
    let n = |x: usize| x as u64;
    ensure(costs.min() >= 1, "every instruction must cost at least 1")?;
    ensure(m.min_pages <= m.max_pages, "initial memory exceeds maximum")?;
    ensure(m.max_pages <= limits.memory_pages, "memory limit")?;
    ensure(n(m.funcs.len()) <= limits.functions as u64, "function limit")?;
    ensure(n(m.table.len()) <= limits.table_entries as u64, "table limit")?;
    ensure(n(m.imports.len()) <= limits.imports as u64, "import limit")?;
    ensure(n(m.code.len()) <= limits.module_insts as u64, "module instruction limit")?;
    ensure(n(m.globals.len()) <= limits.globals as u64, "global limit")?;
    ensure(n(m.exports.len()) <= limits.exports as u64, "export limit")?;
    ensure(n(m.data.len()) <= limits.data_segments as u64, "data segment limit")?;
    let entries: u64 = m.jump_tables.iter().map(|t| n(t.len())).sum();
    ensure(entries <= limits.jump_entries as u64, "jump table limit")?;

    ensure(limits.frame_cells <= MAX_FRAME, "configured frame limit is not supported")?;

    let mut seen = HashSet::new();
    for t in &m.types {
        ensure(t.params <= limits.params, "parameter limit")?;
        ensure(t.results <= limits.results, "result limit")?;
        ensure(seen.insert(*t), "duplicate type")?;
    }
    for i in &m.imports {
        ensure(i.params <= 6 && i.results <= 1, "import signature")?;
    }
    for e in &m.table {
        ensure(*e == NULL_FUNC || n(*e as usize) < n(m.funcs.len()), "table entry out of range")?;
    }
    for d in &m.data {
        let end = d.offset as u64 + n(d.bytes.len());
        ensure(end <= m.min_pages as u64 * PAGE, "data segment outside initial memory")?;
    }
    let mut names = HashSet::new();
    for (name, f) in &m.exports {
        ensure((*f as usize) < m.funcs.len(), "export out of range")?;
        ensure(names.insert(name), "duplicate export")?;
    }

    let mut funcs = Vec::with_capacity(m.funcs.len());
    let mut blocks = vec![];
    let mut code = Vec::with_capacity(m.code.len());
    let mut jump_tables = Vec::with_capacity(m.jump_tables.len());
    let mut pc = 0usize;
    for f in &m.funcs {
        let ty = *m.types.get(f.ty as usize).ok_or("type out of range")?;
        let frame = f.slots as u64 + f.outs as u64;
        ensure(frame <= limits.frame_cells as u64, "frame limit")?;
        ensure(f.slots >= ty.params.max(ty.results), "slots smaller than signature")?;
        ensure(!f.blocks.is_empty(), "function without blocks")?;
        let first = blocks.len() as u32;
        let nblocks = f.blocks.len() as u32;
        let target = |t: u32| -> R<u32> {
            ensure(t != 0, "branch to entry block")?;
            ensure(t < nblocks, "branch target out of range")?;
            Ok(first + t)
        };
        for (bi, len) in f.blocks.iter().enumerate() {
            ensure(*len >= 1, "empty block")?;
            ensure(*len <= limits.block_insts, "block instruction limit")?;
            let start = pc;
            let end = pc + *len as usize;
            ensure(end <= m.code.len(), "block outside code")?;
            let mut cost = if bi == 0 { costs.per_frame_cell * (frame - ty.params as u64) } else { 0 };
            for (k, inst) in m.code[start..end].iter().enumerate() {
                // Modules can be built in memory, so the encoding rules are checked here too.
                ensure(Inst::decode(inst.encode()) == Ok(*inst), "non-canonical instruction")?;
                let last = k + 1 == *len as usize;
                ensure(inst.op.is_terminator() == last, "terminator must be last in block")?;
                cost += costs.op(inst.op);
                let mut inst = *inst;
                let call_type = |t: &Type| ensure(f.outs >= t.params.max(t.results), "outs too small for call");
                use Op::*;
                match inst.op {
                    SlotGet | SlotSet => ensure(inst.imm < f.slots, "slot out of range")?,
                    OutGet | OutSet => ensure(inst.imm < f.outs, "out cell out of range")?,
                    GlobalGet | GlobalSet => ensure((inst.imm as usize) < m.globals.len(), "global out of range")?,
                    Jmp | BrZ | BrNz | BrEq | BrNe | BrLtU | BrLtS | BrLeU | BrLeS | BrEqW | BrNeW | BrLtUW
                    | BrLtSW | BrLeUW | BrLeSW => inst.imm = target(inst.imm)?,
                    BrTable => {
                        ensure(inst.imm as usize == jump_tables.len(), "jump tables out of order")?;
                        let t = m.jump_tables.get(inst.imm as usize).ok_or("jump table out of range")?;
                        ensure(!t.is_empty(), "empty jump table")?;
                        jump_tables.push(t.iter().map(|e| target(*e)).collect::<R<Vec<_>>>()?);
                    }
                    Call => {
                        let g = m.funcs.get(inst.imm as usize).ok_or("function out of range")?;
                        call_type(m.types.get(g.ty as usize).ok_or("type out of range")?)?;
                    }
                    CallInd => call_type(m.types.get(inst.imm as usize).ok_or("type out of range")?)?,
                    Host => ensure((inst.imm as usize) < m.imports.len(), "import out of range")?,
                    Trap => ensure(matches!(inst.imm, 6 | 7 | 11), "trap code")?,
                    _ => {}
                }
                let falls_through = last && !matches!(inst.op, Jmp | BrTable | Ret | Trap);
                ensure(!falls_through || (bi as u32) + 1 < nblocks, "last block falls through")?;
                code.push(inst);
            }
            blocks.push(Block { start: start as u32, cost });
            pc = end;
        }
        funcs.push(FuncInfo {
            ty: f.ty,
            params: ty.params,
            results: ty.results,
            slots: f.slots,
            outs: f.outs,
            entry: first,
        });
    }
    ensure(pc == m.code.len(), "code outside any function")?;
    ensure(jump_tables.len() == m.jump_tables.len(), "unused jump table")?;
    let fast = lower(&module, &code, &blocks, &funcs, &jump_tables);
    Ok(Program { limits: limits.clone(), costs: costs.clone(), code, blocks, funcs, jump_tables, fast, module })
}
