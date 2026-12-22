//! WebAssembly modules and instances.
//!
//! A module is checked once and its functions are compiled when they are first
//! called. Every function is reached through a [`Func`] record, whose code
//! starts out as a stub that compiles it. Compiled code belongs to the module,
//! so all instances share it.
use super::*;
use crate::gc::Marker;
use crate::object::*;
use crate::value::*;
use crate::{Res, Vm, P};
use ir::types;
use std::collections::HashMap;
use std::ops::Range;
use wasmparser::{ConstExpr, ExternalKind, Operator, Parser, Payload, TypeRef, ValType};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Vt {
    I32,
    I64,
    F32,
    F64,
    V128,
    Func,
    Extern,
}
impl Vt {
    fn of(v: ValType) -> Option<Vt> {
        Some(match v {
            ValType::I32 => Vt::I32,
            ValType::I64 => Vt::I64,
            ValType::F32 => Vt::F32,
            ValType::F64 => Vt::F64,
            ValType::V128 => Vt::V128,
            ValType::Ref(r) if r.is_func_ref() => Vt::Func,
            ValType::Ref(r) if r.is_extern_ref() => Vt::Extern,
            _ => return None,
        })
    }
    pub fn ir(self) -> ir::Type {
        match self {
            Vt::I32 => types::I32,
            Vt::F32 => types::F32,
            Vt::F64 => types::F64,
            Vt::V128 => types::I8X16,
            _ => types::I64,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Vt::I32 => "i32",
            Vt::I64 => "i64",
            Vt::F32 => "f32",
            Vt::F64 => "f64",
            Vt::V128 => "v128",
            Vt::Func => "funcref",
            Vt::Extern => "externref",
        }
    }
    pub fn null(self) -> u64 {
        if self == Vt::Extern {
            Value::NULL.0
        } else {
            0
        }
    }
    pub fn trace(self, x: u64, m: &mut Marker) {
        match self {
            Vt::Extern => m.val(Value(x)),
            Vt::Func if x != 0 => m.gc(unsafe { (*(x as *const Func)).home }),
            _ => {}
        }
    }
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct FnTy {
    pub params: Vec<Vt>,
    pub results: Vec<Vt>,
}
/// A function type with the code that connects it to the outside.
pub struct Sig {
    pub ty: FnTy,
    /// Calls a function with arguments from a buffer.
    pub enter: Cell<*const u8>,
    /// Stands in for functions that are not compiled yet.
    pub lazy: Cell<*const u8>,
    /// Passes a call on to a JavaScript function.
    pub host: Cell<*const u8>,
}
/// What all modules of one engine share.
pub struct Engine {
    pub jit: RefCell<Jit>,
    pub sigs: RefCell<Vec<Rc<Sig>>>,
    ids: RefCell<HashMap<FnTy, u32>>,
    mem: Rc<CodeMem>,
    /// Every instance that has not been collected (weak references).
    live: RefCell<Vec<Obj>>,
    /// How many calls into compiled code are under way.
    depth: Cell<u32>,
}
/// Held while compiled code may run.
pub struct Running(Rc<Engine>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.depth.set(self.0.depth.get() - 1);
    }
}
impl Engine {
    pub fn new() -> Option<Rc<Engine>> {
        let jit = Jit::new()?;
        let mem = jit.mem.clone();
        Some(Rc::new(Engine {
            jit: RefCell::new(jit),
            sigs: Default::default(),
            ids: Default::default(),
            mem,
            live: Default::default(),
            depth: Cell::new(0),
        }))
    }
    pub fn running(self: &Rc<Self>) -> Running {
        self.depth.set(self.depth.get() + 1);
        Running(self.clone())
    }
    /// Compiled code holds instances and function references where the
    /// collector cannot tell them apart from numbers (or does not look at all:
    /// a record is not a cell). While any runs, every instance stays.
    pub fn mark(&self, m: &mut Marker) {
        if self.depth.get() > 0 {
            self.live.borrow().iter().for_each(|o| m.gc(*o));
        }
    }
    /// Forgets the instances that are about to be freed.
    pub fn sweep(&self) {
        self.live.borrow_mut().retain(|o| o.is_marked());
    }
    pub fn sig(&self, t: FnTy) -> u32 {
        if let Some(i) = self.ids.borrow().get(&t) {
            return *i;
        }
        let mut s = self.sigs.borrow_mut();
        let null = std::ptr::null();
        s.push(Rc::new(Sig { ty: t.clone(), enter: Cell::new(null), lazy: Cell::new(null), host: Cell::new(null) }));
        self.ids.borrow_mut().insert(t, s.len() as u32 - 1);
        s.len() as u32 - 1
    }
    /// One of the connecting pieces of code, made when first needed.
    pub fn glue(&self, sig: u32, which: wasm_ops::Glue) -> Result<*const u8, String> {
        let s = self.sigs.borrow()[sig as usize].clone();
        let c = match which {
            wasm_ops::Glue::Enter => &s.enter,
            wasm_ops::Glue::Lazy => &s.lazy,
            wasm_ops::Glue::Host => &s.host,
        };
        if c.get().is_null() {
            let mut j = self.jit.borrow_mut();
            j.mem = self.mem.clone();
            c.set(wasm_ops::glue(&mut j, &s.ty, which)?);
        }
        Ok(c.get())
    }
}

