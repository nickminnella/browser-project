//! The `WebAssembly` object of scripts.
use super::wasm::*;
use super::*;
use crate::builtins::*;
use crate::object::*;

use crate::value::*;
use crate::{Res, Vm, P};
use num_bigint::BigInt;

/// An object around internal data, without a prototype for hidden ones.
pub fn object<T: Inner>(vm: &mut Vm, p: Option<P>, x: T) -> Obj {
    let p = p.map(|p| vm.protos[p as usize]);
    vm.new_obj_with(p, Class::Object, Internal::Inner(Box::new(x)))
}
/// Makes an object for `new.target`.
fn made<T: Inner>(vm: &mut Vm, p: P, x: T) -> Res {
    let proto = vm.proto_from_ctor(vm.nt, p)?;
    Ok(Value::obj(vm.new_obj_with(Some(proto), Class::Object, Internal::Inner(Box::new(x)))))
}
fn engine(vm: &mut Vm) -> Res<Rc<Engine>> {
    if vm.wasm.is_none() {
        vm.wasm = Engine::new();
    }
    match &vm.wasm {
        Some(e) => Ok(e.clone()),
        None => vm.type_err("WebAssembly is not available on this processor"),
    }
}

// ---- values ----
pub fn to_js(vm: &mut Vm, t: Vt, x: u128) -> Value {
    match t {
        Vt::I32 => Value::int(x as u32 as i32),
        Vt::I64 => vm.new_big(BigInt::from(x as u64 as i64)),
        Vt::F32 => Value::num(f32::from_bits(x as u32) as f64),
        Vt::F64 => Value::num(f64::from_bits(x as u64)),
        Vt::Extern => Value(x as u64),
        Vt::Func if x as u64 == 0 => Value::NULL,
        Vt::Func => function(vm, x as u64 as *mut Func),
        Vt::V128 => Value::UNDEF,
    }
}
pub fn from_js(vm: &mut Vm, t: Vt, v: Value) -> Res<u128> {
    Ok(match t {
        Vt::I32 if v.is_int() => v.as_int() as u32 as u128,
        Vt::I32 => to_int32(vm.to_num(v)?) as u32 as u128,
        Vt::I64 => {
            let b = vm.to_big(v)?;
            let m = (b & BigInt::from(u64::MAX)).to_u64_digits().1;
            m.first().copied().unwrap_or(0) as u128
        }
        Vt::F32 => (vm.to_num(v)? as f32).to_bits() as u128,
        Vt::F64 => vm.to_num(v)?.to_bits() as u128,
        // Zero bits would look like a null function.
        Vt::Extern => if v.0 == 0 { Value::int(0) } else { v }.0 as u128,
        Vt::Func if v.is_null() => 0,
        Vt::Func => match exported(v) {
            Some(f) => f as usize as u128,
            None => return vm.type_err("WebAssembly objects are opaque: function-typed object expected"),
        },
        Vt::V128 => return vm.type_err("v128 values cannot be passed to or from JavaScript"),
    })
}
/// Spreads what a JavaScript function returned over the results.
pub fn results_from(vm: &mut Vm, v: Value, t: &[Vt], out: &mut [u128]) -> Res<()> {
    match t {
        [] => {}
        [t] => out[0] = from_js(vm, *t, v)?,
        _ => {
            let l = vm.collect(v)?;
            if l.len() != t.len() {
                return vm.type_err("multi-return length mismatch");
            }
            for (i, t) in t.iter().enumerate() {
                out[i] = from_js(vm, *t, l[i])?;
            }
        }
    }
    Ok(())
}
/// The WebAssembly function behind a JavaScript function, if there is one.
fn exported(v: Value) -> Option<*mut Func> {
    let o = v.to_obj()?;
    let Internal::Native(n) = &o.int else { return None };
    if n.f as usize != run_export as *const () as usize {
        return None;
    }
    let i = inner::<Inst>(n.data[0].as_obj())?;
    Some(&mut i.funcs[n.data[1].as_int() as usize])
}
fn run_export(vm: &mut Vm, _: Value, x: &[Value]) -> Res {
    let d = vm.callee.as_obj().native();
    let home = d.data[0].as_obj();
    let f: *mut Func = &mut inner::<Inst>(home).unwrap().funcs[d.data[1].as_int() as usize];
    let s = unsafe { inst_of(f).module.eng.sigs.borrow()[(*f).sig as usize].clone() };
    let n = s.ty.params.len().max(s.ty.results.len());
    let mut few = [0u128; 8];
    let mut many = vec![];
    let buf = if n <= 8 {
        &mut few[..n]
    } else {
        many.resize(n, 0);
        &mut many[..]
    };
    // Converting arguments can run scripts, and `buf` then holds references.
    let eng = unsafe { inst_of(f).module.eng.clone() };
    let _running = eng.running();
    for (i, t) in s.ty.params.iter().enumerate() {
        buf[i] = from_js(vm, *t, arg(x, i))?;
    }
    if s.ty.results.contains(&Vt::V128) {
        return vm.type_err("v128 values cannot be passed to or from JavaScript");
    }
    call(vm, f, buf)?;
    std::hint::black_box(home);
    match &s.ty.results[..] {
        [] => Ok(Value::UNDEF),
        [t] => Ok(to_js(vm, *t, buf[0])),
        r => {
            let v = r.iter().enumerate().map(|(i, t)| to_js(vm, *t, buf[i])).collect();
            Ok(Value::obj(vm.new_array(v)))
        }
    }
}
/// The one JavaScript function that stands for `f`.
fn function(vm: &mut Vm, f: *mut Func) -> Value {
    unsafe {
        if (*f).js.is_undef() {
            // A record without a function of its own belongs to its instance.
            let (n, i) = (inst_of(f).module.eng.sigs.borrow()[(*f).sig as usize].ty.params.len(), (*f).idx);
            let name = vm.key(&i.to_string());
            let g = vm.native_fn(name, n as u16, run_export, vec![Value::obj((*f).home), Value::int(i as i32)]);
            (*f).js = Value::obj(g);
        }
        // An imported JavaScript function that is exported again gets a
        // wrapper, because it converts its arguments.
        if exported((*f).js).is_none() {
            let i = inner::<Inst>((*f).home).unwrap();
            let k = (f as usize - i.funcs.as_ptr() as usize) / FUNC as usize;
            let name = vm.key(&k.to_string());
            let n = i.module.types[i.module.funcs[k] as usize].params.len();
            let d = vec![Value::obj((*f).home), Value::int(k as i32)];
            return Value::obj(vm.native_fn(name, n as u16, run_export, d));
        }
        (*f).js
    }
}

