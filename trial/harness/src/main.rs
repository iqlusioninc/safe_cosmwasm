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

/// Runs a sequence of calls on each contract, each in a new instance over the same storage, and prints for
/// each call its arguments, the storage before and after it, and what it gave.
fn seq(dir: &str) {
    use cosmwasm_std::Order;
    use cosmwasm_vm::testing::{MockStorage, mock_backend, mock_instance_options};
    use cosmwasm_vm::{Instance, Storage, call_query_raw};
    let api = MockApi::default();
    let (a, b) = (api.addr_make("alice"), api.addr_make("bob"));
    let i = |m: String| ("instantiate", m);
    let e = |m: String| ("execute", m);
    let q = |m: String| ("query", m);
    let plans: Vec<(&str, Vec<(&str, String)>)> = vec![
        (
            "cw20_base",
            vec![
                i(format!(
                    r#"{{"name":"Token","symbol":"TOK","decimals":6,"initial_balances":[{{"address":"{a}","amount":"1000"}},{{"address":"{b}","amount":"77"}}]}}"#
                )),
                e(format!(
                    r#"{{"transfer":{{"recipient":"{b}","amount":"10"}}}}"#
                )),
                e(r#"{"burn":{"amount":"5"}}"#.into()),
                e(format!(
                    r#"{{"increase_allowance":{{"spender":"{b}","amount":"9"}}}}"#
                )),
                e(format!(
                    r#"{{"decrease_allowance":{{"spender":"{b}","amount":"9"}}}}"#
                )),
                e(format!(
                    r#"{{"transfer":{{"recipient":"{b}","amount":"5000"}}}}"#
                )),
                q(format!(r#"{{"balance":{{"address":"{b}"}}}}"#)),
                q(r#"{"token_info":{}}"#.into()),
                q(format!(
                    r#"{{"allowance":{{"owner":"{a}","spender":"{b}"}}}}"#
                )),
                q(r#"{"all_accounts":{}}"#.into()),
            ],
        ),
        (
            "contract",
            vec![
                i(r#"{"count":17}"#.into()),
                e(r#"{"increment":{}}"#.into()),
                q(r#"{"get_count":{}}"#.into()),
                e(r#"{"reset":{"count":5}}"#.into()),
                q(r#"{"get_count":{}}"#.into()),
            ],
        ),
        (
            "cw_template",
            vec![
                i(r#"{"count":17}"#.into()),
                e(r#"{"increment":{}}"#.into()),
                q(r#"{"get_count":{}}"#.into()),
                e(r#"{"reset":{"count":5}}"#.into()),
                q(r#"{"get_count":{}}"#.into()),
            ],
        ),
        (
            "cw1_whitelist",
            vec![
                i(format!(r#"{{"admins":["{a}"],"mutable":true}}"#)),
                q(r#"{"admin_list":{}}"#.into()),
                e(format!(r#"{{"update_admins":{{"admins":["{a}","{b}"]}}}}"#)),
                e(r#"{"freeze":{}}"#.into()),
                q(r#"{"admin_list":{}}"#.into()),
            ],
        ),
        (
            "reflect",
            vec![
                i("{}".into()),
                e(format!(r#"{{"change_owner":{{"owner":"{b}"}}}}"#)),
                q(r#"{"owner":{}}"#.into()),
                e(format!(r#"{{"change_owner":{{"owner":"{b}"}}}}"#)),
            ],
        ),
        (
            "hackatom",
            vec![
                i(format!(r#"{{"verifier":"{a}","beneficiary":"{b}"}}"#)),
                q(r#"{"verifier":{}}"#.into()),
                e(r#"{"release":{}}"#.into()),
            ],
        ),
        (
            "cw20_ics20",
            vec![
                i(format!(
                    r#"{{"default_timeout":100,"gov_contract":"{a}","allowlist":[]}}"#
                )),
                q(r#"{"config":{}}"#.into()),
            ],
        ),
        (
            "ibc_reflect",
            vec![
                i(r#"{"reflect_code_id":7}"#.into()),
                q(r#"{"account":{"channel_id":"channel-1"}}"#.into()),
            ],
        ),
        (
            "staking",
            vec![i(format!(
                r#"{{"name":"S","symbol":"STK","decimals":6,"validator":"{a}","exit_tax":"0.1","min_withdrawal":"50"}}"#
            ))],
        ),
        (
            "queue",
            vec![i("{}".into()), e(r#"{"enqueue":{"value":42}}"#.into())],
        ),
    ];
    let dump = |s: &mut MockStorage| {
        let it = s.scan(None, None, Order::Ascending).0.unwrap();
        let all = s.all(it).0.unwrap();
        if all.is_empty() {
            return "-".to_string();
        }
        all.iter()
            .map(|(k, v)| format!("{}:{}", hex::encode(k), hex::encode(v)))
            .collect::<Vec<_>>()
            .join(",")
    };
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    for f in files {
        let name = f.file_stem().unwrap().to_str().unwrap().to_string();
        let Some((_, plan)) = plans
            .iter()
            .find(|p| name.starts_with(p.0) && !name.starts_with("ibc_reflect_send"))
        else {
            continue;
        };
        let wasm = fs::read(&f).unwrap();
        // Only contracts that cosmwasm-vm accepts.
        let mut o = MockInstanceOptions::default();
        o.gas_limit = 1;
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drop(mock_instance_with_options(&wasm, o))
        }))
        .is_err()
        {
            continue;
        }
        let mut storage = MockStorage::default();
        for (step, (entry, msg)) in plan.iter().enumerate() {
            let before = dump(&mut storage);
            let mut backend = mock_backend(&[]);
            backend.storage = storage;
            let (mut options, memory) = mock_instance_options();
            options.gas_limit = u64::MAX / 4;
            let mut inst = Instance::from_code(&wasm, backend, options, memory).unwrap();
            let env = serde_json::to_vec(&mock_env()).unwrap();
            let info = serde_json::to_vec(&mock_info(&a, &[])).unwrap();
            let m = msg.as_bytes();
            let args = if *entry == "query" {
                vec![&env[..], m]
            } else {
                vec![&env[..], &info[..], m]
            };
            let r = match *entry {
                "instantiate" => call_instantiate_raw(&mut inst, &env, &info, m),
                "execute" => call_execute_raw(&mut inst, &env, &info, m),
                _ => call_query_raw(&mut inst, &env, m),
            };
            let out = r.map(hex::encode).unwrap_or_else(|x| {
                eprintln!("{name} {step}: {x}");
                "error".into()
            });
            storage = inst.recycle().unwrap().storage;
            let after = dump(&mut storage);
            println!(
                "{name} {step} {entry} {} {before} {after} {out}",
                args.iter().map(hex::encode).collect::<Vec<_>>().join(",")
            );
        }
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    if a[1] == "seq" {
        seq(&a[2])
    } else if a[1] == "mvp" {
        mvp(&a[2])
    } else if a[1] == "vm" {
        vm(&a[2])
    } else {
        wasmi_run(&a[2])
    }
}
