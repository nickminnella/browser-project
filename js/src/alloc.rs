//! Memory allocator tuned for a small footprint. Blocks of one size share a
//! 64 KiB slab, slabs that become empty go back to the system, and
//! short-lived data such as syntax trees lives in slabs of its own so that it
//! does not pin memory when it is dropped.
//!
//! Every thread allocates from its own heap without locking. A block freed by
//! another thread is queued on its slab and picked up by the owner.
use crate::cold;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering::*};

/// A lock that never allocates. On macOS `std::sync::Mutex` allocates on first
/// use, which inside the allocator recurses until the stack overflows.
#[cfg(unix)]
mod lock {
    use std::cell::UnsafeCell;
    use std::ops::{Deref, DerefMut};

    pub struct Lock<T> {
        raw: UnsafeCell<libc::pthread_mutex_t>,
        value: UnsafeCell<T>,
    }
    unsafe impl<T: Send> Sync for Lock<T> {}
    pub struct Guard<'a, T>(&'a Lock<T>);

    impl<T> Lock<T> {
        /// Only for statics: a locked pthread mutex must not move.
        pub const fn new(value: T) -> Self {
            Lock { raw: UnsafeCell::new(libc::PTHREAD_MUTEX_INITIALIZER), value: UnsafeCell::new(value) }
        }
        pub fn lock(&'static self) -> Guard<'static, T> {
            // Going on without the lock would corrupt the heap.
            if unsafe { libc::pthread_mutex_lock(self.raw.get()) } != 0 {
                std::process::abort();
            }
            Guard(self)
        }
    }
    impl<T> Deref for Guard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            unsafe { &*self.0.value.get() }
        }
    }
    impl<T> DerefMut for Guard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            unsafe { &mut *self.0.value.get() }
        }
    }
    impl<T> Drop for Guard<'_, T> {
        fn drop(&mut self) {
            unsafe { libc::pthread_mutex_unlock(self.0.raw.get()) };
        }
    }
}
#[cfg(not(unix))]
mod lock {
    pub type Guard<'a, T> = std::sync::MutexGuard<'a, T>;
    pub struct Lock<T>(std::sync::Mutex<T>);
    impl<T> Lock<T> {
        pub const fn new(value: T) -> Self {
            Lock(std::sync::Mutex::new(value))
        }
        pub fn lock(&'static self) -> Guard<'static, T> {
            self.0.lock().unwrap_or_else(|e| e.into_inner())
        }
    }
}
use lock::Lock;

const SLAB: usize = 64 << 10;
const HEAD: usize = 64;
/// Larger blocks come from the system allocator.
const MAX: usize = 8192;
/// Multiples of 8 up to 128, then four sizes per doubling.
const CLASSES: usize = 16 + 24;
/// Everything else, short-lived data, and what belongs to pages.
const ZONES: usize = 3;
/// Slabs reserved from the system at once.
const CHUNK: usize = 64;
/// Empty slabs kept ready for reuse.
const SPARE: usize = 8;

#[inline]
fn class(n: usize) -> usize {
    if n <= 128 {
        (n + 7) / 8 - (n > 0) as usize
    } else {
        let n = n - 1;
        let k = usize::BITS as usize - 1 - n.leading_zeros() as usize;
        16 + (k - 7) * 4 + (n >> (k - 2) & 3)
    }
}
const fn size_of(c: usize) -> usize {
    if c < 16 {
        (c + 1) * 8
    } else {
        let k = (c - 16) / 4 + 7;
        (1 << k) + ((c - 16) % 4 + 1) * (1 << (k - 2))
    }
}
static SIZES: [u32; CLASSES] = {
    let mut t = [0; CLASSES];
    let mut i = 0;
    while i < CLASSES {
        t[i] = size_of(i) as u32;
        i += 1;
    }
    t
};

#[repr(C)]
struct Slab {
    heap: *mut Heap,
    free: *mut u8,
    far: AtomicPtr<u8>,
    next: *mut Slab,
    prev: *mut Slab,
    used: u32,
    fresh: u32,
    end: u32,
    size: u16,
    bin: u8,
    full: bool,
}
/// Slabs of one size: those with room, and those without.
#[derive(Clone, Copy)]
struct Bin {
    open: *mut Slab,
    full: *mut Slab,
}
struct Heap {
    bins: [Bin; CLASSES * ZONES],
    next: *mut Heap,
}

/// Addresses kept outside of the memory they name, which stays untouched.
struct Stack<const N: usize> {
    v: [usize; N],
    n: usize,
}
impl<const N: usize> Stack<N> {
    fn push(&mut self, p: usize) -> bool {
        if self.n < N {
            self.v[self.n] = p;
            self.n += 1;
            true
        } else {
            false
        }
    }
    fn pop(&mut self) -> Option<usize> {
        if self.n > 0 {
            self.n -= 1;
            Some(self.v[self.n])
        } else {
            None
        }
    }
}

struct Pool {
    spare: [*mut u8; SPARE],
    n: usize,
    wiped: Stack<2048>,
    clean: *mut Slab,
    at: usize,
    end: usize,
    heaps: *mut Heap,
}
unsafe impl Send for Pool {}
static POOL: Lock<Pool> = Lock::new(Pool {
    spare: [null_mut(); SPARE],
    n: 0,
    wiped: Stack { v: [0; 2048], n: 0 },
    clean: null_mut(),
    at: 0,
    end: 0,
    heaps: null_mut(),
});

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        let h = HEAP.with(|c| c.replace(null_mut()));
        GONE.with(|g| g.set(true));
        if !h.is_null() {
            unsafe {
                (*h).tidy();
                let mut p = pool();
                (*h).next = p.heaps;
                p.heaps = h;
            }
        }
    }
}
thread_local! {
    static HEAP: Cell<*mut Heap> = const { Cell::new(null_mut()) };
    static ZONE: Cell<u8> = const { Cell::new(0) };
    /// The zone for what is not short-lived.
    static USUAL: Cell<u8> = const { Cell::new(0) };
    static GONE: Cell<bool> = const { Cell::new(false) };
    static GUARD: Guard = const { Guard };
}
fn pool() -> lock::Guard<'static, Pool> {
    POOL.lock()
}

