//! Turns hot bytecode into machine code. Registers of the interpreter become
//! values of the kinds that were seen (integers and doubles are not boxed),
//! and every assumption is checked; when one fails, the registers are written
//! back and the interpreter goes on from that instruction.
use super::cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use super::cranelift_codegen::ir::{
    self, types::*, AbiParam, AliasRegion, BlockArg, InstBuilder, MemFlagsData, Signature,
};
use super::cranelift_codegen::isa::CallConv;
use super::cranelift_frontend::{FunctionBuilder, Variable};
use super::hot::*;
use super::Jit;
use crate::ast::FnKind;
use crate::bytecode::*;
use crate::gc::*;
use crate::interp::Frame;
use crate::object::*;
use crate::value::{Obj, Value};
use crate::{Vm, P};
use std::collections::HashMap;
use std::mem::offset_of;

/// How compiled code ends: the instruction to go on with, one of these in
/// bits 32 and up, and the instruction that ended it from bit 36.
pub const ON: u64 = 0;
pub const THROW: u64 = 1;
pub const RETURN: u64 = 2;
pub const REFUSED: u64 = 3;
/// Like `ON`, but expected.
pub const LEAVE: u64 = 4;
/// Returned by `iter_next` at the end.
const DONE: u64 = Value::EMPTY.0 + 1;

type V = ir::Value;
type R<T> = Result<T, String>;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum T {
    /// Not reached yet, or never read again.
    None,
    /// In the interpreter's register, unchanged.
    Mem,
    Int,
    Dbl,
    Bool,
    Obj,
    Any,
}
impl T {
    fn num(self) -> bool {
        matches!(self, T::Int | T::Dbl)
    }
    fn class(self) -> usize {
        match self {
            T::Int | T::Bool => 0,
            T::Dbl => 1,
            _ => 2,
        }
    }
    fn join(self, o: T) -> T {
        match (self, o) {
            (T::None, x) | (x, T::None) => x,
            (a, b) if a == b => a,
            (a, b) if a.num() && b.num() => T::Dbl,
            _ => T::Any,
        }
    }
    fn of(kinds: u8) -> T {
        match kinds {
            INT => T::Int,
            DBL | NUM => T::Dbl,
            BOOL => T::Bool,
            OBJ => T::Obj,
            _ => T::Any,
        }
    }
}
/// The type of each register, and whether it differs from the interpreter's.
type St = Vec<(T, bool)>;
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Int,
    Dbl,
    /// Anything goes: ask the interpreter.
    Gen,
}

/// The register an instruction writes, for those worth watching.
pub fn dest(i: &I) -> Option<u16> {
    use I::*;
    Some(match *i {
        GetEnv { d, .. } | GetGlobal { d, .. } | GetField { d, .. } | GetElem { d, .. } | GetLen { d, .. } => d,
        GetImport { d, .. } | LoadThis { d } => d,
        Add { d, .. } | Sub { d, .. } | Mul { d, .. } | Div { d, .. } | Mod { d, .. } | Exp { d, .. } => d,
        BAnd { d, .. } | BOr { d, .. } | BXor { d, .. } | Shl { d, .. } | Shr { d, .. } | UShr { d, .. } => d,
        AddI { d, .. } | SubI { d, .. } | MulI { d, .. } | AndI { d, .. } | OrI { d, .. } => d,
        ShlI { d, .. } | ShrI { d, .. } | UShrI { d, .. } => d,
        Neg { d, .. } | Plus { d, .. } | BNot { d, .. } | ToNumeric { d, .. } | Inc { d, .. } | Dec { d, .. } => d,
        Call { d, .. } | TailCall { d, .. } | New { d, .. } => d,
        _ => return None,
    })
}
/// The registers whose kinds decide how an instruction is done.
pub fn operands(i: &I) -> [Option<u16>; 2] {
    use I::*;
    match *i {
        Add { a, b, .. } | Sub { a, b, .. } | Mul { a, b, .. } | Div { a, b, .. } | Mod { a, b, .. } => {
            [Some(a), Some(b)]
        }
        Exp { a, b, .. } | BAnd { a, b, .. } | BOr { a, b, .. } | BXor { a, b, .. } => [Some(a), Some(b)],
        Shl { a, b, .. } | Shr { a, b, .. } | UShr { a, b, .. } => [Some(a), Some(b)],
        Eq { a, b, .. } | Ne { a, b, .. } | SEq { a, b, .. } | SNe { a, b, .. } => [Some(a), Some(b)],
        Lt { a, b, .. } | Le { a, b, .. } | Gt { a, b, .. } | Ge { a, b, .. } => [Some(a), Some(b)],
        IfLt { a, b, .. } | IfLe { a, b, .. } | IfGt { a, b, .. } | IfGe { a, b, .. } | IfSEq { a, b, .. } => {
            [Some(a), Some(b)]
        }
        IfLtI { a, .. } | IfLeI { a, .. } | IfGtI { a, .. } | IfGeI { a, .. } | IfSEqI { a, .. } => [Some(a), None],
        AddI { a, .. } | SubI { a, .. } | MulI { a, .. } | AndI { a, .. } | OrI { a, .. } => [Some(a), None],
        ShlI { a, .. } | ShrI { a, .. } | UShrI { a, .. } => [Some(a), None],
        Neg { a, .. } | Plus { a, .. } | BNot { a, .. } | ToNumeric { a, .. } | Inc { a, .. } | Dec { a, .. } => {
            [Some(a), None]
        }
        GetElem { k, .. } => [Some(k), None],
        SetElem { k, .. } => [Some(k), None],
        _ => [None, None],
    }
}
/// The registers read and written by what `Vm::misc` does.
fn misc(i: &I, u: &mut dyn FnMut(u16), d: &mut dyn FnMut(u16)) -> bool {
    use I::*;
    let mut us = |l: &[u16]| l.iter().filter(|r| **r != 0xFFFF).for_each(|r| u(*r));
    match *i {
        GetSuper { d: x, k, f } => {
            us(&[k, f, f - 1]);
            d(x)
        }
        SetSuper { v, k, f } => us(&[v, k, f, f - 1]),
        GetPriv { d: x, o, k } | HasPriv { d: x, o, k } | DelElem { d: x, o, k } => {
            us(&[o, k]);
            d(x)
        }
        SetPriv { o, k, v } | DefElem { o, k, v } => us(&[o, k, v]),
        SetFnName { f, k, .. } => us(&[f, k]),
        SetProto { o, v } => us(&[o, v]),
        CallSpread { d: x, f } | NewSpread { d: x, f } | SuperSpread { d: x, f } => {
            us(&[f, f + 1, f + 2]);
            d(x)
        }
        SuperCall { d: x, f, n } => {
            (f..f + 2 + n).for_each(|r| us(&[r]));
            d(x)
        }
        ArrHole { a } => us(&[a]),
        ArrSpread { a, v } => us(&[a, v]),
        Class { d: x, p, .. } => {
            us(&[p]);
            d(x);
            d(x + 1)
        }
        AddField { c, k, .. } => us(&[c, k, k + 1]),
        StaticField { c, k, f } => us(&[c, k, f]),
        InitFields { this, f } => us(&[this, f]),
        CopyProps { d, s, ex } => us(&[d, s, ex]),
        IterRest { d: x, it } => {
            us(&[it, it + 1, it + 2]);
            d(x);
            d(it + 1);
            d(it + 2)
        }
        ForInPrep { d: x, s } | ToObj { d: x, s } => {
            us(&[s]);
            d(x)
        }
        Throw { s } | CkSuper { s } | InitGlobal { s, .. } => us(&[s]),
        ThrowErr { .. } => {}
        DefaultSuper { d: x } | Regex { d: x, .. } | NewPriv { d: x, .. } | RestArgs { d: x } => d(x),
        Arguments { d: x } | LoadNt { d: x } => d(x),
        _ => return false,
    }
    true
}
/// Reports the registers an instruction reads and writes. False for those
/// that are left to the interpreter.
fn io(i: &I, u: &mut dyn FnMut(u16), d: &mut dyn FnMut(u16)) -> bool {
    use I::*;
    for o in operands(i).into_iter().flatten() {
        u(o);
    }
    if let Some(x) = dest(i) {
        d(x);
    }
    match *i {
        Nop | J { .. } | PushEnv { .. } | PopEnv { .. } | CloneEnv | RetUndef | GetEnv { .. } | GetGlobal { .. } => {}
        LoadK { d: x, .. } | LoadI { d: x, .. } | LoadV { d: x, .. } | LoadFn { d: x } | SaveEnv { d: x } => d(x),
        LoadThis { .. } => {}
        Closure { d: x, .. } | NewObj { d: x } | NewArr { d: x, .. } => d(x),
        Move { d: x, s } => {
            u(s);
            d(x)
        }
        SetEnv { s, .. } | SetGlobal { s, .. } | CkTdz { s, .. } | CkThis { s } | CkObj { s } | Ret { s } => u(s),
        JT { s, .. } | JF { s, .. } | JNullish { s, .. } | JNotNullish { s, .. } => u(s),
        JUndef { s, .. } | JNotUndef { s, .. } => u(s),
        GetField { o, .. } | GetLen { o, .. } | GetElem { o, .. } => u(o),
        SetField { o, v, .. } | DefField { o, v, .. } | SetElem { o, v, .. } => {
            u(o);
            u(v)
        }
        ArrPush { a, v } => {
            u(a);
            u(v)
        }
        Eq { d: x, .. } | Ne { d: x, .. } | SEq { d: x, .. } | SNe { d: x, .. } => d(x),
        Lt { d: x, .. } | Le { d: x, .. } | Gt { d: x, .. } | Ge { d: x, .. } => d(x),
        Not { d: x, a } | Typeof { d: x, a } | ToStr { d: x, a } | ToKey { d: x, a } => {
            u(a);
            d(x)
        }
        InstanceOf { d: x, a, b } | In { d: x, a, b } => {
            u(a);
            u(b);
            d(x)
        }
        Call { f, n, .. } | TailCall { f, n, .. } => (f..f + 2 + n).for_each(u),
        New { f, n, .. } => {
            u(f);
            (f + 2..f + 2 + n).for_each(u)
        }
        GetIter { it, s, is_async: false } => {
            u(s);
            (it..it + 3).for_each(d)
        }
        IterNext { d: x, it } => {
            (it..it + 3).for_each(u);
            d(x);
            d(it + 1);
            d(it + 2)
        }
        IterClose { it, .. } => {
            (it..it + 3).for_each(u);
            d(it + 2)
        }
        IfLt { .. } | IfLe { .. } | IfGt { .. } | IfGe { .. } | IfSEq { .. } => {}
        IfLtI { .. } | IfLeI { .. } | IfGtI { .. } | IfGeI { .. } | IfSEqI { .. } => {}
        ForInNext { d: x, it } => {
            u(it);
            u(x);
            d(x)
        }
        RetCtor { s, this } => {
            u(s);
            u(this)
        }
        _ => return operands(i)[0].is_some() || misc(i, u, d),
    }
    true
}
/// Where control goes: on, and to a target.
fn next(ins: &[I], pc: usize) -> [Option<usize>; 2] {
    use I::*;
    let after = || {
        let J { t } = ins[pc + 1] else { unreachable!() };
        [Some(pc + 2), Some(t as usize)]
    };
    match ins[pc] {
        J { t } => [Some(t as usize), None],
        JT { t, .. } | JF { t, .. } | JNullish { t, .. } | JNotNullish { t, .. } => [Some(pc + 1), Some(t as usize)],
        JUndef { t, .. } | JNotUndef { t, .. } => [Some(pc + 1), Some(t as usize)],
        IfLt { .. } | IfLe { .. } | IfGt { .. } | IfGe { .. } | IfSEq { .. } | IterNext { .. } | ForInNext { .. } => {
            after()
        }
        IfLtI { .. } | IfLeI { .. } | IfGtI { .. } | IfGeI { .. } | IfSEqI { .. } => after(),
        Ret { .. } | RetUndef | RetCtor { .. } | Throw { .. } | ThrowErr { .. } => [None, None],
        _ => [Some(pc + 1), None],
    }
}

/// Where the parts of library types are, found by looking at samples.
#[derive(Clone, Copy)]
struct Lay {
    ptr: i32,
    len: i32,
    cap: i32,
    /// The pointer in `Internal`.
    int: i32,
    /// The pointer of a boxed slice.
    slice: i32,
    /// The value of `Some(usize)`, and what the other half holds then.
    some: i32,
    tag: i64,
}
fn words<X>(x: &X) -> Vec<usize> {
    let n = size_of::<X>() / 8;
    (0..n).map(|i| unsafe { (x as *const X as *const usize).add(i).read_volatile() }).collect()
}
fn lay() -> Lay {
    thread_local! { static L: Lay = {
        let at = |w: &[usize], v: usize| w.iter().position(|x| *x == v).unwrap() as i32 * 8;
        let mut v: Vec<Value> = Vec::with_capacity(37);
        v.push(Value::NULL);
        let w = words(&v);
        let b: Box<[Value]> = vec![Value::NULL; 3].into();
        let i = Internal::Vals(Box::default());
        let Internal::Vals(p) = &i else { unreachable!() };
        let o = Some(0x7654_3210usize);
        let s = at(&words(&o), 0x7654_3210);
        Lay {
            ptr: at(&w, v.as_ptr() as usize), len: at(&w, 1), cap: at(&w, 37),
            int: at(&words(&i), &**p as *const _ as usize),
            slice: at(&words(&b), b.as_ptr() as usize),
            some: s, tag: words(&o)[1 - s as usize / 8] as i64,
        }
    } }
    L.with(|l| *l)
}

fn region(i: u32) -> MemFlagsData {
    MemFlagsData::trusted().with_alias_region(Some(AliasRegion::from_u32(i)))
}
/// The interpreter's registers and frame.
fn reg() -> MemFlagsData {
    region(0)
}
/// The fixed parts of cells and of the engine.
fn head() -> MemFlagsData {
    region(1)
}
/// Slots, elements, and what is in buffers.
fn data() -> MemFlagsData {
    region(2)
}
const OBJ_AT: usize = offset_of!(GcBox<Object>, v);
const SHAPE: i32 = (OBJ_AT + offset_of!(Object, shape)) as i32;
const SLOTS: i32 = (OBJ_AT + offset_of!(Object, slots)) as i32;
const ELEMENTS: i32 = (OBJ_AT + offset_of!(Object, elements)) as i32;
const INNER: i32 = (OBJ_AT + offset_of!(Object, int)) as i32;
const ALEN: i32 = (OBJ_AT + offset_of!(Object, alen)) as i32;
const FLAGS: i32 = (OBJ_AT + offset_of!(Object, flags)) as i32;
const CLASS: i32 = (OBJ_AT + offset_of!(Object, class)) as i32;
const SHAPE_ID: i32 = (offset_of!(GcBox<Shape>, v) + offset_of!(Shape, id)) as i32;
const ENV_AT: usize = offset_of!(GcBox<Env>, v);
const PARENT: i32 = (ENV_AT + offset_of!(Env, parent)) as i32;
const VALS: i32 = (ENV_AT + offset_of!(Env, vals)) as i32;
const TAG_INT: i64 = (Value::int(0).0 >> 48) as i64;
const TAG_OBJ: i64 = 0xFFFB;
const PTR: i64 = 0x0000_FFFF_FFFF_FFFF;

