//! An ECMAScript engine written from scratch in Rust.
#![allow(
    clippy::missing_safety_doc,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::new_without_default,
    clippy::should_implement_trait
)]
pub mod alloc;
pub mod ast;
pub mod builtins;
pub mod bytecode;
pub mod cold;
pub mod compiler;
pub mod gc;
pub mod interp;
#[cfg(any(unix, windows))]
pub mod jit;
pub mod lexer;
pub mod module;
pub mod object;
pub mod ops;
pub mod parser;
pub mod realm;
pub mod regexp;
pub mod string;
pub mod unicode;
pub mod value;

use bytecode::*;
use gc::*;
use object::*;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use string::*;
pub use value::Value;
use value::*;

/// Completion of anything that can throw.
pub type Res<T = Value> = Result<T, Value>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum P {
    Object,
    Function,
    Array,
    String,
    Number,
    Boolean,
    Symbol,
    BigInt,
    Error,
    TypeError,
    RangeError,
    SyntaxError,
    ReferenceError,
    EvalError,
    URIError,
    AggregateError,
    SuppressedError,
    Iterator,
    AsyncIterator,
    ArrayIter,
    StringIter,
    MapIter,
    SetIter,
    RegExpIter,
    IterHelper,
    WrapIter,
    AsyncFromSync,
    Generator,
    AsyncGenerator,
    GenFn,
    AsyncFn,
    AsyncGenFn,
    Promise,
    RegExp,
    Date,
    Map,
    Set,
    WeakMap,
    WeakSet,
    WeakRef,
    FinReg,
    ShadowRealm,
    ArrayBuffer,
    SharedArrayBuffer,
    DataView,
    TypedArray,
    Typed0,
    Typed1,
    Typed2,
    Typed3,
    Typed4,
    Typed5,
    Typed6,
    Typed7,
    Typed8,
    Typed9,
    Typed10,
    Typed11,
    ForIn,
    DisposableStack,
    AsyncDisposableStack,
    CompileError,
    LinkError,
    RuntimeError,
    WasmModule,
    WasmInstance,
    WasmMemory,
    WasmTable,
    WasmGlobal,
    Instant,
    PlainDate,
    PlainDateTime,
    PlainTime,
    PlainYearMonth,
    PlainMonthDay,
    ZonedDateTime,
    Duration,
    Count,
}

/// Work queued on the microtask queue.
pub enum Job {
    Reaction { handler: Value, reaction: Reaction, arg: Value, reject: bool },
    Thenable { promise: Obj, thenable: Value, then: Value },
    Callback(Value, Vec<Value>),
    Native(Box<dyn FnOnce(&mut Vm)>),
}

/// Loads module source text: (specifier, referrer) to (canonical name, source).
pub type ModuleLoader = Box<dyn FnMut(&str, &str) -> Result<(String, Vec<u8>), String>>;

pub struct WellKnown {
    pub iterator: Sym,
    pub async_iterator: Sym,
    pub has_instance: Sym,
    pub to_primitive: Sym,
    pub to_string_tag: Sym,
    pub species: Sym,
    pub is_concat_spreadable: Sym,
    pub unscopables: Sym,
    pub match_: Sym,
    pub match_all: Sym,
    pub replace: Sym,
    pub search: Sym,
    pub split: Sym,
    pub dispose: Sym,
    pub async_dispose: Sym,
}

/// The first address past the current thread's stack, where reading must stop.
fn stack_end() -> usize {
    #[cfg(windows)]
    unsafe {
        let (mut low, mut high) = (0, 0);
        windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high);
        high
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_get_stackaddr_np(libc::pthread_self()) as usize
    }
    // Asking takes a while here, so each thread asks once.
    #[cfg(target_os = "linux")]
    {
        thread_local!(static END: usize = unsafe {
            let mut a: libc::pthread_attr_t = std::mem::zeroed();
            if libc::pthread_getattr_np(libc::pthread_self(), &mut a) != 0 {
                return usize::MAX;
            }
            let (mut low, mut n) = (std::ptr::null_mut(), 0);
            let r = libc::pthread_attr_getstack(&a, &mut low, &mut n);
            libc::pthread_attr_destroy(&mut a);
            if r == 0 { low as usize + n } else { usize::MAX }
        });
        END.with(|e| *e)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    usize::MAX
}

