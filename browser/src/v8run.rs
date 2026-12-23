//! Runs page scripts on V8 instead of the `js` engine (`--v8`).
//!
//! The web APIs are still the ones written against the `js` engine, so objects
//! cross between the two: each side sees the other's objects through a `Proxy`
//! whose traps call `Reflect` in the engine that owns the object. Primitives,
//! promises and typed arrays are converted. Nothing handed across is freed
//! before the page is.
use crate::page::pg;
use js::gc::{Marker, RVec};
use js::object::{Class, Ty};
use js::value::{Obj, Value};
use js::{Res, Vm, P};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// Evaluated in both engines. `h(id, op, ...)` performs `op` in the other one
/// on its object number `id`.
const GLUE: &str = r#"(function (h) {
  const R = Reflect, P = Proxy, D = Object.defineProperty;
  const bound = function () {}.bind();
  return {
    reflect: R,
    wrap(kind, id) {
      const target = kind === 2 ? bound.bind() : kind === 1 ? [] : {};
      return new P(target, {
        get: (_, k, r) => h(id, 'get', k, r),
        set: (_, k, v, r) => h(id, 'set', k, v, r),
        has: (_, k) => h(id, 'has', k),
        deleteProperty: (_, k) => h(id, 'deleteProperty', k),
        ownKeys: t => {
          const keys = h(id, 'ownKeys');
          if (kind === 1 && !keys.includes('length')) keys.push('length');
          return keys;
        },
        getPrototypeOf: () => h(id, 'getPrototypeOf'),
        setPrototypeOf: (_, p) => h(id, 'setPrototypeOf', p),
        defineProperty: (_, k, d) => h(id, 'defineProperty', k, d),
        getOwnPropertyDescriptor: (t, k) => {
          const d = h(id, 'getOwnPropertyDescriptor', k);
          if (kind === 1 && k === 'length') { d.configurable = false; d.enumerable = false; d.writable = true; }
          else if (d) d.configurable = true;
          return d;
        },
        preventExtensions: () => false,
        apply: (_, self, args) => h(id, 'apply', self, ...args),
        construct: (_, args, nt) => h(id, 'construct', nt, ...args),
      });
    },
    promise() {
      let yes, no;
      const p = new Promise((a, b) => { yes = a; no = b; });
      return [p, yes, no];
    },
    install(names) {
      for (const k of names) {
        if (k in globalThis && k !== 'console') continue;
        D(globalThis, k, { configurable: true, get: () => h(0, 'get', k), set: v => { h(0, 'set', k, v); } });
      }
    },
    after: (p, v) => p.then(() => v),
    // What the web APIs cannot do with V8's own objects.
    patch() {
      const W = WebAssembly, buffer = async r => (await r).arrayBuffer();
      W.instantiateStreaming = async (r, i) => W.instantiate(await buffer(r), i);
      W.compileStreaming = async r => W.compile(await buffer(r));
      const host = globalThis.structuredClone, proto = Object.getPrototypeOf;
      if (!host) return;
      const clone = (v, seen) => {
        if (typeof v !== 'object' || v === null) {
          if (typeof v === 'function' || typeof v === 'symbol') throw new DOMException('cannot be cloned', 'DataCloneError');
          return v;
        }
        if (seen.has(v)) return seen.get(v);
        let o;
        const keep = () => (seen.set(v, o), o);
        if (v instanceof Map) { o = new Map(); keep(); for (const [k, x] of v) o.set(clone(k, seen), clone(x, seen)); }
        else if (v instanceof Set) { o = new Set(); keep(); for (const x of v) o.add(clone(x, seen)); }
        else if (v instanceof Date) { o = new Date(v.getTime()); keep(); }
        else if (v instanceof RegExp) { o = new RegExp(v.source, v.flags); keep(); }
        else if (Array.isArray(v) || proto(v) === Object.prototype || proto(v) === null) {
          o = Array.isArray(v) ? new Array(v.length) : {};
          keep();
          for (const k of Object.keys(v)) o[k] = clone(v[k], seen);
        } else { o = host(v); keep(); }
        return o;
      };
      globalThis.structuredClone = function structuredClone(v, options) {
        // Transfers are left to the web API.
        return options && options.transfer ? host(v, options) : clone(v, new Map());
      };
    },
  };
})"#;

