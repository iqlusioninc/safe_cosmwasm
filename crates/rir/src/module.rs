//! Module structure and its canonical binary form.

use crate::isa::Inst;

pub const MAGIC: [u8; 4] = *b"\0rir";
pub const VERSION: u32 = 0;
pub const PAGE: u64 = 65536;
/// `call.ind` table entry that traps.
pub const NULL_FUNC: u32 = u32::MAX;

/// Consensus limits. The defaults are the RIR v0 values.
#[derive(Clone, Debug)]
pub struct Limits {
    pub memory_pages: u32,
    pub functions: u32,
    pub table_entries: u32,
    pub imports: u32,
    pub params: u32,
    pub results: u32,
    pub frame_cells: u32,
    pub block_insts: u32,
    pub module_insts: u32,
    pub jump_entries: u32,
    pub globals: u32,
    pub exports: u32,
    pub data_segments: u32,
    pub call_depth: u32,
    pub stack_cells: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory_pages: 512,
            functions: 20_000,
            table_entries: 2_500,
            imports: 100,
            params: 100,
            results: 1,
            frame_cells: 1_024,
            block_insts: 1_024,
            module_insts: 1_048_576,
            jump_entries: 65_536,
            globals: 1_024,
            exports: 1_024,
            data_segments: 10_000,
            call_depth: 1_024,
            stack_cells: 131_072,
        }
    }
}

