//! Differential fuzzing: random Wasm modules must behave the same in RIR and in Wasmtime.
//!
//! `FUZZ_MODULES=100000 FUZZ_SEED=7 cargo test --release -p conformance --test fuzz`

use rir::*;
use rir_native::{NativeInstance, NativeModule};
use std::collections::BTreeMap;
use std::sync::Arc;
use wasmtime as wt;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Mostly values at which operators change behavior.
    fn arg(&mut self) -> u64 {
        let r = self.next();
        match r % 4 {
            0 => (self.next() % 5).wrapping_sub(2),
            1 => 1u64 << (self.next() % 64),
            2 => f64::to_bits((self.next() as i32) as f64 / 8.0),
            _ => self.next(),
        }
    }
}

fn config(rng: &mut Rng) -> wasm_smith::Config {
    wasm_smith::Config {
        min_funcs: 1,
        max_funcs: 8,
        max_imports: 0,
        max_memories: 1,
        max_tables: 1,
        max_memory32_bytes: 4 << 16,
        max_table_elements: 50,
        max_instructions: 100 + (rng.next() % 900) as usize,
        export_everything: true,
        allow_start_export: false,
        bulk_memory_enabled: false,
        reference_types_enabled: false,
        simd_enabled: false,
        relaxed_simd_enabled: false,
        exceptions_enabled: false,
        gc_enabled: false,
        tail_call_enabled: false,
        threads_enabled: false,
        memory64_enabled: false,
        wide_arithmetic_enabled: false,
        custom_page_sizes_enabled: false,
        extended_const_enabled: false,
        multi_value_enabled: rng.next() % 2 == 0,
        saturating_float_to_int_enabled: true,
        sign_extension_ops_enabled: true,
        ..Default::default()
    }
}

fn trap_code(t: &wt::Trap) -> Option<Trap> {
    Some(match t {
        wt::Trap::MemoryOutOfBounds => Trap::MemoryOutOfBounds,
        wt::Trap::TableOutOfBounds => Trap::TableOutOfBounds,
        wt::Trap::IndirectCallToNull => Trap::NullFunction,
        wt::Trap::BadSignature => Trap::TypeMismatch,
        wt::Trap::IntegerOverflow => Trap::IntegerOverflow,
        wt::Trap::IntegerDivisionByZero => Trap::DivisionByZero,
        wt::Trap::BadConversionToInteger => Trap::InvalidConversion,
        wt::Trap::UnreachableCodeReached => Trap::Unreachable,
        _ => return None,
    })
}

fn bits(v: &wt::Val) -> u64 {
    match v {
        wt::Val::I32(x) => *x as u32 as u64,
        wt::Val::I64(x) => *x as u64,
        wt::Val::F32(x) => *x as u64,
        wt::Val::F64(x) => *x,
        _ => unreachable!(),
    }
}

/// Wasmtime canonicalizes NaNs in demote and promote. RIR keeps payloads there, as cosmwasm-vm
/// does, so modules that use them are left out. Other tests cover both instructions.
fn converts_floats(wasm: &[u8]) -> bool {
    use wasmparser::{Operator, Parser, Payload};
    Parser::new(0).parse_all(wasm).any(|p| match p.unwrap() {
        Payload::CodeSectionEntry(b) => b
            .get_operators_reader()
            .unwrap()
            .into_iter()
            .any(|o| matches!(o.unwrap(), Operator::F32DemoteF64 | Operator::F64PromoteF32)),
        _ => false,
    })
}

