//! Machine code for shaders. Every value holds four pixels or vertices, so a
//! branch runs with a mask of the ones that take it. All functions are
//! inlined, and variables become registers unless something indexes them.
use super::glsl::*;
use js::jit::cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use js::jit::cranelift_codegen::ir::immediates::V128Imm;
use js::jit::cranelift_codegen::ir::{
    types::*, AbiParam, Block as Bb, Endianness, InstBuilder, MemFlagsData as MemFlags, SigRef, Signature,
    StackSlotData, StackSlotKind, Value,
};
use js::jit::cranelift_codegen::isa::CallConv;
use js::jit::cranelift_frontend::{FunctionBuilder, Variable};
use js::jit::Jit;
use std::collections::HashMap;
use std::mem::offset_of;

/// What a shader works on: four pixels or vertices.
#[repr(C, align(16))]
pub struct Ctx {
    pub uniforms: *const u32,
    pub blocks: *const (*const u8, usize),
    pub tex: *const *const super::tex::View,
    /// Attributes per location, or the planes of the varyings.
    pub input: *const f32,
    pub out: *mut f32,
    /// The first pixel's centre, and where the planes start.
    pub x: f32,
    pub y: f32,
    pub ox: f32,
    pub oy: f32,
    pub front: u32,
    pub instance: i32,
    pub id: [i32; 4],
    pub kill: [u32; 4],
    pub z: [f32; 4],
}
/// Where a linked program keeps things.
#[derive(Default)]
pub struct Layout {
    /// Start of each uniform, in words.
    pub uniforms: Vec<usize>,
    /// Initial uniform memory; constant arrays are added behind it.
    pub data: Vec<u32>,
    pub attrs: HashMap<Id, usize>,
    /// First component of each varying.
    pub vary: HashMap<Id, usize>,
    pub blocks: Vec<usize>,
    /// The number of varying components.
    pub comps: usize,
}
const LOC: MemFlags = MemFlags::new().with_aligned(true).with_notrap();
const RO: MemFlags = LOC.with_readonly(true).with_can_move(true);
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sp {
    Local(js::jit::cranelift_codegen::ir::StackSlot),
    Uniform,
    Block(usize),
}
#[derive(Clone)]
enum P {
    Vars(Vec<Variable>, usize),
    /// Byte offsets of the scalars, plus offsets per lane (maybe all equal).
    Mem(Sp, Vec<(i32, B)>, Option<(Value, bool)>, usize),
    Vals(Vec<Value>),
    Pick(Vec<P>, Value),
}
struct Frame {
    ret: Variable,
    returned: bool,
    val: Vec<Variable>,
    loops: Vec<Loop>,
}
struct Loop {
    brk: Variable,
    broke: bool,
    cont: Variable,
    went: bool,
}
struct Gen<'a, 'b> {
    b: FunctionBuilder<'a>,
    sh: &'b Shader,
    l: &'b mut Layout,
    ctx: Value,
    uni: Value,
    vars: HashMap<Id, P>,
    /// Loop counters of unrolled loops.
    known: HashMap<Id, u32>,
    arrays: HashMap<Id, usize>,
    mask: Option<Value>,
    depth: usize,
    jumps: usize,
    kill: Option<Variable>,
    frames: Vec<Frame>,
    calls: usize,
    size: usize,
    sig: SigRef,
    ptr: Type,
}
type Vs = Vec<Value>;
const TOO_BIG: &str = "ERROR: 0:0: '' : shader is too complex";

