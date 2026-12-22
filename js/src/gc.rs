//! Precise-heap, conservative-native-stack mark and sweep collector.
//!
//! Cells live in 16 KiB blocks, one block list per cell type. Collection only
//! happens at interpreter safepoints, so native code that does not call back
//! into scripts never has to root anything. Native code that does call back is
//! covered by a conservative scan of the machine stack, plus `RVec` for values
//! held in Rust heap buffers.
use crate::value::Value;
use std::cell::RefCell;
use std::collections::HashSet;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;

pub use crate::alloc::BLOCK;
const HDR: usize = 16;

#[repr(C)]
pub struct GcBox<T> {
    mark: u8,
    live: u8,
    kind: u8,
    _p: [u8; 5],
    pub v: T,
}

#[repr(transparent)]
pub struct Gc<T>(NonNull<GcBox<T>>, PhantomData<T>);
impl<T> Clone for Gc<T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Gc<T> {}
impl<T> PartialEq for Gc<T> {
    #[inline(always)]
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0
    }
}
impl<T> Eq for Gc<T> {}
impl<T> Deref for Gc<T> {
    type Target = T;
    #[inline(always)]
    fn deref(&self) -> &T {
        unsafe { &(*self.0.as_ptr()).v }
    }
}
impl<T> DerefMut for Gc<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut (*self.0.as_ptr()).v }
    }
}
impl<T> Gc<T> {
    #[inline(always)]
    pub fn addr(self) -> usize {
        self.0.as_ptr() as usize
    }
    #[inline(always)]
    pub fn from_addr(a: usize) -> Self {
        debug_assert!(a != 0);
        Gc(unsafe { NonNull::new_unchecked(a as *mut GcBox<T>) }, PhantomData)
    }
    /// Interior mutability escape hatch: cells are single-threaded and the
    /// engine never holds two live mutable borrows of the same field.
    #[inline(always)]
    #[allow(clippy::mut_from_ref)]
    pub fn m(&self) -> &mut T {
        unsafe { &mut (*self.0.as_ptr()).v }
    }
    pub fn is_marked(self) -> bool {
        unsafe { (*self.0.as_ptr()).mark != 0 }
    }
}

/// A type that can live in the collected heap.
pub trait Cell: Sized {
    const KIND: u8;
    fn trace(&self, m: &mut Marker);
    /// Bytes owned outside of the cell, for pacing.
    fn extra(&self) -> usize {
        0
    }
}

pub const K_OBJ: u8 = 0;
pub const K_STR: u8 = 1;
pub const K_SYM: u8 = 2;
pub const K_BIG: u8 = 3;
pub const K_ENV: u8 = 4;
pub const K_SHAPE: u8 = 5;
pub const K_CODE: u8 = 6;
pub const K_ACC: u8 = 7;
const KINDS: usize = 8;

#[repr(C)]
struct Block {
    kind: u32,
    used: u32,
    _p: u64,
}

struct Space {
    blocks: Vec<*mut Block>,
    free: *mut u8,
    size: usize,
    trace: fn(*mut u8, &mut Marker),
    drop: fn(*mut u8),
    extra: fn(*mut u8) -> usize,
}

pub struct Marker {
    stack: Vec<(usize, u8)>,
    pub weak: Vec<crate::value::Obj>,
    /// Realms that are alive, in the order found.
    realms: Vec<u32>,
    heap: *const Heap,
}
impl Marker {
    pub fn realm(&mut self, id: u32) {
        if !self.realms.contains(&id) {
            self.realms.push(id);
        }
    }
    pub fn has_realm(&self, id: u32) -> bool {
        self.realms.contains(&id)
    }
    #[inline]
    pub fn val(&mut self, v: Value) {
        if v.is_ptr() {
            self.addr(v.ptr());
        }
    }
    /// For slots that may still hold a value nobody uses any more, such as
    /// dead temporaries in registers: its cell may have been freed since, or
    /// reused, so only a cell that is alive now is marked.
    #[inline]
    pub fn stale(&mut self, v: Value) {
        if v.is_ptr() {
            unsafe { (*self.heap).mark_conservative(v.ptr(), self) };
        }
    }
    #[inline]
    pub fn vals(&mut self, v: &[Value]) {
        for x in v {
            self.val(*x);
        }
    }
    #[inline]
    pub fn gc<T: Cell>(&mut self, g: Gc<T>) {
        self.addr(g.addr());
    }
    #[inline]
    pub fn opt<T: Cell>(&mut self, g: Option<Gc<T>>) {
        if let Some(g) = g {
            self.addr(g.addr());
        }
    }
    #[inline]
    fn addr(&mut self, a: usize) {
        unsafe {
            let b = a as *mut GcBox<u64>;
            if (*b).mark == 0 {
                (*b).mark = 1;
                self.stack.push((a, (*b).kind));
            }
        }
    }
}

