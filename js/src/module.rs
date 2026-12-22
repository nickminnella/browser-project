//! ECMAScript modules: loading, linking, evaluation, namespaces and dynamic
//! import. Module names carry a `\0m` suffix so code can find its record.
use crate::ast::Request;
use crate::ast::{ExportEntry, FnKind};
use crate::builtins::promise::*;
use crate::bytecode::*;
use crate::gc::*;
use crate::object::*;
use crate::string::*;
use crate::value::*;
use crate::{Res, Vm, P};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
enum St {
    Loaded,
    Linking,
    Linked,
    Evaluating,
    /// Waits for its own `await` or for a dependency.
    Async,
    Done,
}
/// How a module is requested.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Evaluate,
    Defer,
    Source,
}
enum Kind {
    Js,
    /// A default export and nothing else: JSON, text and bytes.
    Value(Value),
    Wasm(Vec<u8>),
}
pub struct Module {
    name: String,
    realm: u32,
    kind: Kind,
    code: Option<Gc<Code>>,
    vars: HashMap<Atom, usize>,
    reqs: Vec<Request>,
    /// The module of each request.
    deps: Vec<usize>,
    imports: Vec<(usize, Option<Atom>, Atom)>,
    exports: Vec<Ex>,
    gen: Option<Obj>,
    env: Option<Gc<Env>>,
    ns: Option<Obj>,
    deferred_ns: Option<Obj>,
    /// Module source object of a WebAssembly module.
    source: Option<Obj>,
    meta: Option<Obj>,
    st: St,
    /// What evaluation threw.
    err: Option<Value>,
    /// Settled when the evaluation of the cycle that this module leads is done.
    promise: Option<Obj>,
    tla: bool,
    dfs: usize,
    low: usize,
    /// First module of the cycle that this one belongs to.
    root: Option<usize>,
    /// Position among the modules that wait: 0 when it never waited, `u32::MAX` once done.
    order: u32,
    /// Modules that wait for this one, and how many this one waits for.
    parents: Vec<usize>,
    pending: usize,
}
#[derive(Clone)]
enum Ex {
    Local(Atom, Atom),
    From(Atom, usize, Option<Atom>),
    Star(usize),
}
#[derive(Default)]
pub struct Modules {
    list: Vec<Module>,
    map: HashMap<String, usize>,
    order: u32,
}
impl Modules {
    /// Drops the modules of a realm that is gone.
    pub(crate) fn forget(&mut self, realm: u32) {
        for x in self.list.iter_mut().filter(|x| x.realm == realm) {
            *x = Module { realm: u32::MAX, ..Module::new("", 0) };
        }
        let l = &self.list;
        self.map.retain(|_, i| l[*i].realm != u32::MAX);
    }
    pub(crate) fn trace(&self, m: &mut Marker, realm: u32) {
        for x in self.list.iter().filter(|x| x.realm == realm) {
            m.opt(x.code);
            m.opt(x.env);
            for o in [x.gen, x.ns, x.deferred_ns, x.source, x.meta, x.promise] {
                m.opt(o);
            }
            if let Some(v) = x.err {
                m.val(v);
            }
            if let Kind::Value(v) = x.kind {
                m.val(v);
            }
        }
    }
}
impl Module {
    fn new(name: &str, realm: u32) -> Module {
        Module {
            name: name.into(),
            realm,
            kind: Kind::Js,
            code: None,
            vars: HashMap::new(),
            reqs: vec![],
            deps: vec![],
            imports: vec![],
            exports: vec![],
            gen: None,
            env: None,
            ns: None,
            deferred_ns: None,
            source: None,
            meta: None,
            st: St::Loaded,
            err: None,
            promise: None,
            tla: false,
            dfs: 0,
            low: 0,
            root: None,
            order: 0,
            parents: vec![],
            pending: 0,
        }
    }
    fn is_js(&self) -> bool {
        matches!(self.kind, Kind::Js)
    }
    /// Requested modules, but for those of which only the source is wanted.
    fn linked_deps(&self) -> Vec<usize> {
        self.reqs.iter().zip(&self.deps).filter(|x| x.0.phase != Phase::Source).map(|x| *x.1).collect()
    }
}
enum Found {
    None,
    Ambiguous,
    Var(usize, usize),
    Ns(usize, bool),
    Source(usize),
}

