//! Machine code at run time. Cranelift turns its intermediate form into
//! instructions; this module puts them in memory, calls them, and gets back
//! out when they trap. WebAssembly, hot JavaScript and shaders build on it.
pub mod fast;
pub mod hot;
pub mod wasm;
pub mod wasm_api;
pub mod wasm_ops;

pub use cranelift_codegen;
use cranelift_codegen::binemit::Reloc;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::{self, LibCall};
use cranelift_codegen::isa::{OwnedTargetIsa, TargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::{Context, RelocTarget};
pub use cranelift_frontend;
use cranelift_frontend::FunctionBuilderContext;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};

// ---- memory for code ----
const CHUNK: usize = 256 << 10;
fn page() -> usize {
    static P: AtomicUsize = AtomicUsize::new(0);
    let p = P.load(Relaxed);
    if p != 0 {
        return p;
    }
    let p = os::page();
    P.store(p, Relaxed);
    p
}
/// Address space from the operating system. What is reserved cannot be touched
/// until `open` makes it readable and writable; new memory is zero.
#[cfg(unix)]
mod os {
    use libc::*;
    pub fn page() -> usize {
        unsafe { sysconf(_SC_PAGESIZE) as usize }
    }
    pub unsafe fn reserve(n: usize) -> *mut u8 {
        let p = mmap(std::ptr::null_mut(), n, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
        if p == MAP_FAILED {
            return std::ptr::null_mut();
        }
        p.cast()
    }
    pub unsafe fn open(p: *mut u8, n: usize) -> bool {
        mprotect(p.cast(), n, PROT_READ | PROT_WRITE) == 0
    }
    /// Turns writable memory into executable memory.
    pub unsafe fn seal(p: *mut u8, n: usize) -> bool {
        mprotect(p.cast(), n, PROT_READ | PROT_EXEC) == 0
    }
    pub unsafe fn free(p: *mut u8, n: usize) {
        munmap(p.cast(), n);
    }
}
#[cfg(windows)]
mod os {
    use windows_sys::Win32::System::{Diagnostics::Debug::*, Memory::*, SystemInformation::*, Threading::*};
    pub fn page() -> usize {
        unsafe {
            let mut i = std::mem::zeroed();
            GetSystemInfo(&mut i);
            i.dwPageSize as usize
        }
    }
    pub unsafe fn reserve(n: usize) -> *mut u8 {
        VirtualAlloc(std::ptr::null(), n, MEM_RESERVE, PAGE_NOACCESS).cast()
    }
    pub unsafe fn open(p: *mut u8, n: usize) -> bool {
        // Pages that are in use already keep what they hold.
        !VirtualAlloc(p.cast(), n, MEM_COMMIT, PAGE_READWRITE).is_null()
    }
    pub unsafe fn seal(p: *mut u8, n: usize) -> bool {
        let mut old = 0;
        VirtualProtect(p.cast(), n, PAGE_EXECUTE_READ, &mut old) != 0
            && FlushInstructionCache(GetCurrentProcess(), p.cast(), n) != 0
    }
    pub unsafe fn free(p: *mut u8, _: usize) {
        VirtualFree(p.cast(), 0, MEM_RELEASE);
    }
}
struct Chunk {
    at: *mut u8,
    used: usize,
    len: usize,
}
impl Drop for Chunk {
    fn drop(&mut self) {
        unsafe { os::free(self.at, self.len) };
    }
}
/// Memory that is either writable or executable, never both. It is freed when
/// the last user of a piece of code is gone.
#[derive(Default)]
pub struct CodeMem(RefCell<Vec<Chunk>>);
impl CodeMem {
    /// Copies code in and lets `fix` patch it at its final address.
    fn put(&self, code: &[u8], fix: impl FnOnce(&mut [u8], usize) -> Option<()>) -> Option<*const u8> {
        let mut v = self.0.borrow_mut();
        let n = code.len() + 15 & !15;
        if v.last().is_none_or(|c| c.used + n > c.len) {
            let len = (n + page() - 1 & !(page() - 1)).max(CHUNK);
            let at = unsafe { os::reserve(len) };
            if at.is_null() {
                return None;
            }
            v.push(Chunk { at, used: 0, len });
        }
        let c = v.last_mut()?;
        let (a, b) = (c.used & !(page() - 1), c.used + n + page() - 1 & !(page() - 1));
        unsafe {
            let p = c.at.add(a);
            if !os::open(p, b - a) {
                return None;
            }
            let at = c.at.add(c.used);
            let s = std::slice::from_raw_parts_mut(at, code.len());
            s.copy_from_slice(code);
            let ok = fix(s, at as usize);
            if !os::seal(p, b - a) {
                return None;
            }
            ok?;
            #[cfg(target_arch = "aarch64")]
            flush(at as usize, code.len());
            c.used += n;
            Some(at)
        }
    }
}
/// Other processors may hold old instructions of the same addresses.
#[cfg(all(target_arch = "aarch64", target_vendor = "apple"))]
fn flush(at: usize, n: usize) {
    extern "C" {
        fn sys_icache_invalidate(start: *mut std::ffi::c_void, len: usize);
    }
    unsafe { sys_icache_invalidate(at as *mut _, n) }
}
#[cfg(all(target_arch = "aarch64", not(target_vendor = "apple")))]
fn flush(at: usize, n: usize) {
    unsafe {
        for p in (at & !63..at + n).step_by(64) {
            std::arch::asm!("dc cvau, {}", in(reg) p);
        }
        std::arch::asm!("dsb ish");
        for p in (at & !63..at + n).step_by(64) {
            std::arch::asm!("ic ivau, {}", in(reg) p);
        }
        std::arch::asm!("dsb ish", "isb");
    }
}

// ---- the compiler ----
thread_local! { static ISA: RefCell<Option<Option<OwnedTargetIsa>>> = const { RefCell::new(None) }; }
/// The processor this runs on, or None where no code can be made for it.
pub fn isa() -> Option<OwnedTargetIsa> {
    ISA.with(|i| {
        i.borrow_mut()
            .get_or_insert_with(|| {
                if !cfg!(any(all(target_pointer_width = "64", unix), all(target_arch = "x86_64", windows))) {
                    return None;
                }
                let mut b = settings::builder();
                b.set("opt_level", "speed").ok()?;
                b.set("preserve_frame_pointers", "true").ok()?;
                b.set("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" }).ok()?;
                b.set("enable_heap_access_spectre_mitigation", "false").ok()?;
                b.set("enable_table_access_spectre_mitigation", "false").ok()?;
                // Big frames touch each page of the stack in turn. Otherwise
                // they could step over the guard page of a small stack, and on
                // Windows the stack only grows one page at a time.
                b.set("enable_probestack", "true").ok()?;
                b.set("probestack_strategy", "inline").ok()?;
                cranelift_native::builder().ok()?.finish(settings::Flags::new(b)).ok()
            })
            .clone()
    })
}
/// Compiles functions one after the other, reusing its buffers.
pub struct Jit {
    pub isa: OwnedTargetIsa,
    pub ctx: Context,
    pub fctx: FunctionBuilderContext,
    pub mem: Rc<CodeMem>,
}
impl Jit {
    pub fn new() -> Option<Jit> {
        Some(Jit { isa: isa()?, ctx: Context::new(), fctx: FunctionBuilderContext::new(), mem: Default::default() })
    }
    /// Compiles the function in `self.ctx.func`.
    pub fn finish(&mut self) -> Result<*const u8, String> {
        let r = make(&mut self.ctx, &*self.isa);
        self.ctx.clear();
        r?.place(&self.mem)
    }
    /// Compiles the function in `self.ctx.func` on another thread.
    pub fn later(&mut self) -> Job {
        let func = std::mem::replace(&mut self.ctx.func, ir::Function::new());
        self.ctx.clear();
        let job = Job::default();
        let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        q.jobs.push_back((func, self.isa.clone(), job.clone()));
        if !q.running {
            let b = std::thread::Builder::new().name("compiler".into()).stack_size(2 << 20);
            q.running = b.spawn(work).is_ok();
        }
        drop(q);
        WAKE.notify_one();
        job
    }
}
/// Machine code that has no address yet.
pub struct Made {
    code: Vec<u8>,
    /// Where which addresses go.
    fix: Vec<(usize, i64)>,
}
impl Made {
    pub fn place(self, mem: &CodeMem) -> Result<*const u8, String> {
        let fix = |s: &mut [u8], _| {
            for (i, v) in self.fix {
                s[i..i + 8].copy_from_slice(&v.to_le_bytes());
            }
            Some(())
        };
        mem.put(&self.code, fix).ok_or_else(|| "no memory for code".to_string())
    }
}
fn make(ctx: &mut Context, isa: &dyn TargetIsa) -> Result<Made, String> {
    #[cfg(debug_assertions)]
    ctx.set_disasm(std::env::var_os("JS_JIT_SHOW").is_some());
    let c = ctx.compile(isa, &mut ControlPlane::default()).map_err(|e| format!("{:?}", e.inner))?;
    #[cfg(debug_assertions)]
    if let Some(t) = &c.vcode {
        eprintln!("{t}");
    }
    let mut fix = vec![];
    for r in c.buffer.relocs() {
        let f = match (&r.target, r.kind) {
            (RelocTarget::ExternalName(ir::ExternalName::LibCall(l)), Reloc::Abs8) => libcall(*l),
            _ => None,
        };
        fix.push((r.offset as usize, f.ok_or("unknown address")? as i64 + r.addend));
    }
    Ok(Made { code: c.code_buffer().to_vec(), fix })
}

