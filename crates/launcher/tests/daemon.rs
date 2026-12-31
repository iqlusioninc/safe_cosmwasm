//! The launcher over its socket.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use cw_launcher::*;

struct Served {
    folder: Folder,
    engine: Arc<Engine>,
    _daemon: Daemon,
    socket: PathBuf,
}

fn served(change: impl Fn(&mut Config)) -> Served {
    let folder = Folder::new();
    let mut c = config(&folder.0);
    change(&mut c);
    let engine = Arc::new(Engine::open(c).unwrap());
    let socket = folder.0.join("socket");
    let daemon = Daemon::listen(engine.clone(), &socket).unwrap();
    Served {
        folder,
        engine,
        _daemon: daemon,
        socket,
    }
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn real_contracts_over_the_socket() {
    let s = served(|_| {});
    let (calls, codes) = recorded(&trial("in"));
    let mut client = Client::connect(&s.socket).unwrap();
    assert_eq!(client.engine(), s.engine.hash());
    for (hash, wasm) in &codes {
        let taken = client.store(wasm, false).unwrap().unwrap();
        assert_eq!(taken.code, *hash);
        assert!(taken.entries.iter().any(|e| e == "instantiate"));
    }
    // The refusal of the contract that is broken on purpose
    let corrupted = std::fs::read(trial("contracts/corrupted-c5963fcc.wasm")).unwrap();
    assert!(matches!(client.store(&corrupted, false), Ok(Err(_))));
    let wrong: Vec<String> = in_parallel(&calls, |c| {
        let mut chain = c.chain();
        let o = Client::connect(&s.socket)
            .unwrap()
            .run(&c.job(GAS), &mut chain)
            .unwrap();
        // The same as without the socket. tests/recorded.rs says why the split of the gas may differ.
        assert_eq!(o, s.engine.run(&c.job(GAS), &mut c.chain()).unwrap());
        let mut d = c.differs(&o, &chain);
        d.retain(|d| *d != "split");
        (!d.is_empty()).then(|| format!("{} {d:?}", c.name))
    })
    .into_iter()
    .flatten()
    .collect();
    println!(
        "{} calls of {} contracts over the socket, {} as recorded",
        calls.len(),
        codes.len(),
        calls.len() - wrong.len()
    );
    assert!(wrong.is_empty(), "{wrong:?}");
    // All on one connection too
    for c in &calls {
        let mut chain = c.chain();
        assert_eq!(
            client.run(&c.job(GAS), &mut chain).unwrap(),
            s.engine.run(&c.job(GAS), &mut c.chain()).unwrap(),
            "{}",
            c.name
        );
    }
}

/// The chain answers a contract's query by running another contract. With one turn for all, that must not lock up.
#[test]
#[ignore = "needs CW_TRIAL"]
fn queries_of_queries() {
    struct Nested<'a> {
        inner: Mock,
        socket: &'a std::path::Path,
        job: Job,
        depth: usize,
        ran: usize,
    }
    impl Chain for Nested<'_> {
        fn get(&mut self, keys: &[Vec<u8>]) -> Result<Vec<Option<Vec<u8>>>, Fault> {
            self.inner.get(keys)
        }
        fn range(
            &mut self,
            s: Option<&[u8]>,
            e: Option<&[u8]>,
            o: Order,
            n: u32,
        ) -> Result<Vec<(Vec<u8>, Vec<u8>)>, Fault> {
            self.inner.range(s, e, o, n)
        }
        fn query(&mut self, r: &[u8], g: u64, c: &Changes) -> Result<Answer, Fault> {
            if self.depth > 0 {
                let mut inner = Nested {
                    inner: self.inner.clone(),
                    socket: self.socket,
                    job: self.job.clone(),
                    depth: self.depth - 1,
                    ran: 0,
                };
                let o = Client::connect(self.socket)?.run(&self.job, &mut inner)?;
                assert!(matches!(o, Outcome::Ok { .. }), "{o:?}");
                self.ran += 1 + inner.ran;
            }
            self.inner.query(r, g, c)
        }
        fn address(&mut self, o: AddressOp, i: &[u8]) -> Result<AddressAnswer, Fault> {
            self.inner.address(o, i)
        }
    }
    let s = served(|c| {
        c.at_once_consensus = 1;
        c.at_once_query = 1;
    });
    let (calls, codes) = recorded(&trial("in"));
    let call = calls
        .iter()
        .find(|c| !c.chain.is_empty() && c.reply.is_some())
        .unwrap();
    let mut client = Client::connect(&s.socket).unwrap();
    client.store(&codes[&call.code], false).unwrap().unwrap();
    let mut chain = Nested {
        inner: call.chain(),
        socket: &s.socket,
        job: call.job(GAS),
        depth: 5,
        ran: 0,
    };
    let o = client.run(&call.job(GAS), &mut chain).unwrap();
    assert_eq!(call.differs(&o, &chain.inner), Vec::<&str>::new());
    println!(
        "a query that asks {} deep, with 1 turn for all: {} runs inside",
        5, chain.ran
    );
    assert!(chain.ran >= 5);
}

