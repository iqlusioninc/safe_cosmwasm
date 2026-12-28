//! `singlepass FILE CALLS ARG..`: times one export. `vm DIR`: runs cases in cosmwasm-vm and prints test vectors. `wasmi FILE`: runs a rewritten module.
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
        let mut before = 0;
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
            let r = i.create_gas_report();
            let used = r.used_internally + r.used_externally;
            println!("{entry} :{} {out} {}", hex::encode(m), used - before);
            before = used;
        }
        eprintln!("{}", pairs(said.borrow().iter()));
    }
}

/// A contract that runs a program, its message, on its storage. Each step is a byte and what goes with it:
/// 1 which, order, start, end: db_scan, where `which` has 1 if there is a start and 2 if there is an end;
/// 2, 3 or 4 and a number: db_next, db_next_key or db_next_value; 5 key, value: db_write; 6 key: db_remove;
/// 7 key: db_read. Keys and values have their length in a byte before them. It gives all that it got.
const DRIVER: &str = r#"(module
  (import "env" "db_scan" (func $scan (param i32 i32 i32) (result i32)))
  (import "env" "db_next" (func $next (param i32) (result i32)))
  (import "env" "db_next_key" (func $next_key (param i32) (result i32)))
  (import "env" "db_next_value" (func $next_value (param i32) (result i32)))
  (import "env" "db_write" (func $write (param i32 i32)))
  (import "env" "db_remove" (func $remove (param i32)))
  (import "env" "db_read" (func $read (param i32) (result i32)))
  (memory (export "memory") 40)
  (global $heap (mut i32) (i32.const 1024))
  (global $pc (mut i32) (i32.const 0))
  (global $out (mut i32) (i32.const 1500000))
  (func (export "interface_version_8"))
  (func $region (param $at i32) (param $n i32) (result i32) (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (local.get $p) (i32.const 12)))
    (i32.store (local.get $p) (local.get $at))
    (i32.store offset=4 (local.get $p) (local.get $n))
    (i32.store offset=8 (local.get $p) (local.get $n))
    (local.get $p))
  (func $allocate (export "allocate") (param $n i32) (result i32) (local $p i32)
    (local.set $p (call $region (i32.add (global.get $heap) (i32.const 12)) (local.get $n)))
    (global.set $heap (i32.add (global.get $heap) (local.get $n)))
    (i32.store offset=8 (local.get $p) (i32.const 0))
    (local.get $p))
  (func (export "deallocate") (param i32))
  (func $byte (result i32)
    (global.set $pc (i32.add (global.get $pc) (i32.const 1)))
    (i32.load8_u (i32.sub (global.get $pc) (i32.const 1))))
  (func $bytes (result i32) (local $n i32)
    (local.set $n (call $byte))
    (global.set $pc (i32.add (global.get $pc) (local.get $n)))
    (call $region (i32.sub (global.get $pc) (local.get $n)) (local.get $n)))
  (func $put (param $b i32)
    (i32.store8 (global.get $out) (local.get $b))
    (global.set $out (i32.add (global.get $out) (i32.const 1))))
  (func $got (param $r i32) (local $i i32) (local $n i32)
    (if (i32.eqz (local.get $r)) (then (call $put (i32.const 0)) (return)))
    (call $put (i32.const 1))
    (local.set $n (i32.load offset=8 (local.get $r)))
    (call $put (local.get $n))
    (block $end (loop $more
      (br_if $end (i32.ge_u (local.get $i) (local.get $n)))
      (call $put (i32.load8_u (i32.add (i32.load (local.get $r)) (local.get $i))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br $more))))
  (func (export "instantiate") (param i32 i32 i32) (result i32) (i32.const 0))
  (func (export "execute") (param i32 i32 i32) (result i32)
    (local $end i32) (local $op i32) (local $a i32) (local $b i32) (local $c i32)
    (global.set $pc (i32.load (local.get 2)))
    (local.set $end (i32.add (global.get $pc) (i32.load offset=8 (local.get 2))))
    (block $done (loop $more
      (br_if $done (i32.ge_u (global.get $pc) (local.get $end)))
      (local.set $op (call $byte))
      (if (i32.eq (local.get $op) (i32.const 1)) (then
        (local.set $op (call $byte)) (local.set $c (call $byte))
        (local.set $a (call $bytes)) (local.set $b (call $bytes))
        (call $put (call $scan
          (select (local.get $a) (i32.const 0) (i32.and (local.get $op) (i32.const 1)))
          (select (local.get $b) (i32.const 0) (i32.and (local.get $op) (i32.const 2)))
          (local.get $c)))
        (br $more)))
      (if (i32.eq (local.get $op) (i32.const 2)) (then (call $got (call $next (call $byte))) (br $more)))
      (if (i32.eq (local.get $op) (i32.const 3)) (then (call $got (call $next_key (call $byte))) (br $more)))
      (if (i32.eq (local.get $op) (i32.const 4)) (then (call $got (call $next_value (call $byte))) (br $more)))
      (if (i32.eq (local.get $op) (i32.const 5)) (then
        (local.set $a (call $bytes)) (call $write (local.get $a) (call $bytes)) (br $more)))
      (if (i32.eq (local.get $op) (i32.const 6)) (then (call $remove (call $bytes)) (br $more)))
      (if (i32.eq (local.get $op) (i32.const 7)) (then (call $got (call $read (call $bytes))) (br $more)))
      unreachable))
    (call $region (i32.const 1500000) (i32.sub (global.get $out) (i32.const 1500000)))))"#;