fn load(vm: &mut Vm, spec: &str, ty: Option<&str>, referrer: &str) -> Res<usize> {
    let r = match vm.loader.take() {
        Some(mut l) => {
            let r = l(spec, referrer.trim_end_matches("\0m"));
            if vm.loader.is_none() {
                vm.loader = Some(l);
            }
            r
        }
        None => Err("module loading is not available".into()),
    };
    let (name, data) = match r {
        Ok(x) => x,
        Err(e) => {
            let m = format!("Failed to resolve module '{spec}': {e}");
            return vm.type_err(&m);
        }
    };
    let key = format!("{name}\0{}\0{}", ty.unwrap_or(""), vm.realm);
    if let Some(i) = vm.modules.map.get(&key) {
        return Ok(*i);
    }
    add(vm, data, &name, ty, key)
}
fn add(vm: &mut Vm, data: Vec<u8>, name: &str, ty: Option<&str>, key: String) -> Res<usize> {
    let mut m = Module::new(name, vm.realm);
    let text = |b: &[u8]| String::from_utf8_lossy(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).into_owned();
    if let Some(t) = ty {
        m.kind = Kind::Value(match t {
            "json" => {
                let s = vm.new_str(&text(&data));
                crate::builtins::json::parse(vm, s)?
            }
            "text" => vm.str(&text(&data)),
            "bytes" => {
                let o = crate::builtins::typed::new_typed(vm, Ty::U8, data);
                o.typed().buf.buf().fixed = true;
                Value::obj(o)
            }
            _ => {
                let m = format!("Import attribute type \"{t}\" is not supported");
                return vm.type_err(&m);
            }
        });
        m.st = St::Done;
    } else if data.starts_with(b"\0asm") {
        m.kind = Kind::Wasm(data);
    } else {
        let s = Source::new(&text(&data), &format!("{name}\0m"));
        let tx: &str = unsafe { &*(&*s.text as *const str) };
        let _brief = crate::alloc::brief(true);
        let p = crate::parser::parse_program(vm, tx, FnKind::Module, None).map_err(|e| (e.msg, e.pos));
        let p = match p {
            Ok(p) => p,
            Err((m, pos)) => return Err(vm.syntax_error(&m, &s, pos)),
        };
        m.reqs = p.requests.clone();
        m.imports = p.imports.iter().map(|i| (i.module, i.name, i.local)).collect();
        m.exports = p
            .exports
            .iter()
            .map(|e| match e {
                ExportEntry::Local(a1, b) => Ex::Local(*a1, *b),
                ExportEntry::From(a1, b, c) => Ex::From(*a1, *b, *c),
                ExportEntry::Star(b) => Ex::Star(*b),
            })
            .collect();
        m.vars = p.scopes[p.func.scope].vars.iter().enumerate().map(|(i, v)| (v.name, i)).collect();
        // `export { x }` of an imported binding re-exports the original.
        for e in m.exports.iter_mut() {
            if let Ex::Local(n, l) = e {
                if let Some(i) = m.imports.iter().find(|i| i.2 == *l) {
                    *e = Ex::From(*n, i.0, i.1);
                }
            }
        }
        m.tla = p.has_tla;
        match crate::compiler::compile(vm, p, s.clone(), vec![], Default::default()) {
            Ok(c) => m.code = Some(c),
            Err(e) => return Err(vm.syntax_error(&e, &s, 0)),
        }
    }
    let i = vm.modules.list.len();
    vm.modules.list.push(m);
    vm.modules.map.insert(key, i);
    for q in vm.modules.list[i].reqs.clone() {
        let (n, t) = (vm.key_name(q.name), q.ty.map(|t| vm.key_name(t)));
        match load(vm, &n, t.as_deref(), name) {
            Ok(d) => vm.modules.list[i].deps.push(d),
            Err(e) => {
                // Modules loaded meanwhile may depend on this one.
                vm.modules.map.retain(|_, x| *x < i);
                return Err(e);
            }
        }
    }
    Ok(i)
}
/// The object that a source phase import gives.
fn source(vm: &mut Vm, m: usize) -> Res<Obj> {
    let x = &vm.modules.list[m];
    if let Some(o) = x.source {
        return Ok(o);
    }
    let Kind::Wasm(b) = &x.kind else {
        let t = format!("The module '{}' has no source phase", x.name);
        return Err(vm.new_error(P::SyntaxError, &t));
    };
    let o = vm.wasm_source(b.clone())?;
    vm.modules.list[m].source = Some(o);
    Ok(o)
}
fn resolve(vm: &Vm, m: usize, n: Atom, seen: &mut Vec<(usize, Atom)>) -> Found {
    if seen.contains(&(m, n)) {
        return Found::None;
    }
    seen.push((m, n));
    let x = &vm.modules.list[m];
    if let Kind::Value(_) = x.kind {
        return if n == a::default { Found::Var(m, 0) } else { Found::None };
    }
    for e in &x.exports {
        match e {
            Ex::Local(k, l) if *k == n => return Found::Var(m, x.vars[l]),
            Ex::From(k, d, o) if *k == n => {
                return match (o, x.reqs[*d].phase) {
                    (_, Phase::Source) => Found::Source(x.deps[*d]),
                    (None, p) => Found::Ns(x.deps[*d], p == Phase::Defer),
                    (Some(o), _) => resolve(vm, x.deps[*d], *o, seen),
                }
            }
            _ => {}
        }
    }
    if n == a::default {
        return Found::None;
    }
    let mut star = Found::None;
    for e in &x.exports {
        if let Ex::Star(d) = e {
            match (resolve(vm, x.deps[*d], n, seen), &star) {
                (Found::Ambiguous, _) => return Found::Ambiguous,
                (Found::None, _) => {}
                (f, Found::None) => star = f,
                (Found::Var(a1, b), Found::Var(c, d)) if a1 == *c && b == *d => {}
                (Found::Ns(a1, b), Found::Ns(c, d)) if a1 == *c && b == *d => {}
                (Found::Source(a1), Found::Source(b)) if a1 == *b => {}
                _ => return Found::Ambiguous,
            }
        }
    }
    star
}
fn export_names(vm: &Vm, m: usize, seen: &mut Vec<usize>, out: &mut Vec<Atom>) {
    if seen.contains(&m) {
        return;
    }
    let top = seen.is_empty();
    seen.push(m);
    let x = &vm.modules.list[m];
    if matches!(x.kind, Kind::Value(_)) && top {
        out.push(a::default);
    }
    for e in &x.exports {
        match e {
            Ex::Local(k, _) | Ex::From(k, ..) => {
                if (*k != a::default || top) && !out.contains(k) {
                    out.push(*k);
                }
            }
            _ => {}
        }
    }
    for e in &x.exports {
        if let Ex::Star(d) = e {
            export_names(vm, x.deps[*d], seen, out);
        }
    }
}
fn env(vm: &mut Vm, m: usize) -> Gc<Env> {
    if let Some(e) = vm.modules.list[m].env {
        return e;
    }
    // Only synthetic modules have no function environment of their own.
    let v = if let Kind::Value(v) = vm.modules.list[m].kind { v } else { Value::EMPTY };
    let e = vm.heap.alloc(Env { parent: None, vals: vec![v].into() });
    vm.modules.list[m].env = Some(e);
    e
}
/// Slots of a namespace object that stand for something else than a variable.
const NS: i32 = -1;
const DEFERRED_NS: i32 = -2;
const SOURCE: i32 = -3;
/// The namespace object: Vals = [module index, is deferred, sorted (key, target module, slot)*].
fn namespace(vm: &mut Vm, m: usize, deferred: bool) -> Obj {
    let x = &vm.modules.list[m];
    if let Some(o) = if deferred { x.deferred_ns } else { x.ns } {
        return o;
    }
    let mut names = vec![];
    export_names(vm, m, &mut vec![], &mut names);
    let mut l: Vec<(Str, Atom, Found)> = names
        .into_iter()
        .filter(|n| !deferred || *n != a::then)
        .map(|n| (vm.key_value(n).as_str(), n, resolve(vm, m, n, &mut vec![])))
        .filter(|x| !matches!(x.2, Found::None | Found::Ambiguous))
        .collect();
    l.sort_by(|x, y| x.0.view().cmp(y.0.view()));
    let mut v = vec![Value::int(m as i32), Value::bool(deferred)];
    for (_, k, f) in l {
        let (m, slot) = match f {
            Found::Var(m, b) => (m, b as i32),
            Found::Ns(m, d) => (m, if d { DEFERRED_NS } else { NS }),
            Found::Source(m) => (m, SOURCE),
            _ => unreachable!(),
        };
        v.extend([Value::int(k.0 as i32), Value::int(m as i32), Value::int(slot)]);
    }
    let mut o = vm.new_obj_with(None, Class::Namespace, Internal::Vals(Box::new(v)));
    let t = vm.str(if deferred { "Deferred Module" } else { "Module" });
    let k = vm.sym.to_string_tag.key;
    vm.define(o, k, t, 0);
    o.flags = o.flags & !F_EXT | F_EXOTIC;
    o.alen = vm.realm;
    let x = &mut vm.modules.list[m];
    *(if deferred { &mut x.deferred_ns } else { &mut x.ns }) = Some(o);
    o
}