/// The client goes away while a contract computes. The run stops and gives its turn back.
#[test]
#[ignore = "needs CW_TRIAL"]
fn a_client_that_goes_away() {
    let s = served(|c| {
        c.at_once_consensus = 1;
        c.at_once_query = 1;
        c.wait = Duration::from_secs(5);
    });
    let (calls, _) = recorded(&trial("in"));
    let sample = calls.iter().find(|c| c.entry == Entry::Execute).unwrap();
    let wasm = std::fs::read(trial("contracts/cyberpunk-edad1489.wasm")).unwrap();
    let mut client = Client::connect(&s.socket).unwrap();
    let code = client.store(&wasm, false).unwrap().unwrap().code;
    let mut job = sample.job(GAS);
    job.code = code;
    // Some seconds of work
    job.args[2] = br#"{"cpu_loop":{}}"#.to_vec();
    let mut frame = vec![3];
    frame.extend(code);
    frame.push(1);
    frame.extend(3u32.to_le_bytes());
    for a in &job.args {
        frame.extend((a.len() as u32).to_le_bytes());
        frame.extend(a);
    }
    frame.extend(GAS.to_le_bytes());
    frame.extend(0u32.to_le_bytes());
    frame.push(0); // Lane::Consensus
    let mut raw = UnixStream::connect(&s.socket).unwrap();
    raw.write_all(
        &[
            &[5, 0, 0, 0, 1, 2, 0, 0, 0][..],
            &(frame.len() as u32).to_le_bytes(),
            &frame,
        ]
        .concat(),
    )
    .unwrap();
    let mut welcome = [0; 41];
    raw.read_exact(&mut welcome).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    let t = Instant::now();
    drop(raw);
    // There is only one turn, so this one has to wait until the other run is over.
    let end = client.store(&wasm, false);
    println!(
        "the turn came back {:?} after the client went away",
        t.elapsed()
    );
    assert!(end.is_ok_and(|e| e.is_ok()) && t.elapsed() < Duration::from_secs(2));
}

