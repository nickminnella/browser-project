//! Recursive-descent parser. Builds the AST and the scope tree in one pass.
use crate::ast::*;
use crate::lexer::*;
use crate::module::Phase;
use crate::string::*;
use crate::value::*;
use crate::Vm;
use std::collections::HashSet;
use std::rc::Rc;

pub struct SyntaxError {
    pub msg: String,
    pub pos: u32,
}
type R<X> = Result<X, SyntaxError>;
impl From<LexErr> for SyntaxError {
    fn from(e: LexErr) -> Self {
        SyntaxError { msg: e.0, pos: e.1 }
    }
}

#[derive(Clone, Copy)]
struct Ctx {
    is_async: bool,
    is_gen: bool,
    strict: bool,
    ret: bool,
    func: bool,
    super_prop: bool,
    super_call: bool,
    new_target: bool,
    static_block: bool,
    params: bool,
    class_field: bool,
}

pub struct Parser<'v, 's> {
    vm: &'v mut Vm,
    lx: Lexer<'s>,
    tok: Token,
    prev_end: u32,
    pub scopes: Vec<Scope>,
    cur: ScopeId,
    c: Ctx,
    labels: Vec<(Atom, bool)>,
    breakable: u32,
    loops: u32,
    arrows: HashSet<u32>,
    scanned: usize,
    /// Position of an unresolved `{a = 1}` that must become a pattern.
    cover: Option<u32>,
    pub requests: Vec<Request>,
    pub imports: Vec<ImportEntry>,
    pub exports: Vec<ExportEntry>,
    export_names: HashSet<Atom>,
    local_exports: Vec<(Atom, u32)>,
    special_fns: HashSet<(usize, Atom)>,
    module: bool,
    tla: bool,
    /// End of the last labelled function declaration.
    label_fn: u32,
    /// Decorators before `export`, for the class that follows.
    decorators: Vec<Expr>,
    dec_start: Option<u32>,
    /// Height of the tallest part of the syntax tree finished so far inside
    /// the construct being parsed.
    height: u32,
    /// Whether `in` ends the expression, as in the head of a `for`.
    no_in: bool,
    /// Private names: declared per open class, and used-but-unresolved.
    privs: Vec<(Vec<(Atom, u8)>, Vec<(Atom, u32)>)>,
    outer_privs: Vec<Atom>,
}
/// What an enclosing scope permits for direct eval code.
#[derive(Default, Clone)]
pub struct EvalCtx {
    pub strict: bool,
    pub super_prop: bool,
    pub super_call: bool,
    pub new_target: bool,
    pub privs: Vec<Atom>,
    pub class_field: bool,
}

const NOPARAMS: Vec<PatElem> = vec![];
/// The tallest syntax tree that is accepted. A tree is dropped, and walked, by
/// functions that call themselves for each level, so this bounds the native
/// stack they need. Recursion in the parser and the compiler is bounded by the
/// stack that is left instead, see [`Vm::deep`].
const MAX_HEIGHT: u32 = 30_000;

pub fn parse_program(vm: &mut Vm, src: &str, kind: FnKind, ev: Option<&EvalCtx>) -> R<Program> {
    let module = kind == FnKind::Module;
    let mut lx = Lexer::new(src);
    lx.module = module;
    let tok = Token {
        t: T::Eof,
        start: 0,
        end: 0,
        nl: true,
        esc: false,
        atom: PropKey::NONE,
        val: Value::UNDEF,
        cooked: None,
        raw: None,
        tail: false,
        octal: false,
    };
    let e = ev.cloned().unwrap_or_default();
    let c = Ctx {
        is_async: module,
        is_gen: false,
        strict: module || e.strict,
        ret: false,
        func: false,
        super_prop: e.super_prop,
        super_call: e.super_call,
        new_target: e.new_target,
        static_block: false,
        params: false,
        class_field: e.class_field,
    };
    let mut p = Parser {
        vm,
        lx,
        tok,
        prev_end: 0,
        scopes: vec![],
        cur: 0,
        c,
        labels: vec![],
        breakable: 0,
        loops: 0,
        arrows: HashSet::new(),
        scanned: 0,
        cover: None,
        requests: vec![],
        imports: vec![],
        exports: vec![],
        export_names: HashSet::new(),
        local_exports: vec![],
        special_fns: HashSet::new(),
        module,
        tla: false,
        label_fn: 0,
        decorators: vec![],
        dec_start: None,
        height: 0,
        no_in: false,
        privs: vec![],
        outer_privs: e.privs,
    };
    let s = p.open(true);
    p.advance()?;
    let strict = p.directives()?;
    if strict {
        p.c.strict = true;
    }
    let mut body = vec![];
    while p.tok.t != T::Eof {
        let s = p.item()?;
        body.push(s);
    }
    if let Some(n) = p.local_exports.iter().find(|(n, _)| !p.scopes[s].map.contains_key(n)) {
        let n = *n;
        let m = format!("Export '{}' is not defined in module", p.name(n.0));
        return p.err_at(m, n.1);
    }
    p.scopes[s].strict = p.c.strict;
    p.close();
    let end = p.lx.b.len() as u32;
    let func = Func {
        name: PropKey::NONE,
        params: NOPARAMS,
        rest: None,
        body,
        scope: s,
        body_scope: None,
        kind,
        arrow: false,
        is_async: module && p.tla,
        is_gen: false,
        strict: p.c.strict,
        simple: true,
        len: 0,
        src: (0, end),
    };
    Ok(Program { func, scopes: p.scopes, requests: p.requests, imports: p.imports, exports: p.exports, has_tla: p.tla })
}
/// Parses `new Function(params, body)` source as a single function expression.
pub fn parse_function_expr(vm: &mut Vm, src: &str) -> R<Program> {
    let mut pr = parse_program(vm, src, FnKind::Program, None)?;
    if pr.func.body.len() != 1 {
        return Err(SyntaxError { msg: "Unexpected token".into(), pos: 0 });
    }
    pr.func.strict = false;
    Ok(pr)
}

