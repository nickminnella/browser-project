//! AST to register bytecode.
use crate::ast::*;
use crate::builtins::decorators;
use crate::bytecode::*;
use crate::gc::Gc;
use crate::lexer::T;
use crate::parser::EvalCtx;
use crate::string::*;
use crate::value::*;
use crate::Vm;
use std::collections::HashMap;
use std::rc::Rc;

const NOREG: u16 = 0xFFFF;
type R<X> = Result<X, String>;

#[derive(Clone, Copy, PartialEq)]
enum Loc {
    Reg(u16),
    Env(u16),
    /// Script-level binding living on the global object or in the global lexical scope.
    Global,
}
struct CScope {
    id: ScopeId,
    env: bool,
    locs: Vec<Loc>,
}
#[derive(Default)]
struct Label {
    at: Option<u32>,
    uses: Vec<usize>,
}
type Lb = usize;
enum Ctl {
    Loop {
        brk: Lb,
        cont: Option<Lb>,
        names: Vec<Atom>,
        envs: u16,
        is_loop: bool,
    },
    /// for-of: the iterator must be closed on early exit.
    Iter {
        it: u16,
        is_async: bool,
        envs: u16,
    },
    /// try with finally: completion kind/value registers and the jump table.
    Finally {
        reg: u16,
        lb: Lb,
        exits: Vec<(i32, Exit)>,
        envs: u16,
    },
}
#[derive(Clone, PartialEq)]
enum Exit {
    Break(Lb, u16, usize),
    Return,
}

struct Fs {
    code: Vec<I>,
    consts: Vec<Value>,
    cmap: HashMap<u64, u32>,
    ic_keys: Vec<PropKey>,
    /// The latest cache of each property and operation, to share when full.
    ic_seen: HashMap<(u32, u8), u16>,
    children: Vec<Gc<Code>>,
    handlers: Vec<Handler>,
    lines: Vec<(u32, u32)>,
    labels: Vec<Label>,
    evals: Vec<EvalScopes>,
    next: u16,
    max: u16,
    scopes: Vec<CScope>,
    ctl: Vec<Ctl>,
    envs: u16,
    compl: Option<u16>,
    kind: FnKind,
    arrow: bool,
    is_async: bool,
    is_gen: bool,
    strict: bool,
    /// Parameters whose defaults have not run yet.
    ptdz: Vec<Atom>,
    /// Compiling the parameter list.
    params: bool,
    /// Completion values of enclosing `finally` blocks: own register, outer one, control depth.
    fins: Vec<(u16, u16, usize)>,
    /// Lists of resources of the open blocks with `using`.
    using: Vec<u16>,
    /// Blocks around the current statement whose exceptions are caught here.
    tries: u16,
}
enum Res {
    Reg(u16),
    Env(u16, u16),
    Global,
}
struct Found {
    res: Res,
    kind: VarKind,
    tdz: bool,
    own: bool,
    /// No declaration in sight.
    free: bool,
    /// (env depth, index, is a `with` object rather than eval variables)
    dynamic: Vec<(u16, u16, bool)>,
}

pub struct Compiler<'v> {
    vm: &'v mut Vm,
    scopes: Vec<Scope>,
    fs: Vec<Fs>,
    src: Rc<Source>,
    outer: Vec<OuterScope>,
    ectx: EvalCtx,
}

pub fn compile(vm: &mut Vm, p: Program, src: Rc<Source>, outer: Vec<OuterScope>, ectx: EvalCtx) -> R<Gc<Code>> {
    let mut c = Compiler { vm, scopes: p.scopes, fs: vec![], src, outer, ectx };
    c.func(&p.func)
}

impl<'v> Compiler<'v> {
    fn f(&mut self) -> &mut Fs {
        self.fs.last_mut().unwrap()
    }
    fn emit(&mut self, i: I) -> usize {
        let f = self.f();
        f.code.push(i);
        f.code.len() - 1
    }
    fn line(&mut self, pos: u32) {
        let f = self.f();
        let pc = f.code.len() as u32;
        if f.lines.last().is_none_or(|l| l.1 != pos) {
            f.lines.push((pc, pos));
        }
    }
    fn tmp(&mut self) -> R<u16> {
        self.tmps(1)
    }
    fn tmps(&mut self, n: u16) -> R<u16> {
        let f = self.f();
        let r = f.next;
        if r as u32 + n as u32 > 60000 {
            return Err("Function too large".into());
        }
        f.next += n;
        f.max = f.max.max(f.next);
        Ok(r)
    }
    fn mark(&self) -> u16 {
        self.fs.last().unwrap().next
    }
    fn free(&mut self, m: u16) {
        self.f().next = m;
    }
    fn label(&mut self) -> Lb {
        let f = self.f();
        f.labels.push(Label::default());
        f.labels.len() - 1
    }
    fn bind(&mut self, l: Lb) {
        let f = self.f();
        f.labels[l].at = Some(f.code.len() as u32);
    }
    fn jump(&mut self, l: Lb, i: I) {
        let n = self.emit(i);
        self.f().labels[l].uses.push(n);
    }
    fn jmp(&mut self, l: Lb) {
        self.jump(l, I::J { t: 0 })
    }
    fn konst(&mut self, v: Value) -> u32 {
        let f = self.f();
        if let Some(i) = f.cmap.get(&v.0) {
            return *i;
        }
        f.consts.push(v);
        let i = f.consts.len() as u32 - 1;
        f.cmap.insert(v.0, i);
        i
    }
    fn kname(&mut self, a: Atom) -> u32 {
        let v = self.vm.key_value(a);
        self.konst(v)
    }
    fn ic(&mut self, k: PropKey, op: u8) -> R<u16> {
        let f = self.f();
        // A huge script body has more accesses than there are caches. Past most
        // of them, sites doing the same thing to the same property share one.
        let key = (k.0, op);
        if f.ic_keys.len() >= 60000 {
            if let Some(i) = f.ic_seen.get(&key) {
                return Ok(*i);
            }
        }
        f.ic_keys.push(k);
        if f.ic_keys.len() > 65000 {
            return Err("Function too large".into());
        }
        let i = f.ic_keys.len() as u16 - 1;
        f.ic_seen.insert(key, i);
        Ok(i)
    }
    fn lit(&mut self, v: Value, d: u16) {
        if v.is_int() {
            self.emit(I::LoadI { d, i: v.as_int() });
        } else if !v.is_ptr() && !v.is_double() {
            self.emit(I::LoadV { d, v: v.0 as u8 });
        } else {
            let k = self.konst(v);
            self.emit(I::LoadK { d, k });
        }
    }
    fn undef(&mut self, d: u16) {
        self.lit(Value::UNDEF, d)
    }

    // ---- scopes ----
    fn enter(&mut self, id: ScopeId) -> R<()> {
        self.enter_fn(id, &[])
    }
    fn enter_fn(&mut self, id: ScopeId, params: &[Atom]) -> R<()> {
        let sc = &self.scopes[id];
        let is_func = sc.is_func;
        let global = is_func && self.fs.len() == 1 && matches!(self.fs[0].kind, FnKind::Program);
        let eval = is_func && self.fs.len() == 1 && self.fs[0].kind == FnKind::Eval && !self.fs[0].strict;
        let module = is_func && self.fs.len() == 1 && self.fs[0].kind == FnKind::Module;
        let info: Vec<(Atom, VarKind, bool, bool)> =
            sc.vars.iter().map(|v| (v.name, v.kind, v.captured || module, v.early || v.captured || module)).collect();
        let (mut locs, mut n) = (vec![], 0u16);
        for (name, kind, cap, _) in &info {
            locs.push(if global || eval && !kind.lexical() {
                Loc::Global
            } else if *cap {
                n += 1;
                Loc::Env(n - 1)
            } else if let Some(i) = params
                .iter()
                .rposition(|p| p == name)
                .filter(|_| *kind == VarKind::Param || is_func && *kind == VarKind::Func)
            {
                Loc::Reg(i as u16)
            } else {
                Loc::Reg(self.tmp()?)
            });
        }
        let env = n > 0;
        if env {
            self.emit(I::PushEnv { n, empty: !is_func });
            if !is_func {
                self.f().envs += 1;
            }
        }
        for (i, (_, kind, _, early)) in info.iter().enumerate() {
            match locs[i] {
                Loc::Reg(r) => {
                    if kind.lexical() {
                        if *early {
                            self.lit(Value::EMPTY, r);
                        } else if !is_func { /* `let x;` stores undefined itself */
                        }
                    } else if !is_func && *kind == VarKind::Special {
                        self.undef(r);
                    }
                }
                Loc::Env(x) => {
                    if is_func && kind.lexical() {
                        let t = self.tmp()?;
                        self.lit(Value::EMPTY, t);
                        self.emit(I::SetEnv { s: t, up: 0, i: x });
                        self.free(t);
                    }
                }
                Loc::Global => {}
            }
        }
        self.f().scopes.push(CScope { id, env, locs });
        if global {
            for (n, k, ..) in info {
                if k.lexical() {
                    let t = self.tmp()?;
                    self.lit(Value::EMPTY, t);
                    let k = self.kname(n);
                    self.emit(I::InitGlobal { s: t, k });
                    self.free(t);
                }
            }
        }
        if !is_func || !global {
            self.hoist(id)?;
        }
        Ok(())
    }
    /// Instantiates the scope's function declarations.
    fn hoist(&mut self, id: ScopeId) -> R<()> {
        let funcs = std::mem::take(&mut self.scopes[id].funcs);
        for (i, (n, f)) in funcs.iter().enumerate() {
            if funcs[i + 1..].iter().any(|g| g.0 == *n) {
                continue;
            }
            let m = self.mark();
            let t = self.tmp()?;
            self.closure(f, t)?;
            self.init_var(*n, t)?;
            self.free(m);
        }
        Ok(())
    }
    fn exit(&mut self) {
        let s = self.f().scopes.pop().unwrap();
        if s.env {
            self.emit(I::PopEnv { n: 1 });
            self.f().envs -= 1;
        }
    }
    fn resolve(&self, name: Atom, pos: u32) -> Found {
        let mut up = 0;
        let mut dynamic = vec![];
        for (fi, f) in self.fs.iter().enumerate().rev() {
            let own = fi == self.fs.len() - 1;
            for cs in f.scopes.iter().rev() {
                let sc = &self.scopes[cs.id];
                if let Some(i) =
                    sc.map.get(&name).filter(|i| cs.locs[**i] != Loc::Global || self.fs[0].kind != FnKind::Eval)
                {
                    let v = &sc.vars[*i];
                    // In a circle of modules, an import may be read before the module it
                    // comes from has run, wherever the reading code stands.
                    let tdz = v.kind == VarKind::Import
                        || v.kind.lexical() && (!own || pos < v.pos || sc.is_switch || v.pos == u32::MAX);
                    let res = match cs.locs[*i] {
                        Loc::Reg(r) => Res::Reg(r),
                        Loc::Env(x) => Res::Env(up, x),
                        Loc::Global => Res::Global,
                    };
                    return Found { res, kind: v.kind, tdz, own, free: false, dynamic };
                }
                if name != a::this_ && name != a::nt && name != a::func && !self.vm.is_private_name(name) {
                    if sc.with_var {
                        dynamic.push((up, 0, true));
                    } else if let Some(i) = sc.map.get(&a::evalvars) {
                        if let Loc::Env(x) = cs.locs[*i] {
                            dynamic.push((up, x, false));
                        }
                    }
                }
                if cs.env {
                    up += 1;
                }
            }
        }
        for s in &self.outer {
            if let Some((_, i, k)) = s.vars.iter().find(|v| v.0 == name) {
                return Found {
                    res: Res::Env(up, *i),
                    kind: *k,
                    tdz: k.lexical() || *k == VarKind::Import,
                    own: false,
                    free: false,
                    dynamic,
                };
            }
            if s.with {
                dynamic.push((up, 0, true));
            } else if let Some((_, i, _)) = s.vars.iter().find(|v| v.0 == a::evalvars) {
                if name != a::this_ && name != a::nt && name != a::func {
                    dynamic.push((up, *i, false));
                }
            }
            if s.env {
                up += 1;
            }
        }
        Found { res: Res::Global, kind: VarKind::Var, tdz: true, own: false, free: true, dynamic }
    }
    /// Register of a plain local that needs no checks.
    fn local(&self, e: &Expr) -> Option<u16> {
        let (n, p) = match e {
            Expr::Ident(n, p) => (*n, *p),
            Expr::This(p) => (a::this_, *p),
            Expr::Paren(e) => return self.local(e),
            _ => return None,
        };
        if n == a::this_ && self.derived_this() {
            return None;
        }
        let f = self.resolve(n, p);
        if let (Res::Reg(r), false, true) =
            (f.res, f.tdz || !self.fs.last().unwrap().ptdz.is_empty(), f.dynamic.is_empty())
        {
            Some(r)
        } else {
            None
        }
    }
    fn derived_this(&self) -> bool {
        let mut i = self.fs.len();
        while i > 0 {
            i -= 1;
            let f = &self.fs[i];
            if !f.arrow {
                return f.kind == FnKind::DerivedCtor || f.kind == FnKind::Eval;
            }
        }
        true
    }
    fn get_var(&mut self, n: Atom, pos: u32, d: u16, soft: bool) -> R<()> {
        let f = self.resolve(n, pos);
        if f.own && f.kind == VarKind::Param && self.f().ptdz.contains(&n) {
            self.lit(Value::EMPTY, d);
            let k = self.kname(n);
            self.emit(I::CkTdz { s: d, k });
            return Ok(());
        }
        let end = self.dyn_prefix(&f, n, |c, o| {
            let k = c.kname(n) as u16;
            c.emit(I::WithGet { d, o, k });
            Ok(())
        })?;
        self.get_found(&f, n, pos, d, soft)?;
        if let Some(e) = end {
            self.bind(e);
        }
        Ok(())
    }
    /// Reads a variable found by `resolve`, ignoring `with` objects and eval variables.
    fn get_found(&mut self, f: &Found, n: Atom, pos: u32, d: u16, soft: bool) -> R<()> {
        if n == a::undefined && matches!(f.res, Res::Global) && f.dynamic.is_empty() {
            self.undef(d);
            return Ok(());
        }
        match f.res {
            Res::Reg(r) => {
                if f.tdz {
                    let k = self.kname(n);
                    self.emit(I::CkTdz { s: r, k });
                }
                if r != d {
                    self.emit(I::Move { d, s: r });
                }
            }
            Res::Env(up, i) => {
                self.emit(if f.kind == VarKind::Import { I::GetImport { d, up, i } } else { I::GetEnv { d, up, i } });
                if f.tdz {
                    let k = self.kname(n);
                    self.emit(I::CkTdz { s: d, k });
                }
            }
            Res::Global => {
                let ic = self.ic(n, 2)?;
                self.line(pos);
                self.emit(I::GetGlobal { d, ic, soft });
            }
        }
        Ok(())
    }
    /// Emits run-time lookups in `with` objects and eval-introduced variables.
    fn dyn_prefix(&mut self, f: &Found, n: Atom, mut hit: impl FnMut(&mut Self, u16) -> R<()>) -> R<Option<Lb>> {
        if f.dynamic.is_empty() {
            return Ok(None);
        }
        let end = self.label();
        for (up, i, with) in f.dynamic.clone() {
            let m = self.mark();
            let o = self.tmps(2)?;
            let miss = self.label();
            self.emit(I::GetEnv { d: o, up, i });
            let k = self.kname(n) as u16;
            self.emit(if with { I::WithHas { d: o + 1, o, k } } else { I::WithHasEval { d: o + 1, o, k } });
            self.jump(miss, I::JF { s: o + 1, t: 0 });
            hit(self, o)?;
            self.jmp(end);
            self.bind(miss);
            self.free(m);
        }
        Ok(Some(end))
    }
    fn set_var(&mut self, n: Atom, pos: u32, s: u16) -> R<()> {
        let f = self.resolve(n, pos);
        let end = self.dyn_prefix(&f, n, |c, o| {
            let k = c.kname(n) as u16;
            c.emit(I::WithSet { o, v: s, k });
            Ok(())
        })?;
        self.set_found(&f, n, pos, s)?;
        if let Some(e) = end {
            self.bind(e);
        }
        Ok(())
    }
    fn set_found(&mut self, f: &Found, n: Atom, pos: u32, s: u16) -> R<()> {
        if f.kind == VarKind::FnName {
            if self.fs.last().unwrap().strict {
                let k = self.kname(n);
                self.emit(I::ThrowErr { kind: 1, k });
            }
        } else {
            let konst = f.kind.is_const();
            match f.res {
                Res::Reg(r) => {
                    if f.tdz {
                        let k = self.kname(n);
                        self.emit(I::CkTdz { s: r, k });
                    }
                    if !konst && r != s {
                        self.emit(I::Move { d: r, s });
                    }
                }
                Res::Env(up, i) => {
                    if f.tdz {
                        let t = self.tmp()?;
                        let k = self.kname(n);
                        self.emit(if f.kind == VarKind::Import {
                            I::GetImport { d: t, up, i }
                        } else {
                            I::GetEnv { d: t, up, i }
                        });
                        self.emit(I::CkTdz { s: t, k });
                        self.free(t);
                    }
                    if !konst {
                        self.emit(I::SetEnv { s, up, i });
                    }
                }
                Res::Global => {
                    let ic = self.ic(n, 3)?;
                    self.line(pos);
                    self.emit(I::SetGlobal { s, ic });
                }
            }
            if konst && !matches!(f.res, Res::Global) {
                let k = self.kname(n);
                self.line(pos);
                self.emit(I::ThrowErr { kind: 1, k });
            }
        }
        Ok(())
    }
    /// Initialises a declared binding (no TDZ or const checks).
    fn init_var(&mut self, n: Atom, s: u16) -> R<()> {
        if self.fs.len() == 1 && self.fs[0].kind == FnKind::Eval && !self.fs[0].strict {
            let cs = &self.fs[0].scopes;
            if let Some(c) = cs.last() {
                if cs.len() == 1 && self.scopes[c.id].map.get(&n).is_some_and(|i| c.locs[*i] == Loc::Global) {
                    return self.set_eval_var(n, s, true);
                }
            }
        }
        let f = self.resolve(n, u32::MAX);
        match f.res {
            Res::Reg(r) => {
                if r != s {
                    self.emit(I::Move { d: r, s });
                }
            }
            Res::Env(up, i) => {
                self.emit(I::SetEnv { s, up, i });
            }
            Res::Global => {
                if f.kind.lexical() {
                    let k = self.kname(n);
                    self.emit(I::InitGlobal { s, k });
                    if f.kind == VarKind::Const {
                        self.emit(I::SealGlobal { k });
                    }
                } else if self.fs[0].kind == FnKind::Eval {
                    return self.set_eval_var(n, s, true);
                } else if f.kind == VarKind::Func && self.fs.len() == 1 {
                    let k = self.kname(n);
                    self.emit(I::FnGlobal { s, k });
                } else {
                    let ic = self.ic(n, 3)?;
                    self.emit(I::SetGlobal { s, ic });
                }
            }
        }
        Ok(())
    }
    /// `var`/function in sloppy eval: existing outer binding, or a new dynamic one.
    fn set_eval_var(&mut self, n: Atom, s: u16, func: bool) -> R<()> {
        let mut up = self.fs.last().unwrap().scopes.iter().filter(|s| s.env).count() as u16;
        for o in &self.outer {
            if let Some((_, i, k)) = o.vars.iter().find(|v| v.0 == n) {
                if !matches!(k, VarKind::Catch | VarKind::FnName) {
                    let i = *i;
                    self.emit(I::SetEnv { s, up, i });
                    return Ok(());
                }
            }
            if o.is_func {
                if let Some((_, i, _)) = o.vars.iter().find(|v| v.0 == a::evalvars) {
                    let i = *i;
                    let t = self.tmps(2)?;
                    self.emit(I::EvalVarObj { d: t, up, i });
                    self.key(n, t + 1);
                    self.emit(I::DefElem { o: t, k: t + 1, v: s });
                    self.free(t);
                    return Ok(());
                }
                break;
            }
            if o.env {
                up += 1;
            }
        }
        if func {
            let k = self.kname(n);
            self.emit(I::FnGlobal { s, k });
        } else {
            let ic = self.ic(n, 3)?;
            self.emit(I::SetGlobal { s, ic });
        }
        Ok(())
    }
    /// Whether a `var` of sloppy eval code ends up on the global object.
    fn eval_var_global(&self, n: Atom) -> bool {
        for o in &self.outer {
            if o.vars.iter().any(|v| v.0 == n && !matches!(v.2, VarKind::Catch | VarKind::FnName))
                || o.is_func && o.vars.iter().any(|v| v.0 == a::evalvars)
            {
                return false;
            }
        }
        true
    }
    /// Creates an undefined binding for `var n` in sloppy eval unless one exists.
    fn decl_eval_var(&mut self, n: Atom) -> R<()> {
        let mut up = self.fs.last().unwrap().scopes.iter().filter(|s| s.env).count() as u16;
        for o in &self.outer {
            if let Some((_, _, k)) = o.vars.iter().find(|v| v.0 == n) {
                if k.lexical() || o.params {
                    return Err(format!("Identifier '{}' has already been declared", self.vm.atom_str(n).to_rust()));
                }
                if !matches!(k, VarKind::Catch | VarKind::FnName) {
                    return Ok(());
                }
            }
            if o.is_func {
                if let Some((_, i, _)) = o.vars.iter().find(|v| v.0 == a::evalvars) {
                    let i = *i;
                    let t = self.tmps(3)?;
                    let skip = self.label();
                    self.emit(I::EvalVarObj { d: t, up, i });
                    let k = self.kname(n) as u16;
                    self.emit(I::WithHasEval { d: t + 1, o: t, k });
                    self.jump(skip, I::JT { s: t + 1, t: 0 });
                    self.key(n, t + 1);
                    self.undef(t + 2);
                    self.emit(I::DefElem { o: t, k: t + 1, v: t + 2 });
                    self.bind(skip);
                    self.free(t);
                    return Ok(());
                }
                break;
            }
            if o.env {
                up += 1;
            }
        }
        let k = self.kname(n);
        self.emit(I::DeclGlobal { k });
        Ok(())
    }