pub struct Import {
    pub module: String,
    pub name: String,
    pub kind: Kind,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Func(u32),
    Table(TableTy),
    Mem(MemTy),
    Global(Vt, bool),
}
#[derive(Clone, Copy, PartialEq)]
pub struct TableTy {
    pub ty: Vt,
    pub min: u32,
    pub max: Option<u32>,
}
#[derive(Clone, Copy, PartialEq)]
pub struct MemTy {
    pub min: u32,
    pub max: Option<u32>,
    pub shared: bool,
}
#[derive(Clone)]
pub enum Init {
    /// A constant, as raw bits.
    Const(u128),
    Global(u32),
    Func(u32),
    /// Arithmetic of the extended constant expressions.
    Ops(Vec<Init>, Vec<u8>),
}
pub struct Elem {
    pub ty: Vt,
    pub items: Vec<Init>,
    /// The table and offset of an active segment.
    pub at: Option<(u32, Init)>,
    pub declared: bool,
}
pub struct Data {
    pub bytes: Range<usize>,
    pub at: Option<Init>,
}
pub struct Module {
    pub eng: Rc<Engine>,
    pub bytes: Vec<u8>,
    pub types: Vec<FnTy>,
    pub sigs: Vec<u32>,
    pub imports: Vec<Import>,
    /// Type of every function, imported ones first.
    pub funcs: Vec<u32>,
    pub nfi: usize,
    pub tables: Vec<(TableTy, Option<Init>)>,
    pub nti: usize,
    pub mem: Option<MemTy>,
    pub mem_in: bool,
    pub globals: Vec<(Vt, bool, Init)>,
    pub ngi: usize,
    pub exports: Vec<(String, u8, u32)>,
    pub start: Option<u32>,
    pub elems: Vec<Elem>,
    pub datas: Vec<Data>,
    pub bodies: Vec<Range<usize>>,
    pub custom: Vec<(String, Range<usize>)>,
    code: RefCell<Vec<*const u8>>,
    mem_code: Rc<CodeMem>,
}