static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn enable() {
    ON.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub fn on() -> bool {
    ON.load(std::sync::atomic::Ordering::Relaxed)
}

thread_local! {
    /// One isolate for each thread, made on first use and never dropped.
    static ISOLATE: Cell<*mut v8::Isolate> = const { Cell::new(std::ptr::null_mut()) };
}

fn isolate() -> *mut v8::Isolate {
    static PLATFORM: std::sync::Once = std::sync::Once::new();
    PLATFORM.call_once(|| {
        v8::V8::set_flags_from_string("--stack-size=4000");
        v8::V8::initialize_platform(v8::new_default_platform(0, false).make_shared());
        v8::V8::initialize();
    });
    let p = ISOLATE.with(Cell::get);
    if !p.is_null() {
        return p;
    }
    let mut i = Box::new(v8::Isolate::new(Default::default()));
    i.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
    i.set_promise_reject_callback(rejected);
    i.set_host_initialize_import_meta_object_callback(import_meta);
    i.set_host_import_module_dynamically_callback(import_dynamic);
    // The `OwnedIsolate` stays where it is for as long as the thread runs.
    let p: *mut v8::Isolate = &mut **Box::leak(i);
    ISOLATE.with(|c| c.set(p));
    p
}

/// Gives `$s` a scope inside the realm's context. Works at any depth.
macro_rules! enter {
    ($r:expr, $s:ident) => {
        v8::scope!(let hs, unsafe { &mut *isolate() });
        let ctx = v8::Local::new(hs, &$r.ctx);
        let $s = &mut v8::ContextScope::new(hs, ctx);
    };
}

type Global = v8::Global<v8::Value>;

/// The parts of the glue object in one engine.
struct Glue<T> {
    wrap: T,
    reflect: T,
    promise: T,
    after: T,
    install: T,
}

#[derive(Default)]
struct State {
    /// `js` objects that V8 knows, by number; 0 is the global object.
    rust: Vec<Value>,
    rust_ids: HashMap<usize, usize>,
    /// What V8 sees for each of them.
    rust_seen: Vec<Option<Global>>,
    /// Typed arrays that were reached through an object, to copy back when the
    /// object returns to `js`.
    views: HashMap<usize, Vec<usize>>,
    /// V8 objects that `js` knows, by number, and what `js` sees for them.
    theirs: Vec<v8::Global<v8::Object>>,
    theirs_seen: Vec<Value>,
    /// Number of the V8 object behind a `js` stand-in.
    back: HashMap<usize, usize>,
    /// `js` values that must stay alive.
    keep: Vec<Value>,
    symbols: Vec<(Value, v8::Global<v8::Symbol>)>,
    modules: HashMap<String, v8::Global<v8::Module>>,
    module_urls: HashMap<i32, Vec<(v8::Global<v8::Module>, String)>>,
    resolvers: Vec<v8::Global<v8::PromiseResolver>>,
    rejected: Vec<(v8::Global<v8::Promise>, Global)>,
}

pub struct Realm {
    ctx: v8::Global<v8::Context>,
    js: RefCell<Option<Glue<Value>>>,
    v8: RefCell<Option<Glue<v8::Global<v8::Function>>>>,
    key: v8::Global<v8::Private>,
    state: RefCell<State>,
    /// The `js` engine of the page, for callbacks that V8 makes.
    vm: Cell<*mut Vm>,
}

impl Realm {
    pub fn roots(&self, m: &mut Marker) {
        if let Ok(s) = self.state.try_borrow() {
            m.vals(&s.rust);
            m.vals(&s.theirs_seen);
            m.vals(&s.keep);
            for (v, _) in &s.symbols {
                m.val(*v);
            }
        }
        if let Some(g) = self.js.borrow().as_ref() {
            for v in [g.wrap, g.reflect, g.promise, g.after] {
                m.val(v);
            }
        }
    }
}

fn current() -> Option<Rc<Realm>> {
    pg().v8.clone()
}

fn text<'s>(s: &v8::PinScope<'s, '_>, t: &str) -> v8::Local<'s, v8::String> {
    v8::String::new(s, t).unwrap_or_else(|| v8::String::empty(s))
}

fn prop<'s>(s: &v8::PinScope<'s, '_>, o: v8::Local<v8::Object>, k: &str) -> v8::Local<'s, v8::Value> {
    let k = text(s, k);
    o.get(s, k.into()).unwrap_or_else(|| v8::undefined(s).into())
}

fn js_prop(vm: &mut Vm, v: Value, k: &str) -> Value {
    v.to_obj().and_then(|o| vm.get_str(o, k).ok()).unwrap_or(Value::UNDEF)
}

/// The realm of the current page, made on first use.
fn realm(vm: &mut Vm) -> Rc<Realm> {
    if let Some(r) = current() {
        r.vm.set(vm);
        return r;
    }
    let iso = isolate();
    let (ctx, key) = {
        v8::scope!(let hs, unsafe { &mut *iso });
        let ctx = v8::Context::new(hs, Default::default());
        let s = &mut v8::ContextScope::new(hs, ctx);
        let key = v8::Private::new(s, None);
        (v8::Global::new(s, ctx), v8::Global::new(s, key))
    };
    let r = Rc::new(Realm {
        ctx,
        js: RefCell::new(None),
        v8: RefCell::new(None),
        key,
        state: Default::default(),
        vm: Cell::new(vm),
    });
    pg().v8 = Some(r.clone());

    // The glue in `js`.
    let host = Value::obj(vm.func("host", 2, from_js));
    let f = vm.eval(GLUE, "v8 glue").expect("glue");
    let g = vm.call(f, Value::UNDEF, &[host]).expect("glue");
    let glue = Glue {
        wrap: js_prop(vm, g, "wrap"),
        reflect: js_prop(vm, g, "reflect"),
        promise: js_prop(vm, g, "promise"),
        after: js_prop(vm, g, "after"),
        install: Value::UNDEF,
    };
    *r.js.borrow_mut() = Some(glue);

    // The glue in V8.
    enter!(r, s);
    let src = text(s, GLUE);
    let f = v8::Script::compile(s, src, None).and_then(|f| f.run(s)).expect("glue");
    let f = v8::Local::<v8::Function>::try_from(f).expect("glue");
    let host = v8::Function::new(s, from_v8).expect("glue");
    let un = v8::undefined(s).into();
    let g = f.call(s, un, &[host.into()]).and_then(|g| g.to_object(s)).expect("glue");
    let func = |s: &v8::PinScope, k: &str| {
        let f = v8::Local::<v8::Function>::try_from(prop(s, g, k)).expect("glue");
        v8::Global::new(s, f)
    };
    let glue = Glue {
        wrap: func(s, "wrap"),
        reflect: func(s, "after"),
        promise: func(s, "promise"),
        after: func(s, "after"),
        install: func(s, "install"),
    };
    *r.v8.borrow_mut() = Some(glue);

    // The global objects stand for each other, as do the basic prototypes, so
    // that `instanceof Object`, `Array`, `Error` and `Function` hold.
    let global = vm.global;
    let ours: v8::Local<v8::Value> = s.get_current_context().global(s).into();
    r.add_rust(s, Value::obj(global), Some(ours));
    for name in ["Object", "Function", "Array", "Error", "Promise"] {
        let j = vm.get_str(global, name).unwrap_or(Value::UNDEF);
        let j = js_prop(vm, j, "prototype");
        let ctor = prop(s, s.get_current_context().global(s), name);
        if let Some(c) = ctor.to_object(s) {
            let p = prop(s, c, "prototype");
            if j.is_obj() {
                r.add_rust(s, j, Some(p));
            }
        }
    }

    // Everything the `js` global has that V8 lacks: the web APIs.
    let mut names = vec![];
    let object_proto = vm.protos[P::Object as usize];
    let mut at = Some(global);
    while let Some(o) = at.filter(|o| *o != object_proto) {
        for k in vm.own_keys(o).unwrap_or_default() {
            if !vm.key_is_sym(k) {
                let name = vm.key_name(k);
                names.push(v8::Local::<v8::Value>::from(text(s, &name)));
            }
        }
        at = vm.get_proto(o).unwrap_or(None);
    }
    let names = v8::Array::new_with_elements(s, &names);
    let install = v8::Local::<v8::Function>::try_from(prop(s, g, "install")).expect("glue");
    install.call(s, un, &[names.into()]);
    if let Ok(patch) = v8::Local::<v8::Function>::try_from(prop(s, g, "patch")) {
        patch.call(s, un, &[]);
    }
    r.clone()
}

impl Realm {
    /// Numbers a `js` object, with what V8 is to see for it if that is known.
    fn add_rust(&self, s: &v8::PinScope, v: Value, seen: Option<v8::Local<v8::Value>>) -> usize {
        let mut st = self.state.borrow_mut();
        let n = st.rust.len();
        st.rust.push(v);
        st.rust_ids.insert(v.ptr(), n);
        st.rust_seen.push(seen.map(|x| v8::Global::new(s, x)));
        if let Some(o) = seen.and_then(|x| v8::Local::<v8::Object>::try_from(x).ok()) {
            let key = v8::Local::new(s, &self.key);
            let tag = v8::Integer::new(s, n as i32);
            o.set_private(s, key, tag.into());
        }
        n
    }

    fn seen(&self, n: usize) -> Option<Global> {
        self.state.borrow().rust_seen[n].clone()
    }

    /// The V8 form of a `js` value.
    fn to_v8<'s>(&self, vm: &mut Vm, s: &v8::PinScope<'s, '_>, v: Value) -> v8::Local<'s, v8::Value> {
        if v.is_undef() || v.is_empty() {
            return v8::undefined(s).into();
        }
        if v.is_null() {
            return v8::null(s).into();
        }
        if v.is_bool() {
            return v8::Boolean::new(s, v == Value::bool(true)).into();
        }
        if v.is_int() {
            return v8::Integer::new(s, v.as_int()).into();
        }
        if v.is_double() {
            return v8::Number::new(s, v.as_double()).into();
        }
        if v.is_str() {
            let t = v.as_str();
            let u: Vec<u16> = (0..t.view().len()).map(|i| t.at(i)).collect();
            let t = v8::String::new_from_two_byte(s, &u, v8::NewStringType::Normal);
            return t.unwrap_or_else(|| v8::String::empty(s)).into();
        }
        if v.is_big() {
            let t = vm.to_str(v).map(|x| x.to_rust()).unwrap_or_default();
            let code = text(s, &format!("{t}n"));
            let b = v8::Script::compile(s, code, None).and_then(|c| c.run(s));
            return b.unwrap_or_else(|| v8::undefined(s).into());
        }
        if v.is_sym() {
            return self.symbol_to_v8(vm, s, v);
        }
        let (theirs, known) = {
            let st = self.state.borrow();
            let theirs = st.back.get(&v.ptr()).map(|&n| st.theirs[n].clone());
            (theirs, st.rust_ids.get(&v.ptr()).copied())
        };
        if let Some(o) = theirs {
            return v8::Local::new(s, o).into();
        }
        if let Some(x) = known.and_then(|n| self.seen(n)) {
            return v8::Local::new(s, x);
        }
        let o = v.as_obj();
        match o.class {
            Class::Promise => return self.promise_to_v8(vm, s, v),
            Class::ArrayBuffer | Class::Typed | Class::DataView => {
                if let Some(x) = self.bytes_to_v8(s, o) {
                    self.add_rust(s, v, Some(x));
                    return x;
                }
            }
            Class::Error => {
                if let Some(x) = self.error_to_v8(vm, s, o) {
                    return x;
                }
            }
            _ => {}
        }
        let kind = if vm.is_callable(v) {
            2
        } else if vm.is_array(v).unwrap_or(false) {
            1
        } else {
            0
        };
        let n = self.add_rust(s, v, None);
        let wrap = v8::Local::new(s, &self.v8.borrow().as_ref().expect("glue").wrap);
        let un = v8::undefined(s).into();
        let args = [v8::Integer::new(s, kind).into(), v8::Integer::new(s, n as i32).into()];
        let Some(p) = wrap.call(s, un, &args) else { return un };
        if let Ok(po) = v8::Local::<v8::Object>::try_from(p) {
            let key = v8::Local::new(s, &self.key);
            let tag = v8::Integer::new(s, n as i32);
            po.set_private(s, key, tag.into());
        }
        self.state.borrow_mut().rust_seen[n] = Some(v8::Global::new(s, p));
        p
    }

    fn error_to_v8<'s>(&self, vm: &mut Vm, s: &v8::PinScope<'s, '_>, o: Obj) -> Option<v8::Local<'s, v8::Value>> {
        let get = |vm: &mut Vm, k: &str| vm.get_str(o, k).ok().and_then(|v| vm.to_rust(v).ok()).unwrap_or_default();
        let name = get(vm, "name");
        let m = text(s, &get(vm, "message"));
        let e = match &name[..] {
            "Error" => v8::Exception::error(s, m),
            "TypeError" => v8::Exception::type_error(s, m),
            "RangeError" => v8::Exception::range_error(s, m),
            "SyntaxError" => v8::Exception::syntax_error(s, m),
            "ReferenceError" => v8::Exception::reference_error(s, m),
            _ => return None,
        };
        self.add_rust(s, Value::obj(o), Some(e));
        Some(e)
    }

    fn bytes_to_v8<'s>(&self, s: &v8::PinScope<'s, '_>, o: Obj) -> Option<v8::Local<'s, v8::Value>> {
        let bytes = js::builtins::typed::bytes_of(Value::obj(o))?;
        let len = bytes.len();
        let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
        let b = v8::ArrayBuffer::with_backing_store(s, &store);
        if o.class == Class::ArrayBuffer {
            return Some(b.into());
        }
        if o.class == Class::DataView {
            return Some(v8::DataView::new(s, b, 0, len).into());
        }
        let ty = o.typed().ty;
        let n = len / ty.size();
        Some(match ty {
            Ty::I8 => v8::Int8Array::new(s, b, 0, n)?.into(),
            Ty::U8 => v8::Uint8Array::new(s, b, 0, n)?.into(),
            Ty::U8C => v8::Uint8ClampedArray::new(s, b, 0, n)?.into(),
            Ty::I16 => v8::Int16Array::new(s, b, 0, n)?.into(),
            Ty::U16 => v8::Uint16Array::new(s, b, 0, n)?.into(),
            Ty::I32 => v8::Int32Array::new(s, b, 0, n)?.into(),
            Ty::U32 => v8::Uint32Array::new(s, b, 0, n)?.into(),
            Ty::F32 => v8::Float32Array::new(s, b, 0, n)?.into(),
            Ty::F64 => v8::Float64Array::new(s, b, 0, n)?.into(),
            Ty::I64 => v8::BigInt64Array::new(s, b, 0, n)?.into(),
            Ty::U64 => v8::BigUint64Array::new(s, b, 0, n)?.into(),
            _ => return None,
        })
    }

    /// Writes what V8 holds into the `js` buffer it was copied from.
    fn copy_back(&self, s: &v8::PinScope, n: usize) {
        let (v, seen) = {
            let st = self.state.borrow();
            (st.rust[n], st.rust_seen[n].clone())
        };
        if let (Some(o), Some(x)) = (v.to_obj(), seen) {
            write_bytes(o, &read_bytes(v8::Local::new(s, x)));
        }
    }

    fn symbol_to_v8<'s>(&self, vm: &mut Vm, s: &v8::PinScope<'s, '_>, v: Value) -> v8::Local<'s, v8::Value> {
        let w = &vm.sym;
        let known = [
            (w.iterator, v8::Symbol::get_iterator(s)),
            (w.async_iterator, v8::Symbol::get_async_iterator(s)),
            (w.has_instance, v8::Symbol::get_has_instance(s)),
            (w.to_primitive, v8::Symbol::get_to_primitive(s)),
            (w.to_string_tag, v8::Symbol::get_to_string_tag(s)),
            (w.is_concat_spreadable, v8::Symbol::get_is_concat_spreadable(s)),
            (w.unscopables, v8::Symbol::get_unscopables(s)),
        ];
        if let Some((_, x)) = known.into_iter().find(|(a, _)| Value::sym(*a) == v) {
            return x.into();
        }
        if let Some((_, x)) = self.state.borrow().symbols.iter().find(|x| x.0 == v) {
            return v8::Local::new(s, x).into();
        }
        let x = v8::Symbol::new(s, None);
        let g = v8::Global::new(s, x);
        self.state.borrow_mut().symbols.push((v, g));
        x.into()
    }

    fn symbol_to_js(&self, vm: &mut Vm, s: &v8::PinScope, x: v8::Local<v8::Symbol>) -> Value {
        let w = &vm.sym;
        let known = [
            (w.iterator, v8::Symbol::get_iterator(s)),
            (w.async_iterator, v8::Symbol::get_async_iterator(s)),
            (w.has_instance, v8::Symbol::get_has_instance(s)),
            (w.to_primitive, v8::Symbol::get_to_primitive(s)),
            (w.to_string_tag, v8::Symbol::get_to_string_tag(s)),
            (w.is_concat_spreadable, v8::Symbol::get_is_concat_spreadable(s)),
            (w.unscopables, v8::Symbol::get_unscopables(s)),
        ];
        if let Some((a, _)) = known.into_iter().find(|(_, b)| *b == x) {
            return Value::sym(a);
        }
        let g = v8::Global::new(s, x);
        if let Some((v, _)) = self.state.borrow().symbols.iter().find(|y| y.1 == g) {
            return *v;
        }
        let v = Value::sym(vm.atoms.symbol(&mut vm.heap, None, false));
        self.state.borrow_mut().symbols.push((v, g));
        v
    }

    fn promise_to_v8<'s>(&self, vm: &mut Vm, s: &v8::PinScope<'s, '_>, v: Value) -> v8::Local<'s, v8::Value> {
        let Some(res) = v8::PromiseResolver::new(s) else { return v8::undefined(s).into() };
        let p: v8::Local<v8::Value> = res.get_promise(s).into();
        self.add_rust(s, v, Some(p));
        // The resolver is kept under a number so that `js` can settle it.
        let g = v8::Global::new(s, res);
        let n = {
            let mut st = self.state.borrow_mut();
            st.resolvers.push(g);
            st.resolvers.len() - 1
        };
        let data = vec![Value::int(n as i32)];
        let name = vm.intern("settle");
        let yes = vm.native_fn(name, 1, |vm, _, x| settle(vm, x, true), data.clone());
        let yes = RVec::from(vec![Value::obj(yes)]);
        let no = vm.native_fn(name, 1, |vm, _, x| settle(vm, x, false), data);
        let then = vm.get_str(v.as_obj(), "then").unwrap_or(Value::UNDEF);
        let _ = vm.call(then, v, &[yes[0], Value::obj(no)]);
        p
    }

    fn promise_to_js(&self, vm: &mut Vm, s: &v8::PinScope, p: v8::Local<v8::Promise>) -> Value {
        let make = self.js.borrow().as_ref().expect("glue").promise;
        let Ok(three) = vm.call(make, Value::UNDEF, &[]) else { return Value::UNDEF };
        let three = RVec::from(vec![three]);
        let made = js_prop(vm, three[0], "0");
        let yes = js_prop(vm, three[0], "1");
        let no = js_prop(vm, three[0], "2");
        self.pair(s, p.into(), made);
        let yes = self.to_v8(vm, s, yes);
        let no = self.to_v8(vm, s, no);
        if let (Ok(yes), Ok(no)) = (v8::Local::<v8::Function>::try_from(yes), v8::Local::<v8::Function>::try_from(no)) {
            p.then2(s, yes, no);
        }
        made
    }

    /// Records that `seen` in `js` stands for the V8 object `o`.
    fn pair(&self, s: &v8::PinScope, o: v8::Local<v8::Object>, seen: Value) -> usize {
        let g = v8::Global::new(s, o);
        let n = {
            let mut st = self.state.borrow_mut();
            let n = st.theirs.len();
            st.theirs.push(g);
            st.theirs_seen.push(seen);
            st.back.insert(seen.ptr(), n);
            n
        };
        let key = v8::Local::new(s, &self.key);
        // Negative numbers are V8's own objects.
        let tag = v8::Integer::new(s, -(n as i32) - 1);
        o.set_private(s, key, tag.into());
        n
    }

    /// The `js` form of a V8 value. `copies` collects the buffers that were
    /// copied, which the caller writes back once `js` has used them.
    fn to_js(
        &self,
        vm: &mut Vm,
        s: &v8::PinScope,
        v: v8::Local<v8::Value>,
        copies: &mut Vec<(Global, Value)>,
    ) -> Value {
        if v.is_undefined() {
            return Value::UNDEF;
        }
        if v.is_null() {
            return Value::NULL;
        }
        if v.is_boolean() {
            return Value::bool(v.is_true());
        }
        if let Ok(n) = v8::Local::<v8::Number>::try_from(v) {
            return Value::num(n.value());
        }
        if let Ok(t) = v8::Local::<v8::String>::try_from(v) {
            let mut u = vec![0u16; t.length()];
            t.write_v2(s, 0, &mut u, v8::WriteFlags::empty());
            return vm.str16(u);
        }
        if v.is_big_int() {
            let t = v.to_rust_string_lossy(s);
            let f = vm.get_str(vm.global, "BigInt").unwrap_or(Value::UNDEF);
            let t = vm.str(&t);
            return vm.call(f, Value::UNDEF, &[t]).unwrap_or(Value::UNDEF);
        }
        if let Ok(x) = v8::Local::<v8::Symbol>::try_from(v) {
            return self.symbol_to_js(vm, s, x);
        }
        let Ok(o) = v8::Local::<v8::Object>::try_from(v) else { return Value::UNDEF };
        let key = v8::Local::new(s, &self.key);
        let tag = o.get_private(s, key).and_then(|t| v8::Local::<v8::Int32>::try_from(t).ok()).map(|t| t.value());
        if let Some(n) = tag {
            if n >= 0 {
                let n = n as usize;
                let views = self.state.borrow().views.get(&n).cloned().unwrap_or_default();
                for w in views {
                    self.copy_back(s, w);
                }
                self.copy_back(s, n);
                return self.state.borrow().rust[n];
            }
            return self.state.borrow().theirs_seen[(-n - 1) as usize];
        }
        if let Ok(p) = v8::Local::<v8::Promise>::try_from(v) {
            return self.promise_to_js(vm, s, p);
        }
        if v.is_array_buffer() || v.is_array_buffer_view() {
            let copy = bytes_to_js(vm, v);
            copies.push((v8::Global::new(s, v), copy));
            self.state.borrow_mut().keep.push(copy);
            return copy;
        }
        let kind = if v.is_function() {
            2
        } else if v.is_array() {
            1
        } else {
            0
        };
        let wrap = self.js.borrow().as_ref().expect("glue").wrap;
        let n = self.state.borrow().theirs.len();
        // The number is taken before `wrap` runs.
        let g = v8::Global::new(s, o);
        {
            let mut st = self.state.borrow_mut();
            st.theirs.push(g);
            st.theirs_seen.push(Value::UNDEF);
        }
        let seen = vm.call(wrap, Value::UNDEF, &[Value::int(kind), Value::int(n as i32)]).unwrap_or(Value::UNDEF);
        {
            let mut st = self.state.borrow_mut();
            st.theirs_seen[n] = seen;
            st.back.insert(seen.ptr(), n);
        }
        let tag = v8::Integer::new(s, -(n as i32) - 1);
        o.set_private(s, key, tag.into());
        seen
    }
}

fn settle(vm: &mut Vm, x: &[Value], ok: bool) -> Res {
    let n = vm.callee.as_obj().native().data[0].as_int() as usize;
    let Some(r) = current() else { return Ok(Value::UNDEF) };
    enter!(r, s);
    let g = r.state.borrow().resolvers[n].clone();
    let res = v8::Local::new(s, g);
    let v = r.to_v8(vm, s, js::builtins::arg(x, 0));
    if ok {
        res.resolve(s, v);
    } else {
        res.reject(s, v);
    }
    Ok(Value::UNDEF)
}

fn read_bytes(v: v8::Local<v8::Value>) -> Vec<u8> {
    if let Ok(a) = v8::Local::<v8::ArrayBufferView>::try_from(v) {
        let mut b = vec![0; a.byte_length()];
        a.copy_contents(&mut b);
        return b;
    }
    let Ok(a) = v8::Local::<v8::ArrayBuffer>::try_from(v) else { return vec![] };
    match a.data() {
        Some(p) => unsafe { std::slice::from_raw_parts(p.as_ptr() as *const u8, a.byte_length()) }.to_vec(),
        None => vec![],
    }
}

fn write_v8(v: v8::Local<v8::Value>, s: &v8::PinScope, b: &[u8]) {
    let (buf, off) = if let Ok(a) = v8::Local::<v8::ArrayBufferView>::try_from(v) {
        (a.buffer(s), a.byte_offset())
    } else {
        (v8::Local::<v8::ArrayBuffer>::try_from(v).ok(), 0)
    };
    if let Some(p) = buf.and_then(|a| a.data().map(|p| (p, a.byte_length()))) {
        let n = b.len().min(p.1.saturating_sub(off));
        unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), (p.0.as_ptr() as *mut u8).add(off), n) };
    }
}