/// Writes DIR/contracts/driver.wasm, and prints random runs of it in cosmwasm-vm as `seq` does.
fn drive(dir: &str) {
    use cosmwasm_std::Order;
    use cosmwasm_vm::testing::{MockStorage, mock_instance_options};
    use cosmwasm_vm::{Backend, Instance, Storage};
    let wasm = wat::parse_str(DRIVER).unwrap();
    fs::create_dir_all(format!("{dir}/contracts")).unwrap();
    fs::write(format!("{dir}/contracts/driver.wasm"), &wasm).unwrap();
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut roll = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as usize % n
    };
    // Few letters and short keys, so that many keys are equal or start others.
    fn key(roll: &mut impl FnMut(usize) -> usize) -> Vec<u8> {
        (0..roll(5))
            .map(|_| [0, 1, 127, 128, 255][roll(5)])
            .collect()
    }
    let sized = |b: Vec<u8>| [vec![b.len() as u8], b].concat();
    let dump = |s: &mut MockStorage| {
        let it = s.scan(None, None, Order::Ascending).0.unwrap();
        let all = s.all(it).0.unwrap();
        pairs(all.iter().map(|(k, v)| (k, v)))
    };
    let env = b"{}".to_vec();
    for step in 0..3000 {
        let mut storage = MockStorage::default();
        for _ in 0..roll(40) {
            let v: Vec<u8> = (0..roll(6)).map(|_| roll(256) as u8).collect();
            storage.set(&key(&mut roll), &v).0.unwrap();
        }
        let before = dump(&mut storage);
        // `dump` took a number, and the runtime's numbers start from 1 in each call.
        let mut fresh = MockStorage::default();
        let it = storage.scan(None, None, Order::Ascending).0.unwrap();
        for (k, v) in storage.all(it).0.unwrap() {
            fresh.set(&k, &v).0.unwrap();
        }
        let mut made = 0;
        let mut m: Vec<u8> = vec![];
        for _ in 0..roll(60) + 1 {
            let wild = roll(400) == 0;
            match roll(10) {
                0 | 1 => {
                    m.extend([
                        1,
                        roll(4) as u8,
                        if wild {
                            roll(2) as u8 * 3
                        } else {
                            1 + roll(2) as u8
                        },
                    ]);
                    m.extend(sized(key(&mut roll)));
                    m.extend(sized(key(&mut roll)));
                    made += 1;
                }
                2..=6 if made > 0 || wild => {
                    let id = if wild { made + 1 } else { 1 + roll(made) };
                    m.extend([2 + roll(3) as u8, id as u8]);
                }
                7 => {
                    m.push(5);
                    m.extend(sized(key(&mut roll)));
                    let v: Vec<u8> = (0..roll(6)).map(|_| roll(256) as u8).collect();
                    m.extend(sized(v));
                }
                n => {
                    m.push(if n == 8 { 6 } else { 7 });
                    m.extend(sized(key(&mut roll)));
                }
            }
        }
        let backend = Backend {
            api: MockApi::default(),
            storage: fresh,
            querier: chain().0,
        };
        let (mut options, memory) = mock_instance_options();
        options.gas_limit = u64::MAX / 4;
        let mut i = Instance::from_code(&wasm, backend, options, memory).unwrap();
        let r = call_execute_raw(&mut i, &env, &env, &m);
        let out = r.map(hex::encode).unwrap_or_else(|_| "error".into());
        let gas = gas(&mut i);
        let after = dump(&mut i.recycle().unwrap().storage);
        println!(
            "driver {step} execute 7b7d,7b7d,{} {before} {after} {out} - {gas}",
            hex::encode(&m)
        );
    }
}

/// The gas that a call used: what cosmwasm-vm charged, and what the mock chain did.
fn gas<A, S, Q>(i: &mut cosmwasm_vm::Instance<A, S, Q>) -> String
where
    A: cosmwasm_vm::BackendApi + 'static,
    S: cosmwasm_vm::Storage + 'static,
    Q: cosmwasm_vm::Querier + 'static,
{
    let r = i.create_gas_report();
    format!("{} {}", r.used_internally, r.used_externally)
}