/// Functions that are done without a call.
#[derive(Clone, Copy)]
enum Known {
    Floor,
    Ceil,
    Trunc,
    Sqrt,
    Abs,
    Min,
    Max,
    Imul,
    /// A function of one double.
    F1(extern "C" fn(f64) -> f64),
    Code,
    Push,
}
fn known(vm: &mut Vm, f: Obj, n: u16) -> Option<Known> {
    let Internal::Native(x) = &f.int else { return None };
    let name = vm.key_name(x.name);
    let own = |vm: &mut Vm, o: Obj| {
        let k = vm.intern(&name);
        o.shape.find(k).is_some_and(|(i, g)| g & ACC == 0 && o.slots[i] == Value::obj(f))
    };
    macro_rules! f1 {
        ($e:expr) => {{
            extern "C" fn f(x: f64) -> f64 {
                let f: fn(f64) -> f64 = $e;
                f(x)
            }
            Known::F1(f)
        }};
    }
    if n == 1 {
        let s = vm.protos[P::String as usize];
        if name == "charCodeAt" && own(vm, s) {
            return Some(Known::Code);
        }
        let a = vm.protos[P::Array as usize];
        if name == "push" && own(vm, a) {
            return Some(Known::Push);
        }
    }
    let k = vm.intern("Math");
    let (i, g) = vm.global.shape.find(k)?;
    let m = vm.global.slots[i].to_obj().filter(|_| g & ACC == 0)?;
    if !own(vm, m) {
        return None;
    }
    Some(match (&name[..], n) {
        ("floor", 1) => Known::Floor,
        ("ceil", 1) => Known::Ceil,
        ("trunc", 1) => Known::Trunc,
        ("sqrt", 1) => Known::Sqrt,
        ("abs", 1) => Known::Abs,
        ("min", 2) => Known::Min,
        ("max", 2) => Known::Max,
        ("imul", 2) => Known::Imul,
        ("sin", 1) => f1!(f64::sin),
        ("cos", 1) => f1!(f64::cos),
        ("tan", 1) => f1!(f64::tan),
        ("atan", 1) => f1!(f64::atan),
        ("exp", 1) => f1!(f64::exp),
        ("log", 1) => f1!(f64::ln),
        ("round", 1) => f1!(crate::builtins::math::round),
        _ => return None,
    })
}
/// Where a shape has a property.
enum Place {
    Own(usize),
    Of(Obj, usize),
}
fn place(vm: &Vm, s: Gc<Shape>, k: crate::string::PropKey) -> Option<Place> {
    if k.is_index() {
        return None;
    }
    if let Some((i, f)) = s.find(k) {
        return (f & ACC == 0).then_some(Place::Own(i));
    }
    let mut p = s.proto;
    while let Some(o) = p {
        if o.has(F_EXOTIC | F_LAZY) || o.class == Class::Array && k == crate::string::a::length {
            return None;
        }
        if let Some((i, f)) = o.shape.find(k) {
            return (f & ACC == 0).then_some(Place::Of(o, i));
        }
        p = o.shape.proto;
    }
    let _ = vm;
    None
}

struct Exit {
    block: ir::Block,
    /// The complete code to return.
    code: u64,
    st: St,
    /// Registers the interpreter may still read there.
    live: usize,
    extra: Option<(u16, V)>,
}
struct Gen<'a> {
    b: FunctionBuilder<'a>,
    m: &'a mut Vm,
    code: Gc<Code>,
    h: &'a Hot,
    regs: *mut Value,
    lay: Lay,
    vm: V,
    r: V,
    fp: V,
    env: Variable,
    tick: Variable,
    vars: HashMap<(u16, usize), Variable>,
    st: St,
    pc: usize,
    live: Vec<u64>,
    used: Vec<u64>,
    /// Where blocks begin.
    blocks_at: Vec<bool>,
    wide: usize,
    known: HashMap<usize, (Obj, Known)>,
    exits: Vec<Exit>,
    out: Option<ir::Block>,
    thrown: Option<ir::Block>,
    allocs: bool,
    /// Past the entry.
    begun: bool,
    keep: Vec<Value>,
    blocks: HashMap<usize, (ir::Block, St)>,
}

pub fn compile(j: &mut Jit, vm: &mut Vm, code: Gc<Code>, h: &mut Hot, k: usize, regs: *mut Value) -> R<()> {
    let ins = &code.ins;
    let nr = code.nregs as usize;
    let entry = h.entries[k].pc as usize;
    // What can be reached without the interpreter.
    let sup = |pc: usize| {
        h.runs(pc, k)
            && io(&ins[pc], &mut |_| (), &mut |_| ())
            && !(matches!(ins[pc], I::LoadThis { .. }) && code.arrow && code.kind == FnKind::Normal)
            // This may be a direct eval.
            && !(matches!(ins[pc], I::TailCall { .. }) && matches!(ins[pc + 1], I::EvalScope { .. }))
    };
    if !sup(entry) {
        return Err("nothing to compile".into());
    }
    let mut reach = vec![false; ins.len()];
    let mut heads = vec![false; ins.len()];
    let mut todo = vec![entry];
    heads[entry] = true;
    let mut allocs = false;
    while let Some(pc) = todo.pop() {
        if reach[pc] {
            continue;
        }
        reach[pc] = true;
        if !sup(pc) {
            continue;
        }
        let i = &ins[pc];
        allocs |= matches!(
            i,
            I::NewObj { .. }
                | I::NewArr { .. }
                | I::Closure { .. }
                | I::PushEnv { .. }
                | I::CloneEnv
                | I::ArrPush { .. }
                | I::Call { .. }
                | I::TailCall { .. }
                | I::SuperCall { .. }
                | I::New { .. }
                | I::SetField { .. }
                | I::SetElem { .. }
                | I::DefField { .. }
        ) || matches!(i, I::Add { .. } | I::ToStr { .. } | I::GetElem { .. } | I::IterNext { .. })
            && h.takes[pc] | h.seen[pc] & !NUM != 0;
        let n = next(ins, pc);
        for t in n.into_iter().flatten() {
            if n[1].is_some() || matches!(i, I::J { .. }) || !sup(t) {
                heads[t] = true;
            }
            todo.push(t);
        }
    }
    // Registers read later on. The interpreter may read all of them.
    let wide = nr / 64 + 1;
    let tried = |pc: usize| code.handlers.iter().any(|h| (h.start as usize) <= pc && pc < h.end as usize);
    let flow = |all: u64| {
        let mut live = vec![0u64; ins.len() * wide];
        loop {
            let mut changed = false;
            for pc in (0..ins.len()).rev().filter(|p| reach[*p]) {
                let mut s = vec![0u64; wide];
                if !sup(pc) || tried(pc) {
                    s.fill(all);
                }
                if sup(pc) {
                    for t in next(ins, pc).into_iter().flatten() {
                        (0..wide).for_each(|k| s[k] |= live[t * wide + k]);
                    }
                    let (mut us, mut ds) = (vec![], vec![]);
                    io(&ins[pc], &mut |r| us.push(r as usize), &mut |r| ds.push(r as usize));
                    if !tried(pc) || all == 0 {
                        ds.iter().for_each(|r| s[r / 64] &= !(1 << (r % 64)));
                    }
                    us.iter().for_each(|r| s[r / 64] |= 1 << (r % 64));
                }
                let l = &mut live[pc * wide..][..wide];
                if l != &s[..] {
                    l.copy_from_slice(&s);
                    changed = true;
                }
            }
            if !changed {
                return live;
            }
        }
    };
    let live = flow(!0);
    let used = flow(0);
    let mut known_at = HashMap::new();
    for (pc, l) in &h.met {
        if let ([Met::Fn(f)], I::Call { n, .. } | I::TailCall { n, .. }) = (&l[..], &ins[*pc as usize]) {
            if let Some(k) = known(vm, *f, *n).filter(|_| f.alen == vm.realm && !h.hard(*pc as usize)) {
                known_at.insert(*pc as usize, (*f, k));
            }
        }
    }
    let first: St = (0..nr)
        .map(|r| {
            if used[entry * wide + r / 64] >> (r % 64) & 1 == 0 {
                return (T::Mem, false);
            }
            let t = T::of(h.entries[k].kinds[r]);
            (if t == T::Any { T::Mem } else { t }, false)
        })
        .collect();

    let conv = CallConv::triple_default(j.isa.triple());
    let conf = j.isa.frontend_config();
    let mut sig = Signature::new(conv);
    sig.params = vec![AbiParam::new(I64); 3];
    sig.returns = vec![AbiParam::new(I64)];
    j.ctx.func.signature = sig;
    let mut b = FunctionBuilder::new(&mut j.ctx.func, &mut j.fctx);
    for (user_id, d) in ["registers", "heads", "data"].into_iter().enumerate() {
        b.func.dfg.alias_regions.insert(ir::AliasRegionData { user_id: user_id as u32, description: d.into() });
    }
    let e = b.create_block();
    b.append_block_params_for_function_params(e);
    b.switch_to_block(e);
    let p = b.block_params(e).to_vec();
    let (env, tick) = (b.declare_var(I64), b.declare_var(I32));
    let mut g = Gen {
        b,
        m: vm,
        code,
        h,
        regs,
        lay: lay(),
        vm: p[0],
        r: p[1],
        fp: p[2],
        env,
        tick,
        vars: HashMap::new(),
        st: first.clone(),
        pc: entry,
        live,
        used,
        blocks_at: heads.clone(),
        wide,
        known: known_at,
        exits: vec![],
        out: None,
        thrown: None,
        allocs,
        begun: false,
        keep: vec![],
        blocks: HashMap::new(),
    };
    // The types at the head of each block.
    let mut state: HashMap<usize, St> = HashMap::from([(entry, g.trim(&first, entry))]);
    let mut todo = vec![entry];
    while let Some(h) = todo.pop() {
        let mut st = state[&h].clone();
        let mut pc = h;
        loop {
            if !sup(pc) {
                break;
            }
            g.step(pc, &mut st);
            let n = next(ins, pc);
            if n[1].is_none() && n[0].is_some_and(|t| t == pc + 1 && !heads[t]) {
                pc += 1;
                continue;
            }
            for t in n.into_iter().flatten() {
                let s = g.trim(&st, t);
                match state.get_mut(&t) {
                    None => {
                        state.insert(t, s);
                        todo.push(t);
                    }
                    Some(o) => {
                        let mut changed = false;
                        for (a, b) in o.iter_mut().zip(s) {
                            let j = (a.0.join(b.0), a.1 | b.1);
                            // What was changed on one way must be kept.
                            let j = if j.0 == T::Mem { (T::Mem, false) } else { j };
                            changed |= j != *a;
                            *a = j;
                        }
                        if changed && !todo.contains(&t) {
                            todo.push(t);
                        }
                    }
                }
            }
            break;
        }
    }
    let mut order: Vec<usize> = state.keys().copied().collect();
    order.sort();
    for h in &order {
        let b = g.b.create_block();
        g.blocks.insert(*h, (b, state.remove(h).unwrap()));
    }
    // The entry: check what is relied on.
    let env = g.b.ins().load(I64, reg(), g.fp, offset_of!(Frame, env) as i32);
    g.b.def_var(g.env, env);
    let n = g.b.ins().iconst(I32, 4096);
    g.b.def_var(g.tick, n);
    let refuse = g.b.create_block();
    g.b.set_cold_block(refuse);
    let start = g.b.create_block();
    for (i, (t, _)) in first.iter().enumerate().filter(|x| x.1 .0 != T::Mem) {
        let v = g.b.ins().load(I64, reg(), g.r, i as i32 * 8);
        let v = g.unbox(v, *t, refuse);
        g.put(i as u16, *t, v);
    }
    g.b.ins().jump(start, &[]);
    g.b.switch_to_block(refuse);
    let x = g.b.ins().iconst(I64, (REFUSED << 32 | entry as u64) as i64);
    g.b.ins().return_(&[x]);
    g.b.switch_to_block(start);
    g.st = first;
    g.go(entry);
    g.begun = true;
    for h in order {
        let (b, st) = &g.blocks[&h];
        g.b.switch_to_block(*b);
        g.st = st.clone();
        let mut pc = h;
        loop {
            g.pc = pc;
            (g.out, g.thrown) = (None, None);
            if !sup(pc) {
                let x = g.leave(LEAVE, pc, None);
                g.b.ins().jump(x, &[]);
                break;
            }
            let done = g.ins(&ins[pc])?;
            if done {
                break;
            }
            if heads[pc + 1] {
                g.go(pc + 1);
                break;
            }
            pc += 1;
        }
    }
    g.finish_exits();
    g.b.seal_all_blocks();
    let keep = std::mem::take(&mut g.keep);
    g.b.finalize(conf);
    h.keep.extend(keep);
    Ok(())
}