fn write_bytes(o: Obj, b: &[u8]) {
    match o.class {
        Class::ArrayBuffer => {
            let d = &mut o.buf().data;
            let n = d.len().min(b.len());
            d[..n].copy_from_slice(&b[..n]);
        }
        Class::Typed | Class::DataView => {
            let t = o.typed();
            let d = &mut t.buf.buf().data;
            let n = b.len().min(d.len().saturating_sub(t.off));
            d[t.off..t.off + n].copy_from_slice(&b[..n]);
        }
        _ => {}
    }
}

fn bytes_to_js(vm: &mut Vm, v: v8::Local<v8::Value>) -> Value {
    let b = read_bytes(v);
    let ty = if v.is_int8_array() {
        Some(Ty::I8)
    } else if v.is_uint8_clamped_array() {
        Some(Ty::U8C)
    } else if v.is_uint8_array() {
        Some(Ty::U8)
    } else if v.is_int16_array() {
        Some(Ty::I16)
    } else if v.is_uint16_array() {
        Some(Ty::U16)
    } else if v.is_int32_array() {
        Some(Ty::I32)
    } else if v.is_uint32_array() {
        Some(Ty::U32)
    } else if v.is_float32_array() {
        Some(Ty::F32)
    } else if v.is_float64_array() {
        Some(Ty::F64)
    } else if v.is_big_int64_array() {
        Some(Ty::I64)
    } else if v.is_big_uint64_array() {
        Some(Ty::U64)
    } else {
        None
    };
    Value::obj(match ty {
        Some(t) => js::builtins::typed::new_typed(vm, t, b),
        // A `DataView` arrives as its buffer's bytes.
        None => js::builtins::typed::new_buffer(vm, b),
    })
}

