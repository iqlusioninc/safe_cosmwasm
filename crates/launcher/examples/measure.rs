//! Where the time of a call goes, with real contracts and a chain that answers from memory.
//! `CW_TRIAL=... cargo run --release -p cw-launcher --example measure [CALLS]`
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::{Duration, Instant};

use common::*;
use cw_launcher::*;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() {
    let n: usize = std::env::args().nth(1).map_or(200, |n| n.parse().unwrap());
    let jail = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("cw-jail");
    let (calls, codes) = recorded(&trial("in"));
    println!("{n} calls each, one after the other; milliseconds");
    println!(
        "{:42} {:34} {:>6} {:>6} {:>6} | {:>6} {:>6} {:>6} | {:>6} {:>7} {:>6} {:>5} | runs per call",
        "call",
        "launcher",
        "median",
        "p90",
        "p99",
        "start",
        "talk",
        "end",
        "begin",
        "program",
        "host",
        "waits"
    );
    for name in [
        "cw20_base-750acce3 1 execute",
        "cw20_base-750acce3 10 query",
        "cw_template-3318e74e 1 execute",
    ] {
        let call = calls.iter().find(|c| c.name == name).unwrap();
        for (what, whole, idle, forget) in [
            ("as it is", false, true, false),
            ("no waiting processes", false, false, false),
            ("whole module for the host", true, true, false),
            ("the first call of a contract", false, true, true),
            ("none of these savings, first call", true, false, true),
        ] {
            let folder = Folder::new();
            let mut c = config(&folder.0);
            c.jail.clone_from(&jail);
            c.whole_module = whole;
            if !idle {
                (c.idle_hosts, c.idle_programs) = (0, 0);
            }
            let engine = Engine::open(c).unwrap();
            engine.store(&codes[&call.code], false).unwrap();
            for _ in 0..3 {
                engine.run(&call.job(GAS), &mut call.chain()).unwrap();
            }
            let before = engine.counts();
            let mut times = Vec::new();
            for _ in 0..n {
                if forget {
                    engine.forget();
                }
                // This only runs one contract. A moment between the calls lets the next processes start, as other work would.
                std::thread::sleep(Duration::from_millis(8));
                let mut chain = call.chain();
                let t = Instant::now();
                let o = engine.run(&call.job(GAS), &mut chain).unwrap();
                times.push(t.elapsed());
                assert!(call.differs(&o, &chain).is_empty());
            }
            let c = engine.counts();
            let (start, talk, end) = (
                c.starting - before.starting,
                c.talking - before.talking,
                c.ending - before.ending,
            );
            let runs = c.runs - before.runs;
            times.sort();
            let at = |p: usize| ms(times[(times.len() * p / 100).min(times.len() - 1)]);
            let each = |d: Duration| ms(d) / n as f64;
            println!(
                "{:42} {what:34} {:6.2} {:6.2} {:6.2} | {:6.2} {:6.2} {:6.2} | {:6.2} {:7.2} {:6.2} {:5.0} | {:.2}",
                call.name,
                at(50),
                at(90),
                at(99),
                each(start),
                each(talk),
                each(end),
                each(c.beginning - before.beginning),
                each(c.in_programs - before.in_programs),
                each(c.in_hosts - before.in_hosts),
                (c.waits - before.waits) as f64 / n as f64,
                runs as f64 / n as f64
            );
        }
    }
}
