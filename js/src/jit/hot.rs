//! Which JavaScript is compiled, and when. Functions and loops start in the
//! interpreter. Once they have run for a while, the interpreter notes the
//! kinds of values it sees for a moment, and [`super::fast`] turns them into
//! machine code for those kinds. The code works on the interpreter's own
//! registers, so that it can hand back at any instruction when something
//! else turns up.
use super::{CodeMem, Jit, Job};
use crate::bytecode::*;
use crate::gc::*;
use crate::object::*;
use crate::value::*;
use crate::Vm;
use std::collections::HashMap;
use std::rc::Rc;

/// For how many of them values are watched.
const WATCH: i32 = 150;
/// How often the same entry is compiled before its code stays as it is.
const TRIES: u8 = 5;

pub const INT: u8 = 1;
pub const DBL: u8 = 2;
pub const BOOL: u8 = 4;
pub const OBJ: u8 = 8;
pub const STR: u8 = 16;
pub const UNDEF: u8 = 32;
pub const OTHER: u8 = 64;
pub const NUM: u8 = INT | DBL;
pub fn kind(v: Value) -> u8 {
    if v.is_int() {
        INT
    } else if v.is_double() {
        DBL
    } else if v.is_obj() {
        OBJ
    } else if v.is_bool() {
        BOOL
    } else if v.is_str() {
        STR
    } else if v.is_undef() {
        UNDEF
    } else {
        OTHER
    }
}

/// What an access was applied to.
#[derive(Clone, Copy, PartialEq)]
pub enum Met {
    Shape(Gc<Shape>),
    Array,
    Typed(Ty),
    Fn(Obj),
    /// Too many different things, or something unusual.
    Mixed,
}
pub struct Entry {
    pub pc: u32,
    /// None where nothing could be made of it.
    pub code: Option<*const u8>,
    tries: u8,
    /// The kinds each register had on entry.
    pub kinds: Vec<u8>,
}
/// Everything known about a piece of bytecode that became hot.
#[derive(Default)]
pub struct Hot {
    watching: bool,
    last: u32,
    /// The instructions the interpreter runs in place of the original ones.
    /// They are changed in place, as an outer call may be in the middle.
    run: Vec<I>,
    /// The kinds of results and operands of each instruction.
    pub seen: Vec<u8>,
    pub takes: Vec<u8>,
    /// Which instructions have run.
    been: Vec<bool>,
    /// Where the current code ended for want of more.
    ends: Vec<u32>,
    pub met: HashMap<u32, Vec<Met>>,
    /// How often code had to stop at an instruction.
    fails: HashMap<u32, u32>,
    pub entries: Vec<Entry>,
    params: Vec<u8>,
    pub keep: Vec<Value>,
    mem: Option<Rc<CodeMem>>,
    /// What is being compiled, for which entry.
    job: Option<(u32, Job)>,
}
impl Hot {
    pub fn trace(&self, m: &mut Marker) {
        m.vals(&self.keep);
        for x in self.met.values().flatten() {
            match x {
                Met::Shape(s) => m.gc(*s),
                Met::Fn(o) => m.gc(*o),
                _ => {}
            }
        }
    }
    /// Whether an instruction is worth compiling: the first times around,
    /// what never ran is left to the interpreter.
    pub fn runs(&self, pc: usize, k: usize) -> bool {
        self.been[pc] || self.entries[k].tries > 2
    }
    /// Whether an instruction no longer relies on what was seen.
    pub fn hard(&self, pc: usize) -> bool {
        self.fails.get(&(pc as u32)).is_some_and(|n| *n > 3)
    }
    /// Lets the interpreter use what is compiled.
    fn enter(&mut self) {
        for (i, e) in self.entries.iter().enumerate().filter(|e| e.1.code.is_some()) {
            self.run[e.pc as usize] = I::Enter { k: i as u16 };
        }
    }
    fn install(&mut self, ins: &[I], k: Option<usize>, r: Result<*const u8, String>) {
        if let Err(e) = &r {
            if cfg!(debug_assertions) {
                eprintln!("not compiled: {e}");
            }
        }
        if let Some(k) = k {
            self.entries[k].code = r.ok();
            let i = self.entries[k].pc as usize;
            if self.entries[k].code.is_none() && !self.watching {
                self.run[i] = ins[i];
            }
        }
        if !self.watching {
            self.enter();
        }
    }
    pub fn start(&self) -> Option<*const u8> {
        self.entries.first().filter(|e| e.pc == 0)?.code
    }
}