fn features() -> wasmparser::WasmFeatures {
    use wasmparser::WasmFeatures as F;
    F::WASM2 | F::TAIL_CALL | F::EXTENDED_CONST | F::THREADS | F::RELAXED_SIMD
}
fn init(e: &ConstExpr) -> Result<Init, String> {
    let (mut o, mut st, mut code) = (vec![], 0, vec![]);
    for op in e.get_operators_reader() {
        let v = match op.map_err(|e| e.to_string())? {
            Operator::I32Const { value } => Init::Const(value as u32 as u128),
            Operator::I64Const { value } => Init::Const(value as u64 as u128),
            Operator::F32Const { value } => Init::Const(value.bits() as u128),
            Operator::F64Const { value } => Init::Const(value.bits() as u128),
            Operator::V128Const { value } => Init::Const(value.i128() as u128),
            Operator::GlobalGet { global_index } => Init::Global(global_index),
            Operator::RefFunc { function_index } => Init::Func(function_index),
            Operator::RefNull { hty } => {
                let ext = wasmparser::RefType::new(true, hty).is_some_and(|r| r.is_extern_ref());
                Init::Const(if ext { Vt::Extern } else { Vt::Func }.null() as u128)
            }
            Operator::End => break,
            x => {
                code.push(match x {
                    Operator::I32Add => 1,
                    Operator::I32Sub => 2,
                    Operator::I32Mul => 3,
                    Operator::I64Add => 4,
                    Operator::I64Sub => 5,
                    Operator::I64Mul => 6,
                    _ => return Err("unsupported constant expression".into()),
                });
                st -= 1;
                continue;
            }
        };
        code.push(0);
        o.push(v);
        st += 1;
    }
    if o.len() == 1 && st == 1 {
        return Ok(o.pop().unwrap());
    }
    Ok(Init::Ops(o, code))
}
impl Module {
    pub fn parse(eng: &Rc<Engine>, bytes: Vec<u8>) -> Result<Rc<Module>, String> {
        let say = |e: wasmparser::BinaryReaderError| format!("{} @+{}", e.message(), e.offset());
        let mut v = wasmparser::Validator::new_with_features(features());
        v.validate_all(&bytes).map_err(say)?;
        let mut m = Module {
            eng: eng.clone(),
            bytes: vec![],
            types: vec![],
            sigs: vec![],
            imports: vec![],
            funcs: vec![],
            nfi: 0,
            tables: vec![],
            nti: 0,
            mem: None,
            mem_in: false,
            globals: vec![],
            ngi: 0,
            exports: vec![],
            start: None,
            elems: vec![],
            datas: vec![],
            bodies: vec![],
            custom: vec![],
            code: Default::default(),
            mem_code: Default::default(),
        };
        let vt = |v: ValType| Vt::of(v).ok_or_else(|| "unsupported value type".to_string());
        let table = |t: wasmparser::TableType| -> Result<TableTy, String> {
            let max = t.maximum.map(|m| m.min(u32::MAX as u64) as u32);
            Ok(TableTy { ty: vt(ValType::Ref(t.element_type))?, min: t.initial as u32, max })
        };
        let mem = |t: wasmparser::MemoryType| MemTy {
            min: t.initial as u32,
            max: t.maximum.map(|m| m as u32),
            shared: t.shared,
        };
        for p in Parser::new(0).parse_all(&bytes) {
            match p.map_err(say)? {
                Payload::TypeSection(r) => {
                    for t in r.into_iter_err_on_gc_types() {
                        let t = t.map_err(say)?;
                        let params = t.params().iter().map(|v| vt(*v)).collect::<Result<_, _>>()?;
                        let results = t.results().iter().map(|v| vt(*v)).collect::<Result<_, _>>()?;
                        let t = FnTy { params, results };
                        m.sigs.push(eng.sig(t.clone()));
                        m.types.push(t);
                    }
                }
                Payload::ImportSection(r) => {
                    for i in r.into_imports() {
                        let i = i.map_err(say)?;
                        let kind = match i.ty {
                            TypeRef::Func(t) | TypeRef::FuncExact(t) => {
                                m.funcs.push(t);
                                m.nfi += 1;
                                Kind::Func(t)
                            }
                            TypeRef::Table(t) => {
                                let t = table(t)?;
                                m.tables.push((t, None));
                                m.nti += 1;
                                Kind::Table(t)
                            }
                            TypeRef::Memory(t) => {
                                m.mem = Some(mem(t));
                                m.mem_in = true;
                                Kind::Mem(mem(t))
                            }
                            TypeRef::Global(g) => {
                                let t = vt(g.content_type)?;
                                m.globals.push((t, g.mutable, Init::Const(0)));
                                m.ngi += 1;
                                Kind::Global(t, g.mutable)
                            }
                            TypeRef::Tag(_) => return Err("exception tags are not supported".into()),
                        };
                        m.imports.push(Import { module: i.module.into(), name: i.name.into(), kind });
                    }
                }
                Payload::FunctionSection(r) => {
                    for t in r {
                        m.funcs.push(t.map_err(say)?);
                    }
                }
                Payload::TableSection(r) => {
                    for t in r {
                        let t = t.map_err(say)?;
                        let i = match &t.init {
                            wasmparser::TableInit::RefNull => None,
                            wasmparser::TableInit::Expr(e) => Some(init(e)?),
                        };
                        m.tables.push((table(t.ty)?, i));
                    }
                }
                Payload::MemorySection(r) => {
                    for t in r {
                        m.mem = Some(mem(t.map_err(say)?));
                    }
                }
                Payload::GlobalSection(r) => {
                    for g in r {
                        let g = g.map_err(say)?;
                        m.globals.push((vt(g.ty.content_type)?, g.ty.mutable, init(&g.init_expr)?));
                    }
                }
                Payload::ExportSection(r) => {
                    for e in r {
                        let e = e.map_err(say)?;
                        let k = match e.kind {
                            ExternalKind::Func | ExternalKind::FuncExact => 0,
                            ExternalKind::Table => 1,
                            ExternalKind::Memory => 2,
                            ExternalKind::Global => 3,
                            ExternalKind::Tag => return Err("exception tags are not supported".into()),
                        };
                        m.exports.push((e.name.into(), k, e.index));
                    }
                }
                Payload::StartSection { func, .. } => m.start = Some(func),
                Payload::ElementSection(r) => {
                    for e in r {
                        let e = e.map_err(say)?;
                        let mut items = vec![];
                        let ty = match e.items {
                            wasmparser::ElementItems::Functions(f) => {
                                for i in f {
                                    items.push(Init::Func(i.map_err(say)?));
                                }
                                Vt::Func
                            }
                            wasmparser::ElementItems::Expressions(t, x) => {
                                for i in x {
                                    items.push(init(&i.map_err(say)?)?);
                                }
                                vt(ValType::Ref(t))?
                            }
                        };
                        let (at, declared) = match e.kind {
                            wasmparser::ElementKind::Active { table_index, offset_expr } => {
                                (Some((table_index.unwrap_or(0), init(&offset_expr)?)), false)
                            }
                            wasmparser::ElementKind::Passive => (None, false),
                            wasmparser::ElementKind::Declared => (None, true),
                        };
                        m.elems.push(Elem { ty, items, at, declared });
                    }
                }
                Payload::DataSection(r) => {
                    for d in r {
                        let d = d.map_err(say)?;
                        let end = d.range.end as usize;
                        let at = match d.kind {
                            wasmparser::DataKind::Active { offset_expr, .. } => Some(init(&offset_expr)?),
                            wasmparser::DataKind::Passive => None,
                        };
                        m.datas.push(Data { bytes: end - d.data.len()..end, at });
                    }
                }
                Payload::CodeSectionEntry(b) => m.bodies.push(b.range().start as usize..b.range().end as usize),
                Payload::CustomSection(c) => {
                    let end = c.range().end as usize;
                    m.custom.push((c.name().into(), end - c.data().len()..end));
                }
                _ => {}
            }
        }
        m.bytes = bytes;
        m.code = RefCell::new(vec![std::ptr::null(); m.bodies.len()]);
        Ok(Rc::new(m))
    }
    /// The type of a function as the engine numbers them.
    pub fn sig_of(&self, f: usize) -> u32 {
        self.sigs[self.funcs[f] as usize]
    }
}