/// Runs each call in DIR/seq.txt again, just with the gas that it takes, with 1 less, and with `n` random amounts
/// below. Prints the call with what it gave (`gas` if that ran out), and the gas that it used and that it had.
fn limited(dir: &str, n: usize) {
    use cosmwasm_std::Order;
    use cosmwasm_vm::testing::{MockStorage, mock_instance_options};
    use cosmwasm_vm::{Backend, Instance, Storage, VmError, call_query_raw};
    let text = fs::read_to_string(format!("{dir}/seq.txt")).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let one = |at: usize, line: &str| -> String {
        let f: Vec<&str> = line.split(' ').collect();
        let wasm = fs::read(format!("{dir}/contracts/{}.wasm", f[0])).unwrap();
        let args: Vec<Vec<u8>> = f[3].split(',').map(|a| hex::decode(a).unwrap()).collect();
        let all = f[8].parse::<u64>().unwrap() + f[9].parse::<u64>().unwrap();
        let mut x = 0x9e37_79b9_7f4a_7c15u64 ^ (at as u64 + 1).wrapping_mul(0x2545_f491_4f6c_dd1d);
        let mut limits = vec![all, all.saturating_sub(1)];
        for _ in 0..n {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            limits.push(x % all.max(1));
        }
        let mut out = String::new();
        for limit in limits {
            let mut storage = MockStorage::default();
            if f[4] != "-" {
                for e in f[4].split(',') {
                    let (k, v) = e.split_once(':').unwrap();
                    let (k, v) = (hex::decode(k).unwrap(), hex::decode(v).unwrap());
                    storage.set(&k, &v).0.unwrap();
                }
            }
            let backend = Backend {
                api: MockApi::default(),
                storage,
                querier: chain().0,
            };
            let (mut options, memory) = mock_instance_options();
            options.gas_limit = limit;
            let mut i = Instance::from_code(&wasm, backend, options, memory).unwrap();
            let r = match f[2] {
                "instantiate" => call_instantiate_raw(&mut i, &args[0], &args[1], &args[2]),
                "execute" => call_execute_raw(&mut i, &args[0], &args[1], &args[2]),
                _ => call_query_raw(&mut i, &args[0], &args[1]),
            };
            let gave = match r {
                Ok(b) => hex::encode(b),
                Err(VmError::GasDepletion { .. }) => "gas".into(),
                Err(x) => {
                    let text = x.to_string();
                    // Gas that runs out in a host function comes wrapped in another error.
                    let gas = text.contains("Ran out of gas during contract execution");
                    eprintln!("{}", text.chars().take(200).collect::<String>());
                    if gas { "gas" } else { "error" }.into()
                }
            };
            let left = i.create_gas_report().remaining;
            let mut s = i.recycle().unwrap().storage;
            let it = s.scan(None, None, Order::Ascending).0.unwrap();
            let entries = s.all(it).0.unwrap();
            let after = pairs(entries.iter().map(|(k, v)| (k, v)));
            out += &format!(
                "{} {} {} {} {} {after} {gave} {} {} {limit}\n",
                f[0],
                f[1],
                f[2],
                f[3],
                f[4],
                f[7],
                limit - left
            );
        }
        out
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                loop {
                    let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(line) = lines.get(at) else { break };
                    print!("{}", one(at, line));
                }
            });
        }
    });
}

/// A contract that hands the parts of its message to the function on signatures that the first byte tells, and gives the key or the 8 bytes of the result.
/// The message goes on with three lengths, and then the parts. For a recovery the third length is the parameter.
const SIGNATURES: &str = r#"(module
  (import "env" "secp256k1_verify" (func $f0 (param i32 i32 i32) (result i32)))
  (import "env" "secp256k1_recover_pubkey" (func $f1 (param i32 i32 i32) (result i64)))
  (import "env" "secp256r1_verify" (func $f2 (param i32 i32 i32) (result i32)))
  (import "env" "secp256r1_recover_pubkey" (func $f3 (param i32 i32 i32) (result i64)))
  (import "env" "ed25519_verify" (func $f4 (param i32 i32 i32) (result i32)))
  (import "env" "ed25519_batch_verify" (func $f6 (param i32 i32 i32) (result i32)))
  (memory (export "memory") 8)
  (global $next (mut i32) (i32.const 1024))
  (func (export "interface_version_8"))
  (func $allocate (export "allocate") (param $n i32) (result i32) (local $p i32)
    (local.set $p (global.get $next))
    (global.set $next (i32.add (i32.add (local.get $p) (i32.const 12)) (local.get $n)))
    (i32.store (local.get $p) (i32.add (local.get $p) (i32.const 12)))
    (i32.store offset=4 (local.get $p) (local.get $n))
    (i32.store offset=8 (local.get $p) (i32.const 0))
    (local.get $p))
  (func (export "deallocate") (param i32))
  (func $region (param $p i32) (param $at i32) (param $n i32) (result i32)
    (i32.store (local.get $p) (local.get $at))
    (i32.store offset=4 (local.get $p) (local.get $n))
    (i32.store offset=8 (local.get $p) (local.get $n))
    (i32.add (local.get $at) (local.get $n)))
  (func (export "instantiate") (param i32 i32 i32) (result i32) (local.get 2))
  (func (export "query") (param $env i32) (param $d i32) (result i32) (local $op i32) (local $at i32) (local $c i32) (local $r i64)
    (local.set $d (i32.load (local.get $d)))
    (local.set $op (i32.load8_u (local.get $d)))
    (local.set $at (call $region (i32.const 64) (i32.add (local.get $d) (i32.const 13)) (i32.load offset=1 (local.get $d))))
    (local.set $at (call $region (i32.const 76) (local.get $at) (i32.load offset=5 (local.get $d))))
    (local.set $c (i32.load offset=9 (local.get $d)))
    (if (i32.and (local.get $op) (i32.const 1)) (then) (else
      (drop (call $region (i32.const 88) (local.get $at) (local.get $c)))
      (local.set $c (i32.const 88))))
    (block $done (block $6 (block $4 (block $3 (block $2 (block $1 (block $0 (br_table $0 $1 $2 $3 $4 $6 (local.get $op)))
      (local.set $r (i64.extend_i32_u (call $f0 (i32.const 64) (i32.const 76) (local.get $c)))) (br $done))
      (local.set $r (call $f1 (i32.const 64) (i32.const 76) (local.get $c))) (br $done))
      (local.set $r (i64.extend_i32_u (call $f2 (i32.const 64) (i32.const 76) (local.get $c)))) (br $done))
      (local.set $r (call $f3 (i32.const 64) (i32.const 76) (local.get $c))) (br $done))
      (local.set $r (i64.extend_i32_u (call $f4 (i32.const 64) (i32.const 76) (local.get $c)))) (br $done))
      (local.set $r (i64.extend_i32_u (call $f6 (i32.const 64) (i32.const 76) (local.get $c)))))
    (if (i32.and (local.get $op) (i64.gt_u (local.get $r) (i64.const 4096)))
      (then (if (i64.eqz (i64.shr_u (local.get $r) (i64.const 32))) (then (return (i32.wrap_i64 (local.get $r)))))))
    (local.set $at (call $allocate (i32.const 8)))
    (i64.store offset=12 (local.get $at) (local.get $r))
    (i32.store offset=8 (local.get $at) (i32.const 8))
    (local.get $at)))"#;