    // ---- functions ----
    fn closure(&mut self, f: &Rc<Func>, d: u16) -> R<()> {
        let parent = self.scopes[f.scope].parent;
        let named = parent.filter(|p| {
            let s = &self.scopes[*p];
            s.vars.len() == 1 && s.vars[0].kind == VarKind::FnName && !s.is_func
        });
        if let Some(p) = named {
            self.enter(p)?;
        }
        let c = self.func(f)?;
        let fs = self.f();
        fs.children.push(c);
        let i = fs.children.len() as u32 - 1;
        self.emit(I::Closure { d, i });
        if let Some(p) = named {
            let n = self.scopes[p].vars[0].name;
            self.init_var(n, d)?;
            self.exit();
        }
        Ok(())
    }
    fn func(&mut self, f: &Func) -> R<Gc<Code>> {
        self.fs.push(Fs {
            code: vec![],
            consts: vec![],
            cmap: HashMap::new(),
            ic_keys: vec![],
            ic_seen: HashMap::new(),
            children: vec![],
            handlers: vec![],
            lines: vec![],
            labels: vec![],
            evals: vec![],
            next: 0,
            max: 0,
            scopes: vec![],
            ctl: vec![],
            envs: 0,
            compl: None,
            kind: f.kind,
            arrow: f.arrow,
            is_async: f.is_async,
            is_gen: f.is_gen,
            strict: f.strict,
            ptdz: vec![],
            params: false,
            fins: vec![],
            using: vec![],
            tries: 0,
        });
        let np = f.params.len() as u16;
        self.tmps(np)?;
        let names: Vec<Atom> =
            f.params.iter().map(|p| if let Pat::Ident(n, _) = p.pat { n } else { PropKey::NONE }).collect();
        let rest = if f.rest.is_some() { Some(self.tmp()?) } else { None };
        if let Some(d) = rest {
            self.emit(I::RestArgs { d });
        }
        let has_args = self.scopes[f.scope]
            .map
            .get(&a::arguments)
            .is_some_and(|i| self.scopes[f.scope].vars[*i].kind == VarKind::Special);
        let args = if has_args {
            let d = self.tmp()?;
            self.emit(I::Arguments { d });
            Some(d)
        } else {
            None
        };
        if f.is_async && !f.is_gen && f.kind != FnKind::Module {
            self.emit(I::AsyncStart);
        }
        if matches!(f.kind, FnKind::Program | FnKind::Eval) {
            let r = self.tmp()?;
            self.f().compl = Some(r);
        }
        // Specials first: functions hoisted by `enter` may capture them.
        let sc = f.scope;
        let funcs = std::mem::take(&mut self.scopes[sc].funcs);
        if f.kind == FnKind::Program || f.kind == FnKind::Eval && !f.strict {
            // Nothing is declared unless everything can be.
            let v: Vec<(Atom, VarKind)> = self.scopes[sc].vars.iter().map(|v| (v.name, v.kind)).collect();
            for kind in [0, 3, 1, 2] {
                for (n, k) in &v {
                    let global = f.kind == FnKind::Program || self.eval_var_global(*n);
                    let is = match k {
                        VarKind::Func => 1,
                        VarKind::Var => 2,
                        k if k.lexical() && f.kind == FnKind::Program => 0,
                        _ => continue,
                    };
                    if (is == kind || kind == 3 && is > 0) && global {
                        let k = self.kname(*n);
                        self.emit(I::CkGlobal { kind, k });
                    }
                }
            }
        }
        self.enter_fn(sc, &names)?;
        for (n, i) in [(a::this_, 0), (a::func, 1), (a::nt, 2)] {
            let Some(vi) = self.scopes[sc].map.get(&n).copied() else { continue };
            let loc = self.fs.last().unwrap().scopes[0].locs[vi];
            let t = if let Loc::Reg(r) = loc { r } else { self.tmp()? };
            self.emit(match i {
                0 if f.kind == FnKind::DerivedCtor => I::LoadV { d: t, v: 4 },
                0 => I::LoadThis { d: t },
                1 => I::LoadFn { d: t },
                _ => I::LoadNt { d: t },
            });
            if let Loc::Env(x) = loc {
                self.emit(I::SetEnv { s: t, up: 0, i: x });
                self.free(t);
            }
        }
        if let Some(s) = args {
            self.init_var(a::arguments, s)?;
        }
        if f.kind == FnKind::Ctor {
            let m = self.mark();
            let t = self.tmps(2)?;
            self.emit(I::LoadThis { d: t });
            self.emit(I::LoadFn { d: t + 1 });
            self.emit(I::InitFields { this: t, f: t + 1 });
            self.free(m);
        }
        self.f().params = true;
        for (i, p) in f.params.iter().enumerate() {
            let r = i as u16;
            if let Some(d) = &p.def {
                self.f().ptdz = names[i..].to_vec();
                self.default(r, d)?;
                self.f().ptdz.clear();
            }
            match &p.pat {
                Pat::Ident(n, _) => {
                    if f.params[i + 1..].iter().all(|q| !matches!(q.pat, Pat::Ident(m, _) if m == *n)) {
                        self.init_var(*n, r)?
                    }
                }
                q => self.bind_pat(q, r, true)?,
            }
        }
        if let (Some(p), Some(r)) = (&f.rest, rest) {
            self.bind_pat(p, r, true)?;
        }
        self.f().params = false;
        if self.scopes[sc].mapped {
            for (i, n) in names.iter().enumerate() {
                if names[i + 1..].contains(n) {
                    continue;
                }
                if let Loc::Env(x) = self.fs.last().unwrap().scopes[0].locs[self.scopes[sc].map[n]] {
                    self.emit(I::MapArg { a: args.unwrap(), i: i as u16, x });
                }
            }
        }
        self.scopes[sc].funcs = funcs;
        let mut sc = sc;
        if let Some(b) = f.body_scope {
            // Variables of the body start with the values of the parameters they hide.
            let mut same = vec![];
            for v in &self.scopes[b].vars {
                if v.kind == VarKind::Var && self.scopes[sc].map.contains_key(&v.name) {
                    same.push(v.name);
                }
            }
            let t = self.tmps(same.len() as u16)?;
            for (i, n) in same.iter().enumerate() {
                self.get_var(*n, u32::MAX, t + i as u16, false)?;
            }
            sc = b;
            let funcs = std::mem::take(&mut self.scopes[sc].funcs);
            self.enter_fn(sc, &[])?;
            for (i, n) in same.iter().enumerate() {
                self.init_var(*n, t + i as u16)?;
            }
            self.scopes[sc].funcs = funcs;
        }
        if f.kind == FnKind::Program {
            self.global_decls(sc)?;
        }
        if f.kind == FnKind::Eval && !f.strict {
            let v: Vec<Atom> = self.scopes[sc]
                .vars
                .iter()
                .filter(|v| matches!(v.kind, VarKind::Var | VarKind::Func))
                .map(|v| v.name)
                .collect();
            for n in v {
                if !matches!(self.scopes[sc].vars[self.scopes[sc].map[&n]].kind, VarKind::Func)
                    || !self.eval_var_global(n)
                {
                    self.decl_eval_var(n)?;
                }
            }
        }
        self.hoist(sc)?;
        if f.is_gen || f.kind == FnKind::Module {
            self.emit(I::GenStart);
        }
        if f.kind == FnKind::Module && f.is_async {
            self.emit(I::AsyncStart);
        }
        self.with_using(sc, |c| {
            for s in &f.body {
                c.stmt(s)?;
            }
            Ok(())
        })?;
        if let Some(s) = self.fs.last().unwrap().compl {
            self.emit(I::Ret { s });
        } else {
            self.ret(None)?;
        }
        let mut fs = self.fs.pop().unwrap();
        for l in &fs.labels {
            for u in &l.uses {
                let to = l.at.expect("unbound label");
                match &mut fs.code[*u] {
                    I::J { t }
                    | I::JT { t, .. }
                    | I::JF { t, .. }
                    | I::JNullish { t, .. }
                    | I::JNotNullish { t, .. }
                    | I::JUndef { t, .. }
                    | I::JNotUndef { t, .. } => *t = to,
                    _ => unreachable!(),
                }
            }
        }
        fs.handlers.sort_by_key(|h| (h.end - h.start, h.start));
        // Copied out of the memory that goes away with the syntax tree.
        let _keep = crate::alloc::brief(false);
        let code = Code {
            run: std::ptr::null(),
            start: std::ptr::null(),
            room: 0,
            heat: -self.vm.hot,
            #[cfg(any(unix, windows))]
            hot: None,
            ins: fs.code[..].into(),
            consts: fs.consts[..].into(),
            ic_keys: fs.ic_keys[..].into(),
            ics: Box::new([]),
            children: fs.children[..].into(),
            handlers: fs.handlers[..].into(),
            lines: fs.lines[..].into(),
            evals: fs.evals,
            name: f.name,
            nparams: np,
            len: f.len,
            nregs: fs.max,
            strict: f.strict,
            arrow: f.arrow,
            is_async: f.is_async,
            is_gen: f.is_gen,
            kind: f.kind,
            uses_args: has_args || rest.is_some(),
            src: self.src.clone(),
            range: f.src,
        };
        Ok(self.vm.heap.alloc(code))
    }
    fn global_decls(&mut self, sc: ScopeId) -> R<()> {
        let v: Vec<(Atom, bool)> = self.scopes[sc]
            .vars
            .iter()
            .filter(|v| matches!(v.kind, VarKind::Var | VarKind::Func))
            .map(|v| (v.name, v.kind == VarKind::Func))
            .collect();
        for (n, func) in v {
            if !func {
                let k = self.kname(n);
                self.emit(I::DeclGlobal { k });
            }
        }
        Ok(())
    }
    /// Return sequence; `s` holds the value.
    fn ret(&mut self, s: Option<u16>) -> R<()> {
        let f = self.fs.last().unwrap();
        if f.kind == FnKind::DerivedCtor && !f.arrow {
            let m = self.mark();
            let t = self.tmps(2)?;
            match s {
                Some(s) => {
                    self.emit(I::Move { d: t, s });
                }
                None => self.undef(t),
            }
            // `this` may legitimately be uninitialised when an object is returned.
            let f = self.resolve(a::this_, 0);
            match f.res {
                Res::Reg(r) => {
                    self.emit(I::Move { d: t + 1, s: r });
                }
                Res::Env(up, i) => {
                    self.emit(I::GetEnv { d: t + 1, up, i });
                }
                _ => self.lit(Value::EMPTY, t + 1),
            }
            self.emit(I::RetCtor { s: t, this: t + 1 });
            self.free(m);
        } else {
            match s {
                Some(s) => {
                    self.emit(I::Ret { s });
                }
                None => {
                    self.emit(I::RetUndef);
                }
            }
        }
        Ok(())
    }
    fn eval_scopes(&mut self, d: u16) {
        // Snapshot of the static chain for direct eval.
        let mut v = vec![];
        for (fi, f) in self.fs.iter().enumerate().rev() {
            for cs in f.scopes.iter().rev() {
                let sc = &self.scopes[cs.id];
                let vars = sc
                    .vars
                    .iter()
                    .zip(&cs.locs)
                    .filter_map(|(v, l)| if let Loc::Env(i) = l { Some((v.name, *i, v.kind)) } else { None })
                    .collect();
                v.push(OuterScope {
                    vars,
                    env: cs.env,
                    is_func: sc.is_func && cs.locs.iter().all(|l| *l != Loc::Global),
                    with: sc.with_var,
                    params: sc.is_func && f.params && fi == self.fs.len() - 1,
                });
            }
        }
        v.extend(self.outer.iter().cloned());
        let mut ctx = self.ectx.clone();
        ctx.privs = v.iter().flat_map(|s| s.vars.iter().map(|x| x.0)).filter(|n| self.vm.is_private_name(*n)).collect();
        ctx.strict = self.fs.last().unwrap().strict;
        if let Some(f) = self.fs.iter().rev().find(|f| !f.arrow) {
            if !matches!(f.kind, FnKind::Program | FnKind::Eval) {
                ctx.new_target = f.kind != FnKind::Module;
                ctx.super_prop = !matches!(f.kind, FnKind::Normal | FnKind::Module);
                ctx.super_call = f.kind == FnKind::DerivedCtor;
                ctx.class_field = f.kind == FnKind::Fields;
            }
        }
        let f = self.f();
        f.evals.push(EvalScopes { scopes: v, ctx });
        let k = f.evals.len() as u32 - 1;
        let _ = d;
        self.emit(I::EvalScope { k });
    }