// ---- linking ----
fn link(vm: &mut Vm, m: usize) -> Res<()> {
    let mut l = vec![];
    let r = prepare(vm, m, &mut l).and_then(|_| {
        for m in &l {
            bind(vm, *m)?;
        }
        Ok(())
    });
    for m in l {
        vm.modules.list[m].st = if r.is_ok() { St::Linked } else { St::Loaded };
    }
    r
}
/// Creates the variables of a module and those below it, which are added to `l`.
fn prepare(vm: &mut Vm, m: usize, l: &mut Vec<usize>) -> Res<()> {
    if vm.modules.list[m].st != St::Loaded {
        return Ok(());
    }
    if let Kind::Wasm(_) = vm.modules.list[m].kind {
        let t =
            format!("The WebAssembly module '{}' can only be imported with 'import source'", vm.modules.list[m].name);
        return vm.type_err(&t);
    }
    vm.modules.list[m].st = St::Linking;
    l.push(m);
    // Instantiating runs the prologue: hoisted functions exist before any
    // module body executes, and the variable environment becomes available.
    let code = vm.modules.list[m].code.unwrap();
    let f = vm.closure_from(code, None);
    let g = vm.call(Value::obj(f), Value::UNDEF, &[])?.as_obj();
    let e = g.gen().frame.as_ref().unwrap().env;
    vm.modules.list[m].gen = Some(g);
    vm.modules.list[m].env = e;
    for d in vm.modules.list[m].linked_deps() {
        prepare(vm, d, l)?;
    }
    Ok(())
}
/// Checks the exports of a module and binds its imports.
fn bind(vm: &mut Vm, m: usize) -> Res<()> {
    for e in vm.modules.list[m].exports.clone() {
        if let Ex::From(n, d, Some(o)) = e {
            if matches!(resolve(vm, m, n, &mut vec![]), Found::None | Found::Ambiguous) {
                return Err(missing(vm, m, d, o));
            }
        }
    }
    let e = env(vm, m);
    for (d, name, local) in vm.modules.list[m].imports.clone() {
        let (t, phase) = (vm.modules.list[m].deps[d], vm.modules.list[m].reqs[d].phase);
        let f = match name {
            _ if phase == Phase::Source => Found::Source(t),
            None => Found::Ns(t, phase == Phase::Defer),
            Some(n) => resolve(vm, t, n, &mut vec![]),
        };
        let v = match f {
            Found::Var(a1, i) => {
                let te = env(vm, a1);
                Value::cell(vm.heap.alloc(Env { parent: Some(te), vals: vec![Value::int(i as i32)].into() }))
            }
            Found::Ns(a1, d) => Value::obj(namespace(vm, a1, d)),
            Found::Source(a1) => Value::obj(source(vm, a1)?),
            _ => return Err(missing(vm, m, d, name.unwrap())),
        };
        let slot = vm.modules.list[m].vars[&local];
        e.m().vals[slot] = v;
    }
    Ok(())
}
fn missing(vm: &mut Vm, m: usize, d: usize, n: Atom) -> Value {
    let s = vm.key_name(vm.modules.list[m].reqs[d].name);
    let t = format!("The requested module '{s}' does not provide an export named '{}'", vm.key_name(n));
    vm.new_error(P::SyntaxError, &t)
}