fn this<T: 'static>(vm: &mut Vm, t: Value, name: &str) -> Res<&'static mut T> {
    match t.to_obj().and_then(inner::<T>) {
        Some(x) => Ok(x),
        None => vm.type_err(&format!("Receiver is not a {name}")),
    }
}
fn text(vm: &mut Vm, o: Obj, k: &str) -> Res {
    let k = vm.key(k);
    vm.get(o, k)
}
fn limit(vm: &mut Vm, o: Obj, k: &str, max: u32, who: &str) -> Res<Option<u32>> {
    let v = text(vm, o, k)?;
    if v.is_undef() {
        return Ok(None);
    }
    let f = vm.to_num(v)?;
    if !(0.0..=u32::MAX as f64).contains(&f.trunc()) || f.trunc() > max as f64 {
        return vm.type_err(&format!("{who}: Property '{k}': value {f} is out of range"));
    }
    Ok(Some(f as u32))
}
fn limits(vm: &mut Vm, o: Obj, max: u32, who: &str) -> Res<(u32, Option<u32>)> {
    let Some(a) = limit(vm, o, "initial", max, who)? else {
        return vm.type_err(&format!("{who}: Property 'initial' is required"));
    };
    let b = limit(vm, o, "maximum", u32::MAX, who)?;
    if b.is_some_and(|b| b < a) {
        return vm.range_err(&format!("{who}: Property 'maximum' is below 'initial'"));
    }
    Ok((a, b))
}
fn object_arg(vm: &mut Vm, x: &[Value], i: usize, who: &str) -> Res<Obj> {
    match arg(x, i).to_obj() {
        Some(o) => Ok(o),
        None => vm.type_err(&format!("{who}: Argument {i} must be an object")),
    }
}
fn needs_new(vm: &mut Vm, who: &str) -> Res<()> {
    if vm.nt.is_undef() {
        return vm.type_err(&format!("{who} must be invoked with 'new'"));
    }
    Ok(())
}
fn value_type(vm: &mut Vm, v: Value, refs: bool) -> Res<Vt> {
    let s = vm.to_rust(v)?;
    let t = match &s[..] {
        "i32" => Vt::I32,
        "i64" => Vt::I64,
        "f32" => Vt::F32,
        "f64" => Vt::F64,
        "v128" => Vt::V128,
        "anyfunc" | "funcref" => Vt::Func,
        "externref" => Vt::Extern,
        _ => return vm.type_err("WebAssembly: unknown value type"),
    };
    if refs && !matches!(t, Vt::Func | Vt::Extern) {
        return vm.type_err("WebAssembly.Table(): Descriptor property 'element' must be a WebAssembly reference type");
    }
    Ok(t)
}
fn bytes(vm: &mut Vm, v: Value) -> Res<Vec<u8>> {
    match typed::bytes_of(v) {
        Some(b) => Ok(b),
        None => vm.type_err("WebAssembly: Argument 0 must be a buffer source"),
    }
}
/// The bytes a `WebAssembly.Module` was compiled from, to send it elsewhere.
pub fn module_bytes(v: Value) -> Option<Vec<u8>> {
    v.to_obj().and_then(inner::<Rc<Module>>).map(|m| m.bytes.clone())
}

