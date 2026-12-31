//! Starts one program without a network, in an empty root and its own user and process namespaces, with resource limits and seccomp-bpf. Not proved.
//!
//! `cw-jail [--seccomp|--no-seccomp] host|program|wasmc|engine DIR CPU_SECONDS MEMORY_BYTES` runs `DIR/run`.
//! Descriptor 0 is a socket to the launcher and 2 is one end of the conversation between the two programs (unused for `wasmc`/`engine`).
//! In `run`, 2 becomes 3 (except for `engine`), and 0 and 1 are the launcher's socket for `host`/`wasmc`/`engine`, and `/dev/null` for `program`.
//! Once `run` has ended (for roles other than `engine`), this writes two bytes to the launcher: 255, and the status (128 and more for a signal).
//!
//! It starts itself a second time, as only a child is in a new process namespace, and as `std` resets SIGPIPE in a child:
//! the second one, where Rust ignores it, becomes `run`.

mod seccomp;

use std::ffi::CString;
use std::fs;
use std::io::{self, stderr, stdin};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitCode, Stdio};

use nix::fcntl::{FcntlArg, fcntl};
use nix::sched::{CloneFlags, unshare};
use nix::sys::prctl;
use nix::sys::resource::{Resource, setrlimit};
use nix::sys::signal::Signal;
use nix::unistd::{
    chdir, chroot, dup2_stderr, dup2_stdin, dup2_stdout, execve, getgid, getuid, write,
};
use seccomp::Role;

/// The statuses from here to 127 are this program's own failures. `cw_launcher` knows the number too.
const FAILED: u8 = 120;

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let mut args: Vec<&str> = raw.iter().map(String::as_str).collect();
    let is_inner = args.first() == Some(&"inner");
    if is_inner {
        args.remove(0);
    }
    let mut use_seccomp = true;
    while let Some(flag) = args.first().copied() {
        match flag {
            "--seccomp" => {
                use_seccomp = true;
                args.remove(0);
            }
            "--no-seccomp" => {
                use_seccomp = false;
                args.remove(0);
            }
            _ => break,
        }
    }
    let [role_name, dir, cpu, memory] = args.as_slice() else {
        if !is_inner {
            let _ = write(stdin(), &[255, FAILED]);
        }
        return ExitCode::from(FAILED);
    };
    let Some(role) = Role::parse(role_name) else {
        if !is_inner {
            let _ = write(stdin(), &[255, FAILED]);
        }
        return ExitCode::from(FAILED);
    };
    let step = if is_inner {
        inner(role, use_seccomp, dir, cpu, memory)
            .err()
            .map_or(0, |e| e.0)
    } else {
        match outer(role, use_seccomp, dir, cpu, memory) {
            Ok(status) => status,
            Err(step) => step.0,
        }
    };
    // Persistent `wasm-engine` speaks length-prefixed frames directly on stdout (fd 1),
    // so we must not append a `[255, step]` trailer to the socket stream.
    if !is_inner && role != Role::Engine {
        // If the launcher is gone, nobody wants to know.
        let _ = write(stdin(), &[255, step]);
    }
    ExitCode::from(step)
}

/// Which step failed.
struct Step(u8);

fn at<T, E>(step: u8, result: Result<T, E>) -> Result<T, Step> {
    result.map_err(|_| Step(FAILED + step))
}

fn outer(role: Role, use_seccomp: bool, dir: &str, cpu: &str, memory: &str) -> Result<u8, Step> {
    at(1, prctl::set_pdeathsig(Signal::SIGKILL))?;
    let me = at(1, std::env::current_exe())?;
    let (user, group) = (getuid(), getgid());
    at(
        2,
        unshare(CloneFlags::CLONE_NEWUSER | CloneFlags::CLONE_NEWNET | CloneFlags::CLONE_NEWPID),
    )?;
    // The user has to have a name here, or the second namespace can't be made.
    at(
        3,
        fs::write("/proc/self/uid_map", format!("{user} {user} 1")),
    )?;
    at(3, fs::write("/proc/self/setgroups", "deny"))?;
    at(
        3,
        fs::write("/proc/self/gid_map", format!("{group} {group} 1")),
    )?;
    let role_arg = match role {
        Role::Host => "host",
        Role::Program => "program",
        Role::Wasmc => "wasmc",
        Role::Engine => "engine",
    };
    let mut child = Command::new(me);
    child
        .arg("inner")
        .arg(if use_seccomp {
            "--seccomp"
        } else {
            "--no-seccomp"
        })
        .args([role_arg, dir, cpu, memory])
        .env_clear()
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    let mut child = at(4, child.spawn())?;
    // The other side of the conversation has to see when `run` is gone.
    at(4, null().and_then(|n| Ok(dup2_stderr(n)?)))?;
    let status = at(5, child.wait())?;
    Ok(match (status.code(), status.signal()) {
        (Some(code), _) => u8::try_from(code).unwrap_or(FAILED),
        (None, Some(signal)) => 128 | u8::try_from(signal).unwrap_or(0),
        (None, None) => FAILED,
    })
}

fn null() -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")
}

fn inner(role: Role, use_seccomp: bool, dir: &str, cpu: &str, memory: &str) -> Result<(), Step> {
    let (cpu, memory): (u64, u64) = (at(6, cpu.parse())?, at(6, memory.parse())?);
    if matches!(role, Role::Host | Role::Program) {
        // The copy isn't closed by `execve`. It has to get the number 3, before opening /dev/null.
        if at(6, fcntl(stderr(), FcntlArg::F_DUPFD(3)))? != 3 {
            return Err(Step(FAILED + 6));
        }
    }
    let null = at(6, null())?;
    match role {
        Role::Host | Role::Program => {
            at(6, dup2_stderr(&null))?;
            if role == Role::Host {
                at(6, dup2_stdout(stdin()))?;
            } else {
                at(6, dup2_stdin(&null))?;
                at(6, dup2_stdout(&null))?;
            }
        }
        Role::Wasmc | Role::Engine => {
            at(6, dup2_stderr(&null))?;
            at(6, dup2_stdout(stdin()))?;
        }
    }
    // Only in a new namespace may this process change its root. The user has no name there, so `run` gets none of the rights.
    at(7, unshare(CloneFlags::CLONE_NEWUSER))?;
    at(7, chroot(dir))?;
    at(7, chdir("/"))?;
    at(7, prctl::set_no_new_privs())?;
    at(7, prctl::set_pdeathsig(Signal::SIGKILL))?;
    for (what, most) in [
        (Resource::RLIMIT_CORE, 0),
        (Resource::RLIMIT_FSIZE, 0),
        (Resource::RLIMIT_NOFILE, 4),
        (Resource::RLIMIT_NPROC, 0),
        (Resource::RLIMIT_CPU, cpu),
        (Resource::RLIMIT_AS, memory),
    ] {
        at(7, setrlimit(what, most, most))?;
    }
    let run = at(7, CString::new("/run"))?;
    // Install seccomp-bpf immediately before execve("/run").
    // Note: `execve` is allowed once here because Linux applies `prctl(PR_SET_SECCOMP)`
    // to the calling process's own `execve("/run")`. `execveat`, `fork`, `clone`, `clone3`,
    // `socket`, `connect`, `bind`, `open`, `openat`, `openat2`, and `ptrace` are all denied.
    if use_seccomp && seccomp::install(role, true).is_err() {
        return Err(Step(127));
    }
    // Note: we no longer sleep on ETXTBSY after seccomp since `clock_nanosleep` is denied.
    let _ = execve(&run, &[&run], &[] as &[CString]);
    Err(Step(FAILED + 7))
}