/// Puts what the current thread allocates into short-lived slabs until the
/// returned value is dropped; `false` switches back for a while.
pub fn brief(on: bool) -> Brief {
    Brief(ZONE.with(|z| z.replace(if on { 1 } else { USUAL.with(|u| u.get()) })))
}
pub struct Brief(u8);
impl Drop for Brief {
    fn drop(&mut self) {
        ZONE.with(|z| z.set(self.0));
    }
}

/// What the current thread allocates belongs to a page until the returned value
/// is dropped, or with `false` it does not. Memory of pages is packed when it is
/// not used (see `cold`), so it must not be handed to the system unwritten.
pub fn zone(page: bool) -> Zone {
    let v = page as u8 * 2;
    Zone(ZONE.with(|z| z.replace(v)), USUAL.with(|z| z.replace(v)))
}
pub struct Zone(u8, u8);
impl Drop for Zone {
    fn drop(&mut self) {
        ZONE.with(|z| z.set(self.0));
        USUAL.with(|z| z.set(self.1));
    }
}

#[cfg(unix)]
unsafe fn map(n: usize) -> *mut u8 {
    let p = libc::mmap(
        null_mut(),
        n,
        libc::PROT_READ | libc::PROT_WRITE,
        libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE,
        -1,
        0,
    );
    if p == libc::MAP_FAILED {
        null_mut()
    } else {
        p as *mut u8
    }
}
/// Drops the contents; the range reads as zeros (or stale data) afterwards.
#[cfg(unix)]
unsafe fn unmap(p: *mut u8, n: usize) {
    libc::madvise(p as *mut _, n, if cfg!(target_os = "linux") { libc::MADV_DONTNEED } else { libc::MADV_FREE });
}
#[cfg(windows)]
unsafe fn map(n: usize) -> *mut u8 {
    use windows_sys::Win32::System::Memory::*;
    VirtualAlloc(std::ptr::null(), n, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE).cast()
}
#[cfg(windows)]
unsafe fn unmap(p: *mut u8, n: usize) {
    use windows_sys::Win32::System::Memory::*;
    // Takes whole pages out of memory at once; resetting only marks them.
    if DiscardVirtualMemory(p.cast(), n) != 0 {
        VirtualAlloc(p.cast(), n, MEM_RESET, PAGE_READWRITE);
    }
}
#[cfg(not(any(unix, windows)))]
unsafe fn map(n: usize) -> *mut u8 {
    System.alloc(Layout::from_size_align_unchecked(n, 4096))
}
#[cfg(not(any(unix, windows)))]
unsafe fn unmap(_: *mut u8, _: usize) {}