impl Gen<'_> {
    fn alive(&self, pc: usize, r: usize) -> bool {
        self.live[pc * self.wide + r / 64] >> (r % 64) & 1 == 1
    }
    /// Forgets registers that are not read from `to` on.
    fn trim(&self, st: &St, to: usize) -> St {
        st.iter()
            .enumerate()
            .map(|(i, s)| if s.0 == T::Mem || self.alive(to, i) { *s } else { (T::None, false) })
            .collect()
    }
    // ---- types ----
    fn pred(&self, pc: usize) -> T {
        if self.h.hard(pc) {
            return T::Any;
        }
        T::of(self.h.seen[pc])
    }
    fn mode(&self, pc: usize, a: T, b: T) -> Mode {
        if a.num() && b.num() {
            return if a == T::Int && b == T::Int { Mode::Int } else { Mode::Dbl };
        }
        if self.h.hard(pc) || a == T::Bool || b == T::Bool || a == T::Obj || b == T::Obj {
            return Mode::Gen;
        }
        match self.h.takes[pc] {
            INT if a != T::Dbl && b != T::Dbl => Mode::Int,
            0 | INT | DBL | NUM => Mode::Dbl,
            _ => Mode::Gen,
        }
    }
    /// Whether only the low 32 bits of the result at `pc` matter, as in
    /// `(a + b) | 0`, so that it may wrap around.
    fn wraps(&self, pc: usize, st: &St, n: u32) -> bool {
        use I::*;
        let ins = &self.code.ins;
        let int = |r: u16| st[r as usize].0 == T::Int;
        let d = match ins[pc] {
            Add { d, a, b } | Sub { d, a, b } if int(a) && int(b) || n > 0 => d,
            // Products of two registers could be too large to be exact.
            AddI { d, a, .. } | SubI { d, a, .. } if int(a) || n > 0 => d,
            MulI { d, a, .. } if n == 0 && int(a) => d,
            _ => return false,
        };
        if n > 6 || pc + 2 >= ins.len() || self.blocks_at[pc + 1] {
            return false;
        }
        // The next instruction has to be the only one that looks at it.
        let (e, x, y, bits) = match ins[pc + 1] {
            BAnd { d, a, b } | BOr { d, a, b } | BXor { d, a, b } => (d, a, Some(b), true),
            Shl { d, a, b } | Shr { d, a, b } | UShr { d, a, b } => (d, a, Some(b), true),
            AndI { d, a, .. } | OrI { d, a, .. } | ShlI { d, a, .. } => (d, a, None, true),
            ShrI { d, a, .. } | UShrI { d, a, .. } => (d, a, None, true),
            Add { d, a, b } | Sub { d, a, b } => (d, a, Some(b), false),
            AddI { d, a, .. } | SubI { d, a, .. } => (d, a, None, false),
            _ => return false,
        };
        if x != d && y != Some(d) || self.h.hard(pc + 1) {
            return false;
        }
        if e != d && self.used[(pc + 2) * self.wide + d as usize / 64] >> (d % 64) & 1 == 1 || self.tried(pc) {
            return false;
        }
        [Some(x), y].into_iter().flatten().all(|r| r == d || int(r)) && (bits || self.wraps(pc + 1, st, n + 1))
    }
    fn tried(&self, pc: usize) -> bool {
        self.code.handlers.iter().any(|h| (h.start as usize) <= pc && pc < h.end as usize)
    }
    /// The type an arithmetic instruction gives.
    fn arith(&self, pc: usize, op: u8, a: T, b: T, st: &St) -> T {
        if matches!(op, b'+' | b'-' | b'*') && self.wraps(pc, st, 0) {
            return T::Int;
        }
        let m = self.mode(pc, a, b);
        let ints = self.h.seen[pc] & DBL == 0 && !self.h.hard(pc);
        match (m, op) {
            (Mode::Gen, _) => self.pred(pc),
            (_, b'&' | b'|' | b'^' | b'l' | b'r') => T::Int,
            (_, b'u') => {
                if ints {
                    T::Int
                } else {
                    T::Dbl
                }
            }
            (_, b'p') => T::Dbl,
            (Mode::Int, b'/') => {
                if ints && self.h.seen[pc] == INT {
                    T::Int
                } else {
                    T::Dbl
                }
            }
            (Mode::Int, _) => {
                if ints {
                    T::Int
                } else {
                    T::Dbl
                }
            }
            _ => T::Dbl,
        }
    }
    fn known_type(&self, pc: usize, k: Known, st: &St, f: u16) -> T {
        let int = |r: u16| st[r as usize].0 == T::Int;
        match k {
            Known::Floor | Known::Ceil | Known::Trunc => {
                if self.h.seen[pc] == INT {
                    T::Int
                } else {
                    T::Dbl
                }
            }
            Known::Abs => {
                if int(f + 2) && self.h.seen[pc] == INT {
                    T::Int
                } else {
                    T::Dbl
                }
            }
            Known::Min | Known::Max => {
                if int(f + 2) && int(f + 3) {
                    T::Int
                } else {
                    T::Dbl
                }
            }
            Known::Imul | Known::Code | Known::Push => T::Int,
            Known::Sqrt | Known::F1(_) => T::Dbl,
        }
    }
    fn typed_at(&self, pc: usize) -> Option<Met> {
        let l = self.h.met.get(&(pc as u32));
        if self.h.hard(pc) {
            return None;
        }
        match l.map(|l| &l[..]) {
            Some([m]) => Some(*m),
            Some(_) => None,
            // Never run while watched: what is there now is a good guess.
            None => meets(&self.code.ins[pc], &|r| unsafe { *self.regs.add(r as usize) }),
        }
    }
    /// The type of an element read at `pc`.
    fn element(&self, pc: usize) -> T {
        if let Some(Met::Typed(ty)) = self.typed_at(pc) {
            if self.h.seen[pc] & !NUM == 0 {
                return match ty {
                    Ty::F16 | Ty::I64 | Ty::U64 => self.pred(pc),
                    Ty::F32 | Ty::F64 => T::Dbl,
                    Ty::U32 if self.h.seen[pc] & DBL != 0 => T::Dbl,
                    _ => T::Int,
                };
            }
        }
        self.pred(pc)
    }
    /// What an instruction does to the types. This and `ins` go together.
    fn step(&self, pc: usize, st: &mut St) {
        use I::*;
        let t = |r: u16| match st[r as usize].0 {
            T::Mem | T::None => T::Any,
            t => t,
        };
        let i = &self.code.ins[pc];
        let bin = |op, d: u16, a, b| Some((d, self.arith(pc, op, t(a), t(b), st)));
        let imm = |op, d: u16, a| Some((d, self.arith(pc, op, t(a), T::Int, st)));
        let r = match *i {
            LoadK { d, k } => {
                let v = self.code.consts[k as usize];
                Some((
                    d,
                    if v.is_int() {
                        T::Int
                    } else if v.is_double() {
                        T::Dbl
                    } else {
                        T::Any
                    },
                ))
            }
            LoadI { d, .. } => Some((d, T::Int)),
            LoadV { d, v } => Some((d, if v == 2 || v == 3 { T::Bool } else { T::Any })),
            Move { d, s } => Some((d, t(s))),
            LoadFn { d } | NewObj { d } | NewArr { d, .. } | Closure { d, .. } => Some((d, T::Obj)),
            SaveEnv { d } | Typeof { d, .. } | ToStr { d, .. } => Some((d, T::Any)),
            LoadThis { d } if !self.code.strict => Some((d, T::Obj)),
            GetElem { d, .. } => Some((d, self.element(pc))),
            Add { d, a, b } => bin(b'+', d, a, b),
            Sub { d, a, b } => bin(b'-', d, a, b),
            Mul { d, a, b } => bin(b'*', d, a, b),
            Div { d, a, b } => bin(b'/', d, a, b),
            Mod { d, a, b } => bin(b'%', d, a, b),
            Exp { d, a, b } => bin(b'p', d, a, b),
            BAnd { d, a, b } => bin(b'&', d, a, b),
            BOr { d, a, b } => bin(b'|', d, a, b),
            BXor { d, a, b } => bin(b'^', d, a, b),
            Shl { d, a, b } => bin(b'l', d, a, b),
            Shr { d, a, b } => bin(b'r', d, a, b),
            UShr { d, a, b } => bin(b'u', d, a, b),
            AddI { d, a, .. } | Inc { d, a } => imm(b'+', d, a),
            SubI { d, a, .. } | Dec { d, a } => imm(b'-', d, a),
            MulI { d, a, .. } => imm(b'*', d, a),
            AndI { d, a, .. } | OrI { d, a, .. } | BNot { d, a } => imm(b'|', d, a),
            ShlI { d, a, .. } | ShrI { d, a, .. } => imm(b'l', d, a),
            UShrI { d, a, .. } => imm(b'u', d, a),
            Neg { d, a } => Some((
                d,
                match self.mode(pc, t(a), t(a)) {
                    Mode::Int if self.h.seen[pc] == INT && !self.h.hard(pc) => T::Int,
                    Mode::Gen => self.pred(pc),
                    _ => T::Dbl,
                },
            )),
            Plus { d, a } | ToNumeric { d, a } => Some((
                d,
                match self.mode(pc, t(a), t(a)) {
                    Mode::Int => T::Int,
                    Mode::Dbl => T::Dbl,
                    _ => self.pred(pc),
                },
            )),
            ToKey { d, a } => Some((d, if t(a) == T::Int { T::Int } else { T::Any })),
            Eq { d, .. } | Ne { d, .. } | SEq { d, .. } | SNe { d, .. } | Not { d, .. } => Some((d, T::Bool)),
            Lt { d, .. } | Le { d, .. } | Gt { d, .. } | Ge { d, .. } => Some((d, T::Bool)),
            InstanceOf { d, .. } | In { d, .. } => Some((d, T::Any)),
            Call { d, f, .. } | TailCall { d, f, .. } if self.known.contains_key(&pc) => {
                Some((d, self.known_type(pc, self.known[&pc].1, st, f)))
            }
            IterNext { d, it } => {
                (it..it + 3).for_each(|i| st[i as usize] = (T::Mem, false));
                Some((d, T::Any))
            }
            GetIter { it, .. } | IterClose { it, .. } => {
                (it..it + 3).for_each(|i| st[i as usize] = (T::Mem, false));
                None
            }
            ForInNext { d, .. } => Some((d, T::Any)),
            InitFields { .. } => None,
            _ => {
                let (mut us, mut ds) = (vec![], vec![]);
                if misc(i, &mut |r| us.push(r), &mut |r| ds.push(r)) {
                    us.iter().for_each(|r| st[*r as usize].1 = false);
                    ds.iter().for_each(|r| st[*r as usize] = (T::Mem, false));
                    return;
                }
                dest(i).map(|d| (d, self.pred(pc)))
            }
        };
        if let Some((d, t)) = r {
            st[d as usize] = (t, true);
        }
    }

    // ---- values ----
    fn var(&mut self, r: u16, class: usize) -> Variable {
        let b = &mut self.b;
        *self.vars.entry((r, class)).or_insert_with(|| b.declare_var([I32, F64, I64][class]))
    }
    fn put(&mut self, r: u16, t: T, v: V) {
        let x = self.var(r, t.class());
        self.b.def_var(x, v);
    }
    fn set(&mut self, r: u16, t: T, v: V) {
        self.put(r, t, v);
        self.st[r as usize] = (t, true);
    }
    fn t(&self, r: u16) -> T {
        match self.st[r as usize].0 {
            T::Mem | T::None => T::Any,
            t => t,
        }
    }
    fn get(&mut self, r: u16) -> V {
        let t = self.st[r as usize].0;
        if matches!(t, T::Mem | T::None) {
            return self.b.ins().load(I64, reg(), self.r, r as i32 * 8);
        }
        let x = self.var(r, t.class());
        self.b.use_var(x)
    }
    fn c64(&mut self, v: u64) -> V {
        self.b.ins().iconst(I64, v as i64)
    }
    fn wrap(&mut self, t: T, v: V) -> V {
        match t {
            T::Int => {
                let v = self.b.ins().uextend(I64, v);
                let k = self.c64(Value::int(0).0);
                self.b.ins().bor(v, k)
            }
            T::Bool => {
                let v = self.b.ins().uextend(I64, v);
                let k = self.c64(Value::FALSE.0);
                self.b.ins().bor(v, k)
            }
            T::Dbl => self.b.ins().bitcast(I64, MemFlagsData::new(), v),
            _ => v,
        }
    }
    fn boxed(&mut self, r: u16) -> V {
        let v = self.get(r);
        self.wrap(self.t(r), v)
    }
    fn tag(&mut self, v: V, tag: i64) -> V {
        let t = self.b.ins().ushr_imm_u(v, 48);
        self.b.ins().icmp_imm_u(IntCC::Equal, t, tag)
    }
    /// Goes on when `c` holds, else to `no`.
    fn check(&mut self, c: V, no: ir::Block) {
        let ok = self.b.create_block();
        self.b.ins().brif(c, ok, &[], no, &[]);
        self.b.switch_to_block(ok);
    }
    /// Takes a boxed value for one of type `t`, or goes to `no`.
    fn unbox(&mut self, v: V, t: T, no: ir::Block) -> V {
        match t {
            T::Int => {
                let c = self.tag(v, TAG_INT);
                self.check(c, no);
                self.b.ins().ireduce(I32, v)
            }
            T::Bool => {
                let x = self.b.ins().band_imm_s(v, -2);
                let k = self.c64(Value::FALSE.0);
                let c = self.b.ins().icmp(IntCC::Equal, x, k);
                self.check(c, no);
                let v = self.b.ins().ireduce(I32, v);
                self.b.ins().band_imm_s(v, 1)
            }
            T::Obj => {
                let c = self.tag(v, TAG_OBJ);
                self.check(c, no);
                v
            }
            T::Dbl => {
                let (int, other, end) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.append_block_param(end, F64);
                let c = self.tag(v, TAG_INT);
                self.b.ins().brif(c, int, &[], other, &[]);
                self.b.switch_to_block(int);
                let x = self.b.ins().ireduce(I32, v);
                let x = self.b.ins().fcvt_from_sint(F64, x);
                self.b.ins().jump(end, &[BlockArg::Value(x)]);
                self.b.switch_to_block(other);
                let k = self.c64(Value::int(0).0);
                let c = self.b.ins().icmp(IntCC::UnsignedLessThan, v, k);
                self.check(c, no);
                let x = self.b.ins().bitcast(F64, MemFlagsData::new(), v);
                self.b.ins().jump(end, &[BlockArg::Value(x)]);
                self.b.switch_to_block(end);
                self.b.block_params(end)[0]
            }
            _ => v,
        }
    }
    /// The register as an integer. Doubles have to be whole.
    fn int(&mut self, r: u16) -> V {
        let v = self.get(r);
        let no = self.out();
        match self.t(r) {
            T::Int | T::Bool => v,
            T::Dbl => self.whole(v, no),
            _ => self.unbox(v, T::Int, no),
        }
    }
    /// A double as an integer of the same value, or on to `no`.
    fn whole(&mut self, v: V, no: ir::Block) -> V {
        let i = self.b.ins().fcvt_to_sint_sat(I32, v);
        let x = self.b.ins().fcvt_from_sint(F64, i);
        // Comparing bits also tells the two zeros apart.
        let (a, b) = (self.wrap(T::Dbl, x), self.wrap(T::Dbl, v));
        let c = self.b.ins().icmp(IntCC::Equal, a, b);
        self.check(c, no);
        i
    }
    fn dbl(&mut self, r: u16) -> V {
        let v = self.get(r);
        match self.t(r) {
            T::Int => self.b.ins().fcvt_from_sint(F64, v),
            T::Dbl => v,
            _ => {
                let no = self.out();
                self.unbox(v, T::Dbl, no)
            }
        }
    }
    /// ToInt32 of a number.
    fn bits(&mut self, r: u16) -> V {
        if self.t(r) == T::Int {
            return self.get(r);
        }
        if self.t(r) != T::Dbl && self.h.takes[self.pc] == INT {
            return self.int(r);
        }
        let v = self.dbl(r);
        self.wrap32(v)
    }
    fn wrap32(&mut self, v: V) -> V {
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(slow);
        self.b.append_block_param(end, I32);
        let i = self.b.ins().fcvt_to_sint_sat(I64, v);
        // The ends of the range stand for everything outside.
        let k = self.b.ins().iadd_imm_s(i, 1 << 62);
        let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, k, -1);
        let k = self.b.ins().iadd_imm_s(i, -(1 << 62));
        let e = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, k, 0);
        let c = self.b.ins().band(c, e);
        let x = self.b.ins().ireduce(I32, i);
        self.b.ins().brif(c, end, &[BlockArg::Value(x)], slow, &[]);
        self.b.switch_to_block(slow);
        let x = self.rust(to_int as *const () as usize, &[v], &[F64], Some(I32)).unwrap();
        self.b.ins().jump(end, &[BlockArg::Value(x)]);
        self.b.switch_to_block(end);
        self.b.block_params(end)[0]
    }

    // ---- ways out ----
    fn leave(&mut self, how: u64, at: usize, extra: Option<(u16, V)>) -> ir::Block {
        let block = self.b.create_block();
        self.b.set_cold_block(block);
        let code = (self.pc as u64) << 36 | how << 32 | at as u64;
        let live = if how == THROW { self.pc } else { at };
        self.exits.push(Exit { block, code, st: self.st.clone(), live, extra });
        block
    }
    /// Back to the interpreter before this instruction.
    fn out(&mut self) -> ir::Block {
        if let Some(b) = self.out {
            return b;
        }
        let b = self.leave(ON, self.pc, None);
        self.out = Some(b);
        b
    }
    /// An exception is in `vm.made`.
    fn thrown(&mut self) -> ir::Block {
        if let Some(b) = self.thrown {
            return b;
        }
        let b = self.leave(THROW, self.pc + 1, None);
        self.thrown = Some(b);
        b
    }
    fn finish_exits(&mut self) {
        for e in std::mem::take(&mut self.exits) {
            self.b.switch_to_block(e.block);
            self.st = e.st;
            for i in 0..self.st.len() {
                let (t, dirty) = self.st[i];
                if !dirty || matches!(t, T::Mem | T::None) || e.extra.is_some_and(|x| x.0 == i as u16) {
                    continue;
                }
                if self.alive(e.live, i) {
                    self.store(i as u16);
                }
            }
            if let Some((r, v)) = e.extra {
                self.b.ins().store(reg(), v, self.r, r as i32 * 8);
            }
            let x = self.c64(e.code);
            self.b.ins().return_(&[x]);
        }
    }
    fn store(&mut self, r: u16) {
        let v = self.boxed(r);
        self.b.ins().store(reg(), v, self.r, r as i32 * 8);
    }
    /// Puts a register where the interpreter's functions find it.
    fn flush(&mut self, r: u16) {
        if self.st[r as usize].1 {
            self.store(r);
        }
        self.st[r as usize].1 = false;
    }

    // ---- control ----
    /// Jumps to an instruction, giving the registers the types it expects.
    fn go(&mut self, to: usize) {
        let (block, want) = self.blocks[&to].clone();
        for (i, w) in want.iter().enumerate() {
            let have = self.st[i].0;
            if w.0 == have || matches!(w.0, T::None | T::Mem) {
                continue;
            }
            let r = i as u16;
            let v = match (have, w.0) {
                (T::Int, T::Dbl) => {
                    let v = self.get(r);
                    self.b.ins().fcvt_from_sint(F64, v)
                }
                _ => self.boxed(r),
            };
            self.put(r, w.0, v);
        }
        if to <= self.pc && self.begun {
            self.round();
        }
        self.b.ins().jump(block, &[]);
    }
    /// At the end of each round of a loop: collect garbage, stop scripts
    /// that run for too long.
    fn round(&mut self) {
        let n = self.b.use_var(self.tick);
        let n = self.b.ins().iadd_imm_s(n, -1);
        self.b.def_var(self.tick, n);
        let mut c = self.b.ins().icmp_imm_s(IntCC::Equal, n, 0);
        if self.allocs {
            let a = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, heap.allocated) as i32);
            let t = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, heap.threshold) as i32);
            let x = self.b.ins().icmp(IntCC::UnsignedGreaterThan, a, t);
            c = self.b.ins().bor(c, x);
        }
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(slow);
        self.b.ins().brif(c, slow, &[], end, &[]);
        self.b.switch_to_block(slow);
        let x = self.rust(h_round as *const () as usize, &[self.vm], &[I64], Some(I32)).unwrap();
        let n = self.b.ins().iconst(I32, 4096);
        self.b.def_var(self.tick, n);
        let t = self.thrown();
        self.b.ins().brif(x, t, &[], end, &[]);
        self.b.switch_to_block(end);
    }
    /// Goes to `yes` when `c` holds, else to `no`.
    fn branch(&mut self, c: V, yes: usize, no: usize) {
        let (a, b) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(c, a, &[], b, &[]);
        let st = self.st.clone();
        self.b.switch_to_block(a);
        self.go(yes);
        self.st = st;
        self.b.switch_to_block(b);
        self.go(no);
    }

    // ---- calls into the engine ----
    fn rust(&mut self, f: usize, a: &[V], t: &[ir::Type], r: Option<ir::Type>) -> Option<V> {
        let mut s = Signature::new(self.b.func.signature.call_conv);
        s.params = t.iter().map(|t| AbiParam::new(*t)).collect();
        s.returns = r.into_iter().map(AbiParam::new).collect();
        let s = self.b.import_signature(s);
        let f = self.c64(f as u64);
        let c = self.b.ins().call_indirect(s, f, a);
        self.b.inst_results(c).first().copied()
    }
    /// Calls something that may throw, or run other code.
    fn call(&mut self, f: usize, a: &[V]) -> V {
        let pc = self.b.ins().iconst(I32, self.pc as i64 + 1);
        self.b.ins().store(reg(), pc, self.fp, offset_of!(Frame, pc) as i32);
        let v = self.rust(f, a, &vec![I64; a.len()], Some(I64)).unwrap();
        let k = self.c64(Value::EMPTY.0);
        let c = self.b.ins().icmp(IntCC::NotEqual, v, k);
        let t = self.thrown();
        self.check(c, t);
        v
    }
    /// Stores a boxed result as what was seen before.
    fn result(&mut self, d: u16, v: V, t: T) {
        if t == T::Any {
            return self.set(d, t, v);
        }
        let no = self.leave(ON, self.pc + 1, Some((d, v)));
        let x = self.unbox(v, t, no);
        self.set(d, t, x);
    }
    fn code_ptr(&mut self) -> V {
        self.c64(self.code.addr() as u64)
    }
    fn addr(&mut self, v: V) -> V {
        self.b.ins().band_imm_s(v, PTR)
    }

    // ---- instructions ----
    /// Returns true when the block has ended.
    fn ins(&mut self, i: &I) -> R<bool> {
        use I::*;
        match *i {
            Nop => {}
            LoadK { d, k } => {
                let v = self.code.consts[k as usize];
                if v.is_int() {
                    let v = self.b.ins().iconst(I32, v.as_int() as i64);
                    self.set(d, T::Int, v);
                } else if v.is_double() {
                    let v = self.b.ins().f64const(v.as_double());
                    self.set(d, T::Dbl, v);
                } else {
                    let v = self.c64(v.0);
                    self.set(d, T::Any, v);
                }
            }
            LoadI { d, i } => {
                let v = self.b.ins().iconst(I32, i as i64);
                self.set(d, T::Int, v);
            }
            LoadV { d, v } => {
                if v == 2 || v == 3 {
                    let v = self.b.ins().iconst(I32, v as i64 - 2);
                    self.set(d, T::Bool, v);
                } else {
                    let v = self.c64(Value::UNDEF.0 | v as u64);
                    self.set(d, T::Any, v);
                }
            }
            Move { d, s } => {
                let (t, v) = (self.t(s), self.get(s));
                self.set(d, t, v);
            }
            LoadFn { d } => {
                let v = self.b.ins().load(I64, reg(), self.fp, offset_of!(Frame, func) as i32);
                let k = self.c64((TAG_OBJ as u64) << 48);
                let v = self.b.ins().bor(v, k);
                self.set(d, T::Obj, v);
            }
            LoadThis { d } => {
                let v = self.b.ins().load(I64, reg(), self.fp, offset_of!(Frame, this) as i32);
                if self.code.strict {
                    let t = self.pred(self.pc);
                    self.result(d, v, t);
                } else {
                    let no = self.out();
                    let v = self.unbox(v, T::Obj, no);
                    self.set(d, T::Obj, v);
                }
            }
            GetEnv { d, up, i } => {
                let e = self.env(up);
                let p = self.b.ins().load(I64, head(), e, VALS + self.lay.slice);
                let v = self.b.ins().load(I64, data(), p, i as i32 * 8);
                let t = self.pred(self.pc);
                self.result(d, v, t);
            }
            SetEnv { s, up, i } => {
                let e = self.env(up);
                let p = self.b.ins().load(I64, head(), e, VALS + self.lay.slice);
                let v = self.boxed(s);
                self.b.ins().store(data(), v, p, i as i32 * 8);
            }
            PushEnv { n, empty } => {
                let a = self.b.ins().iconst(I64, (n as i64) << 1 | empty as i64);
                let e =
                    self.rust(h_push_env as *const () as usize, &[self.vm, self.fp, a], &[I64; 3], Some(I64)).unwrap();
                self.b.def_var(self.env, e);
            }
            PopEnv { n } => {
                let e = self.env(n);
                self.b.ins().store(reg(), e, self.fp, offset_of!(Frame, env) as i32);
                self.b.def_var(self.env, e);
            }
            CloneEnv => {
                let e =
                    self.rust(h_clone_env as *const () as usize, &[self.vm, self.fp], &[I64; 2], Some(I64)).unwrap();
                self.b.def_var(self.env, e);
            }
            SaveEnv { d } => {
                let e = self.b.use_var(self.env);
                let k = self.c64(0xFFFF << 48);
                let v = self.b.ins().bor(e, k);
                let u = self.c64(Value::UNDEF.0);
                let v = self.b.ins().select(e, v, u);
                self.set(d, T::Any, v);
            }
            CkTdz { s, .. } | CkThis { s } => {
                if self.t(s) == T::Any {
                    let v = self.get(s);
                    let k = self.c64(Value::EMPTY.0);
                    let c = self.b.ins().icmp(IntCC::NotEqual, v, k);
                    let no = self.out();
                    self.check(c, no);
                }
            }
            CkObj { s } => {
                if self.t(s) == T::Any {
                    let c = self.nullish(s);
                    let c = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
                    let no = self.out();
                    self.check(c, no);
                }
            }
            GetGlobal { d, ic, soft } => {
                let c = self.code.ics[ic as usize];
                let t = self.pred(self.pc);
                let a = [self.vm, self.code_ptr(), self.c64((ic as u64) << 1 | soft as u64)];
                let Some(h) = c.holder.filter(|h| h.shape.id == c.shape && !self.h.hard(self.pc)) else {
                    let v = self.call(h_get_global as *const () as usize, &a);
                    self.result(d, v, t);
                    return Ok(false);
                };
                self.keep.push(Value::obj(h));
                let (hit, slow, end) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(slow);
                self.b.append_block_param(end, I64);
                let o = self.c64(h.addr() as u64);
                let id = self.shape(o);
                let e = self.b.ins().icmp_imm_u(IntCC::Equal, id, c.shape as i64);
                self.b.ins().brif(e, hit, &[], slow, &[]);
                self.b.switch_to_block(hit);
                let v = self.slot(o, c.slot as usize);
                let k = self.c64(Value::EMPTY.0);
                let e = self.b.ins().icmp(IntCC::NotEqual, v, k);
                self.b.ins().brif(e, end, &[BlockArg::Value(v)], slow, &[]);
                self.b.switch_to_block(slow);
                let v = self.call(h_get_global as *const () as usize, &a);
                self.b.ins().jump(end, &[BlockArg::Value(v)]);
                self.b.switch_to_block(end);
                let v = self.b.block_params(end)[0];
                self.result(d, v, t);
            }
            SetGlobal { s, ic } => {
                let v = self.boxed(s);
                let c = self.code.ics[ic as usize];
                let a = [self.vm, self.code_ptr(), self.c64(ic as u64), v];
                let (slow, end) = (self.b.create_block(), self.b.create_block());
                if let Some(h) = c.holder.filter(|h| h.shape.id == c.shape && c.epoch == 1) {
                    self.keep.push(Value::obj(h));
                    let (one, hit) = (self.b.create_block(), self.b.create_block());
                    self.b.set_cold_block(slow);
                    let o = self.c64(h.addr() as u64);
                    let id = self.shape(o);
                    let e = self.b.ins().icmp_imm_u(IntCC::Equal, id, c.shape as i64);
                    self.b.ins().brif(e, one, &[], slow, &[]);
                    self.b.switch_to_block(one);
                    let old = self.slot(o, c.slot as usize);
                    let k = self.c64(Value::EMPTY.0);
                    let e = self.b.ins().icmp(IntCC::NotEqual, old, k);
                    self.b.ins().brif(e, hit, &[], slow, &[]);
                    self.b.switch_to_block(hit);
                    let p = self.b.ins().load(I64, head(), o, SLOTS + self.lay.ptr);
                    self.b.ins().store(data(), v, p, c.slot as i32 * 8);
                    self.b.ins().jump(end, &[]);
                } else {
                    self.b.ins().jump(slow, &[]);
                }
                self.b.switch_to_block(slow);
                self.call(h_set_global as *const () as usize, &a);
                self.b.ins().jump(end, &[]);
                self.b.switch_to_block(end);
            }
            GetField { d, o, ic } => self.get_field(d, o, ic),
            SetField { o, v, ic } => self.set_field(o, v, ic),
            GetLen { d, o } => {
                let t = self.pred(self.pc);
                let v = self.boxed(o);
                let (hit, slow, end) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                self.b.append_block_param(end, I64);
                let obj = self.b.create_block();
                let c = self.tag(v, TAG_OBJ);
                self.b.ins().brif(c, obj, &[], slow, &[]);
                self.b.switch_to_block(obj);
                let p = self.addr(v);
                let k = self.b.ins().load(I8, head(), p, CLASS);
                let c = self.b.ins().icmp_imm_u(IntCC::Equal, k, crate::object::Class::Array as i64);
                self.b.ins().brif(c, hit, &[], slow, &[]);
                self.b.switch_to_block(hit);
                let n = self.b.ins().load(I32, head(), p, ALEN);
                let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, n, 0);
                let x = self.wrap(T::Int, n);
                self.b.ins().brif(c, end, &[BlockArg::Value(x)], slow, &[]);
                self.b.switch_to_block(slow);
                let x = self.call(h_len as *const () as usize, &[self.vm, v]);
                self.b.ins().jump(end, &[BlockArg::Value(x)]);
                self.b.switch_to_block(end);
                let v = self.b.block_params(end)[0];
                self.result(d, v, t);
            }
            GetElem { d, o, k } => self.get_elem(d, o, k),
            SetElem { o, k, v } => self.set_elem(o, k, v),
            DefField { o, v, ic } => self.def_field(o, v, ic),
            NewObj { d } => {
                let v = self.rust(h_new_obj as *const () as usize, &[self.vm], &[I64], Some(I64)).unwrap();
                self.set(d, T::Obj, v);
            }
            NewArr { d, n } => {
                let n = self.c64(n as u64);
                let v = self.rust(h_new_arr as *const () as usize, &[self.vm, n], &[I64; 2], Some(I64)).unwrap();
                self.set(d, T::Obj, v);
            }
            ArrPush { a, v } => {
                let (a, v) = (self.boxed(a), self.boxed(v));
                self.rust(h_arr_push as *const () as usize, &[self.vm, a, v], &[I64; 3], None);
            }
            Closure { d, i } => {
                let a = [self.vm, self.fp, self.c64(self.code.children[i as usize].addr() as u64)];
                let v = self.rust(h_closure as *const () as usize, &a, &[I64; 3], Some(I64)).unwrap();
                self.set(d, T::Obj, v);
            }
            Add { d, a, b } => self.binary(b'+', d, a, b),
            Sub { d, a, b } => self.binary(b'-', d, a, b),
            Mul { d, a, b } => self.binary(b'*', d, a, b),
            Div { d, a, b } => self.binary(b'/', d, a, b),
            Mod { d, a, b } => self.binary(b'%', d, a, b),
            Exp { d, a, b } => self.binary(b'p', d, a, b),
            BAnd { d, a, b } => self.binary(b'&', d, a, b),
            BOr { d, a, b } => self.binary(b'|', d, a, b),
            BXor { d, a, b } => self.binary(b'^', d, a, b),
            Shl { d, a, b } => self.binary(b'l', d, a, b),
            Shr { d, a, b } => self.binary(b'r', d, a, b),
            UShr { d, a, b } => self.binary(b'u', d, a, b),
            AddI { d, a, i } => self.imm(b'+', d, a, i as i32),
            SubI { d, a, i } => self.imm(b'-', d, a, i as i32),
            MulI { d, a, i } => self.imm(b'*', d, a, i as i32),
            AndI { d, a, i } => self.imm(b'&', d, a, i as i32),
            OrI { d, a, i } => self.imm(b'|', d, a, i as i32),
            ShlI { d, a, i } => self.imm(b'l', d, a, i as i32),
            ShrI { d, a, i } => self.imm(b'r', d, a, i as i32),
            UShrI { d, a, i } => self.imm(b'u', d, a, i as i32),
            Inc { d, a } | Dec { d, a } if self.mode(self.pc, self.t(a), T::Int) == Mode::Gen => {
                self.unary(if matches!(i, Inc { .. }) { b'i' } else { b'd' }, d, a)
            }
            Inc { d, a } => self.imm(b'+', d, a, 1),
            Dec { d, a } => self.imm(b'-', d, a, 1),
            BNot { d, a } if self.mode(self.pc, self.t(a), T::Int) == Mode::Gen => self.unary(b'~', d, a),
            BNot { d, a } => self.imm(b'^', d, a, -1),
            Neg { d, a } => match self.mode(self.pc, self.t(a), self.t(a)) {
                Mode::Int if self.h.seen[self.pc] == INT && !self.h.hard(self.pc) => {
                    let v = self.int(a);
                    // Neither 0 nor the smallest integer.
                    let x = self.b.ins().band_imm_s(v, i32::MAX as i64);
                    let c = self.b.ins().icmp_imm_s(IntCC::NotEqual, x, 0);
                    let no = self.out();
                    self.check(c, no);
                    let v = self.b.ins().ineg(v);
                    self.set(d, T::Int, v);
                }
                Mode::Gen => self.unary(b'-', d, a),
                _ => {
                    let v = self.dbl(a);
                    let v = self.b.ins().fneg(v);
                    self.set(d, T::Dbl, v);
                }
            },
            Plus { d, a } | ToNumeric { d, a } => match self.mode(self.pc, self.t(a), self.t(a)) {
                Mode::Int => {
                    let v = self.int(a);
                    self.set(d, T::Int, v);
                }
                Mode::Dbl => {
                    let v = self.dbl(a);
                    self.set(d, T::Dbl, v);
                }
                _ => self.unary(if matches!(i, Plus { .. }) { b'+' } else { b'n' }, d, a),
            },
            ToKey { d, a } if self.t(a) == T::Int => {
                let v = self.get(a);
                self.set(d, T::Int, v);
            }
            ToKey { d, a } => {
                let v = self.boxed(a);
                let v = self.ask(b'k', v);
                self.set(d, T::Any, v);
            }
            ToStr { d, a } => {
                let v = self.boxed(a);
                let v = self.ask(b's', v);
                self.set(d, T::Any, v);
            }
            Typeof { d, a } => {
                let v = self.boxed(a);
                let v = self.ask(b't', v);
                self.set(d, T::Any, v);
            }
            InstanceOf { d, a, b } | In { d, a, b } => {
                let (x, y) = (self.boxed(a), self.boxed(b));
                let v = self.ask2(if matches!(i, In { .. }) { b'I' } else { b'O' }, x, y);
                self.set(d, T::Any, v);
            }
            Not { d, a } => {
                let c = self.truthy(a);
                let c = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
                self.set_bool(d, c);
            }
            Eq { d, a, b } | SEq { d, a, b } | Ne { d, a, b } | SNe { d, a, b } => {
                let loose = matches!(i, Eq { .. } | Ne { .. });
                let mut c = self.equal(a, Err(b), loose);
                if matches!(i, Ne { .. } | SNe { .. }) {
                    c = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
                }
                self.set_bool(d, c);
            }
            Lt { d, a, b } => {
                let c = self.less(b'<', a, Err(b));
                self.set_bool(d, c);
            }
            Le { d, a, b } => {
                let c = self.less(b'L', a, Err(b));
                self.set_bool(d, c);
            }
            Gt { d, a, b } => {
                let c = self.less(b'>', a, Err(b));
                self.set_bool(d, c);
            }
            Ge { d, a, b } => {
                let c = self.less(b'G', a, Err(b));
                self.set_bool(d, c);
            }
            J { t } => {
                self.go(t as usize);
                return Ok(true);
            }
            JT { s, .. } | JF { s, .. } => {
                let c = self.truthy(s);
                return self.fork(c, matches!(i, JT { .. }));
            }
            JNullish { s, .. } | JNotNullish { s, .. } => {
                let c = self.nullish(s);
                return self.fork(c, matches!(i, JNullish { .. }));
            }
            JUndef { s, .. } | JNotUndef { s, .. } => {
                let v = self.boxed(s);
                let k = self.c64(Value::UNDEF.0);
                let c = self.b.ins().icmp(IntCC::Equal, v, k);
                return self.fork(c, matches!(i, JUndef { .. }));
            }
            IfLt { a, b, want } => return self.fork_less(b'<', a, Err(b), want),
            IfLe { a, b, want } => return self.fork_less(b'L', a, Err(b), want),
            IfGt { a, b, want } => return self.fork_less(b'>', a, Err(b), want),
            IfGe { a, b, want } => return self.fork_less(b'G', a, Err(b), want),
            IfLtI { a, i, want } => return self.fork_less(b'<', a, Ok(i as i32), want),
            IfLeI { a, i, want } => return self.fork_less(b'L', a, Ok(i as i32), want),
            IfGtI { a, i, want } => return self.fork_less(b'>', a, Ok(i as i32), want),
            IfGeI { a, i, want } => return self.fork_less(b'G', a, Ok(i as i32), want),
            IfSEq { a, b, want } => {
                let c = self.equal(a, Err(b), false);
                return self.fork(c, want);
            }
            IfSEqI { a, i, want } => {
                let c = self.equal(a, Ok(i as i32), false);
                return self.fork(c, want);
            }
            Call { d, f, n } | TailCall { d, f, n } => {
                // A tail call is made like any other, until the calls get
                // deep. From then on the interpreter replaces the frame.
                if let TailCall { .. } = *i {
                    let sp = self.b.ins().get_stack_pointer(I64);
                    let end = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, stack_limit) as i32);
                    let end = self.b.ins().iadd_imm_s(end, 5 << 20);
                    let c = self.b.ins().icmp(IntCC::UnsignedGreaterThan, sp, end);
                    let frames = offset_of!(Vm, frames) as i32 + self.lay.len;
                    let n = self.b.ins().load(I64, head(), self.vm, frames);
                    let few = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, n, 1000);
                    let c = self.b.ins().band(c, few);
                    let no = self.out();
                    self.check(c, no);
                }
                if let Some((o, k)) = self.known.get(&self.pc).copied() {
                    self.known_call(d, f, o, k);
                } else {
                    (f..f + 2 + n).for_each(|r| self.store(r));
                    let v = match self.callee() {
                        Some(o) => self.direct(o, f, n, false),
                        None => {
                            let p = self.b.ins().iadd_imm_s(self.r, f as i64 * 8);
                            let n = self.c64(n as u64);
                            self.call(h_call as *const () as usize, &[self.vm, p, n])
                        }
                    };
                    let t = self.pred(self.pc);
                    self.result(d, v, t);
                }
            }
            New { d, f, n } => {
                self.store(f);
                (f + 2..f + 2 + n).for_each(|r| self.store(r));
                let v = match self.callee() {
                    Some(o) => self.direct(o, f, n, true),
                    None => {
                        let p = self.b.ins().iadd_imm_s(self.r, f as i64 * 8);
                        let n = self.c64(n as u64);
                        self.call(h_new as *const () as usize, &[self.vm, p, n])
                    }
                };
                let t = self.pred(self.pc);
                self.result(d, v, t);
            }
            Ret { s } => {
                let v = self.boxed(s);
                self.ret(v);
                return Ok(true);
            }
            RetUndef => {
                let v = self.c64(Value::UNDEF.0);
                self.ret(v);
                return Ok(true);
            }
            GetIter { it, s, .. } => {
                let v = self.boxed(s);
                let p = self.b.ins().iadd_imm_s(self.r, it as i64 * 8);
                self.call(h_get_iter as *const () as usize, &[self.vm, p, v]);
                (it..it + 3).for_each(|i| self.st[i as usize] = (T::Mem, false));
            }
            IterNext { d, it } => {
                (it..it + 3).for_each(|i| self.flush(i));
                let p = self.b.ins().iadd_imm_s(self.r, it as i64 * 8);
                let v = self.call(h_iter_next as *const () as usize, &[self.vm, p]);
                (it..it + 3).for_each(|i| self.st[i as usize] = (T::Mem, false));
                let k = self.c64(DONE);
                let c = self.b.ins().icmp(IntCC::Equal, v, k);
                let u = self.c64(Value::UNDEF.0);
                let v = self.b.ins().select(c, u, v);
                self.set(d, T::Any, v);
                return self.fork(c, true);
            }
            IterClose { it, silent } => {
                (it..it + 3).for_each(|i| self.flush(i));
                let p = self.b.ins().iadd_imm_s(self.r, it as i64 * 8);
                let s = self.c64(silent as u64);
                self.call(h_iter_close as *const () as usize, &[self.vm, p, s]);
                (it..it + 3).for_each(|i| self.st[i as usize] = (T::Mem, false));
            }
            ForInNext { d, it } => {
                let o = self.boxed(it);
                let v = self.call(h_next_key as *const () as usize, &[self.vm, o]);
                let k = self.c64(DONE);
                let c = self.b.ins().icmp(IntCC::Equal, v, k);
                let u = self.boxed(d);
                let v = self.b.ins().select(c, u, v);
                self.set(d, T::Any, v);
                return self.fork(c, true);
            }
            RetCtor { s, this } => {
                let (v, t) = (self.boxed(s), self.boxed(this));
                let o = self.tag(v, TAG_OBJ);
                let k = self.c64(Value::UNDEF.0);
                let u = self.b.ins().icmp(IntCC::Equal, v, k);
                let k = self.c64(Value::EMPTY.0);
                let e = self.b.ins().icmp(IntCC::NotEqual, t, k);
                let c = self.b.ins().band(u, e);
                let c = self.b.ins().bor(c, o);
                let no = self.out();
                self.check(c, no);
                let v = self.b.ins().select(o, v, t);
                self.b.ins().store(head(), v, self.vm, offset_of!(Vm, made) as i32);
                let x = self.c64(RETURN << 32);
                self.b.ins().return_(&[x]);
                return Ok(true);
            }
            InitFields { this, f } => {
                let v = self.boxed(f);
                let p = self.addr(v);
                let p = self.b.ins().load(I64, head(), p, INNER + self.lay.int);
                let x = self.b.ins().load(I64, head(), p, offset_of!(crate::object::Closure, fields) as i32);
                let c = self.tag(x, TAG_OBJ);
                let (slow, end) = (self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(slow);
                self.b.ins().brif(c, slow, &[], end, &[]);
                self.b.switch_to_block(slow);
                self.store(this);
                self.store(f);
                self.call(h_misc as *const () as usize, &[self.vm, self.fp]);
                self.b.ins().jump(end, &[]);
                self.b.switch_to_block(end);
            }
            _ => {
                let (mut us, mut ds) = (vec![], vec![]);
                if !misc(i, &mut |r| us.push(r), &mut |r| ds.push(r)) {
                    return Err(format!("{i:?}"));
                }
                us.iter().for_each(|r| self.flush(*r));
                self.call(h_misc as *const () as usize, &[self.vm, self.fp]);
                ds.iter().for_each(|r| self.st[*r as usize] = (T::Mem, false));
                if matches!(i, Throw { .. } | ThrowErr { .. }) {
                    let t = self.thrown();
                    self.b.ins().jump(t, &[]);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    fn env(&mut self, up: u16) -> V {
        let mut e = self.b.use_var(self.env);
        for _ in 0..up {
            e = self.b.ins().load(I64, head(), e, PARENT);
        }
        e
    }
    fn set_bool(&mut self, d: u16, c: V) {
        let c = self.b.ins().uextend(I32, c);
        self.set(d, T::Bool, c);
    }
    fn fork(&mut self, c: V, want: bool) -> R<bool> {
        let [on, to] = next(&self.code.m().ins, self.pc);
        let (on, to) = (on.unwrap(), to.unwrap());
        if want {
            self.branch(c, to, on);
        } else {
            self.branch(c, on, to);
        }
        Ok(true)
    }
    fn fork_less(&mut self, op: u8, a: u16, b: Result<i32, u16>, want: bool) -> R<bool> {
        let c = self.less(op, a, b);
        self.fork(c, want)
    }
    fn ret(&mut self, v: V) {
        // Constructors return their object in place of anything else.
        let f = self.b.ins().load(I8, reg(), self.fp, offset_of!(Frame, flags) as i32);
        let c = self.b.ins().band_imm_s(f, 1);
        let this = self.b.ins().load(I64, reg(), self.fp, offset_of!(Frame, this) as i32);
        let o = self.tag(v, TAG_OBJ);
        let x = self.b.ins().select(o, v, this);
        let v = self.b.ins().select(c, x, v);
        self.b.ins().store(head(), v, self.vm, offset_of!(Vm, made) as i32);
        let x = self.c64(RETURN << 32);
        self.b.ins().return_(&[x]);
    }
    fn nullish(&mut self, r: u16) -> V {
        let v = self.boxed(r);
        let v = self.b.ins().band_imm_s(v, -2);
        let k = self.c64(Value::UNDEF.0);
        self.b.ins().icmp(IntCC::Equal, v, k)
    }
    fn truthy(&mut self, r: u16) -> V {
        let v = self.get(r);
        match self.t(r) {
            T::Int | T::Bool => self.b.ins().icmp_imm_s(IntCC::NotEqual, v, 0),
            T::Dbl => {
                let z = self.b.ins().f64const(0.0);
                self.b.ins().fcmp(FloatCC::OrderedNotEqual, v, z)
            }
            _ => {
                let (slow, end) = (self.b.create_block(), self.b.create_block());
                self.b.append_block_param(end, I8);
                let x = self.b.ins().band_imm_s(v, -2);
                let k = self.c64(Value::FALSE.0);
                let c = self.b.ins().icmp(IntCC::Equal, x, k);
                let x = self.b.ins().ireduce(I8, v);
                let x = self.b.ins().band_imm_s(x, 1);
                self.b.ins().brif(c, end, &[BlockArg::Value(x)], slow, &[]);
                self.b.switch_to_block(slow);
                let x = self.rust(h_truthy as *const () as usize, &[v], &[I64], Some(I8)).unwrap();
                self.b.ins().jump(end, &[BlockArg::Value(x)]);
                self.b.switch_to_block(end);
                self.b.block_params(end)[0]
            }
        }
    }
    fn side(&mut self, b: Result<i32, u16>) -> T {
        b.map_or_else(|r| self.t(r), |_| T::Int)
    }
    fn int_of(&mut self, b: Result<i32, u16>) -> V {
        match b {
            Ok(i) => self.b.ins().iconst(I32, i as i64),
            Err(r) => self.int(r),
        }
    }
    fn dbl_of(&mut self, b: Result<i32, u16>) -> V {
        match b {
            Ok(i) => self.b.ins().f64const(i as f64),
            Err(r) => self.dbl(r),
        }
    }
    fn box_of(&mut self, b: Result<i32, u16>) -> V {
        match b {
            Ok(i) => self.c64(Value::int(i).0),
            Err(r) => self.boxed(r),
        }
    }
    fn less(&mut self, op: u8, a: u16, b: Result<i32, u16>) -> V {
        let tb = self.side(b);
        let (i, f) = match op {
            b'<' => (IntCC::SignedLessThan, FloatCC::LessThan),
            b'L' => (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual),
            b'>' => (IntCC::SignedGreaterThan, FloatCC::GreaterThan),
            _ => (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual),
        };
        match self.mode(self.pc, self.t(a), tb) {
            Mode::Int => {
                let (x, y) = (self.int(a), self.int_of(b));
                self.b.ins().icmp(i, x, y)
            }
            Mode::Dbl => {
                let (x, y) = (self.dbl(a), self.dbl_of(b));
                self.b.ins().fcmp(f, x, y)
            }
            Mode::Gen => {
                let (x, y) = (self.boxed(a), self.box_of(b));
                let v = self.ask2(op, x, y);
                let v = self.b.ins().ireduce(I8, v);
                self.b.ins().band_imm_s(v, 1)
            }
        }
    }
    fn equal(&mut self, a: u16, b: Result<i32, u16>, loose: bool) -> V {
        let tb = self.side(b);
        match self.mode(self.pc, self.t(a), tb) {
            Mode::Int => {
                let (x, y) = (self.int(a), self.int_of(b));
                self.b.ins().icmp(IntCC::Equal, x, y)
            }
            Mode::Dbl => {
                let (x, y) = (self.dbl(a), self.dbl_of(b));
                self.b.ins().fcmp(FloatCC::Equal, x, y)
            }
            Mode::Gen => {
                let (x, y) = (self.boxed(a), self.box_of(b));
                if loose {
                    let v = self.ask2(b'=', x, y);
                    let v = self.b.ins().ireduce(I8, v);
                    return self.b.ins().band_imm_s(v, 1);
                }
                self.rust(h_same as *const () as usize, &[x, y], &[I64; 2], Some(I8)).unwrap()
            }
        }
    }
    fn ask(&mut self, op: u8, v: V) -> V {
        let o = self.c64(op as u64);
        self.call(h_unary as *const () as usize, &[self.vm, o, v])
    }
    fn ask2(&mut self, op: u8, a: V, b: V) -> V {
        let o = self.c64(op as u64);
        self.call(h_binary as *const () as usize, &[self.vm, o, a, b])
    }
    fn unary(&mut self, op: u8, d: u16, a: u16) {
        let v = self.boxed(a);
        let v = self.ask(op, v);
        let t = self.pred(self.pc);
        self.result(d, v, t);
    }
    fn binary(&mut self, op: u8, d: u16, a: u16, b: u16) {
        self.op(op, d, a, Err(b));
    }
    fn imm(&mut self, op: u8, d: u16, a: u16, i: i32) {
        self.op(op, d, a, Ok(i));
    }
    fn op(&mut self, op: u8, d: u16, a: u16, b: Result<i32, u16>) {
        let tb = self.side(b);
        let mode = self.mode(self.pc, self.t(a), tb);
        let ty = self.arith(self.pc, op, self.t(a), tb, &self.st);
        let wraps = matches!(op, b'+' | b'-' | b'*') && self.wraps(self.pc, &self.st, 0);
        if mode == Mode::Gen {
            let (x, y) = (self.boxed(a), self.box_of(b));
            let v = self.ask2(op, x, y);
            return self.result(d, v, ty);
        }
        let v = match op {
            b'&' | b'|' | b'^' | b'l' | b'r' | b'u' => {
                let x = self.bits(a);
                let y = match b {
                    Ok(i) => self.b.ins().iconst(I32, i as i64),
                    Err(r) => self.bits(r),
                };
                let b = &mut self.b;
                let v = match op {
                    b'&' => b.ins().band(x, y),
                    b'|' => b.ins().bor(x, y),
                    b'^' => b.ins().bxor(x, y),
                    b'l' => b.ins().ishl(x, y),
                    b'r' => b.ins().sshr(x, y),
                    _ => b.ins().ushr(x, y),
                };
                if op != b'u' {
                    v
                } else if ty == T::Dbl {
                    self.b.ins().fcvt_from_uint(F64, v)
                } else {
                    let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, v, 0);
                    let no = self.out();
                    self.check(c, no);
                    v
                }
            }
            b'+' | b'-' | b'*' if wraps => {
                let (x, y) = (self.int(a), self.int_of(b));
                match op {
                    b'+' => self.b.ins().iadd(x, y),
                    b'-' => self.b.ins().isub(x, y),
                    _ => self.b.ins().imul(x, y),
                }
            }
            b'+' | b'-' if ty == T::Int => {
                let (x, y) = (self.int(a), self.int_of(b));
                let (v, o) =
                    if op == b'+' { self.b.ins().sadd_overflow(x, y) } else { self.b.ins().ssub_overflow(x, y) };
                let c = self.b.ins().icmp_imm_s(IntCC::Equal, o, 0);
                let no = self.out();
                self.check(c, no);
                v
            }
            b'*' if ty == T::Int => {
                let (x, y) = (self.int(a), self.int_of(b));
                let (v, o) = self.b.ins().smul_overflow(x, y);
                let c = self.b.ins().icmp_imm_s(IntCC::Equal, o, 0);
                let no = self.out();
                self.check(c, no);
                // 0 may have to be -0.
                let (z, end) = (self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(z);
                self.b.ins().brif(v, end, &[], z, &[]);
                self.b.switch_to_block(z);
                let s = self.b.ins().bor(x, y);
                let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, s, 0);
                self.b.ins().brif(c, end, &[], no, &[]);
                self.b.switch_to_block(end);
                v
            }
            b'%' if ty == T::Int => {
                let (x, y) = (self.int(a), self.int_of(b));
                let no = self.out();
                let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, x, 0);
                self.check(c, no);
                let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, y, 0);
                self.check(c, no);
                self.b.ins().urem(x, y)
            }
            b'/' if ty == T::Int => {
                let (x, y) = (self.dbl(a), self.dbl_of(b));
                let v = self.b.ins().fdiv(x, y);
                let no = self.out();
                self.whole(v, no)
            }
            _ => {
                let (x, y) = (self.dbl(a), self.dbl_of(b));
                match op {
                    b'+' => self.b.ins().fadd(x, y),
                    b'-' => self.b.ins().fsub(x, y),
                    b'*' => self.b.ins().fmul(x, y),
                    b'/' => self.b.ins().fdiv(x, y),
                    b'%' => self.rust(h_mod as *const () as usize, &[x, y], &[F64; 2], Some(F64)).unwrap(),
                    _ => self.rust(h_pow as *const () as usize, &[x, y], &[F64; 2], Some(F64)).unwrap(),
                }
            }
        };
        self.set(d, ty, v);
    }
    // -- properties --
    fn shape(&mut self, o: V) -> V {
        let s = self.b.ins().load(I64, head(), o, SHAPE);
        self.b.ins().load(I32, head(), s, SHAPE_ID)
    }
    fn slot(&mut self, o: V, i: usize) -> V {
        let p = self.b.ins().load(I64, head(), o, SLOTS + self.lay.ptr);
        self.b.ins().load(I64, data(), p, i as i32 * 8)
    }
    fn shapes(&mut self) -> Vec<Gc<Shape>> {
        let mut l = self.h.met.get(&(self.pc as u32)).cloned().unwrap_or_default();
        if l.is_empty() {
            let regs = self.regs;
            l.extend(meets(&self.code.ins[self.pc], &|r| unsafe { *regs.add(r as usize) }));
        }
        l.iter().filter_map(|m| if let Met::Shape(s) = m { Some(*s) } else { None }).collect()
    }
    fn epoch(&mut self, no: ir::Block) {
        let e = self.b.ins().load(I32, head(), self.vm, offset_of!(Vm, proto_epoch) as i32);
        let c = self.b.ins().icmp_imm_u(IntCC::Equal, e, self.m.proto_epoch as i64);
        self.check(c, no);
    }
    fn get_field(&mut self, d: u16, o: u16, ic: u16) {
        let t = self.pred(self.pc);
        let key = self.code.ic_keys[ic as usize];
        let v = self.boxed(o);
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        self.b.append_block_param(end, I64);
        let places: Vec<(u32, Place)> =
            self.shapes().into_iter().filter_map(|s| Some((s.id, place(self.m, s, key)?))).collect();
        if !places.is_empty() {
            self.b.set_cold_block(slow);
            if self.t(o) != T::Obj {
                let c = self.tag(v, TAG_OBJ);
                self.check(c, slow);
            }
            let p = self.addr(v);
            let id = self.shape(p);
            for (s, at) in places {
                let (hit, miss) = (self.b.create_block(), self.b.create_block());
                let c = self.b.ins().icmp_imm_u(IntCC::Equal, id, s as i64);
                self.b.ins().brif(c, hit, &[], miss, &[]);
                self.b.switch_to_block(hit);
                let x = match at {
                    Place::Own(i) => self.slot(p, i),
                    Place::Of(h, i) => {
                        self.epoch(slow);
                        self.keep.push(Value::obj(h));
                        let h = self.c64(h.addr() as u64);
                        self.slot(h, i)
                    }
                };
                self.b.ins().jump(end, &[BlockArg::Value(x)]);
                self.b.switch_to_block(miss);
            }
        }
        self.b.ins().jump(slow, &[]);
        self.b.switch_to_block(slow);
        let a = [self.vm, self.code_ptr(), self.c64(ic as u64), v];
        let x = self.call(h_get_field as *const () as usize, &a);
        self.b.ins().jump(end, &[BlockArg::Value(x)]);
        self.b.switch_to_block(end);
        let v = self.b.block_params(end)[0];
        self.result(d, v, t);
    }
    fn set_field(&mut self, o: u16, v: u16, ic: u16) {
        let key = self.code.ic_keys[ic as usize];
        let c = self.code.ics[ic as usize];
        let (ov, v) = (self.boxed(o), self.boxed(v));
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        let shapes = if key.is_index() { vec![] } else { self.shapes() };
        if !shapes.is_empty() {
            self.b.set_cold_block(slow);
            if self.t(o) != T::Obj {
                let c = self.tag(ov, TAG_OBJ);
                self.check(c, slow);
            }
            let p = self.addr(ov);
            let id = self.shape(p);
            for s in shapes {
                let grow = (c.shape == s.id && c.epoch == self.m.proto_epoch).then_some(c.next).flatten();
                let own = s.find(key).filter(|x| x.1 & (W | ACC) == W);
                if grow.is_none() && own.is_none() {
                    continue;
                }
                let (hit, miss) = (self.b.create_block(), self.b.create_block());
                let e = self.b.ins().icmp_imm_u(IntCC::Equal, id, s.id as i64);
                self.b.ins().brif(e, hit, &[], miss, &[]);
                self.b.switch_to_block(hit);
                if let Some((i, _)) = own {
                    let q = self.b.ins().load(I64, head(), p, SLOTS + self.lay.ptr);
                    self.b.ins().store(data(), v, q, i as i32 * 8);
                } else if let Some(n) = grow {
                    self.epoch(slow);
                    let f = self.b.ins().load(I16, head(), p, FLAGS);
                    let f = self.b.ins().band_imm_s(f, (F_EXT | F_IS_PROTO | F_EXOTIC | F_LAZY) as i64);
                    let e = self.b.ins().icmp_imm_s(IntCC::Equal, f, F_EXT as i64);
                    self.check(e, slow);
                    self.grow(p, v, n, slow);
                }
                self.b.ins().jump(end, &[]);
                self.b.switch_to_block(miss);
            }
        }
        self.b.ins().jump(slow, &[]);
        self.b.switch_to_block(slow);
        let a = [self.vm, self.code_ptr(), self.c64(ic as u64), ov, v];
        self.call(h_set_field as *const () as usize, &a);
        self.b.ins().jump(end, &[]);
        self.b.switch_to_block(end);
    }
    /// A new property at the end, if there is room.
    fn grow(&mut self, p: V, v: V, n: Gc<Shape>, no: ir::Block) {
        let l = self.b.ins().load(I64, head(), p, SLOTS + self.lay.len);
        let k = self.b.ins().load(I64, head(), p, SLOTS + self.lay.cap);
        let e = self.b.ins().icmp(IntCC::UnsignedLessThan, l, k);
        self.check(e, no);
        let q = self.b.ins().load(I64, head(), p, SLOTS + self.lay.ptr);
        let at = self.b.ins().ishl_imm_u(l, 3);
        let q = self.b.ins().iadd(q, at);
        self.b.ins().store(data(), v, q, 0);
        let l = self.b.ins().iadd_imm_s(l, 1);
        self.b.ins().store(head(), l, p, SLOTS + self.lay.len);
        self.keep.push(Value::cell(n));
        let n = self.c64(n.addr() as u64);
        self.b.ins().store(head(), n, p, SHAPE);
    }
    /// A property of an object literal.
    fn def_field(&mut self, o: u16, v: u16, ic: u16) {
        let c = self.code.ics[ic as usize];
        let (ov, v) = (self.boxed(o), self.boxed(v));
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        if let Some(n) = c.next {
            self.b.set_cold_block(slow);
            let p = self.addr(ov);
            let id = self.shape(p);
            let e = self.b.ins().icmp_imm_u(IntCC::Equal, id, c.shape as i64);
            self.check(e, slow);
            self.grow(p, v, n, slow);
            self.b.ins().jump(end, &[]);
        } else {
            self.b.ins().jump(slow, &[]);
        }
        self.b.switch_to_block(slow);
        let a = [self.vm, self.code_ptr(), self.c64(ic as u64), ov, v];
        self.call(h_def_field as *const () as usize, &a);
        self.b.ins().jump(end, &[]);
        self.b.switch_to_block(end);
    }
    // -- elements --
    /// The index, where one can be expected.
    fn index(&mut self, k: u16) -> Option<V> {
        let ok = match self.t(k) {
            T::Int => true,
            T::Dbl => !self.h.hard(self.pc),
            T::Any => self.h.takes[self.pc] & !NUM == 0 && !self.h.hard(self.pc),
            _ => false,
        };
        if !ok {
            return None;
        }
        Some(match self.t(k) {
            T::Any if self.h.takes[self.pc] & DBL != 0 => {
                let v = self.dbl(k);
                let no = self.out();
                self.whole(v, no)
            }
            _ => self.int(k),
        })
    }
    /// The address of an element of a typed array, or on to `no`.
    fn typed(&mut self, v: V, i: V, ty: Ty, no: ir::Block) -> V {
        let l = self.lay;
        let at = |o: usize| (o) as i32;
        let p = self.addr(v);
        let c = self.b.ins().load(I8, head(), p, CLASS);
        let c = self.b.ins().icmp_imm_u(IntCC::Equal, c, Class::Typed as i64);
        self.check(c, no);
        let t = self.b.ins().load(I64, head(), p, INNER + l.int);
        let y = self.b.ins().load(I8, head(), t, at(offset_of!(Typed, ty)));
        let c = self.b.ins().icmp_imm_u(IntCC::Equal, y, ty as i64);
        self.check(c, no);
        let k = self.b.ins().load(I64, head(), t, at(offset_of!(Typed, len)) + 8 - l.some);
        let c = self.b.ins().icmp_imm_s(IntCC::Equal, k, l.tag);
        self.check(c, no);
        let n = self.b.ins().load(I64, head(), t, at(offset_of!(Typed, len)) + l.some);
        let i = self.b.ins().uextend(I64, i);
        let c = self.b.ins().icmp(IntCC::UnsignedLessThan, i, n);
        self.check(c, no);
        let off = self.b.ins().load(I64, head(), t, at(offset_of!(Typed, off)));
        let buf = self.b.ins().load(I64, head(), t, at(offset_of!(Typed, buf)));
        let buf = self.b.ins().load(I64, head(), buf, INNER + l.int);
        let i = self.b.ins().ishl_imm_u(i, ty.size().trailing_zeros() as i64);
        let i = self.b.ins().iadd(i, off);
        // All of the view has to fit: a buffer that shrank leaves it empty.
        let have = self.b.ins().load(I64, head(), buf, at(offset_of!(Buf, data)) + l.len);
        let e = self.b.ins().ishl_imm_u(n, ty.size().trailing_zeros() as i64);
        let e = self.b.ins().iadd(e, off);
        let c = self.b.ins().icmp(IntCC::UnsignedLessThanOrEqual, e, have);
        self.check(c, no);
        let d = self.b.ins().load(I64, head(), buf, at(offset_of!(Buf, data)) + l.ptr);
        self.b.ins().iadd(d, i)
    }
    /// On to `no` if the buffer of a typed array is immutable.
    fn writable(&mut self, v: V, no: ir::Block) {
        let p = self.addr(v);
        let t = self.b.ins().load(I64, head(), p, INNER + self.lay.int);
        let buf = self.b.ins().load(I64, head(), t, offset_of!(Typed, buf) as i32);
        let buf = self.b.ins().load(I64, head(), buf, INNER + self.lay.int);
        let c = self.b.ins().load(I8, head(), buf, offset_of!(Buf, fixed) as i32);
        let c = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
        self.check(c, no);
    }
    fn get_elem(&mut self, d: u16, o: u16, k: u16) {
        let want = self.element(self.pc);
        let met = self.typed_at(self.pc);
        let v = self.boxed(o);
        let i = if matches!(met, Some(Met::Array | Met::Typed(_))) { self.index(k) } else { None };
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        // Numbers from typed arrays never have to be boxed.
        let typed = match met {
            Some(Met::Typed(t)) if !matches!(t, Ty::F16 | Ty::I64 | Ty::U64) && want.num() => Some(t),
            _ => None,
        };
        let flat = typed.is_some();
        self.b.append_block_param(end, if flat { [I32, F64, I64][want.class()] } else { I64 });
        if let Some(i) = i {
            self.b.set_cold_block(slow);
            if self.t(o) != T::Obj {
                let c = self.tag(v, TAG_OBJ);
                self.check(c, slow);
            }
            if let Some(ty) = typed {
                let p = self.typed(v, i, ty, slow);
                let b = &mut self.b;
                let x = match ty {
                    Ty::I8 => b.ins().sload8(I32, data(), p, 0),
                    Ty::U8 | Ty::U8C => b.ins().uload8(I32, data(), p, 0),
                    Ty::I16 => b.ins().sload16(I32, data(), p, 0),
                    Ty::U16 => b.ins().uload16(I32, data(), p, 0),
                    Ty::I32 | Ty::U32 => b.ins().load(I32, data(), p, 0),
                    Ty::F32 => {
                        let x = b.ins().load(F32, data(), p, 0);
                        b.ins().fpromote(F64, x)
                    }
                    _ => b.ins().load(F64, data(), p, 0),
                };
                let x = match ty {
                    Ty::U32 if want == T::Dbl => self.b.ins().fcvt_from_uint(F64, x),
                    Ty::U32 => {
                        let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, x, 0);
                        let no = self.out();
                        self.check(c, no);
                        x
                    }
                    Ty::F32 | Ty::F64 => {
                        // Any bits may be there, but boxes want one kind of NaN.
                        let nan = self.b.ins().f64const(f64::NAN);
                        let c = self.b.ins().fcmp(FloatCC::Equal, x, x);
                        self.b.ins().select(c, x, nan)
                    }
                    _ if want == T::Dbl => self.b.ins().fcvt_from_sint(F64, x),
                    _ => x,
                };
                self.b.ins().jump(end, &[BlockArg::Value(x)]);
            } else {
                let p = self.addr(v);
                let n = self.b.ins().load(I64, head(), p, ELEMENTS + self.lay.len);
                let i = self.b.ins().uextend(I64, i);
                let c = self.b.ins().icmp(IntCC::UnsignedLessThan, i, n);
                self.check(c, slow);
                let e = self.b.ins().load(I64, head(), p, ELEMENTS + self.lay.ptr);
                let i = self.b.ins().ishl_imm_u(i, 3);
                let e = self.b.ins().iadd(e, i);
                let x = self.b.ins().load(I64, data(), e, 0);
                let k = self.c64(Value::EMPTY.0);
                let c = self.b.ins().icmp(IntCC::NotEqual, x, k);
                self.b.ins().brif(c, end, &[BlockArg::Value(x)], slow, &[]);
            }
        } else {
            self.b.ins().jump(slow, &[]);
        }
        self.b.switch_to_block(slow);
        let kv = self.boxed(k);
        let x = self.call(h_get_elem as *const () as usize, &[self.vm, v, kv]);
        if flat {
            let no = self.leave(ON, self.pc + 1, Some((d, x)));
            let x = self.unbox(x, want, no);
            self.b.ins().jump(end, &[BlockArg::Value(x)]);
            self.b.switch_to_block(end);
            let v = self.b.block_params(end)[0];
            self.set(d, want, v);
        } else {
            self.b.ins().jump(end, &[BlockArg::Value(x)]);
            self.b.switch_to_block(end);
            let v = self.b.block_params(end)[0];
            self.result(d, v, want);
        }
    }
    fn set_elem(&mut self, o: u16, k: u16, v: u16) {
        let met = self.typed_at(self.pc);
        let ov = self.boxed(o);
        let t = self.t(v);
        let fits = match met {
            Some(Met::Typed(ty)) => match ty {
                Ty::F16 | Ty::I64 | Ty::U64 => false,
                Ty::U8C => t == T::Int || t == T::Any && !self.h.hard(self.pc),
                _ => t.num() || t == T::Any && !self.h.hard(self.pc),
            },
            Some(Met::Array) => true,
            _ => false,
        };
        let i = if fits { self.index(k) } else { None };
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        if let Some(i) = i {
            // Before anything is written: the value may be of the wrong kind.
            let x = match met {
                Some(Met::Typed(Ty::F32)) => {
                    let x = self.dbl(v);
                    self.b.ins().fdemote(F32, x)
                }
                Some(Met::Typed(Ty::F64)) => self.dbl(v),
                Some(Met::Typed(Ty::U8C)) => self.int(v),
                Some(Met::Typed(_)) if t == T::Int => self.get(v),
                Some(Met::Typed(_)) => {
                    let x = self.dbl(v);
                    self.wrap32(x)
                }
                _ => self.boxed(v),
            };
            self.b.set_cold_block(slow);
            if self.t(o) != T::Obj {
                let c = self.tag(ov, TAG_OBJ);
                self.check(c, slow);
            }
            if let Some(Met::Typed(ty)) = met {
                let p = self.typed(ov, i, ty, slow);
                self.writable(ov, slow);
                match ty {
                    Ty::U8C => {
                        let (a, z) = (self.b.ins().iconst(I32, 0), self.b.ins().iconst(I32, 255));
                        let x = self.b.ins().smax(x, a);
                        let x = self.b.ins().smin(x, z);
                        self.b.ins().istore8(data(), x, p, 0);
                    }
                    Ty::I8 | Ty::U8 => {
                        self.b.ins().istore8(data(), x, p, 0);
                    }
                    Ty::I16 | Ty::U16 => {
                        self.b.ins().istore16(data(), x, p, 0);
                    }
                    _ => {
                        self.b.ins().store(data(), x, p, 0);
                    }
                }
            } else {
                let p = self.addr(ov);
                let n = self.b.ins().load(I64, head(), p, ELEMENTS + self.lay.len);
                let i = self.b.ins().uextend(I64, i);
                let c = self.b.ins().icmp(IntCC::UnsignedLessThan, i, n);
                self.check(c, slow);
                let f = self.b.ins().load(I16, head(), p, FLAGS);
                let f = self.b.ins().band_imm_s(f, (F_FROZEN_EL | F_EXOTIC) as i64);
                let c = self.b.ins().icmp_imm_s(IntCC::Equal, f, 0);
                self.check(c, slow);
                let e = self.b.ins().load(I64, head(), p, ELEMENTS + self.lay.ptr);
                let i = self.b.ins().ishl_imm_u(i, 3);
                let e = self.b.ins().iadd(e, i);
                let old = self.b.ins().load(I64, data(), e, 0);
                let k = self.c64(Value::EMPTY.0);
                let c = self.b.ins().icmp(IntCC::NotEqual, old, k);
                self.check(c, slow);
                self.b.ins().store(data(), x, e, 0);
            }
            self.b.ins().jump(end, &[]);
        } else {
            self.b.ins().jump(slow, &[]);
        }
        self.b.switch_to_block(slow);
        let (kv, x) = (self.boxed(k), self.boxed(v));
        let s = self.c64(self.code.strict as u64);
        self.call(h_set_elem as *const () as usize, &[self.vm, ov, kv, x, s]);
        self.b.ins().jump(end, &[]);
        self.b.switch_to_block(end);
    }
    /// The only function called here so far, if it is worth a direct call.
    fn callee(&self) -> Option<Obj> {
        let new = matches!(self.code.ins[self.pc], I::New { .. });
        let Some(Met::Fn(o)) = self.typed_at(self.pc) else { return None };
        let c = o.closure()?.code;
        let plain = !c.uses_args && c.nregs < 40 && !c.is_gen && !c.is_async;
        let derived = c.kind == FnKind::DerivedCtor;
        (plain && o.alen == self.m.realm && if new { o.is_ctor() && !derived } else { !o.has(F_CLASS_CTOR) })
            .then_some(o)
    }
    /// A call of compiled code by compiled code, with everything that
    /// `Vm::call_at` does. Arguments are in place.
    fn direct(&mut self, o: Obj, f: u16, n: u16, new: bool) -> V {
        let c = o.closure().unwrap().code;
        self.keep.push(Value::obj(o));
        let l = self.lay;
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        self.b.append_block_param(end, I64);
        self.b.set_cold_block(slow);
        let pc = self.b.ins().iconst(I32, self.pc as i64 + 1);
        self.b.ins().store(reg(), pc, self.fp, offset_of!(Frame, pc) as i32);
        // The same function, or another closure of the same code.
        let v = self.boxed(f);
        let e = self.tag(v, TAG_OBJ);
        self.check(e, slow);
        let p = self.addr(v);
        let k = self.b.ins().load(I32, head(), p, ALEN);
        let e = self.b.ins().icmp_imm_u(IntCC::Equal, k, o.alen as i64);
        self.check(e, slow);
        let kind = unsafe { *(&o.int as *const Internal as *const u8) };
        let k = self.b.ins().load(I8, head(), p, INNER);
        let e = self.b.ins().icmp_imm_u(IntCC::Equal, k, kind as i64);
        self.check(e, slow);
        let q = self.b.ins().load(I64, head(), p, INNER + l.int);
        let k = self.b.ins().load(I64, head(), q, offset_of!(Closure, code) as i32);
        let callee = self.c64(c.addr() as u64);
        let e = self.b.ins().icmp(IntCC::Equal, k, callee);
        self.check(e, slow);
        let start =
            self.b.ins().load(I64, head(), callee, (offset_of!(GcBox<Code>, v) + offset_of!(Code, start)) as i32);
        self.check(start, slow);
        let a = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, heap.allocated) as i32);
        let t = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, heap.threshold) as i32);
        let e = self.b.ins().icmp(IntCC::UnsignedLessThanOrEqual, a, t);
        self.check(e, slow);
        let sp = self.b.ins().get_stack_pointer(I64);
        let t = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, stack_limit) as i32);
        let e = self.b.ins().icmp(IntCC::UnsignedGreaterThan, sp, t);
        self.check(e, slow);
        let frames = offset_of!(Vm, frames) as i32 + l.len;
        let depth = self.b.ins().load(I64, head(), self.vm, frames);
        let e = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, depth, crate::interp::MAX_FRAMES as i64 - 2);
        self.check(e, slow);
        let nr = c.nregs as i64;
        let base = self.b.ins().load(I32, reg(), self.fp, offset_of!(Frame, base) as i32);
        let at = self.b.ins().iadd_imm_s(base, f as i64 + 2);
        let e = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, at, crate::STACK_VALUES as i64 - nr - 64);
        self.check(e, slow);
        let (this, nt, flags) = if new {
            let t = self.new_this(o, v);
            (t, v, crate::interp::ENTRY | crate::interp::CONS)
        } else {
            (self.boxed(f + 1), self.c64(Value::UNDEF.0), crate::interp::ENTRY)
        };
        let args = self.b.ins().iadd_imm_s(self.r, (f as i64 + 2) * 8);
        let u = self.c64(Value::UNDEF.0);
        for i in n.min(c.nparams)..c.nregs {
            self.b.ins().store(reg(), u, args, i as i32 * 8);
        }
        // The next frame.
        let nf = self.b.ins().iadd_imm_s(self.fp, size_of::<Frame>() as i64);
        let zero = self.c64(0);
        let env = self.b.ins().load(I64, head(), q, offset_of!(Closure, env) as i32);
        let empty: Vec<Value> = Vec::new();
        let w = words(&empty);
        let mut put = |v: V, at: usize| {
            self.b.ins().store(reg(), v, nf, at as i32);
        };
        put(callee, offset_of!(Frame, code));
        put(env, offset_of!(Frame, env));
        put(p, offset_of!(Frame, func));
        put(this, offset_of!(Frame, this));
        put(nt, offset_of!(Frame, nt));
        put(zero, offset_of!(Frame, gen));
        put(at, offset_of!(Frame, base));
        for (i, x) in w.iter().enumerate() {
            let x = self.c64(*x as u64);
            self.b.ins().store(reg(), x, nf, (offset_of!(Frame, args) + i * 8) as i32);
        }
        let z = self.b.ins().iconst(I32, 0);
        self.b.ins().store(reg(), z, nf, offset_of!(Frame, pc) as i32);
        let z = self.b.ins().iconst(I16, 0);
        self.b.ins().store(reg(), z, nf, offset_of!(Frame, ret) as i32);
        let z = self.b.ins().iconst(I8, flags as i64);
        self.b.ins().store(reg(), z, nf, offset_of!(Frame, flags) as i32);
        let x = self.b.ins().iadd_imm_s(depth, 1);
        self.b.ins().store(head(), x, self.vm, frames);
        let top = self.b.ins().uextend(I64, at);
        let top = self.b.ins().iadd_imm_s(top, nr);
        self.b.ins().store(head(), top, self.vm, offset_of!(Vm, sp) as i32);
        let mut s = Signature::new(self.b.func.signature.call_conv);
        s.params = vec![AbiParam::new(I64); 3];
        s.returns = vec![AbiParam::new(I64)];
        let s = self.b.import_signature(s);
        let i = self.b.ins().call_indirect(s, start, &[self.vm, args, nf]);
        let how = self.b.inst_results(i)[0];
        let e = self.b.ins().icmp_imm_u(IntCC::Equal, how, (RETURN << 32) as i64);
        let (good, bad) = (self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(bad);
        self.b.ins().brif(e, good, &[], bad, &[]);
        self.b.switch_to_block(bad);
        let x = self.call(h_finish as *const () as usize, &[self.vm, how]);
        self.b.ins().jump(end, &[BlockArg::Value(x)]);
        self.b.switch_to_block(slow);
        let n = self.c64(n as u64);
        let p = self.b.ins().iadd_imm_s(self.r, f as i64 * 8);
        let x =
            self.call(if new { h_new as *const () as usize } else { h_call as *const () as usize }, &[self.vm, p, n]);
        self.b.ins().jump(end, &[BlockArg::Value(x)]);
        self.b.switch_to_block(good);
        self.b.ins().store(head(), depth, self.vm, frames);
        let top = self.b.ins().uextend(I64, base);
        let top = self.b.ins().iadd_imm_s(top, self.code.nregs as i64);
        self.b.ins().store(head(), top, self.vm, offset_of!(Vm, sp) as i32);
        let x = self.b.ins().load(I64, head(), self.vm, offset_of!(Vm, made) as i32);
        self.b.ins().jump(end, &[BlockArg::Value(x)]);
        self.b.switch_to_block(end);
        self.b.block_params(end)[0]
    }
    /// The object a constructor works on.
    fn new_this(&mut self, o: Obj, f: V) -> V {
        let (slow, end) = (self.b.create_block(), self.b.create_block());
        self.b.append_block_param(end, I64);
        let k = crate::string::a::prototype;
        let at = o.shape.find(k).filter(|x| x.1 & ACC == 0 && !o.has(F_EXOTIC | F_LAZY));
        if let Some((i, Some(p))) = at.map(|(i, _)| (i, o.slots[i].to_obj())) {
            self.b.set_cold_block(slow);
            // The same function with the same prototype: the shape is known.
            let k = self.c64(Value::obj(o).0);
            let e = self.b.ins().icmp(IntCC::Equal, f, k);
            self.check(e, slow);
            let a = self.addr(f);
            let id = self.shape(a);
            let e = self.b.ins().icmp_imm_u(IntCC::Equal, id, o.shape.id as i64);
            self.check(e, slow);
            let x = self.slot(a, i);
            let k = self.c64(Value::obj(p).0);
            let e = self.b.ins().icmp(IntCC::Equal, x, k);
            self.check(e, slow);
            let s = self.m.root_shape(Some(p));
            self.keep.push(Value::cell(s));
            let a = [self.vm, self.c64(s.addr() as u64), self.c64(o.closure().unwrap().code.addr() as u64)];
            let x = self.rust(h_new_this as *const () as usize, &a, &[I64; 3], Some(I64)).unwrap();
            self.b.ins().jump(end, &[BlockArg::Value(x)]);
        } else {
            self.b.ins().jump(slow, &[]);
        }
        self.b.switch_to_block(slow);
        let x = self.call(h_make_this as *const () as usize, &[self.vm, f]);
        self.b.ins().jump(end, &[BlockArg::Value(x)]);
        self.b.switch_to_block(end);
        self.b.block_params(end)[0]
    }
    fn known_call(&mut self, d: u16, f: u16, o: Obj, k: Known) {
        self.keep.push(Value::obj(o));
        let no = self.out();
        let v = self.boxed(f);
        let c = self.c64(Value::obj(o).0);
        let c = self.b.ins().icmp(IntCC::Equal, v, c);
        self.check(c, no);
        let st = std::mem::take(&mut self.st);
        let t = self.known_type(self.pc, k, &st, f);
        self.st = st;
        let v = match k {
            Known::Floor | Known::Ceil | Known::Trunc => {
                if self.t(f + 2) == T::Int && t == T::Int {
                    self.get(f + 2)
                } else {
                    let x = self.dbl(f + 2);
                    let x = match k {
                        Known::Floor => self.b.ins().floor(x),
                        Known::Ceil => self.b.ins().ceil(x),
                        _ => self.b.ins().trunc(x),
                    };
                    if t == T::Int {
                        self.whole(x, no)
                    } else {
                        x
                    }
                }
            }
            Known::Sqrt => {
                let x = self.dbl(f + 2);
                self.b.ins().sqrt(x)
            }
            Known::Abs if t == T::Int => {
                let x = self.get(f + 2);
                let c = self.b.ins().icmp_imm_s(IntCC::NotEqual, x, i32::MIN as i64);
                self.check(c, no);
                self.b.ins().iabs(x)
            }
            Known::Abs => {
                let x = self.dbl(f + 2);
                self.b.ins().fabs(x)
            }
            Known::Min | Known::Max if t == T::Int => {
                let (x, y) = (self.get(f + 2), self.get(f + 3));
                if matches!(k, Known::Min) {
                    self.b.ins().smin(x, y)
                } else {
                    self.b.ins().smax(x, y)
                }
            }
            Known::Min | Known::Max => {
                let (x, y) = (self.dbl(f + 2), self.dbl(f + 3));
                if matches!(k, Known::Min) {
                    self.b.ins().fmin(x, y)
                } else {
                    self.b.ins().fmax(x, y)
                }
            }
            Known::Imul => {
                let x = if self.t(f + 2) == T::Int {
                    self.get(f + 2)
                } else {
                    let x = self.dbl(f + 2);
                    self.wrap32(x)
                };
                let y = if self.t(f + 3) == T::Int {
                    self.get(f + 3)
                } else {
                    let y = self.dbl(f + 3);
                    self.wrap32(y)
                };
                self.b.ins().imul(x, y)
            }
            Known::F1(p) => {
                let x = self.dbl(f + 2);
                self.rust(p as *const () as usize, &[x], &[F64], Some(F64)).unwrap()
            }
            Known::Code => {
                let (s, i) = (self.boxed(f + 1), self.int(f + 2));
                self.rust(h_char as *const () as usize, &[s, i], &[I64, I32], Some(I32)).unwrap()
            }
            Known::Push => {
                let (a, x) = (self.boxed(f + 1), self.boxed(f + 2));
                self.rust(h_push as *const () as usize, &[self.vm, a, x], &[I64; 3], Some(I32)).unwrap()
            }
        };
        if matches!(k, Known::Code | Known::Push) {
            // -1 for what has to be done the long way.
            let c = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, v, 0);
            self.check(c, no);
        }
        self.set(d, t, v);
    }
}