pub struct Vm {
    pub heap: Heap,
    pub atoms: Atoms,
    stack: Vec<Value>,
    pub(crate) sp: usize,
    pub(crate) frames: Vec<interp::Frame>,
    pub(crate) shape_id: u32,
    pub(crate) proto_epoch: u32,
    pub(crate) root_shapes: HashMap<usize, Gc<Shape>>,
    shape_cache: [(usize, Option<Gc<Shape>>); 64],
    pub obj_shape: Gc<Shape>,
    pub arr_shape: Gc<Shape>,
    pub iter_shape: Gc<Shape>,
    pub protos: Vec<Obj>,
    pub global: Obj,
    pub global_lex: Obj,
    pub sym: WellKnown,
    /// new.target of the native constructor being entered.
    pub nt: Value,
    /// The native function being called.
    pub callee: Value,
    chars: Vec<Str>,
    pub jobs: VecDeque<Job>,
    pub(crate) signal: interp::Signal,
    pub symbols: HashMap<String, Sym>,
    stack_limit: usize,
    pub(crate) intr: Intrinsics,
    /// The current realm; its state is in the fields of this structure.
    pub(crate) realm: u32,
    pub(crate) realms: Vec<realm::Slot>,
    pub modules: module::Modules,
    /// Whether the text being parsed holds stand-ins for lone surrogates; see `View::to_source`.
    pub lone: bool,
    pub loader: Option<ModuleLoader>,
    /// Rejected promises nobody has handled yet.
    pub unhandled: Vec<Obj>,
    pub finreg: Vec<Obj>,
    pub roots: Vec<Value>,
    pub host_roots: Option<Box<dyn Fn(&mut Marker)>>,
    /// Runs after marking, before unmarked cells are freed.
    pub host_sweep: Option<fn()>,
    pub host: Option<Box<dyn std::any::Any>>,
    pub(crate) intl: Option<Obj>,
    pub(crate) last_match: (Value, Vec<usize>),
    pub gc_stress: bool,
    pub deadline: Option<std::time::Instant>,
    ticks: u32,
    pub rng: u64,
    /// The realm that called into the current one, and whether that call is just starting.
    pub(crate) outer: u32,
    pub(crate) crossed: bool,
    pub kept: Vec<Value>,
    /// Pending Atomics.waitAsync calls.
    pub(crate) waits: builtins::atomics::Waits,
    /// Whether Atomics.wait may block this thread.
    pub can_block: bool,
    pub tz_offset: fn(f64, bool) -> f64,
    /// The result, or exception, of compiled code.
    pub(crate) made: Value,
    /// Keeps all JavaScript in the interpreter.
    pub no_jit: bool,
    /// Rounds of a loop, or calls, before something is compiled.
    pub hot: i32,
    /// IANA name of the local time zone.
    pub tz_name: fn() -> String,
    /// Compiler state shared by all WebAssembly modules.
    #[cfg(any(unix, windows))]
    pub(crate) wasm: Option<Rc<jit::wasm::Engine>>,
}
#[derive(Default)]
pub(crate) struct Intrinsics {
    pub eval: Option<Obj>,
    pub array_values: Option<Obj>,
    pub array_iter_next: Option<Obj>,
    pub promise: Option<Obj>,
    pub promise_then: Option<Obj>,
    pub promise_resolve: Option<Obj>,
    pub regexp_exec: Option<Obj>,
    pub throw_type_error: Option<Obj>,
    pub array: Option<Obj>,
    pub regexp: Option<Obj>,
    pub obj_to_string: Option<Obj>,
    pub map_set: Option<Obj>,
    pub set_add: Option<Obj>,
    pub typed: Vec<Obj>,
    pub array_buffer: Option<Obj>,
    pub iterator_ctor: Option<Obj>,
    pub module_source: Option<Obj>,
}