impl Pool {
    unsafe fn slab(&mut self) -> *mut u8 {
        if self.n > 0 {
            self.n -= 1;
            return self.spare[self.n];
        }
        if let Some(s) = self.wiped.pop() {
            return s as *mut u8;
        }
        if !self.clean.is_null() {
            let s = self.clean;
            self.clean = (*s).next;
            return s as *mut u8;
        }
        if self.at == self.end {
            let mut p = cold::chunk(SLAB * CHUNK) as usize;
            if p == 0 {
                p = map(SLAB * (CHUNK + 1)) as usize;
            }
            if p == 0 {
                return null_mut();
            }
            self.at = (p + SLAB - 1) & !(SLAB - 1);
            self.end = self.at + SLAB * CHUNK;
        }
        self.at += SLAB;
        (self.at - SLAB) as *mut u8
    }
    unsafe fn give(&mut self, s: *mut u8) {
        if self.n < SPARE {
            self.spare[self.n] = s;
            self.n += 1;
        } else {
            self.wipe(s);
        }
    }
    unsafe fn wipe(&mut self, s: *mut u8) {
        if !cold::wipe(s as usize, SLAB) {
            unmap(s, SLAB);
        }
        if self.wiped.push(s as usize) {
            return;
        }
        let s = s as *mut Slab;
        (*s).next = self.clean;
        self.clean = s;
    }
}

