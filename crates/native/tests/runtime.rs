//! The runtime around native code: nesting, panics, threads and faults that are not the guest's.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use rir::*;
use rir_native::*;
use std::sync::Arc;

fn module(text: &str) -> Arc<NativeModule> {
    let m = translate(&wat::parse_str(text).unwrap(), &Limits::default()).unwrap();
    let p = validate(m, &Limits::default(), &CostTable::default()).unwrap();
    Arc::new(NativeModule::new(Arc::new(p)).unwrap())
}

fn export(vm: &NativeInstance, name: &str) -> u32 {
    vm.program().module().export(name).unwrap()
}

const CALLS_HOST: &str = r#"(module (import "env" "h" (func $h (param i32) (result i32))) (memory 1)
    (func (export "f") (param i32) (result i32) (i32.add (i32.const 1) (call $h (local.get 0))))
    (func (export "bad") (param i32) (result i32) (i32.load (i32.add (i32.const 65533) (local.get 0)))))"#;

/// Calls back into the guest until a depth, then panics or makes the guest fault.
struct Nest {
    depth: u64,
    panics: bool,
}

impl Host for Nest {
    fn call(&mut self, vm: &mut dyn Vm, _: u32, args: [u64; 6]) -> Result<u64, Trap> {
        let bad = vm.program().module().export("bad").unwrap();
        if args[0] < self.depth {
            let r = vm.call(self, 0, &[args[0] + 1])?;
            // A fault in a nested run must leave this run intact.
            assert_eq!(vm.call(self, bad, &[0]), Err(Trap::MemoryOutOfBounds));
            return Ok(r[0]);
        }
        assert!(!self.panics, "host failure");
        Ok(100)
    }
}

#[test]
fn nested_runs_and_faults() {
    let mut vm = NativeInstance::new(module(CALLS_HOST), u64::MAX).unwrap();
    let f = export(&vm, "f");
    assert_eq!(vm.program().module().exports[0].1, 0, "Nest calls function 0");
    for depth in [0, 1, 50] {
        assert_eq!(vm.call(&mut Nest { depth, panics: false }, f, &[0]), Ok(vec![101 + depth]));
    }
}

#[test]
fn a_host_panic_passes_through_and_leaves_the_instance_usable() {
    let mut vm = NativeInstance::new(module(CALLS_HOST), u64::MAX).unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        vm.call(&mut Nest { depth: 3, panics: true }, 0, &[0])
    }));
    let message = *r.unwrap_err().downcast::<&str>().unwrap();
    assert!(message.contains("host failure"));
    assert_eq!(vm.call(&mut Nest { depth: 2, panics: false }, 0, &[0]), Ok(vec![103]));
}

#[test]
fn instances_run_on_many_threads() {
    let m = module(CALLS_HOST);
    std::thread::scope(|s| {
        for t in 0..8 {
            let m = m.clone();
            s.spawn(move || {
                for k in 0..200 {
                    let mut vm = NativeInstance::new(m.clone(), u64::MAX).unwrap();
                    assert_eq!(vm.call(&mut Nest { depth: t, panics: false }, 0, &[0]), Ok(vec![101 + t]));
                    let bad = export(&vm, "bad");
                    let r = vm.call(&mut NoHost, bad, &[k % 2]);
                    assert_eq!(r, Err(Trap::MemoryOutOfBounds));
                }
            });
        }
    });
}

/// Threads made outside of Rust have no alternate signal stack.
#[test]
fn a_thread_without_a_signal_stack() {
    let m = module(CALLS_HOST);
    std::thread::spawn(move || {
        let off = libc::stack_t { ss_sp: std::ptr::null_mut(), ss_flags: libc::SS_DISABLE, ss_size: 0 };
        // SAFETY: only this thread is affected, and it does not overflow its stack.
        assert_eq!(unsafe { libc::sigaltstack(&off, std::ptr::null_mut()) }, 0);
        let mut vm = NativeInstance::new(m, u64::MAX).unwrap();
        let bad = export(&vm, "bad");
        assert_eq!(vm.call(&mut NoHost, bad, &[0]), Err(Trap::MemoryOutOfBounds));
    })
    .join()
    .unwrap();
}