/// A call from V8's glue: do `op` on a `js` object.
fn from_v8(s: &mut v8::PinScope, a: v8::FunctionCallbackArguments, mut ret: v8::ReturnValue) {
    let Some(r) = current() else { return };
    let vm = unsafe { &mut *r.vm.get() };
    let n = a.get(0).int32_value(s).unwrap_or(0) as usize;
    let op = a.get(1).to_rust_string_lossy(s);
    let target = r.state.borrow().rust[n];
    let mut copies = vec![];
    let mut args = RVec::from(vec![target]);
    for i in 2..a.length() {
        let v = r.to_js(vm, s, a.get(i), &mut copies);
        args.push(v);
    }
    let res = reflect_js(&r, vm, &op, &mut args);
    for (to, from) in copies {
        if let Some(b) = js::builtins::typed::bytes_of(from) {
            write_v8(v8::Local::new(s, to), s, &b);
        }
    }
    match res {
        Ok(v) => {
            let v = RVec::from(vec![v]);
            let out = match &op[..] {
                "ownKeys" => {
                    let keys = vm.list_from(v[0]).unwrap_or_default();
                    let keys: Vec<_> = keys.iter().map(|&k| r.to_v8(vm, s, k)).collect();
                    v8::Array::new_with_elements(s, &keys).into()
                }
                "getOwnPropertyDescriptor" if v[0].is_obj() => {
                    let o = v8::Object::new(s);
                    for k in ["value", "writable", "get", "set", "enumerable", "configurable"] {
                        let key = vm.key(k);
                        if vm.own_raw(v[0].as_obj(), key).is_some() {
                            let x = js_prop(vm, v[0], k);
                            let x = r.to_v8(vm, s, x);
                            let k = text(s, k);
                            o.create_data_property(s, k.into(), x);
                        }
                    }
                    o.into()
                }
                _ => r.to_v8(vm, s, v[0]),
            };
            // Typed arrays read through an object go back with it.
            if op == "get" && v[0].to_obj().is_some_and(|o| o.class == Class::Typed) {
                let mut st = r.state.borrow_mut();
                if let Some(&w) = st.rust_ids.get(&v[0].ptr()) {
                    let list = st.views.entry(n).or_default();
                    if !list.contains(&w) {
                        list.push(w);
                    }
                }
            }
            ret.set(out);
        }
        Err(e) => {
            let e = r.to_v8(vm, s, e);
            s.throw_exception(e);
        }
    }
}

