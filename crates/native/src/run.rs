//! Runs checked native code. All unsafe code of the engine is in this file.

use rir::module::PAGE;
use rir::{Host, Program, Trap, Vm};
use rir_check::abi::*;
use std::any::Any;
use std::cell::Cell;
use std::io;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::ptr::null_mut;
use std::sync::{Arc, Once};

const HOST_PAGE: usize = 4096;
/// Room below the last return address, for signal handlers that other code installs without an
/// alternate stack.
const STACK_SLACK: usize = 1 << 16;
/// Exit code for a panic in the host. Not a trap.
const PANIC: u32 = 0xff;

/// A mapping that is released when dropped.
struct Map {
    ptr: *mut u8,
    len: usize,
}

// Plain memory. The types that use it control who may write.
unsafe impl Send for Map {}
unsafe impl Sync for Map {}

impl Map {
    /// Reserves address space that cannot be accessed yet.
    fn reserve(len: usize) -> io::Result<Map> {
        let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE;
        // SAFETY: a new anonymous mapping at an address the kernel chooses.
        let ptr = unsafe { libc::mmap(null_mut(), len, libc::PROT_NONE, flags, -1, 0) };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Map { ptr: ptr.cast(), len })
    }

    /// Changes the access rights of `len` bytes at `at`. Both are multiples of the page size.
    fn protect(&self, at: usize, len: usize, prot: i32) -> io::Result<()> {
        assert!(at <= self.len && len <= self.len - at);
        if len == 0 {
            return Ok(());
        }
        // SAFETY: the range is inside this mapping, which nothing else owns.
        match unsafe { libc::mprotect(self.ptr.add(at).cast(), len, prot) } {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly what `reserve` mapped.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

const RW: i32 = libc::PROT_READ | libc::PROT_WRITE;

fn page_up(n: usize) -> usize {
    n.next_multiple_of(HOST_PAGE)
}

/// Checked native code of a program. Can be shared by any number of instances.
pub struct NativeModule {
    prog: Arc<Program>,
    code: Map,
    size: usize,
    /// Offsets of functions and of memory accesses, from the checker.
    entries: Vec<u32>,
    sites: Vec<u32>,
}

impl NativeModule {
    /// Compiles and checks a program. If this fails, run the program in the interpreter.
    pub fn new(prog: Arc<Program>) -> Result<Self, String> {
        let code = crate::compile(&prog)?;
        Self::from_code(prog, &code)
    }

    /// Checks code from any source, and makes it executable only if the checker accepts it.
    pub fn from_code(prog: Arc<Program>, bytes: &[u8]) -> Result<Self, String> {
        let features = [
            ("bmi1", is_x86_feature_detected!("bmi1")),
            ("bmi2", is_x86_feature_detected!("bmi2")),
            ("lzcnt", is_x86_feature_detected!("lzcnt")),
            ("popcnt", is_x86_feature_detected!("popcnt")),
        ];
        if let Some((name, _)) = features.iter().find(|f| !f.1) {
            return Err(format!("the processor lacks {name}"));
        }
        let io = |e: io::Error| e.to_string();
        let code = Map::reserve(page_up(bytes.len().max(1))).map_err(io)?;
        code.protect(0, code.len, RW).map_err(io)?;
        // SAFETY: the mapping is writable, large enough and not shared yet.
        let mapped = unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), code.ptr, bytes.len());
            std::slice::from_raw_parts(code.ptr, bytes.len())
        };
        // The checker reads the bytes that will run. They cannot change afterwards.
        let checked = rir_check::check(&prog, mapped)?;
        code.protect(0, code.len, libc::PROT_READ | libc::PROT_EXEC).map_err(io)?;
        install_handler();
        Ok(NativeModule { prog, size: bytes.len(), code, entries: checked.entries, sites: checked.sites })
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.prog
    }

    /// Bytes of machine code and tables.
    pub fn code_size(&self) -> usize {
        self.size
    }
}