/// The parts of a batch as sections, for the contract above.
fn sections(items: &[Vec<u8>]) -> Vec<u8> {
    let one = |x: &Vec<u8>| [&x[..], &(x.len() as u32).to_be_bytes()].concat();
    items.iter().flat_map(one).collect()
}

/// A query, what to ask `cosmwasm-vm` for it, and the gas to add. The latter two are for a rule on batches that cosmwasm-vm 2.3.7 doesn't have yet, of
/// github.com/CosmWasm/cosmwasm/pull/2728: a message has at most 128 KiB, and one that signatures share costs 2,000 for each byte that is hashed again.
/// For a longer message `cosmwasm-vm` is asked about keys of the same length that aren't sections, which it refuses at the same place.
type Case = (Vec<u8>, Option<Vec<u8>>, u64);

fn batch(lists: [&[Vec<u8>]; 3]) -> Case {
    let [m, s, k] = lists.map(sections);
    let head = [
        &[6][..],
        &(m.len() as u32).to_le_bytes(),
        &(s.len() as u32).to_le_bytes(),
        &(k.len() as u32).to_le_bytes(),
    ]
    .concat();
    let message = [&head[..], &m, &s, &k].concat();
    let asked = lists[0]
        .iter()
        .any(|x| x.len() > 131072)
        .then(|| [&head[..], &m, &s, &vec![255; k.len()]].concat());
    let again = match (lists[0], &asked) {
        ([shared], None) => 2000 * shared.len() * lists[1].len().saturating_sub(1),
        _ => 0,
    };
    (message, asked, again as u64)
}