impl Heap {
    #[cold]
    unsafe fn get() -> *mut Heap {
        let h = {
            let mut p = pool();
            let h = p.heaps;
            if h.is_null() {
                let h = System.alloc(Layout::new::<Heap>()) as *mut Heap;
                if h.is_null() {
                    return h;
                }
                h.write(Heap { bins: [Bin { open: null_mut(), full: null_mut() }; CLASSES * ZONES], next: null_mut() });
                h
            } else {
                p.heaps = (*h).next;
                h
            }
        };
        if GONE.with(|g| g.get()) {
            return h;
        }
        HEAP.with(|c| c.set(h));
        let _ = GUARD.try_with(|_| ());
        h
    }
    #[inline]
    unsafe fn alloc(&mut self, c: usize) -> *mut u8 {
        let s = self.bins[c].open;
        if !s.is_null() {
            let s = &mut *s;
            let p = s.free;
            if !p.is_null() {
                s.free = *(p as *mut *mut u8);
                s.used += 1;
                return p;
            }
            if s.fresh < s.end {
                let p = (s as *mut Slab as *mut u8).add(s.fresh as usize);
                s.fresh += s.size as u32;
                s.used += 1;
                return p;
            }
        }
        self.refill(c)
    }
    #[cold]
    unsafe fn refill(&mut self, c: usize) -> *mut u8 {
        loop {
            let s = self.bins[c].open;
            if s.is_null() {
                break;
            }
            if !(*s).free.is_null() || (*s).fresh < (*s).end || take_far(s) {
                return self.alloc(c);
            }
            self.unlink(s, c);
            (*s).full = true;
            self.link(s, c);
        }
        // Blocks may have come back from other threads.
        let mut s = self.bins[c].full;
        let mut n = 0;
        while !s.is_null() && n < 64 {
            let next = (*s).next;
            if take_far(s) {
                self.unlink(s, c);
                (*s).full = false;
                self.link(s, c);
                return self.alloc(c);
            }
            s = next;
            n += 1;
        }
        let z = SIZES[c % CLASSES] as usize;
        let p = pool().slab();
        if p.is_null() {
            return p;
        }
        cold::mark(p as usize, SLAB, c >= CLASSES);
        let start = if z % 16 == 0 { HEAD.next_multiple_of(16) } else { HEAD };
        (p as *mut Slab).write(Slab {
            heap: self,
            free: null_mut(),
            far: AtomicPtr::new(null_mut()),
            next: null_mut(),
            prev: null_mut(),
            used: 0,
            fresh: start as u32,
            end: (start + (SLAB - start) / z * z) as u32,
            size: z as u16,
            bin: c as u8,
            full: false,
        });
        self.link(p as *mut Slab, c);
        self.alloc(c)
    }
    unsafe fn link(&mut self, s: *mut Slab, c: usize) {
        let b = &mut self.bins[c];
        let l = if (*s).full { &mut b.full } else { &mut b.open };
        (*s).prev = null_mut();
        (*s).next = *l;
        if !(*l).is_null() {
            (**l).prev = s;
        }
        *l = s;
    }
    unsafe fn unlink(&mut self, s: *mut Slab, c: usize) {
        let b = &mut self.bins[c];
        let l = if (*s).full { &mut b.full } else { &mut b.open };
        let (p, n) = ((*s).prev, (*s).next);
        if p.is_null() {
            *l = n;
        } else {
            (*p).next = n;
        }
        if !n.is_null() {
            (*n).prev = p;
        }
    }
    #[inline]
    unsafe fn free(&mut self, s: *mut Slab, p: *mut u8) {
        let q = &mut *s;
        *(p as *mut *mut u8) = q.free;
        q.free = p;
        q.used -= 1;
        if q.full || q.used == 0 {
            self.freed(s);
        }
    }
    #[cold]
    unsafe fn freed(&mut self, s: *mut Slab) {
        let c = (*s).bin as usize;
        if (*s).full {
            self.unlink(s, c);
            (*s).full = false;
            self.link(s, c);
        }
        // One empty slab stays, so that a single block does not churn.
        if (*s).used == 0 && !((*s).next.is_null() && (*s).prev.is_null()) {
            self.unlink(s, c);
            pool().give(s as *mut u8);
        }
    }
    /// Clears free blocks that may be packed, so that they pack to nothing.
    unsafe fn blank(&mut self) {
        for c in CLASSES..3 * CLASSES {
            let mut s = self.bins[c].open;
            while !s.is_null() {
                let mut p = (*s).free;
                let n = (*s).size as usize - 8;
                while !p.is_null() {
                    p.add(8).write_bytes(0, n);
                    p = *(p as *mut *mut u8);
                }
                s = (*s).next;
            }
        }
    }
    /// Hands every empty slab back.
    unsafe fn tidy(&mut self) {
        for c in 0..self.bins.len() {
            for l in [self.bins[c].open, self.bins[c].full] {
                let mut s = l;
                while !s.is_null() {
                    let n = (*s).next;
                    take_far(s);
                    if (*s).used == 0 {
                        self.unlink(s, c);
                        pool().give(s as *mut u8);
                    } else if (*s).full && !(*s).free.is_null() {
                        self.unlink(s, c);
                        (*s).full = false;
                        self.link(s, c);
                    }
                    s = n;
                }
            }
        }
    }
}
/// Collects blocks freed by other threads.
unsafe fn take_far(s: *mut Slab) -> bool {
    if (*s).far.load(Relaxed).is_null() {
        return false;
    }
    let mut p = (*s).far.swap(null_mut(), Acquire);
    let any = !p.is_null();
    while !p.is_null() {
        let n = *(p as *mut *mut u8);
        *(p as *mut *mut u8) = (*s).free;
        (*s).free = p;
        (*s).used -= 1;
        p = n;
    }
    any
}