    /// The functions that walk the tree call themselves for each level of it.
    fn check_depth(&self) -> R<()> {
        if self.vm.deep() {
            return Err("Too much nesting".into());
        }
        Ok(())
    }

    // ---- statements ----
    fn stmt(&mut self, s: &Stmt) -> R<()> {
        let m = self.mark();
        self.stmt_labels(s, vec![])?;
        self.free(m);
        Ok(())
    }
    fn block(&mut self, id: ScopeId, v: &[Stmt]) -> R<()> {
        let m = self.mark();
        self.enter(id)?;
        self.with_using(id, |c| {
            for s in v {
                c.stmt(s)?;
            }
            Ok(())
        })?;
        self.exit();
        self.free(m);
        Ok(())
    }
    fn stmt_labels(&mut self, s: &Stmt, names: Vec<Atom>) -> R<()> {
        self.check_depth()?;
        if !matches!(
            s,
            Stmt::Expr(_)
                | Stmt::Var(..)
                | Stmt::Using(..)
                | Stmt::FuncHoist(_)
                | Stmt::Empty
                | Stmt::Block(..)
                | Stmt::Break(..)
                | Stmt::Continue(..)
                | Stmt::Class(_)
        ) {
            if let Some(c) = self.f().compl {
                self.undef(c);
            }
        }
        match s {
            Stmt::Expr(e) => {
                if let Some(c) = self.fs.last().unwrap().compl {
                    self.ex(e, c)?;
                } else {
                    self.effect(e)?;
                }
            }
            Stmt::Var(kind, v) => {
                for (p, init) in v {
                    let m = self.mark();
                    match (p, init) {
                        (Pat::Ident(n, pos), Some(e)) => {
                            let f = self.resolve(*n, u32::MAX);
                            if let (Res::Reg(r), true, false) = (
                                &f.res,
                                f.dynamic.is_empty(),
                                kind.lexical() && self.early(*n) || *kind == VarKind::Var && !simple(e),
                            ) {
                                let r = *r;
                                self.ex(e, r)?;
                            } else if *kind == VarKind::Var && !self.resolve(*n, *pos).dynamic.is_empty() {
                                let r = self.reference(&Expr::Ident(*n, *pos))?;
                                let t = self.any(e)?;
                                self.put(&r, t)?;
                            } else {
                                let t = self.any(e)?;
                                if *kind == VarKind::Var {
                                    self.set_var(*n, *pos, t)?;
                                } else {
                                    self.init_var(*n, t)?;
                                }
                            }
                        }
                        (Pat::Ident(n, _), None) => {
                            if kind.lexical() {
                                let t = self.tmp()?;
                                self.undef(t);
                                self.init_var(*n, t)?;
                            }
                        }
                        (p, Some(e)) => {
                            let t = self.any(e)?;
                            self.bind_pat(p, t, *kind != VarKind::Var)?;
                        }
                        _ => {}
                    }
                    self.free(m);
                }
            }
            Stmt::Using(is_await, v) => {
                for (p, init) in v {
                    let (Pat::Ident(n, _), Some(e)) = (p, init) else { unreachable!() };
                    let m = self.mark();
                    let t = self.any(e)?;
                    self.use_var(*n, t, *is_await)?;
                    self.free(m);
                }
            }
            Stmt::FuncHoist(n) => {
                let t = self.tmp()?;
                self.get_var(*n, u32::MAX, t, false)?;
                // Write to the enclosing function's variable, skipping the block binding.
                let fi = self.fs.len() - 1;
                let mut up = 0;
                for cs in self.fs[fi].scopes.iter().rev() {
                    let sc = &self.scopes[cs.id];
                    if sc.is_func {
                        if let Some(i) = sc.map.get(n) {
                            let l = cs.locs[*i];
                            match l {
                                Loc::Reg(r) => {
                                    self.emit(I::Move { d: r, s: t });
                                }
                                Loc::Env(i) => {
                                    self.emit(I::SetEnv { s: t, up, i });
                                }
                                Loc::Global => {
                                    if self.fs[0].kind == FnKind::Eval && fi == 0 {
                                        self.set_eval_var(*n, t, false)?;
                                    } else {
                                        let ic = self.ic(*n, 3)?;
                                        self.emit(I::SetGlobal { s: t, ic });
                                    }
                                }
                            }
                        }
                        break;
                    }
                    if cs.env {
                        up += 1;
                    }
                }
            }
            Stmt::Class(c) => {
                let t = self.tmp()?;
                self.class(c, t, None)?;
                self.init_var(c.name.unwrap(), t)?;
            }
            Stmt::ExportDefault(e) => {
                let t = self.any(e)?;
                self.init_var(a::default, t)?;
            }
            Stmt::Return(Some(e)) if self.can_tail() => self.tail(e)?,
            Stmt::Return(e) => {
                let r = match e {
                    Some(e) => {
                        let r = self.any(e)?;
                        if self.fs.last().unwrap().is_gen && self.fs.last().unwrap().is_async {
                            let d = self.tmp()?;
                            self.emit(I::Await { d, s: r });
                            d
                        } else {
                            r
                        }
                    }
                    None => {
                        let t = self.tmp()?;
                        self.undef(t);
                        t
                    }
                };
                self.exit_to(Exit::Return, 0, Some(r))?;
            }
            Stmt::If(c, t, e) => {
                let (els, end) = (self.label(), self.label());
                self.cond(c, false, els)?;
                self.stmt(t)?;
                if let Some(e) = e {
                    self.jmp(end);
                    self.bind(els);
                    self.stmt(e)?;
                } else {
                    self.bind(els);
                }
                self.bind(end);
            }
            Stmt::While(c, b) => {
                let (top, cont, brk) = (self.label(), self.label(), self.label());
                let inf = matches!(c, Expr::Lit(v) if v.truthy());
                if !inf {
                    self.jmp(cont);
                }
                self.bind(top);
                self.push_loop(brk, cont, names);
                self.stmt(b)?;
                self.f().ctl.pop();
                self.bind(cont);
                if inf {
                    self.jmp(top);
                } else {
                    self.cond(c, true, top)?;
                }
                self.bind(brk);
            }
            Stmt::DoWhile(b, c) => {
                let (top, cont, brk) = (self.label(), self.label(), self.label());
                self.bind(top);
                self.push_loop(brk, cont, names);
                self.stmt(b)?;
                self.f().ctl.pop();
                self.bind(cont);
                self.cond(c, true, top)?;
                self.bind(brk);
            }
            Stmt::For(sc, init, test, up, b) => {
                self.enter(*sc)?;
                self.with_using(*sc, |c| {
                    if let Some(i) = init {
                        c.stmt_in_scope(i)?;
                    }
                    let env = c.fs.last().unwrap().scopes.last().unwrap().env;
                    let (top, cont, brk, check) = (c.label(), c.label(), c.label(), c.label());
                    if env {
                        c.emit(I::CloneEnv);
                    }
                    if test.is_some() {
                        c.jmp(check);
                    }
                    c.bind(top);
                    c.push_loop(brk, cont, names);
                    c.stmt(b)?;
                    c.f().ctl.pop();
                    c.bind(cont);
                    if env {
                        c.emit(I::CloneEnv);
                    }
                    if let Some(u) = up {
                        let m = c.mark();
                        c.effect(u)?;
                        c.free(m);
                    }
                    c.bind(check);
                    match test {
                        Some(t) => c.cond(t, true, top)?,
                        None => c.jmp(top),
                    }
                    c.bind(brk);
                    Ok(())
                })?;
                self.exit();
            }
            Stmt::ForIn(h) => {
                let m = self.mark();
                if let (Some(i), Pat::Ident(n, p)) = (&h.init, &h.left) {
                    let t = self.any(i)?;
                    self.set_var(*n, *p, t)?;
                    self.free(m);
                }
                let it = self.tmps(2)?;
                self.head_expr(h, it)?;
                self.emit(I::ForInPrep { d: it, s: it });
                let (top, brk) = (self.label(), self.label());
                self.bind(top);
                self.emit(I::ForInNext { d: it + 1, it });
                self.jmp(brk);
                self.push_loop(brk, top, names);
                self.enter(h.scope)?;
                self.for_target(h, it + 1)?;
                self.stmt(&h.body)?;
                self.exit();
                self.f().ctl.pop();
                self.jmp(top);
                self.bind(brk);
            }
            Stmt::ForOf(h, is_async) => self.for_of(h, *is_async, names)?,
            Stmt::Break(l) => self.brk(*l, true)?,
            Stmt::Continue(l) => self.brk(*l, false)?,
            Stmt::Throw(e, pos) => {
                let s = self.any(e)?;
                self.line(*pos);
                self.emit(I::Throw { s });
            }
            Stmt::Try(b, h, f) => self.try_stmt(b, h, f)?,
            Stmt::Switch(d, sc, cases) => {
                let v = self.tmp()?;
                self.ex(d, v)?;
                self.enter(*sc)?;
                let brk = self.label();
                let ls: Vec<Lb> = cases.iter().map(|_| self.label()).collect();
                for (i, (c, _)) in cases.iter().enumerate() {
                    if let Some(c) = c {
                        let m = self.mark();
                        if let Expr::Lit(k) = c {
                            if k.is_int() && k.as_int() as i16 as i32 == k.as_int() {
                                self.emit(I::IfSEqI { a: v, i: k.as_int() as i16, want: true });
                                self.jmp(ls[i]);
                                continue;
                            }
                        }
                        let r = self.any(c)?;
                        self.emit(I::IfSEq { a: v, b: r, want: true });
                        self.jmp(ls[i]);
                        self.free(m);
                    }
                }
                match cases.iter().position(|c| c.0.is_none()) {
                    Some(i) => self.jmp(ls[i]),
                    None => self.jmp(brk),
                }
                let envs = self.fs.last().unwrap().envs;
                self.f().ctl.push(Ctl::Loop { brk, cont: None, names, envs, is_loop: false });
                for (i, (_, b)) in cases.iter().enumerate() {
                    self.bind(ls[i]);
                    for s in b {
                        self.stmt(s)?;
                    }
                }
                self.f().ctl.pop();
                self.bind(brk);
                self.exit();
            }
            Stmt::Labeled(n, b) => {
                let mut names = names;
                names.push(*n);
                if matches!(
                    **b,
                    Stmt::Labeled(..)
                        | Stmt::For(..)
                        | Stmt::ForIn(..)
                        | Stmt::ForOf(..)
                        | Stmt::While(..)
                        | Stmt::DoWhile(..)
                ) {
                    self.stmt_labels(b, names)?;
                } else {
                    let brk = self.label();
                    let envs = self.fs.last().unwrap().envs;
                    self.f().ctl.push(Ctl::Loop { brk, cont: None, names, envs, is_loop: false });
                    self.stmt(b)?;
                    self.f().ctl.pop();
                    self.bind(brk);
                }
            }
            Stmt::Block(id, v) => self.block(*id, v)?,
            Stmt::With(o, sc, b) => {
                let t = self.any(o)?;
                let d = self.tmp()?;
                self.emit(I::ToObj { d, s: t });
                self.enter(*sc)?;
                self.emit(I::SetEnv { s: d, up: 0, i: 0 });
                self.stmt(b)?;
                self.exit();
            }
            Stmt::Empty => {}
        }
        Ok(())
    }
    /// Whether a call returned from here may take over the frame.
    fn can_tail(&self) -> bool {
        let f = self.fs.last().unwrap();
        f.strict
            && !f.is_async
            && !f.is_gen
            && f.tries == 0
            && matches!(f.kind, FnKind::Normal | FnKind::Method | FnKind::Getter | FnKind::Setter)
            && f.ctl.iter().all(|c| matches!(c, Ctl::Loop { .. }))
    }
    /// Returns the value of `e`.
    fn tail(&mut self, e: &Expr) -> R<()> {
        let m = self.mark();
        match e {
            Expr::Paren(e) => self.tail(e)?,
            Expr::Cond(c, x, y) => {
                let els = self.label();
                self.cond(c, false, els)?;
                self.tail(x)?;
                self.bind(els);
                self.tail(y)?;
            }
            Expr::Logical(op, l, r) => {
                let end = self.label();
                let t = self.tmp()?;
                self.ex(l, t)?;
                self.short_circuit(*op, t, end);
                self.tail(r)?;
                self.bind(end);
                self.ret(Some(t))?;
            }
            Expr::Seq(v) => {
                let (last, v) = v.split_last().unwrap();
                for x in v {
                    self.effect(x)?;
                }
                self.tail(last)?;
            }
            Expr::Call(..) | Expr::Tagged(..) => {
                let t = self.tmp()?;
                self.ex(e, t)?;
                // The call is the last instruction, but for the scopes of an eval.
                let f = self.f();
                let n = f.code.len();
                let at = if matches!(f.code[n - 1], I::EvalScope { .. }) { n - 2 } else { n - 1 };
                if let I::Call { d, f: g, n } | I::CallEval { d, f: g, n } = f.code[at] {
                    f.code[at] = I::TailCall { d, f: g, n };
                }
                self.ret(Some(t))?;
            }
            e => {
                let r = self.any(e)?;
                self.ret(Some(r))?;
            }
        }
        self.free(m);
        Ok(())
    }
    /// Skips the right side of `&&`, `||` or `??` when the left one, in `s`, decides.
    fn short_circuit(&mut self, op: T, s: u16, end: Lb) {
        self.jump(
            end,
            match op {
                T::AndAnd => I::JF { s, t: 0 },
                T::OrOr => I::JT { s, t: 0 },
                _ => I::JNotNullish { s, t: 0 },
            },
        );
    }
    fn stmt_in_scope(&mut self, s: &Stmt) -> R<()> {
        if let (Stmt::Expr(e), Some(_)) = (s, self.fs.last().unwrap().compl) {
            let m = self.mark();
            self.effect(e)?;
            self.free(m);
            Ok(())
        } else {
            self.stmt(s)
        }
    }
    fn early(&self, n: Atom) -> bool {
        for cs in self.fs.last().unwrap().scopes.iter().rev() {
            let sc = &self.scopes[cs.id];
            if let Some(i) = sc.map.get(&n) {
                return sc.vars[*i].early;
            }
        }
        false
    }
    fn push_loop(&mut self, brk: Lb, cont: Lb, names: Vec<Atom>) {
        let envs = self.fs.last().unwrap().envs;
        self.f().ctl.push(Ctl::Loop { brk, cont: Some(cont), names, envs, is_loop: true });
    }
    /// Evaluates the for-in/of subject with the loop variables in TDZ.
    fn head_expr(&mut self, h: &ForHead, d: u16) -> R<()> {
        let lex =
            h.kind.is_some_and(|k| k.lexical()) && self.scopes[h.scope].vars.iter().any(|v| v.early || v.captured);
        if lex {
            let m = self.mark();
            let f = std::mem::take(&mut self.scopes[h.scope].funcs);
            self.enter(h.scope)?;
            self.ex(&h.right, d)?;
            self.exit();
            self.scopes[h.scope].funcs = f;
            self.free(m);
            Ok(())
        } else {
            self.ex(&h.right, d)
        }
    }
    fn for_target(&mut self, h: &ForHead, v: u16) -> R<()> {
        match h.kind {
            Some(k) => self.bind_pat(&h.left, v, k != VarKind::Var),
            None => self.assign_pat(&h.left, v),
        }
    }
    fn for_of(&mut self, h: &ForHead, is_async: bool, names: Vec<Atom>) -> R<()> {
        // it: iterator record (3), then completion kind/value for the handler, env, element
        let c = self.tmps(2)?;
        let env = self.tmp()?;
        let it = self.tmps(3)?;
        let v = self.tmp()?;
        self.head_expr(h, v)?;
        self.emit(I::SaveEnv { d: env });
        self.emit(I::GetIter { it, s: v, is_async });
        let (top, brk, done) = (self.label(), self.label(), self.label());
        self.bind(top);
        let start = self.fs.last().unwrap().code.len() as u32;
        if is_async {
            self.emit(I::IterCall { d: v, it });
            self.emit(I::Await { d: v, s: v });
            self.emit(I::IterUnwrap { d: v, s: v, it });
        } else {
            self.emit(I::IterNext { d: v, it });
        }
        self.jmp(done);
        let envs = self.fs.last().unwrap().envs;
        self.f().ctl.push(Ctl::Loop { brk, cont: Some(top), names, envs, is_loop: true });
        self.f().ctl.push(Ctl::Iter { it, is_async, envs });
        self.enter(h.scope)?;
        self.with_using(h.scope, |c| {
            match (h.using, &h.left) {
                (Some(is_await), Pat::Ident(n, _)) => c.use_var(*n, v, is_await)?,
                _ => c.for_target(h, v)?,
            }
            c.stmt(&h.body)
        })?;
        self.exit();
        self.f().ctl.pop();
        self.jmp(top);
        self.iter_handler(start, c, env, it, is_async)?;
        self.f().ctl.pop();
        self.bind(brk);
        self.bind(done);
        Ok(())
    }
    /// Exception/return handler closing an iterator. `c`: value, kind.
    fn iter_handler(&mut self, start: u32, c: u16, env: u16, it: u16, is_async: bool) -> R<()> {
        let f = self.f();
        let end = f.code.len() as u32;
        f.handlers.push(Handler { start, end, target: end, reg: c, env, fin: true });
        let thr = self.label();
        if self.fs.last().unwrap().is_gen || self.fs.last().unwrap().is_async {
            self.jump(thr, I::JF { s: c + 1, t: 0 });
            self.iter_close(it, is_async, false)?;
            self.exit_to(Exit::Return, 0, Some(c))?;
        }
        self.bind(thr);
        self.iter_close(it, is_async, true)?;
        self.emit(I::Throw { s: c });
        Ok(())
    }
    fn iter_close(&mut self, it: u16, is_async: bool, silent: bool) -> R<()> {
        if !is_async {
            self.emit(I::IterClose { it, silent });
            return Ok(());
        }
        let m = self.mark();
        let t = self.tmps(3)?;
        let skip = self.label();
        if silent {
            // Errors from return() are dropped in favour of the original one.
            self.emit(I::SaveEnv { d: t + 2 });
            let start = self.f().code.len() as u32;
            self.emit(I::IterReturn { d: t, it });
            self.jump(skip, I::JUndef { s: t, t: 0 });
            self.emit(I::Await { d: t, s: t });
            let f = self.f();
            let end = f.code.len() as u32;
            f.handlers.push(Handler { start, end, target: end, reg: t, env: t + 2, fin: false });
        } else {
            self.emit(I::IterReturn { d: t, it });
            self.jump(skip, I::JUndef { s: t, t: 0 });
            self.emit(I::Await { d: t, s: t });
            self.emit(I::IterCkObj { s: t });
        }
        self.bind(skip);
        self.free(m);
        Ok(())
    }
    fn brk(&mut self, l: Option<Atom>, is_brk: bool) -> R<()> {
        let f = self.fs.last().unwrap();
        for (i, c) in f.ctl.iter().enumerate().rev() {
            if let Ctl::Loop { brk, cont, names, envs, is_loop } = c {
                let hit = match l {
                    Some(l) => names.contains(&l),
                    None => *is_loop || is_brk && names_empty_switch(cont, names),
                };
                if hit {
                    let (lb, e) = (if is_brk { *brk } else { cont.unwrap() }, *envs);
                    let fins: Vec<_> = f.fins.iter().rev().filter(|x| i < x.2).map(|x| (x.0, x.1)).collect();
                    for (s, d) in fins {
                        self.emit(I::Move { d, s });
                    }
                    return self.exit_to(
                        Exit::Break(lb, e, i + if is_brk { 0 } else { 1 }),
                        i + if is_brk { 0 } else { 1 },
                        None,
                    );
                }
            }
        }
        Err("Illegal break".into())
    }
    /// Leaves control structures down to (excluding) index `to`, then exits.
    fn exit_to(&mut self, ex: Exit, to: usize, val: Option<u16>) -> R<()> {
        let n = self.fs.last().unwrap().ctl.len();
        let mut envs = self.fs.last().unwrap().envs;
        for i in (to..n).rev() {
            let (it, is_async, e) = match &self.fs.last().unwrap().ctl[i] {
                Ctl::Loop { .. } => continue,
                // `continue` targets the loop just outside its Iter entry: keep the iterator open.
                Ctl::Iter { it, is_async, envs } => {
                    if let Exit::Break(_, _, t) = &ex {
                        if *t == i
                            && matches!(self.fs.last().unwrap().ctl[i - 1], Ctl::Loop { cont: Some(c), .. } if matches!(ex, Exit::Break(l, ..) if l == c))
                        {
                            continue;
                        }
                    }
                    (*it, *is_async, *envs)
                }
                Ctl::Finally { envs: e, .. } => {
                    let e = *e;
                    if envs > e {
                        self.emit(I::PopEnv { n: envs - e });
                    }
                    let Ctl::Finally { reg, lb, exits, .. } = &mut self.f().ctl[i] else { unreachable!() };
                    let (reg, lb) = (*reg, *lb);
                    let code = match exits.iter().find(|x| x.1 == ex) {
                        Some(x) => x.0,
                        None => {
                            let c = exits.len() as i32 + 2;
                            let c = if ex == Exit::Return { 1 } else { c };
                            exits.push((c, ex.clone()));
                            c
                        }
                    };
                    if let Some(v) = val {
                        self.emit(I::Move { d: reg, s: v });
                    }
                    self.emit(I::LoadI { d: reg + 1, i: code });
                    self.jmp(lb);
                    return Ok(());
                }
            };
            if envs > e {
                self.emit(I::PopEnv { n: envs - e });
                envs = e;
            }
            // Closing marks the record done, so the loop's own handler will not close it twice.
            self.iter_close(it, is_async, false)?;
        }
        match ex {
            Exit::Return => self.ret(val),
            Exit::Break(lb, e, _) => {
                if envs > e {
                    self.emit(I::PopEnv { n: envs - e });
                }
                self.jmp(lb);
                Ok(())
            }
        }
    }
    fn try_stmt(&mut self, b: &Stmt, h: &Option<(ScopeId, Option<Pat>, B<Stmt>)>, fin: &Option<B<Stmt>>) -> R<()> {
        let reg = self.tmps(2)?;
        let env = self.tmp()?;
        self.emit(I::SaveEnv { d: env });
        let envs = self.fs.last().unwrap().envs;
        let fl = self.label();
        if fin.is_some() {
            self.f().ctl.push(Ctl::Finally { reg, lb: fl, exits: vec![], envs });
        }
        let start = self.f().code.len() as u32;
        self.f().tries += 1;
        self.stmt(b)?;
        self.f().tries -= 1;
        let mut stop = self.f().code.len() as u32;
        if let Some((sc, p, body)) = h {
            let after = self.label();
            self.jmp(after);
            let at = self.f().code.len() as u32;
            let er = self.tmps(2)?;
            self.f().handlers.push(Handler { start, end: stop, target: at, reg: er, env, fin: false });
            self.enter(*sc)?;
            if let Some(p) = p {
                self.bind_pat(p, er, true)?;
            }
            self.stmt(body)?;
            self.exit();
            self.bind(after);
            stop = self.f().code.len() as u32;
        }
        let Some(fin) = fin else { return Ok(()) };
        self.emit(I::LoadI { d: reg + 1, i: -1 });
        self.jmp(fl);
        let at = self.f().code.len() as u32;
        self.f().handlers.push(Handler { start, end: stop, target: at, reg, env, fin: true });
        // The unwinder sets reg+1 to 0 for throw and 1 for generator return.
        self.bind(fl);
        let Some(Ctl::Finally { exits, .. }) = self.f().ctl.pop() else { unreachable!() };
        let compl = self.f().compl;
        if let Some(outer) = compl {
            let t = self.tmp()?;
            self.undef(t);
            let depth = self.f().ctl.len();
            self.f().fins.push((t, outer, depth));
            self.f().compl = Some(t);
            self.stmt(fin)?;
            self.f().fins.pop();
            self.f().compl = compl;
        } else {
            self.stmt(fin)?;
        }
        self.leave(reg, exits)
    }
    /// Goes on with what a `finally` block or the disposal of resources interrupted.
    fn leave(&mut self, reg: u16, mut exits: Vec<(i32, Exit)>) -> R<()> {
        let end = self.label();
        self.emit(I::IfSEqI { a: reg + 1, i: -1, want: true });
        self.jmp(end);
        let f = self.fs.last().unwrap();
        if (f.is_gen || f.is_async) && !exits.iter().any(|e| e.0 == 1) {
            exits.push((1, Exit::Return));
        }
        for (c, e) in exits {
            let next = self.label();
            self.emit(I::IfSEqI { a: reg + 1, i: c as i16, want: false });
            self.jmp(next);
            let to = if let Exit::Break(_, _, t) = &e { *t } else { 0 };
            self.exit_to(e, to, Some(reg))?;
            self.bind(next);
        }
        self.emit(I::Throw { s: reg });
        self.bind(end);
        Ok(())
    }