/// Asks the contract about each signature in the FILES, which are input for the program in signatures/, and about parts that are too long and parameters
/// that aren't a byte. Writes DIR/contracts/signatures.wasm, and prints the calls as `seq` does.
fn signatures(dir: &str, files: &[String]) {
    let wasm = wat::parse_str(SIGNATURES).unwrap();
    fs::create_dir_all(format!("{dir}/contracts")).unwrap();
    fs::write(format!("{dir}/contracts/signatures.wasm"), &wasm).unwrap();
    let message = |op: u8, a: &[u8], b: &[u8], c: &[u8], last: u32| {
        let mut m = vec![op];
        for n in [a.len() as u32, b.len() as u32, last] {
            m.extend(n.to_le_bytes());
        }
        [&m[..], a, b, c].concat()
    };
    let mut cases: Vec<Vec<u8>> = vec![];
    let mut batches: Vec<Case> = vec![];
    for file in files {
        let data = fs::read(file).unwrap();
        let mut rest = &data[..];
        let mut take = |n: usize| {
            let (now, later) = rest.split_at_checked(n)?;
            rest = later;
            Some(now)
        };
        while let Some(&[kind, a, b, c]) = take(4) {
            if kind == 2 {
                let mut item = || {
                    let size = take(2).unwrap();
                    take(size[0] as usize + 256 * size[1] as usize).unwrap()
                };
                let (m, s, k) = (item(), item(), item());
                cases.push(message(4, m, s, k, k.len() as u32));
                continue;
            }
            if kind == 3 {
                let mut items = |n: u8| -> Vec<Vec<u8>> {
                    (0..n)
                        .map(|_| {
                            let size = take(2).unwrap();
                            take(size[0] as usize + 256 * size[1] as usize)
                                .unwrap()
                                .to_vec()
                        })
                        .collect()
                };
                let (m, s, k) = (items(a), items(b), items(c));
                batches.push(batch([&m, &s, &k]));
                continue;
            }
            let (h, s, k) = (
                take(a as usize).unwrap(),
                take(b as usize).unwrap(),
                take(c as usize).unwrap(),
            );
            if let [parameter] = k {
                cases.push(message(2 * kind + 1, h, s, b"", *parameter as u32));
            } else {
                cases.push(message(2 * kind, h, s, k, k.len() as u32));
            }
        }
    }
    let x = [7u8; 140000];
    for op in [0, 2] {
        for (a, b, c) in [
            (33, 64, 65),
            (32, 65, 65),
            (32, 64, 66),
            (32, 64, 65),
            (0, 0, 0),
        ] {
            cases.push(message(op, &x[..a], &x[..b], &x[..c], c as u32));
        }
    }
    for op in [1, 3] {
        for (a, b, p) in [
            (33, 64, 0),
            (32, 65, 0),
            (33, 64, 256),
            (32, 65, 256),
            (31, 64, 255),
            (31, 64, 256),
            (32, 63, 1 << 31),
            (32, 64, u32::MAX),
            (32, 64, 255),
        ] {
            cases.push(message(op, &x[..a], &x[..b], b"", p));
        }
    }
    for (a, b, c) in [
        (131072, 64, 32),
        (131073, 64, 32),
        (131072, 65, 32),
        (5, 64, 33),
        (5, 63, 31),
        (0, 0, 0),
    ] {
        cases.push(message(4, &x[..a], &x[..b], &x[..c], c as u32));
    }
    // Batches of long messages and of many signatures, none valid
    let of = |n: usize, size: usize| vec![x[..size].to_vec(); n];
    for (m, s, k) in [
        (of(1, 131072), of(2, 64), of(2, 32)),
        (of(1, 131073), of(2, 64), of(2, 32)),
        (of(1, 131073), of(1, 64), of(1, 32)),
        (of(2, 131073), of(2, 64), of(2, 32)),
        (of(1, 131073), of(3, 64), of(2, 32)),
        (of(1, 131072), of(3, 64), of(2, 32)),
        (of(1, 131072), of(0, 0), of(0, 0)),
        (of(1, 100), of(256, 64), of(256, 32)),
        (of(1, 100), of(257, 64), of(1, 32)),
        (of(256, 100), of(256, 64), of(1, 32)),
        (of(256, 0), of(256, 64), of(256, 32)),
        (of(1, 9), of(4000, 0), of(1, 32)),
        (of(1, 9), of(1, 17404), of(1, 9212)),
        (of(1, 9), of(4352, 0), of(1, 32)),
        (of(1, 9), of(4353, 0), of(1, 32)),
        (of(1, 9), of(1, 64), of(2304, 0)),
        (of(1, 9), of(1, 64), of(2305, 0)),
    ] {
        batches.push(batch([&m, &s, &k]));
    }
    let mut cases: Vec<Case> = cases.into_iter().map(|m| (m, None, 0)).collect();
    cases.extend(batches);
    // Regions that aren't sections
    let good = sections(&[b"abc".to_vec(), b"de".to_vec()]);
    let sizes = [good.len() as u32; 3];
    for part in 0..3 {
        for bad in [
            &good[1..],
            &good[..good.len() - 1],
            &[0],
            &[0, 0, 0],
            &[0, 0, 0, 1],
            &[1, 0, 0, 0],
            &[255; 9],
        ] {
            let mut parts = [&good[..]; 3];
            parts[part] = bad;
            let mut lengths = sizes;
            lengths[part] = bad.len() as u32;
            let mut m = vec![6];
            m.extend(lengths.iter().flat_map(|n| n.to_le_bytes()));
            m.extend(parts.concat());
            cases.push((m, None, 0));
        }
    }
    queries("signatures", &wasm, &cases);
}