// ---- what compiled code sees ----
/// A function as compiled code knows it. Every compiled function gets the
/// record it was called through as its first argument.
#[repr(C)]
pub struct Func {
    pub code: *const u8,
    pub ctx: *mut Ctx,
    pub sig: u32,
    pub idx: u32,
    /// The JavaScript function, once there is one.
    pub js: Value,
    /// The object that keeps this record alive.
    pub home: Obj,
}
/// The instance a function runs in.
///
/// # Safety
/// `f` must belong to a live instance.
pub unsafe fn inst_of<'a>(f: *mut Func) -> &'a Inst {
    &*(*(*f).ctx).inst
}
pub const FUNC: i64 = std::mem::size_of::<Func>() as i64;
#[repr(C)]
pub struct Head {
    pub ptr: *mut u8,
    pub len: usize,
}
/// The start of an instance's own memory. Its globals follow.
#[repr(C)]
pub struct Ctx {
    pub limit: usize,
    pub funcs: *mut Func,
    pub base: *mut u8,
    pub mem: *mut Head,
    pub tables: *const *mut Head,
    pub inst: *mut Inst,
    pub vm: *mut Vm,
    _p: usize,
}
pub const GLOBALS: usize = std::mem::size_of::<Ctx>();

pub struct Inst {
    pub module: Rc<Module>,
    pub ctx: Box<[u128]>,
    pub funcs: Box<[Func]>,
    pub mem: Option<Obj>,
    pub tables: Vec<Obj>,
    heads: Box<[*mut Head]>,
    /// Objects of imported and exported globals.
    pub globals: Vec<Option<Obj>>,
    elems: Vec<Vec<u64>>,
    datas: Vec<bool>,
    /// Wrappers of imported JavaScript functions that are exported again.
    pub wraps: Vec<(usize, Value)>,
    /// Instances whose functions this one imports: the records copied from
    /// them point into their memory.
    deps: Vec<Obj>,
}
pub struct Mem {
    pub zone: Zone,
    pub head: Box<Head>,
    pub ty: MemTy,
    pub buf: Option<Obj>,
}
pub struct Table {
    pub ty: TableTy,
    pub head: Box<Head>,
    pub data: Vec<u64>,
}
pub struct Global {
    pub ty: Vt,
    pub mutable: bool,
    pub cell: *mut u128,
    own: Option<Box<u128>>,
    home: Option<Obj>,
}
impl Inner for Rc<Module> {
    fn trace(&self, _: &mut Marker) {}
}
impl Inner for Inst {
    fn trace(&self, m: &mut Marker) {
        for f in &self.funcs {
            m.val(f.js);
        }
        self.wraps.iter().for_each(|w| m.val(w.1));
        self.deps.iter().for_each(|d| m.gc(*d));
        m.opt(self.mem);
        self.tables.iter().for_each(|t| m.gc(*t));
        self.globals.iter().for_each(|t| m.opt(*t));
        for (i, (t, _, _)) in self.module.globals.iter().enumerate().skip(self.module.ngi) {
            t.trace(self.ctx[GLOBALS / 16 + i] as u64, m);
        }
        for (e, t) in self.elems.iter().zip(&self.module.elems) {
            e.iter().for_each(|x| t.ty.trace(*x, m));
        }
    }
}
impl Inner for Mem {
    fn trace(&self, m: &mut Marker) {
        m.opt(self.buf);
    }
}
impl Inner for Table {
    fn trace(&self, m: &mut Marker) {
        self.data.iter().for_each(|x| self.ty.ty.trace(*x, m));
    }
}
impl Inner for Global {
    fn trace(&self, m: &mut Marker) {
        m.opt(self.home);
        if self.own.is_some() {
            self.ty.trace(unsafe { *self.cell } as u64, m);
        }
    }
}
pub const PAGE: usize = 65536;
pub const MAX_PAGES: u32 = 65536;
const MAX_TABLE: u32 = 10_000_000;

