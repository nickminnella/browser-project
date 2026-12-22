//! Syntax tree and the static scope tree built alongside it.
use crate::lexer::T;
use crate::module::Phase;
use crate::string::Atom;
use crate::value::{Str, Value};
use std::collections::HashMap;
use std::rc::Rc;

pub type B<T> = Box<T>;
pub type ScopeId = usize;

pub enum Expr {
    Lit(Value),
    Ident(Atom, u32),
    This(u32),
    Template(Vec<(Option<Str>, Str)>, Vec<Expr>),
    Tagged(B<Expr>, Vec<(Option<Str>, Str)>, Vec<Expr>, u32),
    Regex(Str, Str),
    /// `None` is a hole.
    Array(Vec<Option<Expr>>),
    Object(Vec<PropDef>),
    Func(Rc<Func>),
    Class(B<Class>),
    Unary(T, B<Expr>),
    Typeof(B<Expr>),
    Delete(B<Expr>),
    /// (is increment, is prefix, target)
    Update(bool, bool, B<Expr>, u32),
    Binary(T, B<Expr>, B<Expr>),
    /// `&&`, `||`, `??`
    Logical(T, B<Expr>, B<Expr>),
    Assign(B<Pat>, B<Expr>),
    /// Compound assignment; `T` is the underlying binary or logical operator.
    OpAssign(T, B<Expr>, B<Expr>),
    Cond(B<Expr>, B<Expr>, B<Expr>),
    Call(B<Expr>, Vec<Expr>, u32),
    New(B<Expr>, Vec<Expr>, u32),
    Member(B<Expr>, Atom, u32),
    Index(B<Expr>, B<Expr>, u32),
    Priv(B<Expr>, Atom, u32),
    PrivIn(Atom, B<Expr>),
    /// Delimits an optional chain; `Opt` marks each `?.` inside it.
    Chain(B<Expr>),
    Opt(B<Expr>),
    SuperMember(Atom, u32),
    SuperIndex(B<Expr>, u32),
    SuperCall(Vec<Expr>, u32),
    NewTarget,
    ImportMeta,
    ImportCall(B<Expr>, Option<B<Expr>>, Phase),
    Seq(Vec<Expr>),
    /// The flag tells `[...a,]`, which is no valid pattern, from `[...a]`.
    Spread(B<Expr>, bool),
    Yield(Option<B<Expr>>, bool),
    Await(B<Expr>),
    Paren(B<Expr>),
    /// `{a = 1}`: only legal when reinterpreted as a pattern.
    CoverInit(Atom, B<Expr>, u32),
}

pub enum PropName {
    Static(Atom),
    Computed(Expr),
    Private(Atom),
}
pub enum PropKind {
    Value(Expr),
    Method(Rc<Func>),
    Get(Rc<Func>),
    Set(Rc<Func>),
    Spread(Expr),
    Proto(Expr),
    /// Class field, `None` when it has no initialiser.
    Field(Option<Rc<Func>>),
    StaticBlock(Rc<Func>),
    AutoAccessor(Option<Rc<Func>>),
}
pub struct PropDef {
    pub name: PropName,
    pub kind: PropKind,
    pub is_static: bool,
    pub shorthand: bool,
}

pub struct Class {
    pub name: Option<Atom>,
    pub parent: Option<Expr>,
    pub ctor: Option<Rc<Func>>,
    pub items: Vec<PropDef>,
    pub decorators: Vec<Expr>,
    /// Decorators of items, by index.
    pub item_decorators: Vec<(usize, Vec<Expr>)>,
    pub scope: ScopeId,
    pub src: (u32, u32),
}

