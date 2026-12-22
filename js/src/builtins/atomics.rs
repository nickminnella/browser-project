//! Atomics, and the memory and waiting that threads share.
use super::typed::{at, dec, enc, this, this_mut};
use super::*;
use crate::gc::Marker;
use std::alloc::Layout;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The memory of a SharedArrayBuffer. It never moves; a growable one reserves
/// its maximum up front.
pub struct Mem {
    ptr: *mut u8,
    cap: usize,
    len: AtomicUsize,
    growable: bool,
}
// Threads race on the bytes as the language allows them to.
unsafe impl Send for Mem {}
unsafe impl Sync for Mem {}
impl Mem {
    pub fn new(len: usize, max: Option<usize>) -> Mem {
        let cap = max.unwrap_or(len).max(1);
        let ptr = unsafe { std::alloc::alloc_zeroed(Self::layout(cap)) };
        assert!(!ptr.is_null(), "out of memory");
        Mem { ptr, cap, len: AtomicUsize::new(len), growable: max.is_some() }
    }
    fn layout(cap: usize) -> Layout {
        Layout::from_size_align(cap, 16).unwrap()
    }
    pub fn len(&self) -> usize {
        self.len.load(SeqCst)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn max(&self) -> Option<usize> {
        self.growable.then_some(if self.cap == 1 { self.len() } else { self.cap })
    }
    /// False if the memory is larger already.
    pub fn grow(&self, n: usize) -> bool {
        n <= self.cap && self.len.fetch_max(n, SeqCst) <= n
    }
    /// The bytes as a vector, which must be forgotten and not dropped.
    pub(super) unsafe fn view(&self) -> Vec<u8> {
        Vec::from_raw_parts(self.ptr, self.len(), self.cap)
    }
}
impl Drop for Mem {
    fn drop(&mut self) {
        unsafe { std::alloc::dealloc(self.ptr, Self::layout(self.cap)) }
    }
}

/// Someone waiting for a notification on an address.
struct Waiter {
    addr: usize,
    woken: AtomicBool,
    /// Of the thread to wake.
    bell: Arc<Condvar>,
}
/// All waiters of the process in the order they came. The lock is the
/// critical section of the specification.
static WAITERS: Mutex<Vec<Arc<Waiter>>> = Mutex::new(vec![]);

struct Wait {
    waiter: Arc<Waiter>,
    until: Option<Instant>,
    promise: Obj,
}
/// The Atomics.waitAsync calls of one engine.
#[derive(Default)]
pub(crate) struct Waits {
    list: Vec<Wait>,
    bell: Arc<Condvar>,
}
impl Waits {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    pub fn trace(&self, m: &mut Marker) {
        for w in &self.list {
            m.gc(w.promise);
        }
    }
}
impl Drop for Waits {
    fn drop(&mut self) {
        WAITERS.lock().unwrap().retain(|x| !self.list.iter().any(|w| Arc::ptr_eq(x, &w.waiter)));
    }
}
impl Vm {
    /// Settles the promises of Atomics.waitAsync calls that were notified or
    /// timed out. Returns whether there were any.
    pub fn poll_waits(&mut self) -> bool {
        let mut ready = vec![];
        {
            let mut all = WAITERS.lock().unwrap();
            let now = Instant::now();
            self.waits.list.retain(|w| {
                let woken = w.waiter.woken.load(SeqCst);
                if !woken && w.until.is_none_or(|t| t > now) {
                    return true;
                }
                all.retain(|x| !Arc::ptr_eq(x, &w.waiter));
                ready.push((w.promise, woken));
                false
            });
        }
        for (p, woken) in &ready {
            let v = self.str(if *woken { "ok" } else { "timed-out" });
            promise::resolve_promise(self, *p, v);
        }
        !ready.is_empty()
    }
    /// When the next pending Atomics.waitAsync call can settle, as far as is known.
    pub fn next_wait(&self) -> Option<Instant> {
        let now = Instant::now();
        self.waits.list.iter().filter_map(|w| if w.waiter.woken.load(SeqCst) { Some(now) } else { w.until }).min()
    }
    /// Blocks until a pending Atomics.waitAsync call can settle, at most until
    /// `limit`. Returns false if there is none or the limit was reached.
    pub fn block_on_waits(&mut self, limit: Instant) -> bool {
        while !self.waits.is_empty() {
            if self.poll_waits() {
                return true;
            }
            let now = Instant::now();
            if now >= limit {
                return false;
            }
            let until = self.next_wait().map_or(limit, |t| t.min(limit));
            let g = WAITERS.lock().unwrap();
            if !self.waits.list.iter().any(|w| w.waiter.woken.load(SeqCst)) {
                let _ = self.waits.bell.wait_timeout(g, until.saturating_duration_since(now)).unwrap();
            }
        }
        false
    }
}

/// ValidateIntegerTypedArray and ValidateAtomicAccess.
fn index(vm: &mut Vm, x: &[Value], wait: bool, write: bool) -> Res<(Obj, usize)> {
    let (o, n) = if write { this_mut(vm, arg(x, 0))? } else { this(vm, arg(x, 0))? };
    let ty = o.typed().ty;
    if if wait { !matches!(ty, Ty::I32 | Ty::I64) } else { matches!(ty, Ty::F16 | Ty::F32 | Ty::F64 | Ty::U8C) } {
        return vm.type_err("The argument is not an integer typed array of a suitable type");
    }
    if wait && write && !o.typed().buf.buf().shared {
        return vm.type_err("The argument is not a shared typed array");
    }
    let i = vm.to_index(arg(x, 1))?;
    if i >= n {
        return vm.range_err("Invalid atomic access index");
    }
    Ok((o, i))
}
fn number(vm: &mut Vm, o: Obj, v: Value) -> Res {
    if o.typed().ty.is_big() {
        let b = vm.to_big(v)?;
        Ok(vm.new_big(b))
    } else {
        Ok(Value::num(vm.to_integer(v)? + 0.0))
    }
}
/// The address of element `i`, checked again after user code ran.
fn address(vm: &mut Vm, o: Obj, i: usize) -> Res<*mut u8> {
    match o.typed_len() {
        None => vm.type_err("Cannot perform an Atomics operation on a detached ArrayBuffer"),
        Some(n) if i >= n => vm.range_err("Invalid atomic access index"),
        _ => {
            let t = o.typed();
            Ok(t.buf.buf().data[t.off + i * t.ty.size()..].as_mut_ptr())
        }
    }
}
/// Replaces an element by `f` of it and returns the old bytes.
fn update(o: Obj, p: *mut u8, f: impl Fn(u64) -> u64) -> [u8; 8] {
    let size = o.typed().ty.size();
    macro_rules! go {
        ($t:ty, $n:ty) => {{
            // Only shared memory is sure to be aligned, and only it needs this.
            if o.typed().buf.buf().shared {
                let a = unsafe { &*(p as *const $t) };
                a.fetch_update(SeqCst, SeqCst, |v| Some(f(v as u64) as $n)).unwrap() as u64
            } else {
                let p = p as *mut $n;
                let v = unsafe { p.read_unaligned() } as u64;
                unsafe { p.write_unaligned(f(v) as $n) };
                v
            }
        }};
    }
    match size {
        1 => go!(AtomicU8, u8),
        2 => go!(AtomicU16, u16),
        4 => go!(AtomicU32, u32),
        _ => go!(AtomicU64, u64),
    }
    .to_le_bytes()
}
fn modify(vm: &mut Vm, x: &[Value], f: fn(u64, u64) -> u64) -> Res {
    let (o, i) = index(vm, x, false, true)?;
    let v = number(vm, o, arg(x, 2))?;
    let ty = o.typed().ty;
    let e = u64::from_le_bytes(enc(vm, ty, v)?);
    let p = address(vm, o, i)?;
    let old = update(o, p, |v| f(v, e));
    Ok(dec(vm, ty, &old))
}
/// DoWait.
fn wait(vm: &mut Vm, x: &[Value], sync: bool) -> Res {
    let (o, i) = index(vm, x, true, true)?;
    let v = number(vm, o, arg(x, 2))?;
    let ty = o.typed().ty;
    let want = enc(vm, ty, v)?;
    let q = vm.to_num(arg(x, 3))?;
    if sync && !vm.can_block {
        return vm.type_err("Atomics.wait cannot be called in this context");
    }
    // A year is as good as forever.
    let until = (q == q && q < 3e10).then(|| Instant::now() + Duration::from_secs_f64(q.max(0.0) / 1000.0));
    let addr = address(vm, o, i)?;
    let mut all = WAITERS.lock().unwrap();
    let same = update(o, addr, |v| v) == want;
    if !same || until.is_some_and(|_| q <= 0.0) {
        drop(all);
        let v = vm.str(if same { "timed-out" } else { "not-equal" });
        return if sync { Ok(v) } else { Ok(answer(vm, false, v)) };
    }
    let bell = if sync { Arc::default() } else { vm.waits.bell.clone() };
    let w = Arc::new(Waiter { addr: addr as usize, woken: AtomicBool::new(false), bell });
    all.push(w.clone());
    if !sync {
        drop(all);
        let promise = promise::new_promise(vm);
        vm.waits.list.push(Wait { waiter: w, until, promise });
        return Ok(answer(vm, true, Value::obj(promise)));
    }
    while !w.woken.load(SeqCst) {
        let now = Instant::now();
        let stop = vm.deadline.is_some_and(|t| t <= now);
        if stop || until.is_some_and(|t| t <= now) {
            all.retain(|x| !Arc::ptr_eq(x, &w));
            drop(all);
            return if stop { vm.range_err("Script execution timed out") } else { Ok(vm.str("timed-out")) };
        }
        all = match until.into_iter().chain(vm.deadline).min() {
            Some(t) => w.bell.wait_timeout(all, t - now).unwrap().0,
            None => w.bell.wait(all).unwrap(),
        };
    }
    drop(all);
    Ok(vm.str("ok"))
}
fn answer(vm: &mut Vm, later: bool, v: Value) -> Value {
    let o = vm.new_object();
    let k = vm.intern("async");
    vm.add_prop(o, k, Value::bool(later), WEC);
    vm.add_prop(o, a::value, v, WEC);
    Value::obj(o)
}
pub fn init(vm: &mut Vm) {
    let o = vm.new_object();
    let g = vm.global;
    let k = vm.intern("Atomics");
    vm.define(g, k, Value::obj(o), WC);
    tag(vm, o, "Atomics");
    vm.method(o, "add", 3, |vm, _, x| modify(vm, x, |a, b| a.wrapping_add(b)));
    vm.method(o, "and", 3, |vm, _, x| modify(vm, x, |a, b| a & b));
    vm.method(o, "exchange", 3, |vm, _, x| modify(vm, x, |_, b| b));
    vm.method(o, "or", 3, |vm, _, x| modify(vm, x, |a, b| a | b));
    vm.method(o, "sub", 3, |vm, _, x| modify(vm, x, |a, b| a.wrapping_sub(b)));
    vm.method(o, "xor", 3, |vm, _, x| modify(vm, x, |a, b| a ^ b));
    vm.method(o, "load", 2, |vm, _, x| {
        let (o, i) = index(vm, x, false, false)?;
        let p = address(vm, o, i)?;
        if !o.typed().buf.buf().shared {
            return Ok(at(vm, o, i));
        }
        Ok(dec(vm, o.typed().ty, &update(o, p, |v| v)))
    });
    vm.method(o, "store", 3, |vm, _, x| {
        let (o, i) = index(vm, x, false, true)?;
        let v = number(vm, o, arg(x, 2))?;
        let e = u64::from_le_bytes(enc(vm, o.typed().ty, v)?);
        let p = address(vm, o, i)?;
        update(o, p, |_| e);
        Ok(v)
    });
    vm.method(o, "compareExchange", 4, |vm, _, x| {
        let (o, i) = index(vm, x, false, true)?;
        let ty = o.typed().ty;
        let (e, r) = (number(vm, o, arg(x, 2))?, number(vm, o, arg(x, 3))?);
        let mask = u64::MAX >> (64 - 8 * ty.size());
        let e = u64::from_le_bytes(enc(vm, ty, e)?) & mask;
        let r = u64::from_le_bytes(enc(vm, ty, r)?);
        let p = address(vm, o, i)?;
        let old = update(o, p, |v| if v == e { r } else { v });
        Ok(dec(vm, ty, &old))
    });
    vm.method(o, "isLockFree", 1, |vm, _, x| {
        let n = vm.to_integer(arg(x, 0))?;
        Ok(Value::bool([1.0, 2.0, 4.0, 8.0].contains(&n)))
    });
    vm.method(o, "pause", 0, |vm, _, x| {
        let n = arg(x, 0);
        if !n.is_undef() && !(n.is_num() && n.as_num().trunc() == n.as_num() && n.as_num().is_finite()) {
            return vm.type_err("Atomics.pause expects an integer");
        }
        std::hint::spin_loop();
        Ok(Value::UNDEF)
    });
    vm.method(o, "notify", 3, |vm, _, x| {
        let (o, i) = index(vm, x, true, false)?;
        let count = if arg(x, 2).is_undef() { f64::INFINITY } else { vm.to_integer(x[2])?.max(0.0) };
        let t = o.typed();
        if !t.buf.buf().shared {
            return Ok(Value::int(0));
        }
        let addr = address(vm, o, i)? as usize;
        let mut n = 0;
        WAITERS.lock().unwrap().retain(|w| {
            if w.addr != addr || n as f64 >= count {
                return true;
            }
            n += 1;
            w.woken.store(true, SeqCst);
            w.bell.notify_all();
            false
        });
        Ok(Value::int(n))
    });
    vm.method(o, "wait", 4, |vm, _, x| wait(vm, x, true));
    vm.method(o, "waitAsync", 4, |vm, _, x| wait(vm, x, false));
}
