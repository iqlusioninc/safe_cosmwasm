//! Corpus audit for real mainnet contracts supplied via `CW_CONTRACTS`.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cw_admission::{Entry, Limits, Reason, admit, describe};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use wasmparser::{
    BlockType, ElementItems, ExternalKind, FuncValidatorAllocations, Operator, Parser, Payload,
    TypeRef, Validator, WasmFeatures,
};

#[derive(Default)]
struct Stats {
    count: usize,
    max_size: usize,
    over_800k: usize,
    max_table: u64,
    max_init_mem_pages: u64,
    max_imports: usize,
    max_exports: usize,
    max_func_exports: usize,
    max_functions: usize,
    max_globals: u32,
    max_types: usize,
    max_params_per_fn: usize,
    max_total_params: usize,
    max_results: usize,
    max_locals_per_fn: usize,
    over_100_locals_fn: usize,
    max_total_locals: usize,
    over_10k_total_locals: usize,
    max_frame_words: usize,
    max_fn_words: usize,
    max_block_depth: usize,
    max_br_table: u32,
    max_memarg_offset: u64,
    max_table_x_called: u64,
    max_types_x_ins: u64,
    max_slots_x_ins: u64,
    max_instructions: u64,
    // wasmc silent-drop / incompatibility checks
    has_start: usize,
    multi_value_loop_branch_live: usize,
    multi_value_loop_branch_dead: usize,
    import_gt_4_params: usize,
    entry_gt_3_params: usize,
    entry_is_import: usize,
    multi_result_fn: usize,
    memarg_ge_most_offset: usize,
    fn_words_gt_65556: usize,
    frame_words_gt_65556: usize,
    block_depth_gt_1000: usize,
    exports_gt_1000: usize,
    missing_alloc: usize,
    capabilities: BTreeMap<String, usize>,
}

impl Stats {
    fn merge(&mut self, o: Stats) {
        self.count += o.count;
        self.max_size = self.max_size.max(o.max_size);
        self.over_800k += o.over_800k;
        self.max_table = self.max_table.max(o.max_table);
        self.max_init_mem_pages = self.max_init_mem_pages.max(o.max_init_mem_pages);
        self.max_imports = self.max_imports.max(o.max_imports);
        self.max_exports = self.max_exports.max(o.max_exports);
        self.max_func_exports = self.max_func_exports.max(o.max_func_exports);
        self.max_functions = self.max_functions.max(o.max_functions);
        self.max_globals = self.max_globals.max(o.max_globals);
        self.max_types = self.max_types.max(o.max_types);
        self.max_params_per_fn = self.max_params_per_fn.max(o.max_params_per_fn);
        self.max_total_params = self.max_total_params.max(o.max_total_params);
        self.max_results = self.max_results.max(o.max_results);
        self.max_locals_per_fn = self.max_locals_per_fn.max(o.max_locals_per_fn);
        self.over_100_locals_fn += o.over_100_locals_fn;
        self.max_total_locals = self.max_total_locals.max(o.max_total_locals);
        self.over_10k_total_locals += o.over_10k_total_locals;
        self.max_frame_words = self.max_frame_words.max(o.max_frame_words);
        self.max_fn_words = self.max_fn_words.max(o.max_fn_words);
        self.max_block_depth = self.max_block_depth.max(o.max_block_depth);
        self.max_br_table = self.max_br_table.max(o.max_br_table);
        self.max_memarg_offset = self.max_memarg_offset.max(o.max_memarg_offset);
        self.max_table_x_called = self.max_table_x_called.max(o.max_table_x_called);
        self.max_types_x_ins = self.max_types_x_ins.max(o.max_types_x_ins);
        self.max_slots_x_ins = self.max_slots_x_ins.max(o.max_slots_x_ins);
        self.max_instructions = self.max_instructions.max(o.max_instructions);
        self.has_start += o.has_start;
        self.multi_value_loop_branch_live += o.multi_value_loop_branch_live;
        self.multi_value_loop_branch_dead += o.multi_value_loop_branch_dead;
        self.import_gt_4_params += o.import_gt_4_params;
        self.entry_gt_3_params += o.entry_gt_3_params;
        self.entry_is_import += o.entry_is_import;
        self.multi_result_fn += o.multi_result_fn;
        self.memarg_ge_most_offset += o.memarg_ge_most_offset;
        self.fn_words_gt_65556 += o.fn_words_gt_65556;
        self.frame_words_gt_65556 += o.frame_words_gt_65556;
        self.block_depth_gt_1000 += o.block_depth_gt_1000;
        self.exports_gt_1000 += o.exports_gt_1000;
        self.missing_alloc += o.missing_alloc;
        for (k, v) in o.capabilities {
            *self.capabilities.entry(k).or_default() += v;
        }
    }
}