/// The second half of an instruction, which is never run on its own.
fn follows(ins: &[I], pc: usize) -> bool {
    pc > 0
        && (matches!(ins[pc], I::EvalScope { .. } | I::DefMethodFlags { .. })
            || matches!(
                ins[pc - 1],
                I::IfLt { .. }
                    | I::IfLe { .. }
                    | I::IfGt { .. }
                    | I::IfGe { .. }
                    | I::IfSEq { .. }
                    | I::IfLtI { .. }
                    | I::IfGtI { .. }
                    | I::IfLeI { .. }
                    | I::IfGeI { .. }
                    | I::IfSEqI { .. }
                    | I::IterNext { .. }
                    | I::ForInNext { .. }
                    | I::IterUnwrap { .. }
                    | I::YieldStar { .. }
            ))
}

thread_local! { static JIT: std::cell::RefCell<Option<Jit>> = const { std::cell::RefCell::new(None) }; }

impl Vm {
    /// Called when `code.heat` has passed 0. `to` is where the hot loop, or
    /// the function, begins; `r` are its registers.
    #[cold]
    #[inline(never)]
    pub(crate) fn heat_up(&mut self, code: Gc<Code>, to: usize, r: *mut Value) {
        let c = code.m();
        if self.no_jit || c.ins.len() > 6000 || c.nregs > 400 || super::isa().is_none() {
            c.heat = i32::MIN;
            return;
        }
        let n = c.ins.len();
        if follows(&c.ins, to) {
            c.heat = -self.hot;
            return;
        }
        let h = c.hot.get_or_insert_with(|| {
            Box::new(Hot {
                seen: vec![0; n],
                takes: vec![0; n],
                been: vec![false; n],
                params: vec![0; c.nparams as usize],
                run: c.ins.to_vec(),
                ..Default::default()
            })
        });
        if let Some((pc, job)) = &h.job {
            let Some(r) = job.take() else {
                c.heat = -20;
                return;
            };
            let k = h.entries.iter().position(|e| e.pc == *pc);
            h.job = None;
            c.heat = -self.hot;
            let p = r.and_then(|m| m.place(h.mem.get_or_insert_with(Rc::default)));
            h.install(&c.ins, k, p);
            c.start = h.start().unwrap_or(std::ptr::null());
            return;
        }
        if !h.watching {
            if h.entries.iter().any(|e| e.pc == to as u32 && e.tries >= TRIES) || h.entries.len() > 24 {
                c.heat = -self.hot * 8;
                return;
            }
            h.watching = true;
            h.last = u32::MAX;
            for i in (0..n).filter(|i| !follows(&c.ins, *i)) {
                h.run[i] = I::Watch;
            }
            c.run = h.run.as_ptr();
            c.heat = -WATCH.min(self.hot);
            return;
        }
        h.watching = false;
        c.heat = -self.hot;
        let k = h.entries.iter().position(|e| e.pc == to as u32).unwrap_or_else(|| {
            // The start of the function comes first.
            let e = Entry { pc: to as u32, code: None, tries: 0, kinds: vec![0; c.nregs as usize] };
            let at = if to == 0 { 0 } else { h.entries.len() };
            h.entries.insert(at, e);
            at
        });
        // The watching may have begun at another place.
        if h.entries[k].tries >= TRIES {
            c.heat = -self.hot * 8;
            h.met.clear();
            h.run.copy_from_slice(&c.ins);
            h.enter();
            return;
        }
        h.entries[k].tries += 1;
        h.been[to] = true;
        h.ends.clear();
        for i in 0..c.nregs as usize {
            h.entries[k].kinds[i] |= kind(unsafe { *r.add(i) });
        }
        if to == 0 {
            for i in 0..c.nparams as usize {
                h.entries[k].kinds[i] |= h.params[i];
            }
        }
        let made = JIT.with(|j| {
            let mut j = j.borrow_mut();
            if j.is_none() {
                *j = Jit::new();
            }
            let j = j.as_mut()?;
            j.mem = h.mem.get_or_insert_with(Rc::default).clone();
            let _keep = crate::alloc::brief(false);
            let r = super::fast::compile(j, self, code, h, k, r);
            if r.is_ok() && self.hot >= 100 {
                h.job = Some((to as u32, j.later()));
                return None;
            }
            if r.is_err() {
                j.ctx.clear();
            }
            Some(r.and_then(|_| j.finish()))
        });
        h.met.clear();
        h.run.copy_from_slice(&c.ins);
        match made {
            Some(r) => h.install(&c.ins, Some(k), r),
            None if h.job.is_some() => {
                c.heat = -20;
                h.enter();
            }
            None => h.enter(),
        }
        c.start = h.start().unwrap_or(std::ptr::null());
    }
    /// Notes what the instruction at `pc` and the one before it work on.
    #[inline(never)]
    pub(crate) fn watch(&mut self, code: Gc<Code>, pc: usize, r: *mut Value) {
        let c = code.m();
        let ins = &c.ins;
        let Some(h) = &mut c.hot else { return };
        let at = |i: u16| unsafe { *r.add(i as usize) };
        if pc > 0 && h.last == pc as u32 - 1 {
            if let Some(d) = super::fast::dest(&ins[pc - 1]) {
                h.seen[pc - 1] |= kind(at(d));
            }
        }
        h.last = pc as u32;
        h.been[pc] = true;
        if pc == 0 {
            for (i, p) in h.params.iter_mut().enumerate() {
                *p |= kind(at(i as u16));
            }
        }
        for v in super::fast::operands(&ins[pc]).into_iter().flatten() {
            h.takes[pc] |= kind(at(v));
        }
        if let Some(m) = meets(&ins[pc], &at) {
            let l = h.met.entry(pc as u32).or_default();
            // Closures of the same code count as one function.
            let same = |x: &Met| match (*x, m) {
                (Met::Fn(a), Met::Fn(b)) => match (a.closure(), b.closure()) {
                    (Some(a), Some(b)) => a.code == b.code,
                    _ => a == b,
                },
                (x, m) => x == m,
            };
            if !l.iter().any(same) {
                if l.len() < 4 {
                    l.push(m);
                } else {
                    l[0] = Met::Mixed;
                }
            }
        }
    }
    /// Code stopped at `pc` because something was not as expected.
    pub(crate) fn failed(&mut self, code: Gc<Code>, pc: u32) {
        let c = code.m();
        // Deep tail calls are the interpreter's work, however good the code is.
        if matches!(c.ins[pc as usize], I::TailCall { .. }) && self.frames.len() >= 1000 {
            return;
        }
        c.heat = c.heat.saturating_add((self.hot / 25).max(1)).min(0);
        if let Some(h) = &mut c.hot {
            *h.fails.entry(pc).or_default() += 1;
        }
    }
    /// Code reached something it was not made for.
    pub(crate) fn left(&mut self, code: Gc<Code>, pc: u32) {
        let c = code.m();
        let Some(h) = &mut c.hot else { return };
        if !h.been[pc as usize] {
            h.been[pc as usize] = true;
            h.ends.push(pc);
        }
        if h.ends.contains(&pc) {
            c.heat = c.heat.saturating_add((self.hot / 25).max(1)).min(0);
        } else {
            c.heat = c.heat.saturating_sub(1);
        }
    }
    /// The entry was not taken because of the kinds in the registers.
    pub(crate) fn refused(&mut self, code: Gc<Code>, k: usize, r: *mut Value) {
        let c = code.m();
        c.heat = c.heat.saturating_add((self.hot / 25).max(1)).min(0);
        let e = &mut c.hot.as_mut().unwrap().entries[k];
        for (i, k) in e.kinds.iter_mut().enumerate() {
            *k |= kind(unsafe { *r.add(i) });
        }
    }
}
/// What an instruction is about to be applied to.
pub fn meets(i: &I, at: &dyn Fn(u16) -> Value) -> Option<Met> {
    Some(match i {
        I::GetField { o, .. } | I::SetField { o, .. } => match at(*o).to_obj() {
            Some(o) if !o.has(F_EXOTIC | F_LAZY) => Met::Shape(o.shape),
            _ => Met::Mixed,
        },
        I::GetElem { o, .. } | I::SetElem { o, .. } => match at(*o).to_obj() {
            Some(o) if o.class == Class::Typed => Met::Typed(o.typed().ty),
            Some(_) => Met::Array,
            _ => Met::Mixed,
        },
        I::Call { f, .. } | I::TailCall { f, .. } | I::New { f, .. } => match at(*f).to_obj() {
            Some(o) => Met::Fn(o),
            _ => Met::Mixed,
        },
        _ => return None,
    })
}