    /// Initialises a variable declared with `using`.
    fn use_var(&mut self, n: Atom, v: u16, is_await: bool) -> R<()> {
        let ds = *self.f().using.last().unwrap();
        self.emit(I::AddUsing { ds, v, hint: is_await as u16 });
        self.init_var(n, v)
    }
    /// Compiles the code of scope `id`, disposing of its resources at the end.
    fn with_using(&mut self, id: ScopeId, body: impl FnOnce(&mut Self) -> R<()>) -> R<()> {
        let using = self.scopes[id].using;
        if using == 0 {
            return body(self);
        }
        let ds = self.tmps(7)?;
        let (reg, env, t) = (ds + 1, ds + 3, ds + 4);
        self.emit(I::NewArr { d: ds, n: 0 });
        self.emit(I::SaveEnv { d: env });
        let envs = self.fs.last().unwrap().envs;
        let fl = self.label();
        self.f().ctl.push(Ctl::Finally { reg, lb: fl, exits: vec![], envs });
        self.f().using.push(ds);
        let start = self.f().code.len() as u32;
        body(self)?;
        self.f().using.pop();
        let end = self.f().code.len() as u32;
        self.emit(I::LoadI { d: reg + 1, i: -1 });
        self.jmp(fl);
        let target = self.f().code.len() as u32;
        self.f().handlers.push(Handler { start, end, target, reg, env, fin: true });
        self.bind(fl);
        let Some(Ctl::Finally { exits, .. }) = self.f().ctl.pop() else { unreachable!() };
        self.emit(I::LoadI { d: t + 2, i: 0 });
        let top = self.label();
        self.bind(top);
        self.emit(I::Dispose { ds, reg, t });
        if using & 2 != 0 {
            let done = self.label();
            self.jump(done, I::JF { s: t + 1, t: 0 });
            let start = self.f().code.len() as u32;
            self.emit(I::Await { d: t, s: t });
            self.jmp(top);
            let end = self.f().code.len() as u32;
            self.f().handlers.push(Handler { start, end, target: end, reg: t, env, fin: false });
            self.emit(I::Suppress { reg, s: t });
            self.jmp(top);
            self.bind(done);
        }
        self.leave(reg, exits)
    }