/// What the service routine and the fault handler need while guest code runs.
struct Activation {
    vm: *mut NativeInstance,
    host: *mut (dyn Host + 'static),
    module: *const NativeModule,
    panic: Option<Box<dyn Any + Send>>,
}

thread_local! {
    /// The innermost activation on this thread. Read by the fault handler.
    static CURRENT: Cell<*const Activation> = const { Cell::new(null_mut()) };
    static HAS_SIGNAL_STACK: Cell<bool> = const { Cell::new(false) };
}

/// A contract instance that runs native code.
pub struct NativeInstance {
    module: Arc<NativeModule>,
    region: Map,
    /// Start of linear memory.
    base: *mut u8,
    /// Offset of `base` in the region.
    base_offset: usize,
    slots: *mut u64,
    /// Stack pointer without any guest frame.
    stack_top: usize,
    pages: usize,
    /// First cell not used by an active frame. Only meaningful between guest runs.
    top: usize,
    gas: u64,
}

// The pointers refer to `region`, which the instance owns.
unsafe impl Send for NativeInstance {}

impl NativeInstance {
    /// Creates an instance. Errors come from the operating system and say nothing about the contract.
    pub fn new(module: Arc<NativeModule>, gas: u64) -> io::Result<Self> {
        let prog = module.prog.clone();
        let m = prog.module();
        let limits = prog.limits();
        // One return address per frame. An inaccessible page separates the parts.
        let stack = page_up(limits.call_depth as usize * 8 + 8 + STACK_SLACK);
        let slots = page_up(limits.stack_cells as usize * 8);
        let context = page_up(CONTEXT as usize + 8 * m.globals.len());
        let stack_at = HOST_PAGE;
        let slots_at = stack_at + stack + HOST_PAGE;
        let context_at = slots_at + slots + HOST_PAGE;
        let base_offset = context_at + context;
        let region = Map::reserve(base_offset + REACH as usize)?;
        region.protect(stack_at, stack, RW)?;
        region.protect(slots_at, slots, RW)?;
        region.protect(context_at, context, RW)?;
        let at = |offset: usize| region.ptr.wrapping_add(offset);
        let (base, slot_start, stack_top) = (at(base_offset), at(slots_at).cast::<u64>(), at(stack_at + stack));
        let mut vm = NativeInstance {
            module,
            base,
            base_offset,
            slots: slot_start,
            stack_top: stack_top as usize,
            pages: 0,
            top: 0,
            gas,
            region,
        };
        vm.set_pages(m.min_pages as usize)?;
        vm.set(RSP_LIMIT, vm.stack_top as u64 - 8 * limits.call_depth as u64);
        vm.set(SLOTS_END, slot_start as u64 + 8 * limits.stack_cells as u64);
        vm.set(EXIT, rir_native_exit as *const () as u64);
        vm.set(SERVICE, rir_native_service as *const () as u64);
        vm.set(GUEST_RSP, vm.stack_top as u64);
        vm.set(HOST_RSP, 0);
        vm.set(ACTIVATION, 0);
        for (k, v) in m.globals.iter().enumerate() {
            vm.set(global(k, m.globals.len()).map_err(io::Error::other)?, *v);
        }
        for d in &m.data {
            let o = d.offset as usize;
            vm.memory_mut()[o..o + d.bytes.len()].copy_from_slice(&d.bytes);
        }
        Ok(vm)
    }

    /// A cell of the context.
    fn cell(&self, offset: i32) -> *mut u64 {
        self.base.wrapping_offset(offset as isize).cast()
    }

    fn get(&self, offset: i32) -> u64 {
        // SAFETY: context cells are always mapped, aligned and initialized.
        unsafe { self.cell(offset).read() }
    }

    fn set(&mut self, offset: i32, v: u64) {
        // SAFETY: as for `get`.
        unsafe { self.cell(offset).write(v) }
    }

    fn set_pages(&mut self, pages: usize) -> io::Result<()> {
        let page = PAGE as usize;
        self.region.protect(self.base_offset + self.pages * page, (pages - self.pages) * page, RW)?;
        self.pages = pages;
        self.set(MEM_PAGES, pages as u64);
        Ok(())
    }

