//! Compares RIR's interpreter with cosmwasm-vm (compiled with Singlepass) on real contracts.
use cosmwasm_vm::testing::*;
use cosmwasm_vm::{call_execute_raw, Size};
use rir::Limits;
use rir_native::NativeModule;
use std::sync::Arc;
use rir_cosmwasm::{load, Contract};
use serde_json::{json, Value};
use std::time::Instant;

fn main() {
    // `bench profile [message]` runs only the interpreter, for use under a profiler.
    if std::env::args().nth(1).as_deref() == Some("profile") {
        let mut c = Contract::new(load(&read("cyberpunk"), &Limits::default()).unwrap(), mock_backend(&[]), u64::MAX);
        let env = serde_json::to_vec(&mock_env()).unwrap();
        let info = serde_json::to_vec(&mock_info("x", &[])).unwrap();
        let argon = r#"{"argon2":{"mem_cost":256,"time_cost":4}}"#;
        let msg = std::env::args().nth(2);
        let n = if msg.is_some() { 1000 } else { 1 };
        for _ in 0..n {
            c.call("execute", &[&env, &info, msg.as_deref().unwrap_or(argon).as_bytes()], false, 1 << 20).unwrap();
        }
        return;
    }
    let creator = MockApi::default().addr_make("alice");
    let bob = MockApi::default().addr_make("bob");
    let transfer = json!({"transfer": {"recipient": bob, "amount": "1"}});
    let token = json!({"name": "Token", "symbol": "TOK", "decimals": 6,
        "initial_balances": [{"address": creator, "amount": "1000000000"}], "mint": null, "marketing": null});
    let nothing = json!({});
    let argon = json!({"argon2": {"mem_cost": 256, "time_cost": 4}});
    let noop = json!({"noop": {}});
    println!("{:<26}{:>14}{:>14}{:>16}{:>10}{:>14}{:>14}", "median per call", "rir interp us", "rir native us", "singlepass us", "nat/sp", "rir gas", "gas per ns");
    for (label, file, init, msg, n) in [
        ("cyberpunk noop", "cyberpunk", &nothing, &noop, 2000),
        ("cw20 transfer", "cw20_base", &token, &transfer, 2000),
        ("argon2 256 KiB x4", "cyberpunk", &nothing, &argon, 15),
    ] {
        run(label, file, &creator, init, msg, n);
    }
    println!();
    println!("{:<26}{:>14}", "median per call", "wasmi us");
    wasmi_baseline("cyberpunk noop", &noop, 2000);
    wasmi_baseline("argon2 256 KiB x4", &argon, 15);
    println!();
    println!("{:<26}{:>14}{:>14}", "new instance, small call", "rir interp us", "rir native us");
    for file in ["cyberpunk", "cw20_base"] {
        let program = load(&read(file), &Limits::default()).unwrap();
        let module = Arc::new(NativeModule::new(program.clone()).unwrap());
        let (env, info) = (serde_json::to_vec(&mock_env()).unwrap(), serde_json::to_vec(&mock_info("x", &[])).unwrap());
        // An unknown message, which the contract parses and rejects.
        let once = |mut c: Contract<_, _, _>| drop(c.call("execute", &[&env, &info, b"{\"x\":{}}"], false, 1 << 20).unwrap());
        let interp = median(500, || once(Contract::new(program.clone(), mock_backend(&[]), u64::MAX)));
        let native = median(500, || once(Contract::new_native(module.clone(), mock_backend(&[]), u64::MAX).unwrap()));
        println!("{file:<26}{interp:>14.1}{native:>14.1}");
    }
    println!();
    println!(
        "{:<26}{:>14}{:>14}{:>14}{:>16}{:>12}{:>12}",
        "store a contract", "to rir ms", "compile ms", "check ms", "singlepass ms", "wasm KiB", "native KiB"
    );
    for file in ["cw20_base", "cyberpunk", "ibc_reflect"] {
        let wasm = read(file);
        let rir = median(15, || drop(load(&wasm, &Limits::default()).unwrap()));
        // An engine compiles one module only, because of its metering state.
        let sp = median(15, || {
            let engine = cosmwasm_vm::internals::make_compiling_engine(Some(Size::mebi(32)), None);
            drop(cosmwasm_vm::internals::compile(&engine, &wasm).unwrap())
        });
        let program = load(&wasm, &Limits::default()).unwrap();
        let compile = median(15, || drop(rir_native::compile(&program).unwrap()));
        let code = rir_native::compile(&program).unwrap();
        let check = median(15, || drop(rir_check::check(&program, &code).unwrap()));
        println!(
            "{file:<26}{:>14.1}{:>14.1}{:>14.1}{:>16.1}{:>12}{:>12}",
            rir / 1e3, compile / 1e3, check / 1e3, sp / 1e3, wasm.len() / 1024, code.len() / 1024
        );
    }
}

