//! `cw-launcher [--two-process] [--no-seccomp] SETTINGS SOCKET`: serves contracts to a chain's node on a Unix socket. Not proved.
#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;

use cw_launcher::{BackendMode, Config};

fn main() -> ExitCode {
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let mut two_process = false;
    let mut no_seccomp = false;
    let mut rest = Vec::new();
    for arg in &raw {
        match arg.to_str() {
            Some("--two-process") => two_process = true,
            Some("--no-seccomp") => no_seccomp = true,
            _ => rest.push(arg.as_os_str()),
        }
    }
    let [settings, socket] = rest.as_slice() else {
        eprintln!("cw-launcher [--two-process] [--no-seccomp] SETTINGS SOCKET");
        return ExitCode::FAILURE;
    };
    match Config::read(Path::new(settings)).and_then(|mut c| {
        if two_process {
            c.backend = BackendMode::TwoProcess;
        }
        if no_seccomp {
            c.seccomp = false;
        }
        cw_launcher::serve(c, Path::new(socket))
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cw-launcher: {e}");
            ExitCode::FAILURE
        }
    }
}
