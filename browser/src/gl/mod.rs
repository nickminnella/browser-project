//! WebGL 1 and 2 without a graphics card. `glsl` reads shaders, `code` makes
//! machine code of them, `raster` draws, `tex` stores and reads pictures, and
//! `api` is what pages see. This file holds the state in between.
pub mod api;
mod code;
mod glsl;
mod raster;
mod tex;

use crate::raster::Bitmap;
use glsl::{Dim, Kind, Shader, Ty, B};
use js::jit::{CodeMem, Jit};
use js::value::Value;
use raster::*;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use tex::*;

pub const UNITS: usize = 32;
const ENUM: u32 = 0x500;
const VALUE: u32 = 0x501;
const OPERATION: u32 = 0x502;
const FRAMEBUFFER: u32 = 0x506;

#[derive(Clone, Copy)]
pub struct Options {
    pub alpha: bool,
    pub depth: bool,
    pub stencil: bool,
    pub premultiplied: bool,
    pub preserve: bool,
}
#[derive(Default)]
struct Buffer {
    data: Vec<u8>,
    usage: u32,
    /// Index buffers can't be anything else.
    index: Option<bool>,
}
#[derive(Clone, Copy, PartialEq)]
struct Sampling {
    min: u32,
    mag: u32,
    wrap: [u32; 3],
    lod: (f32, f32),
    mode: u32,
    func: u32,
}
impl Default for Sampling {
    fn default() -> Self {
        Sampling { min: 0x2702, mag: 0x2601, wrap: [0x2901; 3], lod: (-1000.0, 1000.0), mode: 0, func: 0x203 }
    }
}
#[derive(Default)]
struct Texture {
    dim: Option<Dim>,
    levels: Vec<Option<Level>>,
    /// Which faces of each level have been given.
    faces: Vec<u8>,
    s: Sampling,
    base: usize,
    max: usize,
    fixed: Option<usize>,
}
impl Texture {
    fn level(&mut self, n: usize) -> &mut Option<Level> {
        if self.levels.len() <= n {
            self.levels.resize_with(n + 1, || None);
            self.faces.resize(n + 1, 0);
        }
        &mut self.levels[n]
    }
    /// What shaders read, unless the texture is incomplete.
    fn view(&self, s: &Sampling, v2: bool) -> Option<View> {
        let dim = self.dim?;
        let b = if self.fixed.is_some() { self.base.min(self.levels.len().max(1) - 1) } else { self.base };
        let l0 = self.levels.get(b)?.as_ref()?;
        if dim == Dim::Cube && (self.faces[b] != 63 || l0.w != l0.h) {
            return None;
        }
        let mips = s.min >= 0x2700;
        if !v2 && !(l0.w.is_power_of_two() && l0.h.is_power_of_two()) && (mips || s.wrap[..2] != [0x812F; 2]) {
            return None;
        }
        let deep = l0.f.store == Store::Depth;
        let smooth = !(l0.f.store == Store::I32 || deep && s.mode == 0);
        let mip = |l: &Level| Mip { at: l.data.ptr(), w: l.w as i32, h: l.h as i32, d: l.d as i32 };
        let mut v = vec![mip(l0)];
        if mips {
            let big = l0.w.max(l0.h).max(if dim == Dim::D3 { l0.d } else { 1 });
            let last = (b + big.ilog2() as usize).min(self.max.max(b)).min(self.fixed.map_or(99, |n| n - 1));
            for k in b + 1..=last {
                let l = self.levels.get(k)?.as_ref()?;
                let n = k - b;
                if l.w != (l0.w >> n).max(1)
                    || l.h != (l0.h >> n).max(1)
                    || l.f.store != l0.f.store
                    || dim == Dim::Cube && self.faces[k] != 63
                {
                    return None;
                }
                v.push(mip(l));
            }
        }
        let w = |w: u32| match w {
            0x812F => Wrap::Clamp,
            0x8370 => Wrap::Mirror,
            _ => Wrap::Repeat,
        };
        Some(View {
            mips: v,
            dim,
            store: l0.f.store,
            srgb: l0.f.srgb,
            mag: s.mag == 0x2601 && smooth,
            min: s.min & 1 == 1 && smooth,
            mip: match s.min {
                0x2700 | 0x2701 => 1,
                0x2702 | 0x2703 => 2,
                _ => 0,
            },
            wrap: s.wrap.map(w),
            lod: (s.lod.0.max(0.0), s.lod.1.max(s.lod.0.max(0.0))),
            cmp: (s.mode != 0 && deep).then_some(s.func),
        })
    }
}
#[derive(Clone, Copy, PartialEq)]
struct Attach {
    id: u32,
    texture: bool,
    level: usize,
    layer: usize,
}
struct Frame {
    color: [Option<Attach>; 8],
    depth: Option<Attach>,
    stencil: Option<Attach>,
    draw: Vec<u32>,
    read: u32,
}
#[derive(Clone, Copy)]
struct Pointer {
    buffer: u32,
    on: bool,
    size: usize,
    ty: u32,
    norm: bool,
    int: bool,
    stride: usize,
    offset: usize,
    divisor: u32,
}
#[derive(Clone)]
struct Vao {
    p: [Pointer; 16],
    index: u32,
}
impl Default for Vao {
    fn default() -> Self {
        let p = Pointer {
            buffer: 0,
            on: false,
            size: 4,
            ty: 0x1406,
            norm: false,
            int: false,
            stride: 0,
            offset: 0,
            divisor: 0,
        };
        Vao { p: [p; 16], index: 0 }
    }
}
struct Source {
    vertex: bool,
    text: String,
    done: Option<Result<Rc<Shader>, String>>,
}
/// One uniform as pages see it.
pub struct Uniform {
    pub name: String,
    pub ty: Ty,
    pub count: usize,
    /// Its place in uniform memory, in words.
    pub at: usize,
    /// The words of one element.
    pub words: usize,
    /// Block, offset, distance of elements and of columns, and row order.
    pub block: Option<(usize, usize, usize, usize, bool)>,
}
struct BlockInfo {
    name: String,
    size: usize,
    binding: usize,
    used: [bool; 2],
}
struct Linked {
    code: [*const u8; 2],
    _mem: Rc<CodeMem>,
    data: Rc<Vec<u32>>,
    uniforms: Vec<Uniform>,
    blocks: Vec<BlockInfo>,
    /// Name, type, location, and whether shaders read integers.
    attrs: Vec<(String, Ty, usize)>,
    /// Samplers: word in uniform memory, and kind.
    samplers: Vec<(usize, glsl::Sampler)>,
    comps: usize,
    flat: Vec<bool>,
    discards: bool,
    sets_depth: bool,
    outs: Vec<(String, u32)>,
    /// Captured varyings: name, type, first output, words.
    feedback: Vec<(String, Ty, usize)>,
}
#[derive(Default)]
struct Program {
    shaders: [u32; 2],
    bound: HashMap<String, usize>,
    captures: (Vec<String>, u32),
    linked: Option<Linked>,
    log: String,
    /// Uniform index and element of each location handed out.
    places: Vec<(usize, usize)>,
}
enum Thing {
    Buffer(Buffer),
    Texture(Texture),
    Frame(Box<Frame>),
    Render(Option<Level>),
    Shader(Source),
    Program(Box<Program>),
    Vao(Box<Vao>),
    Sampler(Sampling),
    Query(u32),
    Sync,
    Feedback,
}
#[derive(Default)]
struct Feedback {
    on: bool,
    paused: bool,
    mode: u32,
    at: usize,
}
pub struct Gl {
    pub v2: bool,
    pub opts: Options,
    things: HashMap<u32, Thing>,
    /// The objects pages hold for them.
    pub wraps: HashMap<u32, Value>,
    pub extensions: HashMap<&'static str, Value>,
    canvas: u64,
    next: u32,
    error: u32,
    lost: bool,
    color: Level,
    deep: Level,
    /// The last picture shown, and whether something changed since.
    shown: Option<Rc<Bitmap>>,
    stale: bool,
    /// Shown already, so that drawing starts anew.
    spent: bool,
    batch: Vec<Cmd>,
    weight: usize,
    jit: Option<Jit>,
    s: State,
    scissor: Option<Rect>,
    scissor_box: Rect,
    culling: bool,
    cull_face: u32,
    offset_on: bool,
    offset: (f32, f32),
    clear: ([f32; 4], f32, i32),
    unpack: Unpack,
    pack: Unpack,
    program: u32,
    vao: u32,
    vao0: Vao,
    values: [[u32; 4]; 16],
    int_values: [bool; 16],
    array: u32,
    /// Other buffer targets of version 2, by their number.
    targets: BTreeMap<u32, u32>,
    ubo: Vec<(u32, usize, usize)>,
    tfo: Vec<(u32, usize, usize)>,
    feedback: Feedback,
    unit: usize,
    units: [[u32; 4]; UNITS],
    samplers: [u32; UNITS],
    draw: u32,
    read: u32,
    render: u32,
    read_buffer: u32,
    draw_buffer: u32,
    query: BTreeMap<u32, u32>,
    pub caps: HashMap<u32, bool>,
}
macro_rules! thing {
    ($n:ident, $m:ident, $k:ident, $t:ty) => {
        #[allow(dead_code)]
        fn $n(&self, i: u32) -> Option<&$t> {
            match self.things.get(&i) {
                Some(Thing::$k(t)) => Some(t),
                _ => None,
            }
        }
        #[allow(dead_code)]
        fn $m(&mut self, i: u32) -> Option<&mut $t> {
            match self.things.get_mut(&i) {
                Some(Thing::$k(t)) => Some(t),
                _ => None,
            }
        }
    };
}
impl Gl {
    thing!(buffer, buffer_mut, Buffer, Buffer);
    thing!(texture, texture_mut, Texture, Texture);
    thing!(frame_of, frame_mut, Frame, Frame);
    thing!(render_of, render_mut, Render, Option<Level>);
    thing!(shader, shader_mut, Shader, Source);
    thing!(prog, prog_mut, Program, Program);
    thing!(sampler, sampler_mut, Sampler, Sampling);
    pub fn new(canvas: u64, w: i32, h: i32, v2: bool, opts: Options) -> Gl {
        let (w, h) = (w.clamp(1, 8192) as usize, h.clamp(1, 8192) as usize);
        let side = Stencil { func: 0x207, refv: 0, mask: !0, write: !0, fail: 0x1E00, zfail: 0x1E00, pass: 0x1E00 };
        let up = Unpack { flip: false, premul: false, align: 4, row: 0, height: 0, skip: (0, 0, 0) };
        let mut g = Gl {
            v2,
            opts,
            things: HashMap::new(),
            wraps: HashMap::new(),
            extensions: HashMap::new(),
            canvas,
            next: 1,
            error: 0,
            lost: false,
            color: Level::new(0, 0, 1, format(0x8058, 0).unwrap()),
            deep: Level::new(0, 0, 1, format(0x88F0, 0).unwrap()),
            shown: None,
            stale: true,
            spent: false,
            batch: vec![],
            weight: 0,
            jit: Jit::new(),
            s: State {
                depth: false,
                depth_func: 0x201,
                depth_write: true,
                blend: false,
                eq: [0x8006; 2],
                factor: [1, 0, 1, 0],
                constant: [0.0; 4],
                color_mask: 15,
                stencil: false,
                sides: [side; 2],
                cull: 0,
                cw: false,
                offset: None,
                viewport: [0, 0, w as i32, h as i32],
                range: (0.0, 1.0),
                line: 1.0,
            },
            scissor: None,
            scissor_box: [0, 0, w as i32, h as i32],
            culling: false,
            cull_face: 0x405,
            offset_on: false,
            offset: (0.0, 0.0),
            clear: ([0.0; 4], 1.0, 0),
            unpack: up,
            pack: up,
            program: 0,
            vao: 0,
            vao0: Vao::default(),
            values: [[0, 0, 0, 1f32.to_bits()]; 16],
            int_values: [false; 16],
            array: 0,
            targets: BTreeMap::new(),
            ubo: vec![(0, 0, 0); 72],
            tfo: vec![(0, 0, 0); 4],
            feedback: Feedback::default(),
            unit: 0,
            units: [[0; 4]; UNITS],
            samplers: [0; UNITS],
            draw: 0,
            read: 0,
            render: 0,
            read_buffer: 0x405,
            draw_buffer: 0x405,
            query: BTreeMap::new(),
            caps: HashMap::from([(0xBD0, true)]),
        };
        g.resize(w as i32, h as i32);
        g
    }
    pub fn resize(&mut self, w: i32, h: i32) {
        self.batch.clear();
        self.weight = 0;
        let (w, h) = (w.clamp(1, 8192) as usize, h.clamp(1, 8192) as usize);
        let f = Format { mask: if self.opts.alpha { 15 } else { 7 }, ..format(0x8058, 0).unwrap() };
        self.color = Level::new(w, h, 1, f);
        self.deep = if self.opts.depth || self.opts.stencil {
            let id = if self.opts.stencil { 0x88F0 } else { 0x81A6 };
            Level::new(w, h, 1, format(id, 0).unwrap())
        } else {
            Level::new(0, 0, 1, format(0x81A6, 0).unwrap())
        };
        self.wipe();
        self.stale = true;
        self.spent = false;
    }
    fn wipe(&mut self) {
        if let Data::U8(v) = &mut self.color.data {
            v.fill(if self.opts.alpha { 0 } else { 0xff00_0000 });
        }
        if let Data::Depth(v) = &mut self.deep.data {
            v.fill(1.0);
        }
        self.deep.stencil.fill(0);
    }
    pub fn size(&self) -> (usize, usize) {
        (self.color.w, self.color.h)
    }
    fn fail(&mut self, e: u32) {
        if self.error == 0 {
            self.error = e;
        }
    }
    fn add(&mut self, t: Thing) -> u32 {
        let i = self.next;
        self.next += 1;
        self.things.insert(i, t);
        i
    }
    fn vao(&mut self) -> &mut Vao {
        match self.things.get_mut(&self.vao) {
            Some(Thing::Vao(v)) => v,
            _ => &mut self.vao0,
        }
    }
    /// The picture for the page, as it is composited.
    pub fn picture(&mut self) -> Rc<Bitmap> {
        self.flush();
        if let (false, Some(s)) = (self.stale, &self.shown) {
            return s.clone();
        }
        let Data::U8(v) = &self.color.data else { unreachable!() };
        let (w, h) = self.size();
        // The old picture's memory serves again.
        let mut px = match self.shown.take().map(Rc::try_unwrap) {
            Some(Ok(b)) if b.px.len() == w * h => b.px,
            _ => vec![0; w * h],
        };
        let mul = self.opts.alpha && !self.opts.premultiplied;
        for (y, o) in px.chunks_exact_mut(w).enumerate() {
            for (o, s) in o.iter_mut().zip(&v[(h - 1 - y) * w..]) {
                *o = *s;
                let a = s >> 24;
                if a != 255 {
                    let [r, g, b, _] = s.to_le_bytes();
                    let f = |c: u8| if mul { (c as u32 * a + 127) / 255 } else { (c as u32).min(a) };
                    *o = f(r) | f(g) << 8 | f(b) << 16 | a << 24;
                }
            }
        }
        let b = Rc::new(Bitmap { w: w as u32, h: h as u32, px });
        self.shown = Some(b.clone());
        self.stale = false;
        b
    }
    /// The page was painted: the next drawing starts with an empty buffer.
    pub fn painted(&mut self) {
        self.spent = !self.opts.preserve;
    }
    /// Before something is drawn on the canvas itself.
    fn touch(&mut self) {
        if self.draw != 0 {
            return;
        }
        if std::mem::take(&mut self.spent) {
            self.batch.clear();
            self.weight = 0;
            self.wipe();
        }
        self.stale = true;
        crate::page::pg().repaint = true;
    }
    // -- framebuffers --
    fn level_of(&self, a: &Attach) -> Option<&Level> {
        if a.texture {
            self.texture(a.id)?.levels.get(a.level)?.as_ref()
        } else {
            self.render_of(a.id)?.as_ref()
        }
    }
    fn status(&self, f: u32) -> u32 {
        let Some(f) = self.frame_of(f) else { return 0x8CD5 };
        let mut size = None;
        let all = f.color.iter().enumerate().map(|(i, a)| (i, a)).chain([(8, &f.depth), (9, &f.stencil)]);
        for (i, a) in all {
            let Some(a) = a else { continue };
            let Some(l) = self.level_of(a) else { return 0x8CD6 };
            let ok = match i {
                0..=7 => l.f.store != Store::Depth,
                8 => l.f.store == Store::Depth && l.f.mask != 0,
                _ => l.f.stencil,
            };
            if !ok || l.w == 0 || l.h == 0 || a.layer >= l.d {
                return 0x8CD6;
            }
            if *size.get_or_insert((l.w, l.h)) != (l.w, l.h) && !self.v2 {
                return 0x8CD9;
            }
        }
        if size.is_none() {
            return 0x8CD7;
        }
        0x8CD5
    }
    fn plane(&self, a: &Attach) -> Option<(Plane, usize, usize)> {
        let l = self.level_of(a)?;
        let px = match l.f.store {
            Store::U8 | Store::Depth => 4,
            _ => 16,
        };
        let at = unsafe { l.data.ptr().add(a.layer * l.w * l.h * px) } as *mut u8;
        Some((Plane { at, f: l.f }, l.w, l.h))
    }
    fn target(&self) -> Target {
        let Some(f) = self.frame_of(self.draw) else {
            let has = self.deep.w > 0;
            return Target {
                w: self.color.w,
                h: self.color.h,
                colors: vec![
                    (self.draw_buffer != 0).then_some(Plane { at: self.color.data.ptr() as *mut u8, f: self.color.f })
                ],
                depth: if has && self.opts.depth { self.deep.data.ptr() as *mut f32 } else { std::ptr::null_mut() },
                stencil: if self.opts.stencil { self.deep.stencil.as_ptr() as *mut u8 } else { std::ptr::null_mut() },
            };
        };
        let (mut w, mut h) = (usize::MAX, usize::MAX);
        let mut see = |a: &Option<Attach>| {
            let (p, x, y) = self.plane(a.as_ref()?)?;
            (w, h) = (w.min(x), h.min(y));
            Some(p)
        };
        let mut colors = vec![];
        for (i, d) in f.draw.iter().enumerate() {
            let p = see(&f.color[i]);
            colors.push(if *d == 0 { None } else { p });
        }
        let depth = see(&f.depth).map_or(std::ptr::null_mut(), |p| p.at as *mut f32);
        let stencil = f.stencil.as_ref().and_then(|a| {
            let l = self.level_of(a)?;
            Some(unsafe { l.stencil.as_ptr().add(a.layer * l.w * l.h) } as *mut u8)
        });
        Target { w, h, colors, depth, stencil: stencil.unwrap_or(std::ptr::null_mut()) }
    }
    /// Draws what was collected.
    pub fn flush(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        let b = std::mem::take(&mut self.batch);
        self.weight = 0;
        raster::flush(&self.target(), &b);
    }
    fn area(&self, w: usize, h: usize) -> Rect {
        let a = [0, 0, w as i32, h as i32];
        match self.scissor {
            Some(s) => {
                [s[0].max(0), s[1].max(0), s[0].saturating_add(s[2]).min(a[2]), s[1].saturating_add(s[3]).min(a[3])]
            }
            None => a,
        }
    }
    fn clear_now(&mut self, colors: Vec<(usize, Clear)>, depth: Option<f32>, stencil: Option<u8>) {
        if self.status(self.draw) != 0x8CD5 {
            return self.fail(FRAMEBUFFER);
        }
        self.touch();
        let t = self.target();
        let area = self.area(t.w, t.h);
        // What is covered completely need not be drawn before.
        if area == [0, 0, t.w as i32, t.h as i32]
            && self.s.color_mask == 15
            && t.colors.len() <= colors.len()
            && (t.depth.is_null() || depth.is_some() && self.s.depth_write)
            && t.stencil.is_null()
        {
            self.batch.clear();
            self.weight = 0;
        }
        self.batch.push(Cmd::Clear {
            area,
            colors,
            mask: self.s.color_mask,
            depth: depth.filter(|_| self.s.depth_write),
            stencil: stencil.map(|s| (s, self.s.sides[0].write as u8)),
        });
    }
    // -- drawing --
    fn draw(&mut self, mode: u32, first: usize, n: usize, index: Option<(u32, usize)>, times: usize) {
        if mode > 6 {
            return self.fail(ENUM);
        }
        if self.status(self.draw) != 0x8CD5 {
            return self.fail(FRAMEBUFFER);
        }
        if self.prog(self.program).is_none_or(|p| p.linked.is_none()) {
            return self.fail(OPERATION);
        }
        let vao = self.vao().clone();
        // Indices, and the highest vertex used.
        let mut ids = None;
        let mut top = (first + n).saturating_sub(1);
        let mut low = first;
        if let Some((ty, at)) = index {
            let size = match ty {
                0x1401 => 1,
                0x1403 => 2,
                0x1405 => 4,
                _ => return self.fail(ENUM),
            };
            let Some(b) = self.buffer(vao.index) else { return self.fail(OPERATION) };
            if at % size != 0 {
                return self.fail(OPERATION);
            }
            let Some(b) = b.data.get(at..at + n * size) else { return self.fail(OPERATION) };
            let v2 = self.v2;
            let mut v: Vec<u32> = match size {
                1 => b.iter().map(|b| if v2 && *b == 255 { !0 } else { *b as u32 }).collect(),
                2 => b
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .map(|b| if v2 && b == 0xffff { !0 } else { b as u32 })
                    .collect(),
                _ => b.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect(),
            };
            if !v2 {
                v.iter_mut().filter(|v| **v == !0).for_each(|v| *v -= 1);
            }
            (low, top) = (usize::MAX, 0);
            for i in v.iter().filter(|i| **i != !0) {
                (low, top) = (low.min(*i as usize), top.max(*i as usize));
            }
            if low == usize::MAX {
                return;
            }
            ids = Some(v);
        }
        if n == 0 || times == 0 {
            return;
        }
        let Some(p) = self.prog(self.program).and_then(|p| p.linked.as_ref()) else { return };
        let mut attrs: [Option<Attr>; 16] = [None; 16];
        for (_, t, l) in &p.attrs {
            let cols = if let Ty::M(c, _) = t { *c as usize } else { 1 };
            for l in *l..(*l + cols).min(16) {
                let q = &vao.p[l];
                if !q.on {
                    attrs[l] = Some(Attr {
                        at: std::ptr::null(),
                        size: 4,
                        ty: 0,
                        norm: false,
                        int: self.int_values[l],
                        stride: 0,
                        divisor: 0,
                        value: self.values[l],
                    });
                    continue;
                }
                let Some(b) = self.buffer(q.buffer) else { return self.fail(OPERATION) };
                let px = type_size(q.ty, q.size);
                let stride = if q.stride == 0 { px } else { q.stride };
                let last = if q.divisor > 0 { (times - 1) / q.divisor as usize } else { top };
                if q.offset + last * stride + px > b.data.len() {
                    return self.fail(OPERATION);
                }
                attrs[l] = Some(Attr {
                    at: unsafe { b.data.as_ptr().add(q.offset) },
                    size: q.size,
                    ty: q.ty,
                    norm: q.norm,
                    int: q.int,
                    stride,
                    divisor: q.divisor,
                    value: [0; 4],
                });
            }
        }
        // Textures.
        let mut views: Vec<(usize, View)> = vec![];
        for (at, s) in &p.samplers {
            let u = p.data[*at] as usize % UNITS;
            if views.iter().any(|v| v.0 == u) {
                continue;
            }
            let t = self.units[u][s.dim as usize];
            let Some(t) = self.texture(t) else { continue };
            let s = self.sampler(self.samplers[u]).unwrap_or(&t.s);
            if let Some(v) = t.view(s, self.v2) {
                views.push((u, v));
            }
        }
        // Uniform blocks.
        let mut blocks = vec![];
        for b in &p.blocks {
            let (id, at, n) = self.ubo[b.binding];
            let Some(u) = self.buffer(id) else { return self.fail(OPERATION) };
            let end = if n == 0 { u.data.len() } else { (at + n).min(u.data.len()) };
            if end < at + b.size {
                return self.fail(OPERATION);
            }
            blocks.push(u.data[at..at + b.size].to_vec());
        }
        let mut s = self.s;
        s.cull = if self.culling { self.cull_face } else { 0 };
        s.offset = self.offset_on.then_some(self.offset);
        let t = self.target();
        let vp = s.viewport;
        let mut area = self.area(t.w, t.h);
        if mode > 3 {
            area = [
                area[0].max(vp[0]),
                area[1].max(vp[1]),
                area[2].min(vp[0].saturating_add(vp[2])),
                area[3].min(vp[1].saturating_add(vp[3])),
            ];
        }
        let list: Vec<(*const u8, usize)> = blocks.iter().map(|b| (b.as_ptr(), b.len())).collect();
        let mut at: [*const View; 32] = [std::ptr::null(); 32];
        for (u, v) in &views {
            at[*u] = v;
        }
        // Every vertex is shaded once, however often it is used.
        let mut unique = vec![];
        let mut lookup = HashMap::new();
        let span = top - low + 1;
        if let Some(v) = ids.as_ref().filter(|v| span > v.len() * 3) {
            for i in v.iter().filter(|i| **i != !0) {
                lookup.entry(*i).or_insert_with(|| {
                    unique.push(*i);
                    unique.len() - 1
                });
            }
        }
        let input = Input { code: p.code[0], uniforms: &p.data, blocks: &list, views: &at, attrs: &attrs };
        let comps = p.comps;
        let shaded = if unique.is_empty() { span } else { unique.len() };
        let corner = |i: usize| match &ids {
            None => Some(i),
            Some(v) if v[i] == !0 => None,
            Some(v) if unique.is_empty() => Some(v[i] as usize - low),
            Some(v) => Some(lookup[&v[i]]),
        };
        let raws: Vec<Vec<f32>> = (0..times).map(|t| input.shade(&unique, low, shaded, t, comps)).collect();
        // Without varyings to capture this costs nothing.
        let caught: Vec<(usize, usize)> = if self.feedback.on && !self.feedback.paused {
            p.feedback.iter().map(|f| (f.2, f.1.size())).collect()
        } else {
            vec![]
        };
        let mut d = Draw::new(p.code[1], p.data.clone(), blocks, vec![], s, area, comps, p.flat.clone());
        d.discards = p.discards;
        d.sets_depth = p.sets_depth;
        d.point = mode == 0;
        if !caught.is_empty() {
            self.capture(&raws, comps, n, &corner, &caught);
        }
        if self.caps.get(&0x8C89) != Some(&true) && area[0] < area[2] && area[1] < area[3] {
            for r in raws {
                d.assemble(r, mode, n, corner);
            }
        }
        d.views = views;
        if d.is_empty() {
            return;
        }
        if !self.query.is_empty() {
            let q = self.query.clone();
            for (t, q) in q {
                if matches!(t, 0x8C2F | 0x8D6A) {
                    self.things.insert(q, Thing::Query(1));
                }
            }
        }
        self.touch();
        self.weight += d.weight();
        self.batch.push(Cmd::Draw(Box::new(d)));
        // Large pictures are worked off before they take too much memory.
        if self.weight > 3 << 20 {
            self.flush();
        }
    }
    fn capture(
        &mut self,
        raws: &[Vec<f32>],
        comps: usize,
        n: usize,
        corner: &dyn Fn(usize) -> Option<usize>,
        what: &[(usize, usize)],
    ) {
        let st = 5 + comps;
        let apart = self.prog(self.program).is_some_and(|p| p.captures.1 == 0x8C8D);
        let total: usize = what.iter().map(|w| w.1).sum();
        let mut at = self.feedback.at;
        for r in raws {
            for i in 0..n {
                let Some(k) = corner(i) else { continue };
                let v = &r[k * st..];
                let mut o = 0;
                for (b, (from, len)) in what.iter().enumerate() {
                    let (slot, pos) = if apart { (b, at * len) } else { (0, at * total + o) };
                    o += len;
                    let (id, off, size) = self.tfo[slot];
                    let Some(b) = self.buffer_mut(id) else { continue };
                    for q in 0..*len {
                        let p = (pos + q) * 4;
                        if size != 0 && p + 4 > size {
                            break;
                        }
                        if let Some(d) = b.data.get_mut(off + p..off + p + 4) {
                            d.copy_from_slice(&v[from + q].to_bits().to_le_bytes());
                        }
                    }
                }
                at += 1;
            }
        }
        self.feedback.at = at;
        if let Some(q) = self.query.get(&0x8C88).copied() {
            let old = if let Some(Thing::Query(n)) = self.things.get(&q) { *n } else { 0 };
            let per = [1, 2, 0, 0, 3][self.feedback.mode.min(4) as usize].max(1);
            self.things.insert(q, Thing::Query(old + (n * raws.len()) as u32 / per));
        }
    }
    // -- programs --
    fn compile(&mut self, i: u32) {
        let Some(s) = self.shader_mut(i) else { return };
        s.done = Some(glsl::compile(&s.text, s.vertex, 8).map(Rc::new));
    }
    fn link(&mut self, i: u32) {
        self.flush();
        let Some(p) = self.prog(i) else { return };
        let sh = p.shaders.map(|s| self.shader(s).and_then(|s| s.done.as_ref()?.as_ref().ok().cloned()));
        let r = match sh {
            [Some(v), Some(f)] => {
                let (bound, cap) = (p.bound.clone(), p.captures.0.clone());
                match &mut self.jit {
                    Some(j) => link(j, &v, &f, &bound, &cap),
                    None => Err("no code can be made on this processor".into()),
                }
            }
            _ => Err("Missing or uncompiled shader.".into()),
        };
        let p = self.prog_mut(i).unwrap();
        p.places.clear();
        match r {
            Ok(l) => (p.linked, p.log) = (Some(l), String::new()),
            Err(e) => (p.linked, p.log) = (None, e),
        }
    }
}
fn type_size(ty: u32, n: usize) -> usize {
    match ty {
        0x1400 | 0x1401 => n,
        0x1402 | 0x1403 | 0x140B => n * 2,
        0x8368 | 0x8D9F => 4,
        _ => n * 4,
    }
}
/// Lists what pages can set in a uniform.
fn expand(name: String, t: &Ty, at: &mut usize, out: &mut Vec<Uniform>) {
    match t {
        Ty::St(s) => s.fields.iter().for_each(|f| expand(format!("{name}.{}", f.0), &f.1, at, out)),
        Ty::A(e, n) if matches!(**e, Ty::St(_) | Ty::A(..)) => {
            (0..*n).for_each(|i| expand(format!("{name}[{i}]"), e, at, out));
        }
        Ty::A(e, n) => {
            out.push(Uniform {
                name: format!("{name}[0]"),
                ty: (**e).clone(),
                count: *n as usize,
                at: *at,
                words: e.size(),
                block: None,
            });
            *at += t.size();
        }
        t => {
            out.push(Uniform { name, ty: t.clone(), count: 1, at: *at, words: t.size(), block: None });
            *at += t.size();
        }
    }
}
fn expand_block(name: String, t: &Ty, at: usize, row: bool, b: usize, out: &mut Vec<Uniform>) {
    let mut push = |name: String, ty: &Ty, count: usize, step: usize| {
        let m = if matches!(ty, Ty::M(..)) { 16 } else { 0 };
        out.push(Uniform { name, ty: ty.clone(), count, at: 0, words: 0, block: Some((b, at, step, m, row)) });
    };
    match t {
        Ty::St(s) => {
            let mut o = at;
            for f in &s.fields {
                let (a, n) = glsl::std140(&f.1, row);
                o = o.next_multiple_of(a);
                expand_block(format!("{name}.{}", f.0), &f.1, o, row, b, out);
                o += n;
            }
        }
        Ty::A(e, n) => {
            let st = glsl::std140(t, row).1 / *n as usize;
            if matches!(**e, Ty::St(_) | Ty::A(..)) {
                (0..*n as usize).for_each(|i| expand_block(format!("{name}[{i}]"), e, at + i * st, row, b, out));
            } else {
                push(format!("{name}[0]"), e, *n as usize, st);
            }
        }
        t => push(name, t, 1, 0),
    }
}
fn link(
    j: &mut Jit,
    v: &Shader,
    f: &Shader,
    bound: &HashMap<String, usize>,
    captures: &[String],
) -> Result<Linked, String> {
    if v.es3 != f.es3 {
        return Err("Versions of the vertex and fragment shader do not match.".into());
    }
    let mut lay = [code::Layout::default(), code::Layout::default()];
    let mut uniforms: Vec<Uniform> = vec![];
    let mut data: Vec<u32> = vec![];
    let mut names: HashMap<&str, (usize, &Ty)> = HashMap::new();
    let mut samplers = vec![];
    let mut blocks: Vec<BlockInfo> = vec![];
    for (k, s) in [v, f].into_iter().enumerate() {
        for i in &s.uniforms {
            let u = &s.vars[*i];
            if !u.used {
                lay[k].uniforms.push(0);
                continue;
            }
            if let Some((at, t)) = names.get(&u.name[..]) {
                if **t != u.ty {
                    return Err(format!("Types of uniform '{}' differ between VERTEX and FRAGMENT shaders.", u.name));
                }
                lay[k].uniforms.push(*at);
                continue;
            }
            let at = data.len();
            data.resize(at + u.ty.size(), 0);
            names.insert(&u.name, (at, &u.ty));
            lay[k].uniforms.push(at);
            let (mut q, n) = (at, uniforms.len());
            expand(u.name.clone(), &u.ty, &mut q, &mut uniforms);
            for u in &uniforms[n..] {
                if let Ty::S(s) = u.ty {
                    samplers.extend((0..u.count).map(|i| (u.at + i, s)));
                }
            }
        }
        for b in &s.blocks {
            let old = blocks.iter().position(|o| o.name == b.name || o.name == format!("{}[0]", b.name));
            if let Some(o) = old {
                if blocks[o].size != b.size {
                    return Err(format!("Interface block '{}' differs between shaders.", b.name));
                }
                (0..b.count as usize).for_each(|i| blocks[o + i].used[k] = true);
                lay[k].blocks.push(o);
                continue;
            }
            let at = blocks.len();
            lay[k].blocks.push(at);
            for i in 0..b.count {
                let mut used = [false; 2];
                used[k] = true;
                let name = if b.count > 1 { format!("{}[{i}]", b.name) } else { b.name.clone() };
                blocks.push(BlockInfo { name, size: b.size, binding: 0, used });
                for (f, m) in b.ty.fields.iter().zip(&b.members) {
                    let n = if b.inst.is_some() { format!("{}.{}", b.name, f.0) } else { f.0.clone() };
                    expand_block(n, &f.1, m.0, m.1, at + i as usize, &mut uniforms);
                }
            }
        }
    }
    // Attributes: first those with a wish, then the rest.
    let mut attrs = vec![];
    let mut taken = [false; 16];
    let list: Vec<_> = v.vars.iter().enumerate().filter(|a| a.1.kind == Kind::Attr && a.1.used).collect();
    for pass in 0..2 {
        for (i, a) in &list {
            let wish = if a.loc >= 0 { Some(a.loc as usize) } else { bound.get(&a.name).copied() };
            if wish.is_some() != (pass == 0) {
                continue;
            }
            let n = if let Ty::M(c, _) = a.ty { c as usize } else { 1 };
            let l = wish
                .or_else(|| (0..=16 - n).find(|l| !taken[*l..*l + n].contains(&true)))
                .filter(|l| l + n <= 16)
                .ok_or("Too many attributes.")?;
            taken[l..l + n].fill(true);
            lay[0].attrs.insert(*i, l);
            attrs.push((a.name.clone(), a.ty.clone(), l));
        }
    }
    // Varyings the fragment shader reads, or somebody captures.
    let mut comps = 0;
    let mut flat = vec![];
    let mut feedback = vec![];
    for (i, x) in f.vars.iter().enumerate().filter(|x| x.1.kind == Kind::VaryIn && x.1.used) {
        let Some((o, y)) = v.vars.iter().enumerate().find(|y| y.1.kind == Kind::VaryOut && y.1.name == x.name) else {
            return Err(format!("FRAGMENT varying {} does not match any VERTEX varying", x.name));
        };
        if y.ty != x.ty {
            return Err(format!("Types of varying '{}' differ between VERTEX and FRAGMENT shaders.", x.name));
        }
        lay[0].vary.insert(o, comps);
        lay[1].vary.insert(i, comps);
        let n = x.ty.size();
        comps += n;
        flat.extend(std::iter::repeat_n(x.flat, n));
    }
    for c in captures {
        if c == "gl_Position" {
            feedback.push((c.clone(), Ty::V(B::F, 4), 0));
            continue;
        }
        let Some((o, y)) = v.vars.iter().enumerate().find(|y| y.1.kind == Kind::VaryOut && y.1.name == *c) else {
            return Err(format!("Transform feedback varying '{c}' not found."));
        };
        let at = *lay[0].vary.entry(o).or_insert_with(|| {
            let a = comps;
            comps += y.ty.size();
            flat.extend(std::iter::repeat_n(true, y.ty.size()));
            a
        });
        feedback.push((c.clone(), y.ty.clone(), 5 + at));
    }
    if comps > 124 {
        return Err("Too many varyings.".into());
    }
    j.mem = Rc::default();
    let mut codes = [std::ptr::null(); 2];
    for (k, s) in [v, f].into_iter().enumerate() {
        lay[k].comps = comps;
        lay[k].data = std::mem::take(&mut data);
        let r = code::generate(j, s, &mut lay[k]);
        data = std::mem::take(&mut lay[k].data);
        codes[k] = r?;
    }
    let outs = f
        .vars
        .iter()
        .filter_map(|v| match v.kind {
            Kind::Out(l) => Some((v.name.clone(), l)),
            _ => None,
        })
        .collect();
    Ok(Linked {
        code: codes,
        _mem: j.mem.clone(),
        data: Rc::new(data),
        uniforms,
        blocks,
        attrs,
        samplers,
        comps,
        flat,
        discards: f.discards,
        sets_depth: f.vars.iter().any(|v| v.kind == Kind::Built(glsl::Built::FragDepth) && v.written),
        outs,
        feedback,
    })
}