const MOVE: usize = 512 << 10;
/// Blocks that no slab has room for.
unsafe fn large(l: Layout, zero: bool) -> *mut u8 {
    if l.size() > MAX && l.align() <= cold::CLUSTER && USUAL.with(|z| z.get()) == 2 {
        let p = cold::big(l.size(), true);
        if !p.is_null() {
            return p;
        }
    }
    if zero {
        System.alloc_zeroed(l)
    } else {
        System.alloc(l)
    }
}

pub struct Alloc;
/// Used after a thread's own heap has been given up at its very end.
static LAST: Lock<usize> = Lock::new(0);
unsafe fn late(c: usize) -> *mut u8 {
    let mut l = LAST.lock();
    if *l == 0 {
        *l = Heap::get() as usize;
    }
    if *l == 0 {
        return null_mut();
    }
    (*(*l as *mut Heap)).alloc(c)
}

unsafe impl GlobalAlloc for Alloc {
    #[inline]
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.size() > MAX || l.align() > 16 {
            return large(l, false);
        }
        let n = if l.align() == 16 { l.size().next_multiple_of(16) } else { l.size() };
        let c = class(n) + ZONE.with(|z| z.get()) as usize * CLASSES;
        let mut h = HEAP.with(|h| h.get());
        if h.is_null() {
            if GONE.with(|g| g.get()) {
                return late(c);
            }
            h = Heap::get();
            if h.is_null() {
                return null_mut();
            }
        }
        (*h).alloc(c)
    }
    #[inline]
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.size() > MAX || l.align() > 16 {
            return if cold::of(p as usize).is_some() { cold::drop_big(p, l.size()) } else { System.dealloc(p, l) };
        }
        let s = (p as usize & !(SLAB - 1)) as *mut Slab;
        let h = HEAP.with(|h| h.get());
        if (*s).heap == h {
            return (*h).free(s, p);
        }
        let far = &(*s).far;
        let mut o = far.load(Relaxed);
        loop {
            *(p as *mut *mut u8) = o;
            match far.compare_exchange_weak(o, p, Release, Relaxed) {
                Ok(_) => return,
                Err(x) => o = x,
            }
        }
    }
    #[inline]
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        if l.size() > MAX || l.align() > 16 {
            return large(l, true);
        }
        let p = self.alloc(l);
        if !p.is_null() {
            p.write_bytes(0, l.size());
        }
        p
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if l.align() > 16 || l.size() > MAX && n > MAX {
            if cold::of(p as usize).is_none() {
                return System.realloc(p, l, n);
            }
            if l.size() > MAX && n > MAX && cold::same(l.size(), n) {
                return p;
            }
            let q = self.alloc(Layout::from_size_align_unchecked(n, l.align()));
            if !q.is_null() {
                // The old block shrinks as the new one fills, to not have both in memory.
                let (n, mut k) = (l.size().min(n), 0);
                while k < n {
                    let m = (n - k).min(MOVE);
                    std::ptr::copy_nonoverlapping(p.add(k), q.add(k), m);
                    if m == MOVE {
                        cold::wipe(p as usize + k, m);
                    }
                    k += m;
                }
                self.dealloc(p, l);
            }
            return q;
        }
        if l.size() <= MAX && n <= MAX && l.align() < 16 && class(l.size()) == class(n) {
            return p;
        }
        let q = self.alloc(Layout::from_size_align_unchecked(n, l.align()));
        if !q.is_null() {
            std::ptr::copy_nonoverlapping(p, q, l.size().min(n));
            self.dealloc(p, l);
        }
        q
    }
}