    // ---- patterns ----
    fn default(&mut self, r: u16, d: &Expr) -> R<()> {
        let l = self.label();
        self.jump(l, I::JNotUndef { s: r, t: 0 });
        self.ex(d, r)?;
        self.bind(l);
        Ok(())
    }
    fn bind_pat(&mut self, p: &Pat, v: u16, init: bool) -> R<()> {
        self.pat(p, v, if init { 1 } else { 2 })
    }
    fn assign_pat(&mut self, p: &Pat, v: u16) -> R<()> {
        self.pat(p, v, 0)
    }
    /// mode 0: assignment, 1: initialise binding, 2: `var` binding
    fn pat(&mut self, p: &Pat, v: u16, mode: u8) -> R<()> {
        self.check_depth()?;
        let m = self.mark();
        match p {
            Pat::Ident(n, pos) => {
                if mode == 1 {
                    self.init_var(*n, v)?
                } else {
                    self.set_var(*n, *pos, v)?
                }
            }
            Pat::Expr(e) => {
                let r = self.reference(e)?;
                self.put(&r, v)?;
            }
            Pat::Object(props, rest) => {
                self.emit(I::CkObj { s: v });
                let ex = if rest.is_some() {
                    let x = self.tmp()?;
                    self.emit(I::NewArr { d: x, n: 0 });
                    x
                } else {
                    NOREG
                };
                for (n, el) in props {
                    let m = self.mark();
                    let t = self.tmp()?;
                    let k = match n {
                        PropName::Static(k) => {
                            if rest.is_some() {
                                self.key(*k, t);
                                self.emit(I::ArrPush { a: ex, v: t });
                            }
                            None
                        }
                        PropName::Computed(e) => {
                            let k = self.tmp()?;
                            self.ex(e, k)?;
                            self.emit(I::ToKey { d: k, a: k });
                            if rest.is_some() {
                                self.emit(I::ArrPush { a: ex, v: k });
                            }
                            Some(k)
                        }
                        _ => return Err("Unexpected private name in pattern".into()),
                    };
                    let target = self.target(&el.pat, mode)?;
                    match (n, k) {
                        (_, Some(k)) => {
                            self.emit(I::GetElem { d: t, o: v, k });
                        }
                        (PropName::Static(k), _) => self.get_static(t, v, *k)?,
                        _ => {}
                    }
                    if let Some(d) = &el.def {
                        self.default(t, d)?;
                    }
                    match target {
                        Some(r) => self.put(&r, t)?,
                        None => self.pat(&el.pat, t, mode)?,
                    }
                    self.free(m);
                }
                if let Some(r) = rest {
                    let target = self.target(r, mode)?;
                    let t = self.tmp()?;
                    self.emit(I::NewObj { d: t });
                    self.emit(I::CopyProps { d: t, s: v, ex });
                    match target {
                        Some(x) => self.put(&x, t)?,
                        None => self.pat(r, t, mode)?,
                    }
                }
            }
            Pat::Array(els, rest) => {
                let c = self.tmps(2)?;
                let env = self.tmp()?;
                let it = self.tmps(3)?;
                self.emit(I::SaveEnv { d: env });
                self.emit(I::GetIter { it, s: v, is_async: false });
                let start = self.f().code.len() as u32;
                let envs = self.fs.last().unwrap().envs;
                self.f().ctl.push(Ctl::Iter { it, is_async: false, envs });
                for el in els {
                    let m = self.mark();
                    let target = if let Some(e) = el { self.target(&e.pat, mode)? } else { None };
                    let t = self.tmp()?;
                    let l = self.label();
                    self.emit(I::IterNext { d: t, it });
                    self.jmp(l);
                    self.bind(l);
                    if let Some(el) = el {
                        if let Some(d) = &el.def {
                            self.default(t, d)?;
                        }
                        match target {
                            Some(r) => self.put(&r, t)?,
                            None => self.pat(&el.pat, t, mode)?,
                        }
                    }
                    self.free(m);
                }
                if let Some(r) = rest {
                    let target = self.target(r, mode)?;
                    let t = self.tmp()?;
                    self.emit(I::IterRest { d: t, it });
                    match target {
                        Some(x) => self.put(&x, t)?,
                        None => self.pat(r, t, mode)?,
                    }
                }
                self.f().ctl.pop();
                let done = self.label();
                let end = self.f().code.len() as u32;
                self.emit(I::IterClose { it, silent: false });
                self.jmp(done);
                let f = self.f();
                let at = f.code.len() as u32;
                f.handlers.push(Handler { start, end, target: at, reg: c, env, fin: true });
                if self.fs.last().unwrap().is_gen {
                    let thr = self.label();
                    self.jump(thr, I::JF { s: c + 1, t: 0 });
                    self.emit(I::IterClose { it, silent: false });
                    self.exit_to(Exit::Return, 0, Some(c))?;
                    self.bind(thr);
                }
                self.emit(I::IterClose { it, silent: true });
                self.emit(I::Throw { s: c });
                self.bind(done);
            }
        }
        self.free(m);
        Ok(())
    }
    fn key(&mut self, k: PropKey, d: u16) {
        let v = self.vm.key_value(k);
        self.lit(v, d);
    }
    fn get_static(&mut self, d: u16, o: u16, k: PropKey) -> R<()> {
        if k == a::length {
            self.emit(I::GetLen { d, o });
        } else if k.is_index() {
            let t = self.tmp()?;
            self.key(k, t);
            self.emit(I::GetElem { d, o, k: t });
            self.free(t);
        } else {
            let ic = self.ic(k, 0)?;
            self.emit(I::GetField { d, o, ic });
        }
        Ok(())
    }

    // ---- references ----
    /// Target of a pattern element that must be evaluated before its value.
    fn target(&mut self, p: &Pat, mode: u8) -> R<Option<Ref>> {
        Ok(match p {
            Pat::Expr(e) => Some(self.reference(e)?),
            Pat::Ident(n, p) if mode != 1 && !self.resolve(*n, *p).dynamic.is_empty() => {
                Some(self.reference(&Expr::Ident(*n, *p))?)
            }
            _ => None,
        })
    }
    fn reference(&mut self, e: &Expr) -> R<Ref> {
        Ok(match e {
            Expr::Paren(e) => self.reference(e)?,
            Expr::Ident(n, p) => {
                let f = self.resolve(*n, *p);
                if f.dynamic.is_empty() {
                    return Ok(Ref::Var(*n, *p));
                }
                let base = self.tmp()?;
                let end = self.dyn_prefix(&f, *n, |c, o| {
                    c.emit(I::Move { d: base, s: o });
                    Ok(())
                })?;
                self.undef(base);
                self.bind(end.unwrap());
                Ref::Dyn(base, *n, *p)
            }
            Expr::Member(o, k, p) => {
                let o = self.stable(o)?;
                Ref::Field(o, *k, *p)
            }
            Expr::Index(o, k, p) => {
                let o = self.stable(o)?;
                if let Expr::Lit(v) = &**k {
                    if v.is_str() && array_index(v.as_str().view()).is_none() {
                        return Ok(Ref::Field(o, self.vm.key_of_str(v.as_str()), *p));
                    }
                }
                let k = self.stable(k)?;
                Ref::Elem(o, k, *p)
            }
            Expr::Priv(o, n, p) => {
                let o = self.stable(o)?;
                let k = self.tmp()?;
                self.get_var(*n, u32::MAX, k, false)?;
                Ref::Priv(o, k, *p)
            }
            Expr::SuperMember(k, p) => {
                let t = self.tmps(3)?;
                self.this(t, *p)?;
                self.get_var(a::func, 0, t + 1, false)?;
                self.key(*k, t + 2);
                Ref::Super(t, t + 1, t + 2)
            }
            Expr::SuperIndex(k, p) => {
                let t = self.tmps(3)?;
                self.this(t, *p)?;
                self.get_var(a::func, 0, t + 1, false)?;
                self.ex(k, t + 2)?;
                Ref::Super(t, t + 1, t + 2)
            }
            Expr::Call(..) => {
                let t = self.any(e)?;
                let _ = t;
                let k = self.konst(Value::UNDEF);
                self.emit(I::ThrowErr { kind: 2, k });
                Ref::Var(PropKey::NONE, 0)
            }
            _ => return Err("Invalid assignment target".into()),
        })
    }
    fn get(&mut self, r: &Ref, d: u16) -> R<()> {
        match r {
            Ref::Var(n, p) => self.get_var(*n, *p, d, false),
            Ref::Dyn(o, n, p) => {
                let (stat, end) = (self.label(), self.label());
                self.jump(stat, I::JUndef { s: *o, t: 0 });
                let k = self.kname(*n) as u16;
                self.emit(I::WithGet { d, o: *o, k });
                self.jmp(end);
                self.bind(stat);
                let f = self.resolve(*n, *p);
                self.get_found(&f, *n, *p, d, false)?;
                self.bind(end);
                Ok(())
            }
            Ref::Field(o, k, p) => {
                self.line(*p);
                self.get_static(d, *o, *k)
            }
            Ref::Elem(o, k, p) => {
                self.line(*p);
                self.emit(I::GetElem { d, o: *o, k: *k });
                Ok(())
            }
            Ref::Priv(o, k, p) => {
                self.line(*p);
                self.emit(I::GetPriv { d, o: *o, k: *k });
                Ok(())
            }
            Ref::Super(_, f, k) => {
                self.emit(I::GetSuper { d, k: *k, f: *f });
                Ok(())
            }
        }
    }
    fn put(&mut self, r: &Ref, v: u16) -> R<()> {
        match r {
            Ref::Var(n, p) => self.set_var(*n, *p, v),
            Ref::Dyn(o, n, p) => {
                let (stat, end) = (self.label(), self.label());
                self.jump(stat, I::JUndef { s: *o, t: 0 });
                let k = self.kname(*n) as u16;
                self.emit(I::WithSet { o: *o, v, k });
                self.jmp(end);
                self.bind(stat);
                let f = self.resolve(*n, *p);
                self.set_found(&f, *n, *p, v)?;
                self.bind(end);
                Ok(())
            }
            Ref::Field(o, k, p) => {
                self.line(*p);
                if k.is_index() {
                    let t = self.tmp()?;
                    self.key(*k, t);
                    self.emit(I::SetElem { o: *o, k: t, v });
                    self.free(t);
                } else {
                    let ic = self.ic(*k, 1)?;
                    self.emit(I::SetField { o: *o, v, ic });
                }
                Ok(())
            }
            Ref::Elem(o, k, p) => {
                self.line(*p);
                self.emit(I::SetElem { o: *o, k: *k, v });
                Ok(())
            }
            Ref::Priv(o, k, p) => {
                self.line(*p);
                self.emit(I::SetPriv { o: *o, k: *k, v });
                Ok(())
            }
            Ref::Super(_, f, k) => {
                self.emit(I::SetSuper { v, k: *k, f: *f });
                Ok(())
            }
        }
    }
    /// Evaluates into a register that later assignments cannot disturb.
    fn stable(&mut self, e: &Expr) -> R<u16> {
        if let (Some(r), Expr::This(_)) = (self.local(e), e) {
            return Ok(r);
        }
        if let Some(r) = self.local(e) {
            if self.const_local(e) {
                return Ok(r);
            }
        }
        let t = self.tmp()?;
        self.ex(e, t)?;
        Ok(t)
    }
    fn const_local(&self, e: &Expr) -> bool {
        if let Expr::Ident(n, p) = e {
            self.resolve(*n, *p).kind.is_const()
        } else {
            false
        }
    }