// ---- compiling on the side ----
/// The place for a result; dropping it does not stop the work.
#[derive(Clone, Default)]
pub struct Job(Arc<Mutex<Option<Result<Made, String>>>>);
impl Job {
    pub fn take(&self) -> Option<Result<Made, String>> {
        self.0.try_lock().ok()?.take()
    }
}
struct Queue {
    jobs: VecDeque<(ir::Function, OwnedTargetIsa, Job)>,
    running: bool,
}
static QUEUE: Mutex<Queue> = Mutex::new(Queue { jobs: VecDeque::new(), running: false });
static WAKE: Condvar = Condvar::new();
/// Compiles what is asked for. The thread ends, with all it uses, when
/// nothing has been asked for some time.
fn work() {
    let mut ctx = Context::new();
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        while let Some((func, isa, job)) = q.jobs.pop_front() {
            drop(q);
            // Nobody waits any more when the page is gone.
            if Arc::strong_count(&job.0) > 1 {
                ctx.func = func;
                let r = make(&mut ctx, &*isa);
                ctx.clear();
                *job.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
            }
            q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
        }
        let (g, t) = WAKE.wait_timeout(q, std::time::Duration::from_millis(300)).unwrap_or_else(|e| e.into_inner());
        q = g;
        if t.timed_out() && q.jobs.is_empty() {
            q.running = false;
            return;
        }
    }
}
/// What older processors have no instruction for.
fn libcall(l: LibCall) -> Option<usize> {
    extern "C" fn floor32(x: f32) -> f32 {
        x.floor()
    }
    extern "C" fn floor64(x: f64) -> f64 {
        x.floor()
    }
    extern "C" fn ceil32(x: f32) -> f32 {
        x.ceil()
    }
    extern "C" fn ceil64(x: f64) -> f64 {
        x.ceil()
    }
    extern "C" fn trunc32(x: f32) -> f32 {
        x.trunc()
    }
    extern "C" fn trunc64(x: f64) -> f64 {
        x.trunc()
    }
    extern "C" fn near32(x: f32) -> f32 {
        x.round_ties_even()
    }
    extern "C" fn near64(x: f64) -> f64 {
        x.round_ties_even()
    }
    extern "C" fn fma32(a: f32, b: f32, c: f32) -> f32 {
        a.mul_add(b, c)
    }
    extern "C" fn fma64(a: f64, b: f64, c: f64) -> f64 {
        a.mul_add(b, c)
    }
    Some(match l {
        LibCall::FloorF32 => floor32 as *const () as usize,
        LibCall::FloorF64 => floor64 as *const () as usize,
        LibCall::CeilF32 => ceil32 as *const () as usize,
        LibCall::CeilF64 => ceil64 as *const () as usize,
        LibCall::TruncF32 => trunc32 as *const () as usize,
        LibCall::TruncF64 => trunc64 as *const () as usize,
        LibCall::NearestF32 => near32 as *const () as usize,
        LibCall::NearestF64 => near64 as *const () as usize,
        LibCall::FmaF32 => fma32 as *const () as usize,
        LibCall::FmaF64 => fma64 as *const () as usize,
        _ => return None,
    })
}