/// Runs one module in both engines. Returns the calls compared and the outcomes seen.
fn compare(engine: &wt::Engine, wasm: &[u8], rng: &mut Rng, tally: &mut BTreeMap<String, u64>) -> Result<(), String> {
    let mut count = |k: String| *tally.entry(k).or_default() += 1;
    // Small frames and blocks exercise block splitting. The limits do not change results.
    let block_insts = if rng.next() % 2 == 0 { 1024 } else { 400 };
    let limits = Limits { results: 100, block_insts, ..Default::default() };
    let m = match translate(wasm, &limits) {
        Ok(m) => m,
        Err(e) => {
            count(format!("module rejected: {e}"));
            return Ok(());
        }
    };
    let m = Module::decode(&m.encode())?;
    let prog = Arc::new(validate(m, &limits, &CostTable::default()).map_err(|e| format!("translator output invalid: {e}"))?);
    let mut vm = Instance::new(prog.clone(), u64::MAX);
    let mut slow = Instance::new_reference(prog.clone(), u64::MAX);
    let native = Arc::new(NativeModule::new(prog.clone()).map_err(|e| format!("native code: {e}"))?);
    let mut native = NativeInstance::new(native, u64::MAX).map_err(|e| e.to_string())?;
    let wm = wt::Module::new(engine, wasm).map_err(|e| e.to_string())?;
    let mut store = wt::Store::new(engine, wt::StoreLimitsBuilder::new().memory_size(512 << 16).build());
    store.limiter(|l| l);
    let inst = wt::Instance::new(&mut store, &wm, &[]).map_err(|e| e.to_string())?;

    for (name, func) in prog.module().exports.clone() {
        let f = inst.get_func(&mut store, &name).unwrap();
        let ty = f.ty(&store);
        for _ in 0..3 {
            let args: Vec<u64> = ty.params().map(|t| {
                let v = rng.arg();
                if matches!(t, wt::ValType::I32 | wt::ValType::F32) { v as u32 as u64 } else { v }
            }).collect();
            let wargs: Vec<wt::Val> = ty.params().zip(&args).map(|(t, &v)| match t {
                wt::ValType::I32 => wt::Val::I32(v as i32),
                wt::ValType::I64 => wt::Val::I64(v as i64),
                wt::ValType::F32 => wt::Val::F32(v as u32),
                _ => wt::Val::F64(v),
            }).collect();
            let mut out = vec![wt::Val::I32(0); ty.results().len()];
            let want = f.call(&mut store, &wargs, &mut out);
            let got = vm.call(&mut NoHost, func, &args);
            let reference = slow.call(&mut NoHost, func, &args);
            if (&got, vm.gas, vm.globals()) != (&reference, slow.gas, slow.globals()) || vm.memory() != slow.memory() {
                return Err(format!("{name}{args:x?}: interpreters differ: {got:x?}, reference {reference:x?}"));
            }
            let r = native.call(&mut NoHost, func, &args);
            if (&r, native.gas(), native.globals()) != (&reference, slow.gas, slow.globals())
                || native.memory() != slow.memory()
            {
                return Err(format!("{name}{args:x?}: native code differs: {r:x?}, reference {reference:x?}"));
            }
            if matches!(got, Err(Trap::CallDepth | Trap::SlotStack)) {
                // Recursion limits differ by design, and state differs from here on.
                count("call: recursion limit".into());
                return Ok(());
            }
            match (&got, &want) {
                (Ok(g), Ok(())) => {
                    let w: Vec<u64> = out.iter().map(bits).collect();
                    if *g != w {
                        return Err(format!("{name}{args:x?}: got {g:x?}, want {w:x?}"));
                    }
                    count("call: returned".into());
                }
                (Err(g), Err(e)) => {
                    let w = e.downcast_ref::<wt::Trap>();
                    if w == Some(&wt::Trap::StackOverflow) {
                        count("call: recursion limit".into());
                        return Ok(());
                    }
                    if w.and_then(trap_code) != Some(*g) {
                        return Err(format!("{name}{args:x?}: got {g:?}, want {w:?}"));
                    }
                    count(format!("call: {g:?}"));
                }
                (g, w) => return Err(format!("{name}{args:x?}: got {g:x?}, want {w:?}")),
            }
            // State must match after every call, also after traps.
            let mut memories = 0;
            let mut globals = vec![];
            for p in wasmparser::Parser::new(0).parse_all(wasm) {
                if let Ok(wasmparser::Payload::ExportSection(s)) = p {
                    for e in s {
                        let e = e.unwrap();
                        match e.kind {
                            wasmparser::ExternalKind::Global => globals.push((e.name, e.index)),
                            wasmparser::ExternalKind::Memory => {
                                let mem = inst.get_memory(&mut store, e.name).unwrap();
                                if mem.data(&store) != vm.memory() {
                                    let (w, g) = (mem.data(&store), vm.memory());
                                    let at = w.iter().zip(g).position(|(a, b)| a != b);
                                    return Err(format!(
                                        "{name}{args:x?} -> {got:?}: memory differs, sizes {} {}, at {at:x?}: got {:x?}, want {:x?}",
                                        g.len(), w.len(), at.map(|a| &g[a & !7..(a & !7) + 8]), at.map(|a| &w[a & !7..(a & !7) + 8]),
                                    ));
                                }
                                memories += 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
            for (g, i) in globals {
                let w = inst.get_global(&mut store, g).unwrap().get(&mut store);
                if bits(&w) != vm.globals()[i as usize] {
                    return Err(format!("{name}{args:x?}: global {i} differs"));
                }
            }
            if memories > 0 {
                count("memory compared".into());
            }
        }
    }
    count("modules run".into());
    Ok(())
}

#[test]
fn same_as_wasmtime() {
    let env = |k: &str, d: u64| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    let (n, seed) = (env("FUZZ_MODULES", 4_000), env("FUZZ_SEED", 1));
    let threads = 4;
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads).map(|t| s.spawn(move || {
            let mut c = wt::Config::new();
            c.cranelift_nan_canonicalization(true).cranelift_opt_level(wt::OptLevel::None);
            let engine = wt::Engine::new(&c).unwrap();
            let mut tally = BTreeMap::new();
            let mut failures = vec![];
            for i in (t..n).step_by(threads as usize) {
                let mut rng = Rng(seed << 32 | i);
                let data: Vec<u8> = (0..1024 + rng.next() % 4096).flat_map(|_| rng.next().to_le_bytes()).collect();
                let cfg = config(&mut rng);
                let mut u = arbitrary::Unstructured::new(&data);
                let Ok(mut m) = wasm_smith::Module::new(cfg, &mut u) else { continue };
                if m.ensure_termination(2_000).is_err() { continue }
                let wasm = m.to_bytes();
                if converts_floats(&wasm) {
                    *tally.entry("module skipped: NaN payloads visible".to_string()).or_default() += 1;
                    continue;
                }
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| compare(&engine, &wasm, &mut rng, &mut tally)));
                let r = r.unwrap_or_else(|_| Err("panic".into()));
                if let Err(e) = r {
                    let path = format!("{}/../../target/fuzz-fail-{seed}-{i}.wasm", env!("CARGO_MANIFEST_DIR"));
                    std::fs::write(&path, &wasm).unwrap();
                    failures.push(format!("{i}: {e} ({} bytes)", wasm.len()));
                }
            }
            (tally, failures)
        })).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut tally: BTreeMap<String, u64> = BTreeMap::new();
    let mut failures = vec![];
    for (t, f) in results {
        for (k, v) in t {
            *tally.entry(k).or_default() += v;
        }
        failures.extend(f);
    }
    for (k, v) in &tally {
        println!("{v:>8}  {k}");
    }
    println!("{:>8}  failures", failures.len());
    for f in failures.iter().take(20) {
        println!("  {f}");
    }
    assert!(failures.is_empty());
    assert!(tally["modules run"] > n / 3);
}