/// `args` is the target and then what `op` takes.
fn reflect_js(r: &Realm, vm: &mut Vm, op: &str, args: &mut RVec) -> Res {
    let reflect = r.js.borrow().as_ref().expect("glue").reflect;
    match op {
        // (target, this, ...list)
        "apply" => {
            let list = Value::obj(vm.new_array(args[2..].to_vec()));
            args.truncate(2);
            args.push(list);
        }
        // (target, newTarget, ...list)
        "construct" => {
            let nt = args[1];
            let list = Value::obj(vm.new_array(args[2..].to_vec()));
            args.truncate(1);
            args.push(list);
            args.push(nt);
        }
        _ => {}
    }
    let f = js_prop(vm, reflect, op);
    vm.call(f, Value::UNDEF, &args[..])
}

/// A call from `js`'s glue: do `op` on a V8 object.
fn from_js(vm: &mut Vm, _: Value, x: &[Value]) -> Res {
    let Some(r) = current() else { return Ok(Value::UNDEF) };
    let n = js::builtins::arg(x, 0).as_int() as usize;
    let op = vm.to_rust(js::builtins::arg(x, 1))?;
    enter!(r, s);
    let g = r.state.borrow().theirs[n].clone();
    let target: v8::Local<v8::Value> = v8::Local::new(s, g).into();
    let rest: Vec<_> = x.iter().skip(2).map(|&v| r.to_v8(vm, s, v)).collect();
    let mut args = vec![target];
    match &op[..] {
        "apply" => {
            args.push(rest[0]);
            args.push(v8::Array::new_with_elements(s, &rest[1..]).into());
        }
        "construct" => {
            args.push(v8::Array::new_with_elements(s, &rest[1..]).into());
            args.push(rest[0]);
        }
        "defineProperty" => {
            // The descriptor must be an object of this engine.
            args.push(rest[0]);
            let d = x[3];
            let o = v8::Object::new(s);
            for k in ["value", "writable", "get", "set", "enumerable", "configurable"] {
                let key = vm.key(k);
                if d.to_obj().is_some_and(|d| vm.own_raw(d, key).is_some()) {
                    let v = js_prop(vm, d, k);
                    let v = r.to_v8(vm, s, v);
                    let k = text(s, k);
                    o.create_data_property(s, k.into(), v);
                }
            }
            args.push(o.into());
        }
        _ => args.extend(rest),
    }
    v8::tc_scope!(let tc, s);
    let global = tc.get_current_context().global(tc);
    let reflect = prop(tc, global, "Reflect").to_object(tc);
    let f = reflect.map(|o| prop(tc, o, &op)).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok());
    let un = v8::undefined(tc).into();
    let Some(out) = f.and_then(|f| f.call(tc, un, &args)) else {
        let e = tc.exception().unwrap_or(un);
        tc.reset();
        return Err(r.to_js(vm, tc, e, &mut vec![]));
    };
    let mut copies = vec![];
    match &op[..] {
        "ownKeys" => {
            let mut keys = RVec::from(vec![]);
            if let Ok(a) = v8::Local::<v8::Array>::try_from(out) {
                for i in 0..a.length() {
                    let k = a.get_index(tc, i).unwrap_or(un);
                    let k = r.to_js(vm, tc, k, &mut copies);
                    keys.push(k);
                }
            }
            Ok(Value::obj(vm.new_array(keys.to_vec())))
        }
        "getOwnPropertyDescriptor" => {
            let Ok(d) = v8::Local::<v8::Object>::try_from(out) else { return Ok(Value::UNDEF) };
            let o = RVec::from(vec![Value::obj(vm.new_object())]);
            for k in ["value", "writable", "get", "set", "enumerable", "configurable"] {
                let key = text(tc, k);
                if d.has_own_property(tc, key.into()) == Some(true) {
                    let v = prop(tc, d, k);
                    let v = r.to_js(vm, tc, v, &mut copies);
                    crate::bind::put(vm, o[0].as_obj(), k, v);
                }
            }
            Ok(o[0])
        }
        _ => Ok(r.to_js(vm, tc, out, &mut copies)),
    }
}

