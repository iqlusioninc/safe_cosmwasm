//! `vm DIR`: runs cases in cosmwasm-vm and prints test vectors. `wasmi FILE`: runs a rewritten module.
use cosmwasm_vm::testing::{
    MockApi, MockInstanceOptions, mock_env, mock_info, mock_instance_with_options,
};
use cosmwasm_vm::{call_execute_raw, call_instantiate_raw};
use std::{env, fs, time::Instant};

fn vm(dir: &str) {
    let a = MockApi::default().addr_make("alice");
    let b = MockApi::default().addr_make("bob");
    let hack = format!(r#"{{"verifier":"{a}","beneficiary":"{b}"}}"#);
    let cw20 = format!(
        r#"{{"name":"Token","symbol":"TOK","decimals":6,"initial_balances":[{{"address":"{a}","amount":"1000"}},{{"address":"{b}","amount":"77"}}]}}"#
    );
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    for f in files {
        let name = f.file_stem().unwrap().to_str().unwrap().to_string();
        let wasm = fs::read(&f).unwrap();
        let base = name.rsplit_once('-').unwrap().0;
        let mut cases = vec![("instantiate", "{}".to_string())];
        if base.starts_with("hackatom") {
            cases = vec![("instantiate", hack.clone())];
        }
        if base.starts_with("cw20_base") {
            cases = vec![("instantiate", cw20.clone())];
        }
        if base.starts_with("cyberpunk") {
            cases.push((
                "execute",
                r#"{"argon2":{"mem_cost":256,"time_cost":20}}"#.into(),
            ));
        }
        for (entry, msg) in cases {
            let mut o = MockInstanceOptions::default();
            o.gas_limit = u64::MAX / 4;
            let Ok(made) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                mock_instance_with_options(&wasm, o)
            })) else {
                eprintln!("skip {name}: cosmwasm-vm refuses it");
                continue;
            };
            let mut i = made;
            let e = serde_json::to_vec(&mock_env()).unwrap();
            let n = serde_json::to_vec(&mock_info(&a, &[])).unwrap();
            let t = Instant::now();
            let r = if entry == "execute" {
                call_execute_raw(&mut i, &e, &n, msg.as_bytes())
            } else {
                call_instantiate_raw(&mut i, &e, &n, msg.as_bytes())
            };
            let us = t.elapsed().as_micros();
            let gas = i.create_gas_report().used_internally;
            let out = match r {
                Ok(b) => hex::encode(b),
                Err(x) => {
                    eprintln!(
                        "{name} {entry}: {}",
                        x.to_string().chars().take(140).collect::<String>()
                    );
                    "error".into()
                }
            };
            println!(
                "{name} {entry} {} {} {} {out} {us} {gas}",
                hex::encode(&e),
                hex::encode(&n),
                hex::encode(msg.as_bytes())
            );
        }
    }
}

fn wasmi_run(file: &str) {
    use wasmi::*;
    let engine = Engine::default();
    let module = Module::new(&engine, &fs::read(file).unwrap()[..]).unwrap();
    let mut store = Store::new(&engine, ());
    let i = Linker::<()>::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .unwrap();
    let f = i.get_typed_func::<(), i32>(&store, "zz_run").unwrap();
    let t = Instant::now();
    let r = f.call(&mut store, ());
    let us = t.elapsed().as_micros();
    let Ok(region) = r else {
        println!("trap {us}");
        return;
    };
    let len = i
        .get_typed_func::<i32, i32>(&store, "zz_len")
        .unwrap()
        .call(&mut store, region)
        .unwrap();
    let word = i
        .get_typed_func::<(i32, i32), i32>(&store, "zz_word")
        .unwrap();
    let mut out = Vec::new();
    for at in (0..len).step_by(4) {
        out.extend(word.call(&mut store, (region, at)).unwrap().to_le_bytes());
    }
    out.truncate(len as usize);
    println!("{} {us}", hex::encode(out));
}

fn mvp(dir: &str) {
    use wasmi::*;
    let names = [
        "sign-extension",
        "bulk-memory",
        "saturating-float",
        "multi-value",
        "reference-types",
    ];
    for f in fs::read_dir(dir).unwrap() {
        let f = f.unwrap().path();
        let w = fs::read(&f).unwrap();
        let ok = |off: &[usize]| {
            let mut c = Config::default();
            c.wasm_tail_call(false).wasm_extended_const(false);
            c.wasm_sign_extension(!off.contains(&0))
                .wasm_bulk_memory(!off.contains(&1))
                .wasm_saturating_float_to_int(!off.contains(&2));
            c.wasm_multi_value(!off.contains(&3))
                .wasm_reference_types(!off.contains(&4));
            Module::new(&Engine::new(&c), &w[..]).is_ok()
        };
        let needs: Vec<_> = (0..5)
            .filter(|i| !ok(&if *i == 1 { vec![1, 4] } else { vec![*i] }))
            .map(|i| names[i])
            .collect();
        println!(
            "{} mvp={} needs={}",
            f.file_stem().unwrap().to_str().unwrap(),
            ok(&[0, 1, 2, 3, 4]),
            needs.join("+")
        );
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    if a[1] == "mvp" {
        mvp(&a[2])
    } else if a[1] == "vm" {
        vm(&a[2])
    } else {
        wasmi_run(&a[2])
    }
}
