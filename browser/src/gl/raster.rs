//! Turning shaded vertices into pixels. Draw calls are collected and then
//! worked off in horizontal bands, one after the other by several threads, so
//! that no two threads ever touch the same pixel.
use super::code::Ctx;
use super::tex::*;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

// ---- threads ----
struct Job {
    f: *const (dyn Fn(usize) + Sync),
    n: usize,
    next: AtomicUsize,
    /// Threads that still work on it.
    busy: AtomicUsize,
}
unsafe impl Send for Job {}
struct Pool {
    /// The current job and its number.
    job: Mutex<(usize, u64)>,
    start: Condvar,
    end: Condvar,
    alive: AtomicUsize,
}
static POOL: Pool =
    Pool { job: Mutex::new((0, 0)), start: Condvar::new(), end: Condvar::new(), alive: AtomicUsize::new(0) };
static ONE: Mutex<()> = Mutex::new(());
fn work(j: &Job) {
    loop {
        let i = j.next.fetch_add(1, Relaxed);
        if i >= j.n {
            return;
        }
        unsafe { (*j.f)(i) };
    }
}
fn cores() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(16))
}
/// Runs `f` for every number below `n`, on all processors.
pub fn parallel(n: usize, f: &(dyn Fn(usize) + Sync)) {
    let helpers = cores().min(n).saturating_sub(1);
    let one = ONE.try_lock();
    if helpers == 0 || one.is_err() {
        return (0..n).for_each(f);
    }
    // The job outlives its use: this function waits for all helpers.
    let f: *const (dyn Fn(usize) + Sync) = unsafe { std::mem::transmute(f as *const (dyn Fn(usize) + Sync)) };
    let j = Job { f, n, next: AtomicUsize::new(0), busy: AtomicUsize::new(0) };
    {
        let mut g = POOL.job.lock().unwrap();
        *g = (&j as *const Job as usize, g.1 + 1);
        while POOL.alive.load(Relaxed) < helpers {
            POOL.alive.fetch_add(1, Relaxed);
            let seen = g.1 - 1;
            let ok = std::thread::Builder::new().name("gl".into()).stack_size(256 << 10).spawn(move || helper(seen));
            if ok.is_err() {
                POOL.alive.fetch_sub(1, Relaxed);
                break;
            }
        }
    }
    POOL.start.notify_all();
    work(&j);
    let mut g = POOL.job.lock().unwrap();
    g.0 = 0;
    while j.busy.load(Acquire) != 0 {
        g = POOL.end.wait(g).unwrap();
    }
}
fn helper(mut seen: u64) {
    let mut g = POOL.job.lock().unwrap();
    loop {
        if g.1 != seen {
            seen = g.1;
            if g.0 != 0 {
                let j = unsafe { &*(g.0 as *const Job) };
                j.busy.fetch_add(1, Relaxed);
                drop(g);
                work(j);
                g = POOL.job.lock().unwrap();
                j.busy.fetch_sub(1, Release);
                POOL.end.notify_all();
                continue;
            }
        }
        let (n, t) = POOL.start.wait_timeout(g, Duration::from_secs(3)).unwrap();
        g = n;
        // Unused threads go away.
        if t.timed_out() && g.1 == seen {
            POOL.alive.fetch_sub(1, Relaxed);
            return;
        }
    }
}

// ---- settings of a draw call ----
#[derive(Clone, Copy, PartialEq)]
pub struct Stencil {
    pub func: u32,
    pub refv: i32,
    pub mask: u32,
    pub write: u32,
    pub fail: u32,
    pub zfail: u32,
    pub pass: u32,
}
#[derive(Clone, Copy, PartialEq)]
pub struct State {
    pub depth: bool,
    pub depth_func: u32,
    pub depth_write: bool,
    pub blend: bool,
    pub eq: [u32; 2],
    /// Source and target factors for colour and alpha.
    pub factor: [u32; 4],
    pub constant: [f32; 4],
    pub color_mask: u8,
    pub stencil: bool,
    pub sides: [Stencil; 2],
    pub cull: u32,
    pub cw: bool,
    pub offset: Option<(f32, f32)>,
    pub viewport: [i32; 4],
    pub range: (f32, f32),
    pub line: f32,
}
#[derive(Clone, Copy)]
pub struct Plane {
    pub at: *mut u8,
    pub f: Format,
}
/// What is drawn to; rows go up.
pub struct Target {
    pub w: usize,
    pub h: usize,
    pub colors: Vec<Option<Plane>>,
    pub depth: *mut f32,
    pub stencil: *mut u8,
}
pub type Rect = [i32; 4];
pub enum Clear {
    Float([f32; 4]),
    Bits([u32; 4]),
}
pub enum Cmd {
    Clear { area: Rect, colors: Vec<(usize, Clear)>, mask: u8, depth: Option<f32>, stencil: Option<(u8, u8)> },
    Draw(Box<Draw>),
}
#[derive(Clone, Copy)]
struct Tri {
    v: [u32; 3],
    y: (i16, i16),
    front: bool,
}
pub struct Draw {
    pub code: *const u8,
    pub uniforms: Rc<Vec<u32>>,
    pub blocks: Vec<Vec<u8>>,
    pub views: Vec<(usize, View)>,
    pub state: State,
    pub area: Rect,
    pub discards: bool,
    pub sets_depth: bool,
    /// Varying components, and which of them don't change over a triangle.
    pub comps: usize,
    pub flat: Vec<bool>,
    pub point: bool,
    verts: Vec<f32>,
    tris: Vec<Tri>,
}
/// Screen x, y, z, 1/w, and point size come before the varyings.
const HEAD: usize = 5;