/// A contract that hands the parts of its message to the function on BLS12-381 that the first byte tells: 0 adds up points of G1, 1 and 2 hash
/// to G1 and G2, and 3 is the pairing. Then come the hash function, three lengths and the capacity of the region for the result, all u32, and the
/// parts; the fourth part is the rest. It gives the code, as 4 bytes, and what the result's region holds.
const BLS: &str = r#"(module
  (import "env" "bls12_381_aggregate_g1" (func $agg (param i32 i32) (result i32)))
  (import "env" "bls12_381_hash_to_g1" (func $h1 (param i32 i32 i32 i32) (result i32)))
  (import "env" "bls12_381_hash_to_g2" (func $h2 (param i32 i32 i32 i32) (result i32)))
  (import "env" "bls12_381_pairing_equality" (func $pair (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 200)
  (global $next (mut i32) (i32.const 1024))
  (func (export "interface_version_8"))
  (func $allocate (export "allocate") (param $n i32) (result i32) (local $p i32)
    (local.set $p (global.get $next))
    (global.set $next (i32.add (i32.add (local.get $p) (i32.const 12)) (local.get $n)))
    (i32.store (local.get $p) (i32.add (local.get $p) (i32.const 12)))
    (i32.store offset=4 (local.get $p) (local.get $n))
    (i32.store offset=8 (local.get $p) (i32.const 0))
    (local.get $p))
  (func (export "deallocate") (param i32))
  (func $region (param $p i32) (param $at i32) (param $n i32) (result i32)
    (i32.store (local.get $p) (local.get $at))
    (i32.store offset=4 (local.get $p) (local.get $n))
    (i32.store offset=8 (local.get $p) (local.get $n))
    (i32.add (local.get $at) (local.get $n)))
  (func (export "instantiate") (param i32 i32 i32) (result i32) (local.get 2))
  (func (export "query") (param $env i32) (param $m i32) (result i32) (local $d i32) (local $op i32) (local $at i32) (local $code i32) (local $out i32) (local $n i32) (local $i i32)
    (local.set $d (i32.load (local.get $m)))
    (local.set $op (i32.load8_u (local.get $d)))
    (local.set $at (call $region (i32.const 64) (i32.add (local.get $d) (i32.const 21)) (i32.load offset=5 (local.get $d))))
    (local.set $at (call $region (i32.const 76) (local.get $at) (i32.load offset=9 (local.get $d))))
    (local.set $at (call $region (i32.const 88) (local.get $at) (i32.load offset=13 (local.get $d))))
    (drop (call $region (i32.const 100) (local.get $at) (i32.sub (i32.add (local.get $d) (i32.load offset=8 (local.get $m))) (local.get $at))))
    (i32.store (i32.const 112) (i32.const 13106176))
    (i32.store offset=4 (i32.const 112) (i32.load offset=17 (local.get $d)))
    (i32.store offset=8 (i32.const 112) (i32.const 0))
    (block $done (block $3 (block $2 (block $1 (block $0 (br_table $0 $1 $2 $3 (local.get $op)))
      (local.set $code (call $agg (i32.const 64) (i32.const 112))) (br $done))
      (local.set $code (call $h1 (i32.load offset=1 (local.get $d)) (i32.const 64) (i32.const 76) (i32.const 112))) (br $done))
      (local.set $code (call $h2 (i32.load offset=1 (local.get $d)) (i32.const 64) (i32.const 76) (i32.const 112))) (br $done))
      (local.set $code (call $pair (i32.const 64) (i32.const 76) (i32.const 88) (i32.const 100))))
    (local.set $n (i32.load offset=8 (i32.const 112)))
    (local.set $out (call $allocate (i32.add (local.get $n) (i32.const 4))))
    (i32.store offset=12 (local.get $out) (local.get $code))
    (block $end (loop $copy
      (br_if $end (i32.ge_u (local.get $i) (local.get $n)))
      (i32.store8 offset=16 (i32.add (local.get $out) (local.get $i)) (i32.load8_u offset=13106176 (local.get $i)))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br $copy)))
    (i32.store offset=8 (local.get $out) (i32.add (local.get $n) (i32.const 4)))
    (local.get $out)))"#;

/// The bytes of a "0x..." or plain hexadecimal string of the test files.
fn unhex(v: &serde_json::Value) -> Vec<u8> {
    let s = v.as_str().unwrap();
    hex::decode(s.strip_prefix("0x").unwrap_or(s)).unwrap()
}