    // ---- expressions ----
    /// Result in some register: a local's own, or a fresh temporary.
    fn any(&mut self, e: &Expr) -> R<u16> {
        if let Some(r) = self.local(e) {
            return Ok(r);
        }
        let t = self.tmp()?;
        self.ex(e, t)?;
        Ok(t)
    }
    /// Left operand: copied when evaluating `r` could modify the local.
    fn left(&mut self, l: &Expr, r: &Expr) -> R<u16> {
        if let Some(x) = self.local(l) {
            if simple(r) || matches!(l, Expr::This(_)) || self.const_local(l) {
                return Ok(x);
            }
        }
        let t = self.tmp()?;
        self.ex(l, t)?;
        Ok(t)
    }
    fn effect(&mut self, e: &Expr) -> R<()> {
        let m = self.mark();
        match e {
            Expr::Update(inc, _, t, p) => {
                let t2 = Expr::Update(*inc, true, unsafe { std::ptr::read(t) }, *p);
                let r = self.tmp().and_then(|d| self.ex(&t2, d));
                std::mem::forget(t2);
                r?;
            }
            _ => {
                let t = self.tmp()?;
                self.ex(e, t)?;
            }
        }
        self.free(m);
        Ok(())
    }
    fn cond(&mut self, e: &Expr, want: bool, to: Lb) -> R<()> {
        self.check_depth()?;
        let m = self.mark();
        match e {
            Expr::Paren(e) => self.cond(e, want, to)?,
            Expr::Unary(T::Not, e) => self.cond(e, !want, to)?,
            Expr::Logical(T::AndAnd, a, b) if want => {
                let skip = self.label();
                self.cond(a, false, skip)?;
                self.cond(b, true, to)?;
                self.bind(skip);
            }
            Expr::Logical(T::AndAnd, a, b) => {
                self.cond(a, false, to)?;
                self.cond(b, false, to)?;
            }
            Expr::Logical(T::OrOr, a, b) if want => {
                self.cond(a, true, to)?;
                self.cond(b, true, to)?;
            }
            Expr::Logical(T::OrOr, a, b) => {
                let skip = self.label();
                self.cond(a, true, skip)?;
                self.cond(b, false, to)?;
                self.bind(skip);
            }
            Expr::Binary(op @ (T::Lt | T::Gt | T::Le | T::Ge | T::EqEqEq | T::NotEqEq), l, r) => {
                let a = self.left(l, r)?;
                let want = want ^ (*op == T::NotEqEq);
                if let Some(i) = small(r) {
                    self.emit(match op {
                        T::Lt => I::IfLtI { a, i, want },
                        T::Gt => I::IfGtI { a, i, want },
                        T::Le => I::IfLeI { a, i, want },
                        T::Ge => I::IfGeI { a, i, want },
                        _ => I::IfSEqI { a, i, want },
                    });
                } else {
                    let b = self.any(r)?;
                    self.emit(match op {
                        T::Lt => I::IfLt { a, b, want },
                        T::Gt => I::IfGt { a, b, want },
                        T::Le => I::IfLe { a, b, want },
                        T::Ge => I::IfGe { a, b, want },
                        _ => I::IfSEq { a, b, want },
                    });
                }
                self.jmp(to);
            }
            Expr::Lit(v) if !v.is_ptr() => {
                if v.truthy() == want {
                    self.jmp(to)
                }
            }
            _ => {
                let s = self.any(e)?;
                self.jump(to, if want { I::JT { s, t: 0 } } else { I::JF { s, t: 0 } });
            }
        }
        self.free(m);
        Ok(())
    }
    fn this(&mut self, d: u16, pos: u32) -> R<()> {
        let r = self.resolve(a::this_, 0);
        if let Res::Global = r.res {
            self.emit(I::LoadThis { d });
        } else {
            self.get_var(a::this_, 0, d, false)?;
        }
        if self.derived_this() {
            self.line(pos);
            self.emit(I::CkThis { s: d });
        }
        Ok(())
    }
    fn binop(&mut self, op: T, d: u16, a: u16, b: u16) {
        self.emit(match op {
            T::Plus => I::Add { d, a, b },
            T::Minus => I::Sub { d, a, b },
            T::Star => I::Mul { d, a, b },
            T::Slash => I::Div { d, a, b },
            T::Percent => I::Mod { d, a, b },
            T::StarStar => I::Exp { d, a, b },
            T::And => I::BAnd { d, a, b },
            T::Or => I::BOr { d, a, b },
            T::Xor => I::BXor { d, a, b },
            T::Shl => I::Shl { d, a, b },
            T::Shr => I::Shr { d, a, b },
            T::UShr => I::UShr { d, a, b },
            T::EqEq => I::Eq { d, a, b },
            T::NotEq => I::Ne { d, a, b },
            T::EqEqEq => I::SEq { d, a, b },
            T::NotEqEq => I::SNe { d, a, b },
            T::Lt => I::Lt { d, a, b },
            T::Le => I::Le { d, a, b },
            T::Gt => I::Gt { d, a, b },
            T::Ge => I::Ge { d, a, b },
            T::Instanceof => I::InstanceOf { d, a, b },
            T::In => I::In { d, a, b },
            _ => unreachable!(),
        });
    }
    fn bin_rhs(&mut self, op: T, d: u16, a: u16, r: &Expr) -> R<()> {
        if let Some(i) = small(r) {
            let x = match op {
                T::Plus => I::AddI { d, a, i },
                T::Minus => I::SubI { d, a, i },
                T::Star => I::MulI { d, a, i },
                T::And => I::AndI { d, a, i },
                T::Or => I::OrI { d, a, i },
                T::Shl => I::ShlI { d, a, i },
                T::Shr => I::ShrI { d, a, i },
                T::UShr => I::UShrI { d, a, i },
                _ => I::Nop,
            };
            if !matches!(x, I::Nop) {
                self.emit(x);
                return Ok(());
            }
        }
        let b = self.any(r)?;
        self.binop(op, d, a, b);
        Ok(())
    }
    /// Compiles `e` so that its value ends up in register `d`.
    fn ex(&mut self, e: &Expr, d: u16) -> R<()> {
        self.check_depth()?;
        let m = self.mark();
        match e {
            Expr::Lit(v) => self.lit(*v, d),
            Expr::Ident(n, p) => self.get_var(*n, *p, d, false)?,
            Expr::This(p) => self.this(d, *p)?,
            Expr::Paren(e) => self.ex(e, d)?,
            Expr::Template(q, v) => {
                let acc = self.tmp()?;
                let mut first = true;
                for (i, (c, _)) in q.iter().enumerate() {
                    let c = c.unwrap();
                    if first || c.len() > 0 {
                        let t = if first { acc } else { self.tmp()? };
                        self.lit(Value::str(c), t);
                        if !first {
                            self.emit(I::Add { d: acc, a: acc, b: t });
                        }
                        first = false;
                    }
                    if let Some(x) = v.get(i) {
                        let t = self.tmp()?;
                        self.ex(x, t)?;
                        self.emit(I::ToStr { d: t, a: t });
                        self.emit(I::Add { d: acc, a: acc, b: t });
                    }
                    self.free(acc + 1);
                }
                self.emit(I::Move { d, s: acc });
            }
            Expr::Tagged(f, q, v, p) => {
                let fr = self.callee(f, None)?;
                let t = self.tmp()?;
                let (mut cooked, mut raw) = (vec![], vec![]);
                for (c, r) in q {
                    cooked.push(c.map_or(Value::UNDEF, Value::str));
                    raw.push(Value::str(*r));
                }
                let o = self.vm.template_object(cooked, raw);
                let k = self.f().consts.len() as u32;
                self.f().consts.push(o);
                self.emit(I::LoadK { d: t, k });
                for x in v {
                    let t = self.tmp()?;
                    self.ex(x, t)?;
                }
                self.line(*p);
                self.emit(I::Call { d, f: fr, n: v.len() as u16 + 1 });
            }
            Expr::Regex(b, f) => {
                let k = self.f().consts.len() as u32;
                self.f().consts.push(Value::str(*b));
                self.f().consts.push(Value::str(*f));
                self.emit(I::Regex { d, k });
            }
            Expr::Array(v) => {
                let t = self.tmp()?;
                self.emit(I::NewArr { d: t, n: v.len() as u32 });
                for x in v {
                    let m = self.mark();
                    match x {
                        None => {
                            self.emit(I::ArrHole { a: t });
                        }
                        Some(Expr::Spread(x, _)) => {
                            let r = self.any(x)?;
                            self.emit(I::ArrSpread { a: t, v: r });
                        }
                        Some(x) => {
                            let r = self.any(x)?;
                            self.emit(I::ArrPush { a: t, v: r });
                        }
                    }
                    self.free(m);
                }
                self.emit(I::Move { d, s: t });
            }
            Expr::Object(v) => self.object(v, d)?,
            Expr::Func(f) => self.closure(f, d)?,
            Expr::Class(c) => {
                let n = c.items.iter().find_map(|i| {
                    if let (PropKind::Spread(_), PropName::Static(n)) = (&i.kind, &i.name) {
                        Some(*n)
                    } else {
                        None
                    }
                });
                let t = self.tmp()?;
                self.class(c, t, n)?;
                self.emit(I::Move { d, s: t });
            }
            Expr::Unary(op, e) => {
                let a = self.any(e)?;
                match op {
                    T::Minus => self.emit(I::Neg { d, a }),
                    T::Plus => self.emit(I::Plus { d, a }),
                    T::Not => self.emit(I::Not { d, a }),
                    T::Tilde => self.emit(I::BNot { d, a }),
                    _ => {
                        self.undef(d);
                        0
                    }
                };
            }
            Expr::Typeof(e) => {
                let mut e = e;
                while let Expr::Paren(x) = &**e {
                    e = x;
                }
                if let Expr::Ident(n, p) = &**e {
                    let t = self.tmp()?;
                    self.get_var(*n, *p, t, true)?;
                    self.emit(I::Typeof { d, a: t });
                } else {
                    let a = self.any(e)?;
                    self.emit(I::Typeof { d, a });
                }
            }
            Expr::Delete(e) => self.delete(e, d)?,
            Expr::Update(inc, prefix, t, p) => {
                self.line(*p);
                if let Some(r) = self.local(t) {
                    if !self.const_local(t) && self.resolve_kind(t) != VarKind::FnName {
                        if *prefix {
                            self.emit(if *inc { I::Inc { d: r, a: r } } else { I::Dec { d: r, a: r } });
                            if d != r {
                                self.emit(I::Move { d, s: r });
                            }
                        } else {
                            let o = self.tmp()?;
                            self.emit(I::ToNumeric { d: o, a: r });
                            self.emit(if *inc { I::Inc { d: r, a: o } } else { I::Dec { d: r, a: o } });
                            self.emit(I::Move { d, s: o });
                        }
                        self.free(m);
                        return Ok(());
                    }
                }
                let r = self.reference(t)?;
                let r = self.key_once(r)?;
                let v = self.tmps(2)?;
                self.get(&r, v)?;
                self.emit(I::ToNumeric { d: v, a: v });
                self.emit(if *inc { I::Inc { d: v + 1, a: v } } else { I::Dec { d: v + 1, a: v } });
                self.put(&r, v + 1)?;
                self.emit(I::Move { d, s: if *prefix { v + 1 } else { v } });
            }
            Expr::Binary(op, l, r) => {
                let a = self.left(l, r)?;
                self.bin_rhs(*op, d, a, r)?;
            }
            Expr::Logical(op, l, r) => {
                let end = self.label();
                let t = self.tmp()?;
                self.ex(l, t)?;
                self.short_circuit(*op, t, end);
                self.ex(r, t)?;
                self.bind(end);
                self.emit(I::Move { d, s: t });
            }
            Expr::Assign(p, r) => match &**p {
                Pat::Ident(n, pos) => {
                    let f = self.resolve(*n, *pos);
                    if let (Res::Reg(x), false, true, true, false) = (
                        &f.res,
                        f.tdz,
                        f.dynamic.is_empty(),
                        simple(r) || matches!(**r, Expr::Call(..)),
                        f.kind.is_const() || f.kind == VarKind::FnName,
                    ) {
                        let x = *x;
                        self.ex(r, x)?;
                        if d != x {
                            self.emit(I::Move { d, s: x });
                        }
                    } else {
                        let rf = self.reference(&Expr::Ident(*n, *pos))?;
                        let strict = self.fs.last().unwrap().strict;
                        // Strict code may not create the variable, even when the right side does.
                        let known =
                            if f.free && strict && !matches!(**r, Expr::Lit(_) | Expr::Ident(..) | Expr::Func(_)) {
                                let d = self.tmp()?;
                                let k = self.kname(*n);
                                self.emit(I::HasGlobal { d, k });
                                Some(d)
                            } else {
                                None
                            };
                        let v = self.any(r)?;
                        if let Some(s) = known {
                            let ok = self.label();
                            self.jump(ok, I::JT { s, t: 0 });
                            let k = self.kname(*n);
                            self.emit(I::ThrowErr { kind: 3, k });
                            self.bind(ok);
                        }
                        self.put(&rf, v)?;
                        if d != v {
                            self.emit(I::Move { d, s: v });
                        }
                    }
                }
                Pat::Expr(t) => {
                    let rf = self.reference(t)?;
                    let v = self.any(r)?;
                    self.put(&rf, v)?;
                    if d != v {
                        self.emit(I::Move { d, s: v });
                    }
                }
                p => {
                    let v = self.any(r)?;
                    self.assign_pat(p, v)?;
                    if d != v {
                        self.emit(I::Move { d, s: v });
                    }
                }
            },
            Expr::OpAssign(op, t, r) => {
                if let Some(x) = self.local(t) {
                    if !self.const_local(t)
                        && !matches!(op, T::AndAnd | T::OrOr | T::QQ)
                        && self.resolve_kind(t) != VarKind::FnName
                    {
                        let a = if simple(r) {
                            x
                        } else {
                            let y = self.tmp()?;
                            self.emit(I::Move { d: y, s: x });
                            y
                        };
                        self.bin_rhs(*op, x, a, r)?;
                        if d != x {
                            self.emit(I::Move { d, s: x });
                        }
                        self.free(m);
                        return Ok(());
                    }
                }
                let rf = self.reference(t)?;
                let rf = self.key_once(rf)?;
                let v = self.tmp()?;
                self.get(&rf, v)?;
                if matches!(op, T::AndAnd | T::OrOr | T::QQ) {
                    let end = self.label();
                    self.short_circuit(*op, v, end);
                    self.ex(r, v)?;
                    self.put(&rf, v)?;
                    self.bind(end);
                } else {
                    self.bin_rhs(*op, v, v, r)?;
                    self.put(&rf, v)?;
                }
                self.emit(I::Move { d, s: v });
            }
            Expr::Cond(c, x, y) => {
                let (els, end) = (self.label(), self.label());
                let t = self.tmp()?;
                self.cond(c, false, els)?;
                self.ex(x, t)?;
                self.jmp(end);
                self.bind(els);
                self.ex(y, t)?;
                self.bind(end);
                self.emit(I::Move { d, s: t });
            }
            Expr::Call(..) | Expr::Member(..) | Expr::Index(..) | Expr::Priv(..) => self.member_or_call(e, d, None)?,
            Expr::New(c, args, p) => {
                let f = self.tmps(2)?;
                self.ex(c, f)?;
                if args.iter().any(|a| matches!(a, Expr::Spread(..))) {
                    self.spread_args(args)?;
                    self.line(*p);
                    self.emit(I::NewSpread { d, f });
                } else {
                    for x in args {
                        let t = self.tmp()?;
                        self.ex(x, t)?;
                    }
                    self.line(*p);
                    self.emit(I::New { d, f, n: args.len() as u16 });
                }
            }
            Expr::PrivIn(n, e) => {
                let o = self.any(e)?;
                let k = self.tmp()?;
                self.get_var(*n, u32::MAX, k, false)?;
                self.emit(I::HasPriv { d, o, k });
            }
            Expr::Chain(e) => {
                let t = self.tmp()?;
                let (nil, end) = (self.label(), self.label());
                self.member_or_call(e, t, Some(nil))?;
                self.jmp(end);
                self.bind(nil);
                self.undef(t);
                self.bind(end);
                self.emit(I::Move { d, s: t });
            }
            Expr::Opt(_) => unreachable!(),
            Expr::SuperMember(..) | Expr::SuperIndex(..) => {
                let r = self.reference(e)?;
                self.get(&r, d)?;
            }
            Expr::SuperCall(args, p) => {
                let f = self.tmps(2)?;
                self.get_var(a::func, 0, f, false)?;
                self.get_var(a::nt, 0, f + 1, false)?;
                let t = self.mark();
                let spread = args.iter().any(|a| matches!(a, Expr::Spread(..)));
                if spread {
                    self.spread_args(args)?;
                } else {
                    for x in args {
                        let t = self.tmp()?;
                        self.ex(x, t)?;
                    }
                }
                self.free(t);
                self.line(*p);
                self.emit(if spread {
                    I::SuperSpread { d: f + 1, f }
                } else {
                    I::SuperCall { d: f + 1, f, n: args.len() as u16 }
                });
                self.finish_super(f + 1, f)?;
                self.emit(I::Move { d, s: f + 1 });
            }
            Expr::NewTarget => {
                if let Res::Global = self.resolve(a::nt, 0).res {
                    self.emit(I::LoadNt { d });
                } else {
                    self.get_var(a::nt, 0, d, false)?;
                }
            }
            Expr::ImportMeta => {
                self.emit(I::ImportMeta { d });
            }
            Expr::ImportCall(s, o, phase) => {
                let s = self.stable(s)?;
                let o = match o {
                    Some(o) => self.any(o)?,
                    None => {
                        let t = self.tmp()?;
                        self.undef(t);
                        t
                    }
                };
                self.emit(I::ImportCall { phase: *phase, d, s, o });
            }
            Expr::Seq(v) => {
                for (i, x) in v.iter().enumerate() {
                    if i + 1 == v.len() {
                        self.ex(x, d)?;
                    } else {
                        self.effect(x)?;
                    }
                }
            }
            Expr::Yield(e, false) => {
                let t = self.tmps(2)?;
                match e {
                    Some(e) => self.ex(e, t)?,
                    None => self.undef(t),
                }
                if self.fs.last().unwrap().is_async {
                    self.emit(I::Await { d: t, s: t });
                }
                self.emit(I::Yield { d: t, s: t, m: t + 1 });
                self.resume_mode(t)?;
                self.emit(I::Move { d, s: t });
            }
            Expr::Yield(e, true) => self.yield_star(e.as_ref().unwrap(), d)?,
            Expr::Await(e) => {
                let s = self.any(e)?;
                self.emit(I::Await { d, s });
            }
            Expr::Spread(..) | Expr::CoverInit(..) => return Err("Unexpected token".into()),
        }
        self.free(m);
        Ok(())
    }
    /// After a yield: t = value, t+1 = mode (0 next, 1 throw is raised by the VM, 2 return).
    fn resume_mode(&mut self, t: u16) -> R<()> {
        let ok = self.label();
        self.jump(ok, I::JF { s: t + 1, t: 0 });
        if self.fs.last().unwrap().is_async {
            self.emit(I::Await { d: t, s: t });
        }
        self.exit_to(Exit::Return, 0, Some(t))?;
        self.bind(ok);
        Ok(())
    }
    fn yield_star(&mut self, e: &Expr, d: u16) -> R<()> {
        let is_async = self.fs.last().unwrap().is_async;
        let t = self.tmps(2)?; // value, mode
        let it = self.tmps(3)?;
        self.ex(e, t)?;
        self.emit(I::GetIter { it, s: t, is_async });
        self.undef(t);
        self.emit(I::LoadI { d: t + 1, i: 0 });
        let (top, done, ret) = (self.label(), self.label(), self.label());
        self.bind(top);
        // Calls next/throw/return on the inner iterator; t = result object.
        self.emit(I::YieldStar { d: t, m: t + 1, it });
        self.jmp(ret); // no `return` method: complete with the received value
        if is_async {
            self.emit(I::Await { d: t, s: t });
        }
        self.emit(I::IterUnwrap { d: t, s: t, it: NOREG });
        self.jmp(done);
        self.emit(I::YieldRaw { d: t, s: t, m: t + 1 });
        if is_async {
            // The value of a return is awaited; should that fail, the inner iterator gets the error.
            self.emit(I::IfSEqI { a: t + 1, i: 2, want: false });
            self.jmp(top);
            let e = self.tmps(2)?;
            self.emit(I::SaveEnv { d: e });
            let start = self.f().code.len() as u32;
            self.emit(I::Await { d: t, s: t });
            self.jmp(top);
            let f = self.f();
            let end = f.code.len() as u32;
            f.handlers.push(Handler { start, end, target: end, reg: e + 1, env: e, fin: false });
            self.emit(I::Move { d: t, s: e + 1 });
            self.emit(I::LoadI { d: t + 1, i: 1 });
        }
        self.jmp(top);
        self.bind(done);
        let fin = self.label();
        self.emit(I::IfSEqI { a: t + 1, i: 2, want: false });
        self.jmp(fin);
        let direct = self.label();
        self.jmp(direct);
        self.bind(ret);
        if is_async {
            self.emit(I::Await { d: t, s: t });
        }
        self.bind(direct);
        self.exit_to(Exit::Return, 0, Some(t))?;
        self.bind(fin);
        self.emit(I::Move { d, s: t });
        Ok(())
    }
    fn resolve_kind(&self, e: &Expr) -> VarKind {
        match e {
            Expr::Ident(n, p) => self.resolve(*n, *p).kind,
            Expr::Paren(e) => self.resolve_kind(e),
            _ => VarKind::Var,
        }
    }
    fn key_once(&mut self, r: Ref) -> R<Ref> {
        if let Ref::Elem(o, k, p) = r {
            let t = self.tmp()?;
            self.emit(I::CkObj { s: o });
            self.emit(I::ToKey { d: t, a: k });
            return Ok(Ref::Elem(o, t, p));
        }
        Ok(r)
    }
    fn finish_super(&mut self, this: u16, f: u16) -> R<()> {
        let t = self.resolve(a::this_, 0);
        let c = self.tmp()?;
        match t.res {
            Res::Reg(r) => {
                self.emit(I::Move { d: c, s: r });
            }
            Res::Env(up, i) => {
                self.emit(I::GetEnv { d: c, up, i });
            }
            _ => return Err("'super' keyword unexpected here".into()),
        }
        self.emit(I::CkSuper { s: c });
        self.init_var(a::this_, this)?;
        self.emit(I::InitFields { this, f });
        Ok(())
    }
    fn spread_args(&mut self, args: &[Expr]) -> R<u16> {
        let arr = self.tmp()?;
        self.emit(I::NewArr { d: arr, n: args.len() as u32 });
        for x in args {
            let m = self.mark();
            if let Expr::Spread(x, _) = x {
                let v = self.any(x)?;
                self.emit(I::ArrSpread { a: arr, v });
            } else {
                let v = self.any(x)?;
                self.emit(I::ArrPush { a: arr, v });
            }
            self.free(m);
        }
        Ok(arr)
    }
    /// Evaluates a callee into [f, this].
    fn callee(&mut self, e: &Expr, nil: Option<Lb>) -> R<u16> {
        let f = self.tmps(2)?;
        match e {
            Expr::Opt(e) => {
                let m = self.mark();
                self.callee_into(e, f, nil)?;
                self.free(m);
                self.jump(nil.unwrap(), I::JNullish { s: f, t: 0 });
            }
            e => {
                let m = self.mark();
                self.callee_into(e, f, nil)?;
                self.free(m);
            }
        }
        Ok(f)
    }
    fn callee_into(&mut self, e: &Expr, f: u16, nil: Option<Lb>) -> R<()> {
        match e {
            Expr::Paren(e) if matches!(**e, Expr::Member(..) | Expr::Index(..) | Expr::Priv(..)) => {
                self.callee_into(e, f, None)?
            }
            Expr::Paren(e) if matches!(**e, Expr::Chain(_)) => {
                let Expr::Chain(c) = &**e else { unreachable!() };
                let (n, end) = (self.label(), self.label());
                self.callee_into(c, f, Some(n))?;
                self.jmp(end);
                self.bind(n);
                self.undef(f);
                self.undef(f + 1);
                self.bind(end);
            }
            Expr::Member(o, k, p) => {
                self.obj(o, f + 1, nil)?;
                self.line(*p);
                self.get_static(f, f + 1, *k)?;
            }
            Expr::Index(o, k, p) => {
                self.obj(o, f + 1, nil)?;
                let k = self.any(k)?;
                self.line(*p);
                self.emit(I::GetElem { d: f, o: f + 1, k });
            }
            Expr::Priv(o, n, p) => {
                self.obj(o, f + 1, nil)?;
                let k = self.tmp()?;
                self.get_var(*n, u32::MAX, k, false)?;
                self.line(*p);
                self.emit(I::GetPriv { d: f, o: f + 1, k });
            }
            Expr::SuperMember(..) | Expr::SuperIndex(..) => {
                let r = self.reference(e)?;
                self.get(&r, f)?;
                if let Ref::Super(t, ..) = r {
                    self.emit(I::Move { d: f + 1, s: t });
                }
            }
            Expr::Ident(n, p) => {
                let fd = self.resolve(*n, *p);
                self.undef(f + 1);
                if fd.dynamic.is_empty() {
                    self.get_var(*n, *p, f, false)?;
                } else {
                    let ends = self.label();
                    for (up, i, with) in fd.dynamic.iter().copied() {
                        let m = self.mark();
                        let o = self.tmps(2)?;
                        let miss = self.label();
                        self.emit(I::GetEnv { d: o, up, i });
                        let k = self.kname(*n) as u16;
                        self.emit(if with { I::WithHas { d: o + 1, o, k } } else { I::WithHasEval { d: o + 1, o, k } });
                        self.jump(miss, I::JF { s: o + 1, t: 0 });
                        self.emit(I::WithGet { d: f, o, k });
                        if with {
                            self.emit(I::Move { d: f + 1, s: o });
                        }
                        self.jmp(ends);
                        self.bind(miss);
                        self.free(m);
                    }
                    self.get_found(&fd, *n, *p, f, false)?;
                    self.bind(ends);
                }
            }
            Expr::Call(..) => {
                self.member_or_call(e, f, nil)?;
                self.undef(f + 1);
            }
            e => {
                self.ex(e, f)?;
                self.undef(f + 1);
            }
        }
        Ok(())
    }
    /// Object operand of a member expression, handling `?.`.
    fn obj(&mut self, e: &Expr, d: u16, nil: Option<Lb>) -> R<()> {
        match e {
            Expr::Opt(e) => {
                self.obj(e, d, nil)?;
                self.jump(nil.unwrap(), I::JNullish { s: d, t: 0 });
                Ok(())
            }
            Expr::Member(..) | Expr::Index(..) | Expr::Priv(..) | Expr::Call(..) => self.member_or_call(e, d, nil),
            e => self.ex(e, d),
        }
    }
    fn member_or_call(&mut self, e: &Expr, d: u16, nil: Option<Lb>) -> R<()> {
        self.check_depth()?;
        let m = self.mark();
        match e {
            Expr::Member(o, k, p) => {
                let r = if let Some(r) = self.local(o) {
                    r
                } else {
                    let t = self.tmp()?;
                    self.obj(o, t, nil)?;
                    t
                };
                self.line(*p);
                self.get_static(d, r, *k)?;
            }
            Expr::Index(o, k, p) => {
                let r = if let Some(r) = self.local(o).filter(|_| simple(k)) {
                    r
                } else {
                    let t = self.tmp()?;
                    self.obj(o, t, nil)?;
                    t
                };
                if let Expr::Lit(v) = &**k {
                    if v.is_str() && array_index(v.as_str().view()).is_none() {
                        let k = self.vm.key_of_str(v.as_str());
                        self.line(*p);
                        self.get_static(d, r, k)?;
                        self.free(m);
                        return Ok(());
                    }
                }
                let k = self.any(k)?;
                self.line(*p);
                self.emit(I::GetElem { d, o: r, k });
            }
            Expr::Priv(o, n, p) => {
                let t = self.tmps(2)?;
                self.obj(o, t, nil)?;
                self.get_var(*n, u32::MAX, t + 1, false)?;
                self.line(*p);
                self.emit(I::GetPriv { d, o: t, k: t + 1 });
            }
            Expr::Call(c, args, p) => {
                let f = self.callee(c, nil)?;
                let spread = args.iter().any(|a| matches!(a, Expr::Spread(..)));
                if spread {
                    self.spread_args(args)?;
                } else {
                    for x in args {
                        let t = self.tmp()?;
                        self.ex(x, t)?;
                    }
                }
                self.line(*p);
                let is_eval = matches!(&**c, Expr::Ident(n, _) if *n == a::eval);
                if spread && is_eval {
                    self.emit(I::EvalSpread { d, f });
                    self.eval_scopes(d);
                } else if spread {
                    self.emit(I::CallSpread { d, f });
                } else if is_eval {
                    self.emit(I::CallEval { d, f, n: args.len() as u16 });
                    self.eval_scopes(d);
                } else {
                    self.emit(I::Call { d, f, n: args.len() as u16 });
                }
            }
            Expr::Opt(e) => {
                self.obj(e, d, nil)?;
                self.jump(nil.unwrap(), I::JNullish { s: d, t: 0 });
            }
            e => self.ex(e, d)?,
        }
        self.free(m);
        Ok(())
    }
    fn delete(&mut self, e: &Expr, d: u16) -> R<()> {
        match e {
            Expr::Paren(e) => self.delete(e, d)?,
            Expr::Member(o, k, _) => {
                let t = self.tmps(2)?;
                self.ex(o, t)?;
                self.key(*k, t + 1);
                self.emit(I::DelElem { d, o: t, k: t + 1 });
            }
            Expr::Index(o, k, _) => {
                let t = self.tmps(2)?;
                self.ex(o, t)?;
                self.ex(k, t + 1)?;
                self.emit(I::DelElem { d, o: t, k: t + 1 });
            }
            Expr::Chain(c) => {
                let (nil, end) = (self.label(), self.label());
                let t = self.tmps(2)?;
                match &**c {
                    Expr::Member(o, k, _) => {
                        self.obj(o, t, Some(nil))?;
                        self.key(*k, t + 1);
                        self.emit(I::DelElem { d: t, o: t, k: t + 1 });
                    }
                    Expr::Index(o, k, _) => {
                        self.obj(o, t, Some(nil))?;
                        self.ex(k, t + 1)?;
                        self.emit(I::DelElem { d: t, o: t, k: t + 1 });
                    }
                    c => {
                        self.member_or_call(c, t, Some(nil))?;
                        self.lit(Value::TRUE, t);
                    }
                }
                self.jmp(end);
                self.bind(nil);
                self.lit(Value::TRUE, t);
                self.bind(end);
                self.emit(I::Move { d, s: t });
            }
            Expr::Ident(n, p) => {
                let f = self.resolve(*n, *p);
                let end = self.dyn_prefix(&f, *n, |c, o| {
                    let t = c.tmp()?;
                    c.key(*n, t);
                    c.emit(I::DelElem { d, o, k: t });
                    Ok(())
                })?;
                if let Res::Global = f.res {
                    let k = self.kname(*n);
                    self.emit(I::DelGlobal { d, k });
                } else {
                    self.lit(Value::FALSE, d);
                }
                if let Some(e) = end {
                    self.bind(e);
                }
            }
            Expr::SuperMember(..) | Expr::SuperIndex(..) => {
                let t = self.tmp()?;
                self.this(t, 0)?;
                if let Expr::SuperIndex(k, _) = e {
                    self.effect(k)?;
                }
                let k = self.konst(Value::UNDEF);
                self.emit(I::ThrowErr { kind: 4, k });
            }
            e => {
                self.effect(e)?;
                self.lit(Value::TRUE, d);
            }
        }
        Ok(())
    }
    fn method(&mut self, o: u16, k: u16, f: &Rc<Func>, fl: u8) -> R<()> {
        let t = self.tmp()?;
        self.closure(f, t)?;
        self.emit(I::DefMethod { o, k, f: t });
        self.emit(I::DefMethodFlags { fl });
        Ok(())
    }
    fn anon_fn(e: &Expr) -> bool {
        match e {
            Expr::Func(f) => f.name == PropKey::NONE,
            Expr::Class(c) => {
                c.name.is_none()
                    && !c
                        .items
                        .iter()
                        .any(|i| matches!((&i.name, i.is_static), (PropName::Static(n), true) if *n == a::name))
            }
            Expr::Paren(e) => Self::anon_fn(e),
            _ => false,
        }
    }
    fn object(&mut self, v: &[PropDef], d: u16) -> R<()> {
        let o = self.tmp()?;
        self.emit(I::NewObj { d: o });
        for p in v {
            let m = self.mark();
            if let PropKind::Spread(e) = &p.kind {
                let s = self.any(e)?;
                self.emit(I::CopyProps { d: o, s, ex: NOREG });
                self.free(m);
                continue;
            }
            if let PropKind::Proto(e) = &p.kind {
                let v = self.any(e)?;
                self.emit(I::SetProto { o, v });
                self.free(m);
                continue;
            }
            match (&p.name, &p.kind) {
                (PropName::Static(k), PropKind::Value(e)) => {
                    let v = self.any(e)?;
                    if k.is_index() {
                        let t = self.tmp()?;
                        self.key(*k, t);
                        self.emit(I::DefElem { o, k: t, v });
                    } else {
                        let ic = self.ic(*k, 4)?;
                        self.emit(I::DefField { o, v, ic });
                    }
                }
                (n, kind) => {
                    let k = self.tmp()?;
                    match n {
                        PropName::Static(n) => self.key(*n, k),
                        PropName::Computed(e) => {
                            self.ex(e, k)?;
                            self.emit(I::ToKey { d: k, a: k });
                        }
                        _ => unreachable!(),
                    }
                    match kind {
                        PropKind::Value(e) => {
                            let v = self.any(e)?;
                            if Self::anon_fn(e) {
                                self.emit(I::SetFnName { f: v, k, pre: 0 });
                            }
                            self.emit(I::DefElem { o, k, v });
                        }
                        PropKind::Method(f) => self.method(o, k, f, 4)?,
                        PropKind::Get(f) => self.method(o, k, f, 5)?,
                        PropKind::Set(f) => self.method(o, k, f, 6)?,
                        _ => unreachable!(),
                    }
                }
            }
            self.free(m);
        }
        self.emit(I::Move { d, s: o });
        Ok(())
    }
    /// Makes an array of decorators, each after the object that it is a method of.
    fn decorators(&mut self, l: &[Expr], d: u16) -> R<()> {
        self.emit(I::NewArr { d, n: l.len() as u32 * 2 });
        for x in l {
            let m = self.mark();
            let f = match x {
                Expr::Paren(e) => {
                    let t = self.tmps(2)?;
                    self.ex(e, t)?;
                    self.undef(t + 1);
                    t
                }
                x => self.callee(x, None)?,
            };
            self.emit(I::ArrPush { a: d, v: f + 1 });
            self.emit(I::ArrPush { a: d, v: f });
            self.free(m);
        }
        Ok(())
    }
    fn class(&mut self, c: &Class, d: u16, name: Option<Atom>) -> R<()> {
        let strict = std::mem::replace(&mut self.f().strict, true);
        let r = self.tmps(2)?; // constructor, prototype
        let decs = if c.decorators.is_empty() { NOREG } else { self.tmp()? };
        if decs != NOREG {
            self.decorators(&c.decorators, decs)?;
        }
        self.enter(c.scope)?;
        let privs: Vec<Atom> = self.scopes[c.scope]
            .vars
            .iter()
            .filter(|v| v.kind == VarKind::Special)
            .map(|v| v.name)
            .filter(|n| self.vm.is_private_name(*n))
            .collect();
        for n in privs {
            let t = self.tmp()?;
            let k = self.kname(n);
            self.emit(I::NewPriv { d: t, k });
            self.init_var(n, t)?;
            self.free(t);
        }
        let p = match &c.parent {
            Some(e) => {
                let t = self.tmp()?;
                self.ex(e, t)?;
                t
            }
            None => NOREG,
        };
        let cname = c.name.or(name).unwrap_or(PropKey::NONE);
        let code = match &c.ctor {
            Some(f) => {
                let g = self.func(f)?;
                let g2 = g;
                g2.m().name = cname;
                g2.m().range = c.src;
                g
            }
            None => {
                let kind = if c.parent.is_some() { FnKind::DerivedCtor } else { FnKind::Ctor };
                let ins: Vec<I> = if c.parent.is_some() {
                    vec![I::DefaultSuper { d: 0 }, I::Ret { s: 0 }]
                } else {
                    vec![I::LoadThis { d: 0 }, I::LoadFn { d: 1 }, I::InitFields { this: 0, f: 1 }, I::RetUndef]
                };
                let code = Code {
                    run: std::ptr::null(),
                    start: std::ptr::null(),
                    room: 0,
                    heat: -self.vm.hot,
                    #[cfg(any(unix, windows))]
                    hot: None,
                    ins: ins.into(),
                    consts: Box::new([]),
                    ic_keys: Box::new([]),
                    ics: Box::new([]),
                    children: Box::new([]),
                    handlers: Box::new([]),
                    lines: Box::new([]),
                    evals: vec![],
                    name: cname,
                    nparams: 0,
                    len: 0,
                    nregs: 3,
                    strict: true,
                    arrow: false,
                    is_async: false,
                    is_gen: false,
                    kind,
                    uses_args: c.parent.is_some(),
                    src: self.src.clone(),
                    range: c.src,
                };
                self.vm.heap.alloc(code)
            }
        };
        let f = self.f();
        f.children.push(code);
        let i = f.children.len() - 1;
        if i > 65535 {
            return Err("Function too large".into());
        }
        self.emit(I::Class { d: r, p, i: i as u16 });
        // Elements; static fields run after everything is defined.
        let mut statics: Vec<(u16, Init)> = vec![];
        let ds = if c.item_decorators.is_empty() { NOREG } else { self.tmps(3)? };
        if ds != NOREG {
            self.emit(I::Decorated { s: ds });
            self.emit(I::AddField { c: r, k: ds, kind: 6 });
            statics.push((NOREG, Init::Reg(ds + 2)));
        }
        let mut item_decorators = c.item_decorators.iter().peekable();
        for (i, it) in c.items.iter().enumerate() {
            let list = item_decorators.next_if(|d| d.0 == i).map(|d| &d.1);
            if let PropKind::Spread(_) = it.kind {
                continue;
            }
            if let PropKind::StaticBlock(f) = &it.kind {
                statics.push((NOREG, Init::Func(f.clone())));
                continue;
            }
            let o = if it.is_static { r } else { r + 1 };
            let m = self.mark();
            let is_field = matches!(it.kind, PropKind::Field(_) | PropKind::AutoAccessor(_));
            let keep = it.is_static && is_field;
            let k = self.tmp()?;
            if let Some(l) = list {
                self.tmps(4)?;
                self.decorators(l, k + 2)?;
            } else if let PropKind::AutoAccessor(_) = it.kind {
                self.tmps(4)?;
            }
            let private = matches!(it.name, PropName::Private(_));
            let anon_key = matches!(it.name, PropName::Computed(_));
            match &it.name {
                PropName::Static(n) => self.key(*n, k),
                PropName::Computed(e) => {
                    self.ex(e, k)?;
                    self.emit(I::ToKey { d: k, a: k });
                }
                PropName::Private(n) => self.get_var(*n, u32::MAX, k, false)?,
            }
            let flags =
                if it.is_static { decorators::STATIC } else { 0 } | if private { decorators::PRIVATE } else { 0 };
            match &it.kind {
                PropKind::Field(init) | PropKind::AutoAccessor(init)
                    if list.is_some() || matches!(it.kind, PropKind::AutoAccessor(_)) =>
                {
                    let auto = matches!(it.kind, PropKind::AutoAccessor(_));
                    let kind = flags | if auto { decorators::ACCESSOR } else { decorators::FIELD };
                    if auto {
                        self.emit(I::AutoAccessor { c: r, k, kind });
                    }
                    match init {
                        None => self.undef(k + 1),
                        Some(f) => {
                            self.closure(f, k + 1)?;
                            self.emit(I::DefMethod { o, k, f: k + 1 });
                            self.emit(I::DefMethodFlags { fl: 16 | 32 });
                        }
                    }
                    if list.is_some() {
                        self.emit(I::Decorate { s: ds, k, kind });
                    }
                    let name = if auto { k + 3 } else { k };
                    if it.is_static {
                        statics.push((name, Init::Reg(k + 1)));
                        if list.is_some() {
                            statics.push((NOREG, Init::Reg(k + 2)));
                        }
                    } else {
                        if auto {
                            self.emit(I::Move { d: k + 4, s: k + 1 });
                        }
                        let kind = if init.is_none() && list.is_none() { 0 } else { 5 };
                        self.emit(I::AddField { c: r, k: name, kind });
                        if list.is_some() {
                            self.emit(I::AddField { c: r, k: k + 1, kind: 6 });
                        }
                    }
                }
                PropKind::Method(f) | PropKind::Get(f) | PropKind::Set(f) => {
                    let fl = match it.kind {
                        PropKind::Get(_) => 1,
                        PropKind::Set(_) => 2,
                        _ => 0,
                    };
                    if private && !it.is_static {
                        // Installed on each instance; the home object is the prototype.
                        let t = if list.is_some() { k + 1 } else { self.tmp()? };
                        self.closure(f, t)?;
                        self.emit(I::DefMethod { o: r + 1, k, f: t });
                        self.emit(I::DefMethodFlags { fl: fl + 16 });
                        self.emit(I::AddField { c: r, k, kind: 2 + fl as u16 });
                    } else {
                        let t = if list.is_some() { k + 1 } else { self.tmp()? };
                        self.closure(f, t)?;
                        self.emit(I::DefMethod { o, k, f: t });
                        self.emit(I::DefMethodFlags { fl: fl + if private { 8 } else { 0 } });
                    }
                    if list.is_some() {
                        self.emit(I::Decorate { s: ds, k, kind: flags | (decorators::METHOD + fl as u16) });
                    }
                }
                PropKind::Field(init) => {
                    if it.is_static {
                        statics.push((k, init.clone().map_or(Init::None, Init::Func)));
                    } else {
                        let t = self.tmp()?;
                        let kind = match init {
                            None => {
                                self.undef(t);
                                0
                            }
                            Some(f) => {
                                if let [Stmt::Return(Some(Expr::Lit(v)))] = &f.body[..] {
                                    self.lit(*v, t);
                                    0
                                } else {
                                    self.closure(f, t)?;
                                    self.emit(I::DefMethod { o: r + 1, k, f: t });
                                    self.emit(I::DefMethodFlags { fl: 16 | 32 });
                                    if anon_key && matches!(&f.body[..], [Stmt::Return(Some(e))] if Self::anon_fn(e)) {
                                        5
                                    } else {
                                        1
                                    }
                                }
                            }
                        };
                        self.emit(I::AddField { c: r, k, kind });
                    }
                }
                _ => unreachable!(),
            }
            if !keep {
                self.free(m);
            }
        }
        if ds != NOREG {
            self.emit(I::DecorateAll { s: ds, c: r });
        }
        if decs != NOREG {
            let t = self.tmp()?;
            if cname == PropKey::NONE {
                self.undef(t);
            } else {
                self.key(cname, t);
            }
            self.emit(I::DecorateClass { c: r, name: t, list: decs });
            self.free(t);
            statics.push((NOREG, Init::Reg(decs)));
        }
        if let Some(n) = c.name {
            self.init_var(n, r)?;
        }
        for (k, f) in statics {
            let m = self.mark();
            let t = self.tmp()?;
            match f {
                Init::Func(f) => {
                    self.closure(&f, t)?;
                    self.emit(I::DefMethod { o: r, k: r, f: t });
                    self.emit(I::DefMethodFlags { fl: 16 | 32 });
                }
                Init::Reg(s) => {
                    self.emit(I::Move { d: t, s });
                }
                Init::None => self.undef(t),
            }
            self.emit(I::StaticField { c: r, k, f: t });
            self.free(m);
        }
        self.emit(I::Move { d, s: r });
        self.exit();
        self.f().strict = strict;
        self.free(r);
        Ok(())
    }
}
fn names_empty_switch(cont: &Option<Lb>, names: &[Atom]) -> bool {
    cont.is_none() && names.first().is_none_or(|n| *n == PropKey::NONE)
}