// ---- evaluation ----
/// Whether the module and all others of its cycle have run.
fn settled(vm: &Vm, m: usize) -> bool {
    vm.modules.list[vm.modules.list[m].root.unwrap_or(m)].st == St::Done
}
/// Modules below `m`, or `m` itself, that use `await` and have not started.
fn async_deps(vm: &Vm, m: usize, seen: &mut Vec<usize>, out: &mut Vec<usize>) {
    let x = &vm.modules.list[m];
    if seen.contains(&m) {
        return;
    }
    seen.push(m);
    if !x.is_js() || x.st == St::Evaluating || settled(vm, m) {
        return;
    }
    if x.tla {
        if !out.contains(&m) {
            out.push(m);
        }
        return;
    }
    for d in x.linked_deps() {
        async_deps(vm, d, seen, out);
    }
}
/// Whether the module can run to its end right now.
fn ready(vm: &Vm, m: usize, seen: &mut Vec<usize>) -> bool {
    let x = &vm.modules.list[m];
    if seen.contains(&m) || !x.is_js() || settled(vm, m) {
        return true;
    }
    seen.push(m);
    !(matches!(x.st, St::Evaluating | St::Async) || x.tla) && x.linked_deps().into_iter().all(|d| ready(vm, d, seen))
}
/// Evaluates a linked module and all that it needs. The promise settles when that is done.
fn evaluate(vm: &mut Vm, mut m: usize) -> Obj {
    let x = &vm.modules.list[m];
    if matches!(x.st, St::Async | St::Done) {
        m = x.root.unwrap_or(m);
    }
    if let Some(p) = vm.modules.list[m].promise {
        return p;
    }
    let p = new_promise(vm);
    if !vm.modules.list[m].is_js() {
        resolve_promise(vm, p, Value::UNDEF);
        return p;
    }
    vm.modules.list[m].promise = Some(p);
    let mut stack = vec![];
    match visit(vm, m, &mut stack, &mut 0) {
        Ok(()) => {
            if matches!(vm.modules.list[m].order, 0 | u32::MAX) {
                resolve_promise(vm, p, Value::UNDEF);
            }
        }
        Err(e) => {
            for m in stack {
                let x = &mut vm.modules.list[m];
                x.st = St::Done;
                x.err = Some(e);
            }
            reject_promise(vm, p, e);
        }
    }
    p
}
/// Runs modules depth first. Those of one cycle are finished together (Tarjan's algorithm).
fn visit(vm: &mut Vm, m: usize, stack: &mut Vec<usize>, index: &mut usize) -> Res<()> {
    let x = &mut vm.modules.list[m];
    if !x.is_js() || x.st == St::Evaluating {
        return Ok(());
    }
    if matches!(x.st, St::Async | St::Done) {
        return x.err.map_or(Ok(()), Err);
    }
    x.st = St::Evaluating;
    (x.dfs, x.low, x.pending) = (*index, *index, 0);
    *index += 1;
    stack.push(m);
    let mut list = vec![];
    for i in 0..x.reqs.len() {
        let x = &vm.modules.list[m];
        match x.reqs[i].phase {
            Phase::Evaluate if !list.contains(&x.deps[i]) => list.push(x.deps[i]),
            Phase::Defer => async_deps(vm, x.deps[i], &mut vec![], &mut list),
            _ => {}
        }
    }
    for mut d in list {
        vm.check_native_stack()?;
        visit(vm, d, stack, index)?;
        let x = &vm.modules.list[d];
        if !x.is_js() {
            continue;
        }
        if x.st == St::Evaluating {
            let low = x.low;
            let x = &mut vm.modules.list[m];
            x.low = x.low.min(low);
        } else {
            d = x.root.unwrap_or(d);
            if let Some(e) = vm.modules.list[d].err {
                return Err(e);
            }
        }
        let x = &mut vm.modules.list[d];
        if x.order != 0 && x.order != u32::MAX {
            x.parents.push(m);
            vm.modules.list[m].pending += 1;
        }
    }
    let x = &vm.modules.list[m];
    if x.pending > 0 || x.tla {
        vm.modules.order += 1;
        vm.modules.list[m].order = vm.modules.order;
        if vm.modules.list[m].pending == 0 {
            run_async(vm, m);
        }
    } else {
        execute(vm, m)?;
    }
    if vm.modules.list[m].low == vm.modules.list[m].dfs {
        while let Some(d) = stack.pop() {
            let x = &mut vm.modules.list[d];
            x.st = if x.order == 0 { St::Done } else { St::Async };
            x.root = Some(m);
            if d == m {
                break;
            }
        }
    }
    Ok(())
}
fn execute(vm: &mut Vm, m: usize) -> Res {
    let g = vm.modules.list[m].gen.unwrap();
    let r = vm.modules.list[m].realm;
    vm.in_realm(r, |vm| vm.resume(g, 0, Value::UNDEF))
}
fn run_async(vm: &mut Vm, m: usize) {
    let p = match execute(vm, m) {
        Ok(p) => p.as_obj(),
        Err(e) => return failed(vm, m, e),
    };
    let data = vec![Value::int(m as i32)];
    fn this(vm: &Vm) -> usize {
        vm.callee.as_obj().native().data[0].as_int() as usize
    }
    let ok = |vm: &mut Vm, _: Value, _: &[Value]| {
        finished(vm, this(vm));
        Ok(Value::UNDEF)
    };
    let err = |vm: &mut Vm, _: Value, x: &[Value]| {
        failed(vm, this(vm), x[0]);
        Ok(Value::UNDEF)
    };
    let ok = vm.native_fn(a::empty, 1, ok, data.clone());
    let err = vm.native_fn(a::empty, 1, err, data);
    then(vm, p, Value::obj(ok), Value::obj(err));
}
fn settle(vm: &mut Vm, m: usize) {
    let x = &mut vm.modules.list[m];
    x.order = u32::MAX;
    x.st = St::Done;
    if let Some(p) = x.promise {
        resolve_promise(vm, p, Value::UNDEF);
    }
}
/// An asynchronous module has run to its end: starts those that waited only for it.
fn finished(vm: &mut Vm, m: usize) {
    if vm.modules.list[m].st == St::Done {
        return;
    }
    settle(vm, m);
    let mut l = vec![];
    available(vm, m, &mut l);
    l.sort_by_key(|m| vm.modules.list[*m].order);
    for m in l {
        let x = &vm.modules.list[m];
        if x.st == St::Done {
            continue;
        }
        if x.tla {
            run_async(vm, m);
        } else {
            match execute(vm, m) {
                Ok(_) => settle(vm, m),
                Err(e) => failed(vm, m, e),
            }
        }
    }
}
fn available(vm: &mut Vm, m: usize, l: &mut Vec<usize>) {
    for p in vm.modules.list[m].parents.clone() {
        let root = vm.modules.list[p].root.unwrap_or(p);
        if l.contains(&p) || vm.modules.list[root].err.is_some() {
            continue;
        }
        let x = &mut vm.modules.list[p];
        x.pending -= 1;
        if x.pending == 0 {
            l.push(p);
            if !x.tla {
                available(vm, p, l);
            }
        }
    }
}
fn failed(vm: &mut Vm, m: usize, e: Value) {
    let x = &mut vm.modules.list[m];
    if x.st == St::Done {
        return;
    }
    x.err = Some(e);
    x.order = u32::MAX;
    x.st = St::Done;
    let parents = x.parents.clone();
    if let Some(p) = x.promise {
        reject_promise(vm, p, e);
    }
    for p in parents {
        failed(vm, p, e);
    }
}
/// Links and evaluates; the promise settles when evaluation finishes.
fn run(vm: &mut Vm, m: usize) -> Obj {
    match link(vm, m) {
        Ok(()) => evaluate(vm, m),
        Err(e) => {
            let p = new_promise(vm);
            reject_promise(vm, p, e);
            p
        }
    }
}
impl Vm {
    /// Runs a module from source text. The returned promise tracks evaluation.
    pub fn eval_module(&mut self, src: &str, name: &str) -> Res<Obj> {
        let key = format!("{name}\0\0{}", self.realm);
        let m = add(self, src.into(), name, None, key)?;
        Ok(run(self, m))
    }
    /// Loads (through the loader) and runs a module.
    pub fn import_module(&mut self, spec: &str, referrer: &str) -> Res<Obj> {
        let m = load(self, spec, None, referrer)?;
        Ok(run(self, m))
    }
}
pub(crate) fn import_call(vm: &mut Vm, spec: Value, opts: Value, referrer: &str, phase: Phase) -> Value {
    let p = new_promise(vm);
    let r = (|| -> Res<(String, Option<String>)> {
        let s = vm.to_rust(spec)?;
        let mut ty = None;
        if !opts.is_undef() {
            let Some(o) = opts.to_obj() else {
                return vm.type_err("The second argument of import() must be an object");
            };
            let w = vm.get(o, a::with)?;
            if !w.is_undef() {
                let Some(w) = w.to_obj() else { return vm.type_err("The 'with' option must be an object") };
                for k in vm.enum_keys(w)? {
                    let v = vm.get(w, k)?;
                    if !v.is_str() {
                        return vm.type_err("Import attribute value must be a string");
                    }
                    if k == a::type_ {
                        ty = Some(v.as_str().to_rust());
                    } else {
                        let m = format!("Import attribute '{}' is not supported", vm.key_name(k));
                        return vm.type_err(&m);
                    }
                }
            }
        }
        Ok((s, ty))
    })();
    let referrer = referrer.to_string();
    match r {
        Err(e) => reject_promise(vm, p, e),
        Ok((s, ty)) => {
            // Loading happens in a later job; the promise is kept alive meanwhile.
            vm.roots.push(Value::obj(p));
            vm.jobs.push_back(crate::Job::Native(Box::new(move |vm| {
                if let Some(i) = vm.roots.iter().rposition(|v| *v == Value::obj(p)) {
                    vm.roots.remove(i);
                }
                if let Err(e) = import_loaded(vm, &s, ty.as_deref(), &referrer, phase, p) {
                    reject_promise(vm, p, e);
                }
            })));
        }
    }
    Value::obj(p)
}
/// Second half of `import()`; settles `p`.
fn import_loaded(vm: &mut Vm, spec: &str, ty: Option<&str>, referrer: &str, phase: Phase, p: Obj) -> Res<()> {
    let m = load(vm, spec, ty, referrer)?;
    if phase == Phase::Source {
        let o = source(vm, m)?;
        resolve_promise(vm, p, Value::obj(o));
        return Ok(());
    }
    link(vm, m)?;
    let q = if phase == Phase::Evaluate {
        evaluate(vm, m)
    } else {
        // Only what needs `await` runs now.
        let mut l = vec![];
        async_deps(vm, m, &mut vec![], &mut l);
        let l: Vec<Value> = l.into_iter().map(|m| Value::obj(evaluate(vm, m))).collect();
        all(vm, l)
    };
    let ok = vm.native_fn(
        a::empty,
        0,
        |vm, _, _| {
            let d = &vm.callee.as_obj().native().data;
            let (m, deferred) = (d[0].as_int() as usize, d[1].truthy());
            Ok(Value::obj(namespace(vm, m, deferred)))
        },
        vec![Value::int(m as i32), Value::bool(phase == Phase::Defer)],
    );
    let r = Reaction {
        ok: Value::obj(ok),
        err: Value::UNDEF,
        resolve: Value::UNDEF,
        reject: Value::UNDEF,
        promise: Value::obj(p),
    };
    perform_then(vm, q, r);
    Ok(())
}
/// A promise for all of the promises `l`.
fn all(vm: &mut Vm, l: Vec<Value>) -> Obj {
    let p = new_promise(vm);
    if l.is_empty() {
        resolve_promise(vm, p, Value::UNDEF);
        return p;
    }
    let n = Value::int(l.len() as i32);
    let st = vm.new_obj_with(None, Class::Object, Internal::Vals(Box::new(vec![n, Value::obj(p)])));
    let ok = |vm: &mut Vm, _: Value, _: &[Value]| {
        let s = vm.callee.as_obj().native().data[0].as_obj().vals();
        s[0] = Value::int(s[0].as_int() - 1);
        if s[0].as_int() == 0 {
            resolve_promise(vm, s[1].as_obj(), Value::UNDEF);
        }
        Ok(Value::UNDEF)
    };
    let err = |vm: &mut Vm, _: Value, x: &[Value]| {
        let s = vm.callee.as_obj().native().data[0].as_obj().vals();
        reject_promise(vm, s[1].as_obj(), x[0]);
        Ok(Value::UNDEF)
    };
    let ok = vm.native_fn(a::empty, 1, ok, vec![Value::obj(st)]);
    let err = vm.native_fn(a::empty, 1, err, vec![Value::obj(st)]);
    for q in l {
        then(vm, q.as_obj(), Value::obj(ok), Value::obj(err));
    }
    p
}
pub fn import_meta(vm: &mut Vm, name: &str) -> Value {
    let n = name.trim_end_matches("\0m");
    let Some(i) = vm.modules.list.iter().position(|m| m.name == n && m.realm == vm.realm && m.is_js()) else {
        return Value::obj(vm.new_obj_with(None, Class::Object, Internal::None));
    };
    if let Some(o) = vm.modules.list[i].meta {
        return Value::obj(o);
    }
    let o = vm.new_obj_with(None, Class::Object, Internal::None);
    let u = vm.str(n);
    vm.add_prop(o, a::url, u, WEC);
    vm.modules.list[i].meta = Some(o);
    Value::obj(o)
}
/// Looks for an export. For a deferred namespace, that evaluates the module.
fn ns_find(vm: &mut Vm, o: Obj, k: PropKey) -> Res<Option<(usize, i32)>> {
    if vm.key_is_sym(k) || !ns_trigger(vm, o, k == a::then)? {
        return Ok(None);
    }
    Ok(o.vals()[2..].chunks(3).find(|e| e[0].as_int() as u32 == k.0).map(|e| (e[1].as_int() as usize, e[2].as_int())))
}
/// Evaluates the module of a deferred namespace, unless `then` is what is looked for.
fn ns_trigger(vm: &mut Vm, o: Obj, then: bool) -> Res<bool> {
    let v = o.vals();
    let m = v[0].as_int() as usize;
    if !v[1].truthy() {
        return Ok(true);
    }
    if then {
        return Ok(false);
    }
    if !ready(vm, m, &mut vec![]) {
        return vm.type_err("The deferred module cannot be evaluated now");
    }
    let p = evaluate(vm, m);
    let d = p.promise();
    if d.state == 2 {
        d.handled = true;
        vm.unhandled.retain(|u| *u != p);
        return Err(d.value);
    }
    Ok(true)
}
pub fn ns_get_own(vm: &mut Vm, o: Obj, k: PropKey) -> Res<Option<Prop>> {
    let Some((m, slot)) = ns_find(vm, o, k)? else {
        return Ok(o.shape.find(k).map(|(i, f)| Prop::Data(o.slots[i], f & 7)));
    };
    let v = match slot {
        NS | DEFERRED_NS => Value::obj(namespace(vm, m, slot == DEFERRED_NS)),
        SOURCE => Value::obj(source(vm, m)?),
        _ => env(vm, m).vals[slot as usize],
    };
    if v.is_empty() {
        let m = format!("Cannot access '{}' before initialization", vm.key_name(k));
        return vm.ref_err(&m);
    }
    Ok(Some(Prop::Data(v, W | E)))
}
pub fn ns_has(vm: &mut Vm, o: Obj, k: PropKey) -> Res<bool> {
    Ok(ns_find(vm, o, k)?.is_some() || o.shape.find(k).is_some())
}
/// Exported names. The symbols follow with the ordinary properties.
pub fn ns_keys(vm: &mut Vm, o: Obj) -> Res<Vec<PropKey>> {
    ns_trigger(vm, o, false)?;
    Ok(o.vals()[2..].chunks(3).map(|e| PropKey(e[0].as_int() as u32)).collect())
}