#[derive(Clone, Copy)]
pub struct Attr {
    pub at: *const u8,
    pub size: usize,
    pub ty: u32,
    pub norm: bool,
    pub int: bool,
    pub stride: usize,
    pub divisor: u32,
    /// Used without an array.
    pub value: [u32; 4],
}
impl Attr {
    unsafe fn read(&self, i: usize, o: *mut f32, lane: usize) {
        let p = self.at.add(i * self.stride);
        let one = if self.int { 1 } else { 1f32.to_bits() };
        for k in 0..4 {
            let v = if k >= self.size {
                if k == 3 {
                    one
                } else {
                    0
                }
            } else {
                macro_rules! n {
                    ($t:ty, $m:expr) => {{
                        let v = (p as *const $t).add(k).read_unaligned();
                        if self.int {
                            v as i32 as u32
                        } else if self.norm {
                            (v as f32 / $m).max(-1.0).to_bits()
                        } else {
                            (v as f32).to_bits()
                        }
                    }};
                }
                match self.ty {
                    0x1406 => (p as *const u32).add(k).read_unaligned(),
                    0x1400 => n!(i8, 127.0),
                    0x1401 => n!(u8, 255.0),
                    0x1402 => n!(i16, 32767.0),
                    0x1403 => n!(u16, 65535.0),
                    0x1404 => n!(i32, 2_147_483_647.0),
                    0x1405 => n!(u32, 4_294_967_295.0),
                    0x140B => half((p as *const u16).add(k).read_unaligned()).to_bits(),
                    _ => {
                        // Three times 10 bits and 2.
                        let w = (p as *const u32).read_unaligned();
                        let (len, m) = if k == 3 { (2, 3.0) } else { (10, 1023.0) };
                        let v = w >> (k * 10) & ((1 << len) - 1);
                        if self.ty == 0x8368 {
                            if self.norm { v as f32 / m } else { v as f32 }.to_bits()
                        } else {
                            let s = (v << (32 - len)) as i32 >> (32 - len);
                            let m = if k == 3 { 1.0 } else { 511.0 };
                            if self.norm { (s as f32 / m).max(-1.0) } else { s as f32 }.to_bits()
                        }
                    }
                }
            };
            *(o as *mut u32).add(k * 4 + lane) = v;
        }
    }
}
/// The vertices of a draw call.
pub struct Input<'a> {
    pub code: *const u8,
    pub uniforms: &'a [u32],
    pub blocks: &'a [(*const u8, usize)],
    pub views: &'a [*const View; 32],
    pub attrs: &'a [Option<Attr>; 16],
}
#[derive(Clone, Copy)]
struct Ptr(*mut f32);
unsafe impl Sync for Ptr {}
type Shade = unsafe extern "C" fn(*mut Ctx);
#[repr(align(16))]
struct Al<const N: usize>([f32; N]);
struct Share<T>(T);
unsafe impl<T> Sync for Share<T> {}

