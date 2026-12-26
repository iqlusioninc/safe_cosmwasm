//! Runs the official Wasm spec tests through translate, validate and interpret.
//! Run `scripts/fetch-testsuite.sh` first.

use rir::*;
use rir_native::{NativeInstance, NativeModule};
use std::collections::BTreeMap;
use std::sync::Arc;
use wast::core::{NanPattern, WastArgCore, WastRetCore};
use wast::parser::{self, ParseBuffer};
use wast::{QuoteWat, WastArg, WastDirective, WastExecute, WastRet, Wat};

/// Files for features that CosmWasm does not accept are not run.
const FILES: &[&str] = &[
    "address", "align", "block", "br", "br_if", "br_table", "call", "call_indirect", "comments", "const",
    "conversions", "custom", "data", "elem", "endianness", "exports", "f32", "f32_bitwise", "f32_cmp", "f64",
    "f64_bitwise", "f64_cmp", "fac", "float_exprs", "float_literals", "float_memory", "float_misc", "forward",
    "func", "func_ptrs", "global", "i32", "i64", "if", "imports", "int_exprs", "int_literals", "labels",
    "left-to-right", "load", "local_get", "local_set", "local_tee", "loop", "memory", "memory_grow",
    "memory_redundancy", "memory_size", "memory_trap", "names", "nop", "return", "select", "stack", "start",
    "store", "switch", "token", "traps", "type", "unreachable", "unreached-invalid", "unreached-valid", "unwind",
    "utf8-custom-section-id", "utf8-import-field", "utf8-import-module", "utf8-invalid-encoding",
];

struct Printer;
impl Host for Printer {
    fn call(&mut self, _: &mut dyn Vm, _: u32, _: [u64; 6]) -> Result<u64, Trap> {
        Ok(0)
    }
}

#[derive(Default)]
struct Tally {
    passed: u32,
    skipped: BTreeMap<String, u32>,
    failed: Vec<String>,
}

fn limits() -> Limits {
    // The suite uses multi-value functions and large jump tables on purpose.
    Limits { results: 100, functions: 100_000, jump_entries: 1 << 20, ..Default::default() }
}

fn build(wasm: &[u8]) -> Result<Box<dyn Vm>, String> {
    if let Err(e) = wasmparser::Validator::new_with_features(rir::translate::wasm_features()).validate_all(wasm) {
        return Err(format!("validation: {}", e.message()));
    }
    let limits = limits();
    let m = translate(wasm, &limits)?;
    if let Some(i) = m.imports.iter().find(|i| !i.name.starts_with("spectest.print")) {
        return Err(format!("import {}", i.name.split('.').next().unwrap()));
    }
    // Every translated module must survive a round trip and pass the validator.
    let m = Module::decode(&m.encode()).unwrap();
    let p = validate(m, &limits, &CostTable::default()).unwrap_or_else(|e| panic!("translator output invalid: {e}"));
    // `SPEC_ENGINE` can choose `reference` or `native` instead of the fast interpreter.
    let p = Arc::new(p);
    Ok(match std::env::var("SPEC_ENGINE").as_deref() {
        Ok("reference") => Box::new(Instance::new_reference(p, u64::MAX)),
        Ok("native") => {
            let native = Arc::new(NativeModule::new(p).unwrap_or_else(|e| panic!("native code: {e}")));
            Box::new(NativeInstance::new(native, u64::MAX).unwrap())
        }
        _ => Box::new(Instance::new(p, u64::MAX)),
    })
}

fn arg(a: &WastArg) -> Option<u64> {
    let WastArg::Core(a) = a else { return None };
    Some(match a {
        WastArgCore::I32(v) => *v as u32 as u64,
        WastArgCore::I64(v) => *v as u64,
        WastArgCore::F32(v) => v.bits as u64,
        WastArgCore::F64(v) => v.bits,
        _ => return None,
    })
}

fn matches(r: &WastRetCore, v: u64) -> bool {
    match r {
        WastRetCore::I32(x) => v == *x as u32 as u64,
        WastRetCore::I64(x) => v == *x as u64,
        WastRetCore::F32(NanPattern::Value(x)) => v == x.bits as u64,
        WastRetCore::F64(NanPattern::Value(x)) => v == x.bits,
        WastRetCore::F32(NanPattern::CanonicalNan) => v & 0x7fff_ffff == 0x7fc0_0000,
        WastRetCore::F64(NanPattern::CanonicalNan) => v & !(1 << 63) == 0x7ff8 << 48,
        WastRetCore::F32(NanPattern::ArithmeticNan) => v & 0x7fc0_0000 == 0x7fc0_0000,
        WastRetCore::F64(NanPattern::ArithmeticNan) => v & 0x7ff8 << 48 == 0x7ff8 << 48,
        WastRetCore::Either(rs) => rs.iter().any(|r| matches(r, v)),
        _ => false,
    }
}

fn trap_matches(message: &str, t: Trap) -> bool {
    match message {
        "integer divide by zero" => t == Trap::DivisionByZero,
        "integer overflow" => t == Trap::IntegerOverflow,
        "invalid conversion to integer" => t == Trap::InvalidConversion,
        "unreachable" => t == Trap::Unreachable,
        "out of bounds memory access" => t == Trap::MemoryOutOfBounds,
        "undefined element" | "out of bounds table access" => t == Trap::TableOutOfBounds,
        "indirect call type mismatch" => t == Trap::TypeMismatch,
        "call stack exhausted" => matches!(t, Trap::CallDepth | Trap::SlotStack),
        m => m.starts_with("uninitialized element") && t == Trap::NullFunction,
    }
}