    fn slot_range(&self, at: usize, len: usize) -> *mut [u64] {
        assert!(at + len <= self.module.prog.limits().stack_cells as usize);
        std::ptr::slice_from_raw_parts_mut(self.slots.wrapping_add(at), len)
    }

    fn run(&mut self, host: &mut dyn Host, func: u32, args: &[u64]) -> Result<Vec<u64>, Trap> {
        let module = self.module.clone();
        let f = module.prog.funcs()[func as usize];
        assert_eq!(args.len(), f.params as usize, "argument count");
        let (top, limits) = (self.top, module.prog.limits());
        if top + args.len() > limits.stack_cells as usize {
            let depth = (self.stack_top as u64 - self.get(GUEST_RSP)) / 8;
            return Err(if depth >= limits.call_depth as u64 { Trap::CallDepth } else { Trap::SlotStack });
        }
        // SAFETY: slots are mapped and initialized, and no guest code runs now.
        unsafe { (*self.slot_range(top, args.len())).copy_from_slice(args) };
        ensure_signal_stack();

        let vm: *mut NativeInstance = self;
        let host: *mut (dyn Host + '_) = host;
        let mut activation = Activation {
            vm,
            // SAFETY: only the lifetime changes. The pointer is used only until `enter` returns.
            host: unsafe { std::mem::transmute::<*mut (dyn Host + '_), *mut (dyn Host + 'static)>(host) },
            module: &*module,
            panic: None,
        };
        // From here to the end of `enter`, `self` is reached only through `vm`.
        let current: *mut Activation = &mut activation;
        let outer = CURRENT.replace(current);
        // SAFETY: the checker accepted the code, the entry comes from the checker, the frame lies in
        // the slot stack or fails the check at entry, and the context is set up as the ABI says.
        // `enter` restores every register and the stack that this function depends on.
        let (code, gas) = unsafe {
            let outer_cell = (*vm).get(ACTIVATION);
            (*vm).set(ACTIVATION, current as u64);
            let mut gas = (*vm).gas;
            let entry = module.code.ptr.add(module.entries[func as usize] as usize);
            let code = rir_native_enter((*vm).base, entry, (*vm).slots.wrapping_add(top), &mut gas);
            (*vm).set(ACTIVATION, outer_cell);
            (code, gas)
        };
        CURRENT.set(outer);
        self.top = top;
        self.gas = gas;
        if let Some(p) = activation.panic.take() {
            resume_unwind(p);
        }
        if code != 0 {
            return Err(trap(code));
        }
        // SAFETY: as above.
        Ok(unsafe { (*self.slot_range(top, f.results as usize)).to_vec() })
    }

    /// Bounds of a bulk operation. Zero-length operations are checked too.
    fn range(&self, start: u32, len: u32) -> Result<std::ops::Range<usize>, Trap> {
        let end = start as usize + len as usize;
        if end > self.memory().len() {
            return Err(Trap::MemoryOutOfBounds);
        }
        Ok(start as usize..end)
    }

    /// Runs the service that guest code asked for.
    fn service(&mut self, host: &mut dyn Host, word: u32, cells: u32, regs: &mut Saved) -> Result<(), Trap> {
        let prog = self.module.prog.clone();
        let operand = word >> 8;
        let (a, b, c) = (operand as usize & 15, operand as usize >> 4 & 15, operand as usize >> 8 & 15);
        let guest = &mut regs.guest;
        match word & 0xff {
            HOST => {
                let import = &prog.module().imports[operand as usize];
                // Registers past the declared parameters are hidden from the host.
                let args = std::array::from_fn(|k| if k < import.params as usize { guest[k] } else { 0 });
                let frame = (regs.frame - self.slots as u64) / 8;
                self.top = frame as usize + cells as usize;
                let v = host.call(self, operand, args)?;
                guest[0] = if import.results == 1 { v } else { 0 };
            }
            GROW => {
                let delta = guest[b] as u32 as usize;
                let old = self.pages;
                if old + delta > prog.module().max_pages as usize {
                    guest[a] = u32::MAX as u64;
                    return Ok(());
                }
                self.charge(delta as u64 * prog.costs().per_grown_page)?;
                // Not a result of the contract, so it must not look like one.
                self.set_pages(old + delta).expect("the operating system refused memory");
                guest[a] = old as u64;
            }
            kind => {
                let len = guest[c] as u32;
                self.charge((len as u64).div_ceil(64) * prog.costs().per_bulk_chunk)?;
                let dst = self.range(guest[a] as u32, len)?;
                if kind == COPY {
                    let src = self.range(guest[b] as u32, len)?;
                    self.memory_mut().copy_within(src, dst.start);
                } else {
                    let v = guest[b] as u8;
                    self.memory_mut()[dst].fill(v);
                }
            }
        }
        Ok(())
    }
}

impl Vm for NativeInstance {
    fn program(&self) -> &Arc<Program> {
        &self.module.prog
    }