const STACK_VALUES: usize = 2 << 20;

impl Vm {
    pub fn new() -> Box<Vm> {
        let mut heap = Heap::new();
        let mut atoms = Atoms::new();
        for n in ATOM_NAMES {
            atoms.intern(&mut heap, JsStrView(n), None);
        }
        let s0 = heap.alloc_shape0();
        let dummy = heap.alloc(Object {
            shape: s0,
            slots: vec![],
            elements: vec![],
            int: Internal::None,
            alen: 0,
            flags: F_EXT,
            class: Class::Object,
        });
        let mut ws = |n: &str| {
            let d = heap.alloc(JsStr::from_rust(n));
            atoms.symbol(&mut heap, Some(d), false)
        };
        let sym = WellKnown {
            iterator: ws("Symbol.iterator"),
            async_iterator: ws("Symbol.asyncIterator"),
            has_instance: ws("Symbol.hasInstance"),
            to_primitive: ws("Symbol.toPrimitive"),
            to_string_tag: ws("Symbol.toStringTag"),
            species: ws("Symbol.species"),
            is_concat_spreadable: ws("Symbol.isConcatSpreadable"),
            unscopables: ws("Symbol.unscopables"),
            match_: ws("Symbol.match"),
            match_all: ws("Symbol.matchAll"),
            replace: ws("Symbol.replace"),
            search: ws("Symbol.search"),
            split: ws("Symbol.split"),
            dispose: ws("Symbol.dispose"),
            async_dispose: ws("Symbol.asyncDispose"),
        };
        let chars = (0..256u32).map(|c| heap.alloc(JsStr::latin1(vec![c as u8]))).collect();
        let mut stack = Vec::with_capacity(STACK_VALUES);
        #[allow(clippy::uninit_vec)]
        unsafe {
            stack.set_len(STACK_VALUES)
        };
        let here = 0usize;
        let base = &here as *const usize as usize;
        let mut vm = Box::new(Vm {
            lone: false,
            heap,
            atoms,
            stack,
            sp: 0,
            frames: Vec::with_capacity(interp::MAX_FRAMES),
            shape_id: 1,
            proto_epoch: 1,
            root_shapes: HashMap::new(),
            shape_cache: [(0, None); 64],
            obj_shape: s0,
            arr_shape: s0,
            iter_shape: s0,
            protos: vec![dummy; P::Count as usize],
            global: dummy,
            global_lex: dummy,
            sym,
            nt: Value::UNDEF,
            callee: Value::UNDEF,
            chars,
            jobs: VecDeque::new(),
            signal: interp::Signal::Return,
            symbols: HashMap::new(),
            stack_limit: base.saturating_sub(6 << 20),
            intr: Intrinsics::default(),
            realm: 0,
            realms: realm::main(),
            modules: Default::default(),
            loader: None,
            unhandled: vec![],
            finreg: vec![],
            roots: vec![],
            host_roots: None,
            host_sweep: None,
            host: None,
            intl: None,
            last_match: (Value::UNDEF, vec![]),
            gc_stress: false,
            deadline: None,
            ticks: 0,
            rng: 0x9E3779B97F4A7C15
                ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64),
            outer: 0,
            crossed: false,
            kept: vec![],
            waits: Default::default(),
            can_block: true,
            tz_offset: |_, _| 0.0,
            made: Value::UNDEF,
            no_jit: false,
            hot: 2500,
            tz_name: || "UTC".into(),
            #[cfg(any(unix, windows))]
            wasm: None,
        });
        vm.set_stack_base(base + 4096);
        builtins::init(&mut vm);
        vm
    }
    /// Upper bound of the native stack to scan. Must be above every frame that
    /// can hold engine values.
    pub fn set_stack_base(&mut self, addr: usize) {
        self.heap.stack_base = addr.min(stack_end()) & !7;
        self.stack_limit = addr.saturating_sub(6 << 20);
    }
    /// Whether recursion has used up its share of the native stack.
    pub(crate) fn deep(&self) -> bool {
        let x = 0u8;
        (std::hint::black_box(&x) as *const u8 as usize) < self.stack_limit
    }
    pub(crate) fn check_native_stack(&mut self) -> Res<()> {
        if self.deep() {
            return self.range_err("Maximum call stack size exceeded");
        }
        Ok(())
    }

    /// How far down compiled code may use the native stack.
    pub(crate) fn native_limit(&self) -> usize {
        self.stack_limit + (256 << 10)
    }

    #[inline(always)]
    pub(crate) fn stack_mut(&mut self) -> &mut Vec<Value> {
        &mut self.stack
    }
    #[inline(always)]
    pub(crate) fn stack_len(&self) -> usize {
        STACK_VALUES
    }

    // ---- strings and atoms ----
    pub fn new_str(&mut self, s: &str) -> Str {
        if s.len() == 1 && s.is_ascii() {
            return self.chars[s.as_bytes()[0] as usize];
        }
        self.heap.alloc(JsStr::from_rust(s))
    }
    pub fn str(&mut self, s: &str) -> Value {
        Value::str(self.new_str(s))
    }
    pub fn str16(&mut self, s: Vec<u16>) -> Value {
        if s.len() == 1 && s[0] < 256 {
            return Value::str(self.chars[s[0] as usize]);
        }
        Value::str(self.heap.alloc(JsStr::wide(s)))
    }
    pub fn str_view(&mut self, v: View) -> Value {
        match v {
            View::L([]) => Value::str(self.atom_str(a::empty)),
            View::L([c]) => Value::str(self.chars[*c as usize]),
            v => Value::str(self.heap.alloc(JsStr::from_view(v))),
        }
    }
    pub fn char_str(&mut self, c: u16) -> Value {
        if c < 256 {
            Value::str(self.chars[c as usize])
        } else {
            Value::str(self.heap.alloc(JsStr::wide(vec![c])))
        }
    }
    pub fn intern(&mut self, s: &str) -> Atom {
        if s.is_ascii() {
            return self.atoms.intern(&mut self.heap, View::L(s.as_bytes()), None);
        }
        let j = JsStr::from_rust(s);
        let j = self.heap.alloc(j);
        self.atoms.intern(&mut self.heap, j.view(), Some(j))
    }
    pub fn atom_str(&self, a: Atom) -> Str {
        let v = self.atoms.vals[a.0 as usize];
        if v.is_sym() {
            v.as_sym().desc.unwrap_or_else(|| self.atoms.vals[a::empty.0 as usize].as_str())
        } else {
            v.as_str()
        }
    }
    pub fn is_private_name(&self, a: Atom) -> bool {
        if a.is_index() {
            return false;
        }
        let v = self.atoms.vals[a.0 as usize];
        v.is_str() && v.as_str().len() > 1 && v.as_str().at(0) == b'#' as u16
    }
    /// Property key for a string (array index or atom).
    #[inline]
    pub fn key_of_str(&mut self, s: Str) -> PropKey {
        if s.key != PropKey::NONE {
            return s.key;
        }
        let v = s.view();
        if v.len() <= 10 && v.len() > 0 && v.at(0) < 58 {
            if let Some(i) = array_index(v) {
                let k = PropKey::index(i);
                s.m().key = k;
                return k;
            }
        }
        if s.len() < 1024 {
            self.atoms.intern(&mut self.heap, v, Some(s))
        } else {
            self.atoms.intern(&mut self.heap, v, Some(s))
        }
    }
    pub fn key(&mut self, s: &str) -> PropKey {
        if let Some(i) = array_index(View::L(s.as_bytes())).filter(|_| s.is_ascii()) {
            return PropKey::index(i);
        }
        self.intern(s)
    }
    /// The string or symbol value of a key.
    pub fn key_value(&mut self, k: PropKey) -> Value {
        if k.is_index() {
            let s = k.idx().to_string();
            return self.str(&s);
        }
        self.atoms.vals[k.0 as usize]
    }
    pub fn key_is_sym(&self, k: PropKey) -> bool {
        !k.is_index() && self.atoms.vals[k.0 as usize].is_sym()
    }
    pub fn key_is_private(&self, k: PropKey) -> bool {
        !k.is_index() && {
            let v = self.atoms.vals[k.0 as usize];
            v.is_sym() && v.as_sym().private
        }
    }
    pub fn new_big(&mut self, b: num_bigint::BigInt) -> Value {
        Value::big(self.heap.alloc(b))
    }

    // ---- garbage collection ----
    #[cold]
    pub(crate) fn safepoint(&mut self) -> Res<()> {
        if self.heap.allocated > self.heap.threshold || self.gc_stress {
            self.gc();
        }
        Ok(())
    }
    pub(crate) fn tick(&mut self) -> Res<()> {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks & 0x3FFF == 0 {
            if let Some(d) = self.deadline {
                if std::time::Instant::now() > d {
                    self.deadline = None;
                    return self.range_err("Script execution timed out");
                }
            }
        }
        Ok(())
    }
    pub fn gc(&mut self) {
        let me: *mut Vm = self;
        let heap = unsafe { &mut *(&mut self.heap as *mut Heap) };
        heap.collect(
            &mut |m| {
                let v = unsafe { &*me };
                m.vals(&v.atoms.vals);
                // Frames can overlap the unused registers of their callers.
                let top = v.frames.iter().map(|f| f.base as usize + f.code.nregs as usize).max();
                v.stack[..v.sp.max(top.unwrap_or(0))].iter().for_each(|x| m.stale(*x));
                for f in &v.frames {
                    f.trace(m);
                }
                for s in [v.obj_shape, v.arr_shape, v.iter_shape] {
                    m.gc(s);
                }
                for o in v.protos.iter().chain([&v.global, &v.global_lex]).chain(&v.unhandled).chain(v.intr.all()) {
                    m.gc(*o);
                }
                for s in &v.chars {
                    m.gc(*s);
                }
                for s in v.symbols.values() {
                    m.gc(*s);
                }
                m.vals(&v.roots);
                m.vals(&v.kept);
                m.vals(&[v.nt, v.callee, v.last_match.0]);
                for j in &v.jobs {
                    match j {
                        Job::Reaction { handler, reaction: r, arg, .. } => {
                            m.vals(&[*handler, *arg, r.ok, r.err, r.resolve, r.reject, r.promise])
                        }
                        Job::Thenable { promise, thenable, then } => {
                            m.gc(*promise);
                            m.vals(&[*thenable, *then]);
                        }
                        Job::Callback(f, a) => {
                            m.val(*f);
                            m.vals(a);
                        }
                        Job::Native(_) => {}
                    }
                }
                v.trace_realms(m);
                m.realm(v.realm);
                if let Some(e) = &v.wasm {
                    e.mark(m);
                }
                m.opt(v.intl);
                v.waits.trace(m);
                if let Some(h) = &v.host_roots {
                    h(m);
                }
            },
            &mut |m, id| unsafe { &*me }.trace_realm(id, m),
            &mut |m| {
                let v = unsafe { &mut *me };
                v.sweep_realms(m);
                v.root_shapes.retain(|_, s| s.is_marked());
                v.finreg.retain(|f| f.is_marked());
                v.shape_cache = [(0, None); 64];
                if let Some(e) = &v.wasm {
                    e.sweep();
                }
                if let Some(f) = v.host_sweep {
                    f();
                }
            },
        );
        for f in self.finreg.clone() {
            let v = f.vals();
            let mut i = 1;
            while i < v.len() {
                if v[i].is_empty() {
                    let (cb, held) = (v[0], v[i + 1]);
                    v.drain(i..i + 3);
                    self.jobs.push_back(Job::Callback(cb, vec![held]));
                } else {
                    i += 3;
                }
            }
        }
    }

    // ---- running code ----
    pub fn eval(&mut self, src: &str, name: &str) -> Res {
        let s = Source::new(src, name);
        self.eval_source(s)
    }
    pub fn eval_source(&mut self, s: Rc<Source>) -> Res {
        let code = self.compile(&s, ast::FnKind::Program, vec![], Default::default())?;
        let f = self.closure_from(code, None);
        let g = Value::obj(self.global);
        self.call(Value::obj(f), g, &[])
    }
    pub fn compile(
        &mut self,
        s: &Rc<Source>,
        kind: ast::FnKind,
        outer: Vec<OuterScope>,
        ctx: parser::EvalCtx,
    ) -> Res<Gc<Code>> {
        let text: &str = unsafe { &*(&*s.text as *const str) };
        let _brief = alloc::brief(true);
        let old = std::mem::replace(&mut self.lone, s.lone);
        let p = parser::parse_program(self, text, kind, Some(&ctx)).map_err(|e| (e.msg, e.pos));
        self.lone = old;
        let r = p.and_then(|p| compiler::compile(self, p, s.clone(), outer, ctx).map_err(|m| (m, 0)));
        r.map_err(|(m, pos)| self.syntax_error(&m, s, pos))
    }
    pub(crate) fn syntax_error(&mut self, m: &str, s: &Source, pos: u32) -> Value {
        let e = self.new_error(P::SyntaxError, m);
        let (l, c) = s.line_col(pos.min(s.text.len() as u32));
        let st = format!("{}:{l}:{c}\nSyntaxError: {m}", s.name);
        e.as_obj().m().int = Internal::Prim(self.str(&st));
        e
    }
    pub fn closure_from(&mut self, code: Gc<Code>, env: Option<Gc<Env>>) -> Obj {
        let p = match (code.is_async, code.is_gen) {
            (false, false) => P::Function,
            (true, false) => P::AsyncFn,
            (false, true) => P::GenFn,
            _ => P::AsyncGenFn,
        };
        let s = self.root_shape(Some(self.protos[p as usize]));
        let mut o = self.alloc_obj(
            s,
            Class::Function,
            Internal::Closure(Box::new(Closure { code, env, home: None, fields: Value::UNDEF, realm_url: 0 })),
        );
        use ast::FnKind::*;
        let ctor = !code.arrow && !code.is_async && !code.is_gen && matches!(code.kind, Normal | Ctor | DerivedCtor);
        o.flags = F_EXT
            | F_LAZY
            | F_CALLABLE
            | if ctor { F_CTOR } else { 0 }
            | if matches!(code.kind, Ctor | DerivedCtor) { F_CLASS_CTOR } else { 0 };
        o.alen = self.realm;
        o
    }
    /// Runs queued microtasks until none are left.
    pub fn run_jobs(&mut self) {
        loop {
            if !self.waits.is_empty() {
                self.poll_waits();
            }
            let Some(j) = self.jobs.pop_front() else { break };
            builtins::promise::run_job(self, j);
        }
        self.kept.clear();
    }
    /// `Error: message` plus stack for reporting to people.
    pub fn describe_error(&mut self, e: Value) -> String {
        if let Some(o) = e.to_obj() {
            if o.class == Class::Error {
                if let Some(s) = self.error_stack(o) {
                    return s;
                }
            }
            if let Ok(s) = self.to_str(e) {
                return s.to_rust();
            }
            return "[object]".into();
        }
        self.inspect(e)
    }
}
impl Intrinsics {
    fn all(&self) -> impl Iterator<Item = &Obj> {
        [
            &self.eval,
            &self.array_values,
            &self.array_iter_next,
            &self.promise,
            &self.promise_then,
            &self.promise_resolve,
            &self.regexp_exec,
            &self.throw_type_error,
            &self.regexp,
            &self.array,
            &self.obj_to_string,
            &self.map_set,
            &self.set_add,
            &self.array_buffer,
            &self.iterator_ctor,
            &self.module_source,
        ]
        .into_iter()
        .flatten()
        .chain(&self.typed)
    }
}
#[allow(non_snake_case)]
fn JsStrView(s: &str) -> View<'_> {
    View::L(s.as_bytes())
}