pub struct Heap {
    spaces: Vec<Space>,
    blocks: HashSet<usize>,
    pub allocated: usize,
    pub threshold: usize,
    pub stack_base: usize,
    pub collections: usize,
    pub live: usize,
}

fn trace_t<T: Cell>(p: *mut u8, m: &mut Marker) {
    unsafe { (*(p as *mut GcBox<T>)).v.trace(m) }
}
fn drop_t<T: Cell>(p: *mut u8) {
    unsafe { std::ptr::drop_in_place(&mut (*(p as *mut GcBox<T>)).v) }
}
fn extra_t<T: Cell>(p: *mut u8) -> usize {
    unsafe { (*(p as *mut GcBox<T>)).v.extra() }
}

impl Heap {
    pub fn new() -> Heap {
        fn sp<T: Cell>() -> Space {
            Space {
                blocks: vec![],
                free: std::ptr::null_mut(),
                size: std::mem::size_of::<GcBox<T>>(),
                trace: trace_t::<T>,
                drop: drop_t::<T>,
                extra: extra_t::<T>,
            }
        }
        let spaces = vec![
            sp::<crate::object::Object>(),
            sp::<crate::string::JsStr>(),
            sp::<crate::string::Symbol>(),
            sp::<num_bigint::BigInt>(),
            sp::<crate::object::Env>(),
            sp::<crate::object::Shape>(),
            sp::<crate::bytecode::Code>(),
            sp::<crate::object::Accessor>(),
        ];
        debug_assert_eq!(spaces.len(), KINDS);
        Heap {
            spaces,
            blocks: HashSet::new(),
            allocated: 0,
            threshold: 1 << 20,
            stack_base: 0,
            collections: 0,
            live: 0,
        }
    }
    #[inline]
    pub fn alloc<T: Cell>(&mut self, v: T) -> Gc<T> {
        let s = &mut self.spaces[T::KIND as usize];
        self.allocated += s.size + v.extra();
        if s.free.is_null() {
            Self::grow(s, &mut self.blocks, T::KIND);
        }
        unsafe {
            let p = s.free as *mut GcBox<T>;
            s.free = *(s.free.add(8) as *mut *mut u8);
            std::ptr::write(p, GcBox { mark: 0, live: 1, kind: T::KIND, _p: [0; 5], v });
            Gc(NonNull::new_unchecked(p), PhantomData)
        }
    }
    #[cold]
    fn grow(s: &mut Space, set: &mut HashSet<usize>, kind: u8) {
        unsafe {
            let b = crate::alloc::block();
            assert!(!b.is_null(), "out of memory");
            *(b as *mut Block) = Block { kind: kind as u32, used: 0, _p: 0 };
            let n = (BLOCK - HDR) / s.size;
            for i in (0..n).rev() {
                let c = b.add(HDR + i * s.size);
                *(c as *mut u64) = 0;
                *(c.add(8) as *mut *mut u8) = s.free;
                s.free = c;
            }
            s.blocks.push(b as *mut Block);
            set.insert(b as usize);
        }
    }
    /// Marks the cell containing `word` if it looks like a live cell pointer.
    fn mark_conservative(&self, word: usize, m: &mut Marker) {
        let a = word & 0x0000_FFFF_FFFF_FFFF;
        let b = a & !(BLOCK - 1);
        if b == 0 || !self.blocks.contains(&b) {
            return;
        }
        unsafe {
            let size = self.spaces[(*(b as *mut Block)).kind as usize].size;
            let off = a - b;
            if off < HDR {
                return;
            }
            let i = (off - HDR) / size;
            if HDR + (i + 1) * size > BLOCK {
                return;
            }
            let c = b + HDR + i * size;
            if (*(c as *mut GcBox<u64>)).live != 0 {
                m.addr(c);
            }
        }
    }
    #[inline(never)]
    fn scan_native_stack(&self, m: &mut Marker) {
        let mut regs = [0usize; 32];
        #[cfg(target_arch = "x86_64")]
        unsafe {
            std::arch::asm!("mov [{0}], rbx", "mov [{0}+8], rbp", "mov [{0}+16], r12", "mov [{0}+24], r13", "mov [{0}+32], r14", "mov [{0}+40], r15", in(reg) regs.as_mut_ptr());
        }
        // On Windows these survive calls as well, so they may hold the only
        // pointer to a cell.
        #[cfg(all(windows, target_arch = "x86_64"))]
        unsafe {
            std::arch::asm!("mov [{0}+48], rsi", "mov [{0}+56], rdi", "movups [{0}+64], xmm6", "movups [{0}+80], xmm7", "movups [{0}+96], xmm8", "movups [{0}+112], xmm9", "movups [{0}+128], xmm10", "movups [{0}+144], xmm11", "movups [{0}+160], xmm12", "movups [{0}+176], xmm13", "movups [{0}+192], xmm14", "movups [{0}+208], xmm15", in(reg) regs.as_mut_ptr());
        }
        #[cfg(target_arch = "aarch64")]
        unsafe {
            std::arch::asm!("stp x19, x20, [{0}]", "stp x21, x22, [{0}, #16]", "stp x23, x24, [{0}, #32]", "stp x25, x26, [{0}, #48]", "stp x27, x28, [{0}, #64]", "stp d8, d9, [{0}, #80]", "stp d10, d11, [{0}, #96]", "stp d12, d13, [{0}, #112]", "stp d14, d15, [{0}, #128]", in(reg) regs.as_mut_ptr());
        }
        for r in regs {
            self.mark_conservative(r, m);
        }
        let mut p = &regs as *const _ as usize & !7;
        while p < self.stack_base {
            self.mark_conservative(unsafe { std::ptr::read_volatile(p as *const usize) }, m);
            p += 8;
        }
    }
    /// Full collection. `roots` marks the engine's precise roots.
    /// `realm` marks the state of one realm that turned out to be alive.
    pub fn collect(
        &mut self,
        roots: &mut dyn FnMut(&mut Marker),
        realm: &mut dyn FnMut(&mut Marker, u32),
        after_mark: &mut dyn FnMut(&mut Marker),
    ) {
        let mut m = Marker { stack: Vec::with_capacity(256), weak: vec![], realms: vec![], heap: self };
        let mut realms = 0;
        roots(&mut m);
        ROOTS.with(|r| {
            // The list is shared by all engines of the thread, and only cells
            // of this heap may be marked.
            for v in r.borrow().iter().flat_map(|v| unsafe { &**v }) {
                if v.is_ptr() && self.blocks.contains(&(v.ptr() & !(BLOCK - 1))) {
                    m.val(*v);
                }
            }
        });
        self.scan_native_stack(&mut m);
        self.drain(&mut m);
        // Ephemerons: a weak map value is live only while its key is.
        loop {
            let weak = m.weak.clone();
            for w in &weak {
                w.trace_ephemerons(&mut m);
            }
            while realms < m.realms.len() {
                let r = m.realms[realms];
                realm(&mut m, r);
                realms += 1;
            }
            if m.stack.is_empty() && m.weak.len() == weak.len() {
                break;
            }
            self.drain(&mut m);
        }
        for w in std::mem::take(&mut m.weak) {
            w.sweep_weak();
        }
        after_mark(&mut m);
        self.drain(&mut m);
        self.sweep();
        self.collections += 1;
        self.threshold = (self.live * 2).max(1 << 20);
        self.allocated = self.live;
    }
    fn drain(&self, m: &mut Marker) {
        while let Some((a, k)) = m.stack.pop() {
            (self.spaces[k as usize].trace)(a as *mut u8, m);
        }
    }
    /// Clears what is left in free cells, so that it packs to nothing.
    pub fn blank(&mut self) {
        for s in &self.spaces {
            let mut c = s.free;
            while !c.is_null() {
                unsafe {
                    c.add(16).write_bytes(0, s.size - 16);
                    c = *(c.add(8) as *mut *mut u8);
                }
            }
        }
    }
    fn sweep(&mut self) {
        // Shapes are pruned first: transitions are weak references.
        unsafe {
            let s = &self.spaces[K_SHAPE as usize];
            for b in &s.blocks {
                for i in 0..(BLOCK - HDR) / s.size {
                    let c = (*b as *mut u8).add(HDR + i * s.size) as *mut GcBox<crate::object::Shape>;
                    if (*c).live != 0 && (*c).mark != 0 {
                        (*c).v.prune();
                    }
                }
            }
        }
        self.live = 0;
        for s in self.spaces.iter_mut() {
            s.free = std::ptr::null_mut();
            let set = &mut self.blocks;
            let mut live = 0;
            s.blocks.retain(|b| unsafe {
                let (n, base, saved) = ((BLOCK - HDR) / s.size, *b as *mut u8, s.free);
                let mut used = 0;
                for i in (0..n).rev() {
                    let c = base.add(HDR + i * s.size);
                    let h = c as *mut GcBox<u64>;
                    if (*h).mark != 0 {
                        (*h).mark = 0;
                        used += 1;
                        live += s.size + (s.extra)(c);
                    } else {
                        if (*h).live != 0 {
                            (s.drop)(c);
                            *(c as *mut u64) = 0;
                        }
                        *(c.add(8) as *mut *mut u8) = s.free;
                        s.free = c;
                    }
                }
                if used == 0 {
                    s.free = saved;
                    set.remove(&(base as usize));
                    crate::alloc::free_block(base);
                    return false;
                }
                true
            });
            self.live += live;
        }
    }
}