// ---- what compiled code calls ----
type A = u64;
/// Turns a result into a value; exceptions go to `vm.made`.
fn done(vm: &mut Vm, r: Result<Value, Value>) -> A {
    match r {
        Ok(v) => v.0,
        Err(e) => {
            vm.made = e;
            Value::EMPTY.0
        }
    }
}
fn unit(vm: &mut Vm, r: Result<(), Value>) -> A {
    done(vm, r.map(|_| Value::UNDEF))
}
extern "C" fn to_int(x: f64) -> i32 {
    crate::value::to_int32(x)
}
extern "C" fn h_mod(x: f64, y: f64) -> f64 {
    if y.is_infinite() && x.is_finite() {
        return x;
    }
    let r = x % y;
    if r == 0.0 && x.is_sign_negative() {
        -0.0
    } else {
        r
    }
}
extern "C" fn h_pow(x: f64, y: f64) -> f64 {
    crate::builtins::math::pow(x, y)
}
extern "C" fn h_truthy(v: Value) -> u8 {
    v.truthy() as u8
}
extern "C" fn h_same(a: Value, b: Value) -> u8 {
    Vm::strict_eq(a, b) as u8
}
extern "C" fn h_char(s: Value, i: i32) -> i32 {
    if s.is_str() && i >= 0 && (i as usize) < s.as_str().len() {
        return s.as_str().at(i as usize) as i32;
    }
    -1
}
extern "C" fn h_push(vm: &mut Vm, a: Value, v: Value) -> i32 {
    let Some(mut o) = a.to_obj() else { return -1 };
    let sparse = |p: P| vm.protos[p as usize].has(F_SPARSE);
    if !crate::builtins::array::dense(o)
        || o.has(F_IS_PROTO)
        || sparse(P::Array)
        || sparse(P::Object)
        || o.alen > 1 << 30
    {
        return -1;
    }
    let c = o.elements.capacity();
    o.elements.push(v);
    vm.heap.allocated += (o.elements.capacity() - c) * 8;
    o.alen += 1;
    o.alen as i32
}
extern "C" fn h_round(vm: &mut Vm) -> u32 {
    let _ = vm.safepoint();
    if vm.deadline.is_some_and(|d| std::time::Instant::now() > d) {
        vm.deadline = None;
        let r = vm.range_err("Script execution timed out");
        done(vm, r);
        return 1;
    }
    0
}
unsafe extern "C" fn h_push_env(vm: &mut Vm, f: *mut Frame, a: u64) -> Gc<Env> {
    let v = if a & 1 == 1 { Value::EMPTY } else { Value::UNDEF };
    let e = vm.heap.alloc(Env { parent: (*f).env, vals: vec![v; (a >> 1) as usize].into() });
    (*f).env = Some(e);
    e
}
unsafe extern "C" fn h_clone_env(vm: &mut Vm, f: *mut Frame) -> Gc<Env> {
    let e = (*f).env.unwrap();
    let e = vm.heap.alloc(Env { parent: e.parent, vals: e.vals.clone() });
    (*f).env = Some(e);
    e
}
fn ic(code: Gc<Code>, i: u64) -> *mut Ic {
    &mut code.m().ics[i as usize]
}
extern "C" fn h_get_global(vm: &mut Vm, code: Gc<Code>, i: u64) -> A {
    let r = vm.global_lookup(code.ic_keys[(i >> 1) as usize], i & 1 == 1, ic(code, i >> 1));
    done(vm, r)
}
extern "C" fn h_set_global(vm: &mut Vm, code: Gc<Code>, i: u64, v: Value) -> A {
    let r = vm.set_global(code, i as usize, v);
    unit(vm, r)
}
extern "C" fn h_get_field(vm: &mut Vm, code: Gc<Code>, i: u64, v: Value) -> A {
    let c = unsafe { &*ic(code, i) };
    if let Some(o) = v.to_obj() {
        if o.shape.id == c.shape {
            match c.holder {
                None => return o.slots[c.slot as usize].0,
                Some(h) if c.epoch == vm.proto_epoch => return h.slots[c.slot as usize].0,
                _ => {}
            }
        }
    } else if let (Some(s), true) = (c.next, v.is_str() || v.is_num()) {
        if c.epoch == vm.proto_epoch && vm.prim_proto(v).0.shape == s {
            return c.holder.unwrap().slots[c.slot as usize].0;
        }
    }
    let r = vm.get_field_slow(v, code.ic_keys[i as usize], ic(code, i));
    done(vm, r)
}
extern "C" fn h_set_field(vm: &mut Vm, code: Gc<Code>, i: u64, t: Value, v: Value) -> A {
    let c = unsafe { &*ic(code, i) };
    if let Some(o) = t.to_obj().filter(|o| o.shape.id == c.shape) {
        let m = o.m();
        match c.next {
            None => {
                m.slots[c.slot as usize] = v;
                return Value::UNDEF.0;
            }
            Some(n) if c.epoch == vm.proto_epoch && o.flags & (F_EXT | F_IS_PROTO | F_EXOTIC | F_LAZY) == F_EXT => {
                if m.slots.len() == m.slots.capacity() {
                    let add = m.slots.capacity().max(2);
                    m.slots.reserve_exact(add);
                    vm.heap.allocated += add * 8;
                }
                m.slots.push(v);
                m.shape = n;
                // Constructors make room for as much the next time.
                let f = vm.frames.last().unwrap();
                if f.flags & crate::interp::CONS != 0 && f.this == t && m.slots.len() < 32 {
                    let c = f.code.m();
                    c.room = c.room.max(m.slots.len() as u8);
                }
                return Value::UNDEF.0;
            }
            _ => {}
        }
    }
    let r = vm.set_field_slow(t, code.ic_keys[i as usize], v, code.strict, ic(code, i));
    unit(vm, r)
}
extern "C" fn h_def_field(vm: &mut Vm, code: Gc<Code>, i: u64, o: Value, v: Value) -> A {
    let (c, o) = (unsafe { &*ic(code, i) }, o.as_obj());
    if let (true, Some(n)) = (o.shape.id == c.shape, c.next) {
        let m = o.m();
        if m.slots.capacity() == 0 {
            m.slots.reserve_exact(4);
            vm.heap.allocated += 32;
        }
        m.slots.push(v);
        m.shape = n;
        return Value::UNDEF.0;
    }
    let r = vm.def_field(code, i as usize, o, v);
    unit(vm, r)
}
extern "C" fn h_len(vm: &mut Vm, v: Value) -> A {
    if v.is_str() {
        return Value::int(v.as_str().len() as i32).0;
    }
    let r = vm.get_v(v, crate::string::a::length);
    done(vm, r)
}
extern "C" fn h_get_elem(vm: &mut Vm, o: Value, k: Value) -> A {
    if let (Some(x), true) = (o.to_obj(), k.is_int()) {
        if let Some(v) = x.elements.get(k.as_int() as u32 as usize).filter(|v| !v.is_empty()) {
            return v.0;
        }
    }
    let r = vm.get_elem_slow(o, k);
    done(vm, r)
}
extern "C" fn h_set_elem(vm: &mut Vm, o: Value, k: Value, v: Value, strict: u64) -> A {
    if let (Some(x), true) = (o.to_obj(), k.is_int()) {
        if !x.has(F_FROZEN_EL | F_EXOTIC) {
            if let Some(p) = x.m().elements.get_mut(k.as_int() as u32 as usize).filter(|v| !v.is_empty()) {
                *p = v;
                return Value::UNDEF.0;
            }
        }
    }
    let r = vm.set_elem_slow(o, k, v, strict != 0);
    unit(vm, r)
}
extern "C" fn h_new_obj(vm: &mut Vm) -> A {
    Value::obj(vm.new_object()).0
}
extern "C" fn h_new_arr(vm: &mut Vm, n: u64) -> A {
    Value::obj(vm.new_array(Vec::with_capacity(n.min(4096) as usize))).0
}
extern "C" fn h_arr_push(vm: &mut Vm, a: Value, v: Value) {
    let mut o = a.as_obj();
    let c = o.elements.capacity();
    o.elements.push(v);
    o.alen += 1;
    vm.heap.allocated += (o.elements.capacity() - c) * 8;
}
unsafe extern "C" fn h_closure(vm: &mut Vm, f: *mut Frame, c: Gc<Code>) -> A {
    Value::obj(vm.closure_from(c, (*f).env)).0
}
extern "C" fn h_unary(vm: &mut Vm, op: u64, v: Value) -> A {
    let r = vm.unary(op as u8, v);
    done(vm, r)
}
extern "C" fn h_binary(vm: &mut Vm, op: u64, a: Value, b: Value) -> A {
    let r = vm.binary(op as u8, a, b);
    done(vm, r)
}
unsafe extern "C" fn h_call(vm: &mut Vm, at: *mut Value, n: u64) -> A {
    let r = vm.call_at(at, n as usize);
    done(vm, r)
}
unsafe extern "C" fn h_new(vm: &mut Vm, at: *mut Value, n: u64) -> A {
    let r = vm.new_at(at, n as usize);
    done(vm, r)
}
unsafe extern "C" fn h_get_iter(vm: &mut Vm, it: *mut Value, v: Value) -> A {
    let r = vm.open_iter(it, v);
    unit(vm, r)
}
unsafe extern "C" fn h_iter_next(vm: &mut Vm, it: *mut Value) -> A {
    let r = vm.step_iter(it);
    done(vm, r.map(|v| v.unwrap_or(Value(DONE))))
}
unsafe extern "C" fn h_iter_close(vm: &mut Vm, it: *mut Value, silent: u64) -> A {
    let r = vm.shut_iter(it, silent != 0);
    unit(vm, r)
}
unsafe extern "C" fn h_misc(vm: &mut Vm, f: *mut Frame) -> A {
    let (code, r) = ((*f).code, vm.stack_mut().as_mut_ptr().add((*f).base as usize));
    let r = vm.misc(code.ins[(*f).pc as usize - 1], r, f);
    unit(vm, r)
}
extern "C" fn h_next_key(vm: &mut Vm, o: Value) -> A {
    let r = vm.next_key(o.as_obj());
    done(vm, r.map(|v| v.unwrap_or(Value(DONE))))
}
extern "C" fn h_new_this(vm: &mut Vm, s: Gc<Shape>, code: Gc<Code>) -> A {
    let mut o = vm.alloc_obj(s, Class::Object, Internal::None);
    let n = code.room as usize;
    if n > 0 {
        o.slots = Vec::with_capacity(n);
        vm.heap.allocated += n * 8;
    }
    Value::obj(o).0
}
unsafe extern "C" fn h_make_this(vm: &mut Vm, f: Value) -> A {
    // An empty value stands for `this` before `super()`, which such calls
    // leave to the interpreter.
    let r = vm.make_this(f.as_obj(), f);
    done(vm, r)
}
unsafe extern "C" fn h_finish(vm: &mut Vm, how: u64) -> A {
    let r = vm.finish(how, false);
    let f = vm.frames.last().unwrap();
    vm.sp = f.base as usize + f.code.nregs as usize;
    done(vm, r)
}
