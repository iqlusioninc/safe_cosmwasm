//! Minimal, auditable Linux seccomp-bpf allowlist filters for each sandbox role.

/// Sandbox role determining the minimal syscall allowlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Compiled contract talking over fd 3.
    Program,
    /// Proved `wasmc` compiler reading wasm on stdin and writing ELF on stdout.
    Wasmc,
    /// Proved `host` process reading `WJOB` on stdin, writing outcome on stdout, talking on fd 3.
    Host,
    /// Proved persistent `wasm-engine` worker (needs W^X-restricted `mprotect`).
    Engine,
}

impl Role {
    /// Parses a CLI role name.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "program" => Some(Self::Program),
            "wasmc" => Some(Self::Wasmc),
            "host" => Some(Self::Host),
            "engine" => Some(Self::Engine),
            _ => None,
        }
    }
}

/// A single classic BPF instruction (`struct sock_filter`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

/// Classic BPF program header (`struct sock_fprog`).
#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_JGE: u16 = 0x30;
const BPF_JSET: u16 = 0x40;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const SECCOMP_MODE_FILTER: libc::c_ulong = 2;

const OFF_NR: u32 = 0;
const OFF_ARCH: u32 = 4;
const OFF_ARG2_LO: u32 = 32;
const OFF_ARG2_HI: u32 = 36;

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH: u32 = 0xc000_00b7;

