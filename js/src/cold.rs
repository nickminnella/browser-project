//! Compression of memory that is not in use.
//!
//! What pages allocate lives in one reserved range of addresses, split into
//! 16 KiB clusters. When a page has been still for a while, `freeze` packs the
//! clusters with Zstandard, gives their memory back to the system and takes away the
//! right to touch them. The first access afterwards raises a signal, whose
//! handler puts the contents back, so no other code has to know about it.
//!
//! The kernel does not raise a signal when a system call is handed such an
//! address, it only reports an error. So memory is only frozen if it was
//! allocated in the page zone (see `alloc::zone`), and code there that passes
//! memory to the system must not use blocks from it that nobody has written.
//!
//! Only on Linux; elsewhere nothing is reserved and nothing is ever frozen.

/// The parts that are frozen and thawed as a whole.
pub const CLUSTER: usize = 16 << 10;

/// What `freeze` has done so far.
#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    /// Bytes that are packed at the moment, and what they take.
    pub from: usize,
    pub to: usize,
    pub thawed: usize,
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod imp {
    use super::{Stats, CLUSTER};
    use std::cell::UnsafeCell;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
    use std::sync::Mutex;
    use std::time::Instant;
    use zstd_safe::zstd_sys::*;

    const PAGE: usize = 4096;
    /// Addresses reserved for slabs, and after them as many for big blocks.
    const HALF: usize = 32 << 30;
    const CLUSTERS: usize = 2 * HALF / CLUSTER;
    /// The program's own tables that the loader had to fill in: they cannot be
    /// read from the file again, but they pack well.
    const TABLES: usize = 1024;
    static START: AtomicUsize = AtomicUsize::new(0);
    static END: AtomicUsize = AtomicUsize::new(0);
    /// Every frozen run is a mapping of its own, of which there can be 65,530.
    const LIMIT: usize = 24000;

    /// What is known about a cluster. All of this is outside of the clusters.
    #[repr(C)]
    struct Info {
        /// Where the packed contents are, 0 if they are in place.
        at: AtomicUsize,
        len: u32,
        /// 0 for unused, 1 for memory that may be frozen.
        kind: u8,
        /// How many more times to pass over it, and how many the next time.
        skip: u8,
        wait: u8,
        /// Being packed. Whoever writes to it clears this.
        busy: bool,
    }
    static BASE: AtomicUsize = AtomicUsize::new(0);
    static INFO: AtomicUsize = AtomicUsize::new(0);
    static MEM: AtomicU32 = AtomicU32::new(0);
    /// The state of the unpacker, made beforehand since the signal handler must not allocate.
    static UNPACK: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    static LOCK: AtomicBool = AtomicBool::new(false);
    static FROM: AtomicUsize = AtomicUsize::new(0);
    static TO: AtomicUsize = AtomicUsize::new(0);
    static THAWED: AtomicUsize = AtomicUsize::new(0);

    /// The thread that holds the lock.
    static OWNER: AtomicUsize = AtomicUsize::new(0);
    fn me() -> usize {
        unsafe { libc::pthread_self() as usize }
    }
    struct Lock;
    fn lock() -> Lock {
        let mut n = 0;
        while LOCK.swap(true, Acquire) {
            n += 1;
            if n > 100 {
                unsafe { libc::sched_yield() };
            }
        }
        OWNER.store(me(), Relaxed);
        Lock
    }
    impl Drop for Lock {
        fn drop(&mut self) {
            OWNER.store(0, Relaxed);
            LOCK.store(false, Release);
        }
    }
    #[repr(align(64))]
    struct Scratch(UnsafeCell<[u8; CLUSTER + 2048]>);
    unsafe impl Sync for Scratch {}
    /// For unpacking, which happens under `LOCK`. The second one is for a
    /// table that is needed to unpack something else.
    static SCRATCH: [Scratch; 2] = [const { Scratch(UnsafeCell::new([0; CLUSTER + 2048])) }; 2];
    /// For packing, which only one thread does at a time.
    static PACKED: Scratch = Scratch(UnsafeCell::new([0; CLUSTER + 2048]));

    unsafe fn info(i: usize) -> &'static mut Info {
        &mut *(INFO.load(Relaxed) as *mut Info).add(i)
    }
    unsafe fn reserve(n: usize, prot: i32) -> usize {
        let f = libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_NORESERVE;
        let p = libc::mmap(null_mut(), n, prot, f, -1, 0);
        if p == libc::MAP_FAILED {
            0
        } else {
            p as usize
        }
    }

    static READY: AtomicBool = AtomicBool::new(false);
    /// Starts to answer the signal; before that nothing is frozen. The
    /// addresses are reserved earlier, with the first memory that is needed.
    pub fn setup() {
        reserved();
        if BASE.load(Relaxed) == 0 || READY.load(Acquire) {
            return;
        }
        unsafe {
            for u in &UNPACK {
                u.store(ZSTD_createDCtx() as usize, Relaxed);
            }
            if UNPACK.iter().all(|u| u.load(Relaxed) != 0) && handler() {
                find_tables();
                READY.store(true, Release);
            }
        }
    }
    fn reserved() {
        static TRIED: AtomicBool = AtomicBool::new(false);
        if TRIED.swap(true, AcqRel) {
            return;
        }
        unsafe {
            if BASE.load(Relaxed) != 0 || libc::sysconf(libc::_SC_PAGESIZE) as usize != PAGE {
                return;
            }
            let rw = libc::PROT_READ | libc::PROT_WRITE;
            let i = reserve((CLUSTERS + TABLES) * size_of::<Info>(), rw);
            let b = reserve(2 * HALF + (64 << 10), libc::PROT_NONE);
            let fd = libc::open(c"/proc/self/mem".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
            if i == 0 || b == 0 || fd < 0 {
                return;
            }
            let base = b.next_multiple_of(64 << 10);
            // Contents come back through this file, which can write to memory that nobody may touch yet.
            let ok = libc::pwrite(fd, b"x".as_ptr().cast(), 1, base as i64) == 1
                && libc::mprotect(base as *mut _, PAGE, rw) == 0
                && *(base as *const u8) == b'x'
                && libc::mprotect(base as *mut _, PAGE, libc::PROT_NONE) == 0;
            if !ok {
                libc::close(fd);
                return;
            }
            libc::madvise(base as *mut _, PAGE, libc::MADV_DONTNEED);
            MEM.store(fd as u32, Relaxed);
            INFO.store(i, Relaxed);
            BASE.store(base, Release);
        }
    }

    /// The cluster an address is in, if it is in the range.
    #[inline]
    pub fn of(a: usize) -> Option<usize> {
        let b = BASE.load(Relaxed);
        let d = a.wrapping_sub(b);
        (b != 0 && d < 2 * HALF).then_some(d / CLUSTER)
    }
    fn table(a: usize) -> Option<usize> {
        let s = START.load(Relaxed);
        (a >= s && a < END.load(Relaxed)).then(|| CLUSTERS + (a - s) / CLUSTER)
    }
    fn place(i: usize) -> usize {
        if i < CLUSTERS {
            BASE.load(Relaxed) + i * CLUSTER
        } else {
            START.load(Relaxed) + (i - CLUSTERS) * CLUSTER
        }
    }
    /// Finds the tables: they are in what the loader makes read-only once it is
    /// done, up to the addresses of functions in libraries, which the signal
    /// handler itself needs.
    unsafe fn find_tables() {
        unsafe extern "C" fn one(i: *mut libc::dl_phdr_info, _: usize, _: *mut libc::c_void) -> i32 {
            let v = std::slice::from_raw_parts((*i).dlpi_phdr, (*i).dlpi_phnum as usize);
            let at = |t: u32| v.iter().find(|h| h.p_type == t).map(|h| ((*i).dlpi_addr + h.p_vaddr) as usize);
            if let (Some(a), Some(b)) = (at(libc::PT_GNU_RELRO), at(libc::PT_DYNAMIC)) {
                let a = a.next_multiple_of(PAGE);
                let n = (b.saturating_sub(a) / CLUSTER).min(TABLES);
                for k in 0..n {
                    info(CLUSTERS + k).kind = 2;
                }
                START.store(a, Relaxed);
                END.store(a + n * CLUSTER, Release);
            }
            // The program itself comes first.
            1
        }
        libc::dl_iterate_phdr(Some(one), null_mut());
    }

    static OLD: Scratch2 = Scratch2(UnsafeCell::new([0; 64]));
    #[repr(align(16))]
    struct Scratch2(UnsafeCell<[usize; 64]>);
    unsafe impl Sync for Scratch2 {}

    unsafe extern "C" fn on(sig: i32, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
        let e = *libc::__errno_location();
        let a = (*info).si_addr() as usize;
        if of(a).or_else(|| table(a)).is_some_and(|i| thaw(i)) {
            *libc::__errno_location() = e;
            return;
        }
        let old = &*(OLD.0.get() as *const libc::sigaction);
        if old.sa_sigaction == libc::SIG_DFL || old.sa_sigaction == libc::SIG_IGN {
            libc::sigaction(sig, old, null_mut());
        } else {
            let f: extern "C" fn(i32, *mut libc::siginfo_t, *mut libc::c_void) = std::mem::transmute(old.sa_sigaction);
            f(sig, info, ctx);
        }
    }
    unsafe fn handler() -> bool {
        let mut a: libc::sigaction = std::mem::zeroed();
        a.sa_sigaction = on as *const () as usize;
        // On the thread's usual stack: the one for signals has too little room to unpack.
        a.sa_flags = libc::SA_SIGINFO | libc::SA_NODEFER;
        libc::sigaction(libc::SIGSEGV, &a, OLD.0.get().cast()) == 0
    }

    /// Puts a cluster back. False if it has never been given out, so that the
    /// access was a mistake.
    unsafe fn thaw(i: usize) -> bool {
        let q = info(i);
        let nested = OWNER.load(Relaxed) == me();
        let _l = (!nested).then(lock);
        let at = q.at.load(Relaxed);
        if at == 0 {
            if q.busy {
                q.busy = false;
                restore(i);
            }
            // Another thread was faster, or is done with packing it by now.
            return q.kind != 0;
        }
        let a = place(i);
        if at != ZERO {
            let to = std::slice::from_raw_parts_mut(SCRATCH[nested as usize].0.get() as *mut u8, CLUSTER);
            let d = UNPACK[nested as usize].load(Relaxed) as *mut ZSTD_DCtx;
            let n = ZSTD_decompressDCtx(d, to.as_mut_ptr().cast(), CLUSTER, at as *const _, q.len as usize);
            if n != CLUSTER {
                libc::abort();
            }
            let mut k = 0;
            while k < CLUSTER {
                let p = &to[k..k + PAGE];
                if !zero(p)
                    && libc::pwrite(MEM.load(Relaxed) as i32, p.as_ptr().cast(), PAGE, (a + k) as i64) != PAGE as isize
                {
                    libc::abort();
                }
                k += PAGE;
            }
            drop_packed(at, q.len as usize);
        }
        restore(i);
        q.at.store(0, Relaxed);
        // What is needed again soon is left alone for longer each time.
        q.wait = (q.wait * 2 + 1).min(31);
        q.skip = q.wait;
        FROM.fetch_sub(CLUSTER, Relaxed);
        THAWED.fetch_add(1, Relaxed);
        true
    }
    unsafe fn restore(i: usize) {
        if i < CLUSTERS {
            open(place(i), CLUSTER);
        } else if libc::mprotect(place(i) as *mut _, CLUSTER, libc::PROT_READ) != 0 {
            libc::abort();
        }
    }
    unsafe fn open(a: usize, n: usize) {
        if libc::mprotect(a as *mut _, n, libc::PROT_READ | libc::PROT_WRITE) != 0 {
            libc::abort();
        }
    }
    fn zero(p: &[u8]) -> bool {
        let (a, b, c) = unsafe { p.align_to::<u64>() };
        a.is_empty() && c.is_empty() && b.iter().all(|x| *x == 0)
    }

    /// `at` of a cluster that was all zeroes.
    const ZERO: usize = 1;
    /// Packed contents are appended to segments, each of which goes away once
    /// everything in it has been put back.
    const SEG: usize = 256 << 10;
    #[repr(C)]
    struct Seg {
        live: usize,
        end: usize,
    }
    /// The segment that is being filled. Guarded by `LOCK`.
    static SEGMENT: AtomicUsize = AtomicUsize::new(0);
    unsafe fn keep(b: &[u8]) -> usize {
        let mut s = SEGMENT.load(Relaxed);
        if s == 0 || (*(s as *mut Seg)).end + b.len() > SEG {
            // Aligned, so that the segment is found from an address in it.
            let p = reserve(2 * SEG, libc::PROT_READ | libc::PROT_WRITE);
            if p == 0 {
                return 0;
            }
            let n = p.next_multiple_of(SEG);
            if n > p {
                libc::munmap(p as *mut _, n - p);
            }
            libc::munmap((n + SEG) as *mut _, p + SEG - n);
            if s != 0 {
                (*(s as *mut Seg)).live -= 1;
                if (*(s as *mut Seg)).live == 0 {
                    libc::munmap(s as *mut _, SEG);
                }
            }
            // The segment in use counts as one more.
            *(n as *mut Seg) = Seg { live: 1, end: size_of::<Seg>() };
            SEGMENT.store(n, Relaxed);
            s = n;
        }
        let g = &mut *(s as *mut Seg);
        let at = s + g.end;
        std::ptr::copy_nonoverlapping(b.as_ptr(), at as *mut u8, b.len());
        g.end += b.len();
        g.live += 1;
        TO.fetch_add(b.len(), Relaxed);
        at
    }
    unsafe fn drop_packed(at: usize, n: usize) {
        TO.fetch_sub(n, Relaxed);
        let s = at & !(SEG - 1);
        let g = &mut *(s as *mut Seg);
        g.live -= 1;
        if g.live == 0 {
            libc::munmap(s as *mut _, SEG);
        } else if g.live == 1 && SEGMENT.load(Relaxed) == s {
            g.end = size_of::<Seg>();
        }
    }

    /// Marks memory in the range as frozen or not from now on.
    pub fn mark(p: usize, n: usize, on: bool) {
        let Some(i) = of(p) else { return };
        // Another thread may be packing it.
        let _l = lock();
        for k in i..i + n.div_ceil(CLUSTER) {
            unsafe {
                let q = info(k);
                q.kind = if on { 2 } else { 1 };
                if q.busy {
                    q.busy = false;
                    restore(k);
                }
                q.skip = 0;
                q.wait = 0;
            }
        }
    }
    /// The contents are of no use any more: the range is made empty.
    /// Returns false if it is not one of ours.
    pub fn wipe(p: usize, n: usize) -> bool {
        let Some(i) = of(p) else { return false };
        unsafe {
            let _l = lock();
            let mut shut = false;
            for k in i..i + n.div_ceil(CLUSTER) {
                let q = info(k);
                let at = q.at.load(Relaxed);
                if at != 0 {
                    if at != ZERO {
                        drop_packed(at, q.len as usize);
                    }
                    q.at.store(0, Relaxed);
                    FROM.fetch_sub(CLUSTER, Relaxed);
                }
                shut |= at != 0 || q.busy;
                q.busy = false;
            }
            if shut {
                open(p, n.next_multiple_of(CLUSTER));
            }
            libc::madvise(p as *mut _, n, libc::MADV_DONTNEED);
        }
        true
    }

    /// The next addresses for slabs. Null when there are none left.
    pub fn chunk(n: usize) -> *mut u8 {
        static AT: AtomicUsize = AtomicUsize::new(0);
        reserved();
        take(&AT, 0, n)
    }
    fn take(at: &AtomicUsize, from: usize, n: usize) -> *mut u8 {
        let b = BASE.load(Acquire);
        if b == 0 {
            return null_mut();
        }
        let o = at.fetch_add(n, Relaxed);
        if o + n > HALF {
            at.fetch_sub(n, Relaxed);
            return null_mut();
        }
        let p = b + from + o;
        unsafe { open(p, n) };
        mark(p, n, false);
        p as *mut u8
    }

    /// Big blocks by size: whole clusters, four sizes per doubling. A free one
    /// holds nothing, so the only thing it wastes is its addresses.
    const SIZES: usize = 80;
    fn step(n: usize) -> (usize, usize) {
        let c = n.div_ceil(CLUSTER);
        if c <= 8 {
            return (c, c);
        }
        let k = (c - 1).ilog2() as usize;
        let q = (c - 1) >> (k - 2);
        ((k - 3) * 4 + 9 + (q - 4), (q + 1) << (k - 2))
    }
    struct Free {
        v: [Vec<u32>; SIZES],
    }
    static FREE: Mutex<Option<Box<Free>>> = Mutex::new(None);
    fn free_list() -> std::sync::MutexGuard<'static, Option<Box<Free>>> {
        FREE.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// A block of zeroes, or null.
    pub fn big(n: usize, page: bool) -> *mut u8 {
        if n > HALF / 4 {
            return null_mut();
        }
        let (c, k) = step(n);
        let old = free_list().as_mut().and_then(|f| f.v[c].pop());
        let p = match old {
            Some(i) => (BASE.load(Relaxed) + i as usize * CLUSTER) as *mut u8,
            None => {
                static AT: AtomicUsize = AtomicUsize::new(0);
                take(&AT, HALF, k * CLUSTER)
            }
        };
        if !p.is_null() {
            mark(p as usize, k * CLUSTER, page);
        }
        p
    }
    pub fn drop_big(p: *mut u8, n: usize) {
        let (c, k) = step(n);
        mark(p as usize, k * CLUSTER, false);
        wipe(p as usize, n);
        let i = of(p as usize).unwrap() as u32;
        // The list itself comes from slabs or, past 2,000 entries, from the
        // system, so this does not come back here.
        let _z = crate::alloc::zone(false);
        free_list().get_or_insert_with(|| Box::new(Free { v: [const { Vec::new() }; SIZES] })).v[c].push(i);
    }
    pub fn same(a: usize, b: usize) -> bool {
        step(a).0 == step(b).0
    }

    /// Packs what was not used lately, and stops at `until`. Returns whether
    /// it is through; the next call goes on where this one ended.
    pub fn freeze(until: Instant) -> bool {
        static AT: Mutex<usize> = Mutex::new(0);
        if BASE.load(Acquire) == 0 || !READY.load(Acquire) {
            return true;
        }
        let Ok(mut at) = AT.try_lock() else { return true };
        // Memory for this must not be packed itself.
        let _z = crate::alloc::zone(false);
        unsafe {
            let fd = libc::open(c"/proc/self/pagemap".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
            let c = ZSTD_createCCtx();
            if fd < 0 || c.is_null() {
                return true;
            }
            *at = round(*at, fd, c, until);
            ZSTD_freeCCtx(c);
            libc::close(fd);
        }
        *at == 0
    }
    unsafe fn round(mut i: usize, fd: i32, c: *mut ZSTD_CCtx, until: Instant) -> usize {
        const N: usize = 64;
        let mut seen = [0u64; N * 4];
        loop {
            // Addresses are handed out in order, so each part ends with the first unused one.
            if i < CLUSTERS && info(i).kind == 0 {
                i = if i < CLUSTERS / 2 { CLUSTERS / 2 } else { CLUSTERS };
                continue;
            }
            let n = if i < CLUSTERS {
                N
            } else {
                (CLUSTERS + (END.load(Relaxed) - START.load(Relaxed)) / CLUSTER - i).min(N)
            };
            if n == 0 {
                return 0;
            }
            let b = n * 32;
            if libc::pread(fd, seen.as_mut_ptr().cast(), b, (place(i) / PAGE * 8) as i64) != b as isize {
                return 0;
            }
            for k in 0..n {
                let q = info(i + k);
                if q.kind != 2 || q.at.load(Relaxed) != 0 || seen[k * 4..][..4].iter().all(|x| x >> 63 == 0) {
                    continue;
                }
                if q.skip > 0 {
                    q.skip -= 1;
                    continue;
                }
                if FROM.load(Relaxed) / CLUSTER >= LIMIT {
                    return 0;
                }
                if Instant::now() > until {
                    return i + k;
                }
                pack(i + k, c);
            }
            i += n;
        }
    }
    unsafe fn pack(i: usize, c: *mut ZSTD_CCtx) {
        let a = place(i);
        let p = a as *mut libc::c_void;
        let q = info(i);
        {
            let _l = lock();
            if q.kind != 2 || libc::mprotect(p, CLUSTER, libc::PROT_READ) != 0 {
                return;
            }
            q.busy = true;
        }
        // Other threads may use it, for instance a sound that is playing. If
        // one writes now, `busy` ends and the result is thrown away. The lock
        // is not held here because the packer has tables that may be packed.
        let from = std::slice::from_raw_parts(a as *const u8, CLUSTER);
        let to = &mut *PACKED.0.get();
        let n = if zero(from) { 0 } else { ZSTD_compressCCtx(c, to.as_mut_ptr().cast(), to.len(), p, CLUSTER, 3) };
        let _l = lock();
        if !q.busy {
            return;
        }
        q.busy = false;
        q.len = n as u32;
        let at = match n {
            0 => ZERO,
            // Not worth it if less than a quarter is won.
            _ if n > CLUSTER / 4 * 3 => 0,
            _ => keep(&to[..n]),
        };
        if at == 0 || libc::mprotect(p, CLUSTER, libc::PROT_NONE) != 0 {
            if at > ZERO {
                drop_packed(at, n);
            }
            restore(i);
            q.skip = 15;
            return;
        }
        q.at.store(at, Relaxed);
        libc::madvise(p, CLUSTER, libc::MADV_DONTNEED);
        FROM.fetch_add(CLUSTER, Relaxed);
    }

    /// Unmaps the program's own code and constants, and the unused part of the
    /// stack. They come back from the file when they are needed: what is in
    /// the page cache takes a fraction of a microsecond per page.
    ///
    /// It is done once now and once more from another thread after a moment,
    /// when this one has gone to wait: the way there needs some code again.
    pub fn drop_code() {
        unload(true);
        let b = std::thread::Builder::new().name("unload".into()).stack_size(64 << 10);
        let _ = b.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(40));
            unload(false);
        });
    }
    fn unload(stack: bool) {
        unsafe extern "C" fn one(i: *mut libc::dl_phdr_info, _: usize, _: *mut libc::c_void) -> i32 {
            for h in std::slice::from_raw_parts((*i).dlpi_phdr, (*i).dlpi_phnum as usize) {
                // What may be written to can differ from the file.
                if h.p_type == libc::PT_LOAD && h.p_flags & libc::PF_W == 0 {
                    let a = ((*i).dlpi_addr + h.p_vaddr) as usize;
                    let (s, e) = (a & !(PAGE - 1), (a + h.p_filesz as usize).next_multiple_of(PAGE));
                    // Fails for the vdso, which does not matter.
                    libc::madvise(s as *mut _, e - s, libc::MADV_DONTNEED);
                }
            }
            0
        }
        unsafe {
            libc::dl_iterate_phdr(Some(one), null_mut());
            #[cfg(target_env = "gnu")]
            if stack {
                let mut at: libc::pthread_attr_t = std::mem::zeroed();
                let (mut lo, mut n) = (null_mut(), 0);
                if libc::pthread_getattr_np(libc::pthread_self(), &mut at) == 0 {
                    libc::pthread_attr_getstack(&at, &mut lo, &mut n);
                    libc::pthread_attr_destroy(&mut at);
                    let here = &at as *const _ as usize;
                    let end = here.saturating_sub(32 << 10) & !(PAGE - 1);
                    // The main thread's stack is not mapped as a whole.
                    let main = libc::getpid() == libc::syscall(libc::SYS_gettid) as i32;
                    if !main && lo as usize != 0 && end > lo as usize {
                        libc::madvise(lo, end - lo as usize, libc::MADV_DONTNEED);
                    }
                }
            }
        }
    }
    pub fn stats() -> Stats {
        Stats { from: FROM.load(Relaxed), to: TO.load(Relaxed), thawed: THAWED.load(Relaxed) }
    }
}
#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
mod imp {
    use super::Stats;
    use std::ptr::null_mut;
    pub fn setup() {}
    #[inline]
    pub fn of(_: usize) -> Option<usize> {
        None
    }
    pub fn mark(_: usize, _: usize, _: bool) {}
    pub fn wipe(_: usize, _: usize) -> bool {
        false
    }
    pub fn chunk(_: usize) -> *mut u8 {
        null_mut()
    }
    pub fn big(_: usize, _: bool) -> *mut u8 {
        null_mut()
    }
    pub fn drop_big(_: *mut u8, _: usize) {}
    pub fn same(_: usize, _: usize) -> bool {
        false
    }
    pub fn freeze(_: std::time::Instant) -> bool {
        true
    }
    pub fn drop_code() {}
    pub fn stats() -> Stats {
        Stats::default()
    }
}
pub use imp::*;