fn compile(vm: &mut Vm, b: Vec<u8>) -> Res<Rc<Module>> {
    let e = engine(vm)?;
    Module::parse(&e, b).map_err(|m| vm.new_error(P::CompileError, &format!("WebAssembly.Module(): {m}")))
}

fn new_instance(vm: &mut Vm, m: &Rc<Module>, imports: Value, proto: Obj) -> Res {
    let bad = |vm: &mut Vm, i: usize, x: &Import, w: &str| -> Res<Given> {
        let s = format!("WebAssembly.Instance(): Import #{i} \"{}\" \"{}\": {w}", x.module, x.name);
        Err(vm.new_error(P::LinkError, &s))
    };
    let mut g = vec![];
    if !m.imports.is_empty() && !imports.is_obj() {
        return vm.type_err("WebAssembly.Instance(): Imports argument must be present and must be an object");
    }
    if !imports.is_obj() && !imports.is_undef() {
        return vm.type_err("WebAssembly.Instance(): Argument 1 must be an object");
    }
    let mut keep = crate::gc::RVec::new();
    for (i, x) in m.imports.iter().enumerate() {
        let ns = text(vm, imports.as_obj(), &x.module)?;
        let Some(ns) = ns.to_obj() else {
            let s =
                format!("WebAssembly.Instance(): Import #{i} \"{}\": module is not an object or function", x.module);
            return vm.type_err(&s);
        };
        let v = text(vm, ns, &x.name)?;
        keep.push(v);
        g.push(match x.kind {
            Kind::Func(t) => match exported(v) {
                Some(f) if unsafe { (*f).sig } == m.sigs[t as usize] => Given::Wasm(f),
                Some(_) => bad(vm, i, x, "imported function does not match the expected type")?,
                None if vm.is_callable(v) => Given::Js(v),
                None => bad(vm, i, x, "function import requires a callable")?,
            },
            Kind::Mem(t) => match v.to_obj().filter(|o| inner::<Mem>(*o).is_some()) {
                None => bad(vm, i, x, "memory import must be a WebAssembly.Memory object")?,
                Some(o) => {
                    let h = inner::<Mem>(o).unwrap();
                    if h.head.len / PAGE < t.min as usize {
                        bad(vm, i, x, "memory import is smaller than its declared initial size")?
                    } else if t.max.is_some_and(|m| h.ty.max.is_none_or(|n| n > m)) {
                        bad(vm, i, x, "memory import has a larger maximum size than the module's declared maximum")?
                    } else if t.shared != h.ty.shared {
                        bad(vm, i, x, "mismatch in shared state of memory")?
                    } else {
                        Given::Mem(o)
                    }
                }
            },
            Kind::Table(t) => match v.to_obj().filter(|o| inner::<Table>(*o).is_some()) {
                None => bad(vm, i, x, "table import requires a WebAssembly.Table")?,
                Some(o) => {
                    let h = inner::<Table>(o).unwrap();
                    if h.data.len() < t.min as usize
                        || t.max.is_some_and(|m| h.ty.max.is_none_or(|n| n > m))
                        || t.ty != h.ty.ty
                    {
                        bad(vm, i, x, "table import does not match the declared type")?
                    } else {
                        Given::Table(o)
                    }
                }
            },
            Kind::Global(t, mutable) => match v.to_obj().filter(|o| inner::<Global>(*o).is_some()) {
                Some(o) => {
                    let h = inner::<Global>(o).unwrap();
                    if h.ty != t || h.mutable != mutable {
                        bad(vm, i, x, "imported global does not match the expected type")?
                    } else {
                        Given::Global(o)
                    }
                }
                None if mutable => bad(vm, i, x, "imported mutable global must be a WebAssembly.Global object")?,
                None => {
                    let ok = match t {
                        Vt::I64 => v.is_big(),
                        Vt::I32 | Vt::F32 | Vt::F64 => v.is_num(),
                        Vt::V128 => false,
                        _ => true,
                    };
                    if !ok {
                        bad(
                            vm,
                            i,
                            x,
                            "global import must be a number, valid Wasm reference, or WebAssembly.Global object",
                        )?
                    } else {
                        let c = from_js(vm, t, v)?;
                        let o = object(vm, Some(P::WasmGlobal), Global::new(t, false, c));
                        keep.push(Value::obj(o));
                        Given::Global(o)
                    }
                }
            },
        });
    }
    let home = instantiate(vm, m, g)?;
    let i = inner::<Inst>(home).unwrap();
    let ex = vm.new_obj_with(None, Class::Object, Internal::None);
    for (n, k, x) in &m.exports {
        let x = *x as usize;
        let v = match k {
            0 => {
                let v = function(vm, &mut i.funcs[x]);
                if exported(i.funcs[x].js).is_none() {
                    // The wrapper stays the same for everybody who asks.
                    i.wraps.push((x, v));
                }
                i.wraps.iter().find(|w| w.0 == x).map_or(v, |w| w.1)
            }
            1 => Value::obj(i.tables[x]),
            2 => Value::obj(i.mem.unwrap()),
            _ => Value::obj(i.globals[x].unwrap()),
        };
        let k = vm.key(n);
        vm.define(ex, k, v, E);
    }
    ex.m().flags &= !F_EXT;
    let o = vm.new_obj_with(Some(proto), Class::Object, Internal::Vals(Box::new(vec![Value::obj(home)])));
    let k = vm.key("exports");
    vm.define(o, k, Value::obj(ex), WEC);
    Ok(Value::obj(o))
}
/// The buffer that shows a memory to scripts. It is replaced when it grows.
fn buffer(vm: &mut Vm, m: &mut Mem) -> Obj {
    if let Some(b) = m.buf.filter(|b| b.buf().data.len() == m.head.len) {
        return b;
    }
    // The buffer is marked as lent, so this vector is never freed or grown.
    let data = unsafe { Vec::from_raw_parts(m.head.ptr, m.head.len, m.head.len) };
    let p = vm.protos[if m.ty.shared { P::SharedArrayBuffer } else { P::ArrayBuffer } as usize];
    let mut b = Buf::new(data);
    b.shared = m.ty.shared;
    b.lent = true;
    let b = vm.new_obj_with(Some(p), Class::ArrayBuffer, Internal::Buf(Box::new(b)));
    m.buf = Some(b);
    b
}
/// Runs `f` and wraps what comes out in a promise.
fn promise(vm: &mut Vm, f: impl FnOnce(&mut Vm) -> Res) -> Res {
    let p = crate::builtins::promise::new_promise(vm);
    match f(vm) {
        Ok(v) => crate::builtins::promise::resolve_promise(vm, p, v),
        Err(e) => crate::builtins::promise::reject_promise(vm, p, e),
    }
    Ok(Value::obj(p))
}
fn kind_name(k: u8) -> &'static str {
    ["function", "table", "memory", "global"][k as usize]
}

