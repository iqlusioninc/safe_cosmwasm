//! Real contracts must produce the same bytes and the same storage in RIR as in cosmwasm-vm,
//! which runs them with Wasmer Singlepass as chains do today.
//! Run `scripts/fetch-contracts.sh` first.

use cosmwasm_vm::testing::*;
use cosmwasm_vm::{Size, Storage};
use rir::Limits;
use rir_cosmwasm::{load, Contract};
use rir_native::NativeModule;
use serde_json::{json, Value};
use std::sync::Arc;

type Reference = cosmwasm_vm::Instance<MockApi, MockStorage, MockQuerier>;
type Rir = Contract<MockApi, MockStorage, MockQuerier>;

const MAX: usize = 64 << 20;

fn wasm(name: &str) -> Vec<u8> {
    let path = format!("{}/../../target/contracts/{name}.wasm", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(path).expect("run scripts/fetch-contracts.sh first")
}

fn records(s: &mut MockStorage) -> Vec<(Vec<u8>, Vec<u8>)> {
    let id = s.scan(None, None, cosmwasm_std::Order::Ascending).0.unwrap();
    s.all(id).0.unwrap()
}

struct Pair {
    name: String,
    /// cosmwasm-vm
    reference: Reference,
    rir: Rir,
    /// RIR's own reference interpreter, which must also use the same gas.
    slow: Rir,
    native: Rir,
}

/// What both engines agreed on.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// The contract returned `{"ok": ...}`.
    Ok(Value),
    /// The contract returned `{"error": ...}`.
    ContractError(String),
    Trap,
}

impl Outcome {
    #[track_caller]
    fn ok(self) -> Value {
        match self {
            Outcome::Ok(v) => v,
            o => panic!("expected success, got {o:?}"),
        }
    }
}

impl Pair {
    fn new(name: &str) -> Self {
        let code = wasm(name);
        let reference = mock_instance_with_options(
            &code,
            MockInstanceOptions {
                gas_limit: 1_000_000_000_000,
                memory_limit: Some(Size::mebi(32)),
                ..Default::default()
            },
        );
        let program = load(&code, &Limits::default()).unwrap();
        let rir = Contract::new(program.clone(), mock_backend(&[]), 10_000_000_000);
        let slow = Contract::new_reference(program.clone(), mock_backend(&[]), 10_000_000_000);
        let module = Arc::new(NativeModule::new(program).unwrap());
        let native = Contract::new_native(module, mock_backend(&[]), 10_000_000_000).unwrap();
        Pair { name: name.into(), reference, rir, slow, native }
    }

    #[track_caller]
    fn run(&mut self, entry: &str, sender: Option<&str>, msg: Value) -> Outcome {
        use cosmwasm_vm as vm;
        let env = serde_json::to_vec(&mock_env()).unwrap();
        let info = sender.map(|s| serde_json::to_vec(&mock_info(s, &[])).unwrap());
        let msg = serde_json::to_vec(&msg).unwrap();
        let r = &mut self.reference;
        let (want, read_only) = match (entry, &info) {
            ("instantiate", Some(i)) => (vm::call_instantiate_raw(r, &env, i, &msg), false),
            ("execute", Some(i)) => (vm::call_execute_raw(r, &env, i, &msg), false),
            ("migrate", None) => (vm::call_migrate_raw(r, &env, &msg), false),
            ("sudo", None) => (vm::call_sudo_raw(r, &env, &msg), false),
            ("query", None) => (vm::call_query_raw(r, &env, &msg), true),
            _ => unreachable!(),
        };
        // The reference engine reports a read-only state per call, as `call_query_raw` does.
        let mut args: Vec<&[u8]> = vec![&env];
        args.extend(info.as_deref());
        args.push(&msg);
        let got = self.rir.call(entry, &args, read_only, MAX);
        let text = String::from_utf8_lossy(&msg);
        let slow = self.slow.call(entry, &args, read_only, MAX);
        assert_eq!(
            (got.as_ref().map_err(|e| e.trap), self.rir.gas()),
            (slow.as_ref().map_err(|e| e.trap), self.slow.gas()),
            "{} {entry} {text}: the interpreters differ",
            self.name
        );
        let native = self.native.call(entry, &args, read_only, MAX);
        assert_eq!(
            (native.as_ref().map_err(|e| e.trap), self.native.gas()),
            (slow.as_ref().map_err(|e| e.trap), self.slow.gas()),
            "{} {entry} {text}: native code differs",
            self.name
        );
        let outcome = match (got, want) {
            (Ok(g), Ok(w)) => {
                assert_eq!(String::from_utf8_lossy(&g), String::from_utf8_lossy(&w), "{} {entry} {text}", self.name);
                let v: Value = serde_json::from_slice(&g).unwrap();
                match (v.get("ok"), v.get("error")) {
                    (Some(v), _) => Outcome::Ok(v.clone()),
                    (_, Some(e)) => Outcome::ContractError(e.as_str().unwrap_or_default().into()),
                    _ => panic!("unexpected result {v}"),
                }
            }
            (Err(_), Err(_)) => Outcome::Trap,
            (g, w) => panic!(
                "{} {entry} {text}: rir {:?}, reference {:?}",
                self.name,
                g.map(|b| String::from_utf8_lossy(&b).into_owned()),
                w.map(|b| String::from_utf8_lossy(&b).into_owned())
            ),
        };
        let want = self.reference.with_storage(|s| Ok(records(s))).unwrap();
        let got = records(&mut self.rir.backend().storage);
        assert_eq!(got, want, "{} {entry} {text}: storage differs", self.name);
        assert_eq!(records(&mut self.slow.backend().storage), want);
        assert_eq!(records(&mut self.native.backend().storage), want);
        outcome
    }