impl Mem {
    pub fn new(ty: MemTy) -> Option<Mem> {
        let zone = Zone::new()?;
        let len = ty.min as usize * PAGE;
        if ty.min > MAX_PAGES || !zone.grow(0, len) {
            return None;
        }
        let head = Box::new(Head { ptr: zone.base, len });
        Some(Mem { zone, head, ty, buf: None })
    }
    /// Adds pages and returns how many there were.
    pub fn grow(&mut self, by: u32) -> Option<u32> {
        let old = (self.head.len / PAGE) as u32;
        let new = old.checked_add(by)?;
        if new > self.ty.max.unwrap_or(MAX_PAGES).min(MAX_PAGES) || !self.zone.grow(self.head.len, new as usize * PAGE)
        {
            return None;
        }
        self.head.len = new as usize * PAGE;
        // The buffer scripts have seen so far is of no use from here on.
        if let Some(b) = self.buf.take() {
            let b = b.buf();
            if self.ty.shared {
                return Some(old);
            }
            b.detached = true;
            std::mem::forget(std::mem::take(&mut b.data));
        }
        Some(old)
    }
    pub fn bytes(&self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.head.ptr, self.head.len) }
    }
}
impl Table {
    pub fn new(ty: TableTy, fill: u64) -> Option<Table> {
        if ty.min > MAX_TABLE {
            return None;
        }
        let mut data = vec![fill; ty.min as usize];
        let head = Box::new(Head { ptr: data.as_mut_ptr() as *mut u8, len: data.len() });
        Some(Table { ty, head, data })
    }
    pub fn grow(&mut self, by: u32, fill: u64) -> Option<u32> {
        let old = self.data.len() as u32;
        let new = old.checked_add(by)?;
        if new > self.ty.max.unwrap_or(MAX_TABLE).min(MAX_TABLE) {
            return None;
        }
        self.data.resize(new as usize, fill);
        *self.head = Head { ptr: self.data.as_mut_ptr() as *mut u8, len: self.data.len() };
        Some(old)
    }
}
impl Global {
    pub fn new(ty: Vt, mutable: bool, v: u128) -> Global {
        let mut own = Box::new(v);
        Global { ty, mutable, cell: &mut *own, own: Some(own), home: None }
    }
}

/// The internal data of one of our objects.
pub fn inner<T: 'static>(o: Obj) -> Option<&'static mut T> {
    match &mut o.m().int {
        Internal::Inner(b) => {
            let b: &mut dyn std::any::Any = &mut **b;
            b.downcast_mut::<T>().map(|r| unsafe { &mut *(r as *mut T) })
        }
        _ => None,
    }
}

// ---- traps ----
pub const T_UNREACHABLE: usize = 2;
pub const T_DIV: usize = 3;
pub const T_OVERFLOW: usize = 4;
pub const T_TABLE: usize = 5;
pub const T_SIG: usize = 6;
pub const T_FLOAT: usize = 7;
pub const T_STACK: usize = 8;
pub const T_ALIGN: usize = 9;
pub const T_ELEM: usize = 10;
/// A JavaScript exception is on its way out.
const T_THROWN: usize = 11;
const T_COMPILE: usize = 12;
thread_local! {
    static THROWN: Cell<Value> = const { Cell::new(Value::UNDEF) };
    static WHY: RefCell<String> = const { RefCell::new(String::new()) };
}
fn trap_error(vm: &mut Vm, t: usize) -> Value {
    let m = match t {
        OUTSIDE => "memory access out of bounds",
        T_UNREACHABLE => "unreachable",
        T_DIV => "divide by zero",
        T_OVERFLOW => "divide result unrepresentable",
        T_TABLE => "table index is out of bounds",
        T_SIG => "null function or function signature mismatch",
        T_FLOAT => "float unrepresentable in integer range",
        T_ALIGN => "operation does not support unaligned accesses",
        T_ELEM => "element segment out of bounds",
        T_STACK => return vm.new_error(P::RangeError, "Maximum call stack size exceeded"),
        T_THROWN => return THROWN.replace(Value::UNDEF),
        _ => {
            let w = WHY.take();
            return vm.new_error(P::RuntimeError, &w);
        }
    };
    vm.new_error(P::RuntimeError, m)
}