/// Free blocks for the garbage collector, a quarter slab each: some that were
/// just in use, and wiped ones.
struct Blocks {
    warm: Stack<16>,
    cold: Stack<8192>,
    more: usize,
}
static BLOCKS: Lock<Blocks> =
    Lock::new(Blocks { warm: Stack { v: [0; 16], n: 0 }, cold: Stack { v: [0; 8192], n: 0 }, more: 0 });
pub const BLOCK: usize = 16 << 10;
fn blocks() -> lock::Guard<'static, Blocks> {
    BLOCKS.lock()
}
/// A block aligned to its size, for the collected heap.
pub fn block() -> *mut u8 {
    let mut b = blocks();
    if let Some(p) = b.warm.pop().or_else(|| b.cold.pop()) {
        return p as *mut u8;
    }
    if b.more != 0 {
        let p = b.more as *mut usize;
        b.more = unsafe { *p };
        return p as *mut u8;
    }
    let s = unsafe { pool().slab() } as usize;
    if s != 0 {
        cold::mark(s, SLAB, true);
        for i in 1..SLAB / BLOCK {
            b.put(s + i * BLOCK);
        }
    }
    s as *mut u8
}
impl Blocks {
    fn put(&mut self, p: usize) {
        if !self.cold.push(p) {
            unsafe {
                *(p as *mut usize) = self.more;
            }
            self.more = p;
        }
    }
}
/// # Safety
/// `p` must have come from `block` and must not be used any more.
pub unsafe fn free_block(p: *mut u8) {
    let mut b = blocks();
    if !b.warm.push(p as usize) {
        if !cold::wipe(p as usize, BLOCK) {
            unmap(p, BLOCK);
        }
        b.put(p as usize);
    }
}

#[global_allocator]
static ALLOC: Alloc = Alloc;

/// Returns unused memory to the system.
pub fn release() {
    unsafe {
        let h = HEAP.with(|h| h.get());
        if !h.is_null() {
            (*h).tidy();
            (*h).blank();
        }
        {
            let mut p = pool();
            while p.n > 0 {
                p.n -= 1;
                let s = p.spare[p.n];
                p.wipe(s);
            }
        }
        {
            let mut b = blocks();
            while let Some(p) = b.warm.pop() {
                if !cold::wipe(p, BLOCK) {
                    unmap(p as *mut u8, BLOCK);
                }
                b.put(p);
            }
        }
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        libc::malloc_trim(0);
    }
}
/// Makes the system allocator give big buffers back as soon as they are freed.
pub fn setup() {
    cold::setup();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classes_fit() {
        for n in 1..=MAX {
            let c = class(n);
            assert!(size_of(c) >= n && (c == 0 || size_of(c - 1) < n), "{n} {c} {}", size_of(c));
        }
        assert_eq!(class(MAX), CLASSES - 1);
    }
    #[test]
    fn blocks_do_not_overlap() {
        let mut live: Vec<Vec<u8>> = vec![];
        let mut r = 1u32;
        for i in 0..60000u32 {
            r = r.wrapping_mul(1664525).wrapping_add(1013904223);
            let _z = brief(r & 64 != 0);
            if r & 3 != 0 {
                live.push(vec![i as u8; (r >> 8) as usize % 700 + 1]);
            } else if !live.is_empty() {
                let k = (r >> 8) as usize % live.len();
                let v = live.swap_remove(k);
                assert!(v.iter().all(|b| *b == v[0]));
                if r & 128 != 0 {
                    std::thread::spawn(move || drop(v)).join().unwrap();
                }
            }
            if i % 9973 == 0 {
                release();
            }
            if i % 3000 == 0 {
                live.truncate(100);
            }
        }
        for v in live {
            assert!(v.iter().all(|b| *b == v[0]));
        }
    }
}