/// Defines the global `WebAssembly`.
pub fn init(vm: &mut Vm) {
    let w = make(vm);
    let (g, k) = (vm.global, vm.intern("WebAssembly"));
    vm.define(g, k, Value::obj(w), WC);
}
impl Vm {
    /// %AbstractModuleSource%, from which `WebAssembly.Module` inherits.
    pub fn module_source_ctor(&mut self) -> Obj {
        if let Some(c) = self.intr.module_source {
            return c;
        }
        let p = self.new_object();
        let c = ctor_with(self, "AbstractModuleSource", 0, |vm, _, _| vm.type_err("Illegal constructor"), p);
        let k = self.sym.to_string_tag.key;
        let get: NativeFn = |vm, t, _| {
            let is = t.to_obj().and_then(inner::<Rc<Module>>).is_some();
            Ok(if is { vm.str("WebAssembly.Module") } else { Value::UNDEF })
        };
        self.accessor(p, k, Some(get), None);
        self.set_proto_raw(self.protos[P::WasmModule as usize], Some(p));
        self.intr.module_source = Some(c);
        c
    }
    /// The object for `import source` of a WebAssembly module.
    pub(crate) fn wasm_source(&mut self, b: Vec<u8>) -> Res<Obj> {
        self.module_source_ctor();
        let g = self.global;
        let k = self.intern("WebAssembly");
        // Makes the class.
        self.get(g, k)?;
        let m = compile(self, b)?;
        self.nt = Value::UNDEF;
        Ok(made(self, P::WasmModule, m)?.as_obj())
    }
}
/// Makes the object that scripts know as `WebAssembly`.
pub fn make(vm: &mut Vm) -> Obj {
    let w = vm.new_object();
    tag(vm, w, "WebAssembly");
    let g = vm.global;
    let err = vm.intern("Error");
    let err = vm.get(g, err).ok().and_then(|v| v.to_obj());
    let class = |vm: &mut Vm, name: &str, n: u16, f: NativeFn, p: P| -> (Obj, Obj) {
        let proto = vm.protos[p as usize];
        let c = ctor_with(vm, name, n, f, proto);
        let k = vm.intern(name);
        vm.define(w, k, Value::obj(c), WC);
        (c, proto)
    };
    macro_rules! errors { ($($n:ident),*) => { $({
        let (c, _) = class(vm, stringify!($n), 1, |vm, _, x| Ok(Value::obj(error::make(vm, x, P::$n, 0)?)), P::$n);
        vm.set_proto_raw(c, err);
    })* }; }
    errors!(CompileError, LinkError, RuntimeError);

    // Module
    let (c, p) = class(
        vm,
        "Module",
        1,
        |vm, _, x| {
            needs_new(vm, "WebAssembly.Module")?;
            let nt = vm.nt;
            let b = bytes(vm, arg(x, 0))?;
            let m = compile(vm, b)?;
            vm.nt = nt;
            made(vm, P::WasmModule, m)
        },
        P::WasmModule,
    );
    tag(vm, p, "WebAssembly.Module");
    let base = vm.module_source_ctor();
    vm.set_proto_raw(c, Some(base));
    fn descr(vm: &mut Vm, f: &[(&str, &str)]) -> Value {
        let o = vm.new_object();
        for (k, v) in f {
            let (k, v) = (vm.intern(k), vm.str(v));
            vm.define(o, k, v, WEC);
        }
        Value::obj(o)
    }
    vm.method(c, "exports", 1, |vm, _, x| {
        let m = this::<Rc<Module>>(vm, arg(x, 0), "WebAssembly.Module")?.clone();
        let v = m.exports.iter().map(|(n, k, _)| descr(vm, &[("name", n), ("kind", kind_name(*k))])).collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(c, "imports", 1, |vm, _, x| {
        let m = this::<Rc<Module>>(vm, arg(x, 0), "WebAssembly.Module")?.clone();
        let v = m.imports.iter().map(|i| {
            let k = match i.kind {
                Kind::Func(_) => 0,
                Kind::Table(_) => 1,
                Kind::Mem(_) => 2,
                Kind::Global(..) => 3,
            };
            descr(vm, &[("module", &i.module), ("name", &i.name), ("kind", kind_name(k))])
        });
        let v = v.collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(c, "customSections", 2, |vm, _, x| {
        let m = this::<Rc<Module>>(vm, arg(x, 0), "WebAssembly.Module")?.clone();
        if arg(x, 1).is_undef() {
            return vm.type_err("WebAssembly.Module.customSections(): Argument 1 is required");
        }
        let n = vm.to_rust(arg(x, 1))?;
        let v = m.custom.iter().filter(|c| c.0 == n);
        let v = v.map(|c| Value::obj(typed::new_buffer(vm, m.bytes[c.1.clone()].to_vec()))).collect();
        Ok(Value::obj(vm.new_array(v)))
    });

    // Instance
    let (_, p) = class(
        vm,
        "Instance",
        1,
        |vm, _, x| {
            needs_new(vm, "WebAssembly.Instance")?;
            let m = this::<Rc<Module>>(vm, arg(x, 0), "WebAssembly.Module")?.clone();
            let p = vm.proto_from_ctor(vm.nt, P::WasmInstance)?;
            new_instance(vm, &m, arg(x, 1), p)
        },
        P::WasmInstance,
    );
    tag(vm, p, "WebAssembly.Instance");

    // Memory
    let (_, p) = class(
        vm,
        "Memory",
        1,
        |vm, _, x| {
            const W: &str = "WebAssembly.Memory()";
            needs_new(vm, "WebAssembly.Memory")?;
            let nt = vm.nt;
            let d = object_arg(vm, x, 0, W)?;
            let (min, max) = limits(vm, d, MAX_PAGES, W)?;
            let s = text(vm, d, "shared")?.truthy();
            if s && max.is_none() {
                return vm.type_err("WebAssembly.Memory(): If shared is true, maximum property should be specified.");
            }
            match new_memory(vm, MemTy { min, max, shared: s }) {
                Some(m) => {
                    vm.nt = nt;
                    made(vm, P::WasmMemory, m)
                }
                None => vm.range_err("WebAssembly.Memory(): could not allocate memory"),
            }
        },
        P::WasmMemory,
    );
    tag(vm, p, "WebAssembly.Memory");
    vm.method(p, "grow", 1, |vm, t, x| {
        let n = vm.to_num(arg(x, 0))?;
        let m = this::<Mem>(vm, t, "WebAssembly.Memory")?;
        if !(0.0..=u32::MAX as f64).contains(&n) {
            return vm.type_err("WebAssembly.Memory.grow(): Argument 0 must be convertible to a valid number");
        }
        match m.grow(n as u32) {
            Some(old) => {
                vm.heap.allocated += n as u32 as usize * PAGE;
                Ok(Value::from(old))
            }
            None => vm.range_err("WebAssembly.Memory.grow(): Maximum memory size exceeded"),
        }
    });
    vm.getter(p, "buffer", |vm, t, _| {
        let m = this::<Mem>(vm, t, "WebAssembly.Memory")?;
        let b = buffer(vm, m);
        // A script may drop the memory and keep the buffer.
        b.buf().owner = t;
        Ok(Value::obj(b))
    });

    // Table
    let (_, p) = class(
        vm,
        "Table",
        1,
        |vm, _, x| {
            const W: &str = "WebAssembly.Table()";
            needs_new(vm, "WebAssembly.Table")?;
            let nt = vm.nt;
            let d = object_arg(vm, x, 0, W)?;
            let e = text(vm, d, "element")?;
            let ty = value_type(vm, e, true)?;
            let (min, max) = limits(vm, d, 10_000_000, W)?;
            let v = if x.len() > 1 && !x[1].is_undef() { from_js(vm, ty, x[1])? as u64 } else { empty(ty) };
            match Table::new(TableTy { ty, min, max }, v) {
                Some(t) => {
                    vm.nt = nt;
                    made(vm, P::WasmTable, t)
                }
                None => vm.range_err("WebAssembly.Table(): could not allocate table"),
            }
        },
        P::WasmTable,
    );
    /// What a table is filled with when no value is given.
    fn empty(t: Vt) -> u64 {
        if t == Vt::Extern {
            Value::UNDEF.0
        } else {
            0
        }
    }
    tag(vm, p, "WebAssembly.Table");
    vm.getter(p, "length", |vm, t, _| Ok(Value::from(this::<Table>(vm, t, "WebAssembly.Table")?.data.len())));
    fn index(vm: &mut Vm, t: Value, v: Value) -> Res<usize> {
        let n = vm.to_num(v)?;
        let len = this::<Table>(vm, t, "WebAssembly.Table")?.data.len();
        if !(0.0..=u32::MAX as f64).contains(&n) {
            return vm.type_err("WebAssembly.Table: index must be convertible to a valid number");
        }
        if n as usize >= len {
            return vm.range_err("WebAssembly.Table: invalid address in table");
        }
        Ok(n as usize)
    }
    vm.method(p, "get", 1, |vm, t, x| {
        let i = index(vm, t, arg(x, 0))?;
        let t = this::<Table>(vm, t, "WebAssembly.Table")?;
        Ok(to_js(vm, t.ty.ty, t.data[i] as u128))
    });
    vm.method(p, "set", 1, |vm, t, x| {
        let i = index(vm, t, arg(x, 0))?;
        let t = this::<Table>(vm, t, "WebAssembly.Table")?;
        t.data[i] = if x.len() > 1 { from_js(vm, t.ty.ty, x[1])? as u64 } else { empty(t.ty.ty) };
        Ok(Value::UNDEF)
    });
    vm.method(p, "grow", 1, |vm, t, x| {
        let n = vm.to_num(arg(x, 0))?;
        let t = this::<Table>(vm, t, "WebAssembly.Table")?;
        let v = if x.len() > 1 { from_js(vm, t.ty.ty, x[1])? as u64 } else { empty(t.ty.ty) };
        if !(0.0..=u32::MAX as f64).contains(&n) {
            return vm.type_err("WebAssembly.Table.grow(): Argument 0 must be convertible to a valid number");
        }
        match t.grow(n as u32, v) {
            Some(n) => Ok(Value::from(n)),
            None => vm.range_err("WebAssembly.Table.grow(): failed to grow table"),
        }
    });

    // Global
    let (_, p) = class(
        vm,
        "Global",
        1,
        |vm, _, x| {
            needs_new(vm, "WebAssembly.Global")?;
            let nt = vm.nt;
            let d = object_arg(vm, x, 0, "WebAssembly.Global()")?;
            let m = text(vm, d, "mutable")?.truthy();
            let v = text(vm, d, "value")?;
            let t = value_type(vm, v, false)?;
            let v = arg(x, 1);
            let c = match t {
                Vt::V128 => return vm.type_err("WebAssembly.Global(): v128 is not supported here"),
                Vt::Extern if x.len() < 2 => Value::UNDEF.0 as u128,
                Vt::Extern => from_js(vm, t, v)?,
                _ if v.is_undef() => 0,
                _ => from_js(vm, t, v)?,
            };
            vm.nt = nt;
            made(vm, P::WasmGlobal, Global::new(t, m, c))
        },
        P::WasmGlobal,
    );
    tag(vm, p, "WebAssembly.Global");
    fn read(vm: &mut Vm, t: Value, _: &[Value]) -> Res {
        let g = this::<Global>(vm, t, "WebAssembly.Global")?;
        if g.ty == Vt::V128 {
            return vm.type_err("v128 values cannot be passed to or from JavaScript");
        }
        Ok(to_js(vm, g.ty, unsafe { *g.cell }))
    }
    vm.method(p, "valueOf", 0, read);
    let k = vm.intern("value");
    vm.accessor(
        p,
        k,
        Some(read),
        Some(|vm, t, x| {
            let g = this::<Global>(vm, t, "WebAssembly.Global")?;
            if !g.mutable {
                return vm.type_err("set WebAssembly.Global.value: Can't set the value of an immutable global.");
            }
            unsafe { *g.cell = from_js(vm, g.ty, arg(x, 0))? };
            Ok(Value::UNDEF)
        }),
    );

    // Functions
    vm.method(w, "validate", 1, |vm, _, x| {
        let b = bytes(vm, arg(x, 0))?;
        let e = engine(vm)?;
        Ok(Value::bool(Module::parse(&e, b).is_ok()))
    });
    vm.method(w, "compile", 1, |vm, _, x| {
        promise(vm, |vm| {
            let b = bytes(vm, arg(x, 0))?;
            let m = compile(vm, b)?;
            Ok(Value::obj(object(vm, Some(P::WasmModule), m)))
        })
    });
    vm.method(w, "instantiate", 1, |vm, _, x| {
        promise(vm, |vm| {
            let p = vm.protos[P::WasmInstance as usize];
            if let Some(m) = arg(x, 0).to_obj().and_then(inner::<Rc<Module>>) {
                return new_instance(vm, &m.clone(), arg(x, 1), p);
            }
            let b = bytes(vm, arg(x, 0))?;
            let m = compile(vm, b)?;
            let mo = Value::obj(object(vm, Some(P::WasmModule), m.clone()));
            let i = new_instance(vm, &m, arg(x, 1), p)?;
            let o = vm.new_object();
            for (k, v) in [("module", mo), ("instance", i)] {
                let k = vm.intern(k);
                vm.define(o, k, v, WEC);
            }
            Ok(Value::obj(o))
        })
    });
    w
}
