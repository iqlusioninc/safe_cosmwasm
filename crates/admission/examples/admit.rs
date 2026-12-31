//! `admit FILE..` says for each module whether it may be stored. `admit --describe FILE..` skips the limits. `admit --shim FILE OUT` writes the
//! module with the shim, or as it is if it needs none.
#![allow(missing_docs, deprecated)]

use cw_admission::{Limits, admit, describe, shim};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let how = if args.first().is_some_and(|a| a.starts_with("--")) {
        args.remove(0)
    } else {
        String::new()
    };
    let read = |path: &String| std::fs::read(path).map_err(|e| format!("{path}: {e}"));
    if let ("--shim", [from, to]) = (how.as_str(), args.as_slice()) {
        let done = read(from).and_then(|wasm| {
            let out = shim(&wasm).map_err(|e| e.to_string())?.unwrap_or(wasm);
            std::fs::write(to, out).map_err(|e| e.to_string())
        });
        return done.map_or_else(
            |e| {
                eprintln!("{e}");
                ExitCode::FAILURE
            },
            |()| ExitCode::SUCCESS,
        );
    }
    let mut code = ExitCode::SUCCESS;
    for path in &args {
        let said = read(path).map(|wasm| {
            if how == "--describe" {
                describe(&wasm)
            } else {
                admit(&wasm, &Limits::default())
            }
        });
        match said {
            Ok(Ok(report)) => println!("{path}\tyes\t{report:?}"),
            Ok(Err(refusal)) => println!("{path}\tno\t{refusal}"),
            Err(e) => {
                println!("{path}\terror\t{e}");
                code = ExitCode::FAILURE;
            }
        }
    }
    code
}