    fn memory(&self) -> &[u8] {
        // SAFETY: these pages are mapped, and guest code cannot run while the slice is borrowed.
        unsafe { std::slice::from_raw_parts(self.base, self.pages * PAGE as usize) }
    }

    fn memory_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and the borrow is unique.
        unsafe { std::slice::from_raw_parts_mut(self.base, self.pages * PAGE as usize) }
    }

    fn globals(&self) -> &[u64] {
        let n = self.module.prog.module().globals.len();
        let first = -CONTEXT - 8 * n as i32;
        // SAFETY: `new` mapped and wrote these cells, and guest code cannot run during the borrow.
        unsafe { std::slice::from_raw_parts(self.cell(first), n) }
    }

    fn gas(&self) -> u64 {
        self.gas
    }

    fn set_gas(&mut self, gas: u64) {
        self.gas = gas;
    }

    fn call(&mut self, host: &mut dyn Host, func: u32, args: &[u64]) -> Result<Vec<u64>, Trap> {
        self.run(host, func, args)
    }
}

fn trap(code: u32) -> Trap {
    use Trap::*;
    [
        OutOfGas, CallDepth, SlotStack, MemoryOutOfBounds, DivisionByZero, IntegerOverflow, Unreachable,
        TableOutOfBounds, NullFunction, TypeMismatch, InvalidConversion, InvalidHandle, HostFailed,
    ]
    .into_iter()
    .find(|t| *t as u32 == code)
    .expect("only known codes leave native code")
}

/// Guest registers during a service call, in the order in which `rir_native_service` stores them.
#[repr(C)]
struct Saved {
    guest: [u64; 10],
    frame: u64,
    gas: u64,
}

/// Called by `rir_native_service` on the host's stack. Returns 0 or an exit code.
///
/// # Safety
/// Only for that routine. `base` is the memory base of an instance that is running guest code.
unsafe extern "C" fn serve(base: *mut u8, word: u32, cells: u32, regs: *mut Saved) -> u32 {
    // SAFETY: `run` stored the activation and waits for guest code to end. Guest code waits for this
    // function, so nothing else uses the instance or the host now.
    let (activation, regs) = unsafe {
        let a = base.offset(ACTIVATION as isize).cast::<*mut Activation>().read();
        (a, &mut *regs)
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        let (vm, host) = unsafe { (&mut *(*activation).vm, &mut *(*activation).host) };
        vm.gas = regs.gas;
        let r = vm.service(host, word, cells, regs);
        regs.gas = vm.gas;
        r
    }));
    match r {
        Ok(Ok(())) => 0,
        Ok(Err(t)) => t as u32,
        Err(p) => {
            // A panic must not unwind through guest code. `run` continues it.
            unsafe { (*activation).panic = Some(p) };
            PANIC
        }
    }
}

extern "C" {
    /// Runs guest code at `entry` on the instance's control stack. Returns 0 or a trap code.
    fn rir_native_enter(base: *mut u8, entry: *const u8, frame: *mut u64, gas: *mut u64) -> u32;
    fn rir_native_exit();
    fn rir_native_service();
}