fn measure(wasm: &[u8], stats: &mut Stats, name: &str) {
    stats.count += 1;
    stats.max_size = stats.max_size.max(wasm.len());
    if wasm.len() > 800 * 1024 {
        stats.over_800k += 1;
    }

    let features = WasmFeatures::MUTABLE_GLOBAL
        .union(WasmFeatures::SATURATING_FLOAT_TO_INT)
        .union(WasmFeatures::SIGN_EXTENSION)
        .union(WasmFeatures::MULTI_VALUE)
        .union(WasmFeatures::FLOATS);
    let mut validator = Validator::new_with_features(features);
    let mut allocations = FuncValidatorAllocations::default();

    let mut types = Vec::new();
    let mut imports = Vec::new();
    let mut funcs = Vec::new();
    let mut func_exports = Vec::new();
    let mut all_exports = 0usize;
    let mut tables = Vec::new();
    let mut memories = Vec::new();
    let mut globals = 0u32;
    let mut has_start = false;

    let mut called_types = BTreeSet::new();
    let mut instructions = 0u64;
    let mut slots = 0u64;
    let mut max_locals_this = 0usize;
    let mut total_locals_this = 0usize;
    let mut total_params_this = 0usize;
    let mut fn_idx = 0usize;
    let mut saw_mv_loop_live = false;
    let mut saw_mv_loop_dead = false;
    let mut saw_big_offset = false;
    let mut saw_fn_words_over = false;
    let mut saw_frame_words_over = false;
    let mut saw_depth_over = false;

    let arity = |ty: BlockType, types: &[wasmparser::FuncType]| -> (usize, usize) {
        match ty {
            BlockType::Empty => (0, 0),
            BlockType::Type(_) => (0, 1),
            BlockType::FuncType(t) => types
                .get(t as usize)
                .map_or((0, 0), |t| (t.params().len(), t.results().len())),
        }
    };

    for payload in Parser::new(0).parse_all(wasm) {
        let Ok(payload) = payload else { return };
        if let Ok(wasmparser::ValidPayload::Func(f, body)) = validator.payload(&payload) {
            let mut f = f.into_validator(allocations);
            let mut locals = 0usize;
            if let Ok(lr) = body.get_locals_reader() {
                for l in lr.into_iter().flatten() {
                    locals = locals.saturating_add(l.0 as usize);
                }
            }
            max_locals_this = max_locals_this.max(locals);
            total_locals_this = total_locals_this.saturating_add(locals);
            let _ = f.read_locals(&mut body.get_binary_reader());
            let total_locals_with_params = f.len_locals() as usize;
            let params_count = funcs
                .get(fn_idx)
                .and_then(|t: &u32| types.get(*t as usize))
                .map_or(0, |t: &wasmparser::FuncType| t.params().len());
            let mut open: Vec<(usize, bool, bool)> = Vec::new(); // (carries, is_loop, live)
            let mut live = true;
            let mut most_frame = 0usize;
            let mut most_ops = 0usize;
            let mut fn_ins = 0u64;
            if let Ok(mut ops) = body.get_operators_reader() {
                while !ops.eof() {
                    let off = ops.original_position();
                    let Ok(op) = ops.read() else { break };
                    let h = f.operand_stack_height() as usize;
                    if live {
                        most_frame = most_frame.max(total_locals_with_params + h + 1);
                        most_ops = most_ops.max(h);
                    }
                    fn_ins += 1;
                    match &op {
                        Operator::Block { blockty } | Operator::If { blockty } => {
                            open.push((arity(*blockty, &types).1, false, live));
                            stats.max_block_depth = stats.max_block_depth.max(open.len());
                            if open.len() > 1000 {
                                saw_depth_over = true;
                            }
                        }
                        Operator::Loop { blockty } => {
                            open.push((arity(*blockty, &types).0, true, live));
                            stats.max_block_depth = stats.max_block_depth.max(open.len());
                            if open.len() > 1000 {
                                saw_depth_over = true;
                            }
                        }
                        Operator::Else => live = open.last().is_none_or(|o| o.2),
                        Operator::End => live = open.pop().is_none_or(|o| o.2),
                        Operator::CallIndirect { type_index, .. } => {
                            called_types.insert(*type_index);
                        }
                        Operator::BrTable { targets } => {
                            stats.max_br_table = stats.max_br_table.max(targets.len());
                            for t in targets.targets().chain([Ok(targets.default())]).flatten() {
                                if let Some((c, is_loop, _)) = open.iter().rev().nth(t as usize)
                                    && *c > 1
                                    && *is_loop
                                {
                                    if live {
                                        saw_mv_loop_live = true;
                                    } else {
                                        saw_mv_loop_dead = true;
                                    }
                                }
                            }
                        }
                        Operator::Br { relative_depth } | Operator::BrIf { relative_depth } => {
                            if let Some((c, is_loop, _)) =
                                open.iter().rev().nth(*relative_depth as usize)
                                && *c > 1
                                && *is_loop
                            {
                                if live {
                                    saw_mv_loop_live = true;
                                } else {
                                    saw_mv_loop_dead = true;
                                }
                            }
                        }
                        Operator::I32Load { memarg }
                        | Operator::I64Load { memarg }
                        | Operator::F32Load { memarg }
                        | Operator::F64Load { memarg }
                        | Operator::I32Load8S { memarg }
                        | Operator::I32Load8U { memarg }
                        | Operator::I32Load16S { memarg }
                        | Operator::I32Load16U { memarg }
                        | Operator::I64Load8S { memarg }
                        | Operator::I64Load8U { memarg }
                        | Operator::I64Load16S { memarg }
                        | Operator::I64Load16U { memarg }
                        | Operator::I64Load32S { memarg }
                        | Operator::I64Load32U { memarg }
                        | Operator::I32Store { memarg }
                        | Operator::I64Store { memarg }
                        | Operator::F32Store { memarg }
                        | Operator::F64Store { memarg }
                        | Operator::I32Store8 { memarg }
                        | Operator::I32Store16 { memarg }
                        | Operator::I64Store8 { memarg }
                        | Operator::I64Store16 { memarg }
                        | Operator::I64Store32 { memarg } => {
                            stats.max_memarg_offset = stats.max_memarg_offset.max(memarg.offset);
                            if memarg.offset >= 0x7fff_ffc0 {
                                saw_big_offset = true;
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
                    let _ = f.op(off, &op);
                }
            }
            let fn_words = 32usize
                .saturating_add(params_count)
                .saturating_add(locals)
                .saturating_add(most_ops.saturating_mul(3));
            stats.max_frame_words = stats.max_frame_words.max(most_frame);
            stats.max_fn_words = stats.max_fn_words.max(fn_words);
            if most_frame > 65_556 {
                saw_frame_words_over = true;
            }
            if fn_words > 65_556 {
                saw_fn_words_over = true;
            }
            instructions = instructions.saturating_add(fn_ins);
            slots = slots.saturating_add(fn_ins.saturating_mul(most_frame as u64));
            allocations = f.into_allocations();
            fn_idx += 1;
            continue;
        }
        match payload {
            Payload::TypeSection(ts) => {
                for g in ts.into_iter().flatten() {
                    for ty in g.into_types() {
                        if let wasmparser::CompositeInnerType::Func(f) = ty.composite_type.inner {
                            stats.max_params_per_fn =
                                stats.max_params_per_fn.max(f.params().len());
                            stats.max_results = stats.max_results.max(f.results().len());
                            types.push(f);
                        }
                    }
                }
            }
            Payload::ImportSection(is) => {
                for i in is.into_imports().flatten() {
                    imports.push((i.module.to_string(), i.name.to_string(), i.ty));
                }
            }
            Payload::FunctionSection(fs) => {
                for t in fs.into_iter().flatten() {
                    if let Some(ft) = types.get(t as usize) {
                        total_params_this = total_params_this.saturating_add(ft.params().len());
                        if ft.results().len() > 1 {
                            stats.multi_result_fn += 1;
                        }
                    }
                    funcs.push(t);
                }
            }
            Payload::TableSection(ts) => {
                for t in ts.into_iter().flatten() {
                    tables.push(t.ty);
                }
            }
            Payload::MemorySection(ms) => {
                for m in ms.into_iter().flatten() {
                    memories.push(m);
                }
            }
            Payload::GlobalSection(gs) => globals = gs.count(),
            Payload::ExportSection(es) => {
                all_exports = es.count() as usize;
                for e in es.into_iter().flatten() {
                    if e.kind == ExternalKind::Func {
                        func_exports.push((e.name.to_string(), e.index));
                    }
                }
            }
            Payload::StartSection { .. } => has_start = true,
            Payload::ElementSection(els) => {
                for el in els.into_iter().flatten() {
                    let _ = match el.items {
                        ElementItems::Functions(f) => f.count(),
                        ElementItems::Expressions(_, e) => e.count(),
                    };
                }
            }
            _ => {}
        }
    }

    if max_locals_this > 100 {
        stats.over_100_locals_fn += 1;
    }
    if total_locals_this > 10_000 {
        stats.over_10k_total_locals += 1;
    }
    stats.max_locals_per_fn = stats.max_locals_per_fn.max(max_locals_this);
    stats.max_total_locals = stats.max_total_locals.max(total_locals_this);
    stats.max_total_params = stats.max_total_params.max(total_params_this);
    stats.max_functions = stats.max_functions.max(funcs.len());
    stats.max_imports = stats.max_imports.max(imports.len());
    stats.max_exports = stats.max_exports.max(all_exports);
    stats.max_func_exports = stats.max_func_exports.max(func_exports.len());
    stats.max_globals = stats.max_globals.max(globals);
    stats.max_types = stats.max_types.max(types.len());
    if let Some(t) = tables.first() {
        stats.max_table = stats.max_table.max(t.maximum.unwrap_or(t.initial));
    }
    if let Some(m) = memories.first() {
        stats.max_init_mem_pages = stats.max_init_mem_pages.max(m.initial);
    }
    let tbl_init = tables.first().map_or(0, |t| t.initial);
    let table_x_called = tbl_init.saturating_mul(called_types.len() as u64);
    let types_x_ins = instructions.saturating_mul(types.len() as u64);
    stats.max_table_x_called = stats.max_table_x_called.max(table_x_called);
    stats.max_types_x_ins = stats.max_types_x_ins.max(types_x_ins);
    stats.max_slots_x_ins = stats.max_slots_x_ins.max(slots);
    stats.max_instructions = stats.max_instructions.max(instructions);

    if has_start {
        stats.has_start += 1;
        eprintln!("FLAG start: {name}");
    }
    if saw_mv_loop_live {
        stats.multi_value_loop_branch_live += 1;
        eprintln!("FLAG mv_loop_live: {name}");
    }
    if saw_mv_loop_dead {
        stats.multi_value_loop_branch_dead += 1;
        eprintln!("FLAG mv_loop_dead: {name}");
    }
    if saw_big_offset {
        stats.memarg_ge_most_offset += 1;
        eprintln!("FLAG big_offset: {name}");
    }
    if saw_fn_words_over {
        stats.fn_words_gt_65556 += 1;
        eprintln!("FLAG fn_words>65556: {name}");
    }
    if saw_frame_words_over {
        stats.frame_words_gt_65556 += 1;
        eprintln!("FLAG frame_words>65556: {name}");
    }
    if saw_depth_over {
        stats.block_depth_gt_1000 += 1;
        eprintln!("FLAG depth>1000: {name}");
    }
    if all_exports > 1000 {
        stats.exports_gt_1000 += 1;
        eprintln!("FLAG exports>1000: {name}");
    }
    for (m, n, ty) in &imports {
        if let TypeRef::Func(t) = ty
            && let Some(ft) = types.get(*t as usize)
            && ft.params().len() > 4
        {
            stats.import_gt_4_params += 1;
            eprintln!("FLAG import>4 params: {name} {m}.{n}");
        }
    }
    let has_alloc = func_exports.iter().any(|(n, _)| n == "allocate")
        && func_exports.iter().any(|(n, _)| n == "deallocate");
    if !has_alloc {
        stats.missing_alloc += 1;
        eprintln!("FLAG missing alloc/dealloc: {name}");
    }
    for (en, idx) in &func_exports {
        if let Some(cap) = en.strip_prefix("requires_")
            && !cap.is_empty()
        {
            *stats.capabilities.entry(cap.to_string()).or_default() += 1;
        }
        let is_entry = en == "allocate"
            || en == "deallocate"
            || Entry::ALL.iter().any(|e| e.name() == en.as_str());
        if !is_entry {
            continue;
        }
        if (*idx as usize) < imports.len() {
            stats.entry_is_import += 1;
            eprintln!("FLAG entry_is_import: {name} {en}");
        } else if let Some(t) = funcs.get(*idx as usize - imports.len())
            && let Some(ft) = types.get(*t as usize)
            && ft.params().len() > 3
        {
            stats.entry_gt_3_params += 1;
            eprintln!("FLAG entry>3 params: {name} {en}");
        }
    }
}

#[test]
#[ignore = "needs the Osmosis mainnet contracts in CW_CONTRACTS"]
fn audit_osmosis_corpus() {
    let dir = PathBuf::from(
        std::env::var_os("CW_CONTRACTS").expect("CW_CONTRACTS must point to *.wasm directory"),
    );
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "wasm"))
        .collect();
    paths.sort();
    assert!(!paths.is_empty(), "no .wasm files in {}", dir.display());

    let limits = Limits::osmosis_v33();
    let default_limits = Limits::default();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let results = std::thread::scope(|s| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    let mut admit_ok = 0usize;
                    let mut admit_err: BTreeMap<Reason, Vec<(String, String)>> = BTreeMap::new();
                    let mut describe_ok = 0usize;
                    let mut describe_err: BTreeMap<Reason, Vec<(String, String)>> = BTreeMap::new();
                    let mut default_ok = 0usize;
                    let mut default_err: BTreeMap<Reason, usize> = BTreeMap::new();
                    let mut stats = Stats::default();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(path) = paths.get(i) else { break };
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        let wasm = std::fs::read(path).unwrap();
                        measure(&wasm, &mut stats, &name);
                        match admit(&wasm, &limits) {
                            Ok(_) => admit_ok += 1,
                            Err(r) => admit_err
                                .entry(r.reason)
                                .or_default()
                                .push((name.clone(), r.text)),
                        }
                        match describe(&wasm) {
                            Ok(_) => describe_ok += 1,
                            Err(r) => describe_err
                                .entry(r.reason)
                                .or_default()
                                .push((name.clone(), r.text)),
                        }
                        match admit(&wasm, &default_limits) {
                            Ok(_) => default_ok += 1,
                            Err(r) => *default_err.entry(r.reason).or_default() += 1,
                        }
                        let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        if n.is_multiple_of(250) {
                            eprintln!("progress: {n} / {}", paths.len());
                        }
                    }
                    (
                        admit_ok,
                        admit_err,
                        describe_ok,
                        describe_err,
                        default_ok,
                        default_err,
                        stats,
                    )
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });

    let mut admit_ok = 0usize;
    let mut admit_err: BTreeMap<Reason, Vec<(String, String)>> = BTreeMap::new();
    let mut describe_ok = 0usize;
    let mut describe_err: BTreeMap<Reason, Vec<(String, String)>> = BTreeMap::new();
    let mut default_ok = 0usize;
    let mut default_err: BTreeMap<Reason, usize> = BTreeMap::new();
    let mut stats = Stats::default();
    for (aok, aerr, dok, derr, defok, deferr, st) in results {
        admit_ok += aok;
        for (k, v) in aerr {
            admit_err.entry(k).or_default().extend(v);
        }
        describe_ok += dok;
        for (k, v) in derr {
            describe_err.entry(k).or_default().extend(v);
        }
        default_ok += defok;
        for (k, v) in deferr {
            *default_err.entry(k).or_default() += v;
        }
        stats.merge(st);
    }

    println!("=== Osmosis Corpus Audit ===");
    println!("total contracts: {}", paths.len());
    println!("admit(osmosis_v33): {admit_ok} / {} ok", paths.len());
    for (reason, items) in &admit_err {
        println!("  admit fail {reason:?}: {}", items.len());
        for (n, t) in items.iter().take(20) {
            println!("    {n}: {t}");
        }
    }
    println!("describe: {describe_ok} / {} ok", paths.len());
    for (reason, items) in &describe_err {
        println!("  describe fail {reason:?}: {}", items.len());
        for (n, t) in items.iter().take(20) {
            println!("    {n}: {t}");
        }
    }
    println!("admit(default): {default_ok} / {} ok, errs: {default_err:?}", paths.len());
    println!("=== Worst-case Corpus Metrics ===");
    println!("max_size: {} bytes ({} > 800 KiB)", stats.max_size, stats.over_800k);
    println!("max_table: {}", stats.max_table);
    println!("max_init_mem_pages: {}", stats.max_init_mem_pages);
    println!("max_imports: {}", stats.max_imports);
    println!("max_exports: {} (func: {})", stats.max_exports, stats.max_func_exports);
    println!("max_functions: {}", stats.max_functions);
    println!("max_globals: {}", stats.max_globals);
    println!("max_types: {}", stats.max_types);
    println!("max_params_per_fn: {}", stats.max_params_per_fn);
    println!("max_total_params: {}", stats.max_total_params);
    println!("max_results: {}", stats.max_results);
    println!("max_locals_per_fn: {} ({} > 100)", stats.max_locals_per_fn, stats.over_100_locals_fn);
    println!("max_total_locals: {} ({} > 10,000)", stats.max_total_locals, stats.over_10k_total_locals);
    println!("max_frame_words: {} ({} > 65,556)", stats.max_frame_words, stats.frame_words_gt_65556);
    println!("max_fn_words: {} ({} > 65,556)", stats.max_fn_words, stats.fn_words_gt_65556);
    println!("max_block_depth: {} ({} > 1,000)", stats.max_block_depth, stats.block_depth_gt_1000);
    println!("max_br_table: {}", stats.max_br_table);
    println!("max_memarg_offset: {} ({} >= 0x7fffffc0)", stats.max_memarg_offset, stats.memarg_ge_most_offset);
    println!("max_instructions: {}", stats.max_instructions);
    println!("max_table_x_called: {}", stats.max_table_x_called);
    println!("max_types_x_ins: {}", stats.max_types_x_ins);
    println!("max_slots_x_ins: {}", stats.max_slots_x_ins);
    println!("=== wasmc Compatibility Flags ===");
    println!("has_start: {}", stats.has_start);
    println!("mv_loop_branch_live: {}", stats.multi_value_loop_branch_live);
    println!("mv_loop_branch_dead: {}", stats.multi_value_loop_branch_dead);
    println!("import_gt_4_params: {}", stats.import_gt_4_params);
    println!("entry_gt_3_params: {}", stats.entry_gt_3_params);
    println!("entry_is_import: {}", stats.entry_is_import);
    println!("multi_result_fn: {}", stats.multi_result_fn);
    println!("missing_alloc: {}", stats.missing_alloc);
    println!("exports_gt_1000: {}", stats.exports_gt_1000);
    println!("required capabilities: {:?}", stats.capabilities);
    assert_eq!(admit_ok, paths.len(), "some contracts failed admit(osmosis_v33): {admit_err:?}");
    assert_eq!(describe_ok, paths.len(), "some contracts failed describe: {describe_err:?}");
}