/// Turns what `tc` caught into a `js` value.
macro_rules! thrown {
    ($r:ident, $vm:ident, $tc:ident) => {{
        let e = $tc.exception().unwrap_or_else(|| v8::undefined($tc).into());
        $tc.reset();
        return Err($r.to_js($vm, $tc, e, &mut vec![]));
    }};
}

/// Makes elements with an id reachable by name, as `js` does.
fn name_elements(r: &Realm, s: &v8::PinScope) {
    let d = &pg().d;
    let global = s.get_current_context().global(s);
    let mut names = vec![];
    for i in 1..d.nodes.len() as crate::dom::Id {
        if let Some(id) = d.elem(i).and_then(|_| d.attr(i, "id")) {
            let k = text(s, id);
            if global.has(s, k.into()) == Some(false) {
                names.push(v8::Local::<v8::Value>::from(k));
            }
        }
    }
    if names.is_empty() {
        return;
    }
    let names = v8::Array::new_with_elements(s, &names);
    let install = v8::Local::new(s, &r.v8.borrow().as_ref().expect("glue").install);
    let un = v8::undefined(s).into();
    install.call(s, un, &[names.into()]);
}

/// Runs a classic script and returns its completion value.
pub fn eval(vm: &mut Vm, src: &str, name: &str) -> Res {
    if !on() {
        return vm.eval(src, name);
    }
    let r = realm(vm);
    enter!(r, s);
    name_elements(&r, s);
    v8::tc_scope!(let tc, s);
    let code = text(tc, src);
    let name = text(tc, name);
    let origin = origin(tc, name.into(), false);
    let Some(out) = v8::Script::compile(tc, code, Some(&origin)).and_then(|f| f.run(tc)) else { thrown!(r, vm, tc) };
    Ok(r.to_js(vm, tc, out, &mut vec![]))
}

