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

/// cosmwasm-vm's mock chain, which keeps what it was asked and what it answered.
struct Chain {
    mock: cosmwasm_vm::testing::MockQuerier,
    said: Said,
}
type Said = std::rc::Rc<std::cell::RefCell<std::collections::BTreeMap<Vec<u8>, Vec<u8>>>>;

impl cosmwasm_vm::Querier for Chain {
    fn query_raw(
        &self,
        request: &[u8],
        gas: u64,
    ) -> cosmwasm_vm::BackendResult<
        cosmwasm_std::SystemResult<cosmwasm_std::ContractResult<cosmwasm_std::Binary>>,
    > {
        let r = self.mock.query_raw(request, gas);
        if let Ok(answer) = &r.0 {
            let answer = cosmwasm_vm::to_vec(answer).unwrap();
            self.said.borrow_mut().insert(request.to_vec(), answer);
        }
        r
    }
}

/// A chain where the contract has a balance and alice is a validator.
fn chain() -> (Chain, Said) {
    use cosmwasm_std::{Decimal, Validator, coins};
    let mut mock = cosmwasm_vm::testing::MockQuerier::new(&[(
        mock_env().contract.address.as_str(),
        &coins(1234, "earth")[..],
    )]);
    let p = Decimal::percent(5);
    let alice = Validator::create(MockApi::default().addr_make("alice"), p, p, p);
    mock.update_staking("ustake", &[alice], &[]);
    let said = Said::default();
    (
        Chain {
            mock,
            said: said.clone(),
        },
        said,
    )
}

fn pairs<'a>(all: impl Iterator<Item = (&'a Vec<u8>, &'a Vec<u8>)>) -> String {
    let all: Vec<_> = all
        .map(|(k, v)| format!("{}:{}", hex::encode(k), hex::encode(v)))
        .collect();
    if all.is_empty() {
        "-".into()
    } else {
        all.join(",")
    }
}

/// A contract whose entry points hand their message to one host function each: `instantiate` to
/// addr_validate, `execute` to addr_canonicalize, `query` to addr_humanize and `migrate` to query_chain.
const PROBE: &str = r#"(module
  (import "env" "addr_validate" (func $validate (param i32) (result i32)))
  (import "env" "addr_canonicalize" (func $canonicalize (param i32 i32) (result i32)))
  (import "env" "addr_humanize" (func $humanize (param i32 i32) (result i32)))
  (import "env" "query_chain" (func $query_chain (param i32) (result i32)))
  (memory (export "memory") 900)
  (global $next (mut i32) (i32.const 1024))
  (data (i32.const 16) "valid")
  (func (export "interface_version_8"))
  (func $allocate (export "allocate") (param $n i32) (result i32) (local $p i32)
    (local.set $p (global.get $next))
    (global.set $next (i32.add (i32.add (local.get $p) (i32.const 12)) (local.get $n)))
    (i32.store (local.get $p) (i32.add (local.get $p) (i32.const 12)))
    (i32.store offset=4 (local.get $p) (local.get $n))
    (i32.store offset=8 (local.get $p) (i32.const 0))
    (local.get $p))
  (func (export "deallocate") (param i32))
  (func $or (param $r i32) (param $good i32) (result i32)
    (select (local.get $r) (local.get $good) (local.get $r)))
  (func (export "instantiate") (param i32 i32 i32) (result i32)
    (local.set 0 (call $validate (local.get 2)))
    (if (result i32) (local.get 0) (then (local.get 0))
      (else (local.set 1 (call $allocate (i32.const 5)))
        (i32.store (local.get 1) (i32.const 16)) (i32.store offset=8 (local.get 1) (i32.const 5)) (local.get 1))))
  (func (export "execute") (param i32 i32 i32) (result i32)
    (local.set 0 (call $allocate (i32.const 64)))
    (call $or (call $canonicalize (local.get 2) (local.get 0)) (local.get 0)))
  (func (export "query") (param i32 i32) (result i32)
    (local.set 0 (call $allocate (i32.const 100)))
    (call $or (call $humanize (local.get 1) (local.get 0)) (local.get 0)))
  (func (export "migrate") (param i32 i32) (result i32) (call $query_chain (local.get 1))))"#;