fn execute(vms: &mut BTreeMap<String, Box<dyn Vm>>, e: WastExecute) -> Result<Result<Vec<u64>, Trap>, String> {
    match e {
        WastExecute::Invoke(i) => {
            let vm = vms.get_mut(i.module.map_or("", |m| m.name())).ok_or("module was skipped")?;
            let args = i.args.iter().map(arg).collect::<Option<Vec<_>>>().ok_or("argument type")?;
            let f = vm.program().module().export(i.name).ok_or("no such function")?;
            Ok(vm.call(&mut Printer, f, &args))
        }
        WastExecute::Get { .. } => Err("global exports".into()),
        WastExecute::Wat(_) => Err("trap during instantiation".into()),
    }
}

fn run_file(name: &str, t: &mut Tally) {
    let path = format!("{}/../../target/testsuite/{name}.wast", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).expect("run scripts/fetch-testsuite.sh first");
    let mut lexer = wast::lexer::Lexer::new(&text);
    lexer.allow_confusing_unicode(true);
    let buf = ParseBuffer::new_with_lexer(lexer).unwrap();
    let wast = parser::parse::<wast::Wast>(&buf).unwrap();
    let mut vms: BTreeMap<String, Box<dyn Vm>> = BTreeMap::new();
    let mut registered = false;
    for d in wast.directives {
        let at = format!("{name}.wast:{}", d.span().linecol_in(&text).0 + 1);
        let mut skip = |why: String| *t.skipped.entry(why).or_default() += 1;
        match d {
            WastDirective::Module(mut m) => {
                let id = m.name().map(|n| n.name().to_string());
                match build(&m.encode().unwrap()) {
                    Ok(vm) => {
                        if let Some(id) = id {
                            // Named modules are also the current module, so keep both.
                            let again = build(&m.encode().unwrap()).unwrap();
                            vms.insert(id, again);
                        }
                        vms.insert(String::new(), vm);
                        t.passed += 1;
                    }
                    Err(e) => {
                        // A skipped module may have changed a table it shares with registered ones.
                        if registered {
                            vms.clear();
                        }
                        vms.remove("");
                        skip(format!("module: {e}"));
                    }
                }
            }
            WastDirective::AssertReturn { exec, results, .. } => match execute(&mut vms, exec) {
                Err(e) => skip(e),
                Ok(Ok(v)) => {
                    let ok = v.len() == results.len()
                        && results.iter().zip(&v).all(|(r, v)| matches!(r, WastRet::Core(r) if matches(r, *v)));
                    if ok {
                        t.passed += 1;
                    } else {
                        t.failed.push(format!("{at}: got {v:x?}, want {results:?}"));
                    }
                }
                Ok(Err(e)) => t.failed.push(format!("{at}: {e}")),
            },
            WastDirective::AssertTrap { exec, message, .. } => match execute(&mut vms, exec) {
                Err(e) => skip(e),
                Ok(Err(e)) if trap_matches(message, e) => t.passed += 1,
                Ok(r) => t.failed.push(format!("{at}: got {r:?}, want {message}")),
            },
            WastDirective::AssertExhaustion { call, message, .. } => {
                match execute(&mut vms, WastExecute::Invoke(call)) {
                    Err(e) => skip(e),
                    Ok(Err(e)) if trap_matches(message, e) => t.passed += 1,
                    Ok(r) => t.failed.push(format!("{at}: got {r:?}, want {message}")),
                }
            }
            WastDirective::Invoke(i) => match execute(&mut vms, WastExecute::Invoke(i)) {
                Err(e) => skip(e),
                Ok(Ok(_)) => t.passed += 1,
                Ok(Err(e)) => t.failed.push(format!("{at}: {e}")),
            },
            WastDirective::AssertInvalid { mut module, message, .. }
            | WastDirective::AssertMalformed { mut module, message, .. } => {
                // Text that does not parse never reaches the translator.
                let is_text = matches!(module, QuoteWat::QuoteModule(..));
                match module.encode() {
                    _ if is_text => skip("malformed text".into()),
                    Err(e) => t.failed.push(format!("{at}: {e}")),
                    Ok(wasm) => match translate(&wasm, &limits()) {
                        Err(_) => t.passed += 1,
                        Ok(_) => t.failed.push(format!("{at}: accepted, want {message}")),
                    },
                }
            }
            WastDirective::AssertUnlinkable { module: Wat::Module(_) | Wat::Component(_), .. } => skip("linking".into()),
            WastDirective::Register { .. } => {
                registered = true;
                skip("linking".into());
            }
            _ => skip("other directive".into()),
        }
    }
}

#[test]
fn spec_testsuite() {
    let mut t = Tally::default();
    for f in FILES {
        run_file(f, &mut t);
    }
    println!("passed {}", t.passed);
    for (why, n) in &t.skipped {
        println!("skipped {n:>5}  {why}");
    }
    println!("failed {}", t.failed.len());
    for f in t.failed.iter().take(60) {
        println!("  {f}");
    }
    assert!(t.failed.is_empty());
    assert!(t.passed > 15_000, "most of the suite must run");
}