/// Calls a function with raw arguments; `buf` holds the results afterwards.
pub fn call(vm: &mut Vm, f: *mut Func, buf: &mut [u128]) -> Res<()> {
    vm.check_native_stack()?;
    let r = unsafe {
        let eng = inst_of(f).module.eng.clone();
        let _running = eng.running();
        match eng.glue((*f).sig, wasm_ops::Glue::Enter) {
            Err(m) => return Err(vm.new_error(P::RuntimeError, &m)),
            Ok(g) => run(g, f as usize, buf.as_mut_ptr() as usize),
        }
    };
    r.map_err(|t| trap_error(vm, t))
}

// ---- what compiled code calls ----
// These run on top of compiled code. They must not own anything when they
// leave through a trap.
pub unsafe extern "C" fn h_trap(code: usize) -> ! {
    leave(code)
}
/// Compiles the function and returns its code.
pub unsafe extern "C" fn h_compile(f: *mut Func) -> *const u8 {
    let ok = {
        let m = &inst_of(f).module;
        let i = (*f).idx as usize - m.nfi;
        let old = m.code.borrow()[i];
        if !old.is_null() {
            (*f).code = old;
            return old;
        }
        let mut j = m.eng.jit.borrow_mut();
        j.mem = m.mem_code.clone();
        match wasm_ops::function(&mut j, m, (*f).idx as usize) {
            Ok(c) => {
                m.code.borrow_mut()[i] = c;
                (*f).code = c;
                true
            }
            Err(e) => {
                WHY.set(format!("cannot compile function {}: {e}", (*f).idx));
                false
            }
        }
    };
    if !ok {
        leave(T_COMPILE);
    }
    (*f).code
}
/// Calls the JavaScript function behind an import.
pub unsafe extern "C" fn h_host(f: *mut Func, buf: *mut u128) {
    let r = {
        let vm = &mut *(*(*f).ctx).vm;
        let s = inst_of(f).module.eng.sigs.borrow()[(*f).sig as usize].clone();
        let (p, r) = (&s.ty.params, &s.ty.results);
        let mut few = [Value::UNDEF; 8];
        let mut many = vec![];
        let args = if p.len() <= 8 {
            &mut few[..p.len()]
        } else {
            many.resize(p.len(), Value::UNDEF);
            &mut many[..]
        };
        for (i, t) in p.iter().enumerate() {
            args[i] = wasm_api::to_js(vm, *t, *buf.add(i));
        }
        let x = vm.call((*f).js, Value::UNDEF, args);
        x.and_then(|v| wasm_api::results_from(vm, v, r, std::slice::from_raw_parts_mut(buf, r.len())))
            .and_then(|_| vm.safepoint())
    };
    if let Err(e) = r {
        THROWN.set(e);
        leave(T_THROWN);
    }
}
unsafe fn mem_of(c: *mut Ctx) -> Option<&'static mut Mem> {
    (*(*c).inst).mem.and_then(inner::<Mem>)
}
fn fits(at: u32, n: u32, len: usize) -> bool {
    at as usize + n as usize <= len
}
pub unsafe extern "C" fn h_grow(c: *mut Ctx, by: u32) -> u32 {
    match mem_of(c).and_then(|m| m.grow(by)) {
        Some(n) => {
            (*(*c).vm).heap.allocated += by as usize * PAGE;
            n
        }
        None => u32::MAX,
    }
}
pub unsafe extern "C" fn h_copy(c: *mut Ctx, to: u32, from: u32, n: u32) {
    let h = &*(*c).mem;
    if !fits(to, n, h.len) || !fits(from, n, h.len) {
        leave(OUTSIDE);
    }
    std::ptr::copy(h.ptr.add(from as usize), h.ptr.add(to as usize), n as usize);
}
pub unsafe extern "C" fn h_fill(c: *mut Ctx, to: u32, v: u32, n: u32) {
    let h = &*(*c).mem;
    if !fits(to, n, h.len) {
        leave(OUTSIDE);
    }
    std::ptr::write_bytes(h.ptr.add(to as usize), v as u8, n as usize);
}
pub unsafe extern "C" fn h_init(c: *mut Ctx, seg: u32, to: u32, from: u32, n: u32) {
    let (i, h) = (&*(*c).inst, &*(*c).mem);
    let s = &i.module.datas[seg as usize].bytes;
    let len = if i.datas[seg as usize] { 0 } else { s.len() };
    if !fits(from, n, len) || !fits(to, n, h.len) {
        leave(OUTSIDE);
    }
    let src = i.module.bytes.as_ptr().add(s.start + from as usize);
    std::ptr::copy_nonoverlapping(src, h.ptr.add(to as usize), n as usize);
}
pub unsafe extern "C" fn h_drop(c: *mut Ctx, seg: u32) {
    (&mut *(*c).inst).datas[seg as usize] = true;
}
unsafe fn table_of(c: *mut Ctx, t: u32) -> &'static mut Table {
    inner::<Table>((&*(*c).inst).tables[t as usize]).unwrap()
}
pub unsafe extern "C" fn h_tgrow(c: *mut Ctx, t: u32, by: u32, v: u64) -> u32 {
    table_of(c, t).grow(by, v).unwrap_or(u32::MAX)
}
pub unsafe extern "C" fn h_tfill(c: *mut Ctx, t: u32, at: u32, v: u64, n: u32) {
    let d = &mut table_of(c, t).data;
    if !fits(at, n, d.len()) {
        leave(T_TABLE);
    }
    d[at as usize..][..n as usize].fill(v);
}
pub unsafe extern "C" fn h_tcopy(c: *mut Ctx, t: u32, from: u32, a: u32, b: u32, n: u32) {
    if !fits(a, n, table_of(c, t).data.len()) || !fits(b, n, table_of(c, from).data.len()) {
        leave(T_TABLE);
    }
    let s = table_of(c, from).data.as_ptr().add(b as usize);
    std::ptr::copy(s, table_of(c, t).data.as_mut_ptr().add(a as usize), n as usize);
}
pub unsafe extern "C" fn h_tinit(c: *mut Ctx, t: u32, seg: u32, a: u32, b: u32, n: u32) {
    let s = &(&*(*c).inst).elems[seg as usize];
    if !fits(b, n, s.len()) || !fits(a, n, table_of(c, t).data.len()) {
        leave(T_TABLE);
    }
    table_of(c, t).data[a as usize..][..n as usize].copy_from_slice(&s[b as usize..][..n as usize]);
}
pub unsafe extern "C" fn h_edrop(c: *mut Ctx, seg: u32) {
    drop(std::mem::take(&mut (&mut *(*c).inst).elems[seg as usize]));
}
/// Nobody else can wake this thread, so a wait ends when its time is over.
pub unsafe extern "C" fn h_wait(same: u32, ns: i64) -> u32 {
    if same == 0 {
        return 1;
    }
    std::thread::sleep(std::time::Duration::from_nanos(ns.clamp(0, 1_000_000_000) as u64));
    2
}