struct Crash;

impl Host for Crash {
    fn call(&mut self, _: &mut dyn Vm, _: u32, _: [u64; 6]) -> Result<u64, Trap> {
        // SAFETY: deliberately not. The process is meant to die here.
        Ok(unsafe { std::ptr::read_volatile(8 as *const u64) })
    }
}

/// A fault in the host is a bug of the node and must never become a contract result.
#[test]
fn a_fault_in_the_host_is_not_a_trap() {
    if std::env::var_os("CRASH").is_some() {
        let mut vm = NativeInstance::new(module(CALLS_HOST), u64::MAX).unwrap();
        println!("result: {:?}", vm.call(&mut Crash, 0, &[0]));
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_fault_in_the_host_is_not_a_trap", "--nocapture"])
        .env("CRASH", "1")
        .output()
        .unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(child.status.signal(), Some(libc::SIGSEGV), "{}", String::from_utf8_lossy(&child.stdout));
    assert!(!String::from_utf8_lossy(&child.stdout).contains("result:"));
}

#[test]
fn memory_grows_in_place_and_new_pages_are_zero() {
    let m = module(
        r#"(module (memory 1 3)
        (func (export "grow") (param i32) (result i32) (memory.grow (local.get 0)))
        (func (export "load") (param i32) (result i32) (i32.load (local.get 0))))"#,
    );
    let mut vm = NativeInstance::new(m, 1 << 20).unwrap();
    let (grow, load) = (export(&vm, "grow"), export(&vm, "load"));
    let mut call = |f, x: u64| vm.call(&mut NoHost, f, &[x]);
    assert_eq!(call(load, 65536), Err(Trap::MemoryOutOfBounds));
    assert_eq!(call(grow, 1), Ok(vec![1]));
    assert_eq!(call(load, 65536), Ok(vec![0]));
    assert_eq!(call(load, 131069), Err(Trap::MemoryOutOfBounds));
    assert_eq!(call(grow, 2), Ok(vec![0xffff_ffff]));
    assert_eq!(call(grow, 1), Ok(vec![2]));
    assert_eq!(call(load, 196604), Ok(vec![0]));
    assert_eq!(call(load, 0xffff_ffff), Err(Trap::MemoryOutOfBounds));
    assert_eq!(vm.memory().len(), 3 << 16);
}

/// The longest templates, with every operand large: call.ind, and the entry of a function with the
/// most cells that are zeroed without a loop, at a cost that needs 64 bits.
#[test]
fn the_longest_templates_stay_in_their_bounds() {
    use rir::module::*;
    let op = |op, imm| Inst::new(op, 0, 9, 0, imm);
    let types: Vec<Type> = (0..300).map(|tag| Type { params: 0, results: 0, tag }).collect();
    let main = Func { ty: 0, slots: 600, outs: 0, blocks: vec![1, 1] };
    let wide = Func { ty: 299, slots: 32, outs: 0, blocks: vec![1] };
    let ret = Inst::new(Op::Ret, 0, 0, 0, 0);
    let m = Module {
        min_pages: 0,
        max_pages: 0,
        types,
        imports: vec![],
        globals: vec![],
        funcs: vec![main, wide],
        code: vec![op(Op::CallInd, 299), ret, ret],
        jump_tables: vec![],
        table: vec![1; 200],
        exports: vec![],
        data: vec![],
    };
    let costs = CostTable { call: 1 << 40, ..Default::default() };
    let p = Arc::new(validate(m, &Limits::default(), &costs).unwrap());
    let native = Arc::new(NativeModule::new(p.clone()).unwrap());
    let mut vm = NativeInstance::new(native, u64::MAX).unwrap();
    let mut slow = Instance::new_reference(p, u64::MAX);
    assert_eq!(vm.call(&mut NoHost, 0, &[]), slow.call(&mut NoHost, 0, &[]));
    assert_eq!(vm.gas(), slow.gas);
    assert!(u64::MAX - vm.gas() > 3 << 40);
}