/// Writes DIR/probe.wasm, and prints what cosmwasm-vm gives for many addresses and requests, good and bad.
fn probe(dir: &str) {
    use bech32::primitives::iter::Fe32IterExt;
    use bech32::{Bech32, Bech32m, Fe32, Hrp};
    use cosmwasm_vm::testing::{MockStorage, mock_instance_options};
    use cosmwasm_vm::{Backend, Instance, call_migrate_raw, call_query_raw};
    let wasm = wat::parse_str(PROBE).unwrap();
    fs::write(format!("{dir}/probe.wasm"), &wasm).unwrap();
    // xorshift, so that each run has the same cases.
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut roll = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as usize % n
    };
    let mut cases: Vec<(&str, Vec<u8>)> = vec![];
    for n in 0..4000usize {
        // Random characters after the prefix, so what is over after the last whole byte is random too.
        let hrp = [
            "cosmwasm", "cosmwasm", "cosmwasm", "cosmwasm", "juno", "1", "a1b", "~!", "cosmwasn",
        ][roll(9)];
        let hrp = Hrp::parse(hrp).unwrap();
        let len = if n % 4 == 0 {
            52
        } else if n % 4 == 1 {
            32
        } else {
            roll(250)
        };
        let mut data: Vec<Fe32> = (0..len)
            .map(|_| Fe32::try_from(roll(32) as u8).unwrap())
            .collect();
        if len == 52 && roll(3) > 0 {
            data[51] = Fe32::try_from((roll(2) * 16) as u8).unwrap();
        }
        let mut s: String = if roll(12) == 0 {
            data.into_iter()
                .with_checksum::<Bech32m>(&hrp)
                .chars()
                .collect()
        } else {
            data.into_iter()
                .with_checksum::<Bech32>(&hrp)
                .chars()
                .collect()
        };
        if roll(10) == 0 {
            s = s.to_uppercase();
        }
        let mut s = s.into_bytes();
        if roll(4) == 0 {
            // Any byte: another letter, another case, a control character, or no UTF-8.
            let at = roll(s.len());
            s[at] = match roll(4) {
                0 => roll(256) as u8,
                1 => s[at] ^ 32,
                2 => b'1',
                _ => b"qpzry9x8gf2tvdw0s3jn54khce6mua7l"[roll(32)],
            };
        }
        if roll(30) == 0 {
            s.truncate(roll(16));
        }
        if roll(60) == 0 {
            s.splice(0..0, "\u{e9}\u{20ac}\u{1f600}".bytes());
        }
        cases.push(("instantiate", s.clone()));
        cases.push(("execute", s));
        cases.push((
            "query",
            (0..if n < 80 { n } else { roll(66) })
                .map(|_| roll(256) as u8)
                .collect(),
        ));
    }
    for s in ["cosmwasm1", "1", "", "cosmwasm", "cosmwasm1qqqqqq"] {
        cases.push(("instantiate", s.into()));
    }
    for n in [83, 84, 255, 256, 257] {
        let long: String = std::iter::repeat_n('a', n - 1).chain(['1']).collect();
        cases.push(("instantiate", long.into()));
        cases.push(("instantiate", vec![b'q'; n]));
    }
    let balance = format!(
        r#"{{"bank":{{"all_balances":{{"address":"{}"}}}}}}"#,
        mock_env().contract.address
    );
    for s in [
        &balance,
        "",
        "{}",
        "not json",
        r#"{"wasm":{"raw":{"contract_addr":"x","key":""}}}"#,
        r#"{"staking":{"bonded_denom":{}}}"#,
    ] {
        cases.push(("migrate", s.into()));
    }
    cases.push(("migrate", vec![b' '; 65536]));
    cases.push(("migrate", vec![b' '; 65537]));
    let env = serde_json::to_vec(&mock_env()).unwrap();
    let info = serde_json::to_vec(&mock_info("a", &[])).unwrap();
    for some in cases.chunks(500) {
        let (querier, said) = chain();
        let backend = Backend {
            api: MockApi::default(),
            storage: MockStorage::default(),
            querier,
        };
        let (mut options, _) = mock_instance_options();
        options.gas_limit = u64::MAX / 4;
        let mut i = Instance::from_code(&wasm, backend, options, None).unwrap();
        for (entry, m) in some {
            let r = match *entry {
                "instantiate" => call_instantiate_raw(&mut i, &env, &info, m),
                "execute" => call_execute_raw(&mut i, &env, &info, m),
                "query" => call_query_raw(&mut i, &env, m),
                _ => call_migrate_raw(&mut i, &env, m),
            };
            let out = r
                .map(|b| format!("ok:{}", hex::encode(b)))
                .unwrap_or_else(|_| "error".into());
            println!("{entry} :{} {out}", hex::encode(m));
        }
        eprintln!("{}", pairs(said.borrow().iter()));
    }
}

/// Runs a sequence of calls on each contract, each in a new instance over the same storage, and prints for
/// each call its arguments, the storage before and after it, what it gave, and what the chain answered.
fn seq(dir: &str) {
    use cosmwasm_std::Order;
    use cosmwasm_vm::testing::{MockStorage, mock_instance_options};
    use cosmwasm_vm::{Backend, Instance, Storage, call_query_raw};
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
            e(format!(r#"{{"transfer":{{"recipient":"{}","amount":"1"}}}}"#, b.to_uppercase())),
            e(format!(r#"{{"transfer":{{"recipient":"{}x","amount":"1"}}}}"#, b)),
            e(r#"{"transfer":{"recipient":"juno1h34lmpywh4upnjdg90cjf4j70aee6z8qqfspugamjp42e4q28kqsksmtyp","amount":"1"}}"#.into()),
            e(r#"{"transfer":{"recipient":"","amount":"1"}}"#.into()),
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
            let (querier, said) = chain();
            let backend = Backend {
                api: MockApi::default(),
                storage,
                querier,
            };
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
                "{name} {step} {entry} {} {before} {after} {out} {}",
                args.iter().map(hex::encode).collect::<Vec<_>>().join(","),
                pairs(said.borrow().iter())
            );
        }
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    if a[1] == "probe" {
        probe(&a[2])
    } else if a[1] == "seq" {
        seq(&a[2])
    } else if a[1] == "mvp" {
        mvp(&a[2])
    } else if a[1] == "vm" {
        vm(&a[2])
    } else {
        wasmi_run(&a[2])
    }
}