// ---- instances ----
/// A memory for scripts. Each takes a large piece of address space, of which
/// there is only so much, so those that were dropped are collected when it
/// runs out.
pub fn new_memory(vm: &mut Vm, t: MemTy) -> Option<Mem> {
    let m = Mem::new(t).or_else(|| {
        vm.gc();
        Mem::new(t)
    })?;
    vm.heap.allocated += m.head.len;
    Some(m)
}

/// What an import was resolved to.
pub enum Given {
    Js(Value),
    Wasm(*mut Func),
    Table(Obj),
    Mem(Obj),
    Global(Obj),
}
/// Runs the initialisers of a module over its imports and returns the
/// instance's internal object.
pub fn instantiate(vm: &mut Vm, m: &Rc<Module>, given: Vec<Given>) -> Res<Obj> {
    let range = |vm: &mut Vm, s: &str| Err(vm.new_error(P::RangeError, s));
    let n = GLOBALS / 16 + m.globals.len();
    let inst = Inst {
        module: m.clone(),
        ctx: vec![0; n].into(),
        funcs: Box::new([]),
        mem: None,
        tables: vec![],
        heads: Box::new([]),
        globals: vec![None; m.globals.len()],
        elems: vec![],
        datas: vec![false; m.datas.len()],
        wraps: vec![],
        deps: vec![],
    };
    let home = wasm_api::object(vm, None, inst);
    // Making the memory below may collect, and nothing else refers to this yet.
    let mut keep = crate::gc::RVec::new();
    keep.push(Value::obj(home));
    m.eng.live.borrow_mut().push(home);
    let i = inner::<Inst>(home).unwrap();
    let ctx = i.ctx.as_mut_ptr() as *mut Ctx;
    let cells = i.ctx[GLOBALS / 16..].as_mut_ptr();
    let mut funcs = vec![];
    let mut g = 0;
    for x in given {
        match x {
            Given::Js(js) => {
                let sig = m.sig_of(funcs.len());
                let code = m.eng.glue(sig, wasm_ops::Glue::Host).map_err(|e| vm.new_error(P::RuntimeError, &e))?;
                funcs.push(Func { code, ctx, sig, idx: funcs.len() as u32, js, home });
            }
            Given::Wasm(f) => unsafe {
                i.deps.push((*f).home);
                funcs.push(Func { code: (*f).code, ctx: (*f).ctx, sig: (*f).sig, idx: (*f).idx, js: (*f).js, home })
            },
            Given::Table(o) => i.tables.push(o),
            Given::Mem(o) => i.mem = Some(o),
            Given::Global(o) => {
                unsafe { *cells.add(g) = inner::<Global>(o).unwrap().cell as usize as u128 };
                i.globals[g] = Some(o);
                g += 1;
            }
        }
    }
    for k in m.nfi..m.funcs.len() {
        let sig = m.sig_of(k);
        let code = m.eng.glue(sig, wasm_ops::Glue::Lazy).map_err(|e| vm.new_error(P::RuntimeError, &e))?;
        funcs.push(Func { code, ctx, sig, idx: k as u32, js: Value::UNDEF, home });
    }
    i.funcs = funcs.into();
    if let (Some(t), false) = (m.mem, m.mem_in) {
        let Some(x) = new_memory(vm, t) else { return range(vm, "WebAssembly.Memory(): could not allocate memory") };
        i.mem = Some(wasm_api::object(vm, Some(P::WasmMemory), x));
    }
    unsafe {
        let fp = i.funcs.as_mut_ptr();
        (*ctx).limit = vm.native_limit();
        (*ctx).funcs = fp;
        (*ctx).inst = i;
        (*ctx).vm = vm;
        if let Some(x) = i.mem.and_then(inner::<Mem>) {
            (*ctx).base = x.zone.base;
            (*ctx).mem = &mut *x.head;
        }
        let global = |k: u32| {
            let c = cells.add(k as usize);
            if (k as usize) < m.ngi {
                *(*c as usize as *const u128)
            } else {
                *c
            }
        };
        let value = |x: &Init| -> u128 {
            let one = |x: &Init| match x {
                Init::Const(c) => *c,
                Init::Global(k) => global(*k),
                Init::Func(f) => fp.add(*f as usize) as usize as u128,
                Init::Ops(..) => 0,
            };
            let Init::Ops(v, code) = x else { return one(x) };
            let (mut st, mut v) = (vec![], v.iter());
            for c in code {
                if *c == 0 {
                    st.extend(v.next().map(one));
                    continue;
                }
                let (Some(b), Some(a)) = (st.pop(), st.pop()) else { return 0 };
                let (p, q, w) = (a as u32, b as u32, (a as u64, b as u64));
                st.push(match c {
                    1 => p.wrapping_add(q) as u128,
                    2 => p.wrapping_sub(q) as u128,
                    3 => p.wrapping_mul(q) as u128,
                    4 => w.0.wrapping_add(w.1) as u128,
                    5 => w.0.wrapping_sub(w.1) as u128,
                    _ => w.0.wrapping_mul(w.1) as u128,
                });
            }
            st.pop().unwrap_or(0)
        };
        for (k, (_, _, x)) in m.globals.iter().enumerate().skip(m.ngi) {
            *cells.add(k) = value(x);
        }
        for (t, x) in &m.tables[m.nti..] {
            let f = x.as_ref().map_or(t.ty.null(), |x| value(x) as u64);
            let Some(t) = Table::new(*t, f) else { return range(vm, "WebAssembly.Table(): too large") };
            i.tables.push(wasm_api::object(vm, Some(P::WasmTable), t));
        }
        i.heads = i.tables.iter().map(|t| &mut *inner::<Table>(*t).unwrap().head as *mut Head).collect();
        (*ctx).tables = i.heads.as_ptr();
        i.elems = m.elems.iter().map(|e| e.items.iter().map(|x| value(x) as u64).collect()).collect();
        for (k, e) in m.elems.iter().enumerate() {
            if let Some((t, at)) = &e.at {
                let (at, v) = (value(at) as u32, std::mem::take(&mut i.elems[k]));
                let d = &mut inner::<Table>(i.tables[*t as usize]).unwrap().data;
                if !fits(at, v.len() as u32, d.len()) {
                    return Err(trap_error(vm, T_TABLE));
                }
                d[at as usize..][..v.len()].copy_from_slice(&v);
            } else if e.declared {
                i.elems[k] = vec![];
            }
        }
        for (k, d) in m.datas.iter().enumerate() {
            if let Some(at) = &d.at {
                let (at, h) = (value(at) as u32, &*(*ctx).mem);
                let s = &m.bytes[d.bytes.clone()];
                if !fits(at, s.len() as u32, h.len) {
                    return Err(vm.new_error(P::RuntimeError, "data segment is out of bounds"));
                }
                std::ptr::copy_nonoverlapping(s.as_ptr(), h.ptr.add(at as usize), s.len());
                i.datas[k] = true;
            }
        }
        // The object of a module's own global looks into the instance.
        for (_, k, x) in &m.exports {
            let x = *x as usize;
            if *k == 3 && i.globals[x].is_none() {
                let (ty, mutable, _) = m.globals[x];
                let g = Global { ty, mutable, cell: cells.add(x), own: None, home: Some(home) };
                i.globals[x] = Some(wasm_api::object(vm, Some(P::WasmGlobal), g));
            }
        }
    }
    if let Some(f) = m.start {
        call(vm, &mut i.funcs[f as usize], &mut [])?;
    }
    Ok(home)
}
