//! Objects, hidden classes (shapes), environments and internal slots.
use crate::bytecode::Code;
use crate::gc::*;
use crate::string::*;
use crate::value::*;
use crate::Vm;

pub const W: u8 = 1;
pub const E: u8 = 2;
pub const C: u8 = 4;
/// Slot holds an `Accessor` cell.
pub const ACC: u8 = 8;
pub const WEC: u8 = 7;
pub const WC: u8 = 5;

#[derive(Clone, Copy)]
pub struct Entry {
    pub key: PropKey,
    pub flags: u8,
}
#[derive(Clone, Default)]
pub struct PropTable {
    pub ents: Vec<Entry>,
    index: Vec<u32>,
    pub dead: u32,
}
impl PropTable {
    #[inline(always)]
    fn h(k: PropKey, mask: usize) -> usize {
        (k.0.wrapping_mul(0x9E37_79B1) >> 12) as usize & mask
    }
    #[inline]
    pub fn find(&self, k: PropKey) -> Option<usize> {
        if self.index.is_empty() {
            return self.ents.iter().position(|e| e.key == k);
        }
        let mask = self.index.len() - 1;
        let mut i = Self::h(k, mask);
        loop {
            let e = self.index[i];
            if e == 0 {
                return None;
            }
            if self.ents[e as usize - 1].key == k {
                return Some(e as usize - 1);
            }
            i = i + 1 & mask;
        }
    }
    pub fn push(&mut self, k: PropKey, flags: u8) {
        self.ents.push(Entry { key: k, flags });
        let n = self.ents.len();
        if n <= 8 {
            return;
        }
        if n * 2 > self.index.len() {
            self.rehash();
            return;
        }
        self.put(k, n as u32);
    }
    fn put(&mut self, k: PropKey, n: u32) {
        let mask = self.index.len() - 1;
        let mut i = Self::h(k, mask);
        while self.index[i] != 0 {
            i = i + 1 & mask;
        }
        self.index[i] = n;
    }
    fn rehash(&mut self) {
        self.index = vec![0; (self.ents.len() * 4).next_power_of_two()];
        for i in 0..self.ents.len() {
            let k = self.ents[i].key;
            self.put(k, i as u32 + 1);
        }
    }
}

/// A hidden class. Shared shapes form a transition tree; `dict` shapes belong
/// to one object and get a fresh id on every change so inline caches miss.
pub struct Shape {
    pub id: u32,
    pub proto: Option<Obj>,
    parent: Option<Gc<Shape>>,
    key: PropKey,
    flags: u8,
    pub dict: bool,
    pub count: u32,
    table: Option<Box<PropTable>>,
    trans: Vec<(PropKey, u8, Gc<Shape>)>,
}
impl Shape {
    pub fn prune(&mut self) {
        self.trans.retain(|t| t.2.is_marked());
    }
}
impl Gc<Shape> {
    pub fn table<'a>(self) -> &'a PropTable {
        if self.table.is_none() {
            let mut chain = Vec::with_capacity(self.count as usize);
            let mut s = Some(self);
            let mut base = PropTable::default();
            while let Some(x) = s {
                if let Some(t) = &x.table {
                    base = (**t).clone();
                    break;
                }
                if x.key != PropKey::NONE {
                    chain.push((x.key, x.flags));
                }
                s = x.parent;
            }
            for (k, f) in chain.into_iter().rev() {
                base.push(k, f);
            }
            self.m().table = Some(Box::new(base));
        }
        unsafe { &*(&**self.table.as_ref().unwrap() as *const PropTable) }
    }
    #[inline]
    pub fn find(self, k: PropKey) -> Option<(usize, u8)> {
        if self.count == 0 {
            return None;
        }
        let t = self.table();
        t.find(k).map(|i| (i, t.ents[i].flags))
    }
}
impl Cell for Shape {
    const KIND: u8 = K_SHAPE;
    fn trace(&self, m: &mut Marker) {
        m.opt(self.proto);
        m.opt(self.parent);
    }
    fn extra(&self) -> usize {
        self.table.as_ref().map_or(0, |t| t.ents.capacity() * 8 + t.index.len() * 4 + 56) + self.trans.capacity() * 16
    }
}