/// Compiles a shader into a function that takes a [`Ctx`].
pub fn generate(j: &mut Jit, sh: &Shader, l: &mut Layout) -> R<*const u8> {
    let ptr = j.isa.pointer_type();
    let conf = j.isa.frontend_config();
    let conv = CallConv::triple_default(j.isa.triple());
    let mut s = Signature::new(conv);
    s.params.push(AbiParam::new(ptr));
    j.ctx.func.signature = s;
    let mut b = FunctionBuilder::new(&mut j.ctx.func, &mut j.fctx);
    let mut s = Signature::new(conv);
    for t in [ptr, I32, I32, ptr, ptr] {
        s.params.push(AbiParam::new(t));
    }
    let sig = b.import_signature(s);
    let e = b.create_block();
    b.append_block_params_for_function_params(e);
    b.switch_to_block(e);
    b.seal_block(e);
    let ctx = b.block_params(e)[0];
    let uni = b.ins().load(ptr, RO, ctx, offset_of!(Ctx, uniforms) as i32);
    let mut g = Gen {
        b,
        sh,
        l,
        ctx,
        uni,
        vars: HashMap::new(),
        known: HashMap::new(),
        arrays: HashMap::new(),
        mask: None,
        depth: 1,
        jumps: 0,
        kill: None,
        frames: vec![],
        calls: 0,
        size: 0,
        sig,
        ptr,
    };
    g.start();
    let r = g.main();
    match r {
        Ok(()) => {
            g.b.ins().return_(&[]);
            g.b.finalize(conf);
            j.finish()
        }
        Err(e) => {
            j.ctx.clear();
            j.fctx = Default::default();
            Err(e)
        }
    }
}
fn flat(t: &Ty, out: &mut Vec<B>) {
    match t {
        Ty::A(e, n) => {
            for _ in 0..*n {
                flat(e, out);
            }
        }
        Ty::St(s) => s.fields.iter().for_each(|f| flat(&f.1, out)),
        t => out.extend(std::iter::repeat_n(t.base(), t.size())),
    }
}
fn std_offsets(t: &Ty, at: usize, row: bool, out: &mut Vec<(i32, B)>) {
    match t {
        Ty::V(b, n) => (0..*n as usize).for_each(|i| out.push(((at + i * 4) as i32, *b))),
        Ty::M(c, r) => {
            for x in 0..*c as usize {
                for y in 0..*r as usize {
                    let o = if row { y * 16 + x * 4 } else { x * 16 + y * 4 };
                    out.push(((at + o) as i32, B::F));
                }
            }
        }
        Ty::A(e, n) => {
            let s = std140(t, row).1 / *n as usize;
            (0..*n as usize).for_each(|i| std_offsets(e, at + i * s, row, out));
        }
        Ty::St(s) => {
            let mut o = 0usize;
            for f in &s.fields {
                let (a, n) = std140(&f.1, row);
                o = o.next_multiple_of(a);
                std_offsets(&f.1, at + o, row, out);
                o += n;
            }
        }
        _ => {}
    }
}
fn count(v: &[St]) -> usize {
    fn ex(e: &Ex) -> usize {
        1 + match &e.e {
            E::Const(_) | E::Var(_) => 0,
            E::Swz(a, _) | E::Field(a, _) | E::Neg(a) | E::Not(a) | E::Inv(a) | E::Inc(a, ..) => ex(a),
            E::Idx(a, b) | E::Bin(_, a, b) | E::Set(a, b) | E::SetOp(_, a, b) | E::Comma(a, b) => ex(a) + ex(b),
            E::Cond(a, b, c) => ex(a) + ex(b) + ex(c),
            E::Cons(v) => v.iter().map(ex).sum(),
            E::Call(_, v) => 40 + v.iter().map(ex).sum::<usize>(),
            E::Built(n, v) => (if *n == "texture" { 40 } else { 4 }) + v.iter().map(ex).sum::<usize>(),
        }
    }
    v.iter()
        .map(|s| match s {
            St::Let(_, e) => 1 + e.as_ref().map_or(0, ex),
            St::Ex(e) => ex(e),
            St::If(c, a, b) => 2 + ex(c) + count(a) + count(b),
            St::Loop(a, b, v, _) => 50 + a.as_ref().map_or(0, ex) + b.as_ref().map_or(0, ex) + count(v),
            St::Switch(e, v) => 50 + ex(e) + v.iter().map(|c| count(&c.1)).sum::<usize>(),
            St::Block(v) => count(v),
            St::Discard => 50,
            _ => 1,
        })
        .sum()
}
/// Whether something stores to a variable.
fn stores(v: &[St], i: Id) -> bool {
    fn root(e: &Ex) -> Option<Id> {
        match &e.e {
            E::Var(v) => Some(*v),
            E::Swz(a, _) | E::Idx(a, _) | E::Field(a, _) => root(a),
            _ => None,
        }
    }
    fn ex(e: &Ex, i: Id) -> bool {
        match &e.e {
            E::Const(_) | E::Var(_) => false,
            E::Swz(a, _) | E::Field(a, _) | E::Neg(a) | E::Not(a) | E::Inv(a) => ex(a, i),
            E::Inc(a, ..) => root(a) == Some(i) || ex(a, i),
            E::Set(a, b) | E::SetOp(_, a, b) => root(a) == Some(i) || ex(a, i) || ex(b, i),
            E::Idx(a, b) | E::Bin(_, a, b) | E::Comma(a, b) => ex(a, i) || ex(b, i),
            E::Cond(a, b, c) => ex(a, i) || ex(b, i) || ex(c, i),
            E::Call(_, v) => v.iter().any(|a| root(a) == Some(i) && !matches!(a.t, Ty::V(..) if false) || ex(a, i)),
            E::Cons(v) | E::Built(_, v) => v.iter().any(|a| ex(a, i)),
        }
    }
    v.iter().any(|s| match s {
        St::Let(_, e) | St::Return(e) => e.as_ref().is_some_and(|e| ex(e, i)),
        St::Ex(e) => ex(e, i),
        St::If(c, a, b) => ex(c, i) || stores(a, i) || stores(b, i),
        St::Loop(a, b, v, _) => a.iter().chain(b).any(|e| ex(e, i)) || stores(v, i),
        St::Switch(e, v) => ex(e, i) || v.iter().any(|c| stores(&c.1, i)),
        St::Block(v) => stores(v, i),
        _ => false,
    })
}
impl Gen<'_, '_> {
    // -- small things --
    fn fl(&mut self, v: f32) -> Value {
        let c = self.b.ins().f32const(v);
        self.b.ins().splat(F32X4, c)
    }
    fn int(&mut self, v: i32) -> Value {
        let c = self.b.ins().iconst(I32, v as u32 as i64);
        self.b.ins().splat(I32X4, c)
    }
    fn lit(&mut self, b: B, v: u32) -> Value {
        if b == B::F {
            self.fl(f32::from_bits(v))
        } else {
            self.int(v as i32)
        }
    }
    fn as_i(&mut self, v: Value) -> Value {
        self.b.ins().bitcast(I32X4, MemFlags::new().with_endianness(Endianness::Little), v)
    }
    fn as_f(&mut self, v: Value) -> Value {
        self.b.ins().bitcast(F32X4, MemFlags::new().with_endianness(Endianness::Little), v)
    }
    fn is_f(&self, v: Value) -> bool {
        self.b.func.dfg.value_type(v) == F32X4
    }
    fn sel(&mut self, m: Value, a: Value, b: Value) -> Value {
        if a == b {
            return a;
        }
        if self.is_f(a) {
            let m = self.as_f(m);
            return self.b.ins().bitselect(m, a, b);
        }
        self.b.ins().bitselect(m, a, b)
    }
    fn var(&mut self, b: B) -> Variable {
        self.b.declare_var(if b == B::F { F32X4 } else { I32X4 })
    }
    fn zeroed(&mut self, b: B) -> Variable {
        let v = self.var(b);
        let z = self.lit(b, 0);
        self.b.def_var(v, z);
        v
    }
    fn all(&mut self) -> Value {
        match self.mask {
            Some(m) => m,
            None => self.int(-1),
        }
    }
    fn block(&mut self) -> Bb {
        self.b.create_block()
    }
    fn goto(&mut self, b: Bb) {
        self.b.switch_to_block(b);
    }
    // -- start and end --
    fn slot(&mut self, n: usize) -> Sp {
        Sp::Local(self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, (n * 16) as u32, 4)))
    }
    /// A place for a variable of the given depth, holding zeros.
    fn place(&mut self, id: Id, depth: usize) -> P {
        let mut t = vec![];
        flat(&self.sh.vars[id].ty, &mut t);
        if self.sh.vars[id].mem {
            let s = self.slot(t.len());
            return P::Mem(s, t.iter().enumerate().map(|(i, b)| (i as i32 * 16, *b)).collect(), None, depth);
        }
        P::Vars(t.iter().map(|b| self.zeroed(*b)).collect(), depth)
    }
    fn start(&mut self) {
        let sh = self.sh;
        for (i, v) in sh.vars.iter().enumerate() {
            let fixed =
                matches!(v.kind, Kind::Built(Built::Position | Built::PointSize) | Kind::VaryOut | Kind::Out(_));
            if !v.used && !fixed || v.konst.is_some() {
                continue;
            }
            let p = match v.kind {
                Kind::Local => continue,
                Kind::Uniform(k) => {
                    let mut t = vec![];
                    flat(&v.ty, &mut t);
                    let at = self.l.uniforms[k];
                    P::Mem(Sp::Uniform, t.iter().enumerate().map(|(i, b)| ((at + i) as i32 * 4, *b)).collect(), None, 0)
                }
                Kind::Block(b, m) => {
                    let bl = &sh.blocks[b];
                    let mut o = vec![];
                    if m == usize::MAX {
                        for (f, m) in bl.ty.fields.iter().zip(&bl.members) {
                            std_offsets(&f.1, m.0, m.1, &mut o);
                        }
                    } else {
                        std_offsets(&bl.ty.fields[m].1, bl.members[m].0, bl.members[m].1, &mut o);
                    }
                    let at = self.l.blocks[b];
                    if bl.count > 1 {
                        P::Pick(
                            (0..bl.count as usize).map(|i| P::Mem(Sp::Block(at + i), o.clone(), None, 0)).collect(),
                            self.ctx,
                        )
                    } else {
                        P::Mem(Sp::Block(at), o, None, 0)
                    }
                }
                Kind::Attr | Kind::VaryIn | Kind::Built(_)
                    if !matches!(v.kind, Kind::Built(Built::Position | Built::PointSize | Built::FragDepth)) =>
                {
                    let vals = self.input(i);
                    if v.mem {
                        let p = self.place(i, 0);
                        self.store(&p, vals);
                        p
                    } else {
                        P::Vals(vals)
                    }
                }
                _ => self.place(i, 0),
            };
            if v.mem && !matches!(v.kind, Kind::Uniform(_) | Kind::Block(..) | Kind::VaryIn | Kind::Attr) {
                let mut t = vec![];
                flat(&v.ty, &mut t);
                let z = t.iter().map(|b| self.lit(*b, 0)).collect();
                self.store(&p, z);
            }
            self.vars.insert(i, p);
        }
        if sh.discards {
            self.kill = Some(self.zeroed(B::B));
        }
    }
    fn input(&mut self, i: Id) -> Vs {
        let v = &self.sh.vars[i];
        let ctx = self.ctx;
        match v.kind {
            Kind::Attr => {
                let p = self.b.ins().load(self.ptr, RO, ctx, offset_of!(Ctx, input) as i32);
                let loc = self.l.attrs.get(&i).copied().unwrap_or(0);
                let t = if v.ty.base() == B::F { F32X4 } else { I32X4 };
                // Each column takes a location.
                let rows = if let Ty::M(_, r) = v.ty { r as usize } else { 4 };
                (0..v.ty.size())
                    .map(|k| {
                        let o = (loc + k / rows) * 64 + k % rows * 16;
                        self.b.ins().load(t, RO, p, o as i32)
                    })
                    .collect()
            }
            Kind::VaryIn => {
                let at = self.l.vary.get(&i).copied();
                let mut t = vec![];
                flat(&v.ty, &mut t);
                let flat = v.flat;
                match at {
                    None => t.iter().map(|b| self.lit(*b, 0)).collect(),
                    Some(at) if flat => {
                        let p = self.b.ins().load(self.ptr, RO, ctx, offset_of!(Ctx, input) as i32);
                        t.iter()
                            .enumerate()
                            .map(|(k, b)| {
                                let ty = if *b == B::F { F32 } else { I32 };
                                let v = self.b.ins().load(ty, RO, p, ((at + k) * 12 + 20) as i32);
                                self.b.ins().splat(if *b == B::F { F32X4 } else { I32X4 }, v)
                            })
                            .collect()
                    }
                    Some(at) => (0..t.len()).map(|k| self.plane(at + k)).collect(),
                }
            }
            Kind::Built(Built::VertexId) => vec![self.b.ins().load(I32X4, RO, ctx, offset_of!(Ctx, id) as i32)],
            Kind::Built(Built::InstanceId) => {
                let v = self.b.ins().load(I32, RO, ctx, offset_of!(Ctx, instance) as i32);
                vec![self.b.ins().splat(I32X4, v)]
            }
            Kind::Built(Built::FrontFacing) => {
                let v = self.b.ins().load(I32, RO, ctx, offset_of!(Ctx, front) as i32);
                vec![self.b.ins().splat(I32X4, v)]
            }
            Kind::Built(Built::FragCoord) => {
                let (x, y) = self.xy(false);
                let z = self.b.ins().load(F32X4, RO, ctx, offset_of!(Ctx, z) as i32);
                let w = self.raw_plane(0);
                vec![x, y, z, w]
            }
            Kind::Built(Built::PointCoord) => {
                let n = self.l.comps;
                (0..2).map(|k| self.plane(n + k)).collect()
            }
            _ => unreachable!(),
        }
    }
    /// The pixel centres, or their distance from where the planes start.
    fn xy(&mut self, rel: bool) -> (Value, Value) {
        let mut v = [0.0f32; 4];
        let mut one = |s: &mut Self, at: usize, o: usize, k: fn(usize) -> usize| {
            (0..4).for_each(|i| v[i] = k(i) as f32);
            let mut c = s.b.ins().load(F32, RO, s.ctx, at as i32);
            if rel {
                let o = s.b.ins().load(F32, RO, s.ctx, o as i32);
                c = s.b.ins().fsub(c, o);
            }
            let c = s.b.ins().splat(F32X4, c);
            let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
            let k = s.b.func.dfg.constants.insert(V128Imm(bytes.try_into().unwrap()).into());
            let k = s.b.ins().vconst(F32X4, k);
            s.b.ins().fadd(c, k)
        };
        (
            one(self, offset_of!(Ctx, x), offset_of!(Ctx, ox), |i| i & 1),
            one(self, offset_of!(Ctx, y), offset_of!(Ctx, oy), |i| i >> 1),
        )
    }
    /// Plane 0 is 1/w; varyings follow.
    fn raw_plane(&mut self, k: usize) -> Value {
        let (x, y) = self.xy(true);
        let p = self.b.ins().load(self.ptr, RO, self.ctx, offset_of!(Ctx, input) as i32);
        let c = |s: &mut Self, i: usize| {
            let v = s.b.ins().load(F32, RO, p, (k * 12 + i * 4) as i32);
            s.b.ins().splat(F32X4, v)
        };
        let (a, b, c) = (c(self, 0), c(self, 1), c(self, 2));
        let a = self.b.ins().fmul(a, x);
        let b = self.b.ins().fmul(b, y);
        let ab = self.b.ins().fadd(a, b);
        self.b.ins().fadd(ab, c)
    }
    fn plane(&mut self, k: usize) -> Value {
        let q = self.raw_plane(0);
        let one = self.fl(1.0);
        let w = self.b.ins().fdiv(one, q);
        let v = self.raw_plane(k + 1);
        self.b.ins().fmul(v, w)
    }
    fn main(&mut self) -> R<()> {
        let sh = self.sh;
        for (i, e) in &sh.init {
            let v = self.ex(e)?;
            if let Some(p) = self.vars.get(i).cloned() {
                self.store(&p, v);
            }
        }
        self.inline(sh.main, vec![])?;
        self.finish();
        Ok(())
    }
    /// Stores the results.
    fn finish(&mut self) {
        let sh = self.sh;
        self.mask = None;
        let out = self.b.ins().load(self.ptr, RO, self.ctx, offset_of!(Ctx, out) as i32);
        for (i, v) in sh.vars.iter().enumerate() {
            let at = match v.kind {
                Kind::Built(Built::Position) => 0,
                Kind::Built(Built::PointSize) => 4,
                Kind::VaryOut => match self.l.vary.get(&i) {
                    Some(k) => 5 + k,
                    None => continue,
                },
                Kind::Out(l) => {
                    // Of gl_FragColor and gl_FragData only one is used.
                    if !v.used || !v.written {
                        continue;
                    }
                    l as usize * 4
                }
                Kind::Built(Built::FragDepth) if v.written => 32,
                _ => continue,
            };
            let Some(p) = self.vars.get(&i).cloned() else { continue };
            let vals = self.load(&p);
            for (k, x) in vals.into_iter().enumerate() {
                self.b.ins().store(LOC, x, out, ((at + k) * 16) as i32);
            }
        }
        if let Some(k) = self.kill {
            let k = self.b.use_var(k);
            self.b.ins().store(LOC, k, self.ctx, offset_of!(Ctx, kill) as i32);
        }
    }
    // -- places --
    fn base(&mut self, s: Sp) -> Value {
        match s {
            Sp::Local(s) => self.b.ins().stack_addr(self.ptr, s, 0),
            Sp::Uniform => self.uni,
            Sp::Block(i) => {
                let p = self.b.ins().load(self.ptr, RO, self.ctx, offset_of!(Ctx, blocks) as i32);
                self.b.ins().load(self.ptr, RO, p, (i * 16) as i32)
            }
        }
    }
    fn load(&mut self, p: &P) -> Vs {
        match p {
            P::Vals(v) => v.clone(),
            P::Vars(v, _) => v.iter().map(|v| self.b.use_var(*v)).collect(),
            P::Pick(v, i) => {
                let mut r = self.load(&v[0]);
                for (k, p) in v.iter().enumerate().skip(1) {
                    let x = self.load(p);
                    let k = self.int(k as i32);
                    let m = self.b.ins().icmp(IntCC::Equal, *i, k);
                    r = r.into_iter().zip(x).map(|(a, b)| self.sel(m, b, a)).collect();
                }
                r
            }
            P::Mem(sp, o, dy, _) => {
                let local = matches!(sp, Sp::Local(_));
                let mut fl = if local { LOC } else { RO };
                if matches!(sp, Sp::Block(_)) {
                    fl = MemFlags::new().with_notrap().with_readonly(true).with_can_move(true);
                }
                let base = self.base(*sp);
                let mut at = vec![];
                if let Some((d, same)) = dy {
                    for i in 0..if *same { 1 } else { 4 } {
                        let l = self.b.ins().extractlane(*d, i);
                        let l = if self.ptr == I64 { self.b.ins().uextend(I64, l) } else { l };
                        at.push(self.b.ins().iadd(base, l));
                    }
                } else {
                    at.push(base);
                }
                o.iter()
                    .map(|(o, b)| {
                        let (t, tv) = if *b == B::F { (F32, F32X4) } else { (I32, I32X4) };
                        let mut v = if at.len() == 1 && local {
                            self.b.ins().load(tv, fl, at[0], *o)
                        } else if at.len() == 1 {
                            let v = self.b.ins().load(t, fl, at[0], *o);
                            self.b.ins().splat(tv, v)
                        } else {
                            let step = if local { 4 } else { 0 };
                            let v = self.b.ins().load(t, fl, at[0], *o);
                            let mut r = self.b.ins().scalar_to_vector(tv, v);
                            for i in 1..4 {
                                let v = self.b.ins().load(t, fl, at[i as usize], *o + i * step);
                                r = self.b.ins().insertlane(r, v, i as u8);
                            }
                            r
                        };
                        if *b == B::B && matches!(sp, Sp::Block(_)) {
                            let z = self.int(0);
                            v = self.b.ins().icmp(IntCC::NotEqual, v, z);
                        }
                        v
                    })
                    .collect()
            }
        }
    }
    /// Stores for the lanes that are active.
    fn store(&mut self, p: &P, v: Vs) {
        match p {
            P::Vals(_) => {}
            P::Vars(t, d) => {
                let m = self.mask.filter(|_| *d < self.depth);
                for (t, mut x) in t.iter().zip(v) {
                    if let Some(m) = m {
                        let old = self.b.use_var(*t);
                        x = self.sel(m, x, old);
                    }
                    self.b.def_var(*t, x);
                }
            }
            P::Pick(q, i) => {
                let old = self.mask;
                for (k, p) in q.iter().enumerate() {
                    let k = self.int(k as i32);
                    let mut m = self.b.ins().icmp(IntCC::Equal, *i, k);
                    if let Some(o) = old {
                        m = self.b.ins().band(m, o);
                    }
                    self.mask = Some(m);
                    self.depth += 1;
                    self.store(p, v.clone());
                    self.depth -= 1;
                }
                self.mask = old;
            }
            P::Mem(sp, o, dy, d) => {
                let base = self.base(*sp);
                let m = self.mask.filter(|_| *d < self.depth);
                let Some((dy, _)) = dy else {
                    for ((o, _), mut x) in o.iter().zip(v) {
                        if let Some(m) = m {
                            let t = self.b.func.dfg.value_type(x);
                            let old = self.b.ins().load(t, LOC, base, *o);
                            x = self.sel(m, x, old);
                        }
                        self.b.ins().store(LOC, x, base, *o);
                    }
                    return;
                };
                for i in 0..4u8 {
                    let l = self.b.ins().extractlane(*dy, i);
                    let l = if self.ptr == I64 { self.b.ins().uextend(I64, l) } else { l };
                    let at = self.b.ins().iadd(base, l);
                    let m = m.map(|m| self.b.ins().extractlane(m, i));
                    for ((o, _), x) in o.iter().zip(&v) {
                        let mut x = self.b.ins().extractlane(*x, i);
                        let o = *o + i as i32 * 4;
                        if let Some(m) = m {
                            let t = self.b.func.dfg.value_type(x);
                            let old = self.b.ins().load(t, LOC, at, o);
                            x = self.b.ins().select(m, x, old);
                        }
                        self.b.ins().store(LOC, x, at, o);
                    }
                }
            }
        }
    }
    fn part(p: &P, at: usize, n: usize) -> P {
        match p {
            P::Vals(v) => P::Vals(v[at..at + n].to_vec()),
            P::Vars(v, d) => P::Vars(v[at..at + n].to_vec(), *d),
            P::Mem(s, o, y, d) => P::Mem(*s, o[at..at + n].to_vec(), *y, *d),
            P::Pick(v, i) => P::Pick(v.iter().map(|p| Self::part(p, at, n)).collect(), *i),
        }
    }
    fn swizzle(p: &P, c: &[u8]) -> P {
        match p {
            P::Vals(v) => P::Vals(c.iter().map(|i| v[*i as usize]).collect()),
            P::Vars(v, d) => P::Vars(c.iter().map(|i| v[*i as usize]).collect(), *d),
            P::Mem(s, o, y, d) => P::Mem(*s, c.iter().map(|i| o[*i as usize]).collect(), *y, *d),
            P::Pick(v, i) => P::Pick(v.iter().map(|p| Self::swizzle(p, c)).collect(), *i),
        }
    }
    /// What an integer expression is, if that is known by now.
    fn fixed(&self, e: &Ex) -> Option<u32> {
        let i = |v: u32| v as i32;
        Some(match &e.e {
            E::Const(c) if c.len() == 1 && e.t.base() != B::F => c[0],
            E::Var(v) => *self.known.get(v)?,
            E::Neg(a) if a.t.base() != B::F => self.fixed(a)?.wrapping_neg(),
            E::Not(a) => !self.fixed(a)?,
            E::Cons(a) if a.len() == 1 && e.t.size() == 1 && a[0].t.base() != B::F && e.t.base() != B::F => {
                convert(self.fixed(&a[0])?, a[0].t.base(), e.t.base())
            }
            E::Bin(op, a, b) if a.t.size() == 1 && b.t.size() == 1 && a.t.base() != B::F => {
                let (x, y) = (self.fixed(a)?, self.fixed(b)?);
                let bit = |b: bool| (b as u32).wrapping_neg();
                let s = a.t.base() == B::I;
                match op {
                    Op::Add => x.wrapping_add(y),
                    Op::Sub => x.wrapping_sub(y),
                    Op::Mul => x.wrapping_mul(y),
                    Op::Div if s => i(x).checked_div(i(y))? as u32,
                    Op::Rem if s => i(x).checked_rem(i(y))? as u32,
                    Op::Eq => bit(x == y),
                    Op::Ne => bit(x != y),
                    Op::Lt => bit(if s { i(x) < i(y) } else { x < y }),
                    Op::Gt => bit(if s { i(x) > i(y) } else { x > y }),
                    Op::Le => bit(if s { i(x) <= i(y) } else { x <= y }),
                    Op::Ge => bit(if s { i(x) >= i(y) } else { x >= y }),
                    Op::LAnd => x & y,
                    Op::LOr => x | y,
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
    /// Whether all lanes have the same value.
    fn even(&self, e: &Ex) -> bool {
        match &e.e {
            E::Const(_) => true,
            E::Var(v) => {
                self.known.contains_key(v) || matches!(self.sh.vars[*v].kind, Kind::Uniform(_) | Kind::Block(..))
            }
            E::Swz(a, _) | E::Field(a, _) | E::Neg(a) => self.even(a),
            E::Bin(_, a, b) | E::Idx(a, b) => self.even(a) && self.even(b),
            E::Cons(a) => a.iter().all(|a| self.even(a)),
            _ => false,
        }
    }
    fn lookup(&mut self, i: Id) -> P {
        if let Some(k) = self.known.get(&i) {
            let v = self.int(*k as i32);
            return P::Vals(vec![v]);
        }
        if let Some(p) = self.vars.get(&i) {
            return p.clone();
        }
        let v = &self.sh.vars[i];
        let mut t = vec![];
        flat(&v.ty, &mut t);
        if let Some(c) = v.konst.clone() {
            // Constant arrays go behind the uniforms.
            let at = match self.arrays.get(&i) {
                Some(a) => *a,
                None => {
                    let a = self.l.data.len();
                    self.l.data.extend_from_slice(&c);
                    self.arrays.insert(i, a);
                    a
                }
            };
            return P::Mem(
                Sp::Uniform,
                t.iter().enumerate().map(|(k, b)| ((at + k) as i32 * 4, *b)).collect(),
                None,
                0,
            );
        }
        // Declared in a part that was skipped.
        let p = self.place(i, self.depth);
        self.vars.insert(i, p.clone());
        p
    }
    fn at(&mut self, e: &Ex) -> R<P> {
        Ok(match &e.e {
            E::Var(i) => self.lookup(*i),
            E::Swz(a, c) => Self::swizzle(&self.at(a)?, c),
            E::Field(a, i) => {
                let p = self.at(a)?;
                let Ty::St(s) = &a.t else { unreachable!() };
                let o: usize = s.fields[..*i].iter().map(|f| f.1.size()).sum();
                Self::part(&p, o, s.fields[*i].1.size())
            }
            E::Idx(a, i) => {
                let p = self.at(a)?;
                let n = e.t.size();
                let len = match &a.t {
                    Ty::A(_, n) => *n as usize,
                    Ty::M(c, _) => *c as usize,
                    t => t.size(),
                };
                // Arrays of uniform blocks are choices already.
                if let (P::Pick(v, d), Some(Kind::Block(_, usize::MAX))) = (&p, self.kind(a)) {
                    if *d == self.ctx {
                        if let Some(k) = self.fixed(i) {
                            return Ok(v[(k as usize).min(len - 1)].clone());
                        }
                        let k = self.ex(i)?[0];
                        return Ok(P::Pick(v.clone(), k));
                    }
                }
                if let Some(k) = self.fixed(i) {
                    return Ok(Self::part(&p, (k as usize).min(len - 1) * n, n));
                }
                let mut k = self.ex(i)?[0];
                let last = self.int(len as i32 - 1);
                k = self.b.ins().umin(k, last);
                match &p {
                    P::Mem(s, o, y, d) => {
                        let step = if len > 1 { o[n].0 - o[0].0 } else { 0 };
                        let st = self.int(step);
                        let mut y2 = self.b.ins().imul(k, st);
                        let mut same = self.even(i);
                        if let Some((y, s)) = y {
                            y2 = self.b.ins().iadd(*y, y2);
                            same &= s;
                        }
                        P::Mem(*s, o[..n].to_vec(), Some((y2, same)), *d)
                    }
                    _ => P::Pick((0..len).map(|i| Self::part(&p, i * n, n)).collect(), k),
                }
            }
            _ => P::Vals(self.ex(e)?),
        })
    }
    fn kind(&self, e: &Ex) -> Option<Kind> {
        match &e.e {
            E::Var(v) => Some(self.sh.vars[*v].kind),
            _ => None,
        }
    }
    // -- statements --
    /// The lanes of `m` that did not leave the loop or function.
    fn live(&mut self, m: Option<Value>) -> Option<Value> {
        let f = self.frames.last().unwrap();
        let mut gone = vec![];
        if f.returned {
            gone.push(f.ret);
        }
        if let Some(l) = f.loops.last() {
            if l.broke {
                gone.push(l.brk);
            }
            if l.went {
                gone.push(l.cont);
            }
        }
        let mut m = m;
        for g in gone {
            let g = self.b.use_var(g);
            m = Some(match m {
                Some(m) => self.b.ins().band_not(m, g),
                None => self.b.ins().bnot(g),
            });
        }
        m
    }
    fn stmts(&mut self, v: &[St]) -> R<bool> {
        for s in v {
            if self.stmt(s)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Emits a statement; true if no lane gets behind it.
    fn stmt(&mut self, s: &St) -> R<bool> {
        self.size += 1;
        if self.size > 60_000 {
            return Err(TOO_BIG.into());
        }
        match s {
            St::Let(i, e) => {
                let v = match e {
                    Some(e) => Some(self.ex(e)?),
                    None => None,
                };
                self.declare(*i, v, self.depth);
            }
            St::Ex(e) => {
                self.ex(e)?;
            }
            St::Block(v) => {
                if let [St::Let(i, Some(e)), St::Loop(Some(c), Some(st), b, false)] = &v[..] {
                    if let Some(n) = self.turns(*i, e, c, st, b) {
                        return self.unroll(*i, &n, b);
                    }
                }
                return self.stmts(v);
            }
            St::If(c, a, b) => {
                if let Some(k) = self.fixed(c) {
                    return self.stmts(if k != 0 { a } else { b });
                }
                let c = self.ex(c)?[0];
                return self.branch(c, |g| g.stmts(a), |g| g.stmts(b), count(a) + count(b), b.is_empty());
            }
            St::Loop(c, st, b, last) => return self.repeat(c.as_ref(), st.as_ref(), b, *last),
            St::Switch(e, c) => return self.switch(e, c),
            St::Break | St::Continue => {
                let m = self.all();
                let brk = matches!(s, St::Break);
                let l = self.frames.last_mut().unwrap().loops.last_mut().unwrap();
                let v = if brk {
                    l.broke = true;
                    l.brk
                } else {
                    l.went = true;
                    l.cont
                };
                self.jumps += 1;
                let o = self.b.use_var(v);
                let o = self.b.ins().bor(o, m);
                self.b.def_var(v, o);
                return Ok(true);
            }
            St::Return(e) => {
                let v = match e {
                    Some(e) => self.ex(e)?,
                    None => vec![],
                };
                let f = self.frames.last_mut().unwrap();
                let (ret, val) = (f.ret, f.val.clone());
                let m = self.mask;
                for (t, mut x) in val.into_iter().zip(v) {
                    if let Some(m) = m {
                        let old = self.b.use_var(t);
                        x = self.sel(m, x, old);
                    }
                    self.b.def_var(t, x);
                }
                self.frames.last_mut().unwrap().returned = true;
                self.jumps += 1;
                let m = self.all();
                let o = self.b.use_var(ret);
                let o = self.b.ins().bor(o, m);
                self.b.def_var(ret, o);
                return Ok(true);
            }
            St::Discard => {
                let k = self.kill.unwrap();
                let m = self.all();
                let o = self.b.use_var(k);
                let o = self.b.ins().bor(o, m);
                self.b.def_var(k, o);
                // Nothing is left to do when all four are gone.
                let y = self.b.ins().vall_true(o);
                let (a, b) = (self.block(), self.block());
                self.b.ins().brif(y, a, &[], b, &[]);
                self.b.seal_block(a);
                self.b.seal_block(b);
                self.goto(a);
                self.b.ins().store(LOC, o, self.ctx, offset_of!(Ctx, kill) as i32);
                self.b.ins().return_(&[]);
                self.goto(b);
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn declare(&mut self, i: Id, v: Option<Vs>, depth: usize) {
        let p = match self.vars.get(&i) {
            // The same place serves every round of a loop.
            Some(P::Vars(v, _)) => P::Vars(v.clone(), depth),
            Some(P::Mem(s, o, y, _)) => P::Mem(*s, o.clone(), *y, depth),
            _ => self.place(i, depth),
        };
        let v = v.unwrap_or_else(|| {
            let mut t = vec![];
            flat(&self.sh.vars[i].ty, &mut t);
            t.iter().map(|b| self.lit(*b, 0)).collect()
        });
        self.vars.insert(i, p.clone());
        let m = self.mask.take();
        self.store(&p, v);
        self.mask = m;
    }
    fn branch(
        &mut self,
        c: Value,
        a: impl FnOnce(&mut Self) -> R<bool>,
        b: impl FnOnce(&mut Self) -> R<bool>,
        size: usize,
        no_else: bool,
    ) -> R<bool> {
        let (m0, jumps) = (self.mask, self.jumps);
        let (mt, me) = match m0 {
            Some(m) => (self.b.ins().band(m, c), self.b.ins().band_not(m, c)),
            None => (c, self.b.ins().bnot(c)),
        };
        self.depth += 1;
        let arm = |g: &mut Self, m: Value, f: &mut dyn FnMut(&mut Self) -> R<bool>| -> R<bool> {
            g.mask = Some(m);
            // Short parts are cheaper than a jump around them.
            if size < 14 {
                return f(g);
            }
            let (x, end) = (g.block(), g.block());
            let y = g.b.ins().vany_true(m);
            g.b.ins().brif(y, x, &[], end, &[]);
            g.b.seal_block(x);
            g.goto(x);
            let r = f(g)?;
            g.b.ins().jump(end, &[]);
            g.b.seal_block(end);
            g.goto(end);
            Ok(r)
        };
        let (mut a, mut b) = (Some(a), Some(b));
        let da = arm(self, mt, &mut |g| a.take().unwrap()(g))?;
        let db = if no_else { false } else { arm(self, me, &mut |g| b.take().unwrap()(g))? };
        self.depth -= 1;
        self.mask = m0;
        if self.jumps != jumps {
            self.mask = self.live(m0);
        }
        Ok(da && db)
    }
    /// The counter's values if a loop runs a known, small number of times.
    fn turns(&self, i: Id, e: &Ex, c: &Ex, s: &Ex, b: &[St]) -> Option<Vec<u32>> {
        let mut v = self.fixed(e)? as i32;
        let E::Bin(op, l, r) = &c.e else { return None };
        if !matches!(&l.e, E::Var(x) if *x == i) || e.t != I {
            return None;
        }
        let end = self.fixed(r)? as i32;
        let step = match &s.e {
            E::Inc(x, d, _) if matches!(&x.e, E::Var(x) if *x == i) => *d,
            E::SetOp(op @ (Op::Add | Op::Sub), x, d) if matches!(&x.e, E::Var(x) if *x == i) => {
                let d = self.fixed(d)? as i32;
                if *op == Op::Add {
                    d
                } else {
                    -d
                }
            }
            _ => return None,
        };
        if stores(b, i) {
            return None;
        }
        let size = count(b);
        let mut o = vec![];
        while match op {
            Op::Lt => v < end,
            Op::Le => v <= end,
            Op::Gt => v > end,
            Op::Ge => v >= end,
            Op::Ne => v != end,
            _ => return None,
        } {
            o.push(v as u32);
            if o.len() > 64 || o.len() > 4 && o.len() * size > 2500 {
                return None;
            }
            v = v.checked_add(step)?;
        }
        Some(o)
    }
    fn enter_loop(&mut self) {
        let (brk, cont) = (self.zeroed(B::B), self.zeroed(B::B));
        self.frames.last_mut().unwrap().loops.push(Loop { brk, broke: false, cont, went: false });
    }
    fn leave_loop(&mut self, m0: Option<Value>, jumps: usize) -> bool {
        let l = self.frames.last_mut().unwrap().loops.pop().unwrap();
        self.mask = m0;
        if self.jumps != jumps {
            self.mask = self.live(m0);
        }
        l.broke
    }
    fn unroll(&mut self, i: Id, n: &[u32], b: &[St]) -> R<bool> {
        let (m0, jumps) = (self.mask, self.jumps);
        self.enter_loop();
        self.depth += 1;
        for v in n {
            self.known.insert(i, *v);
            let dead = self.stmts(b)?;
            let l = self.frames.last_mut().unwrap().loops.last_mut().unwrap();
            if std::mem::take(&mut l.went) {
                let c = l.cont;
                let z = self.int(0);
                self.b.def_var(c, z);
            }
            self.mask = m0;
            if self.jumps != jumps {
                self.mask = self.live(m0);
            }
            // A plain `break` or `return` ends all lanes at once.
            if dead
                && !matches!(b.last(), Some(St::Continue))
                && self.frames.last().unwrap().loops.last().unwrap().broke
            {
                break;
            }
        }
        self.known.remove(&i);
        self.depth -= 1;
        self.leave_loop(m0, jumps);
        Ok(false)
    }
    fn repeat(&mut self, c: Option<&Ex>, step: Option<&Ex>, b: &[St], last: bool) -> R<bool> {
        let (m0, jumps) = (self.mask, self.jumps);
        self.enter_loop();
        // Loops that never end are stopped at some point.
        let fuel = self.b.declare_var(I32);
        let v = self.b.ins().iconst(I32, 20_000_000);
        self.b.def_var(fuel, v);
        let (head, body, out) = (self.block(), self.block(), self.block());
        // The lanes still inside.
        let inn = self.var(B::B);
        let m = self.all();
        self.b.def_var(inn, m);
        self.b.ins().jump(head, &[]);
        self.goto(head);
        self.depth += 1;
        let mut m = self.b.use_var(inn);
        self.mask = Some(m);
        if let (Some(c), false) = (c, last) {
            let c = self.ex(c)?[0];
            m = self.b.ins().band(m, c);
        }
        let v = self.b.use_var(fuel);
        let v = self.b.ins().iadd_imm_s(v, -1);
        self.b.def_var(fuel, v);
        let y = self.b.ins().vany_true(m);
        let y = self.b.ins().uextend(I32, y);
        let v = self.b.ins().select(v, y, v);
        self.b.ins().brif(v, body, &[], out, &[]);
        self.b.seal_block(body);
        self.goto(body);
        self.mask = Some(m);
        self.stmts(b)?;
        let l = self.frames.last_mut().unwrap().loops.last_mut().unwrap();
        if std::mem::take(&mut l.went) {
            let c = l.cont;
            let z = self.int(0);
            self.b.def_var(c, z);
        }
        let mut m = self.live(Some(m)).unwrap();
        self.mask = Some(m);
        if let (Some(c), true) = (c, last) {
            let c = self.ex(c)?[0];
            m = self.b.ins().band(m, c);
        }
        if let Some(s) = step {
            self.ex(s)?;
        }
        self.b.def_var(inn, m);
        self.b.ins().jump(head, &[]);
        self.b.seal_block(head);
        self.b.seal_block(out);
        self.goto(out);
        self.depth -= 1;
        self.leave_loop(m0, jumps);
        Ok(false)
    }
    /// A switch is a loop that runs once; a case runs for the lanes that
    /// matched it or fell into it.
    fn switch(&mut self, e: &Ex, cases: &[(Vec<Option<Ex>>, Vec<St>)]) -> R<bool> {
        let (m0, jumps) = (self.mask, self.jumps);
        let v = self.ex(e)?[0];
        // `continue` belongs to the loop around the switch.
        let outer = self.frames.last().unwrap().loops.last().map(|l| (l.cont, l.went));
        self.enter_loop();
        if let Some((c, w)) = outer {
            let l = self.frames.last_mut().unwrap().loops.last_mut().unwrap();
            (l.cont, l.went) = (c, w);
        }
        let mut hits = vec![];
        let mut any = self.int(0);
        for (l, _) in cases {
            let mut h = self.int(0);
            for l in l.iter().flatten() {
                let k = self.ex(l)?[0];
                let m = self.b.ins().icmp(IntCC::Equal, v, k);
                h = self.b.ins().bor(h, m);
            }
            any = self.b.ins().bor(any, h);
            hits.push(h);
        }
        self.depth += 1;
        let mut on = self.int(0);
        for ((l, b), mut h) in cases.iter().zip(hits) {
            if l.iter().any(Option::is_none) {
                let r = self.b.ins().bnot(any);
                h = self.b.ins().bor(h, r);
            }
            on = self.b.ins().bor(on, h);
            self.mask = match m0 {
                Some(m) => Some(self.b.ins().band(m, on)),
                None => Some(on),
            };
            if self.jumps != jumps {
                self.mask = self.live(self.mask);
            }
            let (x, end) = (self.block(), self.block());
            let y = self.b.ins().vany_true(self.mask.unwrap());
            self.b.ins().brif(y, x, &[], end, &[]);
            self.b.seal_block(x);
            self.goto(x);
            self.stmts(b)?;
            self.b.ins().jump(end, &[]);
            self.b.seal_block(end);
            self.goto(end);
        }
        self.depth -= 1;
        let l = self.frames.last_mut().unwrap().loops.pop().unwrap();
        if let Some(o) = self.frames.last_mut().unwrap().loops.last_mut() {
            o.went |= l.went;
        }
        self.mask = m0;
        if self.jumps != jumps {
            self.mask = self.live(m0);
        }
        Ok(false)
    }
    fn inline(&mut self, f: usize, args: Vec<Option<Vs>>) -> R<Vs> {
        self.calls += 1;
        if self.frames.len() > 60 || self.calls > 20_000 {
            return Err(TOO_BIG.into());
        }
        let sh = self.sh;
        let fun = &sh.funcs[f];
        let Some(body) = &fun.body else {
            return Err(format!("ERROR: 0:0: '{}' : function not defined", fun.name));
        };
        for ((i, _, out), v) in fun.args.iter().zip(args) {
            let d = if *out { 0 } else { self.depth };
            self.vars.remove(i);
            self.declare(*i, v, d);
        }
        let mut t = vec![];
        flat(&fun.ret, &mut t);
        let val = t.iter().map(|b| self.zeroed(*b)).collect();
        let ret = self.zeroed(B::B);
        self.frames.push(Frame { ret, returned: false, val, loops: vec![] });
        let m = self.mask;
        self.stmts(body)?;
        self.mask = m;
        let f = self.frames.pop().unwrap();
        Ok(f.val.iter().map(|v| self.b.use_var(*v)).collect())
    }
    // -- expressions --
    fn ex(&mut self, e: &Ex) -> R<Vs> {
        self.size += 1;
        if self.size > 400_000 {
            return Err(TOO_BIG.into());
        }
        if let Some(k) = self.fixed(e) {
            return Ok(vec![self.lit(e.t.base(), k)]);
        }
        Ok(match &e.e {
            E::Const(c) => {
                let mut t = vec![];
                flat(&e.t, &mut t);
                t.iter().zip(c.iter()).map(|(b, v)| self.lit(*b, *v)).collect()
            }
            E::Var(_) | E::Swz(..) | E::Idx(..) | E::Field(..) => {
                let p = self.at(e)?;
                self.load(&p)
            }
            E::Neg(a) => {
                let v = self.ex(a)?;
                v.into_iter().map(|v| if self.is_f(v) { self.b.ins().fneg(v) } else { self.b.ins().ineg(v) }).collect()
            }
            E::Not(a) | E::Inv(a) => self.ex(a)?.into_iter().map(|v| self.b.ins().bnot(v)).collect(),
            E::Bin(op @ (Op::LAnd | Op::LOr), a, b) => {
                let x = self.ex(a)?[0];
                let (m, d) = (self.mask, self.depth);
                let on = if *op == Op::LAnd { x } else { self.b.ins().bnot(x) };
                self.mask = Some(match m {
                    Some(m) => self.b.ins().band(m, on),
                    None => on,
                });
                self.depth += 1;
                let y = self.ex(b)?[0];
                (self.mask, self.depth) = (m, d);
                vec![if *op == Op::LAnd { self.b.ins().band(x, y) } else { self.b.ins().bor(x, y) }]
            }
            E::Bin(op, a, b) => {
                let (x, y) = (self.ex(a)?, self.ex(b)?);
                self.bin(*op, &a.t, &b.t, x, y, self.fixed(b))
            }
            E::Set(a, b) => {
                let v = self.ex(b)?;
                let p = self.at(a)?;
                self.store(&p, v.clone());
                v
            }
            E::SetOp(op, a, b) => {
                let y = self.ex(b)?;
                let p = self.at(a)?;
                let x = self.load(&p);
                let v = self.bin(*op, &a.t, &b.t, x, y, self.fixed(b));
                self.store(&p, v.clone());
                v
            }
            E::Inc(a, d, post) => {
                let p = self.at(a)?;
                let x = self.load(&p);
                let v: Vs = x
                    .iter()
                    .map(|v| {
                        if self.is_f(*v) {
                            let d = self.fl(*d as f32);
                            self.b.ins().fadd(*v, d)
                        } else {
                            let d = self.int(*d);
                            self.b.ins().iadd(*v, d)
                        }
                    })
                    .collect();
                self.store(&p, v.clone());
                if *post {
                    x
                } else {
                    v
                }
            }
            E::Cond(c, a, b) => {
                if let Some(k) = self.fixed(c) {
                    return self.ex(if k != 0 { a } else { b });
                }
                let c = self.ex(c)?[0];
                let m0 = self.mask;
                let nc = self.b.ins().bnot(c);
                let mut r = vec![];
                self.depth += 1;
                for (e, c) in [(a, c), (b, nc)] {
                    self.mask = Some(match m0 {
                        Some(m) => self.b.ins().band(m, c),
                        None => c,
                    });
                    r.push(self.ex(e)?);
                }
                self.depth -= 1;
                self.mask = m0;
                let b = r.pop().unwrap();
                let a = r.pop().unwrap();
                a.into_iter().zip(b).map(|(a, b)| self.sel(c, a, b)).collect()
            }
            E::Comma(a, b) => {
                self.ex(a)?;
                self.ex(b)?
            }
            E::Cons(a) => {
                let v = a.iter().map(|a| self.ex(a)).collect::<R<Vec<_>>>()?;
                let whole = matches!(e.t, Ty::A(..) | Ty::St(_));
                parts(&e.t, a)
                    .iter()
                    .map(|p| match p {
                        Part::Of(i, k) if whole => v[*i][*k],
                        Part::Of(i, k) => self.convert(v[*i][*k], a[*i].t.base(), e.t.base()),
                        Part::Float(f) => self.fl(*f),
                    })
                    .collect()
            }
            E::Call(f, a) => {
                let sh = self.sh;
                let ps = &sh.funcs[*f].args;
                let (mut v, mut outs) = (vec![], vec![]);
                for (x, (i, inn, out)) in a.iter().zip(ps) {
                    if *out {
                        let p = self.at(x)?;
                        v.push(if *inn { Some(self.load(&p)) } else { None });
                        outs.push((p, *i));
                    } else {
                        v.push(Some(self.ex(x)?));
                    }
                }
                let r = self.inline(*f, v)?;
                for (p, i) in outs {
                    let v = self.vars[&i].clone();
                    let v = self.load(&v);
                    self.store(&p, v);
                }
                r
            }
            E::Built(n, a) => self.built(n, a, &e.t)?,
        })
    }
    fn convert(&mut self, v: Value, from: B, to: B) -> Value {
        match (from, to) {
            (B::F, B::I) => self.b.ins().fcvt_to_sint_sat(I32X4, v),
            (B::F, B::U) => self.b.ins().fcvt_to_uint_sat(I32X4, v),
            (B::F, B::B) => {
                let z = self.fl(0.0);
                self.b.ins().fcmp(FloatCC::NotEqual, v, z)
            }
            (B::I, B::F) => self.b.ins().fcvt_from_sint(F32X4, v),
            (B::U, B::F) => self.b.ins().fcvt_from_uint(F32X4, v),
            (B::B, B::F) => {
                let o = self.fl(1.0);
                let o = self.as_i(o);
                let v = self.b.ins().band(v, o);
                self.as_f(v)
            }
            (B::B, B::I | B::U) => self.b.ins().ineg(v),
            (B::I | B::U, B::B) => {
                let z = self.int(0);
                self.b.ins().icmp(IntCC::NotEqual, v, z)
            }
            _ => v,
        }
    }
    fn lanes(&mut self, a: Value, b: Value, f: impl Fn(&mut Self, Value, Value) -> Value) -> Value {
        let mut r = a;
        for i in 0..4 {
            let x = self.b.ins().extractlane(a, i);
            let y = self.b.ins().extractlane(b, i);
            let v = f(self, x, y);
            r = self.b.ins().insertlane(r, v, i);
        }
        r
    }
    fn dot(&mut self, a: &[Value], b: &[Value]) -> Value {
        let mut r = self.b.ins().fmul(a[0], b[0]);
        for i in 1..a.len() {
            let v = self.b.ins().fmul(a[i], b[i]);
            r = self.b.ins().fadd(r, v);
        }
        r
    }
    fn bin(&mut self, op: Op, a: &Ty, b: &Ty, x: Vs, y: Vs, by: Option<u32>) -> Vs {
        if op == Op::Mul && x.len() > 1 && y.len() > 1 {
            match (a, b) {
                (Ty::M(c, r), Ty::V(..)) => {
                    let (c, r) = (*c as usize, *r as usize);
                    return (0..r)
                        .map(|i| {
                            let row: Vs = (0..c).map(|k| x[k * r + i]).collect();
                            self.dot(&row, &y)
                        })
                        .collect();
                }
                (Ty::V(..), Ty::M(_, r)) => return y.chunks(*r as usize).map(|c| self.dot(&x, c)).collect(),
                (Ty::M(c, r), Ty::M(..)) => {
                    let (c, r) = (*c as usize, *r as usize);
                    let mut o = vec![];
                    for col in y.chunks(c) {
                        for i in 0..r {
                            let row: Vs = (0..c).map(|k| x[k * r + i]).collect();
                            o.push(self.dot(&row, col));
                        }
                    }
                    return o;
                }
                _ => {}
            }
        }
        let n = x.len().max(y.len());
        let signed = a.base() != B::U;
        let mut o = vec![];
        for i in 0..n {
            let (p, q) = (x[i.min(x.len() - 1)], y[i.min(y.len() - 1)]);
            let v = if self.is_f(p) {
                match op {
                    Op::Add => self.b.ins().fadd(p, q),
                    Op::Sub => self.b.ins().fsub(p, q),
                    Op::Mul => self.b.ins().fmul(p, q),
                    Op::Div => self.b.ins().fdiv(p, q),
                    Op::Lt => self.b.ins().fcmp(FloatCC::LessThan, p, q),
                    Op::Gt => self.b.ins().fcmp(FloatCC::GreaterThan, p, q),
                    Op::Le => self.b.ins().fcmp(FloatCC::LessThanOrEqual, p, q),
                    Op::Ge => self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, p, q),
                    Op::Ne => self.b.ins().fcmp(FloatCC::NotEqual, p, q),
                    _ => self.b.ins().fcmp(FloatCC::Equal, p, q),
                }
            } else {
                let cc = |s, u| if signed { s } else { u };
                match op {
                    Op::Add => self.b.ins().iadd(p, q),
                    Op::Sub => self.b.ins().isub(p, q),
                    Op::Mul => self.b.ins().imul(p, q),
                    Op::And | Op::LAnd => self.b.ins().band(p, q),
                    Op::Or | Op::LOr => self.b.ins().bor(p, q),
                    Op::Xor | Op::LXor => self.b.ins().bxor(p, q),
                    Op::Shl | Op::Shr => {
                        if let Some(n) = by {
                            let n = self.b.ins().iconst(I32, (n & 31) as i64);
                            match (op, signed) {
                                (Op::Shl, _) => self.b.ins().ishl(p, n),
                                (_, true) => self.b.ins().sshr(p, n),
                                _ => self.b.ins().ushr(p, n),
                            }
                        } else {
                            self.lanes(p, q, |g, x, y| match (op, signed) {
                                (Op::Shl, _) => g.b.ins().ishl(x, y),
                                (_, true) => g.b.ins().sshr(x, y),
                                _ => g.b.ins().ushr(x, y),
                            })
                        }
                    }
                    Op::Div | Op::Rem => self.lanes(p, q, |g, x, y| {
                        // Neither x/0 nor MIN/-1 may trap.
                        let one = g.b.ins().iconst(I32, 1);
                        let mut y = g.b.ins().select(y, y, one);
                        if signed {
                            let m1 = g.b.ins().icmp_imm_s(IntCC::Equal, y, -1);
                            let lo = g.b.ins().icmp_imm_s(IntCC::Equal, x, i32::MIN as i64);
                            let bad = g.b.ins().band(m1, lo);
                            y = g.b.ins().select(bad, one, y);
                        }
                        match (op, signed) {
                            (Op::Div, true) => g.b.ins().sdiv(x, y),
                            (Op::Div, _) => g.b.ins().udiv(x, y),
                            (_, true) => g.b.ins().srem(x, y),
                            _ => g.b.ins().urem(x, y),
                        }
                    }),
                    Op::Lt => self.b.ins().icmp(cc(IntCC::SignedLessThan, IntCC::UnsignedLessThan), p, q),
                    Op::Gt => self.b.ins().icmp(cc(IntCC::SignedGreaterThan, IntCC::UnsignedGreaterThan), p, q),
                    Op::Le => self.b.ins().icmp(cc(IntCC::SignedLessThanOrEqual, IntCC::UnsignedLessThanOrEqual), p, q),
                    Op::Ge => {
                        self.b.ins().icmp(cc(IntCC::SignedGreaterThanOrEqual, IntCC::UnsignedGreaterThanOrEqual), p, q)
                    }
                    Op::Ne => self.b.ins().icmp(IntCC::NotEqual, p, q),
                    Op::Eq => self.b.ins().icmp(IntCC::Equal, p, q),
                }
            };
            o.push(v);
        }
        // Two values are equal if all of their parts are.
        if matches!(op, Op::Eq | Op::Ne) && o.len() > 1 {
            let mut r = o[0];
            for v in &o[1..] {
                r = if op == Op::Eq { self.b.ins().band(r, *v) } else { self.b.ins().bor(r, *v) };
            }
            return vec![r];
        }
        o
    }
    // -- mathematics --
    fn min(&mut self, a: Value, b: Value) -> Value {
        // The shape of a single `minps`.
        let c = self.b.ins().fcmp(FloatCC::LessThan, b, a);
        let c = self.b.ins().bitcast(F32X4, MemFlags::new().with_endianness(Endianness::Little), c);
        self.b.ins().bitselect(c, b, a)
    }
    fn max(&mut self, a: Value, b: Value) -> Value {
        let c = self.b.ins().fcmp(FloatCC::LessThan, a, b);
        let c = self.b.ins().bitcast(F32X4, MemFlags::new().with_endianness(Endianness::Little), c);
        self.b.ins().bitselect(c, b, a)
    }
    /// A polynomial, highest power first.
    fn poly(&mut self, x: Value, c: &[f32]) -> Value {
        let mut r = self.fl(c[0]);
        for c in &c[1..] {
            r = self.b.ins().fmul(r, x);
            let c = self.fl(*c);
            r = self.b.ins().fadd(r, c);
        }
        r
    }
    fn exp2(&mut self, x: Value) -> Value {
        let (lo, hi) = (self.fl(-127.0), self.fl(128.0));
        // In this order NaN stays NaN.
        let c = self.max(lo, x);
        let c = self.min(hi, c);
        let n = self.b.ins().nearest(c);
        let f = self.b.ins().fsub(c, n);
        let p =
            self.poly(f, &[1.540_353e-4, 1.333_355_8e-3, 9.618_129e-3, 5.550_411e-2, 2.402_265e-1, 6.931_472e-1, 1.0]);
        let i = self.b.ins().fcvt_to_sint_sat(I32X4, n);
        let k = self.int(127);
        let i = self.b.ins().iadd(i, k);
        let s = self.b.ins().iconst(I32, 23);
        let i = self.b.ins().ishl(i, s);
        let i = self.as_f(i);
        self.b.ins().fmul(p, i)
    }
    fn log2(&mut self, x: Value) -> Value {
        let i = self.as_i(x);
        // Split so that the mantissa lies around 1.
        let k = self.int(0x3f35_04f3);
        let d = self.b.ins().isub(i, k);
        let s = self.b.ins().iconst(I32, 23);
        let e = self.b.ins().sshr(d, s);
        let sh = self.b.ins().ishl(e, s);
        let m = self.b.ins().isub(i, sh);
        let m = self.as_f(m);
        let e = self.b.ins().fcvt_from_sint(F32X4, e);
        let one = self.fl(1.0);
        let a = self.b.ins().fsub(m, one);
        let b = self.b.ins().fadd(m, one);
        let t = self.b.ins().fdiv(a, b);
        let t2 = self.b.ins().fmul(t, t);
        let p = self.poly(t2, &[0.320_598_9, 0.412_198_6, 0.577_078, 0.961_796_7, 2.885_390_1]);
        let p = self.b.ins().fmul(p, t);
        let r = self.b.ins().fadd(p, e);
        // Zero, negative numbers and infinity.
        let z = self.fl(0.0);
        let inf = self.fl(f32::INFINITY);
        let ninf = self.fl(f32::NEG_INFINITY);
        let nan = self.fl(f32::NAN);
        let c = self.b.ins().fcmp(FloatCC::Equal, x, z);
        let r = self.sel(c, ninf, r);
        let c = self.b.ins().fcmp(FloatCC::Equal, x, inf);
        let r = self.sel(c, inf, r);
        let c = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, x, z);
        self.sel(c, r, nan)
    }
    fn sin(&mut self, x: Value, cos: bool) -> Value {
        let k = self.fl(std::f32::consts::FRAC_1_PI);
        let mut q = self.b.ins().fmul(x, k);
        let h = self.fl(0.5);
        if cos {
            q = self.b.ins().fadd(q, h);
        }
        let n = self.b.ins().nearest(q);
        let m = if cos { self.b.ins().fsub(n, h) } else { n };
        let mut r = x;
        for c in [3.140_625f32, 9.670_257_6e-4, 6.277_114e-7] {
            let c = self.fl(c);
            let v = self.b.ins().fmul(m, c);
            r = self.b.ins().fsub(r, v);
        }
        let r2 = self.b.ins().fmul(r, r);
        let p = self.poly(r2, &[2.607_1e-6, -1.980_9e-4, 8.333_075e-3, -1.666_665_9e-1]);
        let p = self.b.ins().fmul(p, r2);
        let p = self.b.ins().fmul(p, r);
        let p = self.b.ins().fadd(p, r);
        // Odd half turns change the sign.
        let i = self.b.ins().fcvt_to_sint_sat(I32X4, n);
        let s = self.b.ins().iconst(I32, 31);
        let i = self.b.ins().ishl(i, s);
        let p = self.as_i(p);
        let p = self.b.ins().bxor(p, i);
        self.as_f(p)
    }
    fn atan(&mut self, y: Value, x: Option<Value>) -> Value {
        let ay = self.b.ins().fabs(y);
        let one = self.fl(1.0);
        let ax = match x {
            Some(x) => self.b.ins().fabs(x),
            None => one,
        };
        let lo = self.min(ay, ax);
        let hi = self.max(ay, ax);
        let tiny = self.fl(1e-38);
        let hi = self.max(hi, tiny);
        let t = self.b.ins().fdiv(lo, hi);
        // Once more, to stay below tan(π/8).
        let k = self.fl(0.414_213_56);
        let big = self.b.ins().fcmp(FloatCC::GreaterThan, t, k);
        let a = self.b.ins().fsub(t, one);
        let b = self.b.ins().fadd(t, one);
        let u = self.b.ins().fdiv(a, b);
        let t = self.sel(big, u, t);
        let t2 = self.b.ins().fmul(t, t);
        let p = self.poly(t2, &[8.053_744_5e-2, -1.387_768_6e-1, 1.997_771e-1, -3.333_295e-1]);
        let p = self.b.ins().fmul(p, t2);
        let p = self.b.ins().fmul(p, t);
        let p = self.b.ins().fadd(p, t);
        let q = self.fl(std::f32::consts::FRAC_PI_4);
        let q = self.b.ins().fadd(p, q);
        let mut r = self.sel(big, q, p);
        let c = self.b.ins().fcmp(FloatCC::GreaterThan, ay, ax);
        let h = self.fl(std::f32::consts::FRAC_PI_2);
        let v = self.b.ins().fsub(h, r);
        r = self.sel(c, v, r);
        if let Some(x) = x {
            let i = self.as_i(x);
            let z = self.int(0);
            let c = self.b.ins().icmp(IntCC::SignedLessThan, i, z);
            let pi = self.fl(std::f32::consts::PI);
            let v = self.b.ins().fsub(pi, r);
            r = self.sel(c, v, r);
        }
        // `r` is not negative.
        let (r, y, m) = (self.as_i(r), self.as_i(y), self.int(i32::MIN));
        let y = self.b.ins().band(y, m);
        let r = self.b.ins().bor(r, y);
        self.as_f(r)
    }
    fn each(&mut self, v: &[Vs], f: impl Fn(&mut Self, &[Value]) -> Value) -> Vs {
        let n = v.iter().map(|v| v.len()).max().unwrap();
        (0..n)
            .map(|i| {
                let a: Vs = v.iter().map(|v| v[i.min(v.len() - 1)]).collect();
                f(self, &a)
            })
            .collect()
    }
    fn built(&mut self, n: &'static str, a: &[Ex], t: &Ty) -> R<Vs> {
        if n == "texture" || n == "textureSize" {
            return self.texture(n == "textureSize", a, t);
        }
        let v = a.iter().map(|a| self.ex(a)).collect::<R<Vec<_>>>()?;
        let fl = a[0].t.base() == B::F;
        let u = a[0].t.base() == B::U;
        let bool_op = |op| (op, a[0].t.clone());
        let cmp = match n {
            "lessThan" => Some(bool_op(Op::Lt)),
            "lessThanEqual" => Some(bool_op(Op::Le)),
            "greaterThan" => Some(bool_op(Op::Gt)),
            "greaterThanEqual" => Some(bool_op(Op::Ge)),
            "equal" => Some(bool_op(Op::Eq)),
            "notEqual" => Some(bool_op(Op::Ne)),
            _ => None,
        };
        if let Some((op, t)) = cmp {
            let one = Ty::V(t.base(), 1);
            return Ok((0..v[0].len())
                .map(|i| self.bin(op, &one, &one, vec![v[0][i]], vec![v[1][i]], None)[0])
                .collect());
        }
        Ok(match n {
            "dot" => vec![self.dot(&v[0], &v[1])],
            "length" if v[0].len() == 1 => vec![self.b.ins().fabs(v[0][0])],
            "length" => {
                let d = self.dot(&v[0], &v[0]);
                vec![self.b.ins().sqrt(d)]
            }
            "normalize" => {
                let d = self.dot(&v[0], &v[0]);
                let d = self.b.ins().sqrt(d);
                let o = self.fl(1.0);
                let d = self.b.ins().fdiv(o, d);
                v[0].iter().map(|x| self.b.ins().fmul(*x, d)).collect()
            }
            "cross" => {
                let (a, b) = (&v[0], &v[1]);
                [(1, 2), (2, 0), (0, 1)]
                    .iter()
                    .map(|(i, j)| {
                        let p = self.b.ins().fmul(a[*i], b[*j]);
                        let q = self.b.ins().fmul(a[*j], b[*i]);
                        self.b.ins().fsub(p, q)
                    })
                    .collect()
            }
            "any" | "all" => {
                let mut r = v[0][0];
                for x in &v[0][1..] {
                    r = if n == "any" { self.b.ins().bor(r, *x) } else { self.b.ins().band(r, *x) };
                }
                vec![r]
            }
            "outerProduct" => v[1]
                .iter()
                .flat_map(|c| v[0].iter().map(move |r| (*r, *c)))
                .map(|(r, c)| self.b.ins().fmul(r, c))
                .collect(),
            "transpose" => {
                let Ty::M(c, r) = a[0].t else { unreachable!() };
                let (c, r) = (c as usize, r as usize);
                (0..r).flat_map(|y| (0..c).map(move |x| x * r + y)).map(|i| v[0][i]).collect()
            }
            "dFdx" | "dFdy" => {
                let x = n == "dFdx";
                v[0].iter()
                    .map(|v| {
                        // Lanes 0 1 are the lower row, 2 3 the upper one.
                        let (hi, lo) = if x { ([1, 1, 3, 3], [0, 0, 2, 2]) } else { ([2, 3, 2, 3], [0, 1, 0, 1]) };
                        let h = self.shuffle(*v, hi);
                        let l = self.shuffle(*v, lo);
                        self.b.ins().fsub(h, l)
                    })
                    .collect()
            }
            "floatBitsToInt" | "floatBitsToUint" => v[0].iter().map(|v| self.as_i(*v)).collect(),
            "intBitsToFloat" | "uintBitsToFloat" => v[0].iter().map(|v| self.as_f(*v)).collect(),
            "mix" if a[2].t.base() == B::B => self.each(&v, |g, v| g.sel(v[2], v[1], v[0])),
            _ => self.each(&v, |g, v| {
                let x = v[0];
                match n {
                    "sin" => g.sin(x, false),
                    "cos" => g.sin(x, true),
                    "atan" => g.atan(x, v.get(1).copied()),
                    "exp" => {
                        let k = g.fl(std::f32::consts::LOG2_E);
                        let x = g.b.ins().fmul(x, k);
                        g.exp2(x)
                    }
                    "exp2" => g.exp2(x),
                    "log2" => g.log2(x),
                    "log" => {
                        let l = g.log2(x);
                        let k = g.fl(std::f32::consts::LN_2);
                        g.b.ins().fmul(l, k)
                    }
                    "pow" => {
                        let l = g.log2(x);
                        let l = g.b.ins().fmul(l, v[1]);
                        g.exp2(l)
                    }
                    "sqrt" => g.b.ins().sqrt(x),
                    "inversesqrt" => {
                        let s = g.b.ins().sqrt(x);
                        let o = g.fl(1.0);
                        g.b.ins().fdiv(o, s)
                    }
                    "abs" if fl => g.b.ins().fabs(x),
                    "abs" => g.b.ins().iabs(x),
                    "sign" => {
                        let (z, p, m) =
                            if fl { (g.fl(0.0), g.fl(1.0), g.fl(-1.0)) } else { (g.int(0), g.int(1), g.int(-1)) };
                        let (a, b) = if fl {
                            (g.b.ins().fcmp(FloatCC::GreaterThan, x, z), g.b.ins().fcmp(FloatCC::LessThan, x, z))
                        } else {
                            (
                                g.b.ins().icmp(IntCC::SignedGreaterThan, x, z),
                                g.b.ins().icmp(IntCC::SignedLessThan, x, z),
                            )
                        };
                        let r = g.sel(b, m, z);
                        g.sel(a, p, r)
                    }
                    "floor" => g.b.ins().floor(x),
                    "ceil" => g.b.ins().ceil(x),
                    "trunc" => g.b.ins().trunc(x),
                    "round" | "roundEven" => g.b.ins().nearest(x),
                    "fract" => {
                        let f = g.b.ins().floor(x);
                        g.b.ins().fsub(x, f)
                    }
                    "mod" => {
                        let q = g.b.ins().fdiv(x, v[1]);
                        let q = g.b.ins().floor(q);
                        let q = g.b.ins().fmul(q, v[1]);
                        g.b.ins().fsub(x, q)
                    }
                    "min" if fl => g.min(x, v[1]),
                    "max" if fl => g.max(x, v[1]),
                    "min" if u => g.b.ins().umin(x, v[1]),
                    "max" if u => g.b.ins().umax(x, v[1]),
                    "min" => g.b.ins().smin(x, v[1]),
                    "max" => g.b.ins().smax(x, v[1]),
                    "clamp" if fl => {
                        let m = g.max(x, v[1]);
                        g.min(m, v[2])
                    }
                    "clamp" if u => {
                        let m = g.b.ins().umax(x, v[1]);
                        g.b.ins().umin(m, v[2])
                    }
                    "clamp" => {
                        let m = g.b.ins().smax(x, v[1]);
                        g.b.ins().smin(m, v[2])
                    }
                    "mix" => {
                        let o = g.fl(1.0);
                        let r = g.b.ins().fsub(o, v[2]);
                        let p = g.b.ins().fmul(x, r);
                        let q = g.b.ins().fmul(v[1], v[2]);
                        g.b.ins().fadd(p, q)
                    }
                    "step" => {
                        let c = g.b.ins().fcmp(FloatCC::LessThan, v[1], x);
                        let (z, o) = (g.fl(0.0), g.fl(1.0));
                        g.sel(c, z, o)
                    }
                    "not" => g.b.ins().bnot(x),
                    "isnan" => g.b.ins().fcmp(FloatCC::Unordered, x, x),
                    "isinf" => {
                        let a = g.b.ins().fabs(x);
                        let i = g.fl(f32::INFINITY);
                        g.b.ins().fcmp(FloatCC::Equal, a, i)
                    }
                    "matrixCompMult" => g.b.ins().fmul(x, v[1]),
                    _ => unreachable!("{n}"),
                }
            }),
        })
    }
    fn shuffle(&mut self, v: Value, l: [u8; 4]) -> Value {
        let fl = MemFlags::new().with_endianness(Endianness::Little);
        let b = self.b.ins().bitcast(I8X16, fl, v);
        let m: Vec<u8> = l.iter().flat_map(|l| (0..4).map(move |i| l * 4 + i)).collect();
        let k = self.b.func.dfg.immediates.push(m.as_slice().into());
        let r = self.b.ins().shuffle(b, b, k);
        self.b.ins().bitcast(F32X4, fl, r)
    }
    fn texture(&mut self, size: bool, a: &[Ex], t: &Ty) -> R<Vs> {
        // The sampler holds the number of its unit.
        let p = self.at(&a[0])?;
        let unit = self.load(&p)[0];
        let unit = self.b.ins().extractlane(unit, 0);
        let (mode, args) = if size { (5, &a[1..]) } else { (self.fixed(&a[1]).unwrap(), &a[2..]) };
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 18 * 16, 4));
        let at = [0, 3, 4, 5, 8, 11];
        for (k, e) in args.iter().enumerate() {
            let used = size
                || match k {
                    0 => true,
                    1 => matches!(&a[0].t, Ty::S(s) if s.shadow),
                    2 => mode & 7 != 0,
                    3 | 4 => mode & 7 == 3,
                    _ => mode & 8 != 0,
                };
            if used {
                for (i, v) in self.ex(e)?.into_iter().enumerate() {
                    self.b.ins().stack_store(self.ptr, v, slot, ((if size { 4 } else { at[k] }) + i as i32) * 16);
                }
            }
        }
        let p = self.b.ins().stack_addr(self.ptr, slot, 0);
        let o = self.b.ins().stack_addr(self.ptr, slot, 14 * 16);
        let f = self.b.ins().iconst(self.ptr, super::tex::sample as *const () as usize as i64);
        let m = self.b.ins().iconst(I32, mode as i64);
        self.b.ins().call_indirect(self.sig, f, &[self.ctx, unit, m, p, o]);
        let ty = if t.base() == B::F { F32X4 } else { I32X4 };
        Ok((0..t.size()).map(|i| self.b.ins().stack_load(self.ptr, ty, slot, (14 + i as i32) * 16)).collect())
    }
}