/// Nothing is marked outside of a collection, so a sweep frees every cell.
impl Drop for Heap {
    fn drop(&mut self) {
        self.sweep();
    }
}

thread_local! { static ROOTS: RefCell<Vec<*const Vec<Value>>> = const { RefCell::new(vec![]) }; }

/// A `Vec<Value>` whose contents are GC roots. Needed only by native code that
/// keeps values in a Rust buffer while calling back into scripts.
pub struct RVec(Box<Vec<Value>>);
impl Default for RVec {
    fn default() -> RVec {
        RVec::new()
    }
}
impl RVec {
    pub fn new() -> RVec {
        RVec::from(vec![])
    }
    pub fn from(v: Vec<Value>) -> RVec {
        let b = Box::new(v);
        ROOTS.with(|r| r.borrow_mut().push(&*b));
        RVec(b)
    }
}
impl Drop for RVec {
    fn drop(&mut self) {
        let p: *const Vec<Value> = &*self.0;
        ROOTS.with(|r| {
            let mut r = r.borrow_mut();
            if let Some(i) = r.iter().rposition(|x| *x == p) {
                r.swap_remove(i);
            }
        });
    }
}
impl Deref for RVec {
    type Target = Vec<Value>;
    fn deref(&self) -> &Vec<Value> {
        &self.0
    }
}
impl DerefMut for RVec {
    fn deref_mut(&mut self) -> &mut Vec<Value> {
        &mut self.0
    }
}

impl Cell for num_bigint::BigInt {
    const KIND: u8 = K_BIG;
    fn trace(&self, _: &mut Marker) {}
    fn extra(&self) -> usize {
        (self.bits() / 8) as usize
    }
}