// rir_native_enter keeps on the host's stack: the registers it must preserve, the gas pointer, and
// the outer values of HOST_RSP and GUEST_RSP, because runs can nest. rir_native_exit undoes this
// from any place in guest code, with the exit code in ecx.
//
// rir_native_service saves the guest registers in a `Saved`, calls `serve` on the host's stack and
// returns to the guest. The return address moves to the host's stack, so that the control stack
// holds exactly one address per active frame.
std::arch::global_asm!(
    ".text",
    ".p2align 4",
    ".globl rir_native_enter",
    ".hidden rir_native_enter",
    "rir_native_enter:",
    "push rbp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "push rcx",
    "push qword ptr [rdi + {host_rsp}]",
    "push qword ptr [rdi + {guest_rsp}]",
    "mov r15, rdi",
    "mov r13, rdx",
    "mov r14, [rcx]",
    "mov rcx, rsi",
    "mov [r15 + {host_rsp}], rsp",
    "mov rsp, [r15 + {guest_rsp}]",
    "xor eax, eax",
    "xor edx, edx",
    "xor esi, esi",
    "xor edi, edi",
    "xor ebx, ebx",
    "xor ebp, ebp",
    "xor r8d, r8d",
    "xor r9d, r9d",
    "xor r10d, r10d",
    "xor r11d, r11d",
    "xor r12d, r12d",
    "call rcx",
    "xor ecx, ecx",
    ".globl rir_native_exit",
    ".hidden rir_native_exit",
    "rir_native_exit:",
    "mov rsp, [r15 + {host_rsp}]",
    "pop qword ptr [r15 + {guest_rsp}]",
    "pop qword ptr [r15 + {host_rsp}]",
    "pop rdx",
    "mov [rdx], r14",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "mov eax, ecx",
    "ret",
    ".p2align 4",
    ".globl rir_native_service",
    ".hidden rir_native_service",
    "rir_native_service:",
    "pop qword ptr [r15 + {ret}]",
    "mov [r15 + {guest_rsp}], rsp",
    "mov rsp, [r15 + {host_rsp}]",
    "push qword ptr [r15 + {ret}]",
    "sub rsp, 104",
    "mov [rsp], rax",
    "mov [rsp + 8], rsi",
    "mov [rsp + 16], rdi",
    "mov [rsp + 24], rbx",
    "mov [rsp + 32], rbp",
    "mov [rsp + 40], r8",
    "mov [rsp + 48], r9",
    "mov [rsp + 56], r10",
    "mov [rsp + 64], r11",
    "mov [rsp + 72], r12",
    "mov [rsp + 80], r13",
    "mov [rsp + 88], r14",
    "mov rdi, r15",
    "mov esi, ecx",
    "mov rcx, rsp",
    "call {serve}",
    "mov ecx, eax",
    "mov r14, [rsp + 88]",
    "test ecx, ecx",
    "jnz rir_native_exit",
    "mov rax, [rsp]",
    "mov rsi, [rsp + 8]",
    "mov rdi, [rsp + 16]",
    "mov rbx, [rsp + 24]",
    "mov rbp, [rsp + 32]",
    "mov r8, [rsp + 40]",
    "mov r9, [rsp + 48]",
    "mov r10, [rsp + 56]",
    "mov r11, [rsp + 64]",
    "mov r12, [rsp + 72]",
    "add rsp, 104",
    "pop qword ptr [r15 + {ret}]",
    "mov rsp, [r15 + {guest_rsp}]",
    "push qword ptr [r15 + {ret}]",
    "ret",
    host_rsp = const HOST_RSP,
    guest_rsp = const GUEST_RSP,
    ret = const RETURN,
    serve = sym serve,
);