fn read(file: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../target/contracts/{file}.wasm", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// Median time in microseconds, after a warm-up.
fn median(n: usize, mut f: impl FnMut()) -> f64 {
    (0..n / 10).for_each(|_| f());
    let mut t: Vec<f64> = (0..n)
        .map(|_| {
            let s = Instant::now();
            f();
            s.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[n / 2]
}

fn run(label: &str, file: &str, sender: &str, init: &Value, msg: &Value, n: usize) {
    let wasm = read(file);
    let env = serde_json::to_vec(&mock_env()).unwrap();
    let info = serde_json::to_vec(&mock_info(sender, &[])).unwrap();
    let (init, msg) = (serde_json::to_vec(init).unwrap(), serde_json::to_vec(msg).unwrap());

    let program = load(&wasm, &Limits::default()).unwrap();
    let mut c = Contract::new(program.clone(), mock_backend(&[]), u64::MAX);
    c.call("instantiate", &[&env, &info, &init], false, 1 << 20).unwrap();
    let before = c.gas();
    let first = c.call("execute", &[&env, &info, &msg], false, 1 << 20).unwrap();
    assert!(first.starts_with(b"{\"ok\""), "{}", String::from_utf8_lossy(&first));
    let gas = before - c.gas();
    let rir = median(n, || drop(c.call("execute", &[&env, &info, &msg], false, 1 << 20).unwrap()));

    let o = MockInstanceOptions { gas_limit: u64::MAX / 2, memory_limit: Some(Size::mebi(32)), ..Default::default() };
    let mut r = mock_instance_with_options(&wasm, o);
    cosmwasm_vm::call_instantiate_raw(&mut r, &env, &info, &init).unwrap();
    let sp = median(n, || drop(call_execute_raw(&mut r, &env, &info, &msg).unwrap()));
    let module = Arc::new(NativeModule::new(program).unwrap());
    let mut c = Contract::new_native(module, mock_backend(&[]), u64::MAX).unwrap();
    c.call("instantiate", &[&env, &info, &init], false, 1 << 20).unwrap();
    let native = median(n, || drop(c.call("execute", &[&env, &info, &msg], false, 1 << 20).unwrap()));
    println!("{label:<26}{rir:>14.1}{native:>14.1}{sp:>16.1}{:>10.2}{gas:>14}{:>14.2}", native / sp, gas as f64 / native / 1e3);
}

/// Interpreting the Wasm directly, with wasmi and fuel metering.
fn wasmi_baseline(label: &str, msg: &Value, n: usize) {
    use wasmi::*;
    let wasm = read("cyberpunk");
    let mut config = Config::default();
    config.consume_fuel(true);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, &wasm[..]).unwrap();
    let mut store = Store::new(&engine, ());
    store.set_fuel(u64::MAX).unwrap();
    let mut linker = Linker::<()>::new(&engine);
    for i in module.imports() {
        // The benchmark makes no host calls that need a result.
        let ty = i.ty().func().unwrap().clone();
        linker
            .func_new(i.module(), i.name(), ty.clone(), move |_, _, out| {
                for (o, t) in out.iter_mut().zip(ty.results()) {
                    *o = Val::default_for_ty(*t);
                }
                Ok(())
            })
            .unwrap();
    }
    let inst = linker.instantiate_and_start(&mut store, &module).unwrap();
    let memory = inst.get_memory(&store, "memory").unwrap();
    let allocate = inst.get_typed_func::<u32, u32>(&store, "allocate").unwrap();
    let execute = inst.get_typed_func::<(u32, u32, u32), u32>(&store, "execute").unwrap();
    let args = [
        serde_json::to_vec(&mock_env()).unwrap(),
        serde_json::to_vec(&mock_info("x", &[])).unwrap(),
        serde_json::to_vec(msg).unwrap(),
    ];
    let t = median(n, || {
        let p: Vec<u32> = args
            .iter()
            .map(|a| {
                let p = allocate.call(&mut store, a.len() as u32).unwrap();
                let mut offset = [0; 4];
                memory.read(&store, p as usize, &mut offset).unwrap();
                memory.write(&mut store, u32::from_le_bytes(offset) as usize, a).unwrap();
                memory.write(&mut store, p as usize + 8, &(a.len() as u32).to_le_bytes()).unwrap();
                p
            })
            .collect();
        let region = execute.call(&mut store, (p[0], p[1], p[2])).unwrap() as usize;
        // Make sure the contract did the work and did not return an error early.
        let mut header = [0; 12];
        memory.read(&store, region, &mut header).unwrap();
        let word = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap()) as usize;
        let mut out = vec![0; word(8)];
        memory.read(&store, word(0), &mut out).unwrap();
        assert!(out.starts_with(b"{\"ok\""), "{}", String::from_utf8_lossy(&out));
    });
    println!("{label:<26}{t:>14.1}");
}