// ---- entering and leaving ----
/// The processor state to return to when code traps.
#[repr(C)]
pub struct Save([usize; 32]);
thread_local! { static TOP: Cell<*mut Save> = const { Cell::new(std::ptr::null_mut()) }; }

/// Calls `f(a, b)` and returns 0, or what `leave` was given.
#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn enter(s: *mut Save, f: *const u8, a: usize, b: usize) -> usize {
    std::arch::naked_asm!(
        "mov [rdi], rbx",
        "mov [rdi+8], rbp",
        "mov [rdi+16], r12",
        "mov [rdi+24], r13",
        "mov [rdi+32], r14",
        "mov [rdi+40], r15",
        "mov [rdi+48], rsp",
        "sub rsp, 8",
        "mov rax, rsi",
        "mov rdi, rdx",
        "mov rsi, rcx",
        "call rax",
        "add rsp, 8",
        "xor eax, eax",
        "ret",
    )
}
#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn back(s: *const Save, code: usize) -> ! {
    std::arch::naked_asm!(
        "mov rax, rsi",
        "mov rbx, [rdi]",
        "mov rbp, [rdi+8]",
        "mov r12, [rdi+16]",
        "mov r13, [rdi+24]",
        "mov r14, [rdi+32]",
        "mov r15, [rdi+40]",
        "mov rsp, [rdi+48]",
        "ret",
    )
}
/// Windows passes words in other registers, wants 32 bytes of the stack left to
/// the function that is called, and has more registers that survive calls.
#[cfg(all(target_arch = "x86_64", windows))]
#[unsafe(naked)]
unsafe extern "C" fn enter(s: *mut Save, f: *const u8, a: usize, b: usize) -> usize {
    std::arch::naked_asm!(
        "mov [rcx], rbx",
        "mov [rcx+8], rbp",
        "mov [rcx+16], r12",
        "mov [rcx+24], r13",
        "mov [rcx+32], r14",
        "mov [rcx+40], r15",
        "mov [rcx+48], rsp",
        "mov [rcx+56], rdi",
        "mov [rcx+64], rsi",
        "movups [rcx+80], xmm6",
        "movups [rcx+96], xmm7",
        "movups [rcx+112], xmm8",
        "movups [rcx+128], xmm9",
        "movups [rcx+144], xmm10",
        "movups [rcx+160], xmm11",
        "movups [rcx+176], xmm12",
        "movups [rcx+192], xmm13",
        "movups [rcx+208], xmm14",
        "movups [rcx+224], xmm15",
        "sub rsp, 40",
        "mov rax, rdx",
        "mov rcx, r8",
        "mov rdx, r9",
        "call rax",
        "add rsp, 40",
        "xor eax, eax",
        "ret",
    )
}
#[cfg(all(target_arch = "x86_64", windows))]
#[unsafe(naked)]
unsafe extern "C" fn back(s: *const Save, code: usize) -> ! {
    std::arch::naked_asm!(
        "mov rax, rdx",
        "mov rbx, [rcx]",
        "mov rbp, [rcx+8]",
        "mov r12, [rcx+16]",
        "mov r13, [rcx+24]",
        "mov r14, [rcx+32]",
        "mov r15, [rcx+40]",
        "mov rsp, [rcx+48]",
        "mov rdi, [rcx+56]",
        "mov rsi, [rcx+64]",
        "movups xmm6, [rcx+80]",
        "movups xmm7, [rcx+96]",
        "movups xmm8, [rcx+112]",
        "movups xmm9, [rcx+128]",
        "movups xmm10, [rcx+144]",
        "movups xmm11, [rcx+160]",
        "movups xmm12, [rcx+176]",
        "movups xmm13, [rcx+192]",
        "movups xmm14, [rcx+208]",
        "movups xmm15, [rcx+224]",
        "ret",
    )
}
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn enter(s: *mut Save, f: *const u8, a: usize, b: usize) -> usize {
    std::arch::naked_asm!(
        "stp x19, x20, [x0]",
        "stp x21, x22, [x0, #16]",
        "stp x23, x24, [x0, #32]",
        "stp x25, x26, [x0, #48]",
        "stp x27, x28, [x0, #64]",
        "stp x29, x30, [x0, #80]",
        "stp d8, d9, [x0, #96]",
        "stp d10, d11, [x0, #112]",
        "stp d12, d13, [x0, #128]",
        "stp d14, d15, [x0, #144]",
        "mov x9, sp",
        "str x9, [x0, #160]",
        "stp x29, x30, [sp, #-16]!",
        "mov x9, x1",
        "mov x0, x2",
        "mov x1, x3",
        "blr x9",
        "ldp x29, x30, [sp], #16",
        "mov x0, #0",
        "ret",
    )
}
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn back(s: *const Save, code: usize) -> ! {
    std::arch::naked_asm!(
        "ldp x19, x20, [x0]",
        "ldp x21, x22, [x0, #16]",
        "ldp x23, x24, [x0, #32]",
        "ldp x25, x26, [x0, #48]",
        "ldp x27, x28, [x0, #64]",
        "ldp x29, x30, [x0, #80]",
        "ldp d8, d9, [x0, #96]",
        "ldp d10, d11, [x0, #112]",
        "ldp d12, d13, [x0, #128]",
        "ldp d14, d15, [x0, #144]",
        "ldr x9, [x0, #160]",
        "mov sp, x9",
        "mov x0, x1",
        "ret",
    )
}
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
unsafe extern "C" fn enter(_: *mut Save, _: *const u8, _: usize, _: usize) -> usize {
    unreachable!()
}
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
unsafe extern "C" fn back(_: *const Save, _: usize) -> ! {
    unreachable!()
}