impl<'v, 's> Parser<'v, 's> {
    fn name(&self, a: Atom) -> String {
        self.vm.atom_str(a).to_rust()
    }
    fn err_at<X>(&self, m: impl Into<String>, pos: u32) -> R<X> {
        Err(SyntaxError { msg: m.into(), pos })
    }
    fn err<X>(&self, m: impl Into<String>) -> R<X> {
        self.err_at(m, self.tok.start)
    }
    fn unexpected<X>(&self) -> R<X> {
        match self.tok.t {
            T::Eof => self.err("Unexpected end of input"),
            T::Id => self.err(format!("Unexpected identifier '{}'", self.name(self.tok.atom))),
            T::Num | T::Str | T::Template => self.err(format!("Unexpected {}", tok_text(self.tok.t))),
            t => self.err(format!("Unexpected token '{}'", tok_text(t))),
        }
    }
    fn advance(&mut self) -> R<()> {
        self.prev_end = self.tok.end;
        self.tok = self.lx.next(self.vm)?;
        Ok(())
    }
    #[inline]
    fn is(&self, t: T) -> bool {
        self.tok.t == t
    }
    fn eat(&mut self, t: T) -> R<bool> {
        if self.tok.t == t {
            if t.is_kw() && self.tok.esc {
                return self.err("Keyword must not contain escaped characters");
            }
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn expect(&mut self, t: T) -> R<()> {
        if self.eat(t)? {
            Ok(())
        } else {
            self.unexpected()
        }
    }
    fn is_id(&self, x: Atom) -> bool {
        self.tok.t == T::Id && self.tok.atom == x && !self.tok.esc
    }
    fn semi(&mut self) -> R<()> {
        if self.is(T::Semi) {
            return self.advance();
        }
        if self.is(T::RBrace) || self.is(T::Eof) || self.tok.nl {
            Ok(())
        } else {
            self.unexpected()
        }
    }
    fn peek(&mut self) -> R<Token> {
        let p = self.lx.pos;
        let t = self.lx.next(self.vm);
        self.lx.pos = p;
        Ok(t?)
    }

    // ---- scopes ----
    /// Parses a construct that can contain itself.
    fn nested<X>(&mut self, f: impl FnOnce(&mut Self) -> R<X>) -> R<X> {
        if self.vm.deep() {
            return self.err("Too much nesting");
        }
        let outer = std::mem::replace(&mut self.height, 0);
        let r = f(self)?;
        self.link()?;
        self.height = self.height.max(outer);
        Ok(r)
    }
    /// Puts one more level on top of the tree.
    fn link(&mut self) -> R<()> {
        self.height += 1;
        if self.height > MAX_HEIGHT {
            return self.err("Too much nesting");
        }
        Ok(())
    }
    /// Parses with a height of its own, for loops that chain onto a tree.
    fn measured<X>(&mut self, f: impl FnOnce(&mut Self) -> R<X>) -> R<X> {
        let outer = std::mem::replace(&mut self.height, 0);
        let r = f(self);
        self.height = self.height.max(outer);
        r
    }
    fn open(&mut self, is_func: bool) -> ScopeId {
        let parent = if self.scopes.is_empty() { None } else { Some(self.cur) };
        self.scopes.push(Scope { parent, is_func, ..Default::default() });
        self.cur = self.scopes.len() - 1;
        self.cur
    }
    /// Resolves references and propagates the rest to the parent scope.
    fn close(&mut self) {
        let id = self.cur;
        let sc = &mut self.scopes[id];
        let refs = std::mem::take(&mut sc.refs);
        let (is_func, arrow, ev, parent) = (sc.is_func, sc.is_arrow || sc.is_body, sc.has_eval, sc.parent);
        let body = sc.is_body;
        if is_func && !arrow && (parent.is_some() || self.module) {
            for s in [a::this_, a::nt, a::func, a::arguments] {
                if (parent.is_some() || s == a::this_) && (refs.contains_key(&s) || ev) && !sc.map.contains_key(&s) {
                    sc.map.insert(s, sc.vars.len());
                    sc.vars.push(Var { name: s, kind: VarKind::Special, captured: false, early: false, pos: 0 });
                }
            }
        }
        if is_func && ev && !sc.strict && (parent.is_some()) {
            sc.map.insert(a::evalvars, sc.vars.len());
            sc.vars.push(Var { name: a::evalvars, kind: VarKind::Special, captured: true, early: false, pos: 0 });
        }
        if ev {
            for v in sc.vars.iter_mut() {
                v.captured = true;
            }
        }
        if is_func
            && !arrow
            && sc.simple
            && !sc.strict
            && sc.map.get(&a::arguments).is_some_and(|i| sc.vars[*i].kind == VarKind::Special)
            && (ev
                || sc.args_leaks > 0
                || sc
                    .vars
                    .iter()
                    .any(|v| v.kind == VarKind::Param && refs.get(&v.name).is_some_and(|f| f & WRITE != 0)))
        {
            for v in sc.vars.iter_mut().filter(|v| v.kind == VarKind::Param) {
                v.captured = true;
                sc.mapped = true;
            }
        }
        for (n, f) in refs {
            let sc = &mut self.scopes[id];
            if let Some(i) = sc.map.get(&n) {
                if f & CROSS != 0 {
                    sc.vars[*i].captured = true;
                }
                continue;
            }
            if let Some(p) = parent {
                *self.scopes[p].refs.entry(n).or_insert(0) |= f | if is_func && !body { CROSS } else { 0 };
            }
        }
        if let Some(p) = parent {
            if ev {
                self.scopes[p].has_eval = true;
            }
            self.cur = p;
        }
    }
    fn refer(&mut self, n: Atom) {
        let c = self.cur;
        self.scopes[c].refs.entry(n).or_insert(0);
    }
    fn written(&mut self, n: Atom) {
        let c = self.cur;
        *self.scopes[c].refs.entry(n).or_insert(0) |= WRITE;
    }
    /// Counts uses of `arguments` (1) and those found to be harmless (-1).
    fn args_leak(&mut self, by: i32) {
        let mut s = self.cur;
        while !self.scopes[s].is_func || self.scopes[s].is_arrow || self.scopes[s].is_body {
            let Some(p) = self.scopes[s].parent else { return };
            s = p;
        }
        self.scopes[s].args_leaks += by;
    }
    /// `arguments[i]` is about to be assigned, deleted or called.
    fn args_target(&mut self, e: &Expr, by: i32) {
        if let Expr::Index(o, ..) = e {
            if is_args(o) {
                self.args_leak(by);
            }
        }
    }
    fn add_var(&mut self, s: ScopeId, n: Atom, mut kind: VarKind, pos: u32) {
        let sc = &mut self.scopes[s];
        if n == a::arguments && kind == VarKind::Var && sc.is_func && !sc.is_arrow && sc.parent.is_some() {
            // A `var` of this name starts out as the arguments object.
            if sc.is_body {
                let p = sc.parent.unwrap();
                self.scopes[p].refs.entry(n).or_insert(0);
            } else {
                kind = VarKind::Special;
            }
        }
        let sc = &mut self.scopes[s];
        if let Some(i) = sc.map.get(&n) {
            let v = &mut sc.vars[*i];
            if kind == VarKind::Func && v.kind != VarKind::Param || v.kind == VarKind::FnName {
                v.kind = kind;
            }
            return;
        }
        let early = sc.refs.contains_key(&n) || sc.is_switch;
        sc.map.insert(n, sc.vars.len());
        sc.vars.push(Var { name: n, kind, captured: false, early, pos });
    }
    fn declare(&mut self, n: Atom, kind: VarKind, pos: u32) -> R<()> {
        let dup = |p: &Self| p.err_at(format!("Identifier '{}' has already been declared", p.name(n)), pos);
        if kind == VarKind::Var {
            let mut s = self.cur;
            loop {
                let sc = &self.scopes[s];
                if let Some(i) = sc.map.get(&n) {
                    let k = sc.vars[*i].kind;
                    if k.lexical()
                        || k == VarKind::Import
                        || k == VarKind::Func && (!sc.is_func || self.module && sc.parent.is_none())
                    {
                        return dup(self);
                    }
                }
                if sc.is_func {
                    break;
                }
                self.scopes[s].hoisted.push(n);
                s = self.scopes[s].parent.unwrap();
            }
            self.add_var(s, n, VarKind::Var, 0);
            return Ok(());
        }
        let s = self.cur;
        let sc = &self.scopes[s];
        if kind.lexical() && n == a::let_ {
            return self.err_at("let is disallowed as a lexically bound name", pos);
        }
        if kind.lexical() || kind == VarKind::Import || kind == VarKind::Func {
            if let Some(i) = sc.map.get(&n) {
                let k = sc.vars[*i].kind;
                let k = if k == VarKind::Special && n == a::arguments { VarKind::Var } else { k };
                let top = sc.is_func && !(self.module && sc.parent.is_none());
                let ok = kind == VarKind::Func
                    && (top && matches!(k, VarKind::Var | VarKind::Func | VarKind::Param)
                        || !self.c.strict && k == VarKind::Func && !sc.is_func)
                    || k == VarKind::FnName;
                if !ok {
                    return dup(self);
                }
            }
            if !sc.is_func && sc.hoisted.contains(&n) {
                return dup(self);
            }
            if sc.is_body && kind.lexical() {
                let q = &self.scopes[sc.parent.unwrap()];
                if q.map.get(&n).is_some_and(|i| q.vars[*i].kind == VarKind::Param) {
                    return dup(self);
                }
            }
            // Catch parameters and simple function parameters share a scope with the body.
        }
        self.add_var(s, n, kind, pos);
        Ok(())
    }
    fn check_binding(&self, n: Atom, pos: u32) -> R<()> {
        if self.c.strict && (n == a::eval || n == a::arguments) {
            return self.err_at("Unexpected eval or arguments in strict mode", pos);
        }
        Ok(())
    }
    fn reserved(&self, t: &Token) -> bool {
        if t.t != T::Id {
            return true;
        }
        let n = t.atom;
        if n == a::await_ {
            return self.module || self.c.is_async || self.c.static_block;
        }
        if n == a::yield_ {
            return self.c.strict || self.c.is_gen;
        }
        if self.c.strict {
            if n == a::let_ || n == a::static_ {
                return true;
            }
            return matches!(
                &*self.name(n),
                "implements" | "interface" | "package" | "private" | "protected" | "public"
            );
        }
        false
    }
    fn ident(&mut self) -> R<(Atom, u32)> {
        if self.reserved(&self.tok) {
            return self.unexpected();
        }
        let r = (self.tok.atom, self.tok.start);
        self.advance()?;
        Ok(r)
    }
    fn binding_ident(&mut self) -> R<(Atom, u32)> {
        let r = self.ident()?;
        self.check_binding(r.0, r.1)?;
        Ok(r)
    }

    // ---- statements ----
    fn directives(&mut self) -> R<bool> {
        let save = (self.lx.pos, self.tok.clone(), self.prev_end);
        let (mut strict, mut octal) = (false, false);
        while self.is(T::Str) {
            let raw = &self.lx.src[self.tok.start as usize + 1..self.tok.end as usize - 1];
            let us = raw == "use strict";
            octal |= self.tok.octal;
            self.advance()?;
            if !(self.is(T::Semi)
                || self.is(T::RBrace)
                || self.is(T::Eof)
                || self.tok.nl
                    && !matches!(
                        self.tok.t,
                        T::Dot
                            | T::LParen
                            | T::LBrack
                            | T::Plus
                            | T::Comma
                            | T::Question
                            | T::In
                            | T::Instanceof
                            | T::Eq
                            | T::Minus
                            | T::Star
                            | T::Slash
                            | T::Template
                    ))
            {
                break;
            }
            strict |= us;
            if self.is(T::Semi) {
                self.advance()?;
            }
        }
        if strict && octal {
            return self.err("Octal escape sequences are not allowed in strict mode.");
        }
        (self.lx.pos, self.tok, self.prev_end) = save;
        Ok(strict)
    }
    fn item(&mut self) -> R<Stmt> {
        self.nested(Self::item_inner)
    }
    fn item_inner(&mut self) -> R<Stmt> {
        if self.tok.esc && self.tok.t.is_kw() {
            return self.unexpected();
        }
        let using = self.is(T::Id) && self.using_ahead(false)?.is_some();
        if self.is(T::At) && self.decorated_export()? {
            return self.export();
        }
        match self.tok.t {
            T::Function => {
                self.func_decl(false)?;
                self.fd_result()
            }
            T::Class | T::At => {
                let pos = self.tok.start;
                let c = self.class(true)?;
                self.declare_class(&c, pos)?;
                Ok(Stmt::Class(Box::new(c)))
            }
            T::Const => self.lexical(VarKind::Const),
            T::Id if self.is_id(a::let_) => {
                let n = self.peek()?;
                if matches!(n.t, T::LBrack | T::LBrace) || n.t == T::Id {
                    return self.lexical(VarKind::Let);
                }
                if n.t.is_kw() && !matches!(n.t, T::In | T::Instanceof) {
                    return self.lexical(VarKind::Let);
                }
                self.stmt()
            }
            T::Id if using => {
                let sc = &self.scopes[self.cur];
                if sc.is_switch || sc.parent.is_none() && !self.module {
                    return self.err("Using declarations are only allowed inside blocks, functions and modules");
                }
                let s = self.using(false)?;
                self.semi()?;
                Ok(s)
            }
            T::Id if self.is_id(a::async_) => {
                let n = self.peek()?;
                if n.t == T::Function && !n.nl {
                    self.func_decl(false)?;
                    return self.fd_result();
                }
                self.stmt()
            }
            T::Import if self.module || true => {
                let n = self.peek()?;
                if matches!(n.t, T::LParen | T::Dot) {
                    return self.stmt();
                }
                if !self.module || self.cur != 0 {
                    return self.err("Cannot use import statement outside a module");
                }
                self.import()
            }
            T::Export => {
                if !self.module || self.cur != 0 {
                    return self.unexpected();
                }
                self.export()
            }
            _ => self.stmt(),
        }
    }
    fn declare_class(&mut self, c: &Class, pos: u32) -> R<()> {
        let e = self.prev_end;
        let _ = pos;
        self.declare(c.name.unwrap(), VarKind::Class, e)
    }
    /// The function was registered in its scope; a hoist marker may be needed.
    fn fd_result(&mut self) -> R<Stmt> {
        let sc = &self.scopes[self.cur];
        if sc.is_func || self.c.strict {
            return Ok(Stmt::Empty);
        }
        let (n, f) = sc.funcs.last().unwrap();
        let (n, plain) = (*n, !f.is_async && !f.is_gen);
        if !plain {
            return Ok(Stmt::Empty);
        }
        let mut s = sc.parent.unwrap();
        loop {
            let sc = &self.scopes[s];
            if let Some(i) = sc.map.get(&n) {
                let k = sc.vars[*i].kind;
                if k.lexical() || k == VarKind::Param || k == VarKind::Import || k == VarKind::Func && !sc.is_func {
                    return Ok(Stmt::Empty);
                }
            }
            if sc.is_func {
                break;
            }
            s = sc.parent.unwrap();
        }
        if self.scopes[s].is_body {
            let q = &self.scopes[self.scopes[s].parent.unwrap()];
            if q.map.get(&n).is_some_and(|i| q.vars[*i].kind == VarKind::Param) {
                return Ok(Stmt::Empty);
            }
        }
        let mut q = self.scopes[self.cur].parent.unwrap();
        while !self.scopes[q].is_func {
            self.scopes[q].hoisted.push(n);
            q = self.scopes[q].parent.unwrap();
        }
        self.add_var(s, n, VarKind::Var, 0);
        self.scopes[s].refs.entry(n).or_insert(0);
        Ok(Stmt::FuncHoist(n))
    }
    fn func_decl(&mut self, default: bool) -> R<Atom> {
        let start = self.tok.start;
        let is_async = self.is_id(a::async_);
        if is_async {
            self.advance()?;
        }
        self.advance()?;
        let is_gen = self.eat(T::Star)?;
        let (n, pos) = if default && self.is(T::LParen) { (a::default, start) } else { self.binding_ident()? };
        // Only plain functions may be redeclared in a sloppy block.
        let plain = !is_async && !is_gen;
        let at = (self.cur, n);
        if !self.scopes[self.cur].is_func
            && self.scopes[self.cur].map.contains_key(&n)
            && (!plain || self.special_fns.contains(&at))
        {
            return self.err_at(format!("Identifier '{}' has already been declared", self.name(n)), pos);
        }
        if !plain {
            self.special_fns.insert(at);
        }
        self.declare(n, VarKind::Func, pos)?;
        if self.scopes[self.cur].is_func {
            self.written(n);
        }
        let f = self.function(n, FnKind::Normal, is_async, is_gen, start)?;
        let c = self.cur;
        self.scopes[c].funcs.push((n, Rc::new(f)));
        Ok(n)
    }
    fn lexical(&mut self, kind: VarKind) -> R<Stmt> {
        self.advance()?;
        let s = self.var_list(kind, false)?;
        self.semi()?;
        Ok(s)
    }
    /// Whether a `using` (false) or `await using` (true) declaration starts here.
    fn using_ahead(&mut self, for_head: bool) -> R<Option<bool>> {
        let is_await = self.is_id(a::await_) && self.c.is_async;
        if !is_await && !self.is_id(a::using) {
            return Ok(None);
        }
        let p = self.lx.pos;
        let mut n = self.lx.next(self.vm)?;
        let mut ok = true;
        if is_await {
            ok = n.t == T::Id && n.atom == a::using && !n.esc && !n.nl;
            n = self.lx.next(self.vm)?;
        }
        ok &= n.t == T::Id && !n.nl;
        if ok && for_head && !is_await && n.atom == a::of {
            ok = self.lx.next(self.vm)?.t == T::Eq;
        }
        self.lx.pos = p;
        Ok(ok.then_some(is_await))
    }
    fn using(&mut self, for_head: bool) -> R<Stmt> {
        let start = self.tok.start;
        let is_await = self.is_id(a::await_);
        if is_await {
            self.tla |= self.module && !self.c.func;
            self.advance()?;
        }
        self.advance()?;
        let Stmt::Var(_, v) = self.var_list(VarKind::Const, for_head)? else { unreachable!() };
        if v.iter().any(|x| !matches!(x.0, Pat::Ident(..))) {
            return self.err_at("Using declarations may not have patterns", start);
        }
        self.scopes[self.cur].using |= if is_await { 2 } else { 1 };
        Ok(Stmt::Using(is_await, v))
    }
    fn var_list(&mut self, kind: VarKind, for_head: bool) -> R<Stmt> {
        let mut v = vec![];
        loop {
            let pos = self.tok.start;
            let i0 = self.scopes[self.cur].vars.len();
            let p = self.binding(kind)?;
            let mut init = None;
            if self.eat(T::Eq)? {
                let c = self.cur;
                let had: Vec<Atom> = if kind.lexical() {
                    self.scopes[c].vars[i0..]
                        .iter()
                        .map(|v| v.name)
                        .filter(|n| !self.scopes[c].refs.contains_key(n))
                        .collect()
                } else {
                    vec![]
                };
                init = Some(self.assign_in(!for_head)?);
                self.name_fn(&p, &mut init);
                for n in had {
                    let sc = &mut self.scopes[c];
                    if sc.refs.contains_key(&n) {
                        let i = sc.map[&n];
                        sc.vars[i].early = true;
                    }
                }
            } else if !(for_head && (self.is(T::In) || self.is_id(a::of))) {
                if kind == VarKind::Const {
                    return self.err_at("Missing initializer in const declaration", pos);
                }
                if !matches!(p, Pat::Ident(..)) {
                    return self.err_at("Missing initializer in destructuring declaration", pos);
                }
            }
            let (e, c) = (self.prev_end, self.cur);
            if kind.lexical() {
                for x in &mut self.scopes[c].vars[i0..] {
                    x.pos = e;
                }
            }
            v.push((p, init));
            if !self.eat(T::Comma)? {
                break;
            }
        }
        Ok(Stmt::Var(kind, v))
    }
    fn name_fn(&self, p: &Pat, e: &mut Option<Expr>) {
        if let (Pat::Ident(n, _), Some(e)) = (p, e) {
            set_name(e, *n);
        }
    }
    fn bound(&mut self, n: Atom, kind: VarKind, pos: u32) -> R<()> {
        self.declare(n, kind, pos)?;
        if kind == VarKind::Var {
            self.written(n);
        }
        Ok(())
    }
    /// Binding pattern; declares names as it goes.
    fn binding(&mut self, kind: VarKind) -> R<Pat> {
        self.nested(|s| s.binding_inner(kind))
    }
    fn binding_inner(&mut self, kind: VarKind) -> R<Pat> {
        match self.tok.t {
            T::LBrack => {
                self.advance()?;
                let mut v = vec![];
                let mut rest = None;
                while !self.is(T::RBrack) {
                    if self.eat(T::Comma)? {
                        v.push(None);
                        continue;
                    }
                    if self.eat(T::Ellipsis)? {
                        rest = Some(Box::new(self.binding(kind)?));
                        break;
                    }
                    v.push(Some(self.binding_elem(kind)?));
                    if !self.is(T::RBrack) {
                        self.expect(T::Comma)?;
                    }
                }
                self.expect(T::RBrack)?;
                Ok(Pat::Array(v, rest))
            }
            T::LBrace => {
                self.advance()?;
                let mut v = vec![];
                let mut rest = None;
                while !self.is(T::RBrace) {
                    if self.eat(T::Ellipsis)? {
                        let (n, p) = self.binding_ident()?;
                        self.bound(n, kind, p)?;
                        rest = Some(Box::new(Pat::Ident(n, p)));
                        break;
                    }
                    let t = self.tok.clone();
                    let n = self.prop_name()?;
                    let el = if self.eat(T::Colon)? {
                        self.binding_elem(kind)?
                    } else {
                        let PropName::Static(n) = n else { return self.unexpected() };
                        if t.t != T::Id || self.reserved(&t) {
                            return self.err_at(format!("Unexpected token '{}'", self.name(n)), t.start);
                        }
                        self.check_binding(n, t.start)?;
                        self.bound(n, kind, t.start)?;
                        let p = Pat::Ident(n, t.start);
                        let mut def = if self.eat(T::Eq)? { Some(self.assign()?) } else { None };
                        self.name_fn(&p, &mut def);
                        PatElem { pat: p, def }
                    };
                    v.push((n, el));
                    if !self.is(T::RBrace) {
                        self.expect(T::Comma)?;
                    }
                }
                self.expect(T::RBrace)?;
                Ok(Pat::Object(v, rest))
            }
            _ => {
                let (n, p) = self.binding_ident()?;
                self.bound(n, kind, p)?;
                Ok(Pat::Ident(n, p))
            }
        }
    }
    fn binding_elem(&mut self, kind: VarKind) -> R<PatElem> {
        let pat = self.binding(kind)?;
        let mut def = if self.eat(T::Eq)? { Some(self.assign()?) } else { None };
        self.name_fn(&pat, &mut def);
        Ok(PatElem { pat, def })
    }
    fn block(&mut self) -> R<Stmt> {
        let s = self.open(false);
        self.expect(T::LBrace)?;
        let mut v = vec![];
        while !self.is(T::RBrace) {
            if self.is(T::Eof) {
                return self.unexpected();
            }
            v.push(self.item()?);
        }
        self.advance()?;
        self.close();
        Ok(Stmt::Block(s, v))
    }
    fn paren(&mut self) -> R<Expr> {
        self.expect(T::LParen)?;
        let e = self.expr()?;
        self.expect(T::RParen)?;
        Ok(e)
    }
    /// Statement in a position where declarations are not allowed.
    fn sub(&mut self) -> R<Stmt> {
        let start = self.tok.start;
        let s = self.sub_labelled()?;
        if matches!(s, Stmt::Labeled(..)) && self.label_fn == self.prev_end {
            return self.err_at("Functions cannot be labelled inside another statement", start);
        }
        Ok(s)
    }
    fn sub_labelled(&mut self) -> R<Stmt> {
        if self.is(T::Class) || self.is(T::At) || self.is(T::Const) || self.is(T::Function) {
            return self.unexpected();
        }
        if self.is_id(a::let_) {
            let n = self.peek()?;
            if n.t == T::LBrack || !n.nl && matches!(n.t, T::Id | T::LBrace) {
                return self.err("Lexical declaration cannot appear in a single-statement context");
            }
        }
        if self.is_id(a::async_) {
            let n = self.peek()?;
            if n.t == T::Function && !n.nl {
                return self.err("Async functions can only be declared at the top level or inside a block.");
            }
        }
        self.stmt()
    }
    fn if_body(&mut self) -> R<Stmt> {
        if self.is(T::Function) && !self.c.strict {
            let s = self.open(false);
            self.func_decl(false)?;
            if self.scopes[s].funcs.last().is_some_and(|f| f.1.is_gen) {
                return self.err("Generators can only be declared at the top level or inside a block.");
            }
            let h = self.fd_result()?;
            self.close();
            return Ok(Stmt::Block(s, vec![h]));
        }
        self.sub()
    }
    fn loop_body(&mut self) -> R<Box<Stmt>> {
        self.loops += 1;
        self.breakable += 1;
        let l = self.labels.len();
        let b = self.sub()?;
        self.labels.truncate(l);
        self.loops -= 1;
        self.breakable -= 1;
        Ok(Box::new(b))
    }
    fn stmt(&mut self) -> R<Stmt> {
        self.nested(Self::stmt_inner)
    }
    fn stmt_inner(&mut self) -> R<Stmt> {
        let start = self.tok.start;
        if self.tok.esc && self.tok.t.is_kw() {
            return self.unexpected();
        }
        match self.tok.t {
            T::LBrace => self.block(),
            T::Semi => {
                self.advance()?;
                Ok(Stmt::Empty)
            }
            T::Var => {
                self.advance()?;
                let s = self.var_list(VarKind::Var, false)?;
                self.semi()?;
                Ok(s)
            }
            T::If => {
                self.advance()?;
                let c = self.paren()?;
                let t = Box::new(self.if_body()?);
                let e = if self.eat(T::Else)? { Some(Box::new(self.if_body()?)) } else { None };
                Ok(Stmt::If(c, t, e))
            }
            T::For => self.for_stmt(),
            T::While => {
                self.advance()?;
                let c = self.paren()?;
                Ok(Stmt::While(c, self.loop_body()?))
            }
            T::Do => {
                self.advance()?;
                let b = self.loop_body()?;
                self.expect(T::While)?;
                let c = self.paren()?;
                self.eat(T::Semi)?;
                Ok(Stmt::DoWhile(b, c))
            }
            T::Break | T::Continue => {
                let br = self.is(T::Break);
                self.advance()?;
                let mut l = None;
                if self.is(T::Id) && !self.tok.nl {
                    let (n, p) = self.ident()?;
                    match self.labels.iter().rev().find(|x| x.0 == n) {
                        None => return self.err_at(format!("Undefined label '{}'", self.name(n)), p),
                        Some((_, lp)) => {
                            if !br && !lp {
                                return self.err_at(
                                    format!(
                                        "Illegal continue statement: '{}' does not denote an iteration statement",
                                        self.name(n)
                                    ),
                                    p,
                                );
                            }
                        }
                    }
                    l = Some(n);
                } else if br && self.breakable == 0 {
                    return self.err_at("Illegal break statement", start);
                } else if !br && self.loops == 0 {
                    return self.err_at("Illegal continue statement: no surrounding iteration statement", start);
                }
                self.semi()?;
                Ok(if br { Stmt::Break(l) } else { Stmt::Continue(l) })
            }
            T::Return => {
                if !self.c.ret {
                    return self.err("Illegal return statement");
                }
                self.advance()?;
                let e = if self.is(T::Semi) || self.is(T::RBrace) || self.is(T::Eof) || self.tok.nl {
                    None
                } else {
                    Some(self.expr()?)
                };
                self.semi()?;
                Ok(Stmt::Return(e))
            }
            T::Throw => {
                self.advance()?;
                if self.tok.nl {
                    return self.err("Illegal newline after throw");
                }
                let e = self.expr()?;
                self.semi()?;
                Ok(Stmt::Throw(e, start))
            }
            T::Try => {
                self.advance()?;
                let b = Box::new(self.block()?);
                let mut h = None;
                if self.eat(T::Catch)? {
                    let s = self.open(false);
                    self.scopes[s].is_catch = true;
                    let mut p = None;
                    if self.eat(T::LParen)? {
                        let simple = self.is(T::Id);
                        p = Some(self.binding(if simple { VarKind::Catch } else { VarKind::Let })?);
                        for v in &mut self.scopes[s].vars {
                            v.early = !simple;
                        }
                        self.expect(T::RParen)?;
                    }
                    let b = self.block()?;
                    if let Stmt::Block(bs, _) = &b {
                        let c = self.cur;
                        for v in &self.scopes[*bs].vars {
                            if self.scopes[c].map.contains_key(&v.name) {
                                return self
                                    .err(format!("Identifier '{}' has already been declared", self.name(v.name)));
                            }
                        }
                    }
                    self.close();
                    h = Some((s, p, Box::new(b)));
                }
                let f = if self.eat(T::Finally)? { Some(Box::new(self.block()?)) } else { None };
                if h.is_none() && f.is_none() {
                    return self.err("Missing catch or finally after try");
                }
                Ok(Stmt::Try(b, h, f))
            }
            T::Switch => {
                self.advance()?;
                let d = self.paren()?;
                let s = self.open(false);
                self.scopes[s].is_switch = true;
                self.expect(T::LBrace)?;
                self.breakable += 1;
                let mut cases = vec![];
                let mut def = false;
                while !self.eat(T::RBrace)? {
                    let c = if self.eat(T::Default)? {
                        if def {
                            return self.err("More than one default clause in switch statement");
                        }
                        def = true;
                        None
                    } else {
                        self.expect(T::Case)?;
                        Some(self.expr()?)
                    };
                    self.expect(T::Colon)?;
                    let mut b = vec![];
                    while !matches!(self.tok.t, T::Case | T::Default | T::RBrace) {
                        if self.is(T::Eof) {
                            return self.unexpected();
                        }
                        b.push(self.item()?);
                    }
                    cases.push((c, b));
                }
                self.breakable -= 1;
                self.close();
                Ok(Stmt::Switch(d, s, cases))
            }
            T::With => {
                if self.c.strict {
                    return self.err("Strict mode code may not include a with statement");
                }
                self.advance()?;
                let o = self.paren()?;
                let s = self.open(false);
                self.scopes[s].with_var = true;
                let n = self.vm.intern("%with");
                self.add_var(s, n, VarKind::Special, 0);
                self.scopes[s].vars[0].captured = true;
                let b = self.sub()?;
                self.close();
                Ok(Stmt::With(o, s, Box::new(b)))
            }
            T::Debugger => {
                self.advance()?;
                self.semi()?;
                Ok(Stmt::Empty)
            }
            T::Function | T::Class | T::At => self.unexpected(),
            T::Import => {
                let n = self.peek()?;
                if matches!(n.t, T::LParen | T::Dot) {
                    let e = self.expr()?;
                    self.semi()?;
                    Ok(Stmt::Expr(e))
                } else {
                    self.unexpected()
                }
            }
            T::Id => {
                if self.lx.pk(0) == b':' || self.peek()?.t == T::Colon {
                    let (n, p) = self.ident()?;
                    self.advance()?;
                    if self.labels.iter().any(|l| l.0 == n) {
                        return self.err_at(format!("Label '{}' has already been declared", self.name(n)), p);
                    }
                    let mut q = self.tok.t;
                    if q == T::Id {
                        // `a: b: for` - labels chain to the loop
                        let (pos, tk, pe) = (self.lx.pos, self.tok.clone(), self.prev_end);
                        while self.is(T::Id) {
                            self.advance()?;
                            if !self.is(T::Colon) {
                                break;
                            }
                            self.advance()?;
                        }
                        q = self.tok.t;
                        (self.lx.pos, self.tok, self.prev_end) = (pos, tk, pe);
                    }
                    self.labels.push((n, matches!(q, T::For | T::While | T::Do)));
                    let b = if self.is(T::Function) && !self.c.strict {
                        if self.peek()?.t == T::Star {
                            return self.unexpected();
                        }
                        self.func_decl(false)?;
                        self.label_fn = self.prev_end;
                        self.fd_result()?
                    } else {
                        self.sub_labelled()?
                    };
                    self.labels.pop();
                    return Ok(Stmt::Labeled(n, Box::new(b)));
                }
                let e = self.expr()?;
                self.semi()?;
                Ok(Stmt::Expr(e))
            }
            _ => {
                let e = self.expr()?;
                self.semi()?;
                Ok(Stmt::Expr(e))
            }
        }
    }
    fn for_stmt(&mut self) -> R<Stmt> {
        self.advance()?;
        let is_await = if self.is_id(a::await_) {
            if !self.c.is_async {
                return self.unexpected();
            }
            if self.module && !self.c.func {
                self.tla = true;
            }
            self.advance()?;
            true
        } else {
            false
        };
        self.expect(T::LParen)?;
        let s = self.open(false);
        let mut init = None;
        let mut kind = None;
        let start = self.tok.clone();
        if self.is(T::Semi) {
        } else {
            let is_let = self.is_id(a::let_) && {
                let n = self.peek()?;
                matches!(n.t, T::LBrack | T::LBrace)
                    || n.t == T::Id
                        && !(n.atom == a::of && {
                            let p = self.lx.pos;
                            self.lx.next(self.vm)?;
                            let x = self.lx.next(self.vm)?.t;
                            self.lx.pos = p;
                            !matches!(x, T::Eq | T::Semi | T::Comma | T::Id | T::In)
                        })
            };
            if self.using_ahead(true)?.is_some() {
                init = Some(self.using(true)?);
            } else if self.is(T::Var) || self.is(T::Const) || is_let {
                kind = Some(match self.tok.t {
                    T::Var => VarKind::Var,
                    T::Const => VarKind::Const,
                    _ => VarKind::Let,
                });
                self.advance()?;
                init = Some(self.var_list(kind.unwrap(), true)?);
            } else {
                self.cover = None;
                let e = self.expr_in(false)?;
                if self.is_id(a::of) || self.is(T::In) {
                    if self.is_id(a::of)
                        && (start.t == T::Id && start.atom == a::let_
                            || start.t == T::Id
                                && start.atom == a::async_
                                && !start.esc
                                && !is_await
                                && matches!(e, Expr::Ident(..)))
                    {
                        return self.unexpected();
                    }
                    let p = self.to_pat(e, start.start)?;
                    self.cover = None;
                    return self.for_in_of(s, None, None, p, None, is_await);
                }
                self.check_cover()?;
                init = Some(Stmt::Expr(e));
            }
        }
        if self.is(T::In) || self.is_id(a::of) {
            let using = if let Some(Stmt::Using(x, _)) = &init { Some(*x) } else { None };
            if using.is_some() && self.is(T::In) {
                return self.unexpected();
            }
            if let Some(Stmt::Var(_, mut v) | Stmt::Using(_, mut v)) = init {
                let k = if using.is_some() { VarKind::Const } else { kind.unwrap() };
                if v.len() != 1 {
                    return self.err("Invalid left-hand side in for-loop: Must have a single binding.");
                }
                let (p, i) = v.pop().unwrap();
                if i.is_some()
                    && (self.c.strict || k != VarKind::Var || !matches!(p, Pat::Ident(..)) || !self.is(T::In))
                {
                    return self.err("for-loop variable declaration may not have an initializer.");
                }
                return self.for_in_of(s, Some(k), using, p, i, is_await);
            }
        }
        if is_await {
            return self.unexpected();
        }
        self.expect(T::Semi)?;
        let test = if self.is(T::Semi) { None } else { Some(self.expr()?) };
        self.expect(T::Semi)?;
        let up = if self.is(T::RParen) { None } else { Some(self.expr()?) };
        self.expect(T::RParen)?;
        let b = self.loop_body()?;
        self.check_shadow(s, &b)?;
        self.close();
        Ok(Stmt::For(s, init.map(Box::new), test, up, b))
    }
    fn check_shadow(&self, s: ScopeId, _b: &Stmt) -> R<()> {
        let sc = &self.scopes[s];
        for v in &sc.vars {
            if sc.hoisted.contains(&v.name) {
                return self.err(format!("Identifier '{}' has already been declared", self.name(v.name)));
            }
        }
        Ok(())
    }
    fn for_in_of(
        &mut self,
        s: ScopeId,
        kind: Option<VarKind>,
        using: Option<bool>,
        left: Pat,
        init: Option<Expr>,
        is_await: bool,
    ) -> R<Stmt> {
        let of = !self.is(T::In);
        if is_await && !of {
            return self.unexpected();
        }
        self.advance()?;
        // The head expression sees the loop variables in TDZ; positions keep the checks on.
        let right = if of { self.assign()? } else { self.expr()? };
        let c = self.cur;
        let sc = &mut self.scopes[c];
        for v in &mut sc.vars {
            v.pos = self.tok.end;
            v.early = v.kind.lexical() && sc.refs.contains_key(&v.name);
        }
        self.expect(T::RParen)?;
        let body = self.loop_body()?;
        self.check_shadow(s, &body)?;
        self.close();
        let h = ForHead { scope: s, kind, using, left, init, right, body };
        Ok(if of { Stmt::ForOf(h, is_await) } else { Stmt::ForIn(h) })
    }

    // ---- modules ----
    fn module_name(&mut self) -> R<Atom> {
        if self.is(T::Id) || self.tok.t.is_kw() {
            let n = self.tok.atom;
            self.advance()?;
            return Ok(n);
        }
        if self.is(T::Str) {
            let s = self.tok.val.as_str();
            if s.view()
                .iter()
                .zip(s.view().iter().skip(1).chain([0]))
                .any(|(a, b)| a & 0xFC00 == 0xD800 && b & 0xFC00 != 0xDC00)
            {
                return self.err("Malformed module export name");
            }
            self.advance()?;
            return Ok(self.vm.key_of_str(s));
        }
        self.unexpected()
    }
    fn from_clause(&mut self, phase: Phase) -> R<usize> {
        if !self.is(T::Str) {
            return self.unexpected();
        }
        let s = self.tok.val.as_str().to_rust();
        let n = self.vm.intern(&s);
        self.advance()?;
        let mut ty = None;
        if self.is(T::With) {
            self.advance()?;
            self.expect(T::LBrace)?;
            let mut seen = HashSet::new();
            while !self.is(T::RBrace) {
                let k = self.module_name()?;
                if !seen.insert(k) {
                    return self.err("Import attributes has a duplicate key");
                }
                self.expect(T::Colon)?;
                if !self.is(T::Str) {
                    return self.unexpected();
                }
                let v = self.tok.val.as_str().to_rust();
                if k == a::type_ {
                    ty = Some(self.vm.intern(&v));
                }
                self.advance()?;
                if !self.is(T::RBrace) {
                    self.expect(T::Comma)?;
                }
            }
            self.advance()?;
        }
        self.semi()?;
        let r = Request { name: n, ty, phase };
        if let Some(i) = self.requests.iter().position(|x| *x == r) {
            return Ok(i);
        }
        self.requests.push(r);
        Ok(self.requests.len() - 1)
    }
    fn import(&mut self) -> R<Stmt> {
        self.advance()?;
        if self.is(T::Str) {
            self.from_clause(Phase::Evaluate)?;
            return Ok(Stmt::Empty);
        }
        let mut names: Vec<(Option<Atom>, Atom)> = vec![];
        let mut more = true;
        let mut phase = Phase::Evaluate;
        if self.is_id(a::defer) && self.peek()?.t == T::Star {
            phase = Phase::Defer;
            self.advance()?;
        } else if self.is_id(a::source) && {
            let p = self.lx.pos;
            let n = self.lx.next(self.vm)?;
            let after = self.lx.next(self.vm)?;
            self.lx.pos = p;
            n.t == T::Id && !(n.atom == a::from && after.t == T::Str)
        } {
            phase = Phase::Source;
            self.advance()?;
        }
        if self.is(T::Id) {
            let (n, p) = self.binding_ident()?;
            self.declare(n, VarKind::Import, p)?;
            names.push((Some(a::default), n));
            more = phase != Phase::Source && self.eat(T::Comma)?;
        }
        if more && self.eat(T::Star)? {
            if !self.is_id(a::as_) {
                return self.unexpected();
            }
            self.advance()?;
            let (n, p) = self.binding_ident()?;
            self.declare(n, VarKind::Import, p)?;
            names.push((None, n));
        } else if more {
            self.expect(T::LBrace)?;
            while !self.is(T::RBrace) {
                let t = self.tok.clone();
                let n = self.module_name()?;
                let (l, p) = if self.is_id(a::as_) {
                    self.advance()?;
                    self.binding_ident()?
                } else {
                    if self.reserved(&t) {
                        return self.unexpected();
                    }
                    self.check_binding(n, t.start)?;
                    (n, t.start)
                };
                self.declare(l, VarKind::Import, p)?;
                names.push((Some(n), l));
                if !self.is(T::RBrace) {
                    self.expect(T::Comma)?;
                }
            }
            self.advance()?;
        }
        if !self.is_id(a::from) {
            return self.unexpected();
        }
        self.advance()?;
        let m = self.from_clause(phase)?;
        for (name, local) in names {
            self.imports.push(ImportEntry { module: m, name, local });
        }
        Ok(Stmt::Empty)
    }
    fn export_name(&mut self, n: Atom) -> R<()> {
        if self.export_names.insert(n) {
            Ok(())
        } else {
            self.err(format!("Duplicate export of '{}'", self.name(n)))
        }
    }
    fn export(&mut self) -> R<Stmt> {
        self.advance()?;
        match self.tok.t {
            T::Star => {
                self.advance()?;
                let mut n = None;
                if self.is_id(a::as_) {
                    self.advance()?;
                    let x = self.module_name()?;
                    self.export_name(x)?;
                    n = Some(x);
                }
                if !self.is_id(a::from) {
                    return self.unexpected();
                }
                self.advance()?;
                let m = self.from_clause(Phase::Evaluate)?;
                self.exports.push(match n {
                    Some(n) => ExportEntry::From(n, m, None),
                    None => ExportEntry::Star(m),
                });
                Ok(Stmt::Empty)
            }
            T::LBrace => {
                self.advance()?;
                let mut v = vec![];
                while !self.is(T::RBrace) {
                    let t = self.tok.clone();
                    let l = self.module_name()?;
                    let e = if self.is_id(a::as_) {
                        self.advance()?;
                        self.module_name()?
                    } else {
                        l
                    };
                    self.export_name(e)?;
                    v.push((l, e, t));
                    if !self.is(T::RBrace) {
                        self.expect(T::Comma)?;
                    }
                }
                self.advance()?;
                if self.is_id(a::from) {
                    self.advance()?;
                    let m = self.from_clause(Phase::Evaluate)?;
                    for (l, e, _) in v {
                        self.exports.push(ExportEntry::From(e, m, Some(l)));
                    }
                } else {
                    for (l, e, t) in v {
                        if self.reserved(&t) {
                            return self.err_at("Unexpected token", t.start);
                        }
                        self.local_exports.push((l, t.start));
                        self.exports.push(ExportEntry::Local(e, l));
                    }
                    self.semi()?;
                }
                Ok(Stmt::Empty)
            }
            T::Default => {
                self.expect(T::Default)?;
                self.export_name(a::default)?;
                if self.is(T::Function)
                    || self.is_id(a::async_) && {
                        let n = self.peek()?;
                        n.t == T::Function && !n.nl
                    }
                {
                    let n = self.func_decl(true)?;
                    self.exports.push(ExportEntry::Local(a::default, n));
                    return Ok(Stmt::Empty);
                }
                if self.is(T::Class) || self.is(T::At) {
                    let mut c = self.class(false)?;
                    let (named, e) = (c.name.is_some(), self.prev_end);
                    let n = c.name.unwrap_or(a::default);
                    self.declare(n, VarKind::Class, e)?;
                    self.exports.push(ExportEntry::Local(a::default, n));
                    c.name = Some(n);
                    let _ = named;
                    return Ok(Stmt::Class(Box::new(c)));
                }
                let mut e = self.assign()?;
                set_name(&mut e, a::default);
                self.semi()?;
                let p = self.prev_end;
                self.declare(a::default, VarKind::Let, p)?;
                self.exports.push(ExportEntry::Local(a::default, a::default));
                Ok(Stmt::ExportDefault(e))
            }
            _ => {
                let n0 = self.scopes[0].vars.len();
                let s = match self.tok.t {
                    T::Var => self.stmt()?,
                    T::Const | T::Class | T::At | T::Function => self.item()?,
                    T::Id if self.tok.atom == a::let_ || self.tok.atom == a::async_ => self.item()?,
                    _ => return self.unexpected(),
                };
                let names: Vec<Atom> = self.scopes[0].vars[n0..].iter().map(|v| v.name).collect();
                for n in names {
                    self.export_name(n)?;
                    self.exports.push(ExportEntry::Local(n, n));
                }
                Ok(s)
            }
        }
    }

    // ---- functions and classes ----
    /// Parses parameters and body; the current token is `(`.
    fn function(&mut self, name: Atom, kind: FnKind, is_async: bool, is_gen: bool, start: u32) -> R<Func> {
        let save = self.c;
        let labels = std::mem::take(&mut self.labels);
        let (br, lo) = (std::mem::take(&mut self.breakable), std::mem::take(&mut self.loops));
        let s = self.open(true);
        let m = kind != FnKind::Normal;
        self.c = Ctx {
            is_async,
            is_gen,
            strict: save.strict,
            ret: true,
            func: true,
            super_prop: m,
            super_call: kind == FnKind::DerivedCtor,
            new_target: true,
            static_block: false,
            params: true,
            class_field: false,
        };
        self.expect(T::LParen)?;
        let (params, rest, simple, len) = self.params(T::RParen)?;
        self.c.params = false;
        match kind {
            FnKind::Getter if !params.is_empty() || rest.is_some() => {
                return self.err("Getter must not have any formal parameters.")
            }
            FnKind::Setter if params.len() != 1 || rest.is_some() => {
                return self.err("Setter must have exactly one formal parameter.")
            }
            _ => {}
        }
        let f = self.func_body(name, kind, params, rest, simple, len, s, false, start, save.strict, m)?;
        self.c = save;
        self.labels = labels;
        (self.breakable, self.loops) = (br, lo);
        Ok(f)
    }
    fn params(&mut self, end: T) -> R<(Vec<PatElem>, Option<Pat>, bool, u16)> {
        let mut v = vec![];
        let mut rest = None;
        let (mut simple, mut len, mut counting) = (true, 0, true);
        while !self.is(end) {
            if self.eat(T::Ellipsis)? {
                rest = Some(self.binding(VarKind::Param)?);
                simple = false;
                break;
            }
            let e = self.param_elem()?;
            if e.def.is_some() || !matches!(e.pat, Pat::Ident(..)) {
                simple = false;
            }
            if e.def.is_some() {
                counting = false;
            }
            if counting {
                len += 1;
            }
            v.push(e);
            if !self.is(end) {
                self.expect(T::Comma)?;
            }
        }
        self.expect(end)?;
        Ok((v, rest, simple, len))
    }
    fn param_elem(&mut self) -> R<PatElem> {
        self.binding_elem(VarKind::Param)
    }
    #[allow(clippy::too_many_arguments)]
    fn func_body(
        &mut self,
        name: Atom,
        kind: FnKind,
        params: Vec<PatElem>,
        rest: Option<Pat>,
        simple: bool,
        len: u16,
        s: ScopeId,
        arrow: bool,
        start: u32,
        outer_strict: bool,
        unique: bool,
    ) -> R<Func> {
        let mut names = vec![];
        for p in &params {
            pat_names(&p.pat, &mut names);
        }
        if let Some(r) = &rest {
            pat_names(r, &mut names);
        }
        let mut body = vec![];
        let ppos = self.tok.start;
        self.scopes[s].simple = simple;
        let sc = &self.scopes[s];
        let own = |(n, f): (&Atom, &u8)| f & CROSS == 0 && sc.map.contains_key(n);
        let split = if !simple && (sc.has_eval || !sc.refs.iter().all(own)) {
            let b = self.open(true);
            self.scopes[b].is_body = true;
            Some(b)
        } else {
            None
        };
        if arrow && !self.is(T::LBrace) {
            let e = self.assign_in(!self.no_in)?;
            body.push(Stmt::Return(Some(e)));
        } else {
            let no_in = std::mem::replace(&mut self.no_in, false);
            self.expect(T::LBrace)?;
            let st = self.directives()?;
            if st {
                if !simple {
                    return self
                        .err_at("Illegal 'use strict' directive in function with non-simple parameter list", ppos);
                }
                self.c.strict = true;
                // Directive prologues may precede it, so re-lex is not needed; re-validate names.
                for n in names.iter().chain([&name]) {
                    self.check_binding(*n, ppos)?;
                    let t = Token { t: T::Id, atom: *n, ..self.tok.clone() };
                    if *n != PropKey::NONE
                        && !matches!(kind, FnKind::Method | FnKind::Getter | FnKind::Setter)
                        && self.reserved(&t)
                        && *n != a::await_
                        && *n != a::yield_
                    {
                        return self.err_at("Unexpected strict mode reserved word", ppos);
                    }
                }
            }
            while !self.is(T::RBrace) {
                if self.is(T::Eof) {
                    return self.unexpected();
                }
                let i = self.item()?;
                body.push(i);
            }
            self.no_in = no_in;
            let strict = self.c.strict;
            self.c.strict = outer_strict;
            self.advance()?;
            self.c.strict = strict;
        }
        if self.c.strict || !simple || arrow || unique {
            let mut seen = HashSet::new();
            if !names.iter().all(|n| seen.insert(*n)) {
                return self.err_at("Duplicate parameter name not allowed in this context", ppos);
            }
        }
        let strict = self.c.strict;
        self.scopes[s].strict = strict;
        if let Some(b) = split {
            self.scopes[b].strict = strict;
            self.close();
        }
        self.close();
        Ok(Func {
            name,
            params,
            rest,
            body,
            scope: s,
            body_scope: split,
            kind,
            arrow,
            is_async: self.c.is_async,
            is_gen: self.c.is_gen,
            strict,
            simple,
            len,
            src: (start, self.prev_end),
        })
    }
    /// Arrow function; `single` is an already-consumed lone parameter.
    fn arrow(&mut self, is_async: bool, start: u32, single: Option<(Atom, u32)>) -> R<Expr> {
        let save = self.c;
        let labels = std::mem::take(&mut self.labels);
        let (br, lo) = (std::mem::take(&mut self.breakable), std::mem::take(&mut self.loops));
        let s = self.open(true);
        self.scopes[s].is_arrow = true;
        let outer_async = self.c.is_async;
        self.c.is_async = is_async || outer_async && single.is_none();
        self.c.ret = true;
        self.c.func = true;
        let (params, rest, simple, len) = if let Some((n, p)) = single {
            self.check_binding(n, p)?;
            if is_async && n == a::await_ {
                return self.err_at("Unexpected reserved word", p);
            }
            self.declare(n, VarKind::Param, p)?;
            (vec![PatElem { pat: Pat::Ident(n, p), def: None }], None, true, 1)
        } else {
            self.advance()?;
            self.c.params = true;
            self.params(T::RParen)?
        };
        self.c.params = false;
        self.c.is_async = is_async;
        self.c.is_gen = false;
        self.c.static_block = false;
        if !self.is(T::Arrow) || self.tok.nl {
            return self.unexpected();
        }
        self.advance()?;
        let f = self.func_body(
            PropKey::NONE,
            FnKind::Normal,
            params,
            rest,
            simple,
            len,
            s,
            true,
            start,
            save.strict,
            true,
        )?;
        self.c = save;
        self.labels = labels;
        (self.breakable, self.loops) = (br, lo);
        Ok(Expr::Func(Rc::new(f)))
    }
    fn method(&mut self, name: &PropName, kind: FnKind, is_async: bool, is_gen: bool, start: u32) -> R<Rc<Func>> {
        let n = match name {
            PropName::Static(n) => *n,
            PropName::Private(n) => *n,
            _ => PropKey::NONE,
        };
        Ok(Rc::new(self.function(n, kind, is_async, is_gen, start)?))
    }
    /// Property name after which `self.tok` is the following token.
    fn prop_name(&mut self) -> R<PropName> {
        let t = self.tok.clone();
        match t.t {
            T::Str => {
                self.octal_check(&t)?;
                self.advance()?;
                Ok(PropName::Static(self.vm.key_of_str(t.val.as_str())))
            }
            T::Num => {
                self.octal_check(&t)?;
                self.advance()?;
                let s = self.vm.to_str_prim(t.val);
                Ok(PropName::Static(self.vm.key_of_str(s)))
            }
            T::LBrack => {
                self.advance()?;
                let e = self.assign()?;
                self.expect(T::RBrack)?;
                Ok(PropName::Computed(e))
            }
            T::PrivName => {
                self.advance()?;
                Ok(PropName::Private(t.atom))
            }
            T::Id => {
                self.advance()?;
                Ok(PropName::Static(t.atom))
            }
            k if k.is_kw() => {
                self.advance()?;
                Ok(PropName::Static(t.atom))
            }
            _ => self.unexpected(),
        }
    }
    fn octal_check(&self, t: &Token) -> R<()> {
        if t.octal && self.c.strict {
            self.err_at("Octal literals are not allowed in strict mode.", t.start)
        } else {
            Ok(())
        }
    }
    fn at_prop_end(&self) -> bool {
        matches!(self.tok.t, T::Comma | T::RBrace | T::LParen | T::Colon | T::Eq | T::Semi | T::Eof)
    }
    fn object(&mut self) -> R<Expr> {
        self.advance()?;
        let mut v = vec![];
        let mut proto = false;
        while !self.is(T::RBrace) {
            let start = self.tok.start;
            if self.eat(T::Ellipsis)? {
                let e = self.assign_cover()?;
                v.push(PropDef {
                    name: PropName::Static(PropKey::NONE),
                    kind: PropKind::Spread(e),
                    is_static: false,
                    // A comma after it rules out a pattern.
                    shorthand: self.is(T::Comma),
                });
                if !self.is(T::RBrace) {
                    self.expect(T::Comma)?;
                }
                continue;
            }
            let (mut is_async, mut is_gen, mut kind) = (false, false, FnKind::Normal);
            let t = self.tok.clone();
            let mut name = None;
            if t.t == T::Id && !t.esc && (t.atom == a::async_ || t.atom == a::get || t.atom == a::set) {
                self.advance()?;
                if self.at_prop_end() {
                    name = Some(PropName::Static(t.atom));
                } else if t.atom == a::async_ {
                    if self.tok.nl {
                        return self.unexpected();
                    }
                    is_async = true;
                } else {
                    kind = if t.atom == a::get { FnKind::Getter } else { FnKind::Setter };
                }
            }
            if name.is_none() && kind == FnKind::Normal && self.eat(T::Star)? {
                is_gen = true;
            }
            let kt = if name.is_some() { t } else { self.tok.clone() };
            let name = match name {
                Some(n) => n,
                None => self.prop_name()?,
            };
            if let PropName::Private(_) = name {
                return self.err_at("Unexpected private field", start);
            }
            let mut shorthand = false;
            let k = if kind != FnKind::Normal {
                let f = self.method(&name, kind, false, false, start)?;
                if kind == FnKind::Getter {
                    PropKind::Get(f)
                } else {
                    PropKind::Set(f)
                }
            } else if self.is(T::LParen) {
                PropKind::Method(self.method(&name, FnKind::Method, is_async, is_gen, start)?)
            } else if is_async || is_gen {
                return self.unexpected();
            } else if self.eat(T::Colon)? {
                let mut e = self.assign_cover()?;
                if let PropName::Static(n) = &name {
                    if *n == a::proto {
                        if proto {
                            self.cover.get_or_insert(start);
                        }
                        proto = true;
                    } else {
                        set_name(&mut e, *n);
                    }
                }
                if matches!(&name, PropName::Static(n) if *n == a::proto) {
                    PropKind::Proto(e)
                } else {
                    PropKind::Value(e)
                }
            } else {
                let PropName::Static(n) = name else { return self.unexpected() };
                if kt.t != T::Id {
                    return self.unexpected();
                }
                if self.reserved(&kt) {
                    return self.err_at(format!("Unexpected token '{}'", self.name(n)), kt.start);
                }
                shorthand = true;
                self.refer_ident(n, kt.start)?;
                if self.is(T::Eq) {
                    let p = self.tok.start;
                    self.advance()?;
                    let cv = self.cover;
                    let mut e = self.assign()?;
                    self.cover = cv;
                    set_name(&mut e, n);
                    self.cover.get_or_insert(p);
                    PropKind::Value(Expr::CoverInit(n, Box::new(e), kt.start))
                } else {
                    PropKind::Value(Expr::Ident(n, kt.start))
                }
            };
            v.push(PropDef { name, kind: k, is_static: false, shorthand });
            if !self.is(T::RBrace) {
                self.expect(T::Comma)?;
            }
        }
        self.advance()?;
        Ok(Expr::Object(v))
    }
    fn refer_ident(&mut self, n: Atom, pos: u32) -> R<()> {
        if n == a::arguments && (self.c.class_field || self.c.static_block) {
            return self
                .err_at("'arguments' is not allowed in class field initializer or static initialization block", pos);
        }
        self.refer(n);
        if n == a::arguments {
            self.args_leak(1);
        }
        Ok(())
    }
    /// Reads the decorators before `export class`, or nothing if no `export` follows.
    fn decorated_export(&mut self) -> R<bool> {
        if !self.module || self.cur != 0 {
            return Ok(false);
        }
        let start = self.tok.start;
        self.decorators = self.decorators()?;
        if !self.is(T::Export) {
            self.dec_start = Some(start);
            return Ok(false);
        }
        let n = self.peek()?;
        // After `default` there may be something else than a class: `class` checks that.
        if !matches!(n.t, T::Class | T::Default) {
            return self.unexpected();
        }
        Ok(true)
    }
    fn decorators(&mut self) -> R<Vec<Expr>> {
        let mut v = vec![];
        while self.eat(T::At)? {
            let start = self.tok.start;
            if self.eat(T::LParen)? {
                let e = self.with_in(|s| s.expr())?;
                self.expect(T::RParen)?;
                v.push(Expr::Paren(Box::new(e)));
                continue;
            }
            let t = self.tok.clone();
            if t.t != T::Id || self.reserved(&t) {
                return self.unexpected();
            }
            self.advance()?;
            self.refer_ident(t.atom, t.start)?;
            let mut e = Expr::Ident(t.atom, t.start);
            while self.eat(T::Dot)? {
                e = self.dot(e)?;
            }
            if self.is(T::LParen) {
                // Not a direct call of `eval`.
                if let Expr::Ident(a::eval, _) = e {
                    e = Expr::Paren(Box::new(e));
                }
                e = Expr::Call(Box::new(e), self.with_in(|s| s.args())?, start);
            }
            v.push(e);
        }
        Ok(v)
    }
    fn class(&mut self, need_name: bool) -> R<Class> {
        self.nested(|s| s.class_inner(need_name))
    }
    fn class_inner(&mut self, need_name: bool) -> R<Class> {
        let start = self.dec_start.take().unwrap_or(self.tok.start);
        let mut decorators = std::mem::take(&mut self.decorators);
        if self.is(T::At) {
            if !decorators.is_empty() {
                return self.unexpected();
            }
            decorators = self.decorators()?;
        }
        let strict = std::mem::replace(&mut self.c.strict, true);
        self.expect(T::Class)?;
        let name = if self.is(T::Id) {
            Some(self.binding_ident()?.0)
        } else if need_name {
            return self.unexpected();
        } else {
            None
        };
        let s = self.open(false);
        self.scopes[s].is_class = true;
        if let Some(n) = name {
            self.add_var(s, n, VarKind::Const, u32::MAX);
            self.scopes[s].vars[0].early = true;
        }
        let parent = if self.eat(T::Extends)? { Some(self.lhs()?) } else { None };
        self.expect(T::LBrace)?;
        self.privs.push((vec![], vec![]));
        let (mut ctor, mut items) = (None, vec![]);
        let mut item_decorators = vec![];
        while !self.is(T::RBrace) {
            if self.eat(T::Semi)? {
                continue;
            }
            if self.is(T::At) {
                item_decorators.push((items.len(), self.decorators()?));
                if self.is(T::Semi) || self.is(T::RBrace) {
                    return self.unexpected();
                }
            }
            let decorated = item_decorators.last().is_some_and(|d| d.0 == items.len());
            let mut start = self.tok.start;
            let (mut is_static, mut is_async, mut is_gen, mut kind, mut acc) =
                (false, false, false, FnKind::Method, false);
            let mut name = None;
            if self.is_id(a::static_) {
                self.advance()?;
                if self.is(T::LBrace) {
                    if decorated {
                        return self.unexpected();
                    }
                    let f = self.field_fn(true)?;
                    items.push(PropDef {
                        name: PropName::Static(PropKey::NONE),
                        kind: PropKind::StaticBlock(Rc::new(f)),
                        is_static: true,
                        shorthand: false,
                    });
                    continue;
                }
                if self.at_prop_end() {
                    name = Some(PropName::Static(a::static_));
                } else {
                    is_static = true;
                    start = self.tok.start;
                }
            }
            let t = self.tok.clone();
            if name.is_none()
                && t.t == T::Id
                && !t.esc
                && (t.atom == a::async_ || t.atom == a::get || t.atom == a::set || t.atom == a::accessor)
            {
                self.advance()?;
                if self.at_prop_end()
                    || self.tok.nl && t.atom != a::get && t.atom != a::set
                    || self.is(T::Star) && t.atom != a::async_
                {
                    name = Some(PropName::Static(t.atom));
                } else if t.atom == a::async_ {
                    is_async = true;
                } else if t.atom == a::accessor {
                    acc = true;
                } else {
                    kind = if t.atom == a::get { FnKind::Getter } else { FnKind::Setter };
                }
            }
            if name.is_none() && self.eat(T::Star)? {
                is_gen = true;
            }
            let key_tok = self.tok.clone();
            let name = match name {
                Some(n) => n,
                None => self.prop_name()?,
            };
            let stat = |n: Atom| matches!(&name, PropName::Static(x) if *x == n) && key_tok.t != T::LBrack;
            if self.is(T::LParen) && !acc {
                if stat(a::constructor) && !is_static {
                    if kind != FnKind::Method || is_async || is_gen {
                        return self.err_at("Class constructor may not be an accessor, generator or async", start);
                    }
                    if decorated {
                        return self.err_at("A constructor cannot have decorators", start);
                    }
                    if ctor.is_some() {
                        return self.err_at("A class may only have one constructor", start);
                    }
                    ctor = Some(Rc::new(self.function(
                        PropKey::NONE,
                        if parent.is_some() { FnKind::DerivedCtor } else { FnKind::Ctor },
                        false,
                        false,
                        start,
                    )?));
                    continue;
                }
                if is_static && stat(a::prototype) {
                    return self.err_at("Classes may not have a static property named 'prototype'", start);
                }
                self.decl_priv(
                    &name,
                    match kind {
                        FnKind::Getter => 1,
                        FnKind::Setter => 2,
                        _ => 3,
                    } | if is_static { 4 } else { 0 },
                    start,
                )?;
                let f = self.method(&name, kind, is_async, is_gen, start)?;
                items.push(PropDef {
                    name,
                    kind: match kind {
                        FnKind::Getter => PropKind::Get(f),
                        FnKind::Setter => PropKind::Set(f),
                        _ => PropKind::Method(f),
                    },
                    is_static,
                    shorthand: false,
                });
            } else {
                if kind != FnKind::Method || is_async || is_gen {
                    return self.unexpected();
                }
                if stat(a::constructor) || is_static && stat(a::prototype) {
                    return self.err_at("Classes may not have a field named 'constructor'", start);
                }
                self.decl_priv(&name, 3, start)?;
                let init = if self.is(T::Eq) {
                    let mut f = self.field_fn(false)?;
                    if let (PropName::Static(n) | PropName::Private(n), Some(Stmt::Return(Some(e)))) =
                        (&name, f.body.last_mut())
                    {
                        set_name(e, *n);
                    }
                    Some(Rc::new(f))
                } else {
                    None
                };
                self.semi()?;
                items.push(PropDef {
                    name,
                    kind: if acc { PropKind::AutoAccessor(init) } else { PropKind::Field(init) },
                    is_static,
                    shorthand: false,
                });
            }
        }
        let (decl, used) = self.privs.pop().unwrap();
        for (n, _) in &decl {
            self.add_var(s, *n, VarKind::Special, 0);
        }
        for (n, p) in used {
            if decl.iter().any(|d| d.0 == n) {
                continue;
            }
            if let Some(o) = self.privs.last_mut() {
                o.1.push((n, p));
            } else if !self.outer_privs.contains(&n) {
                return self
                    .err_at(format!("Private field '{}' must be declared in an enclosing class", self.name(n)), p);
            }
        }
        self.c.strict = strict;
        self.advance()?;
        self.close();
        Ok(Class { name, parent, ctor, items, decorators, item_decorators, scope: s, src: (start, self.prev_end) })
    }
    fn decl_priv(&mut self, n: &PropName, k: u8, pos: u32) -> R<()> {
        let PropName::Private(n) = n else { return Ok(()) };
        if self.name(*n) == "#constructor" {
            return self.err_at("Classes may not have a private field named '#constructor'", pos);
        }
        let d = &mut self.privs.last_mut().unwrap().0;
        if let Some(x) = d.iter_mut().find(|x| x.0 == *n) {
            if x.1 & 3 & k & 3 != 0 || (x.1 ^ k) & 4 != 0 {
                return self.err_at(format!("Identifier '{}' has already been declared", self.name(*n)), pos);
            }
            x.1 |= k;
        } else {
            d.push((*n, k));
        }
        Ok(())
    }
    /// Field initialiser or static block, compiled as a method called with the instance.
    fn field_fn(&mut self, block: bool) -> R<Func> {
        let start = self.tok.start;
        let save = self.c;
        let labels = std::mem::take(&mut self.labels);
        let (br, lo) = (std::mem::take(&mut self.breakable), std::mem::take(&mut self.loops));
        let s = self.open(true);
        self.c = Ctx {
            is_async: false,
            is_gen: false,
            strict: true,
            ret: false,
            func: true,
            super_prop: true,
            super_call: false,
            new_target: true,
            static_block: block,
            params: false,
            class_field: !block,
        };
        let mut body = vec![];
        if block {
            self.expect(T::LBrace)?;
            while !self.is(T::RBrace) {
                if self.is(T::Eof) {
                    return self.unexpected();
                }
                body.push(self.item()?);
            }
        } else {
            self.advance()?;
            body.push(Stmt::Return(Some(self.assign()?)));
        }
        self.scopes[s].strict = true;
        self.c = save;
        if block {
            self.advance()?;
        }
        self.close();
        self.labels = labels;
        (self.breakable, self.loops) = (br, lo);
        Ok(Func {
            name: PropKey::NONE,
            params: NOPARAMS,
            rest: None,
            body,
            scope: s,
            body_scope: None,
            kind: FnKind::Fields,
            arrow: false,
            is_async: false,
            is_gen: false,
            strict: true,
            simple: true,
            len: 0,
            src: (start, self.prev_end),
        })
    }

    // ---- expressions ----
    pub fn expr(&mut self) -> R<Expr> {
        self.expr_in(true)
    }
    fn expr_in(&mut self, allow_in: bool) -> R<Expr> {
        let e = self.assign_in_cover(allow_in)?;
        if !self.is(T::Comma) {
            if allow_in {
                self.check_cover()?;
            }
            return Ok(e);
        }
        let mut v = vec![e];
        while self.eat(T::Comma)? {
            v.push(self.assign_in(allow_in)?);
        }
        Ok(Expr::Seq(v))
    }
    fn check_cover(&mut self) -> R<()> {
        if let Some(p) = self.cover.take() {
            return self.err_at("Invalid shorthand property initializer", p);
        }
        Ok(())
    }
    fn assign(&mut self) -> R<Expr> {
        self.assign_in(true)
    }
    fn assign_in(&mut self, allow_in: bool) -> R<Expr> {
        let c = self.cover.take();
        let e = self.assign_in_cover(allow_in)?;
        self.check_cover()?;
        self.cover = c;
        Ok(e)
    }
    fn assign_cover(&mut self) -> R<Expr> {
        self.assign_in_cover(true)
    }
    /// Leaves `self.cover` set when the result is only valid as a pattern.
    fn assign_in_cover(&mut self, allow_in: bool) -> R<Expr> {
        let old = std::mem::replace(&mut self.no_in, !allow_in);
        let r = self.nested(Self::assign_inner);
        self.no_in = old;
        r
    }
    fn assign_inner(&mut self) -> R<Expr> {
        let start = self.tok.start;
        if self.is(T::Id) {
            if self.is_id(a::yield_) && self.c.is_gen {
                return self.yield_expr();
            }
            if self.is_id(a::async_) {
                let n = self.peek()?;
                if !n.nl && n.t == T::Id {
                    let p = self.lx.pos;
                    self.lx.next(self.vm)?;
                    let ar = self.lx.next(self.vm).map(|t| t.t == T::Arrow).unwrap_or(false);
                    self.lx.pos = p;
                    if ar {
                        self.advance()?;
                        let t = self.tok.clone();
                        if self.reserved(&t) {
                            return self.unexpected();
                        }
                        self.advance()?;
                        return self.arrow(true, start, Some((t.atom, t.start)));
                    }
                }
                if !n.nl && n.t == T::LParen && self.is_arrow(n.start) {
                    self.advance()?;
                    return self.arrow(true, start, None);
                }
            }
            let p = self.lx.pos;
            if matches!(self.lx.pk(0), b' ' | b'=' | b'\t' | b'\n' | b'\r' | b'/') {
                self.lx.skip()?;
                let ar = self.lx.pk(0) == b'=' && self.lx.pk(1) == b'>';
                self.lx.pos = p;
                if ar {
                    let (n, p) = self.ident()?;
                    return self.arrow(false, start, Some((n, p)));
                }
            }
        }
        if self.is(T::LParen) && self.is_arrow(start) {
            return self.arrow(false, start, None);
        }
        let outer = self.cover.take();
        let e = self.cond()?;
        let op = match self.tok.t {
            T::Eq => {
                if matches!(e, Expr::Array(_) | Expr::Object(_)) {
                    self.cover = None;
                }
                let is_id = matches!(e, Expr::Ident(..));
                let p = self.to_pat(e, start)?;
                self.advance()?;
                let mut r = self.assign_in(!self.no_in)?;
                if is_id {
                    if let Pat::Ident(n, _) = &p {
                        set_name(&mut r, *n);
                    }
                }
                self.cover = outer;
                return Ok(Expr::Assign(Box::new(p), Box::new(r)));
            }
            T::PlusEq => T::Plus,
            T::MinusEq => T::Minus,
            T::StarEq => T::Star,
            T::SlashEq => T::Slash,
            T::PercentEq => T::Percent,
            T::StarStarEq => T::StarStar,
            T::ShlEq => T::Shl,
            T::ShrEq => T::Shr,
            T::UShrEq => T::UShr,
            T::AndEq => T::And,
            T::OrEq => T::Or,
            T::XorEq => T::Xor,
            T::AndAndEq => T::AndAnd,
            T::OrOrEq => T::OrOr,
            T::QQEq => T::QQ,
            _ => {
                self.cover = outer.or(self.cover);
                return Ok(e);
            }
        };
        self.check_cover()?;
        if matches!(op, T::AndAnd | T::OrOr | T::QQ) || !self.web_call(&e) {
            self.check_target(&e, start)?;
        }
        self.advance()?;
        let mut r = self.assign_in(!self.no_in)?;
        if let (Expr::Ident(n, _), T::AndAnd | T::OrOr | T::QQ) = (&e, op) {
            set_name(&mut r, *n);
        }
        self.cover = outer;
        Ok(Expr::OpAssign(op, Box::new(e), Box::new(r)))
    }
    fn is_arrow(&mut self, p: u32) -> bool {
        if p as usize >= self.scanned {
            let mut set = std::mem::take(&mut self.arrows);
            self.scanned = self.lx.scan_arrows(p as usize, &mut set);
            self.arrows = set;
        }
        self.arrows.contains(&p)
    }
    fn check_target(&mut self, e: &Expr, pos: u32) -> R<()> {
        self.args_target(e, 1);
        match e {
            Expr::Ident(n, p) => {
                self.written(*n);
                self.check_binding(*n, *p)
            }
            Expr::Member(..) | Expr::Index(..) | Expr::Priv(..) | Expr::SuperMember(..) | Expr::SuperIndex(..) => {
                Ok(())
            }
            Expr::Paren(e) => self.check_target(e, pos),
            _ => self.err_at("Invalid left-hand side in assignment", pos),
        }
    }
    /// Sloppy code may assign to a call, which throws when it runs.
    fn web_call(&self, e: &Expr) -> bool {
        match e {
            Expr::Paren(e) => self.web_call(e),
            Expr::Call(..) => !self.c.strict,
            _ => false,
        }
    }
    /// Reinterprets an expression as an assignment pattern.
    fn to_pat(&mut self, e: Expr, pos: u32) -> R<Pat> {
        Ok(match e {
            Expr::Ident(n, p) => {
                self.check_target(&e, pos)?;
                Pat::Ident(n, p)
            }
            Expr::Array(v) => {
                let (n, mut out, mut rest) = (v.len(), vec![], None);
                for (i, x) in v.into_iter().enumerate() {
                    match x {
                        None => out.push(None),
                        Some(Expr::Spread(r, comma)) => {
                            if i != n - 1 || comma {
                                return self.err_at("Rest element must be last element", pos);
                            }
                            rest = Some(Box::new(self.to_pat(*r, pos)?));
                        }
                        Some(x) => out.push(Some(self.to_elem(x, pos)?)),
                    }
                }
                Pat::Array(out, rest)
            }
            Expr::Object(v) => {
                let (n, mut out, mut rest) = (v.len(), vec![], None);
                for (i, d) in v.into_iter().enumerate() {
                    match d.kind {
                        PropKind::Spread(e) => {
                            if i != n - 1 || d.shorthand || matches!(e, Expr::Object(_) | Expr::Array(_)) {
                                return self.err_at(
                                    "`...` must be followed by an assignable reference in assignment contexts",
                                    pos,
                                );
                            }
                            rest = Some(Box::new(self.to_pat(e, pos)?));
                        }
                        PropKind::Value(e) | PropKind::Proto(e) => out.push((d.name, self.to_elem(e, pos)?)),
                        _ => return self.err_at("Invalid destructuring assignment target", pos),
                    }
                }
                Pat::Object(out, rest)
            }
            Expr::Paren(e) if matches!(*e, Expr::Object(_) | Expr::Array(_)) => {
                return self.err_at("Invalid destructuring assignment target", pos)
            }
            Expr::Paren(e) => {
                let mut e = *e;
                while let Expr::Paren(x) = e {
                    e = *x;
                }
                if !self.web_call(&e) {
                    self.check_target(&e, pos)?;
                }
                if let Expr::Ident(n, p) = e {
                    Pat::Ident(n, p)
                } else {
                    Pat::Expr(e)
                }
            }
            Expr::Call(..) if !self.c.strict => Pat::Expr(e),
            e => {
                self.check_target(&e, pos)?;
                Pat::Expr(e)
            }
        })
    }
    fn to_elem(&mut self, e: Expr, pos: u32) -> R<PatElem> {
        Ok(match e {
            Expr::Assign(p, d) => PatElem { pat: *p, def: Some(*d) },
            Expr::CoverInit(n, d, p) => {
                self.check_target(&Expr::Ident(n, p), p)?;
                PatElem { pat: Pat::Ident(n, p), def: Some(*d) }
            }
            Expr::Call(..) => return self.err_at("Invalid destructuring assignment target", pos),
            e => PatElem { pat: self.to_pat(e, pos)?, def: None },
        })
    }
    fn yield_expr(&mut self) -> R<Expr> {
        if self.c.params {
            return self.err("Yield expression not allowed in formal parameter");
        }
        self.advance()?;
        if self.tok.nl
            || matches!(self.tok.t, T::RParen | T::RBrack | T::RBrace | T::Comma | T::Semi | T::Colon | T::Eof | T::In)
            || self.is_id(a::of) && self.no_in
        {
            return Ok(Expr::Yield(None, false));
        }
        let d = self.eat(T::Star)?;
        let e = self.assign_in(!self.no_in)?;
        Ok(Expr::Yield(Some(Box::new(e)), d))
    }
    fn cond(&mut self) -> R<Expr> {
        let c = self.binary(0)?;
        if !self.is(T::Question) {
            return Ok(c);
        }
        self.check_cover()?;
        self.advance()?;
        let a = self.assign()?;
        self.expect(T::Colon)?;
        let b = self.assign_in(!self.no_in)?;
        Ok(Expr::Cond(Box::new(c), Box::new(a), Box::new(b)))
    }
    fn binary(&mut self, min: u8) -> R<Expr> {
        self.measured(|s| s.binary_inner(min))
    }
    fn binary_inner(&mut self, min: u8) -> R<Expr> {
        let start = self.tok.clone();
        let mut l = if start.t == T::PrivName {
            self.advance()?;
            if !self.is(T::In) || min >= 7 || self.no_in {
                return self.unexpected();
            }
            self.use_priv(start.atom, start.start)?;
            self.advance()?;
            let r = self.binary(7)?;
            Expr::PrivIn(start.atom, Box::new(r))
        } else {
            self.unary()?
        };
        let mut mixed = 0u8;
        loop {
            let t = self.tok.t;
            let p = prec(t);
            if p == 0 || p <= min || t == T::In && self.no_in {
                return Ok(l);
            }
            if self.tok.esc {
                return self.unexpected();
            }
            self.check_cover()?;
            if t == T::StarStar
                && matches!(l, Expr::Unary(..) | Expr::Typeof(_) | Expr::Delete(_) | Expr::Await(_))
                && start.t != T::LParen
                && !matches!(l, Expr::Await(_))
            {
                return self.err("Unary operator used immediately before exponentiation expression. Parenthesis must be used to disambiguate operator precedence");
            }
            if matches!(t, T::QQ | T::AndAnd | T::OrOr) {
                let m = if t == T::QQ { 1 } else { 2 };
                if mixed | m == 3 || t == T::QQ && matches!(l, Expr::Logical(T::OrOr | T::AndAnd, ..)) {
                    return self.unexpected();
                }
                mixed |= m;
            }
            self.advance()?;
            let left = std::mem::replace(&mut self.height, 0);
            let r = self.binary(if t == T::StarStar { p - 1 } else { p })?;
            self.height = self.height.max(left);
            self.link()?;
            if t == T::QQ && matches!(r, Expr::Logical(T::OrOr | T::AndAnd, ..))
                || t == T::OrOr && matches!(r, Expr::Logical(T::QQ, ..))
            {
                return self.unexpected();
            }
            l = if matches!(t, T::QQ | T::AndAnd | T::OrOr) {
                Expr::Logical(t, Box::new(l), Box::new(r))
            } else {
                Expr::Binary(t, Box::new(l), Box::new(r))
            };
        }
    }
    fn unary(&mut self) -> R<Expr> {
        let t = self.tok.clone();
        if t.t.is_kw() && t.esc {
            return self.unexpected();
        }
        self.nested(|s| s.unary_inner(t))
    }
    fn unary_inner(&mut self, t: Token) -> R<Expr> {
        let e = match t.t {
            T::Minus | T::Plus | T::Not | T::Tilde | T::Void => {
                self.advance()?;
                let e = self.unary()?;
                match (t.t, &e) {
                    (T::Minus, Expr::Lit(v)) if v.is_num() && !self.is(T::StarStar) => {
                        Expr::Lit(Value::num(-v.as_num()))
                    }
                    _ => Expr::Unary(t.t, Box::new(e)),
                }
            }
            T::Typeof => {
                self.advance()?;
                Expr::Typeof(Box::new(self.unary()?))
            }
            T::Delete => {
                self.advance()?;
                let e = self.unary()?;
                let mut x = &e;
                while let Expr::Paren(p) = x {
                    x = p;
                }
                if self.c.strict && matches!(x, Expr::Ident(..)) {
                    return self.err_at("Delete of an unqualified identifier in strict mode.", t.start);
                }
                self.args_target(x, 1);
                let mut y = x;
                if let Expr::Chain(c) = y {
                    y = c;
                }
                if matches!(y, Expr::Priv(..)) {
                    return self.err_at("Private fields can not be deleted", t.start);
                }
                Expr::Delete(Box::new(e))
            }
            T::PlusPlus | T::MinusMinus => {
                self.advance()?;
                let p = self.tok.start;
                let e = self.unary()?;
                self.check_update(&e, p)?;
                Expr::Update(t.t == T::PlusPlus, true, Box::new(e), t.start)
            }
            T::Id if t.atom == a::await_ && !t.esc && (self.c.is_async || self.c.static_block) => {
                if self.c.params || self.c.static_block && !self.c.is_async {
                    return self.err("Illegal await-expression in formal parameters of async function");
                }
                if self.module && !self.c.func {
                    self.tla = true;
                }
                self.advance()?;
                Expr::Await(Box::new(self.unary()?))
            }
            _ => {
                let e = self.lhs()?;
                if matches!(self.tok.t, T::PlusPlus | T::MinusMinus) && !self.tok.nl {
                    self.check_update(&e, t.start)?;
                    let inc = self.is(T::PlusPlus);
                    self.advance()?;
                    Expr::Update(inc, false, Box::new(e), t.start)
                } else {
                    e
                }
            }
        };
        Ok(e)
    }
    fn check_update(&mut self, e: &Expr, p: u32) -> R<()> {
        if self.check_target(e, p).is_err() && !self.web_call(e) {
            return self.err_at("Invalid left-hand side expression in postfix operation", p);
        }
        Ok(())
    }
    fn use_priv(&mut self, n: Atom, p: u32) -> R<()> {
        self.refer(n);
        if let Some(c) = self.privs.last_mut() {
            c.1.push((n, p));
        } else if !self.outer_privs.contains(&n) {
            return self.err_at(format!("Private field '{}' must be declared in an enclosing class", self.name(n)), p);
        }
        Ok(())
    }
    fn args(&mut self) -> R<Vec<Expr>> {
        self.expect(T::LParen)?;
        let mut v = vec![];
        while !self.is(T::RParen) {
            if self.eat(T::Ellipsis)? {
                let e = self.assign()?;
                v.push(Expr::Spread(Box::new(e), false));
            } else {
                v.push(self.assign()?);
            }
            if !self.is(T::RParen) {
                self.expect(T::Comma)?;
            }
        }
        self.advance()?;
        Ok(v)
    }
    fn template_parts(&mut self, tagged: bool) -> R<(Vec<(Option<Str>, Str)>, Vec<Expr>)> {
        let (mut q, mut v) = (vec![], vec![]);
        loop {
            let t = self.tok.clone();
            if !tagged && t.cooked.is_none() {
                return self.err("Invalid escape sequence in template");
            }
            q.push((t.cooked, t.raw.unwrap()));
            if t.tail {
                self.advance()?;
                return Ok((q, v));
            }
            self.advance()?;
            v.push(self.expr()?);
            if !self.is(T::RBrace) {
                return self.unexpected();
            }
            self.lx.pos = self.tok.start as usize + 1;
            let mut k = self.tok.clone();
            self.lx.template(self.vm, &mut k)?;
            self.tok = k;
        }
    }
    fn new_expr(&mut self) -> R<Expr> {
        self.nested(Self::new_inner)
    }
    fn new_inner(&mut self) -> R<Expr> {
        let start = self.tok.start;
        self.advance()?;
        if self.is(T::Dot) {
            self.advance()?;
            if !self.is_id(a::target) || !self.c.new_target {
                return self.unexpected();
            }
            self.advance()?;
            self.refer(a::nt);
            return Ok(Expr::NewTarget);
        }
        let mut e = if self.is(T::New) {
            self.new_expr()?
        } else {
            if self.is(T::Import) {
                let e = self.import_expr()?;
                if !matches!(e, Expr::ImportMeta) {
                    return self.err("Cannot use new with import");
                }
                e
            } else {
                self.primary()?
            }
        };
        loop {
            match self.tok.t {
                T::Dot => {
                    self.advance()?;
                    e = self.dot(e)?;
                }
                T::LBrack => {
                    let p = self.tok.start;
                    self.advance()?;
                    let i = self.with_in(|s| s.expr())?;
                    self.expect(T::RBrack)?;
                    e = Expr::Index(Box::new(e), Box::new(i), p);
                }
                T::Template => {
                    let (q, v) = self.template_parts(true)?;
                    e = Expr::Tagged(Box::new(e), q, v, start);
                }
                T::QDot => return self.err("Invalid optional chain from new expression"),
                _ => break,
            }
            self.link()?;
        }
        let args = if self.is(T::LParen) { self.with_in(|s| s.args())? } else { vec![] };
        Ok(Expr::New(Box::new(e), args, start))
    }
    fn with_in<X>(&mut self, f: impl FnOnce(&mut Self) -> R<X>) -> R<X> {
        let o = std::mem::replace(&mut self.no_in, false);
        let r = f(self);
        self.no_in = o;
        r
    }
    fn dot(&mut self, e: Expr) -> R<Expr> {
        let t = self.tok.clone();
        if t.t == T::PrivName {
            self.use_priv(t.atom, t.start)?;
            self.advance()?;
            return Ok(Expr::Priv(Box::new(e), t.atom, t.start));
        }
        if t.t != T::Id && !t.t.is_kw() {
            return self.unexpected();
        }
        self.advance()?;
        Ok(Expr::Member(Box::new(e), t.atom, t.start))
    }
    /// `import.meta`, `import()` and the calls for a phase.
    fn import_expr(&mut self) -> R<Expr> {
        let start = self.tok.start;
        self.advance()?;
        let mut phase = Phase::Evaluate;
        if self.eat(T::Dot)? {
            if self.is_id(a::defer) {
                phase = Phase::Defer;
            } else if self.is_id(a::source) {
                phase = Phase::Source;
            } else if self.is_id(a::meta) && self.module {
                self.advance()?;
                return Ok(Expr::ImportMeta);
            } else {
                return self.err_at("Cannot use 'import.meta' outside a module", start);
            }
            self.advance()?;
        }
        self.expect(T::LParen)?;
        let (s, o) = self.with_in(|p| {
            let s = p.assign()?;
            let mut o = None;
            if p.eat(T::Comma)? && !p.is(T::RParen) {
                o = Some(Box::new(p.assign()?));
                p.eat(T::Comma)?;
            }
            Ok((s, o))
        })?;
        self.expect(T::RParen)?;
        Ok(Expr::ImportCall(Box::new(s), o, phase))
    }
    fn lhs(&mut self) -> R<Expr> {
        self.measured(Self::lhs_inner)
    }
    fn lhs_inner(&mut self) -> R<Expr> {
        let start = self.tok.start;
        let mut e = match self.tok.t {
            T::New => self.new_expr()?,
            T::Super => {
                self.advance()?;
                match self.tok.t {
                    T::LParen => {
                        if !self.c.super_call {
                            return self.err_at("'super' keyword unexpected here", start);
                        }
                        self.refer(a::this_);
                        self.refer(a::func);
                        self.refer(a::nt);
                        let v = self.with_in(|s| s.args())?;
                        Expr::SuperCall(v, start)
                    }
                    T::Dot | T::LBrack => {
                        if !self.c.super_prop {
                            return self.err_at("'super' keyword unexpected here", start);
                        }
                        self.refer(a::this_);
                        self.refer(a::func);
                        if self.eat(T::Dot)? {
                            let t = self.tok.clone();
                            if t.t != T::Id && !t.t.is_kw() {
                                return self.unexpected();
                            }
                            self.advance()?;
                            Expr::SuperMember(t.atom, start)
                        } else {
                            self.advance()?;
                            let i = self.with_in(|s| s.expr())?;
                            self.expect(T::RBrack)?;
                            Expr::SuperIndex(Box::new(i), start)
                        }
                    }
                    _ => return self.err_at("'super' keyword unexpected here", start),
                }
            }
            T::Import => self.import_expr()?,
            _ => self.primary()?,
        };
        let mut chain = false;
        loop {
            if self.cover.is_some() && matches!(self.tok.t, T::Dot | T::QDot | T::LBrack | T::LParen | T::Template) {
                self.check_cover()?;
            }
            match self.tok.t {
                T::Dot => {
                    self.advance()?;
                    e = self.dot(e)?;
                    if matches!(&e, Expr::Member(o, k, _) if *k == a::length && is_args(o)) {
                        self.args_leak(-1);
                    }
                }
                T::QDot => {
                    chain = true;
                    self.advance()?;
                    let o = Expr::Opt(Box::new(e));
                    e = match self.tok.t {
                        T::LParen => {
                            let v = self.with_in(|s| s.args())?;
                            Expr::Call(Box::new(o), v, start)
                        }
                        T::LBrack => {
                            let p = self.tok.start;
                            self.advance()?;
                            let i = self.with_in(|s| s.expr())?;
                            self.expect(T::RBrack)?;
                            Expr::Index(Box::new(o), Box::new(i), p)
                        }
                        T::Template => return self.err("Invalid tagged template on optional chain"),
                        _ => self.dot(o)?,
                    };
                }
                T::LBrack => {
                    let p = self.tok.start;
                    self.advance()?;
                    let i = self.with_in(|s| s.expr())?;
                    self.expect(T::RBrack)?;
                    e = Expr::Index(Box::new(e), Box::new(i), p);
                    if !matches!(self.tok.t, T::LParen | T::Template) {
                        self.args_target(&e, -1);
                    }
                }
                T::LParen => {
                    let p = match &e {
                        Expr::Member(_, _, p) => *p,
                        _ => start,
                    };
                    if let Expr::Ident(n, _) = &e {
                        if *n == a::eval {
                            let mut s = self.cur;
                            self.scopes[s].has_eval = true;
                            while !self.scopes[s].is_func || self.scopes[s].is_arrow {
                                match self.scopes[s].parent {
                                    Some(q) => s = q,
                                    None => break,
                                }
                            }
                        }
                    }
                    let v = self.with_in(|s| s.args())?;
                    if matches!((&e, &v[..]), (Expr::Member(_, k, _), [_, x]) if *k == a::apply && is_args(x)) {
                        // `apply` only reads the list.
                        self.args_leak(-1);
                    }
                    e = Expr::Call(Box::new(e), v, p);
                }
                T::Template => {
                    if chain {
                        return self.err("Invalid tagged template on optional chain");
                    }
                    let (q, v) = self.with_in(|s| s.template_parts(true))?;
                    e = Expr::Tagged(Box::new(e), q, v, start);
                }
                _ => break,
            }
            self.link()?;
        }
        Ok(if chain { Expr::Chain(Box::new(e)) } else { e })
    }
    fn primary(&mut self) -> R<Expr> {
        let t = self.tok.clone();
        if t.t.is_kw() && t.esc {
            return self.unexpected();
        }
        match t.t {
            T::Num | T::Str => {
                self.octal_check(&t)?;
                self.advance()?;
                Ok(Expr::Lit(t.val))
            }
            T::Id => {
                if t.atom == a::async_ && !t.esc {
                    let n = self.peek()?;
                    if n.t == T::Function && !n.nl {
                        self.advance()?;
                        return self.func_expr(true, t.start);
                    }
                }
                if self.reserved(&t) {
                    return self.unexpected();
                }
                self.advance()?;
                self.refer_ident(t.atom, t.start)?;
                Ok(Expr::Ident(t.atom, t.start))
            }
            T::This => {
                self.advance()?;
                self.refer(a::this_);
                Ok(Expr::This(t.start))
            }
            T::Null => {
                self.advance()?;
                Ok(Expr::Lit(Value::NULL))
            }
            T::True => {
                self.advance()?;
                Ok(Expr::Lit(Value::TRUE))
            }
            T::False => {
                self.advance()?;
                Ok(Expr::Lit(Value::FALSE))
            }
            T::LParen => {
                self.advance()?;
                let e = self.with_in(|s| {
                    let c = s.cover.take();
                    let e = s.expr();
                    s.cover = c;
                    e
                })?;
                self.expect(T::RParen)?;
                Ok(Expr::Paren(Box::new(e)))
            }
            T::LBrack => {
                self.advance()?;
                self.with_in(|s| {
                    let mut v = vec![];
                    while !s.is(T::RBrack) {
                        if s.eat(T::Comma)? {
                            v.push(None);
                            continue;
                        }
                        if s.eat(T::Ellipsis)? {
                            let e = Box::new(s.assign_cover()?);
                            v.push(Some(Expr::Spread(e, s.is(T::Comma))));
                        } else {
                            v.push(Some(s.assign_cover()?));
                        }
                        if !s.is(T::RBrack) {
                            s.expect(T::Comma)?;
                        }
                    }
                    s.advance()?;
                    Ok(Expr::Array(v))
                })
            }
            T::LBrace => self.with_in(|s| s.object()),
            T::Function => self.func_expr(false, t.start),
            T::Class | T::At => self.with_in(|s| Ok(Expr::Class(Box::new(s.class(false)?)))),
            T::Template => {
                let (q, v) = self.with_in(|s| s.template_parts(false))?;
                Ok(Expr::Template(q, v))
            }
            T::Slash | T::SlashEq => {
                let (b, f) = self.lx.regex(t.start)?;
                self.prev_end = self.lx.pos as u32;
                self.tok.end = self.prev_end;
                if let Err(m) = crate::regexp::compile_str(&b, &f) {
                    return self.err_at(format!("Invalid regular expression: /{b}/{f}: {m}"), t.start);
                }
                self.advance()?;
                let mut b: Vec<u16> = b.encode_utf16().collect();
                if self.vm.lone {
                    restore_lone(&mut b);
                }
                Ok(Expr::Regex(self.vm.heap.alloc(JsStr::wide(b)), self.vm.new_str(&f)))
            }
            _ => self.unexpected(),
        }
    }
    fn func_expr(&mut self, is_async: bool, start: u32) -> R<Expr> {
        self.advance()?;
        let is_gen = self.eat(T::Star)?;
        let mut name = PropKey::NONE;
        if !self.is(T::LParen) {
            let c = self.c;
            self.c.is_async = is_async;
            self.c.is_gen = is_gen;
            self.c.static_block = false;
            let m = self.module;
            self.module = m && !is_async;
            let r = self.binding_ident();
            self.module = m;
            self.c = c;
            name = r?.0;
        }
        // A named function expression gets a scope holding its own name.
        let f = if name != PropKey::NONE {
            let s = self.open(false);
            self.add_var(s, name, VarKind::FnName, 0);
            let f = self.with_in(|s| s.function(name, FnKind::Normal, is_async, is_gen, start))?;
            self.close();
            f
        } else {
            self.with_in(|s| s.function(name, FnKind::Normal, is_async, is_gen, start))?
        };
        Ok(Expr::Func(Rc::new(f)))
    }
}
fn is_args(e: &Expr) -> bool {
    matches!(e, Expr::Ident(n, _) if *n == a::arguments)
}
fn prec(t: T) -> u8 {
    match t {
        T::QQ => 1,
        T::OrOr => 1,
        T::AndAnd => 2,
        T::Or => 3,
        T::Xor => 4,
        T::And => 5,
        T::EqEq | T::NotEq | T::EqEqEq | T::NotEqEq => 6,
        T::Lt | T::Gt | T::Le | T::Ge | T::Instanceof | T::In => 7,
        T::Shl | T::Shr | T::UShr => 8,
        T::Plus | T::Minus => 9,
        T::Star | T::Slash | T::Percent => 10,
        T::StarStar => 11,
        _ => 0,
    }
}
/// Gives an anonymous function or class expression its contextual name.
pub fn set_name(e: &mut Expr, n: Atom) {
    match e {
        Expr::Func(f) if f.name == PropKey::NONE => {
            if let Some(f) = Rc::get_mut(f) {
                f.name = n;
            }
        }
        Expr::Class(c) if c.name.is_none() => c.items.push(PropDef {
            name: PropName::Static(n),
            kind: PropKind::Spread(Expr::Lit(Value::UNDEF)),
            is_static: false,
            shorthand: true,
        }),
        Expr::Paren(e) => set_name(e, n),
        _ => {}
    }
}
pub fn pat_names(p: &Pat, out: &mut Vec<Atom>) {
    match p {
        Pat::Ident(n, _) => out.push(*n),
        Pat::Expr(_) => {}
        Pat::Array(v, r) => {
            for e in v.iter().flatten() {
                pat_names(&e.pat, out);
            }
            if let Some(r) = r {
                pat_names(r, out);
            }
        }
        Pat::Object(v, r) => {
            for (_, e) in v {
                pat_names(&e.pat, out);
            }
            if let Some(r) = r {
                pat_names(r, out);
            }
        }
    }
}
