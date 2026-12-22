//! Register bytecode. Every instruction is 8 bytes.
use crate::gc::*;
use crate::string::*;
use crate::value::*;
use std::rc::Rc;

type Rg = u16;
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum I {
    Nop,
    LoadK {
        d: Rg,
        k: u32,
    },
    LoadI {
        d: Rg,
        i: i32,
    },
    LoadV {
        d: Rg,
        v: u8,
    },
    Move {
        d: Rg,
        s: Rg,
    },
    LoadThis {
        d: Rg,
    },
    LoadFn {
        d: Rg,
    },
    LoadNt {
        d: Rg,
    },
    GetEnv {
        d: Rg,
        up: u16,
        i: u16,
    },
    SetEnv {
        s: Rg,
        up: u16,
        i: u16,
    },
    GetImport {
        d: Rg,
        up: u16,
        i: u16,
    },
    /// Throws a ReferenceError when the register is uninitialised.
    CkTdz {
        s: Rg,
        k: u32,
    },
    CkThis {
        s: Rg,
    },
    PushEnv {
        n: u16,
        empty: bool,
    },
    PopEnv {
        n: u16,
    },
    CloneEnv,
    SaveEnv {
        d: Rg,
    },
    GetGlobal {
        d: Rg,
        ic: u16,
        soft: bool,
    },
    SetGlobal {
        s: Rg,
        ic: u16,
    },
    InitGlobal {
        s: Rg,
        k: u32,
    },
    DelGlobal {
        d: Rg,
        k: u32,
    },
    WithHas {
        d: Rg,
        o: Rg,
        k: u16,
    },
    /// Reads or writes a binding found in a `with` object earlier.
    WithGet {
        d: Rg,
        o: Rg,
        k: u16,
    },
    WithSet {
        o: Rg,
        v: Rg,
        k: u16,
    },
    /// Whether a global binding exists.
    HasGlobal {
        d: Rg,
        k: u32,
    },
    /// Throws when a script or eval may not declare the global: 0 lexical, 1 function, 2 var, 3 hidden by a lexical one.
    CkGlobal {
        kind: u8,
        k: u32,
    },
    FnGlobal {
        s: Rg,
        k: u32,
    },
    /// Ties `arguments[i]` to slot `x` of the current environment.
    MapArg {
        a: Rg,
        i: u16,
        x: u16,
    },
    WithHasEval {
        d: Rg,
        o: Rg,
        k: u16,
    },
    GetField {
        d: Rg,
        o: Rg,
        ic: u16,
    },
    SetField {
        o: Rg,
        v: Rg,
        ic: u16,
    },
    GetElem {
        d: Rg,
        o: Rg,
        k: Rg,
    },
    SetElem {
        o: Rg,
        k: Rg,
        v: Rg,
    },
    DelElem {
        d: Rg,
        o: Rg,
        k: Rg,
    },
    GetSuper {
        d: Rg,
        k: Rg,
        f: Rg,
    },
    SetSuper {
        v: Rg,
        k: Rg,
        f: Rg,
    },
    GetPriv {
        d: Rg,
        o: Rg,
        k: Rg,
    },
    SetPriv {
        o: Rg,
        k: Rg,
        v: Rg,
    },
    HasPriv {
        d: Rg,
        o: Rg,
        k: Rg,
    },
    /// CreateDataProperty on a literal.
    DefField {
        o: Rg,
        v: Rg,
        ic: u16,
    },
    DefElem {
        o: Rg,
        k: Rg,
        v: Rg,
    },
    /// flags: 0 method, 1 getter, 2 setter; +4 enumerable; +8 private
    DefMethod {
        o: Rg,
        k: Rg,
        f: Rg,
    },
    DefMethodFlags {
        fl: u8,
    },
    SetFnName {
        f: Rg,
        k: Rg,
        pre: u8,
    },
    SetProto {
        o: Rg,
        v: Rg,
    },
    Add {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Sub {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Mul {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Div {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Mod {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Exp {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    BAnd {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    BOr {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    BXor {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Shl {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Shr {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    UShr {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Eq {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Ne {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    SEq {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    SNe {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Lt {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Le {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Gt {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    Ge {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    InstanceOf {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    In {
        d: Rg,
        a: Rg,
        b: Rg,
    },
    AddI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    SubI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    MulI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    AndI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    OrI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    ShlI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    ShrI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    UShrI {
        d: Rg,
        a: Rg,
        i: i16,
    },
    Neg {
        d: Rg,
        a: Rg,
    },
    Plus {
        d: Rg,
        a: Rg,
    },
    BNot {
        d: Rg,
        a: Rg,
    },
    Not {
        d: Rg,
        a: Rg,
    },
    Typeof {
        d: Rg,
        a: Rg,
    },
    ToNumeric {
        d: Rg,
        a: Rg,
    },
    Inc {
        d: Rg,
        a: Rg,
    },
    Dec {
        d: Rg,
        a: Rg,
    },
    ToStr {
        d: Rg,
        a: Rg,
    },
    ToKey {
        d: Rg,
        a: Rg,
    },
    CkObj {
        s: Rg,
    },
    J {
        t: u32,
    },
    JT {
        s: Rg,
        t: u32,
    },
    JF {
        s: Rg,
        t: u32,
    },
    JNullish {
        s: Rg,
        t: u32,
    },
    JNotNullish {
        s: Rg,
        t: u32,
    },
    JUndef {
        s: Rg,
        t: u32,
    },
    JNotUndef {
        s: Rg,
        t: u32,
    },
    /// Fused compare: when the comparison equals `want`, takes the jump in the next instruction, else skips it.
    IfLt {
        a: Rg,
        b: Rg,
        want: bool,
    },
    IfLe {
        a: Rg,
        b: Rg,
        want: bool,
    },
    IfGt {
        a: Rg,
        b: Rg,
        want: bool,
    },
    IfGe {
        a: Rg,
        b: Rg,
        want: bool,
    },
    IfSEq {
        a: Rg,
        b: Rg,
        want: bool,
    },
    IfLtI {
        a: Rg,
        i: i16,
        want: bool,
    },
    IfGtI {
        a: Rg,
        i: i16,
        want: bool,
    },
    IfLeI {
        a: Rg,
        i: i16,
        want: bool,
    },
    IfGeI {
        a: Rg,
        i: i16,
        want: bool,
    },
    IfSEqI {
        a: Rg,
        i: i16,
        want: bool,
    },
    /// Callee in f, this in f+1, arguments from f+2.
    Call {
        d: Rg,
        f: Rg,
        n: u16,
    },
    /// Adds a value to the list of resources of a block. `hint`: 1 for `await using`.
    AddUsing {
        ds: Rg,
        v: Rg,
        hint: u16,
    },
    /// Disposes of resources from the end of the list. `reg` is a completion as in `finally`.
    /// Sets t + 1 when it must be resumed after awaiting t; t + 2 holds the state.
    Dispose {
        ds: Rg,
        reg: Rg,
        t: Rg,
    },
    /// Adds the error `s` to the completion in `reg`.
    Suppress {
        reg: Rg,
        s: Rg,
    },
    /// Replaces the current frame when it can; `Ret` follows for when it cannot.
    TailCall {
        d: Rg,
        f: Rg,
        n: u16,
    },
    EvalSpread {
        d: Rg,
        f: Rg,
    },
    CallSpread {
        d: Rg,
        f: Rg,
    },
    New {
        d: Rg,
        f: Rg,
        n: u16,
    },
    NewSpread {
        d: Rg,
        f: Rg,
    },
    SuperCall {
        d: Rg,
        f: Rg,
        n: u16,
    },
    SuperSpread {
        d: Rg,
        f: Rg,
    },
    DefaultSuper {
        d: Rg,
    },
    CallEval {
        d: Rg,
        f: Rg,
        n: u16,
    },
    EvalScope {
        k: u32,
    },
    Ret {
        s: Rg,
    },
    RetUndef,
    RetCtor {
        s: Rg,
        this: Rg,
    },
    NewObj {
        d: Rg,
    },
    NewArr {
        d: Rg,
        n: u32,
    },
    ArrPush {
        a: Rg,
        v: Rg,
    },
    ArrHole {
        a: Rg,
    },
    ArrSpread {
        a: Rg,
        v: Rg,
    },
    Regex {
        d: Rg,
        k: u32,
    },
    Closure {
        d: Rg,
        i: u32,
    },
    Template {
        d: Rg,
        k: u32,
    },
    /// d = constructor, d+1 = prototype; p = parent or 0xFFFF
    Class {
        d: Rg,
        p: Rg,
        i: u16,
    },
    NewPriv {
        d: Rg,
        k: u32,
    },
    /// Three registers for the decorated elements of a class; see `decorators`.
    Decorated {
        s: Rg,
    },
    /// Key, value and decorators of an element are in `k` and after.
    Decorate {
        s: Rg,
        k: Rg,
        kind: u16,
    },
    /// Puts the private name of the value in `k + 3`.
    AutoAccessor {
        c: Rg,
        k: Rg,
        kind: u16,
    },
    DecorateAll {
        s: Rg,
        c: Rg,
    },
    DecorateClass {
        c: Rg,
        name: Rg,
        list: Rg,
    },
    /// kinds: see `Vm::init_fields`
    AddField {
        c: Rg,
        k: Rg,
        kind: u16,
    },
    StaticField {
        c: Rg,
        k: Rg,
        f: Rg,
    },
    InitFields {
        this: Rg,
        f: Rg,
    },
    CopyProps {
        d: Rg,
        s: Rg,
        /// array of excluded keys, or 0xFFFF
        ex: Rg,
    },
    /// Iterator record in it (iterator), it+1 (next), it+2 (done flag).
    GetIter {
        it: Rg,
        s: Rg,
        is_async: bool,
    },
    /// Followed by a jump taken when exhausted.
    IterNext {
        d: Rg,
        it: Rg,
    },
    IterClose {
        it: Rg,
        silent: bool,
    },
    IterRest {
        d: Rg,
        it: Rg,
    },
    /// Calls next(v) for async iteration; result still wrapped.
    IterCall {
        d: Rg,
        it: Rg,
    },
    /// d = value of result object s; jump in next instruction when done
    IterUnwrap {
        d: Rg,
        s: Rg,
        it: Rg,
    },
    IterReturn {
        d: Rg,
        it: Rg,
    },
    IterCkObj {
        s: Rg,
    },
    ForInPrep {
        d: Rg,
        s: Rg,
    },
    ForInNext {
        d: Rg,
        it: Rg,
    },
    Throw {
        s: Rg,
    },
    DeclGlobal {
        k: u32,
    },
    SealGlobal {
        k: u32,
    },
    CkSuper {
        s: Rg,
    },
    GetLen {
        d: Rg,
        o: Rg,
    },
    EvalVarObj {
        d: Rg,
        up: u16,
        i: u16,
    },
    ThrowErr {
        kind: u8,
        k: u32,
    },
    GenStart,
    AsyncStart,
    Yield {
        d: Rg,
        s: Rg,
        /// register receiving the resumption mode
        m: Rg,
    },
    Await {
        d: Rg,
        s: Rg,
    },
    YieldRaw {
        d: Rg,
        s: Rg,
        m: Rg,
    },
    /// yield* step: d value, s received value, it iterator; next instr jump when done
    YieldStar {
        d: Rg,
        m: Rg,
        it: Rg,
    },
    RestArgs {
        d: Rg,
    },
    Arguments {
        d: Rg,
    },
    ImportCall {
        phase: crate::module::Phase,
        d: Rg,
        s: Rg,
        o: Rg,
    },
    ImportMeta {
        d: Rg,
    },
    ToObj {
        d: Rg,
        s: Rg,
    },
    /// Stands in for an instruction whose values are noted.
    Watch,
    /// Stands in for an instruction where compiled code begins.
    Enter {
        k: u16,
    },
}

#[derive(Clone, Copy)]
pub struct Handler {
    pub start: u32,
    pub end: u32,
    pub target: u32,
    pub reg: Rg,
    pub env: Rg,
    /// Also runs for generator return(): reg+1 receives 1 then.
    pub fin: bool,
}

/// Inline cache entry. Shape ids are never reused, so stale entries just miss.
#[derive(Clone, Copy)]
pub struct Ic {
    pub shape: u32,
    pub slot: u32,
    pub epoch: u32,
    pub holder: Option<Obj>,
    /// Transition target for property-adding stores.
    pub next: Option<Gc<crate::object::Shape>>,
}
impl Ic {
    pub const EMPTY: Ic = Ic { shape: 0, slot: 0, epoch: 0, holder: None, next: None };
}

pub struct Source {
    pub text: Box<str>,
    pub name: String,
    lines: std::cell::OnceCell<Vec<u32>>,
    pub line0: u32,
    /// See `View::to_source`.
    pub lone: bool,
    /// For code from eval: the script or module that imports are relative to.
    from: String,
}
impl Source {
    pub fn new(text: &str, name: &str) -> Rc<Source> {
        Self::inside((text.into(), false), name, String::new())
    }
    /// Source text that belongs to the script or module `from`.
    pub fn inside((text, lone): (String, bool), name: &str, from: String) -> Rc<Source> {
        Rc::new(Source { text: text.into(), name: name.into(), lines: Default::default(), line0: 1, lone, from })
    }
    pub fn referrer(&self) -> &str {
        if self.from.is_empty() {
            &self.name
        } else {
            &self.from
        }
    }
    pub fn line_col(&self, pos: u32) -> (u32, u32) {
        let l = self.lines.get_or_init(|| {
            std::iter::once(0)
                .chain(self.text.bytes().enumerate().filter(|(_, c)| *c == b'\n').map(|(i, _)| i as u32 + 1))
                .collect()
        });
        let i = l.partition_point(|x| *x <= pos) - 1;
        (i as u32 + self.line0, pos - l[i] + 1)
    }
}

/// Names visible to direct eval, one entry per enclosing scope.
pub struct EvalScopes {
    pub scopes: Vec<OuterScope>,
    pub ctx: crate::parser::EvalCtx,
}
#[derive(Clone)]
pub struct OuterScope {
    pub vars: Vec<(Atom, u16, crate::ast::VarKind)>,
    pub env: bool,
    pub is_func: bool,
    pub with: bool,
    /// The eval is among the parameters of this function.
    pub params: bool,
}

pub struct Code {
    pub ins: Box<[I]>,
    pub consts: Box<[Value]>,
    pub ic_keys: Box<[PropKey]>,
    pub ics: Box<[Ic]>,
    pub children: Box<[Gc<Code>]>,
    pub handlers: Box<[Handler]>,
    /// (first instruction, source offset), sorted
    pub lines: Box<[(u32, u32)]>,
    pub evals: Vec<EvalScopes>,
    pub name: Atom,
    pub nparams: u16,
    pub len: u16,
    pub nregs: u16,
    pub strict: bool,
    pub arrow: bool,
    pub is_async: bool,
    pub is_gen: bool,
    pub kind: crate::ast::FnKind,
    pub uses_args: bool,
    pub src: Rc<Source>,
    pub range: (u32, u32),
    /// The instructions to run: `ins`, or a copy with stand-ins.
    pub run: *const I,
    /// Compiled code for calls, or null.
    pub start: *const u8,
    /// How many properties objects made by this constructor got.
    pub room: u8,
    /// Rises with use. Above 0, something is done about it.
    pub heat: i32,
    #[cfg(any(unix, windows))]
    pub hot: Option<Box<crate::jit::hot::Hot>>,
}
impl Cell for Code {
    const KIND: u8 = K_CODE;
    fn trace(&self, m: &mut Marker) {
        m.vals(&self.consts);
        for c in &self.children {
            m.gc(*c);
        }
        for i in &self.ics {
            m.opt(i.holder);
            m.opt(i.next);
        }
        #[cfg(any(unix, windows))]
        if let Some(h) = &self.hot {
            h.trace(m);
        }
    }
    fn extra(&self) -> usize {
        self.ins.len() * 8
            + self.consts.len() * 8
            + self.ic_keys.len() * 4
            + self.ics.len() * 24
            + self.children.len() * 8
            + self.lines.len() * 8
    }
}
