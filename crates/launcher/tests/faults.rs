//! Programs and hosts that die, hang or talk nonsense, and damaged caches. All of that has to be a `Fault`, never an outcome.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::*;
use cw_launcher::*;
use sha2::{Digest, Sha256};

/// A static x86-64 program for Linux with just this code
fn elf(code: &[u8]) -> Vec<u8> {
    let (base, at) = (0x40_0000u64, 120u64);
    let size = at + code.len() as u64;
    let mut o = b"\x7fELF\x02\x01\x01".to_vec();
    o.resize(16, 0);
    o.extend([2, 0, 62, 0, 1, 0, 0, 0]);
    for x in [base + at, 64, 0] {
        o.extend(x.to_le_bytes());
    }
    o.extend([0, 0, 0, 0, 64, 0, 56, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    o.extend([1, 0, 0, 0, 7, 0, 0, 0]);
    for x in [0, base, base, size, size + 65536, 4096] {
        o.extend(x.to_le_bytes());
    }
    o.extend(code);
    o
}

fn system(number: u32, args: [u32; 3]) -> Vec<u8> {
    // mov eax, number; mov edi, ..; mov esi, ..; mov edx, ..; syscall
    let mut o = vec![0xb8];
    o.extend(number.to_le_bytes());
    for (op, x) in [0xbf, 0xbe, 0xba].into_iter().zip(args) {
        o.push(op);
        o.extend(x.to_le_bytes());
    }
    o.extend([0x0f, 0x05]);
    o
}
const BASE: u32 = 0x40_0000;
const ROOM: u32 = 0x40_1000;
fn exit(status: u32) -> Vec<u8> {
    system(231, [status, 0, 0])
}
fn pause() -> Vec<u8> {
    system(34, [0, 0, 0])
}
fn spin() -> Vec<u8> {
    vec![0xeb, 0xfe]
}
/// Sends bytes that are in the program's own file at `at`
fn say(to: u32, at: usize, n: usize) -> Vec<u8> {
    system(1, [to, BASE + at as u32, n as u32])
}
/// Reads once
fn hear(from: u32, n: u32) -> Vec<u8> {
    system(0, [from, ROOM, n])
}
/// Reads descriptor 0 to its end
fn drain() -> Vec<u8> {
    let mut o = hear(0, 4096);
    // test eax, eax; jg back
    o.extend([0x85, 0xc0, 0x7f]);
    o.push((-(o.len() as i32 + 1)) as i8 as u8);
    o
}
fn words(w: [u64; 6]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}
/// The code, and then data that it knows the place of
fn with(data: &[u8], code: impl Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let at = 120 + code(0).len();
    let mut all = code(at);
    all.extend(data);
    elf(&all)
}

struct Setup {
    folder: Folder,
    calls: Vec<Call>,
    codes: BTreeMap<Hash, Vec<u8>>,
}

fn setup() -> Setup {
    let (calls, codes) = recorded(&trial("in"));
    let calls: Vec<Call> = calls
        .into_iter()
        .filter(|c| c.name.starts_with("cw20_base-750acce3") && c.reply.is_some())
        .collect();
    let codes = codes
        .into_iter()
        .filter(|(h, _)| calls[0].code == *h)
        .collect();
    Setup {
        folder: Folder::new(),
        calls,
        codes,
    }
}

impl Setup {
    fn config(&self) -> Config {
        let mut c = config(&self.folder.0);
        c.run_time = Duration::from_secs(1);
        c
    }
    fn engine(&self, c: Config) -> Engine {
        let e = Engine::open(c).unwrap();
        e.store(&self.codes[&self.calls[0].code], false).unwrap();
        e
    }
    fn run(&self, e: &Engine) -> Result<Outcome, Fault> {
        e.run(&self.calls[1].job(GAS), &mut self.calls[1].chain())
    }
    fn right(&self, e: &Engine) {
        let c = &self.calls[1];
        let mut chain = c.chain();
        assert_eq!(
            c.differs(&e.run(&c.job(GAS), &mut chain).unwrap(), &chain),
            Vec::<&str>::new()
        );
    }
    /// The files of compiled programs, which begin with their hash
    fn programs(&self) -> Vec<PathBuf> {
        let engines = std::fs::read_dir(self.folder.0.join("cache/program")).unwrap();
        engines
            .flat_map(|e| std::fs::read_dir(e.unwrap().path()).unwrap())
            .map(|f| f.unwrap().path())
            .collect()
    }
    /// Puts another program in the place of each compiled one, as if `wasmc` had made it
    fn plant(&self, program: &[u8]) {
        for path in self.programs() {
            let name = hex(path.file_name().unwrap().to_str().unwrap());
            let hash = Sha256::new()
                .chain_update(name)
                .chain_update(program)
                .finalize();
            std::fs::write(path, [&hash[..], program].concat()).unwrap();
        }
    }
}

fn runs_left() -> usize {
    // Every process of this test's engines is a `cw-jail` or its child.
    let jail = jail_bin();
    let jail_bytes = jail.as_os_str().as_encoded_bytes();
    let all = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|p| std::fs::read(p.ok()?.path().join("cmdline")).ok());
    all.filter(|c| c.starts_with(jail_bytes) || c == b"/run\0")
        .count()
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn bad_programs() {
    let s = setup();
    drop(s.engine(s.config()));
    let begins = words([255, 0, 0, 0, 0, u64::MAX]);
    let returns = words([0, 1024, 0, 0, 0, 5]);
    let scan = words([200, 0, 0, 0, 0, 5]);
    let two = |second: &[u8]| {
        let data = [&begins[..], second].concat();
        with(&data, |at| {
            [
                say(3, at, 48),
                hear(3, 48),
                say(3, at + 48, 48),
                pause(),
                spin(),
            ]
            .concat()
        })
    };
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("no program at all", b"\x7fELF nonsense".to_vec(), "machine"),
        ("ends at once", elf(&exit(0)), "broken"),
        ("ends with 6", elf(&exit(6)), "broken"),
        ("ends with 5", elf(&exit(5)), "broken"),
        ("crashes", elf(&[0x0f, 0x0b]), "broken"),
        ("says nothing", elf(&[pause(), spin()].concat()), "timeout"),
        ("computes for ever", elf(&spin()), "stopped"),
        (
            "says too little and waits",
            with(&begins, |at| [say(3, at, 40), pause(), spin()].concat()),
            "timeout",
        ),
        (
            "says too little and ends",
            with(&begins, |at| [say(3, at, 40), exit(0)].concat()),
            "broken",
        ),
        (
            "says nonsense",
            with(&[0xa5; 4096], |at| {
                [say(3, at, 4096), pause(), spin()].concat()
            }),
            "broken",
        ),
        (
            "begins and ends",
            with(&begins, |at| [say(3, at, 48), exit(0)].concat()),
            "broken",
        ),
        ("begins twice", two(&begins), "broken"),
        ("calls what isn't there", two(&scan), "broken"),
        (
            "has more gas than it was given",
            two(&words([0, 1024, 0, 0, 0, u64::MAX])),
            "broken",
        ),
        ("gives a region and waits", two(&returns), "timeout"),
        (
            "begins, and computes for ever",
            with(&begins, |at| [say(3, at, 48), spin()].concat()),
            "stopped",
        ),
    ];
    for (what, program, want) in &cases {
        s.plant(program);
        let e = Engine::open(s.config()).unwrap();
        // Three times: with a new process, and with one that has waited
        for _ in 0..3 {
            let t = Instant::now();
            let got = s.run(&e);
            let fits = match &got {
                // One that computes while it still waits for its turn has used up its processor time before its run's time ends.
                Err(Fault::Broken(why)) => {
                    *want == "broken"
                        || *want == "stopped" && why.contains("too much processor time")
                }
                Err(Fault::Io(_)) => *want == "machine",
                Err(Fault::Timeout) => matches!(*want, "timeout" | "stopped"),
                _ => false,
            };
            assert!(fits, "a program that {what}: {got:?}");
            assert!(
                t.elapsed() < Duration::from_secs(4),
                "{what}: {:?}",
                t.elapsed()
            );
        }
    }
    println!(
        "{} bad programs, each run 3 times: all a fault",
        cases.len()
    );
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn bad_hosts() {
    let s = setup();
    drop(s.engine(s.config()));
    let call = words([3, 0, 5, 0, 0, 1 << 40]);
    let first = |out: Vec<u8>| {
        // Reads the job and the program's first message, and answers it with this.
        with(&out, |at| {
            [drain(), hear(3, 48), say(3, at, out.len()), pause(), spin()].concat()
        })
    };
    let outcome = b"module: ok\nok 00\ngas 5\nok\n";
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("ends at once", elf(&exit(0)), "broken"),
        (
            "reads the job and ends",
            elf(&[drain(), exit(0)].concat()),
            "broken",
        ),
        (
            "ends with 1",
            elf(&[drain(), hear(3, 48), exit(1)].concat()),
            "broken",
        ),
        (
            "crashes",
            elf(&[drain(), vec![0x0f, 0x0b]].concat()),
            "broken",
        ),
        (
            "never reads the job",
            elf(&[pause(), spin()].concat()),
            "timeout",
        ),
        (
            "computes for ever",
            elf(&[drain(), spin()].concat()),
            "timeout",
        ),
        (
            "doesn't answer",
            elf(&[drain(), hear(3, 48), pause(), spin()].concat()),
            "timeout",
        ),
        ("says nonsense", first(vec![0x5a; 480]), "broken"),
        (
            "begins with a take",
            first(words([1, 8, 12, 0, 0, 0])),
            "broken",
        ),
        (
            "begins with the end",
            first(words([4, 0, 0, 0, 0, 5])),
            "broken",
        ),
        (
            "traps and doesn't end",
            first(words([5, 0, 0, 0, 0, 0])),
            "timeout",
        ),
        (
            "puts more than there can be",
            first([call.clone(), words([2, 8, 1 << 30, 0, 0, 0])].concat()),
            "broken",
        ),
        (
            "replies before anything ran",
            with(outcome, |at| {
                [drain(), hear(3, 48), say(1, at, outcome.len()), exit(0)].concat()
            }),
            "broken",
        ),
    ];
    let hosts = Folder::new();
    for (i, (what, host, want)) in cases.iter().enumerate() {
        let path = hosts.0.join(format!("host-{i}"));
        std::fs::write(&path, host).unwrap();
        let mut c = s.config();
        c.host = Some(hashed(path));
        // Another host is another engine, so the programs are compiled again. The code is still there, and `store` would ask this host.
        let e = Engine::open(c).unwrap();
        for _ in 0..2 {
            let got = s.run(&e);
            let fits = match &got {
                Err(Fault::Broken(_)) => *want == "broken",
                Err(Fault::Timeout) => *want == "timeout",
                _ => false,
            };
            assert!(fits, "a host that {what}: {got:?}");
        }
    }
    println!("{} bad hosts, each run twice: all a fault", cases.len());
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn processes_that_are_killed() {
    let s = setup();
    let e = s.engine(s.config());
    s.right(&e);
    // Those that wait for work are killed. The next run starts others.
    std::thread::sleep(Duration::from_millis(300));
    let mine = std::process::id().to_string();
    let mut killed = 0;
    for p in std::fs::read_dir("/proc").unwrap().flatten() {
        let status = std::fs::read_to_string(p.path().join("status")).unwrap_or_default();
        if status.lines().any(|l| l == format!("PPid:\t{mine}"))
            && status.starts_with("Name:\tcw-jail")
        {
            let done = std::process::Command::new("kill")
                .arg("-9")
                .arg(p.file_name())
                .status()
                .unwrap();
            killed += usize::from(done.success());
        }
    }
    assert!(killed >= 3, "{killed}");
    std::thread::sleep(Duration::from_millis(100));
    s.right(&e);
    s.right(&e);
    drop(e);
    std::thread::sleep(Duration::from_millis(300));
    println!(
        "{killed} waiting processes killed, and the next runs are right. {} processes of this kind are left on this machine",
        runs_left()
    );
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn damaged_cache() {
    let s = setup();
    drop(s.engine(s.config()));
    let good: BTreeMap<PathBuf, Vec<u8>> = s
        .programs()
        .into_iter()
        .map(|p| (p.clone(), std::fs::read(p).unwrap()))
        .collect();
    assert!(good.len() >= 3);
    let mut tried = 0;
    let mut damage = |what: &str, change: Change<'_>| {
        for (path, bytes) in &good {
            match change(path, bytes) {
                Some(b) => std::fs::write(path, b).unwrap(),
                None => std::fs::remove_file(path).unwrap(),
            }
        }
        let e = Engine::open(s.config()).unwrap();
        s.right(&e);
        // `store` looks at all of them.
        e.store(&s.codes[&s.calls[0].code], false).unwrap();
        for (path, bytes) in &good {
            assert!(
                std::fs::read(path).unwrap() == *bytes,
                "{what}: not made again"
            );
        }
        tried += 1;
    };
    damage("a bit in the middle", &|_, b| {
        let mut b = b.to_vec();
        let n = b.len() / 2;
        b[n] ^= 1;
        Some(b)
    });
    damage("a bit of the hash", &|_, b| {
        Some([&[b[0] ^ 1], &b[1..]].concat())
    });
    damage("the last byte is gone", &|_, b| {
        Some(b[..b.len() - 1].to_vec())
    });
    damage("a byte more", &|_, b| Some([b, &[0]].concat()));
    damage("empty", &|_, _| Some(Vec::new()));
    damage("gone", &|_, _| None);
    // A whole file, but of another entry point
    let other = |path: &Path| good.iter().find(|(p, _)| *p != path).unwrap().1.clone();
    damage("another program's file", &|p, _| Some(other(p)));
    // The code itself can't be made again.
    let code = s.folder.0.join(format!(
        "cache/code/{}.wasm",
        s.calls[0]
            .code
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ));
    let wasm = std::fs::read(&code).unwrap();
    std::fs::write(&code, [&wasm[..99], &[wasm[99] ^ 1], &wasm[100..]].concat()).unwrap();
    let e = Engine::open(s.config()).unwrap();
    assert!(matches!(s.run(&e), Err(Fault::Io(_))));
    e.store(&wasm, false).unwrap();
    s.right(&e);
    let unknown = Job {
        code: [1; 32],
        ..s.calls[1].job(GAS)
    };
    assert_eq!(
        e.run(&unknown, &mut Mock::default()),
        Err(Fault::UnknownCode)
    );
    let mode = std::fs::metadata(s.folder.0.join("cache"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);
    println!(
        "{tried} kinds of damage to {} programs: each was found and the programs made again",
        good.len()
    );
}

/// What becomes of a file: other bytes, or nothing
type Change<'a> = &'a dyn Fn(&Path, &[u8]) -> Option<Vec<u8>>;

/// A program of another compiler has another name, and isn't taken under this one's name either.
#[test]
#[ignore = "needs CW_TRIAL with another compiler, wasmc-other"]
fn another_compiler() {
    let s = setup();
    let a = s.engine(s.config());
    let first = s.programs();
    let mut c = s.config();
    c.wasmc = Some(hashed(trial("wasmc-other")));
    let b = s.engine(c);
    assert_ne!(a.hash(), b.hash());
    s.right(&b);
    let mut second = s.programs();
    second.retain(|p| !first.contains(p));
    assert_eq!(first.len(), second.len());
    let name = |p: &PathBuf| p.file_name().unwrap().to_owned();
    assert!(
        first
            .iter()
            .all(|p| !second.iter().any(|q| name(p) == name(q)))
    );
    // The other compiler's files under this one's names
    let old: Vec<Vec<u8>> = first.iter().map(|p| std::fs::read(p).unwrap()).collect();
    for (p, q) in first.iter().zip(&second) {
        std::fs::copy(q, p).unwrap();
    }
    drop((a, b));
    let a = s.engine(s.config());
    s.right(&a);
    assert!(
        first
            .iter()
            .zip(&old)
            .all(|(p, o)| std::fs::read(p).unwrap() == *o)
    );
    // A binary that isn't the one in the settings
    let mut c = s.config();
    if let Some((path, _)) = &mut c.wasmc {
        *path = trial("wasmc-other");
    }
    assert!(matches!(Engine::open(c), Err(Fault::Io(_))));
    println!("{} programs of another compiler, none taken", second.len());
}

/// A chain that gives other answers the second time, or answers that can't be
#[test]
#[ignore = "needs CW_TRIAL"]
fn bad_chains() {
    struct Bad(Mock, u8, usize);
    impl Chain for Bad {
        fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault> {
            self.2 += 1;
            match self.1 {
                0 => Ok(Vec::new()),
                1 => Err(Fault::Client("no".into())),
                _ => self.0.get(keys),
            }
        }
        fn range(
            &mut self,
            s: Option<&[u8]>,
            e: Option<&[u8]>,
            o: Order,
            n: u32,
        ) -> Result<Entries, Fault> {
            let mut all = self.0.range(s, e, o, n)?;
            match self.1 {
                2 => all.push((b"zz".to_vec(), Vec::new())),
                3 => all.iter_mut().for_each(|(k, _)| k.insert(0, 255)),
                _ => {}
            }
            Ok(all)
        }
        fn query(&mut self, r: &[u8], g: u64, c: &Changes) -> Result<Answer, Fault> {
            self.0.query(r, g, c)
        }
        fn address(&mut self, o: AddressOp, i: &[u8]) -> Result<AddressAnswer, Fault> {
            self.0.address(o, i)
        }
    }
    let s = setup();
    let e = s.engine(s.config());
    let transfer = &s.calls[1];
    let list = s
        .calls
        .iter()
        .find(|c| {
            c.args
                .last()
                .unwrap()
                .windows(12)
                .any(|w| w == b"all_accounts")
        })
        .unwrap();
    for (kind, call) in [(0, transfer), (1, transfer), (2, list), (3, list)] {
        let got = e.run(&call.job(GAS), &mut Bad(call.chain(), kind, 0));
        assert!(matches!(got, Err(Fault::Client(_))), "{kind}: {got:?}");
    }
    s.right(&e);
}