impl Input<'_> {
    /// Runs the vertex shader; every vertex takes `HEAD + comps` numbers.
    pub fn shade(&self, ids: &[u32], from: usize, n: usize, instance: usize, comps: usize) -> Vec<f32> {
        let st = HEAD + comps;
        let mut out: Vec<f32> = Vec::with_capacity(n * st);
        let o = Ptr(out.as_mut_ptr());
        let me = Share(self);
        let part = 1024;
        let go = |k: usize| {
            let (o, me) = (&o, &me);
            unsafe { me.0.some(ids, from, k * part..((k + 1) * part).min(n), instance, comps, o.0) }
        };
        if n > 3000 {
            parallel(n.div_ceil(part), &go);
        } else {
            (0..n.div_ceil(part)).for_each(go);
        }
        unsafe { out.set_len(n * st) };
        out
    }
    unsafe fn some(&self, ids: &[u32], from: usize, r: std::ops::Range<usize>, inst: usize, comps: usize, o: *mut f32) {
        let mut input = Al([0.0f32; 16 * 16]);
        let mut out = Al([0.0f32; (HEAD + 128) * 4]);
        let mut c: Ctx = std::mem::zeroed();
        c.uniforms = self.uniforms.as_ptr();
        c.blocks = self.blocks.as_ptr();
        c.tex = self.views.as_ptr();
        c.input = input.0.as_ptr();
        c.out = out.0.as_mut_ptr();
        c.instance = inst as i32;
        let f: Shade = std::mem::transmute(self.code);
        for (l, a) in self.attrs.iter().enumerate() {
            let Some(a) = a else { continue };
            let p = input.0.as_mut_ptr().add(l * 16);
            if a.at.is_null() {
                for k in 0..16 {
                    *(p as *mut u32).add(k) = a.value[k / 4];
                }
            } else if a.divisor > 0 {
                (0..4).for_each(|i| a.read(inst / a.divisor as usize, p, i));
            }
        }
        let st = HEAD + comps;
        let mut i = r.start;
        while i < r.end {
            let n = (r.end - i).min(4);
            for l in 0..4 {
                let k = i + l.min(n - 1);
                c.id[l] = (if ids.is_empty() { from + k } else { ids[k] as usize }) as i32;
            }
            for (l, a) in self.attrs.iter().enumerate() {
                let Some(a) = a else { continue };
                if !a.at.is_null() && a.divisor == 0 {
                    let p = input.0.as_mut_ptr().add(l * 16);
                    if a.ty == 0x1406 {
                        // The usual case.
                        for k in 0..4 {
                            let s = a.at.add(c.id[k] as usize * a.stride) as *const f32;
                            for q in 0..a.size {
                                *p.add(q * 4 + k) = s.add(q).read_unaligned();
                            }
                            for q in a.size..4 {
                                *p.add(q * 4 + k) = (q == 3) as u8 as f32;
                            }
                        }
                    } else {
                        (0..4).for_each(|k| a.read(c.id[k] as usize, p, k));
                    }
                }
            }
            f(&mut c);
            let mut k = 0;
            while k < st {
                // Four components of four vertices at a time.
                let q: [F4; 4] = std::array::from_fn(|q| {
                    F4::new(*(out.0.as_ptr().add((k + q).min(HEAD + 127) * 4) as *const [f32; 4]))
                });
                let q = F4::turn(q);
                for (l, q) in q.iter().enumerate().take(n) {
                    let v = q.get();
                    let m = (st - k).min(4);
                    std::ptr::copy_nonoverlapping(v.as_ptr(), o.add((i + l) * st + k), m);
                }
                k += 4;
            }
            i += 4;
        }
    }
}
impl Draw {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        code: *const u8,
        uniforms: Rc<Vec<u32>>,
        blocks: Vec<Vec<u8>>,
        views: Vec<(usize, View)>,
        state: State,
        area: Rect,
        comps: usize,
        flat: Vec<bool>,
    ) -> Draw {
        Draw {
            code,
            uniforms,
            blocks,
            views,
            state,
            area,
            discards: false,
            sets_depth: false,
            comps,
            flat,
            point: false,
            verts: vec![],
            tris: vec![],
        }
    }
    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }
    /// The memory in use, in numbers.
    pub fn weight(&self) -> usize {
        self.verts.len() + self.tris.len() * 5
    }
    fn stride(&self) -> usize {
        HEAD + self.comps + if self.point { 2 } else { 0 }
    }
    /// Adds the primitives of one instance. `at` maps a corner to its vertex.
    pub fn assemble(&mut self, raw: Vec<f32>, mode: u32, n: usize, at: impl Fn(usize) -> Option<usize>) {
        let st = HEAD + self.comps;
        let count = raw.len() / st;
        let s = self.state;
        let vp = s.viewport.map(|v| v as f32);
        let guard = 16000.0 / vp[2].max(vp[3]).max(1.0);
        let mut code = vec![0u8; count];
        let mut hard = false;
        for (c, v) in code.iter_mut().zip(raw.chunks_exact(st)) {
            let (x, y, z, w) = (v[0], v[1], v[2], v[3]);
            *c = !(z >= -w) as u8
                | (!(z <= w) as u8) << 1
                | (!(x.abs() <= guard * w && y.abs() <= guard * w) as u8) << 2
                | ((x < -w) as u8) << 4
                | ((x > w) as u8) << 5
                | ((y < -w) as u8) << 6
                | ((y > w) as u8) << 7;
            hard |= *c & 7 != 0;
        }
        let base = self.verts.len() / self.stride();
        let flat = self.flat.clone();
        let project = |v: &mut [f32]| {
            let q = 1.0 / v[3];
            v[0] = (v[0] * q + 1.0) * 0.5 * vp[2] + vp[0];
            v[1] = (v[1] * q + 1.0) * 0.5 * vp[3] + vp[1];
            v[2] = (v[2] * q * (s.range.1 - s.range.0) + s.range.0 + s.range.1) * 0.5;
            v[3] = q;
            for (x, f) in v[HEAD..].iter_mut().zip(flat.iter()) {
                if !f {
                    *x *= q;
                }
            }
        };
        let corners = |a: usize, b: usize, c: usize| Some([at(a)?, at(b)?, at(c)?]);
        if self.point {
            for i in 0..n {
                let Some(k) = at(i) else { continue };
                if code[k] & 3 != 0 || code[k] >> 4 != 0 {
                    continue;
                }
                let mut v = raw[k * st..(k + 1) * st].to_vec();
                project(&mut v);
                let r = v[4].clamp(1.0, 1024.0) / 2.0;
                let b = self.verts.len() / self.stride();
                for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let mut p = v.clone();
                    p[0] += x * r;
                    p[1] += y * r;
                    // The point coordinate runs down.
                    p.extend([(x + 1.0) * 0.5 * v[3], (1.0 - y) * 0.5 * v[3]]);
                    self.verts.extend(p);
                }
                self.push([b, b + 1, b + 2], true);
                self.push([b, b + 2, b + 3], true);
            }
            return;
        }
        if mode < 4 {
            let line = |d: &mut Draw, a: usize, b: usize| {
                if code[a] & code[b] != 0 && (code[a] & code[b] & 0xf3) != 0 {
                    return;
                }
                let (mut p, mut q) = (raw[a * st..(a + 1) * st].to_vec(), raw[b * st..(b + 1) * st].to_vec());
                for k in 0..6 {
                    let dist = |v: &[f32]| plane_of(v, k, guard);
                    let (x, y) = (dist(&p), dist(&q));
                    if x < 0.0 && y < 0.0 {
                        return;
                    }
                    if (x < 0.0) != (y < 0.0) {
                        let m: Vec<f32> = p.iter().zip(&q).map(|(a, b)| a + (b - a) * (x / (x - y))).collect();
                        if x < 0.0 {
                            p = m;
                        } else {
                            q = m;
                        }
                    }
                }
                // Flat values come from the last vertex.
                for (k, _) in d.flat.iter().enumerate().filter(|f| *f.1) {
                    p[HEAD + k] = raw[b * st + HEAD + k];
                    q[HEAD + k] = p[HEAD + k];
                }
                project(&mut p);
                project(&mut q);
                let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                let h = s.line.max(1.0) / 2.0;
                let (ox, oy) = if dx.abs() >= dy.abs() { (0.0, h) } else { (h, 0.0) };
                let b = d.verts.len() / st;
                for (v, k) in [(&p, -1.0), (&q, -1.0), (&q, 1.0), (&p, 1.0)] {
                    let mut v = v.clone();
                    v[0] += ox * k;
                    v[1] += oy * k;
                    d.verts.extend(v);
                }
                d.push([b, b + 1, b + 2], true);
                d.push([b, b + 2, b + 3], true);
            };
            // Borrowed apart from `project`.
            let mut start = 0;
            let mut d =
                Draw::new(self.code, Rc::default(), vec![], vec![], s, self.area, self.comps, self.flat.clone());
            for i in 0..n {
                let Some(k) = at(i) else {
                    start = i + 1;
                    continue;
                };
                match mode {
                    1 if (i - start) % 2 == 1 => line(&mut d, at(i - 1).unwrap(), k),
                    2 | 3 if i > start => line(&mut d, at(i - 1).unwrap(), k),
                    _ => {}
                }
                if mode == 2 && i > start && (i + 1 == n || at(i + 1).is_none()) {
                    line(&mut d, k, at(start).unwrap());
                }
            }
            let b = base as u32;
            self.tris.extend(d.tris.iter().map(|t| Tri { v: t.v.map(|v| v + b), ..*t }));
            self.verts.extend(d.verts);
            return;
        }
        // Clipped corners need what the shader wrote.
        let kept: HashMap<usize, Vec<f32>> = if hard {
            let mut m = HashMap::new();
            each_triangle(mode, n, &corners, |t| {
                let (o, a) = (code[t[0]] | code[t[1]] | code[t[2]], code[t[0]] & code[t[1]] & code[t[2]]);
                if o & 7 != 0 && a & 0xf3 == 0 {
                    for k in t {
                        m.entry(k).or_insert_with(|| raw[k * st..(k + 1) * st].to_vec());
                    }
                }
            });
            m
        } else {
            HashMap::new()
        };
        let mut raw = raw;
        raw.chunks_exact_mut(st).for_each(&project);
        let mut extra: Vec<f32> = vec![];
        let mut found: Vec<[usize; 3]> = vec![];
        each_triangle(mode, n, &corners, |t| {
            let (o, a) = (code[t[0]] | code[t[1]] | code[t[2]], code[t[0]] & code[t[1]] & code[t[2]]);
            if a & 0xf3 != 0 {
                return;
            }
            if o & 7 == 0 {
                found.push(t.map(|k| k + base));
                return;
            }
            let mut p: Vec<Vec<f32>> = t.iter().map(|k| kept[k].clone()).collect();
            let last = p[2].clone();
            for k in 0..6 {
                let mut r = vec![];
                for i in 0..p.len() {
                    let (a, b) = (&p[i], &p[(i + 1) % p.len()]);
                    let (x, y) = (plane_of(a, k, guard), plane_of(b, k, guard));
                    if x >= 0.0 {
                        r.push(a.clone());
                    }
                    if (x >= 0.0) != (y >= 0.0) {
                        r.push(a.iter().zip(b).map(|(a, b)| a + (b - a) * (x / (x - y))).collect());
                    }
                }
                p = r;
                if p.len() < 3 {
                    return;
                }
            }
            let b = base + count + extra.len() / st;
            for v in &mut p {
                for (k, _) in self.flat.iter().enumerate().filter(|f| *f.1) {
                    v[HEAD + k] = last[HEAD + k];
                }
                project(v);
                extra.extend(v.iter());
            }
            for i in 1..p.len() - 1 {
                found.push([b, b + i, b + i + 1]);
            }
        });
        self.verts.append(&mut raw);
        self.verts.extend(extra);
        self.tris.reserve(found.len());
        for t in found {
            self.push(t, false);
        }
    }
    fn push(&mut self, t: [usize; 3], thick: bool) {
        let st = self.stride();
        let p = t.map(|k| (self.verts[k * st], self.verts[k * st + 1]));
        let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
        if area == 0.0 || !area.is_finite() {
            return;
        }
        let front = thick || (area > 0.0) != self.state.cw;
        if !thick {
            match self.state.cull {
                0 => {}
                0x404 if !front => {}
                0x405 if front => {}
                _ => return,
            }
        }
        let (lo, hi) = (p[0].1.min(p[1].1).min(p[2].1), p[0].1.max(p[1].1).max(p[2].1));
        let (lo, hi) = (((lo - 0.6).floor() as i32).max(self.area[1]), ((hi + 0.6).ceil() as i32).min(self.area[3]));
        let (l, r) = (p[0].0.min(p[1].0).min(p[2].0), p[0].0.max(p[1].0).max(p[2].0));
        if lo >= hi || r < self.area[0] as f32 || l > self.area[2] as f32 {
            return;
        }
        self.tris.push(Tri { v: t.map(|v| v as u32), y: (lo as i16, hi as i16), front });
    }
}
/// The distance from the planes that triangles are clipped at.
fn plane_of(v: &[f32], k: usize, g: f32) -> f32 {
    match k {
        // Away from w = 0 as well.
        0 => v[3] + v[2],
        1 => v[3] - v[2],
        2 => g * v[3] + v[0],
        3 => g * v[3] - v[0],
        4 => g * v[3] + v[1],
        _ => (g * v[3] - v[1]).min(f32::MAX),
    }
}
fn each_triangle(
    mode: u32,
    n: usize,
    at: &dyn Fn(usize, usize, usize) -> Option<[usize; 3]>,
    mut f: impl FnMut([usize; 3]),
) {
    if mode == 4 {
        for i in 0..n / 3 {
            if let Some(t) = at(i * 3, i * 3 + 1, i * 3 + 2) {
                f(t);
            }
        }
        return;
    }
    let mut start = 0;
    for i in 0..n {
        if at(i, i, i).is_none() {
            start = i + 1;
        } else if i >= start + 2 {
            let t = if mode == 6 {
                at(start, i - 1, i)
            } else if (i - start) % 2 == 0 {
                at(i - 2, i - 1, i)
            } else {
                at(i - 1, i - 2, i)
            };
            f(t.unwrap());
        }
    }
}