/// Gives this thread an alternate signal stack, if it has none that is large enough. The guest's
/// control stack is too small for a signal handler.
fn ensure_signal_stack() {
    if HAS_SIGNAL_STACK.get() {
        return;
    }
    // SAFETY: plain system calls. A new stack is never freed, so it stays valid for the thread.
    unsafe {
        let need = (libc::getauxval(libc::AT_MINSIGSTKSZ) as usize).max(libc::MINSIGSTKSZ) + (8 << 10);
        let mut old: libc::stack_t = std::mem::zeroed();
        assert_eq!(libc::sigaltstack(null_mut(), &mut old), 0);
        if old.ss_flags & libc::SS_DISABLE != 0 || old.ss_size < need {
            let stack = Map::reserve(need.next_multiple_of(HOST_PAGE) + HOST_PAGE).expect("signal stack");
            stack.protect(HOST_PAGE, stack.len - HOST_PAGE, RW).expect("signal stack");
            let new = libc::stack_t {
                ss_sp: stack.ptr.add(HOST_PAGE).cast(),
                ss_flags: 0,
                ss_size: stack.len - HOST_PAGE,
            };
            assert_eq!(libc::sigaltstack(&new, null_mut()), 0);
            std::mem::forget(stack);
        }
    }
    HAS_SIGNAL_STACK.set(true);
}

static mut PREVIOUS: [Option<libc::sigaction>; 2] = [None; 2];
static INSTALL: Once = Once::new();
const SIGNALS: [i32; 2] = [libc::SIGSEGV, libc::SIGBUS];

fn install_handler() {
    // SAFETY: runs once, before any guest code. `PREVIOUS` is written before the new handler can be
    // reached through a fault in guest code.
    INSTALL.call_once(|| unsafe {
        for (k, s) in SIGNALS.into_iter().enumerate() {
            let mut old: libc::sigaction = std::mem::zeroed();
            assert_eq!(libc::sigaction(s, null_mut(), &mut old), 0);
            PREVIOUS[k] = Some(old);
            let mut new: libc::sigaction = std::mem::zeroed();
            new.sa_sigaction = on_fault as *const () as usize;
            new.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&mut new.sa_mask);
            assert_eq!(libc::sigaction(s, &new, null_mut()), 0);
        }
    });
}

/// Turns a fault of a known memory access into a trap. Passes on every other fault.
unsafe extern "C" fn on_fault(signal: i32, info: *mut libc::siginfo_t, context: *mut libc::c_void) {
    // SAFETY: the kernel passes valid pointers. If there is an activation, `run` is waiting on this
    // thread and keeps it, the module and the instance alive. Nothing here allocates or locks.
    unsafe {
        let registers = &mut (*context.cast::<libc::ucontext_t>()).uc_mcontext.gregs;
        let activation = CURRENT.get();
        if !activation.is_null() {
            let module = &*(*activation).module;
            let base = (*(*activation).vm).base as usize;
            let rip = registers[libc::REG_RIP as usize] as usize;
            let fault = (*info).si_addr() as usize;
            let start = module.code.ptr as usize;
            let known = (start..start + module.size).contains(&rip)
                && module.sites.binary_search(&((rip - start) as u32)).is_ok();
            if known && (base..base + REACH as usize).contains(&fault) {
                registers[libc::REG_RIP as usize] = (start + Trap::MemoryOutOfBounds as usize * STUB_SIZE) as i64;
                return;
            }
        }
        let k = SIGNALS.iter().position(|s| *s == signal).unwrap();
        match (*std::ptr::addr_of!(PREVIOUS))[k] {
            Some(old) if old.sa_sigaction != libc::SIG_DFL && old.sa_sigaction != libc::SIG_IGN => {
                if old.sa_flags & libc::SA_SIGINFO != 0 {
                    let f: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) =
                        std::mem::transmute(old.sa_sigaction);
                    f(signal, info, context);
                } else {
                    let f: extern "C" fn(i32) = std::mem::transmute(old.sa_sigaction);
                    f(signal);
                }
            }
            _ => {
                // Without a handler, the fault repeats and ends the process.
                libc::signal(signal, libc::SIG_DFL);
            }
        }
    }
}