pub struct Accessor {
    pub get: Value,
    pub set: Value,
}
impl Cell for Accessor {
    const KIND: u8 = K_ACC;
    fn trace(&self, m: &mut Marker) {
        m.val(self.get);
        m.val(self.set);
    }
}

/// A heap-allocated scope holding variables captured by closures.
pub struct Env {
    pub parent: Option<Gc<Env>>,
    pub vals: Box<[Value]>,
}
impl Cell for Env {
    const KIND: u8 = K_ENV;
    fn trace(&self, m: &mut Marker) {
        m.opt(self.parent);
        m.vals(&self.vals);
    }
    fn extra(&self) -> usize {
        self.vals.len() * 8
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Class {
    Object,
    Array,
    Function,
    Error,
    Boolean,
    Number,
    String,
    Symbol,
    BigInt,
    Date,
    RegExp,
    Map,
    Set,
    WeakMap,
    WeakSet,
    WeakRef,
    FinReg,
    Promise,
    Proxy,
    ArrayBuffer,
    Typed,
    DataView,
    Generator,
    AsyncGenerator,
    Iter,
    Arguments,
    Namespace,
    Host,
    Disposable,
    ShadowRealm,
    RawJson,
}

pub const F_EXT: u16 = 1;
/// `length`/`name`/`prototype` have not been materialised yet.
pub const F_LAZY: u16 = 2;
pub const F_FROZEN_EL: u16 = 4;
pub const F_SEALED_EL: u16 = 8;
/// Some index keys live in the shape table rather than in `elements`.
pub const F_SPARSE: u16 = 16;
pub const F_IS_PROTO: u16 = 32;
pub const F_LEN_RO: u16 = 64;
/// Behaviour differs from ordinary objects; property access takes slow paths.
pub const F_EXOTIC: u16 = 128;
pub const F_CALLABLE: u16 = 256;
pub const F_CTOR: u16 = 512;
pub const F_HTMLDDA: u16 = 1024;
pub const F_CLASS_CTOR: u16 = 2048;

pub type NativeFn = fn(&mut Vm, Value, &[Value]) -> Result<Value, Value>;

pub struct Closure {
    pub code: Gc<Code>,
    pub env: Option<Gc<Env>>,
    pub home: Option<Obj>,
    /// Class field initialiser for constructors.
    pub fields: Value,
    pub realm_url: u32,
}
pub struct Native {
    pub f: NativeFn,
    pub name: PropKey,
    pub len: u16,
    pub data: Vec<Value>,
}
pub struct Bound {
    pub target: Obj,
    pub this: Value,
    pub args: Vec<Value>,
}
pub struct PromiseData {
    pub state: u8,
    pub handled: bool,
    pub value: Value,
    pub reactions: Vec<Reaction>,
}
/// `handler` is a function, a suspended generator (await), or undefined.
#[derive(Clone, Copy)]
pub struct Reaction {
    pub ok: Value,
    pub err: Value,
    pub resolve: Value,
    pub reject: Value,
    pub promise: Value,
}
pub struct Buf {
    pub data: Vec<u8>,
    pub detached: bool,
    pub max: Option<usize>,
    pub shared: bool,
    /// `data` is the memory of a WebAssembly instance, which owns it.
    pub lent: bool,
    /// The object whose memory was lent.
    pub owner: Value,
    /// Immutable: the contents never change.
    pub fixed: bool,
    /// Where `data` is for memory shared between threads.
    pub mem: Option<std::sync::Arc<crate::builtins::atomics::Mem>>,
}
impl Buf {
    pub fn new(data: Vec<u8>) -> Buf {
        let owner = Value::UNDEF;
        Buf { data, detached: false, max: None, shared: false, lent: false, owner, fixed: false, mem: None }
    }
    /// Notices growth by another thread.
    pub fn refresh(&mut self) {
        if let Some(m) = &self.mem {
            unsafe { self.data.set_len(m.len()) };
        }
    }
}
impl Drop for Buf {
    fn drop(&mut self) {
        if self.lent {
            std::mem::forget(std::mem::take(&mut self.data));
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Ty {
    I8,
    U8,
    U8C,
    I16,
    U16,
    I32,
    U32,
    F16,
    F32,
    F64,
    I64,
    U64,
}
impl Ty {
    pub fn size(self) -> usize {
        match self {
            Ty::I8 | Ty::U8 | Ty::U8C => 1,
            Ty::I16 | Ty::U16 | Ty::F16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 => 4,
            _ => 8,
        }
    }
    pub fn is_big(self) -> bool {
        matches!(self, Ty::I64 | Ty::U64)
    }
}
pub struct Typed {
    pub ty: Ty,
    pub buf: Obj,
    pub off: usize,
    /// Fixed element (or byte, for DataView) length; None tracks the buffer.
    pub len: Option<usize>,
}
pub struct GenData {
    pub state: u8,
    pub regs: Vec<Value>,
    pub frame: Option<crate::interp::Frame>,
    pub queue: Vec<(u8, Value, Value)>,
    pub promise: Value,
}
pub struct IterData {
    pub kind: u8,
    pub src: Value,
    pub i: usize,
    pub epoch: u32,
    pub extra: Vec<Value>,
}
/// Embedder object. `ty`/`id` are interpreted by the embedder.
pub struct HostData {
    pub ty: u32,
    pub id: u64,
    pub ex: Option<&'static Exotic>,
    pub vals: Vec<Value>,
    pub any: Option<Box<dyn std::any::Any>>,
}
thread_local! {
    /// Extra tracing for embedder objects, for edges the engine cannot see.
    pub static HOST_TRACE: std::cell::Cell<Option<fn(&HostData, &mut Marker)>> = const { std::cell::Cell::new(None) };
}
/// Named/indexed property hooks for embedder objects.
pub struct Exotic {
    pub get: fn(&mut Vm, Obj, PropKey) -> Result<Option<Value>, Value>,
    /// Returns true when handled.
    pub set: fn(&mut Vm, Obj, PropKey, Value) -> Result<bool, Value>,
    pub delete: fn(&mut Vm, Obj, PropKey) -> Result<bool, Value>,
    pub keys: fn(&mut Vm, Obj) -> Vec<PropKey>,
}
#[derive(Default)]
pub struct MapData {
    pub ents: Vec<(Value, Value)>,
    index: Vec<u32>,
    pub size: usize,
    pub epoch: u32,
    logs: Vec<(u32, Vec<u32>)>,
}

pub enum Internal {
    None,
    Closure(Box<Closure>),
    Native(Box<Native>),
    Bound(Box<Bound>),
    Prim(Value),
    Date(f64),
    RegExp(Box<crate::regexp::RegData>),
    Map(Box<MapData>),
    Promise(Box<PromiseData>),
    Proxy(Box<(Value, Value)>),
    Buf(Box<Buf>),
    Typed(Box<Typed>),
    Gen(Box<GenData>),
    Iter(Box<IterData>),
    Host(Box<HostData>),
    /// Arguments object: the variables that its elements stand for, `u16::MAX` for none.
    Args(Box<(Gc<Env>, Vec<u16>)>),
    Vals(Box<Vec<Value>>),
    Inner(Box<dyn Inner>),
    Temporal(Box<crate::builtins::temporal::Data>),
}
/// Data of an object that only one part of the engine knows about.
pub trait Inner: std::any::Any {
    fn trace(&self, m: &mut Marker);
}

pub struct Object {
    pub shape: Gc<Shape>,
    pub slots: Vec<Value>,
    pub elements: Vec<Value>,
    pub int: Internal,
    /// Array length, or the realm of a function.
    pub alen: u32,
    pub flags: u16,
    pub class: Class,
}

impl Object {
    #[inline(always)]
    pub fn has(&self, f: u16) -> bool {
        self.flags & f != 0
    }
    #[inline(always)]
    pub fn callable(&self) -> bool {
        self.flags & F_CALLABLE != 0
    }
    pub fn is_ctor(&self) -> bool {
        self.flags & F_CTOR != 0
    }
    pub fn prim(&self) -> Value {
        if let Internal::Prim(v) = &self.int {
            *v
        } else {
            Value::UNDEF
        }
    }
}

impl Obj {
    /// Internal data is only reached through GC handles on a single thread.
    #[inline(always)]
    fn int_mut<'a>(self) -> &'a mut Internal {
        unsafe { &mut (*(self.addr() as *mut GcBox<Object>)).v.int }
    }
    pub fn closure<'a>(self) -> Option<&'a mut Closure> {
        if let Internal::Closure(c) = self.int_mut() {
            Some(&mut **c)
        } else {
            None
        }
    }
    pub fn map<'a>(self) -> &'a mut MapData {
        if let Internal::Map(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not a map")
        }
    }
    pub fn buf<'a>(self) -> &'a mut Buf {
        if let Internal::Buf(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not a buffer")
        }
    }
    pub fn typed<'a>(self) -> &'a mut Typed {
        if let Internal::Typed(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not a view")
        }
    }
    pub fn gen<'a>(self) -> &'a mut GenData {
        if let Internal::Gen(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not a generator")
        }
    }
    pub fn iter<'a>(self) -> &'a mut IterData {
        if let Internal::Iter(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not an iterator")
        }
    }
    pub fn promise<'a>(self) -> &'a mut PromiseData {
        if let Internal::Promise(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not a promise")
        }
    }
    pub fn native<'a>(self) -> &'a mut Native {
        if let Internal::Native(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not native")
        }
    }
    pub fn vals<'a>(self) -> &'a mut Vec<Value> {
        if let Internal::Vals(m) = self.int_mut() {
            &mut **m
        } else {
            panic!("not vals")
        }
    }
    pub fn host<'a>(self) -> Option<&'a mut HostData> {
        if let Internal::Host(m) = self.int_mut() {
            Some(&mut **m)
        } else {
            None
        }
    }
    /// Current element count of a typed array, or None when out of bounds.
    pub fn typed_len(self) -> Option<usize> {
        let t = self.typed();
        let b = t.buf.buf();
        if b.detached {
            return None;
        }
        if b.mem.is_some() {
            b.refresh();
        }
        let sz = if self.class == Class::DataView { 1 } else { t.ty.size() };
        match t.len {
            Some(n) => {
                if t.off + n * sz <= b.data.len() {
                    Some(n)
                } else {
                    None
                }
            }
            None => {
                if t.off <= b.data.len() {
                    Some((b.data.len() - t.off) / sz)
                } else {
                    None
                }
            }
        }
    }
    pub fn trace_ephemerons(self, m: &mut Marker) {
        if self.class != Class::WeakMap {
            return;
        }
        for (k, v) in &self.map().ents {
            if k.is_ptr() && Gc::<Object>::from_addr(k.ptr()).is_marked() {
                m.val(*v);
            }
        }
    }
    pub fn sweep_weak(self) {
        let alive = |v: Value| !v.is_ptr() || Gc::<Object>::from_addr(v.ptr()).is_marked();
        match self.class {
            Class::WeakMap | Class::WeakSet => {
                let d = self.map();
                let n = d.ents.len();
                d.ents.retain(|(k, _)| !k.is_empty() && alive(*k));
                if d.ents.len() != n {
                    d.rehash();
                }
            }
            Class::WeakRef => {
                if let Internal::Prim(v) = &mut self.m().int {
                    if !alive(*v) {
                        *v = Value::UNDEF;
                    }
                }
            }
            // [callback, (target, held, token)*]: dead targets become EMPTY and are reported by the VM.
            Class::FinReg => {
                let v = self.vals();
                for i in (1..v.len()).step_by(3) {
                    if !alive(v[i]) {
                        v[i] = Value::EMPTY;
                    }
                    if !alive(v[i + 2]) {
                        v[i + 2] = Value::UNDEF;
                    }
                }
            }
            _ => {}
        }
    }
}

impl Cell for Object {
    const KIND: u8 = K_OBJ;
    fn trace(&self, m: &mut Marker) {
        m.gc(self.shape);
        m.vals(&self.slots);
        m.vals(&self.elements);
        let me = || Gc::<Object>::from_addr(self as *const Object as usize - 8);
        if self.alen != 0 && matches!(self.class, Class::Function | Class::ShadowRealm | Class::Namespace) {
            m.realm(self.alen);
        }
        match &self.int {
            Internal::Args(a) => m.gc(a.0),
            Internal::None | Internal::Date(_) | Internal::Temporal(_) => {}
            Internal::Buf(b) => m.val(b.owner),
            Internal::Inner(x) => x.trace(m),
            Internal::Closure(c) => {
                m.gc(c.code);
                m.opt(c.env);
                m.opt(c.home);
                m.val(c.fields);
            }
            Internal::Native(n) => m.vals(&n.data),
            Internal::Bound(b) => {
                m.gc(b.target);
                m.val(b.this);
                m.vals(&b.args);
            }
            Internal::Prim(v) => {
                if self.class == Class::WeakRef {
                    m.weak.push(me())
                } else {
                    m.val(*v)
                }
            }
            Internal::RegExp(r) => m.gc(r.source),
            Internal::Map(d) => match self.class {
                Class::WeakMap | Class::WeakSet => m.weak.push(me()),
                _ => {
                    for (k, v) in &d.ents {
                        m.val(*k);
                        m.val(*v);
                    }
                }
            },
            Internal::Promise(p) => {
                m.val(p.value);
                for r in &p.reactions {
                    m.vals(&[r.ok, r.err, r.resolve, r.reject, r.promise]);
                }
            }
            Internal::Proxy(p) => {
                m.val(p.0);
                m.val(p.1);
            }
            Internal::Typed(t) => m.gc(t.buf),
            Internal::Gen(g) => {
                g.regs.iter().for_each(|x| m.stale(*x));
                m.val(g.promise);
                if let Some(f) = &g.frame {
                    f.trace(m);
                }
                for q in &g.queue {
                    m.val(q.1);
                    m.val(q.2);
                }
            }
            Internal::Iter(i) => {
                m.val(i.src);
                m.vals(&i.extra);
            }
            Internal::Host(h) => {
                m.vals(&h.vals);
                if let Some(f) = HOST_TRACE.with(|t| t.get()) {
                    f(h, m);
                }
            }
            Internal::Vals(v) => {
                if self.class == Class::FinReg {
                    m.weak.push(me());
                    m.val(v[0]);
                    for i in (1..v.len()).step_by(3) {
                        m.val(v[i + 1]);
                    }
                } else {
                    m.vals(v)
                }
            }
        }
    }
    fn extra(&self) -> usize {
        (self.slots.capacity() + self.elements.capacity()) * 8
            + match &self.int {
                Internal::None | Internal::Prim(_) | Internal::Date(_) => 0,
                Internal::Buf(b) => b.data.capacity() + 48,
                Internal::Map(d) => d.ents.capacity() * 16 + d.index.len() * 4 + 96,
                Internal::Gen(g) => 200 + g.regs.capacity() * 8,
                _ => 56,
            }
    }
}

impl MapData {
    /// SameValueZero key normalisation.
    pub fn norm(k: Value) -> Value {
        if k.is_double() {
            let d = k.as_double();
            if d == 0.0 {
                Value::int(0)
            } else {
                Value::num(d)
            }
        } else {
            k
        }
    }
    fn hash(k: Value) -> usize {
        if k.is_str() {
            return k.as_str().view().hash() as usize;
        }
        if k.is_big() {
            return k.as_big().iter_u64_digits().next().unwrap_or(0).wrapping_mul(0x9E3779B97F4A7C15) as usize >> 20;
        }
        (k.0.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 24) as usize
    }
    fn same(a: Value, b: Value) -> bool {
        a == b
            || a.is_str() && b.is_str() && a.as_str().eq_str(b.as_str())
            || a.is_big() && b.is_big() && *a.as_big() == *b.as_big()
    }
    pub fn find(&self, k: Value) -> Option<usize> {
        if self.index.is_empty() {
            return None;
        }
        let mask = self.index.len() - 1;
        let mut i = Self::hash(k) & mask;
        loop {
            let e = self.index[i];
            if e == 0 {
                return None;
            }
            if Self::same(self.ents[e as usize - 1].0, k) {
                return Some(e as usize - 1);
            }
            i = i + 1 & mask;
        }
    }
    pub fn get(&self, k: Value) -> Option<Value> {
        self.find(Self::norm(k)).map(|i| self.ents[i].1)
    }
    pub fn set(&mut self, k: Value, v: Value) {
        let k = Self::norm(k);
        if let Some(i) = self.find(k) {
            self.ents[i].1 = v;
            return;
        }
        if (self.ents.len() + 1) * 2 > self.index.len() {
            if self.size * 2 < self.ents.len() {
                let dead: Vec<u32> =
                    self.ents.iter().enumerate().filter(|(_, e)| e.0.is_empty()).map(|(i, _)| i as u32).collect();
                self.ents.retain(|e| !e.0.is_empty());
                if self.logs.len() >= 8 {
                    self.logs.remove(0);
                }
                self.logs.push((self.epoch, dead));
                self.epoch += 1;
            }
            self.rehash();
        }
        self.ents.push((k, v));
        self.size += 1;
        self.put(k, self.ents.len() as u32);
    }
    fn put(&mut self, k: Value, n: u32) {
        let mask = self.index.len() - 1;
        let mut i = Self::hash(k) & mask;
        while self.index[i] != 0 {
            i = i + 1 & mask;
        }
        self.index[i] = n;
    }
    fn rehash(&mut self) {
        self.index = vec![0; ((self.ents.len() + 1) * 3).next_power_of_two().max(8)];
        for i in 0..self.ents.len() {
            let k = self.ents[i].0;
            if !k.is_empty() {
                self.put(k, i as u32 + 1);
            }
        }
        self.size = self.ents.iter().filter(|e| !e.0.is_empty()).count();
    }
    /// The slot stays indexed (as EMPTY) so probe chains are not broken.
    pub fn delete(&mut self, k: Value) -> bool {
        match self.find(Self::norm(k)) {
            Some(i) => {
                self.ents[i] = (Value::EMPTY, Value::UNDEF);
                self.size -= 1;
                true
            }
            None => false,
        }
    }
    pub fn clear(&mut self) {
        self.logs.push((self.epoch, (0..self.ents.len() as u32).collect()));
        self.epoch += 1;
        self.ents.clear();
        self.index.clear();
        self.size = 0;
    }
    /// Advances an iterator position across compactions; returns the next live entry.
    pub fn next(&self, i: &mut usize, epoch: &mut u32) -> Option<(Value, Value)> {
        for (e, dead) in &self.logs {
            if *e >= *epoch {
                *i -= dead.partition_point(|d| (*d as usize) < *i);
            }
        }
        *epoch = self.epoch;
        while *i < self.ents.len() {
            let e = self.ents[*i];
            *i += 1;
            if !e.0.is_empty() {
                return Some(e);
            }
        }
        None
    }
}

/// A property as seen by [[GetOwnProperty]].
#[derive(Clone, Copy)]
pub enum Prop {
    Data(Value, u8),
    Acc(Value, Value, u8),
}
impl Prop {
    pub fn flags(&self) -> u8 {
        match self {
            Prop::Data(_, f) | Prop::Acc(_, _, f) => *f,
        }
    }
}

/// Partial property descriptor for [[DefineOwnProperty]].
#[derive(Clone, Copy, Default)]
pub struct Desc {
    pub value: Option<Value>,
    pub get: Option<Value>,
    pub set: Option<Value>,
    /// Attribute bits given explicitly...
    pub mask: u8,
    /// ...and their values.
    pub bits: u8,
}
impl Desc {
    pub fn data(v: Value, f: u8) -> Desc {
        Desc { value: Some(v), mask: WEC, bits: f, ..Default::default() }
    }
    pub fn is_acc(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }
}

impl Vm {
    pub fn new_shape(&mut self, proto: Option<Obj>, dict: bool) -> Gc<Shape> {
        self.shape_id += 1;
        if let Some(p) = proto {
            p.m().flags |= F_IS_PROTO;
        }
        self.heap.alloc(Shape {
            id: self.shape_id,
            proto,
            parent: None,
            key: PropKey::NONE,
            flags: 0,
            dict,
            count: 0,
            table: None,
            trans: vec![],
        })
    }
    /// Root shape for objects with the given prototype.
    pub fn root_shape(&mut self, proto: Option<Obj>) -> Gc<Shape> {
        let k = proto.map_or(0, |p| p.addr());
        let c = k / 88 % 64;
        if let (a, Some(s)) = self.shape_cache[c] {
            if a == k {
                return s;
            }
        }
        let s = self.root_shape_slow(k, proto);
        self.shape_cache[c] = (k, Some(s));
        s
    }
    fn root_shape_slow(&mut self, k: usize, proto: Option<Obj>) -> Gc<Shape> {
        if let Some(s) = self.root_shapes.get(&k) {
            return *s;
        }
        let s = self.new_shape(proto, false);
        self.root_shapes.insert(k, s);
        s
    }
    #[inline]
    pub fn alloc_obj(&mut self, shape: Gc<Shape>, class: Class, int: Internal) -> Obj {
        self.heap.alloc(Object { shape, slots: Vec::new(), elements: Vec::new(), int, alen: 0, flags: F_EXT, class })
    }
    pub fn new_obj_with(&mut self, proto: Option<Obj>, class: Class, int: Internal) -> Obj {
        let s = self.root_shape(proto);
        self.alloc_obj(s, class, int)
    }
    #[inline]
    pub fn new_object(&mut self) -> Obj {
        self.alloc_obj(self.obj_shape, Class::Object, Internal::None)
    }
    pub fn new_array(&mut self, v: Vec<Value>) -> Obj {
        let mut o = self.alloc_obj(self.arr_shape, Class::Array, Internal::None);
        o.alen = v.len() as u32;
        self.heap.allocated += v.capacity() * 8;
        o.elements = v;
        o
    }
    pub(crate) fn proto_changed(&mut self, o: Obj) {
        if o.has(F_IS_PROTO) {
            self.proto_epoch += 1;
        }
    }

    /// Appends a property known to be absent. The order of slots equals the
    /// order of shape entries.
    pub fn add_prop(&mut self, mut o: Obj, k: PropKey, v: Value, flags: u8) {
        if o.has(F_LAZY) {
            self.materialize(o);
        }
        self.proto_changed(o);
        if k.is_index() {
            o.flags |= F_SPARSE;
        }
        let s = o.shape;
        if s.dict || s.count >= 128 || o.has(F_IS_PROTO) && s.count >= 8 {
            self.make_dict(o);
            self.shape_id += 1;
            let id = self.shape_id;
            let s = o.shape.m();
            s.id = id;
            s.count += 1;
            s.table.as_mut().unwrap().push(k, flags);
        } else if let Some(t) = s.trans.iter().find(|t| t.0 == k && t.1 == flags) {
            o.shape = t.2;
        } else {
            self.shape_id += 1;
            // The newest shape takes over its parent's table to avoid O(n^2) copies.
            let table = if s.trans.is_empty() {
                s.m().table.take().map(|mut t| {
                    t.push(k, flags);
                    t
                })
            } else {
                None
            };
            let n = self.heap.alloc(Shape {
                id: self.shape_id,
                proto: s.proto,
                parent: Some(s),
                key: k,
                flags,
                dict: false,
                count: s.count + 1,
                table,
                trans: vec![],
            });
            s.m().trans.push((k, flags, n));
            o.shape = n;
        }
        if o.slots.len() == o.slots.capacity() {
            let add = if o.slots.capacity() == 0 { 2 } else { o.slots.capacity() };
            o.slots.reserve_exact(add);
            self.heap.allocated += add * 8;
        }
        o.slots.push(v);
    }
    pub fn make_dict(&mut self, mut o: Obj) {
        if o.shape.dict {
            return;
        }
        let t = o.shape.table().clone();
        let s = self.new_shape(o.shape.proto, true);
        s.m().count = t.ents.len() as u32;
        s.m().table = Some(Box::new(t));
        o.shape = s;
    }
    pub fn set_prop_flags(&mut self, o: Obj, slot: usize, flags: u8) {
        self.proto_changed(o);
        self.make_dict(o);
        self.shape_id += 1;
        let id = self.shape_id;
        let shape = o.shape;
        let s = shape.m();
        s.id = id;
        s.table.as_mut().unwrap().ents[slot].flags = flags;
    }
    pub fn remove_prop(&mut self, mut o: Obj, slot: usize) {
        self.proto_changed(o);
        self.make_dict(o);
        self.shape_id += 1;
        let id = self.shape_id;
        let shape = o.shape;
        let s = shape.m();
        s.id = id;
        let t = s.table.as_mut().unwrap();
        // Keep the hash chain intact: the entry stays but matches no real key.
        t.ents[slot].key = PropKey::NONE;
        t.dead += 1;
        o.slots[slot] = Value::UNDEF;
        if t.dead > 32 && t.dead as usize * 2 > t.ents.len() {
            let mut keep = t.ents.iter().map(|e| e.key != PropKey::NONE).collect::<Vec<_>>().into_iter();
            o.slots.retain(|_| keep.next().unwrap());
            t.ents.retain(|e| e.key != PropKey::NONE);
            t.dead = 0;
            t.index.clear();
            if t.ents.len() > 8 {
                t.rehash();
            }
            s.count = t.ents.len() as u32;
        }
    }
    pub fn set_proto_raw(&mut self, mut o: Obj, p: Option<Obj>) {
        if o.shape.proto == p {
            return;
        }
        self.proto_changed(o);
        if let Some(p) = p {
            p.m().flags |= F_IS_PROTO;
        }
        if o.shape.count == 0 {
            o.shape = self.root_shape(p);
            return;
        }
        self.make_dict(o);
        self.shape_id += 1;
        let id = self.shape_id;
        let shape = o.shape;
        let s = shape.m();
        s.id = id;
        s.proto = p;
    }
    /// Moves dense elements into the shape table so that they can have
    /// individual attributes.
    pub fn make_sparse(&mut self, mut o: Obj) {
        let el = std::mem::take(&mut o.elements);
        let f = if o.has(F_FROZEN_EL) {
            E
        } else if o.has(F_SEALED_EL) {
            W | E
        } else {
            WEC
        };
        o.flags &= !(F_FROZEN_EL | F_SEALED_EL);
        o.flags |= F_SPARSE;
        for (i, v) in el.into_iter().enumerate() {
            if !v.is_empty() {
                self.add_prop(o, PropKey::index(i as u32), v, f);
            }
        }
    }
}
impl Heap {
    /// Bootstrap shape used before any prototype exists.
    pub fn alloc_shape0(&mut self) -> Gc<Shape> {
        self.alloc(Shape {
            id: 1,
            proto: None,
            parent: None,
            key: PropKey::NONE,
            flags: 0,
            dict: false,
            count: 0,
            table: None,
            trans: vec![],
        })
    }
}