pub enum Pat {
    Ident(Atom, u32),
    /// Assignment target that is not a plain identifier.
    Expr(Expr),
    Array(Vec<Option<PatElem>>, Option<B<Pat>>),
    Object(Vec<(PropName, PatElem)>, Option<B<Pat>>),
}
pub struct PatElem {
    pub pat: Pat,
    pub def: Option<Expr>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VarKind {
    Var,
    Func,
    Param,
    Let,
    Const,
    Class,
    Catch,
    FnName,
    Import,
    Special,
}
impl VarKind {
    pub fn lexical(self) -> bool {
        matches!(self, VarKind::Let | VarKind::Const | VarKind::Class)
    }
    pub fn is_const(self) -> bool {
        matches!(self, VarKind::Const | VarKind::Import)
    }
}

pub enum Stmt {
    Expr(Expr),
    Var(VarKind, Vec<(Pat, Option<Expr>)>),
    /// `using` or `await using` (true).
    Using(bool, Vec<(Pat, Option<Expr>)>),
    /// Sloppy-mode block function: copies the block binding to the var scope.
    FuncHoist(Atom),
    Class(B<Class>),
    Return(Option<Expr>),
    If(Expr, B<Stmt>, Option<B<Stmt>>),
    For(ScopeId, Option<B<Stmt>>, Option<Expr>, Option<Expr>, B<Stmt>),
    ForIn(ForHead),
    ForOf(ForHead, bool),
    While(Expr, B<Stmt>),
    DoWhile(B<Stmt>, Expr),
    Break(Option<Atom>),
    Continue(Option<Atom>),
    Throw(Expr, u32),
    Try(B<Stmt>, Option<(ScopeId, Option<Pat>, B<Stmt>)>, Option<B<Stmt>>),
    Switch(Expr, ScopeId, Vec<(Option<Expr>, Vec<Stmt>)>),
    Labeled(Atom, B<Stmt>),
    Block(ScopeId, Vec<Stmt>),
    With(Expr, ScopeId, B<Stmt>),
    ExportDefault(Expr),
    Empty,
}
pub struct ForHead {
    pub scope: ScopeId,
    pub kind: Option<VarKind>,
    /// Declared with `using` (Some(false)) or `await using` (Some(true)).
    pub using: Option<bool>,
    pub left: Pat,
    pub init: Option<Expr>,
    pub right: Expr,
    pub body: B<Stmt>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FnKind {
    Normal,
    Method,
    Getter,
    Setter,
    Ctor,
    DerivedCtor,
    Fields,
    Program,
    Module,
    Eval,
}

pub struct Func {
    pub name: Atom,
    pub params: Vec<PatElem>,
    pub rest: Option<Pat>,
    pub body: Vec<Stmt>,
    pub scope: ScopeId,
    pub body_scope: Option<ScopeId>,
    pub kind: FnKind,
    pub arrow: bool,
    pub is_async: bool,
    pub is_gen: bool,
    pub strict: bool,
    pub simple: bool,
    pub len: u16,
    pub src: (u32, u32),
}

pub struct Var {
    pub name: Atom,
    pub kind: VarKind,
    pub captured: bool,
    /// May be read before initialisation inside its own function.
    pub early: bool,
    /// Uses after this offset in the same function need no TDZ check.
    pub pos: u32,
}
pub const CROSS: u8 = 1;
pub const WRITE: u8 = 2;
#[derive(Default)]
pub struct Scope {
    pub parent: Option<ScopeId>,
    pub is_func: bool,
    pub is_arrow: bool,
    /// The body of a function whose parameters have a scope of their own.
    pub is_body: bool,
    pub simple: bool,
    /// Uses of `arguments`, less those that cannot change a parameter.
    pub args_leaks: i32,
    /// `arguments[i]` and the parameters are the same variables.
    pub mapped: bool,
    pub vars: Vec<Var>,
    pub map: HashMap<Atom, usize>,
    /// Names used here and not declared: `CROSS` when used by an inner function, `WRITE` when assigned.
    pub refs: HashMap<Atom, u8>,
    pub funcs: Vec<(Atom, Rc<Func>)>,
    pub has_eval: bool,
    pub is_switch: bool,
    /// Holds `using` declarations (1) or `await using` ones (2).
    pub using: u8,
    pub is_catch: bool,
    pub is_class: bool,
    pub with_var: bool,
    pub strict: bool,
    /// Names hoisted through this scope by inner `var`s.
    pub hoisted: Vec<Atom>,
}

#[derive(Clone, PartialEq)]
pub struct Request {
    pub name: Atom,
    /// The `type` attribute.
    pub ty: Option<Atom>,
    pub phase: Phase,
}
pub struct ImportEntry {
    pub module: usize,
    /// `None` is a namespace import.
    pub name: Option<Atom>,
    pub local: Atom,
}
pub enum ExportEntry {
    Local(Atom, Atom),
    From(Atom, usize, Option<Atom>),
    Star(usize),
}
pub struct Program {
    pub func: Func,
    pub scopes: Vec<Scope>,
    pub requests: Vec<Request>,
    pub imports: Vec<ImportEntry>,
    pub exports: Vec<ExportEntry>,
    pub has_tla: bool,
}