/// Runs compiled code that takes two words. The error is the trap's number.
///
/// # Safety
/// `f` must be code made for this signature, and nothing between here and a
/// call of [`leave`] may own anything.
pub unsafe fn run(f: *const u8, a: usize, b: usize) -> Result<(), usize> {
    let mut s = Save([0; 32]);
    let old = TOP.replace(&mut s);
    let r = enter(&mut s, f, a, b);
    TOP.set(old);
    if r == 0 {
        Ok(())
    } else {
        Err(r)
    }
}
/// Abandons the compiled code entered last.
///
/// # Safety
/// The frames in between are dropped without running their destructors.
pub unsafe fn leave(code: usize) -> ! {
    let s = TOP.get();
    if s.is_null() {
        std::process::abort();
    }
    back(s, code)
}

// ---- memory with guards ----
/// Whether an access behind the end of a [`Zone`] traps on its own.
pub const GUARDS: bool = cfg!(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")));
/// The number `run` returns for such an access.
pub const OUTSIDE: usize = 1;
/// Every 32-bit index plus every 32-bit offset lies within this.
const ZONE: usize = (8 << 30) + (64 << 10);
const ZONES: usize = 512;
static BASES: [AtomicUsize; ZONES] = [const { AtomicUsize::new(0) }; ZONES];

/// Address space for a memory that can grow in place. Only what is in use
/// takes real memory; touching anything else ends the compiled code.
pub struct Zone {
    pub base: *mut u8,
    slot: usize,
}
impl Zone {
    pub fn new() -> Option<Zone> {
        handler();
        let slot = (0..ZONES).find(|i| BASES[*i].compare_exchange(0, 1, SeqCst, SeqCst).is_ok())?;
        let p = unsafe { os::reserve(ZONE) };
        if p.is_null() {
            BASES[slot].store(0, SeqCst);
            return None;
        }
        BASES[slot].store(p as usize, SeqCst);
        Some(Zone { base: p, slot })
    }
    /// Makes the bytes from `old` to `new` usable. They are zero.
    pub fn grow(&self, old: usize, new: usize) -> bool {
        let n = new - old;
        n == 0 || unsafe { os::open(self.base.add(old), n) }
    }
}
impl Drop for Zone {
    fn drop(&mut self) {
        unsafe { os::free(self.base, ZONE) };
        BASES[self.slot].store(0, SeqCst);
    }
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
fn handler() {
    use std::mem::{zeroed, MaybeUninit};
    static mut OLD: MaybeUninit<libc::sigaction> = MaybeUninit::uninit();
    static ONCE: std::sync::Once = std::sync::Once::new();
    unsafe extern "C" fn outside() -> ! {
        leave(OUTSIDE)
    }
    unsafe extern "C" fn on(sig: i32, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
        let a = (*info).si_addr() as usize;
        let hit = BASES.iter().map(|b| b.load(Relaxed)).any(|b| b > 1 && a.wrapping_sub(b) < ZONE);
        if hit && !TOP.get().is_null() {
            let c = &mut (*(ctx as *mut libc::ucontext_t)).uc_mcontext;
            #[cfg(target_arch = "x86_64")]
            {
                c.gregs[libc::REG_RIP as usize] = outside as *const () as i64;
                c.gregs[libc::REG_RSP as usize] = (c.gregs[libc::REG_RSP as usize] & !15) - 8;
            }
            #[cfg(target_arch = "aarch64")]
            {
                c.pc = outside as *const () as u64;
            }
            return;
        }
        // Not ours: hand it to whoever was there before.
        let old = &*std::ptr::addr_of!(OLD).cast::<libc::sigaction>();
        if old.sa_sigaction == libc::SIG_DFL || old.sa_sigaction == libc::SIG_IGN {
            libc::sigaction(sig, old, std::ptr::null_mut());
        } else {
            let f: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) = std::mem::transmute(old.sa_sigaction);
            f(sig, info, ctx);
        }
    }
    ONCE.call_once(|| unsafe {
        let mut a: libc::sigaction = zeroed();
        a.sa_sigaction = on as *const () as usize;
        // Not on the stack for signals, which is too small for what `cold` does.
        a.sa_flags = libc::SA_SIGINFO | libc::SA_NODEFER;
        libc::sigaction(libc::SIGSEGV, &a, std::ptr::addr_of_mut!(OLD).cast());
    });
}
#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
fn handler() {}