fn origin<'s>(s: &v8::PinScope<'s, '_>, name: v8::Local<'s, v8::Value>, module: bool) -> v8::ScriptOrigin<'s> {
    v8::ScriptOrigin::new(s, name, 0, 0, false, -1, None, false, false, module, None)
}

/// Compiles a module once for each URL.
fn module<'s>(r: &Realm, s: &v8::PinScope<'s, '_>, url: &str, src: &str) -> Option<v8::Local<'s, v8::Module>> {
    let code = text(s, src);
    let name = text(s, url);
    let o = origin(s, name.into(), true);
    let mut source = v8::script_compiler::Source::new(code, Some(&o));
    let m = v8::script_compiler::compile_module(s, &mut source)?;
    let g = v8::Global::new(s, m);
    let mut st = r.state.borrow_mut();
    st.module_urls.entry(m.get_identity_hash().get()).or_default().push((g.clone(), url.into()));
    st.modules.insert(url.into(), g);
    Some(m)
}

fn url_of(r: &Realm, s: &v8::PinScope, m: v8::Local<v8::Module>) -> String {
    let g = v8::Global::new(s, m);
    let st = r.state.borrow();
    let list = st.module_urls.get(&m.get_identity_hash().get());
    list.and_then(|l| l.iter().find(|x| x.0 == g)).map(|x| x.1.clone()).unwrap_or_default()
}

/// The module that `spec` names when `referrer` imports it.
fn load<'s>(r: &Realm, s: &v8::PinScope<'s, '_>, spec: &str, referrer: &str) -> Option<v8::Local<'s, v8::Module>> {
    let vm = unsafe { &mut *r.vm.get() };
    let got = vm.loader.as_mut().map(|load| load(spec, referrer));
    let (url, body) = match got {
        Some(Ok(x)) => x,
        Some(Err(e)) => return fail(s, &e),
        None => return fail(s, "modules cannot be loaded here"),
    };
    let known = r.state.borrow().modules.get(&url).cloned();
    if let Some(m) = known {
        return Some(v8::Local::new(s, m));
    }
    let mut src = String::from_utf8_lossy(&body).into_owned();
    if url.split(['?', '#']).next().is_some_and(|u| u.ends_with(".json")) {
        src = format!("export default JSON.parse({});", serde_like(&src));
    }
    module(r, s, &url, &src)
}