/// Asks the contract above about the files of cosmwasm-crypto's testdata/bls-tests in DIR (with `verify`, `aggregate_verify`, `deserialization_G1`,
/// `deserialization_G2` and `hash_to_G2`), and about parts that are wrong, too long or too short. Writes OUT/contracts/bls.wasm, and prints the calls
/// as `seq` does.
fn bls(out: &str, dir: &str) {
    use cosmwasm_crypto::{HashFunction, bls12_381_hash_to_g1, bls12_381_hash_to_g2};
    use cosmwasm_std::{BLS12_381_G1_GENERATOR, BLS12_381_G2_GENERATOR};
    let wasm = wat::parse_str(BLS).unwrap();
    fs::create_dir_all(format!("{out}/contracts")).unwrap();
    fs::write(format!("{out}/contracts/bls.wasm"), &wasm).unwrap();
    let message = |op: u8, f: u32, parts: [&[u8]; 4], cap: u32| {
        let mut m = vec![op];
        for n in [f, parts[0].len() as u32, parts[1].len() as u32, parts[2].len() as u32, cap] {
            m.extend(n.to_le_bytes());
        }
        [&m[..], parts[0], parts[1], parts[2], parts[3]].concat()
    };
    let files = |kind: &str| -> Vec<serde_json::Value> {
        let mut names: Vec<_> = fs::read_dir(format!("{dir}/{kind}")).unwrap().map(|e| e.unwrap().path()).collect();
        names.sort();
        names.iter().map(|p| serde_json::from_slice(&fs::read(p).unwrap()).unwrap()).collect()
    };
    const DST: &[u8] = b"BLS_SIG_BLS12381G2_XMD:SHA-256_SSWU_RO_POP_";
    let h2 = |m: &[u8]| bls12_381_hash_to_g2(HashFunction::Sha256, m, DST).to_vec();
    let h1 = |m: &[u8], n: u8| bls12_381_hash_to_g1(HashFunction::Sha256, m, &[n; 7]).to_vec();
    let mut cases: Vec<Vec<u8>> = vec![];
    let none: &[u8] = b"";
    // Pairings: e(pk, H(m)) = e(g1, signature), as crypto-verify asks it, and with the sides swapped and the points damaged
    let flip = |x: &[u8], i: usize| {
        let mut y = x.to_vec();
        if !y.is_empty() {
            let at = i % y.len();
            y[at] ^= 1;
        }
        y
    };
    for t in files("verify") {
        let (pk, m, sig) = (unhex(&t["input"]["pubkey"]), unhex(&t["input"]["message"]), unhex(&t["input"]["signature"]));
        let hm = h2(&m);
        cases.push(message(3, 0, [&BLS12_381_G1_GENERATOR, &sig, &pk, &hm], 0));
        cases.push(message(3, 0, [&pk, &hm, &BLS12_381_G1_GENERATOR, &sig], 0));
        cases.push(message(3, 0, [&BLS12_381_G1_GENERATOR, &sig, &flip(&pk, 20), &hm], 0));
        cases.push(message(3, 0, [&BLS12_381_G1_GENERATOR, &flip(&sig, 50), &pk, &hm], 0));
    }
    for t in files("aggregate_verify") {
        let pks: Vec<Vec<u8>> = t["input"]["pubkeys"].as_array().unwrap().iter().map(unhex).collect();
        let ms: Vec<Vec<u8>> = t["input"]["messages"].as_array().unwrap().iter().map(unhex).collect();
        let sig = unhex(&t["input"]["signature"]);
        let qs: Vec<u8> = ms.iter().flat_map(|m| h2(m)).collect();
        cases.push(message(3, 0, [&pks.concat(), &qs, &BLS12_381_G1_GENERATOR, &sig], 0));
        cases.push(message(0, 0, [&pks.concat(), none, none, none], 48));
    }
    // Points that may not be points, alone and with others
    for t in files("deserialization_G1") {
        let p = unhex(&t["input"]["pubkey"]);
        cases.push(message(0, 0, [&p, none, none, none], 48));
        cases.push(message(0, 0, [&[&BLS12_381_G1_GENERATOR[..], &p].concat(), none, none, none], 48));
        cases.push(message(3, 0, [&p, &BLS12_381_G2_GENERATOR, &BLS12_381_G1_GENERATOR, &BLS12_381_G2_GENERATOR], 0));
        cases.push(message(3, 0, [&BLS12_381_G1_GENERATOR, &BLS12_381_G2_GENERATOR, &p, &BLS12_381_G2_GENERATOR], 0));
    }
    for t in files("deserialization_G2") {
        let q = unhex(&t["input"]["signature"]);
        cases.push(message(3, 0, [&BLS12_381_G1_GENERATOR, &q, &BLS12_381_G1_GENERATOR, &BLS12_381_G2_GENERATOR], 0));
        cases.push(message(3, 0, [&BLS12_381_G1_GENERATOR, &BLS12_381_G2_GENERATOR, &BLS12_381_G1_GENERATOR, &q], 0));
    }
    // Hashing, with the messages of the test files
    for t in files("hash_to_G2") {
        let m = t["input"]["msg"].as_str().unwrap().as_bytes().to_vec();
        for (op, cap) in [(2, 96), (1, 48), (2, 95), (1, 47), (2, 200)] {
            cases.push(message(op, 0, [&m, DST, none, none], cap));
        }
    }
    let x = vec![0x61u8; 5 * 1024 * 1024 + 1];
    for op in [1, 2] {
        for f in [0, 1, 7, u32::MAX] {
            cases.push(message(op, f, [b"abc", DST, none, none], 96));
        }
        for (m, d) in [(0, 0), (1, 1), (1000, 5120), (1000, 5121), (5 * 1024 * 1024, 3), (5 * 1024 * 1024 + 1, 3), (3, 255), (3, 256)] {
            cases.push(message(op, 0, [&x[..m], &x[..d], none, none], 96));
        }
        // A hash function that isn't SHA-256, with a domain that is too long
        cases.push(message(op, 1, [b"abc", &x[..5121], none, none], 96));
    }
    // Sums of points of G1
    let g1s: Vec<Vec<u8>> = (0..40).map(|i| h1(&[i], i)).collect();
    for n in [0, 1, 2, 3, 7, 40] {
        let all = g1s[..n].concat();
        for cap in [48, 47, 0, 49] {
            cases.push(message(0, 0, [&all, none, none, none], cap));
        }
        cases.push(message(0, 0, [&all[..all.len().saturating_sub(1)], none, none, none], 48));
        cases.push(message(0, 0, [&[&all[..], &[0]].concat(), none, none, none], 48));
    }
    let infinity = [&[0xc0u8][..], &[0; 47]].concat();
    cases.push(message(0, 0, [&[&g1s[0][..], &infinity].concat(), none, none, none], 48));
    cases.push(message(0, 0, [&infinity, none, none, none], 48));
    let many = g1s.iter().cycle().take(2 * 1024 * 1024 / 48).flatten().copied().collect::<Vec<u8>>();
    cases.push(message(0, 0, [&many[..2 * 1024 * 1024 / 48 * 48], none, none, none], 48));
    cases.push(message(0, 0, [&[&many[..], &g1s[0][..]].concat(), none, none, none], 48));
    // The shape of a pairing: whole points, as many of each, the regions' limits
    let g1 = &BLS12_381_G1_GENERATOR[..];
    let g2 = &BLS12_381_G2_GENERATOR[..];
    for (ps, qs) in [(0, 0), (1, 1), (2, 2), (1, 2), (2, 1), (0, 1)] {
        let (p, q) = (g1.repeat(ps), g2.repeat(qs));
        cases.push(message(3, 0, [&p, &q, g1, g2], 0));
        cases.push(message(3, 0, [&p[..p.len().saturating_sub(1)], &q, g1, g2], 0));
        cases.push(message(3, 0, [&p, &q[..q.len().saturating_sub(1)], g1, g2], 0));
        cases.push(message(3, 0, [&p[..p.len().saturating_sub(1)], &q[..q.len().saturating_sub(1)], g1, g2], 0));
    }
    for (r, s) in [(&g1[..47], g2), (g1, &g2[..95]), (&[&g1[..], &[0]].concat()[..], g2), (g1, &[&g2[..], &[0]].concat()[..]), (none, g2), (g1, none), (&infinity[..], g2)] {
        cases.push(message(3, 0, [g1, g2, r, s], 0));
        cases.push(message(3, 0, [none, none, r, s], 0));
    }
    let p_many = g1.repeat(2 * 1024 * 1024 / 48);
    cases.push(message(3, 0, [&p_many, &g2.repeat(2 * 1024 * 1024 / 48), g1, g2], 0));
    cases.push(message(3, 0, [&[&p_many[..], g1].concat(), &g2.repeat(10), g1, g2], 0));
    let cases: Vec<Case> = cases.into_iter().map(|m| (m, None, 0)).collect();
    queries("bls", &wasm, &cases);
}