    #[track_caller]
    fn query(&mut self, msg: Value) -> Value {
        let v = self.run("query", None, msg).ok();
        let bytes = cosmwasm_std::Binary::from_base64(v.as_str().unwrap()).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
}

fn addr(name: &str) -> String {
    MockApi::default().addr_make(name)
}

#[test]
fn every_contract_translates() {
    let dir = format!("{}/../../target/contracts", env!("CARGO_MANIFEST_DIR"));
    let mut n = 0;
    for f in std::fs::read_dir(dir).expect("run scripts/fetch-contracts.sh first") {
        let f = f.unwrap();
        let m = rir::translate(&std::fs::read(f.path()).unwrap(), &Limits::default())
            .unwrap_or_else(|e| panic!("{:?}: {e}", f.path()));
        assert_eq!(rir::Module::decode(&m.encode()).as_ref(), Ok(&m));
        rir::validate(m, &Limits::default(), &Default::default()).unwrap_or_else(|e| panic!("{:?}: {e}", f.path()));
        n += 1;
    }
    assert_eq!(n, 37);
}

#[test]
fn hackatom() {
    for name in ["hackatom", "hackatom_1.0", "hackatom_1.2", "hackatom_1.3"] {
        let mut p = Pair::new(name);
        let (verifier, beneficiary) = (addr("verifies"), addr("benefits"));
        p.run("instantiate", Some("creator"), json!({"verifier": verifier, "beneficiary": beneficiary})).ok();
        assert_eq!(p.query(json!({"verifier": {}})), json!({"verifier": verifier}));
        // Malformed input, wrong sender, then the real thing.
        assert!(matches!(p.run("query", None, json!({"nope": {}})), Outcome::ContractError(_)));
        assert!(matches!(p.run("execute", Some("someone"), json!({"release": {"denom": "x"}})), Outcome::ContractError(_)));
        p.run("execute", Some(&verifier), json!({"release": {"denom": "earth"}}));
        p.run("execute", Some(&verifier), json!({"release": {}}));
        p.run("sudo", None, json!({"steal_funds": {"recipient": "x", "amount": [{"denom": "gold", "amount": "7"}]}}));
    }
}

#[test]
fn hackatom_traps_and_api_errors() {
    let mut p = Pair::new("hackatom");
    let verifier = addr("verifies");
    p.run("instantiate", Some("creator"), json!({"verifier": verifier, "beneficiary": addr("b")})).ok();
    p.run("execute", Some(&verifier), json!({"user_errors_in_api_calls": {}})).ok();
    p.run("execute", Some(&verifier), json!({"allocate_large_memory": {"pages": 100}})).ok();
    // Growing past the memory limit fails the same way in both.
    p.run("execute", Some(&verifier), json!({"allocate_large_memory": {"pages": 1000}}));
    assert_eq!(p.run("execute", Some(&verifier), json!({"panic": {}})), Outcome::Trap);
}

#[test]
fn cw20() {
    let mut p = Pair::new("cw20_base");
    let (alice, bob, carol) = (addr("alice"), addr("bob"), addr("carol"));
    p.run("instantiate", Some(&alice), json!({
        "name": "Token", "symbol": "TOK", "decimals": 6,
        "initial_balances": [{"address": alice, "amount": "340282366920938463463374607431768211455"}],
        "mint": null, "marketing": null
    })).ok();
    for i in 1..40u32 {
        p.run("execute", Some(&alice), json!({"transfer": {"recipient": addr(&format!("user{i}")), "amount": (i * i * 1000).to_string()}})).ok();
    }
    p.run("execute", Some(&alice), json!({"transfer": {"recipient": bob, "amount": "500"}})).ok();
    p.run("execute", Some(&bob), json!({"increase_allowance": {"spender": carol, "amount": "300", "expires": null}})).ok();
    p.run("execute", Some(&carol), json!({"transfer_from": {"owner": bob, "recipient": carol, "amount": "200"}})).ok();
    for (who, msg) in [
        (&carol, json!({"transfer_from": {"owner": bob, "recipient": carol, "amount": "200"}})),
        (&bob, json!({"transfer": {"recipient": alice, "amount": "301"}})),
        (&bob, json!({"transfer": {"recipient": alice, "amount": "-1"}})),
        (&bob, json!({"transfer": {"recipient": "BAD", "amount": "1"}})),
        (&bob, json!({"mint": {"recipient": alice, "amount": "1"}})),
    ] {
        assert!(matches!(p.run("execute", Some(who), msg), Outcome::ContractError(_)));
    }
    p.run("execute", Some(&bob), json!({"burn": {"amount": "1"}})).ok();
    assert_eq!(p.query(json!({"balance": {"address": bob}})), json!({"balance": "299"}));
    p.query(json!({"token_info": {}}));
    let page = p.query(json!({"all_accounts": {"limit": 30}}));
    assert_eq!(page["accounts"].as_array().unwrap().len(), 30);
    p.query(json!({"all_allowances": {"owner": bob}}));
}

#[test]
fn multisig_group_and_nft() {
    let (alice, bob) = (addr("alice"), addr("bob"));
    let mut p = Pair::new("cw3_fixed_multisig");
    p.run("instantiate", Some(&alice), json!({
        "voters": [{"addr": alice, "weight": 1}, {"addr": bob, "weight": 2}],
        "threshold": {"absolute_percentage": {"percentage": "0.51"}},
        "max_voting_period": {"time": 3600}
    })).ok();
    p.run("execute", Some(&alice), json!({"propose": {"title": "t", "description": "d", "msgs": [], "latest": null}})).ok();
    p.run("execute", Some(&bob), json!({"vote": {"proposal_id": 1, "vote": "yes"}})).ok();
    p.query(json!({"proposal": {"proposal_id": 1}}));
    p.query(json!({"list_votes": {"proposal_id": 1}}));
    p.run("execute", Some(&alice), json!({"execute": {"proposal_id": 1}})).ok();

    let mut p = Pair::new("cw4_group");
    p.run("instantiate", Some(&alice), json!({"admin": alice, "members": [{"addr": bob, "weight": 9}]})).ok();
    p.run("execute", Some(&alice), json!({"update_members": {"remove": [bob], "add": [{"addr": alice, "weight": 4}]}})).ok();
    p.query(json!({"list_members": {}}));
    p.query(json!({"total_weight": {}}));

    let mut p = Pair::new("cw1_subkeys");
    p.run("instantiate", Some(&alice), json!({"admins": [alice], "mutable": true})).ok();
    p.run("execute", Some(&alice), json!({"increase_allowance": {"spender": bob, "amount": {"denom": "x", "amount": "5"}, "expires": {"never": {}}}})).ok();
    p.query(json!({"all_allowances": {}}));

    let mut p = Pair::new("cw721_base");
    p.run("instantiate", Some(&alice), json!({"name": "N", "symbol": "NFT", "minter": alice})).ok();
    for i in 0..12 {
        p.run("execute", Some(&alice), json!({"mint": {"token_id": format!("t{i}"), "owner": alice, "token_uri": "ipfs://x", "extension": null}})).ok();
    }
    p.run("execute", Some(&alice), json!({"transfer_nft": {"recipient": bob, "token_id": "t3"}})).ok();
    p.query(json!({"tokens": {"owner": alice}}));
    p.query(json!({"all_nft_info": {"token_id": "t3"}}));
}

#[test]
fn cyberpunk() {
    let mut p = Pair::new("cyberpunk");
    p.run("instantiate", Some("creator"), json!({})).ok();
    p.run("execute", Some("x"), json!({"argon2": {"mem_cost": 64, "time_cost": 2}})).ok();
    p.run("execute", Some("x"), json!({"mirror_env": {}})).ok();
    p.run("execute", Some("x"), json!({"debug": {}})).ok();
    p.run("execute", Some("x"), json!({"noop": {}})).ok();
    p.query(json!({"mirror_env": {}}));
    assert_eq!(p.run("execute", Some("x"), json!({"unreachable": {}})), Outcome::Trap);
}

/// floaty runs single float instructions with arguments chosen to hit special cases.
#[test]
fn floats() {
    let mut p = Pair::new("floaty_2.0");
    p.run("instantiate", Some("creator"), json!({})).ok();
    let list = p.query(json!({"instructions": {}}));
    let list: Vec<String> = serde_json::from_value(list).unwrap();
    assert!(list.len() > 50);
    for i in &list {
        for seed in 0..200u64 {
            let args = p.query(json!({"random_args_for": {"instruction": i, "seed": seed}}));
            // A conversion may trap, in which case both engines must.
            p.run("query", None, json!({"run": {"instruction": i, "args": args}}));
        }
    }
}

#[test]
fn infinite_loops_run_out_of_gas() {
    let p = load(&wasm("cyberpunk"), &Limits::default()).unwrap();
    for msg in [json!({"cpu_loop": {}}), json!({"memory_loop": {}}), json!({"storage_loop": {}})] {
        let mut c = Contract::new(p.clone(), mock_backend(&[]), 20_000_000);
        let env = serde_json::to_vec(&mock_env()).unwrap();
        let info = serde_json::to_vec(&mock_info("x", &[])).unwrap();
        let e = c.call("execute", &[&env, &info, &serde_json::to_vec(&msg).unwrap()], false, MAX).unwrap_err();
        assert_eq!((e.trap, c.gas()), (rir::Trap::OutOfGas, 0));
    }
}