const fn stmt(code: u16, k: u32) -> SockFilter {
    SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

const fn jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

const fn ld_abs(off: u32) -> SockFilter {
    stmt(BPF_LD | BPF_W | BPF_ABS, off)
}

const fn ret(action: u32) -> SockFilter {
    stmt(BPF_RET | BPF_K, action)
}

const fn deny_eperm() -> SockFilter {
    ret(SECCOMP_RET_ERRNO | (libc::EPERM as u32))
}

fn push_allow_nr(out: &mut Vec<SockFilter>, nr: libc::c_long) {
    if let Ok(nr) = u32::try_from(nr) {
        out.push(jump(BPF_JMP | BPF_JEQ | BPF_K, nr, 0, 1));
        out.push(ret(SECCOMP_RET_ALLOW));
    }
}

/// Builds the seccomp-bpf allowlist for `role`.
///
/// When `allow_execve` is `true`, `SYS_execve` is permitted solely so `cw-jail` can invoke
/// `execve("/run", &["/run"], &[])` immediately after installing the filter inside its empty
/// `chroot`. `execveat`, `fork`, `vfork`, `clone`, `clone3`, `socket`, `connect`, `bind`,
/// `open`, `openat`, `openat2`, `ptrace`, and every unlisted syscall return `EPERM`.
pub fn build_filter(role: Role, allow_execve: bool) -> Vec<SockFilter> {
    let mut f = Vec::with_capacity(64);

    // 1. Strictly enforce host architecture (kill on mismatch).
    f.push(ld_abs(OFF_ARCH));
    f.push(jump(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH, 1, 0));
    f.push(ret(SECCOMP_RET_KILL_PROCESS));

    // 2. Load syscall number and reject x32 ABI numbers on x86_64.
    f.push(ld_abs(OFF_NR));
    #[cfg(target_arch = "x86_64")]
    {
        f.push(jump(BPF_JMP | BPF_JGE | BPF_K, 0x4000_0000, 0, 1));
        f.push(ret(SECCOMP_RET_KILL_PROCESS));
    }

    // 3. `mmap` is allowed ONLY without `PROT_EXEC` (prevents arbitrary executable mappings).
    if let Ok(nr) = u32::try_from(libc::SYS_mmap) {
        let prot_exec = libc::PROT_EXEC as u32;
        f.push(jump(BPF_JMP | BPF_JEQ | BPF_K, nr, 0, 4));
        f.push(ld_abs(OFF_ARG2_LO));
        f.push(jump(BPF_JMP | BPF_JSET | BPF_K, prot_exec, 0, 1));
        f.push(deny_eperm());
        f.push(ret(SECCOMP_RET_ALLOW));
    }

    // 4. For `wasm-engine`, `mprotect` is restricted to W^X transitions:
    //    `PROT_READ | PROT_EXEC` or `PROT_READ | PROT_WRITE` (with zero upper 32 bits).
    if role == Role::Engine
        && let Ok(nr) = u32::try_from(libc::SYS_mprotect)
    {
        let rx = (libc::PROT_READ | libc::PROT_EXEC) as u32;
        let rw = (libc::PROT_READ | libc::PROT_WRITE) as u32;
        f.push(jump(BPF_JMP | BPF_JEQ | BPF_K, nr, 0, 7));
        f.push(ld_abs(OFF_ARG2_HI));
        f.push(jump(BPF_JMP | BPF_JEQ | BPF_K, 0, 0, 3));
        f.push(ld_abs(OFF_ARG2_LO));
        f.push(jump(BPF_JMP | BPF_JEQ | BPF_K, rx, 2, 0));
        f.push(jump(BPF_JMP | BPF_JEQ | BPF_K, rw, 1, 0));
        f.push(deny_eperm());
        f.push(ret(SECCOMP_RET_ALLOW));
    }

    // 5. Minimal common syscalls needed by all sandboxed roles (including Rattle runtime startup).
    for nr in [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_munmap,
        libc::SYS_madvise,
        libc::SYS_brk,
        libc::SYS_sysinfo,
        libc::SYS_getrlimit,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_exit,
        libc::SYS_exit_group,
        libc::SYS_rt_sigreturn,
    ] {
        push_allow_nr(&mut f, nr);
    }

    // 6. Role-specific minimal additions.
    match role {
        Role::Wasmc => {}
        Role::Host | Role::Program => {
            for nr in [libc::SYS_sendmsg, libc::SYS_recvfrom] {
                push_allow_nr(&mut f, nr);
            }
        }
        Role::Engine => {
            // `wasm-engine` links libc + `guest.c` (no filesystem/network/exec/spawn).
            for nr in [
                libc::SYS_mremap,
                libc::SYS_sigaltstack,
                libc::SYS_set_tid_address,
                libc::SYS_set_robust_list,
                libc::SYS_getpid,
                libc::SYS_gettid,
                libc::SYS_futex,
                libc::SYS_fstat,
                libc::SYS_prlimit64,
                libc::SYS_clock_gettime,
            ] {
                push_allow_nr(&mut f, nr);
            }
            #[cfg(target_arch = "x86_64")]
            push_allow_nr(&mut f, libc::SYS_arch_prctl);
            #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
            push_allow_nr(&mut f, libc::SYS_rseq);
        }
    }

    // 7. Allow `execve` only when requested for `cw-jail`'s own transition into `/run`.
    if allow_execve {
        push_allow_nr(&mut f, libc::SYS_execve);
    }

    // 8. Default deny: everything else (execveat, fork/clone, socket/connect/bind,
    //    open/openat, ptrace, etc.) returns EPERM.
    f.push(deny_eperm());
    f
}

/// Installs the seccomp-bpf filter on the calling thread (`PR_SET_NO_NEW_PRIVS` must be set first).
pub fn install(role: Role, allow_execve: bool) -> Result<(), i32> {
    let filter = build_filter(role, allow_execve);
    let len = u16::try_from(filter.len()).map_err(|_| libc::EINVAL)?;
    let prog = SockFprog {
        len,
        filter: filter.as_ptr(),
    };
    // SAFETY: `prog` points to the live `filter` slice for the duration of the `prctl` call,
    // and the kernel copies the BPF instructions before returning.
    let rc = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            SECCOMP_MODE_FILTER,
            &prog as *const SockFprog,
            0,
            0,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EPERM))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn run_in_child(role: Role, allow_execve: bool, check: fn() -> u8) -> u8 {
        // SAFETY: Test-only fork running simple libc syscalls followed immediately by `_exit`.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
            if rc != 0 {
                unsafe { libc::_exit(90) };
            }
            if install(role, allow_execve).is_err() {
                unsafe { libc::_exit(91) };
            }
            let code = check();
            unsafe { libc::_exit(code.into()) };
        }
        let mut status: libc::c_int = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(waited, pid);
        assert!(libc::WIFEXITED(status), "child did not exit cleanly: {status}");
        libc::WEXITSTATUS(status) as u8
    }

    fn denied(rc: isize) -> bool {
        rc == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    #[test]
    fn wasmc_allows_minimal_and_denies_dangerous() {
        let code = run_in_child(Role::Wasmc, false, || {
            // Allowed: mmap(RW), munmap, write to invalid fd (EBADF, not EPERM)
            let p = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if p == libc::MAP_FAILED {
                return 1;
            }
            if unsafe { libc::munmap(p, 4096) } != 0 {
                return 2;
            }
            // Denied: mmap with PROT_EXEC
            let px = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_EXEC,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if px != libc::MAP_FAILED
                || std::io::Error::last_os_error().raw_os_error() != Some(libc::EPERM)
            {
                return 3;
            }
            // Denied: socket, openat, ptrace, execve, fork/clone
            if !denied(unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) as isize }) {
                return 4;
            }
            let path = c"/dev/null";
            if !denied(unsafe { libc::syscall(libc::SYS_openat, libc::AT_FDCWD, path.as_ptr(), 0) as isize }) {
                return 5;
            }
            if !denied(unsafe { libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) as isize }) {
                return 6;
            }
            let argv = [path.as_ptr(), std::ptr::null()];
            if !denied(unsafe { libc::execve(path.as_ptr(), argv.as_ptr(), std::ptr::null()) as isize }) {
                return 7;
            }
            if !denied(unsafe { libc::syscall(libc::SYS_clone, libc::SIGCHLD, 0, 0, 0, 0) as isize }) {
                return 8;
            }
            if !denied(unsafe { libc::mprotect(std::ptr::null_mut(), 4096, libc::PROT_READ) as isize }) {
                return 9;
            }
            // Denied: sendmsg on wasmc role
            if !denied(unsafe { libc::syscall(libc::SYS_sendmsg, -1, 0, 0) as isize }) {
                return 10;
            }
            0
        });
        assert_eq!(code, 0, "wasmc seccomp check failed with code {code}");
    }

    #[test]
    fn host_allows_sendmsg_and_denies_socket_and_openat() {
        let code = run_in_child(Role::Host, false, || {
            // sendmsg(-1, ...) fails with EBADF (allowed by seccomp, rejected by kernel)
            let rc = unsafe { libc::syscall(libc::SYS_sendmsg, -1, std::ptr::null::<u8>(), 0) };
            if rc != -1 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
                return 1;
            }
            if !denied(unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) as isize }) {
                return 2;
            }
            let path = c"/dev/null";
            if !denied(unsafe { libc::syscall(libc::SYS_openat, libc::AT_FDCWD, path.as_ptr(), 0) as isize }) {
                return 3;
            }
            0
        });
        assert_eq!(code, 0, "host seccomp check failed with code {code}");
    }

    #[test]
    fn engine_enforces_wx_mprotect() {
        let code = run_in_child(Role::Engine, false, || {
            let p = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if p == libc::MAP_FAILED {
                return 1;
            }
            // Allowed: R|X and R|W transitions
            if unsafe { libc::mprotect(p, 4096, libc::PROT_READ | libc::PROT_EXEC) } != 0 {
                return 2;
            }
            if unsafe { libc::mprotect(p, 4096, libc::PROT_READ | libc::PROT_WRITE) } != 0 {
                return 3;
            }
            // Denied: R|W|X (W^X violation)
            if !denied(unsafe {
                libc::mprotect(
                    p,
                    4096,
                    libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
                ) as isize
            }) {
                return 4;
            }
            // Denied: arbitrary openat / socket / ptracing
            let path = c"/etc/passwd";
            if !denied(unsafe { libc::syscall(libc::SYS_openat, libc::AT_FDCWD, path.as_ptr(), 0) as isize }) {
                return 5;
            }
            if !denied(unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) as isize }) {
                return 6;
            }
            if unsafe { libc::munmap(p, 4096) } != 0 {
                return 7;
            }
            0
        });
        assert_eq!(code, 0, "engine seccomp check failed with code {code}");
    }
}