/// How a static field gets its value.
enum Init {
    None,
    Func(Rc<Func>),
    Reg(u16),
}
enum Ref {
    Var(Atom, u32),
    /// A name inside `with` or next to eval: the object that holds it, or undefined.
    Dyn(u16, Atom, u32),
    Field(u16, PropKey, u32),
    Elem(u16, u16, u32),
    Priv(u16, u16, u32),
    Super(u16, u16, u16),
}

/// Expression that cannot assign to local variables or suspend.
fn simple(e: &Expr) -> bool {
    match e {
        Expr::Lit(_) | Expr::Ident(..) | Expr::This(_) | Expr::Regex(..) => true,
        Expr::Member(o, ..) => simple(o),
        Expr::Index(o, k, _) => simple(o) && simple(k),
        Expr::Binary(_, x, y) => simple(x) && simple(y),
        Expr::Unary(_, x) | Expr::Paren(x) | Expr::Typeof(x) => simple(x),
        Expr::Call(f, v, _) => simple(f) && v.iter().all(simple),
        _ => false,
    }
}
fn small(e: &Expr) -> Option<i16> {
    if let Expr::Lit(v) = e {
        if v.is_int() && v.as_int() as i16 as i32 == v.as_int() {
            return Some(v.as_int() as i16);
        }
    }
    None
}