#[test]
#[ignore = "needs CW_TRIAL"]
fn bad_clients() {
    let s = served(|_| {});
    let hello = [5, 0, 0, 0, 1, 2, 0, 0, 0];
    let mut tried = 0;
    for (first, bytes) in [
        (false, vec![5, 0, 0, 0, 1, 2, 0, 0, 0]),
        (false, vec![255; 64]),
        (false, vec![1, 0, 0, 0, 3]),
        (true, vec![1, 0, 0, 0, 200]),
        (true, vec![2, 0, 0, 0, 2, 7]),
        (true, vec![0, 0, 0, 0]),
        (true, vec![255, 255, 255, 255]),
        (true, vec![5, 0, 0, 0, 96, 0, 0, 0, 0]),
        (true, hello.to_vec()),
    ] {
        let mut c = UnixStream::connect(&s.socket).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        if first {
            c.write_all(&hello).unwrap();
            c.read_exact(&mut [0; 41]).unwrap();
        }
        c.write_all(&bytes).unwrap();
        // The launcher closes the connection and says nothing. What it didn't read may show as a reset.
        let end = c.read(&mut [0; 9]);
        assert!(
            matches!(&end, Ok(0))
                || end
                    .as_ref()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset),
            "{bytes:?}: {end:?}"
        );
        tried += 1;
    }
    let mode = std::fs::metadata(&s.socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // One socket, one launcher
    assert!(Daemon::listen(s.engine.clone(), &s.socket).is_err());
    // A folder that others may enter
    let open = s.folder.0.join("open");
    std::fs::create_dir(&open).unwrap();
    std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(Daemon::listen(s.engine.clone(), &open.join("socket")).is_err());
    // It still works.
    assert!(Client::connect(&s.socket).is_ok());
    println!("{tried} clients that break the rules: all closed");
}

/// The program itself, with a settings file. It is killed and started again, and finds the code and what was left behind.
#[test]
#[ignore = "needs CW_TRIAL"]
fn the_program_with_its_settings() {
    let folder = Folder::new();
    let (calls, codes) = recorded(&trial("in"));
    let c = config(&folder.0);
    let hex = |h: &Hash| h.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let settings = folder.0.join("settings");
    let (wasmc_path, wasmc_hash) = c.wasmc.as_ref().unwrap();
    let (host_path, host_hash) = c.host.as_ref().unwrap();
    let text = format!(
        "mode = two_process\nwasmc = {}\nwasmc_sha256 = {}\nhost = {}\nhost_sha256 = {}\njail = {}\ncache = {}\nfirst_iterator_id = 1 # as in the mock\n\
         price.read_flat = 0\nprice.read_key = 1\nprice.read_value = 0\nprice.write_flat = 0\nprice.write_key = 1\nprice.write_value = 1\n\
         price.remove_flat = 0\nprice.remove_key = 1\nprice.scan = 11\nprice.next_flat = 0\nprice.next_key = 1\nprice.next_value = 1\nprice.end = 37\n\
         price.scan_first_key = 0\nprice.scan_first_value = 0\n",
        wasmc_path.display(),
        hex(wasmc_hash),
        host_path.display(),
        hex(host_hash),
        c.jail.display(),
        c.cache.display()
    );
    std::fs::write(&settings, text).unwrap();
    let socket = folder.0.join("socket");
    let live = c.cache.join("live");
    for time in 0..2 {
        let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_cw-launcher"))
            .arg("--two-process")
            .arg(&settings)
            .arg(&socket)
            .spawn()
            .unwrap();
        let mut client = (0..100)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(50));
                Client::connect(&socket).ok()
            })
            .unwrap();
        for call in calls
            .iter()
            .filter(|c| c.name.starts_with("cw20_base-750acce3"))
        {
            if time == 0 {
                client.store(&codes[&call.code], false).unwrap().unwrap();
            }
            let mut chain = call.chain();
            let mut d = call.differs(&client.run(&call.job(GAS), &mut chain).unwrap(), &chain);
            d.retain(|d| *d != "split");
            assert!(d.is_empty(), "{} {d:?}", call.name);
        }
        // Only this launcher's private copies are there.
        assert_eq!(std::fs::read_dir(&live).unwrap().count(), 1);
        program.kill().unwrap();
        program.wait().unwrap();
    }
    // Its processes end with it.
    std::thread::sleep(Duration::from_millis(300));
    let here = folder.0.to_str().unwrap().as_bytes().to_vec();
    let all = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|p| std::fs::read(p.ok()?.path().join("cmdline")).ok());
    assert_eq!(
        all.filter(|c| c.windows(here.len()).any(|w| w == here))
            .count(),
        0
    );
    let wrong = std::process::Command::new(env!("CARGO_BIN_EXE_cw-launcher"))
        .arg(folder.0.join("nothing"))
        .arg(&socket)
        .output()
        .unwrap();
    assert!(!wrong.status.success());
}