// ---- pixels ----
const BAND: usize = 64;
/// Works off everything that was asked for.
pub fn flush(t: &Target, cmds: &[Cmd]) {
    // Is it worth waking other threads?
    let mut size = 0usize;
    for c in cmds {
        size += match c {
            Cmd::Clear { area, .. } => ((area[2] - area[0]) * (area[3] - area[1])).max(0) as usize / 8,
            Cmd::Draw(d) => {
                let st = d.stride();
                let mut s = d.tris.len() * 8;
                for t in d.tris.iter().step_by(d.tris.len() / 64 + 1) {
                    let p = t.v.map(|k| (d.verts[k as usize * st], d.verts[k as usize * st + 1]));
                    let a = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
                    s += (a.abs() as usize / 2).min(t_size(t, d)) * (d.tris.len() / 64 + 1);
                }
                s
            }
        };
    }
    let me = Share((t, cmds));
    let go = |b: usize| {
        let me = &me;
        let (t, cmds) = me.0;
        let y0 = b * BAND;
        unsafe { band(t, cmds, y0 as i32, (y0 + BAND).min(t.h) as i32) };
    };
    let n = t.h.div_ceil(BAND);
    if size > 6000 {
        parallel(n, &go);
    } else {
        (0..n).for_each(go);
    }
}
fn t_size(t: &Tri, d: &Draw) -> usize {
    (t.y.1 - t.y.0).max(0) as usize * (d.area[2] - d.area[0]).max(0) as usize
}
unsafe fn band(t: &Target, cmds: &[Cmd], y0: i32, y1: i32) {
    for c in cmds {
        match c {
            Cmd::Clear { area, colors, mask, depth, stencil } => {
                let (x0, x1) = (area[0].max(0) as usize, area[2].min(t.w as i32).max(0) as usize);
                for y in area[1].max(y0)..area[3].min(y1) {
                    if x0 >= x1 {
                        break;
                    }
                    let o = y as usize * t.w + x0;
                    let n = x1 - x0;
                    for (i, c) in colors {
                        let Some(Some(p)) = t.colors.get(*i) else { continue };
                        clear(p, o, n, c, *mask);
                    }
                    if let (Some(d), false) = (depth, t.depth.is_null()) {
                        std::slice::from_raw_parts_mut(t.depth.add(o), n).fill(*d);
                    }
                    if let (Some((v, m)), false) = (stencil, t.stencil.is_null()) {
                        for s in std::slice::from_raw_parts_mut(t.stencil.add(o), n) {
                            *s = *s & !m | v & m;
                        }
                    }
                }
            }
            Cmd::Draw(d) => triangles(t, d, y0, y1),
        }
    }
}
unsafe fn clear(p: &Plane, o: usize, n: usize, c: &Clear, mask: u8) {
    match (p.f.store, c) {
        (Store::U8, Clear::Float(c)) => {
            let mut c = *c;
            if p.f.srgb {
                (0..3).for_each(|k| c[k] = srgb(c[k].clamp(0.0, 1.0)));
            }
            if p.f.mask & 8 == 0 {
                c[3] = 1.0;
            }
            let v = (F4::new(c) * F4::all(255.0)).pack();
            let s = std::slice::from_raw_parts_mut((p.at as *mut u32).add(o), n);
            if mask == 15 {
                s.fill(v);
            } else {
                let m = bytes(mask);
                s.iter_mut().for_each(|s| *s = *s & !m | v & m);
            }
        }
        (Store::F32 | Store::I32, c) => {
            let v: [u32; 4] = match c {
                Clear::Float(c) => c.map(f32::to_bits),
                Clear::Bits(c) => *c,
            };
            for s in std::slice::from_raw_parts_mut((p.at as *mut [u32; 4]).add(o), n) {
                for k in 0..4 {
                    if mask >> k & 1 == 1 && p.f.mask >> k & 1 == 1 {
                        s[k] = v[k];
                    }
                }
            }
        }
        _ => {}
    }
}
fn bytes(m: u8) -> u32 {
    u32::from_le_bytes(std::array::from_fn(|k| if m >> k & 1 == 1 { 255 } else { 0 }))
}
/// An edge: its value grows by `a` per pixel to the right and `b` upwards.
#[derive(Clone, Copy, Default)]
struct Edge {
    a: i32,
    b: i32,
    c: i64,
}
unsafe fn triangles(t: &Target, d: &Draw, y0: i32, y1: i32) {
    let s = &d.state;
    let st = d.stride();
    let mut out = Al([0.0f32; 33 * 4]);
    let mut planes = [[0.0f32; 3]; 132];
    let mut views: [*const View; 32] = [std::ptr::null(); 32];
    for (u, v) in &d.views {
        views[*u] = v;
    }
    let blocks: Vec<(*const u8, usize)> = d.blocks.iter().map(|b| (b.as_ptr(), b.len())).collect();
    let mut c: Ctx = std::mem::zeroed();
    c.uniforms = d.uniforms.as_ptr();
    c.blocks = blocks.as_ptr();
    c.tex = views.as_ptr();
    c.input = planes.as_ptr() as *const f32;
    c.out = out.0.as_mut_ptr();
    let mut q = Quad {
        t,
        d,
        s,
        c,
        f: std::mem::transmute::<*const u8, Shade>(d.code),
        z: [0.0; 3],
        shade: d.discards || d.sets_depth || s.color_mask != 0 && t.colors.iter().any(Option::is_some),
        late: d.sets_depth || d.discards && (s.stencil && !t.stencil.is_null()),
        depth: s.depth && !t.depth.is_null(),
        stencil: s.stencil && !t.stencil.is_null(),
        side: &s.sides[0],
        blend: Blend::of(s),
        offset: 0.0,
    };
    let n = d.comps + if d.point { 2 } else { 0 };
    for tri in &d.tris {
        let (lo, hi) = ((tri.y.0 as i32).max(y0), (tri.y.1 as i32).min(y1));
        if lo >= hi {
            continue;
        }
        let v: [&[f32]; 3] = tri.v.map(|k| &d.verts[k as usize * st..(k as usize + 1) * st]);
        // Positions are kept to a sixteenth of a pixel.
        let snap = |f: f32| (f * 16.0).round_ties_even() as i32;
        let mut p = v.map(|v| (snap(v[0]), snap(v[1])));
        let mut area =
            (p[1].0 - p[0].0) as i64 * (p[2].1 - p[0].1) as i64 - (p[2].0 - p[0].0) as i64 * (p[1].1 - p[0].1) as i64;
        if area == 0 {
            continue;
        }
        let mut o = v;
        if area < 0 {
            p.swap(1, 2);
            o.swap(1, 2);
            area = -area;
        }
        let x0 = ((p[0].0.min(p[1].0).min(p[2].0) + 7 >> 4).max(d.area[0])).max(0);
        let x1 = ((p[0].0.max(p[1].0).max(p[2].0) + 8 >> 4) + 1).min(d.area[2]).min(t.w as i32);
        let lo = lo.max(p[0].1.min(p[1].1).min(p[2].1) + 7 >> 4);
        let hi = hi.min((p[0].1.max(p[1].1).max(p[2].1) + 8 >> 4) + 1);
        if x0 >= x1 || lo >= hi {
            continue;
        }
        let mut e = [Edge::default(); 3];
        for i in 0..3 {
            let (a, b) = (p[(i + 1) % 3], p[(i + 2) % 3]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            // Pixels on an edge belong to one side only.
            let mine = dy < 0 || dy == 0 && dx < 0;
            let at = -(dy as i64) * (8 - a.0) as i64 + dx as i64 * (8 - a.1) as i64;
            e[i] = Edge { a: -dy * 16, b: dx * 16, c: at - !mine as i64 };
        }
        // Planes start at the first corner.
        let f = |p: (i32, i32)| (p.0 as f32 / 16.0, p.1 as f32 / 16.0);
        let (a, b, g) = (f(p[0]), f(p[1]), f(p[2]));
        let (bx, by, cx, cy) = (b.0 - a.0, b.1 - a.1, g.0 - a.0, g.1 - a.1);
        let inv = 1.0 / (area as f32 / 256.0);
        let plane = |i: usize| {
            let (u, v, w) = (o[0][i], o[1][i] - o[0][i], o[2][i] - o[0][i]);
            [(v * cy - w * by) * inv, (w * bx - v * cx) * inv, u]
        };
        (q.c.ox, q.c.oy) = a;
        q.z = plane(2);
        q.offset = match s.offset {
            Some((k, u)) => q.z[0].abs().max(q.z[1].abs()) * k + u / 8_388_608.0,
            None => 0.0,
        };
        if q.shade {
            planes[0] = plane(3);
            for k in 0..n {
                planes[k + 1] = if d.flat.get(k) == Some(&true) { [0.0, 0.0, v[2][HEAD + k]] } else { plane(HEAD + k) };
            }
        }
        q.c.front = if tri.front { !0 } else { 0 };
        q.side = &s.sides[!tri.front as usize];
        let mut y = lo & !7;
        while y < hi {
            let mut x = x0 & !7;
            while x < x1 {
                // A block of 8 by 8 may be all in or all out.
                let mut all = true;
                let mut none = false;
                let mut at = [0i32; 3];
                for i in 0..3 {
                    let v = e[i].a as i64 * x as i64 + e[i].b as i64 * y as i64 + e[i].c;
                    let hi = v + (e[i].a.max(0) as i64 + e[i].b.max(0) as i64) * 7;
                    let lo = v + (e[i].a.min(0) as i64 + e[i].b.min(0) as i64) * 7;
                    none |= hi < 0;
                    all &= lo >= 0;
                    // Far outside the range of the small sums the sign is settled.
                    at[i] = v.clamp(-(1 << 30), 1 << 30) as i32;
                }
                if !none {
                    let whole = x >= x0 && x + 8 <= x1 && y >= lo && y + 8 <= hi;
                    for qy in (0..8).step_by(2) {
                        for qx in (0..8).step_by(2) {
                            let mut m = 15u32;
                            if !all {
                                let mut s = [0i32; 4];
                                for i in 0..3 {
                                    let v = at[i].wrapping_add(e[i].a * qx).wrapping_add(e[i].b * qy);
                                    s[0] |= v;
                                    s[1] |= v.wrapping_add(e[i].a);
                                    s[2] |= v.wrapping_add(e[i].b);
                                    s[3] |= v.wrapping_add(e[i].a).wrapping_add(e[i].b);
                                }
                                m = (0..4).map(|k| ((s[k] >= 0) as u32) << k).sum();
                            }
                            let (px, py) = (x + qx, y + qy);
                            if !whole {
                                if px < x0 {
                                    m &= if px + 1 < x0 { 0 } else { 0b1010 };
                                }
                                if px + 1 >= x1 {
                                    m &= if px >= x1 { 0 } else { 0b0101 };
                                }
                                if py < lo {
                                    m &= if py + 1 < lo { 0 } else { 0b1100 };
                                }
                                if py + 1 >= hi {
                                    m &= if py >= hi { 0 } else { 0b0011 };
                                }
                            }
                            if m != 0 {
                                q.draw(px, py, m, &mut out.0);
                            }
                        }
                    }
                }
                x += 8;
            }
            y += 8;
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Blend {
    Off,
    /// The source times one or its alpha, plus the rest of the target.
    Over(bool),
    Add,
    Any,
}
impl Blend {
    fn of(s: &State) -> Blend {
        if !s.blend {
            return Blend::Off;
        }
        if s.eq != [0x8006; 2] {
            return Blend::Any;
        }
        match s.factor {
            [1, 0x303, 1, 0x303] => Blend::Over(false),
            [0x302, 0x303, 1, 0x303] => Blend::Over(true),
            [1, 1, 1, 1] => Blend::Add,
            _ => Blend::Any,
        }
    }
}
struct Quad<'a> {
    t: &'a Target,
    d: &'a Draw,
    s: &'a State,
    c: Ctx,
    f: Shade,
    z: [f32; 3],
    shade: bool,
    late: bool,
    depth: bool,
    stencil: bool,
    side: &'a Stencil,
    blend: Blend,
    offset: f32,
}
impl Quad<'_> {
    unsafe fn draw(&mut self, x: i32, y: i32, mut m: u32, out: &mut [f32; 132]) {
        let o = y as usize * self.t.w + x as usize;
        let at = [o, o + 1, o + self.t.w, o + self.t.w + 1];
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let (dx, dy) = (fx - self.c.ox, fy - self.c.oy);
        let z = self.z[0] * dx + self.z[1] * dy + self.z[2] + self.offset;
        let mut z = [z, z + self.z[0], z + self.z[1], z + self.z[0] + self.z[1]].map(|v| v.clamp(0.0, 1.0));
        if !self.late {
            m = self.test(&at, &z, m, !self.d.discards);
            if m == 0 {
                return;
            }
        }
        if !self.shade {
            return;
        }
        (self.c.x, self.c.y, self.c.z) = (fx, fy, z);
        (self.f)(&mut self.c);
        if self.d.discards {
            for k in 0..4 {
                m &= !((self.c.kill[k] & 1) << k);
            }
        }
        if self.d.sets_depth {
            z.copy_from_slice(&out[128..132]);
            z = z.map(|v| v.clamp(0.0, 1.0));
        }
        if self.late {
            m = self.test(&at, &z, m, true);
        } else if self.d.discards && self.depth && self.s.depth_write {
            for k in 0..4 {
                if m >> k & 1 == 1 {
                    *self.t.depth.add(at[k]) = z[k];
                }
            }
        }
        if m == 0 || self.s.color_mask == 0 {
            return;
        }
        for (i, p) in self.t.colors.iter().enumerate() {
            let Some(p) = p else { continue };
            let v: [F4; 4] =
                F4::turn(std::array::from_fn(|k| F4::new(*(out.as_ptr().add((i * 4 + k) * 4) as *const [f32; 4]))));
            for k in 0..4 {
                if m >> k & 1 == 1 {
                    self.put(p, at[k], v[k]);
                }
            }
        }
    }
    #[inline(always)]
    unsafe fn put(&self, p: &Plane, at: usize, c: F4) {
        let keep = self.s.color_mask;
        match p.f.store {
            Store::U8 => {
                let d = &mut *(p.at as *mut u32).add(at);
                let (zero, one) = (F4::all(0.0), F4::all(1.0));
                // Zero second, so that NaN becomes 0.
                let mut c = c.max(zero).min(one);
                if self.blend != Blend::Off || p.f.srgb {
                    let mut t = F4::bytes(*d) * F4::all(1.0 / 255.0);
                    if p.f.srgb {
                        t = tone(t, linear);
                    }
                    c = self.mix(c, t);
                    if p.f.srgb {
                        c = tone(c.max(zero).min(one), srgb);
                    }
                }
                let mut v = (c * F4::all(255.0)).pack();
                if p.f.mask & 8 == 0 {
                    v |= 0xff00_0000;
                }
                *d = if keep == 15 {
                    v
                } else {
                    let m = bytes(keep);
                    *d & !m | v & m
                };
            }
            Store::F32 => {
                let d = &mut *(p.at as *mut [f32; 4]).add(at);
                let v = if self.blend == Blend::Off { c } else { self.mix(c, F4::new(*d)) }.get();
                for k in 0..4 {
                    if (keep & p.f.mask) >> k & 1 == 1 {
                        d[k] = v[k];
                    }
                }
            }
            Store::I32 => {
                let d = &mut *(p.at as *mut [u32; 4]).add(at);
                let v = c.get();
                for k in 0..4 {
                    if (keep & p.f.mask) >> k & 1 == 1 {
                        d[k] = v[k].to_bits();
                    }
                }
            }
            Store::Depth => {}
        }
    }
    #[inline(always)]
    fn mix(&self, s: F4, d: F4) -> F4 {
        let one = F4::all(1.0);
        match self.blend {
            Blend::Off => s,
            Blend::Add => s + d,
            Blend::Over(times) => {
                let a = s.alpha();
                let rest = d * (one - a);
                if !times {
                    return s + rest;
                }
                // Alpha itself counts once.
                let f = a.get()[0];
                s * F4::new([f, f, f, 1.0]) + rest
            }
            Blend::Any => {
                let (s, d) = (s.get(), d.get());
                let k = &self.s.constant;
                let f = |f: u32, i: usize| match f {
                    0 => 0.0,
                    1 => 1.0,
                    0x300 => s[i],
                    0x301 => 1.0 - s[i],
                    0x302 => s[3],
                    0x303 => 1.0 - s[3],
                    0x304 => d[3],
                    0x305 => 1.0 - d[3],
                    0x306 => d[i],
                    0x307 => 1.0 - d[i],
                    0x308 if i == 3 => 1.0,
                    0x308 => s[3].min(1.0 - d[3]),
                    0x8001 => k[i],
                    0x8002 => 1.0 - k[i],
                    0x8003 => k[3],
                    _ => 1.0 - k[3],
                };
                F4::new(std::array::from_fn(|i| {
                    let a = (i == 3) as usize;
                    let (p, q) = (s[i] * f(self.s.factor[a * 2], i), d[i] * f(self.s.factor[a * 2 + 1], i));
                    match self.s.eq[a] {
                        0x800A => p - q,
                        0x800B => q - p,
                        0x8007 => s[i].min(d[i]),
                        0x8008 => s[i].max(d[i]),
                        _ => p + q,
                    }
                }))
            }
        }
    }
    /// The depth and stencil tests; returns the pixels that pass.
    #[inline(always)]
    unsafe fn test(&self, at: &[usize; 4], z: &[f32; 4], mut m: u32, write: bool) -> u32 {
        if !self.stencil {
            if !self.depth {
                return m;
            }
            let f = self.s.depth_func;
            let write = write && self.s.depth_write;
            for k in 0..4 {
                if m >> k & 1 == 0 {
                    continue;
                }
                let d = &mut *self.t.depth.add(at[k]);
                if !compare(f, z[k], *d) {
                    m &= !(1 << k);
                } else if write {
                    *d = z[k];
                }
            }
            return m;
        }
        let s = self.side;
        for k in 0..4 {
            if m >> k & 1 == 0 {
                continue;
            }
            let v = &mut *self.t.stencil.add(at[k]);
            let r = s.refv.clamp(0, 255) as u32;
            let ok = {
                let (a, b) = (r & s.mask, *v as u32 & s.mask);
                compare(s.func, a as f32, b as f32)
            };
            let mut op = s.fail;
            if ok {
                let d = self.t.depth;
                let deep = !self.depth || compare(self.s.depth_func, z[k], *d.add(at[k]));
                op = if deep { s.pass } else { s.zfail };
                if deep && self.depth && self.s.depth_write {
                    *d.add(at[k]) = z[k];
                }
                if !deep {
                    m &= !(1 << k);
                }
            } else {
                m &= !(1 << k);
            }
            let n = match op {
                0 => 0,
                0x1E01 => r as u8,
                0x1E02 => v.saturating_add(1),
                0x1E03 => v.saturating_sub(1),
                0x150A => !*v,
                0x8507 => v.wrapping_add(1),
                0x8508 => v.wrapping_sub(1),
                _ => *v,
            };
            let w = s.write as u8;
            *v = *v & !w | n & w;
        }
        m
    }
}
fn tone(c: F4, f: fn(f32) -> f32) -> F4 {
    let c = c.get();
    F4::new([f(c[0]), f(c[1]), f(c[2]), c[3]])
}