/// A string literal holding `t`.
fn serde_like(t: &str) -> String {
    let mut o = String::from("\"");
    for c in t.chars() {
        match c {
            '"' | '\\' => {
                o.push('\\');
                o.push(c);
            }
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => o += &format!("\\u{:04x}", c as u32),
            c => o.push(c),
        }
    }
    o + "\""
}

fn fail<T>(s: &v8::PinScope, message: &str) -> Option<T> {
    let m = text(s, message);
    let e = v8::Exception::type_error(s, m);
    s.throw_exception(e);
    None
}

fn resolve<'s>(
    ctx: v8::Local<'s, v8::Context>,
    spec: v8::Local<'s, v8::String>,
    _: v8::Local<'s, v8::FixedArray>,
    referrer: v8::Local<'s, v8::Module>,
) -> Option<v8::Local<'s, v8::Module>> {
    v8::callback_scope!(unsafe s, ctx);
    let r = current()?;
    let spec = spec.to_rust_string_lossy(s);
    let from = url_of(&r, s, referrer);
    load(&r, s, &spec, &from)
}

/// Links and runs a module, giving the promise of its completion.
fn run_module<'s>(s: &v8::PinScope<'s, '_>, m: v8::Local<'s, v8::Module>) -> Option<v8::Local<'s, v8::Value>> {
    if m.get_status() == v8::ModuleStatus::Uninstantiated && m.instantiate_module(s, resolve)? == false {
        return None;
    }
    m.evaluate(s)
}

/// Runs a module script. The result is a `js` promise.
pub fn eval_module(vm: &mut Vm, src: &str, url: &str) -> Res {
    if !on() {
        return vm.eval_module(src, url).map(Value::obj);
    }
    let r = realm(vm);
    enter!(r, s);
    v8::tc_scope!(let tc, s);
    let Some(out) = module(&r, tc, url, src).and_then(|m| run_module(tc, m)) else { thrown!(r, vm, tc) };
    Ok(r.to_js(vm, tc, out, &mut vec![]))
}

unsafe extern "C" fn import_meta(ctx: v8::Local<v8::Context>, m: v8::Local<v8::Module>, meta: v8::Local<v8::Object>) {
    v8::callback_scope!(unsafe s, ctx);
    let Some(r) = current() else { return };
    let url = url_of(&r, s, m);
    let k = text(s, "url");
    let v = text(s, &url);
    meta.create_data_property(s, k.into(), v.into());
}

fn import_dynamic<'s>(
    s: &mut v8::PinScope<'s, '_>,
    _: v8::Local<'s, v8::Data>,
    referrer: v8::Local<'s, v8::Value>,
    spec: v8::Local<'s, v8::String>,
    _: v8::Local<'s, v8::FixedArray>,
) -> Option<v8::Local<'s, v8::Promise>> {
    let r = current()?;
    let spec = spec.to_rust_string_lossy(s);
    let mut from = referrer.to_rust_string_lossy(s);
    if !from.contains(':') {
        from = pg().base.href();
    }
    let res = v8::PromiseResolver::new(s)?;
    let promise = res.get_promise(s);
    v8::tc_scope!(let tc, s);
    let done = load(&r, tc, &spec, &from).and_then(|m| Some((run_module(tc, m)?, m.get_module_namespace())));
    let Some((done, ns)) = done else {
        let e = tc.exception().unwrap_or_else(|| v8::undefined(tc).into());
        tc.reset();
        res.reject(tc, e);
        return Some(promise);
    };
    let after = v8::Local::new(tc, &r.v8.borrow().as_ref().expect("glue").after);
    let un = v8::undefined(tc).into();
    let then = after.call(tc, un, &[done, ns])?;
    res.resolve(tc, then);
    Some(promise)
}

unsafe extern "C" fn rejected(m: v8::PromiseRejectMessage) {
    v8::callback_scope!(unsafe s, &m);
    let Some(r) = current() else { return };
    let p = m.get_promise();
    let g = v8::Global::new(s, p);
    match m.get_event() {
        v8::PromiseRejectEvent::PromiseRejectWithNoHandler => {
            let v = m.get_value().unwrap_or_else(|| v8::undefined(s).into());
            let v = v8::Global::new(s, v);
            r.state.borrow_mut().rejected.push((g, v));
        }
        v8::PromiseRejectEvent::PromiseHandlerAddedAfterReject => {
            r.state.borrow_mut().rejected.retain(|x| x.0 != g);
        }
        _ => {}
    }
}

/// Runs the microtasks of both engines until neither has any left, then hands
/// V8's unhandled rejections to `js` to report.
pub fn pump(vm: &mut Vm) {
    let Some(r) = current() else {
        vm.run_jobs();
        return;
    };
    r.vm.set(vm);
    let platform = v8::V8::get_current_platform();
    for _ in 0..1000 {
        let i = unsafe { &mut *isolate() };
        i.perform_microtask_checkpoint();
        // Work that V8 does on other threads, such as compiling WebAssembly,
        // finishes through its message loop.
        let waiting = i.has_pending_background_tasks();
        let ran = v8::Platform::pump_message_loop(&platform, i, waiting);
        if vm.jobs.is_empty() && !ran && !waiting {
            break;
        }
        vm.run_jobs();
    }
    let list = std::mem::take(&mut r.state.borrow_mut().rejected);
    if list.is_empty() {
        return;
    }
    enter!(r, s);
    for (_, v) in list {
        let v = v8::Local::new(s, v);
        let v = r.to_js(vm, s, v, &mut vec![]);
        let make = r.js.borrow().as_ref().expect("glue").promise;
        let Ok(three) = vm.call(make, Value::UNDEF, &[]) else { continue };
        let no = js_prop(vm, three, "2");
        let _ = vm.call(no, Value::UNDEF, &[v]);
    }
}