/// Queries the contract, each time in a new instance without storage, and prints the calls as `seq` does.
fn queries(name: &str, wasm: &[u8], cases: &[Case]) {
    use cosmwasm_vm::testing::{MockStorage, mock_instance_options};
    use cosmwasm_vm::{Backend, Instance, call_query_raw};
    let env = serde_json::to_vec(&mock_env()).unwrap();
    for (n, (m, asked, more)) in cases.iter().enumerate() {
        let backend = Backend {
            api: MockApi::default(),
            storage: MockStorage::default(),
            querier: chain().0,
        };
        let (mut options, memory) = mock_instance_options();
        options.gas_limit = u64::MAX / 4;
        let mut inst = Instance::from_code(wasm, backend, options, memory).unwrap();
        let out = call_query_raw(&mut inst, &env, asked.as_ref().unwrap_or(m))
            .map(hex::encode)
            .unwrap_or_else(|x| {
                eprintln!("{n}: {x}");
                "error".into()
            });
        let report = inst.create_gas_report();
        println!(
            "{name} {n} query {},{} - - {out} - {}",
            hex::encode(&env),
            hex::encode(m),
            format_args!(
                "{} {}",
                report.used_internally + if out == "error" { 0 } else { *more },
                report.used_externally
            )
        );
    }
}

/// Runs a sequence of calls on each contract, each in a new instance over the same storage, and prints for
/// each call its arguments, the storage before and after it, what it gave, what the chain answered, and the gas.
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
            let gas = gas(&mut inst);
            storage = inst.recycle().unwrap().storage;
            let after = dump(&mut storage);
            println!(
                "{name} {step} {entry} {} {before} {after} {out} {} {gas}",
                args.iter().map(hex::encode).collect::<Vec<_>>().join(","),
                pairs(said.borrow().iter())
            );
        }
    }
}

/// Calls the export `f` again and again in Wasmer's singlepass, without gas. Prints its result and the best of 9
/// times for one call, in nanoseconds.
fn singlepass(file: &str, calls: u32, args: &[String]) {
    use wasmer::{Instance, Module, Store, Value, imports, sys::Singlepass};
    let mut store = Store::new(Singlepass::default());
    let module = Module::new(&store, fs::read(file).unwrap()).unwrap();
    let i = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let f = i.exports.get_function("f").unwrap();
    let args: Vec<_> = args
        .iter()
        .map(|a| Value::I64(a.parse::<u64>().unwrap() as i64))
        .collect();
    let mut best = f64::MAX;
    let mut result = None;
    for _ in 0..9 {
        let t = Instant::now();
        for _ in 0..calls {
            result = Some(f.call(&mut store, &args).unwrap());
        }
        best = best.min(t.elapsed().as_nanos() as f64 / calls as f64);
    }
    println!("{} {best}", result.unwrap()[0].unwrap_i64());
}

fn main() {
    let a: Vec<String> = env::args().collect();
    if a[1] == "singlepass" {
        singlepass(&a[2], a[3].parse().unwrap(), &a[4..])
    } else if a[1] == "limited" {
        limited(&a[2], a[3].parse().unwrap())
    } else if a[1] == "drive" {
        drive(&a[2])
    } else if a[1] == "probe" {
        probe(&a[2])
    } else if a[1] == "queries" {
        // queries NAME CONTRACT FILE, with a message in each line
        let text = fs::read_to_string(&a[4]).unwrap();
        // The rule of `Case` for a message that signatures share
        let more = |line: &str| -> u64 {
            let q: serde_json::Value = serde_json::from_str(line).unwrap();
            let b = &q["verify_tendermint_batch"];
            let list = |k: &str| b[k].as_array().cloned().unwrap_or_default();
            let (m, s) = (list("messages"), list("signatures"));
            match &m[..] {
                [one] => {
                    let text = one.as_str().unwrap();
                    let size = text.len() / 4 * 3 - text.matches('=').count();
                    (2000 * size * s.len().saturating_sub(1)) as u64
                }
                _ => 0,
            }
        };
        let cases: Vec<Case> = text.lines().map(|l| (l.into(), None, more(l))).collect();
        queries(&a[2], &fs::read(&a[3]).unwrap(), &cases)
    } else if a[1] == "bls" {
        bls(&a[2], &a[3])
    } else if a[1] == "signatures" {
        signatures(&a[2], &a[3..])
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
