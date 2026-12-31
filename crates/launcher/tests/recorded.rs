//! Real contracts through the launcher, against what cosmwasm-vm 2.3.7 did, and against the proved interpreter.
//! `trial/harness` recorded cosmwasm-vm's side. Run with `--include-ignored` and CW_TRIAL (see `common`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use cw_launcher::*;

/// The same launcher, where the entries of iterators cost nothing
fn free(mut c: Config) -> Engine {
    (c.prices.next_key, c.prices.next_value) = (0, 0);
    (c.idle_hosts, c.idle_programs) = (0, 0);
    Engine::open(c).unwrap()
}

fn check(
    what: &str,
    engine: &Engine,
    free: &Engine,
    calls: &[Call],
    codes: &std::collections::BTreeMap<Hash, Vec<u8>>,
) {
    let all: Vec<_> = codes.values().collect();
    for r in in_parallel(&all, |w| engine.store(w, false)) {
        r.unwrap();
    }
    // The first time nothing is known of the contract. The second time there are hints from other calls.
    for time in ["first", "second"] {
        let before = engine.counts();
        let splits = AtomicUsize::new(0);
        let wrong: Vec<String> = in_parallel(calls, |c| {
            let mut chain = c.chain();
            match engine.run(&c.job(GAS), &mut chain) {
                Ok(o) => {
                    let mut d = c.differs(&o, &chain);
                    if d == ["split"] && c.split(&o, free) {
                        d.clear();
                        splits.fetch_add(1, Ordering::Relaxed);
                    }
                    (!d.is_empty()).then(|| format!("{}: {d:?} {:.300}", c.name, format!("{o:?}")))
                }
                Err(f) => Some(format!("{}: {f}", c.name)),
            }
        })
        .into_iter()
        .flatten()
        .collect();
        let n = engine.counts();
        println!(
            "{what}, {time} time: {} calls, {} as recorded; {} runs, {} of them scouting, {} misses, {} for the gas of a trap; {} had entries of iterators, whose gas the mock counts elsewhere",
            calls.len(),
            calls.len() - wrong.len(),
            n.runs - before.runs,
            n.scouts - before.scouts,
            n.misses - before.misses,
            n.searches - before.searches,
            splits.load(Ordering::Relaxed)
        );
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(9)].join("\n")
        );
    }
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn real_contracts_as_in_cosmwasm_vm() {
    let (calls, codes) = recorded(&trial("in"));
    assert_eq!((calls.len(), codes.len()), (113, 27));
    let f = Folder::new();
    let free = free(config(&f.0));
    check(
        "real contracts",
        &Engine::open(config(&f.0)).unwrap(),
        &free,
        &calls,
        &codes,
    );
    // The host with the whole module, and without processes that wait
    let mut c = config(&f.0);
    (c.whole_module, c.idle_hosts, c.idle_programs) = (true, 0, 0);
    check(
        "real contracts, whole modules",
        &Engine::open(c).unwrap(),
        &free,
        &calls,
        &codes,
    );
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn random_storage_programs_as_in_cosmwasm_vm() {
    let (calls, codes) = recorded(&trial("in/drive"));
    assert_eq!(calls.len(), 3000);
    let f = Folder::new();
    check(
        "random programs of storage and iterators",
        &Engine::open(config(&f.0)).unwrap(),
        &free(config(&f.0)),
        &calls,
        &codes,
    );
}

/// `limited.txt` has the real contracts' calls with too little gas, with just enough, and with amounts between.
#[test]
#[ignore = "needs CW_TRIAL"]
fn little_gas_as_in_cosmwasm_vm() {
    let (calls, codes) = recorded(&trial("in"));
    let text = std::fs::read_to_string(trial("in/limited.txt")).unwrap();
    let f = Folder::new();
    let engine = Engine::open(config(&f.0)).unwrap();
    for w in codes.values() {
        engine.store(w, false).unwrap();
    }
    let lines: Vec<&str> = text.lines().collect();
    let results = in_parallel(&lines, |line| {
        // name step entry args before after gave chain used limit
        let l: Vec<&str> = line.split(' ').collect();
        let call = calls
            .iter()
            .find(|c| c.name == format!("{} {} {}", l[0], l[1], l[2]))
            .unwrap();
        // The answers of the chain are only in the call with all of its gas.
        let mut chain = Mock {
            storage: pairs(l[4]),
            answers: call.chain.clone(),
            ..Mock::default()
        };
        let numbers: Vec<u64> = l[l.len() - 3..]
            .iter()
            .filter_map(|n| n.parse().ok())
            .collect();
        let (used, limit) = (numbers[numbers.len() - 2], numbers[numbers.len() - 1]);
        let o = engine.run(&call.job(limit), &mut chain).unwrap();
        let (gas, ok) = match (&o, l[6]) {
            (
                Outcome::Failed {
                    error: RunError::OutOfGas,
                    gas,
                    ..
                },
                "gas",
            ) => (gas, true),
            (
                Outcome::Failed {
                    error: RunError::Refused(_),
                    gas,
                    ..
                },
                "error",
            ) => (gas, true),
            (Outcome::Ok { reply, gas, .. }, want) => {
                (gas, want != "gas" && want != "error" && hex(want) == *reply)
            }
            (Outcome::Failed { gas, .. }, _) => (gas, false),
        };
        assert!(
            ok && limit - gas.remaining == used,
            "{} limit {limit} used {used} {:.60}: {o:?}",
            call.name,
            l[6]
        );
        l[6] == "gas"
    });
    let out = results.iter().filter(|g| **g).count();
    println!(
        "{} calls with little gas, {out} of them ran out: all as recorded",
        results.len()
    );
}

/// Addresses and requests to the chain, good and bad, each handed to one host function
#[test]
#[ignore = "needs CW_TRIAL"]
fn addresses_and_queries_as_in_cosmwasm_vm() {
    let wasm = std::fs::read(trial("in/probe.wasm")).unwrap();
    // The recording ran 500 calls in one instance with 900 pages. A new instance for each call needs less, and wasmc takes at most 512.
    let at = wasm
        .windows(6)
        .position(|w| w == [5, 4, 1, 0, 0x84, 7])
        .unwrap();
    let mut wasm = wasm;
    wasm[at + 4..at + 6].copy_from_slice(&[0xa8, 0]);
    let f = Folder::new();
    let engine = Engine::open(config(&f.0)).unwrap();
    let code = engine.store(&wasm, false).unwrap().code;
    let chains: Vec<Map> = std::fs::read_to_string(trial("in/probe.err"))
        .unwrap()
        .lines()
        .map(|l| pairs(l.trim()))
        .collect();
    let text = std::fs::read_to_string(trial("in/probe.txt")).unwrap();
    let lines: Vec<(usize, &str)> = text.lines().enumerate().collect();
    let wrong: Vec<String> = in_parallel(&lines, |(i, line)| {
        let l: Vec<&str> = line.split(' ').collect();
        let entry = entry(l[0]);
        let message = hex(&l[1][1..]);
        let mut args = vec![b"{}".to_vec(), message];
        if matches!(entry, Entry::Instantiate | Entry::Execute) {
            args.insert(1, b"{}".to_vec());
        }
        let mut chain = Mock {
            answers: chains[i / 500].clone(),
            ..Mock::default()
        };
        let o = engine.run(&Job::new(code, entry, args, GAS, 0), &mut chain);
        let (got, gas) = match &o {
            Ok(Outcome::Ok { reply, gas, .. }) => (Some(reply.clone()), gas),
            Ok(Outcome::Failed {
                error: RunError::Refused(_),
                gas,
                ..
            }) => (None, gas),
            _ => return Some(format!("{line:.200}: {o:?}")),
        };
        let want = l[2].strip_prefix("ok:").map(hex);
        (got != want || (GAS - gas.remaining).to_string() != l[3])
            .then(|| format!("{line:.200}: {o:?}"))
    })
    .into_iter()
    .flatten()
    .collect();
    println!(
        "{} addresses and requests, {} as recorded",
        lines.len(),
        lines.len() - wrong.len()
    );
    assert!(
        wrong.is_empty(),
        "{}",
        wrong[..wrong.len().min(9)].join("\n")
    );
}

/// Messages that make contracts trap. The program doesn't say what gas it had then, so the launcher looks for it.
#[test]
#[ignore = "needs CW_TRIAL"]
fn traps_as_in_the_interpreter() {
    let (calls, codes) = recorded(&trial("in"));
    let f = Folder::new();
    let engine = Engine::open(config(&f.0)).unwrap();
    let mut jobs = Vec::new();
    let sample = calls.iter().find(|c| c.entry == Entry::Execute).unwrap();
    let mut wasms = codes.clone();
    for file in std::fs::read_dir(trial("contracts")).unwrap() {
        let wasm = std::fs::read(file.unwrap().path()).unwrap();
        wasms.insert(sha(&wasm), wasm);
    }
    let mut refused = 0;
    for (code, wasm) in &wasms {
        if engine.store(wasm, false).is_err() {
            refused += 1;
            continue;
        }
        let storage = calls
            .iter()
            .find(|c| c.code == *code && c.entry == Entry::Execute)
            .map(|c| c.before.clone())
            .unwrap_or_default();
        for m in [
            r#"{"panic":{}}"#,
            r#"{"allocate_large_memory":{"pages":600}}"#,
            r#"{"memory_loop":{}}"#,
            "",
            "\u{0}",
        ] {
            let mut job = sample.job(1 << 40);
            job.code = *code;
            job.args[2] = m.into();
            jobs.push((job, storage.clone(), wasm));
        }
    }
    let before = engine.counts();
    let ends = in_parallel(&jobs, |(job, storage, wasm)| {
        let o = engine.run(
            job,
            &mut Mock {
                storage: storage.clone(),
                ..Mock::default()
            },
        );
        let (end, left, after) = interpret(wasm, job, storage, &Map::new());
        match &o {
            Ok(Outcome::Ok {
                reply,
                changes,
                gas,
                ..
            }) => {
                assert_eq!((applied(storage, changes), gas.remaining), (after, left));
                assert_eq!(hex(end.strip_prefix("ok ").unwrap()), *reply);
                "reply"
            }
            Ok(Outcome::Failed { error, gas, .. }) => {
                let kind = match (error, end.as_str()) {
                    (
                        RunError::Trap,
                        "trap: host function not done yet"
                        | "trap: refused by the host"
                        | "trap: out of gas",
                    ) => panic!("{end} {o:?}"),
                    (RunError::Trap, _) => "trap",
                    (
                        RunError::Refused(_),
                        "trap: refused by the host" | "trap: indirect call type mismatch",
                    ) => "refused",
                    (RunError::OutOfGas, "trap: out of gas") => "out of gas",
                    // The interpreter has no `abort`, and stops before it is paid. It can't take arguments for an entry point that isn't there.
                    (RunError::Aborted(_), "trap: host function not done yet") => return "abort",
                    (RunError::NoSuchEntry, "error: no such function") => return "no such entry",
                    _ => panic!("{end} {left}: {o:?}"),
                };
                assert_eq!(gas.remaining, left, "{end} {o:?}");
                kind
            }
            // Contracts that import `abort` and signatures need the shim, which is in another crate.
            Err(Fault::Broken(why)) if why.contains("no shim") => {
                assert_eq!(end, "trap: host function not done yet");
                "needs the shim"
            }
            Err(f) => panic!("{f}"),
        }
    });
    let mut count = std::collections::BTreeMap::new();
    for e in &ends {
        *count.entry(*e).or_insert(0) += 1;
    }
    let n = engine.counts();
    println!(
        "{} messages for {} contracts ({refused} refused by wasmc): {count:?}, all as in the interpreter where it can tell",
        ends.len(),
        wasms.len()
    );
    println!(
        "{} runs looked for the gas of {} traps",
        n.searches - before.searches,
        count["trap"]
    );
    assert!(count["trap"] > 0);
}