/// A function type. `tag` keeps source signatures apart that use the same number of cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Type {
    pub params: u32,
    pub results: u32,
    pub tag: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub name: String,
    /// At most 6 parameters and 1 result.
    pub params: u32,
    pub results: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Func {
    pub ty: u32,
    pub slots: u32,
    pub outs: u32,
    /// Instruction count of each block.
    pub blocks: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Data {
    pub offset: u32,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Module {
    pub min_pages: u32,
    pub max_pages: u32,
    pub types: Vec<Type>,
    pub imports: Vec<Import>,
    pub globals: Vec<u64>,
    pub funcs: Vec<Func>,
    /// Code of all functions, in function and block order.
    pub code: Vec<Inst>,
    /// Jump table `k` belongs to the `k`-th `brtable` in the module.
    pub jump_tables: Vec<Vec<u32>>,
    pub table: Vec<u32>,
    pub data: Vec<Data>,
    pub exports: Vec<(String, u32)>,
}

impl Module {
    pub fn export(&self, name: &str) -> Option<u32> {
        self.exports.iter().find(|e| e.0 == name).map(|e| e.1)
    }

    /// The canonical encoding. Sections have a fixed order and fixed-width integers.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Vec::with_capacity(self.code.len() * 8 + 1024);
        w.extend(MAGIC);
        let mut u = |v: u32| w.extend(v.to_le_bytes());
        u(VERSION);
        u(self.min_pages);
        u(self.max_pages);
        u(self.types.len() as u32);
        for t in &self.types {
            u(t.params);
            u(t.results);
            u(t.tag);
        }
        u(self.imports.len() as u32);
        for i in &self.imports {
            put_bytes(&mut w, i.name.as_bytes());
            w.extend(i.params.to_le_bytes());
            w.extend(i.results.to_le_bytes());
        }
        put_u32(&mut w, self.globals.len() as u32);
        for g in &self.globals {
            w.extend(g.to_le_bytes());
        }
        put_u32(&mut w, self.funcs.len() as u32);
        for f in &self.funcs {
            for v in [f.ty, f.slots, f.outs, f.blocks.len() as u32] {
                put_u32(&mut w, v);
            }
        }
        for f in &self.funcs {
            for b in &f.blocks {
                put_u32(&mut w, *b);
            }
        }
        put_u32(&mut w, self.code.len() as u32);
        for i in &self.code {
            w.extend(i.encode().to_le_bytes());
        }
        put_u32(&mut w, self.jump_tables.len() as u32);
        for t in &self.jump_tables {
            put_u32(&mut w, t.len() as u32);
            for e in t {
                put_u32(&mut w, *e);
            }
        }
        put_u32(&mut w, self.table.len() as u32);
        for e in &self.table {
            put_u32(&mut w, *e);
        }
        put_u32(&mut w, self.data.len() as u32);
        for d in &self.data {
            put_u32(&mut w, d.offset);
            put_bytes(&mut w, &d.bytes);
        }
        put_u32(&mut w, self.exports.len() as u32);
        for (n, f) in &self.exports {
            put_bytes(&mut w, n.as_bytes());
            put_u32(&mut w, *f);
        }
        w
    }

    /// Parses the canonical encoding. Allocation is bounded by the input length.
    /// The result still has to pass [`crate::validate`].
    pub fn decode(bytes: &[u8]) -> Result<Module, &'static str> {
        let mut r = Reader { b: bytes };
        if r.take(4)? != MAGIC {
            return Err("bad magic");
        }
        if r.u32()? != VERSION {
            return Err("unsupported version");
        }
        let mut m = Module { min_pages: r.u32()?, max_pages: r.u32()?, ..Default::default() };
        for _ in 0..r.count(12)? {
            m.types.push(Type { params: r.u32()?, results: r.u32()?, tag: r.u32()? });
        }
        for _ in 0..r.count(12)? {
            m.imports.push(Import { name: r.string()?, params: r.u32()?, results: r.u32()? });
        }
        for _ in 0..r.count(8)? {
            m.globals.push(r.u64()?);
        }
        let mut block_counts = vec![];
        for _ in 0..r.count(16)? {
            m.funcs.push(Func { ty: r.u32()?, slots: r.u32()?, outs: r.u32()?, blocks: vec![] });
            block_counts.push(r.u32()?);
        }
        for (f, n) in m.funcs.iter_mut().zip(block_counts) {
            r.check(n, 4)?;
            for _ in 0..n {
                f.blocks.push(r.u32()?);
            }
        }
        for _ in 0..r.count(8)? {
            m.code.push(Inst::decode(r.u64()?)?);
        }
        for _ in 0..r.count(4)? {
            let mut t = vec![];
            for _ in 0..r.count(4)? {
                t.push(r.u32()?);
            }
            m.jump_tables.push(t);
        }
        for _ in 0..r.count(4)? {
            m.table.push(r.u32()?);
        }
        for _ in 0..r.count(8)? {
            m.data.push(Data { offset: r.u32()?, bytes: r.bytes()?.to_vec() });
        }
        for _ in 0..r.count(8)? {
            m.exports.push((r.string()?, r.u32()?));
        }
        if !r.b.is_empty() {
            return Err("trailing bytes");
        }
        Ok(m)
    }

    /// Human-readable listing of one function.
    pub fn disasm(&self, func: u32) -> String {
        use std::fmt::Write;
        let mut pc: usize = self.funcs[..func as usize]
            .iter()
            .flat_map(|f| f.blocks.iter())
            .map(|n| *n as usize)
            .sum();
        let f = &self.funcs[func as usize];
        let mut s = format!("func {func} type {} slots {} outs {}\n", f.ty, f.slots, f.outs);
        for (b, n) in f.blocks.iter().enumerate() {
            for i in 0..*n as usize {
                let label = if i == 0 { format!("b{b}:") } else { String::new() };
                let _ = writeln!(s, "{label:<6}{}", self.code[pc]);
                pc += 1;
            }
        }
        s
    }
}

fn put_u32(w: &mut Vec<u8>, v: u32) {
    w.extend(v.to_le_bytes());
}

fn put_bytes(w: &mut Vec<u8>, b: &[u8]) {
    put_u32(w, b.len() as u32);
    w.extend(b);
}

struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        if n > self.b.len() {
            return Err("unexpected end of module");
        }
        let (h, t) = self.b.split_at(n);
        self.b = t;
        Ok(h)
    }
    fn u32(&mut self) -> Result<u32, &'static str> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, &'static str> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn check(&self, n: u32, min_size: usize) -> Result<(), &'static str> {
        if n as usize > self.b.len() / min_size {
            return Err("count exceeds module size");
        }
        Ok(())
    }
    fn count(&mut self, min_size: usize) -> Result<u32, &'static str> {
        let n = self.u32()?;
        self.check(n, min_size)?;
        Ok(n)
    }
    fn bytes(&mut self) -> Result<&'a [u8], &'static str> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Result<String, &'static str> {
        String::from_utf8(self.bytes()?.to_vec()).map_err(|_| "name is not UTF-8")
    }
}
