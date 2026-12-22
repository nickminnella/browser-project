//! Realms: separate sets of built-in objects and globals inside one engine.
//!
//! The current realm lives in the fields of `Vm`, so that code of a page with
//! a single realm pays nothing for the others. Entering another realm swaps
//! its state in. Functions remember their realm in `alen`, and calls between
//! realms go through `in_realm`.
use crate::gc::*;
use crate::object::*;
use crate::value::*;
use crate::{Intrinsics, Res, Vm, P};
use std::mem::take;

pub(crate) struct Realm {
    protos: Vec<Obj>,
    global: Obj,
    global_lex: Obj,
    shapes: [Gc<Shape>; 3],
    intr: Intrinsics,
    intl: Option<Obj>,
}
impl Realm {
    fn trace(&self, m: &mut Marker) {
        for o in self.protos.iter().chain([&self.global, &self.global_lex]).chain(self.intr.all()).chain(&self.intl) {
            m.gc(*o);
        }
        for s in self.shapes {
            m.gc(s);
        }
    }
}
/// `state` is empty for the current realm and for collected ones.
pub(crate) struct Slot {
    state: Option<Realm>,
    /// How many calls on the native stack are inside.
    uses: u32,
}

impl Slot {
    fn free(&self) -> bool {
        self.state.is_none() && self.uses == 0
    }
}
/// The main realm is always in use.
pub(crate) fn main() -> Vec<Slot> {
    vec![Slot { state: None, uses: 1 }]
}

impl Vm {
    /// Makes a realm with fresh built-ins. It lives as long as something in it does.
    pub fn create_realm(&mut self) -> u32 {
        let id = self.realms.iter().position(Slot::free).unwrap_or_else(|| {
            self.realms.push(Slot { state: None, uses: 0 });
            self.realms.len() - 1
        });
        let prev = self.realm;
        self.save();
        self.realm = id as u32;
        self.intl = None;
        crate::builtins::init(self);
        self.switch(prev);
        id as u32
    }
    fn save(&mut self) {
        self.realms[self.realm as usize].state = Some(Realm {
            protos: take(&mut self.protos),
            global: self.global,
            global_lex: self.global_lex,
            shapes: [self.obj_shape, self.arr_shape, self.iter_shape],
            intr: take(&mut self.intr),
            intl: self.intl,
        });
    }
    fn switch(&mut self, to: u32) {
        self.save();
        let r = self.realms[to as usize].state.take().expect("realm is alive");
        self.realm = to;
        self.protos = r.protos;
        self.global = r.global;
        self.global_lex = r.global_lex;
        [self.obj_shape, self.arr_shape, self.iter_shape] = r.shapes;
        self.intr = r.intr;
        self.intl = r.intl;
    }
    /// Runs `f` with realm `id` as the current one.
    pub fn in_realm<T>(&mut self, id: u32, f: impl FnOnce(&mut Vm) -> T) -> T {
        let prev = self.realm;
        if prev == id {
            return f(self);
        }
        self.realms[id as usize].uses += 1;
        self.switch(id);
        let outer = std::mem::replace(&mut self.outer, prev);
        let r = f(self);
        self.outer = outer;
        self.crossed = false;
        self.switch(prev);
        self.realms[id as usize].uses -= 1;
        r
    }
    /// GetFunctionRealm.
    pub(crate) fn realm_of(&mut self, f: Obj) -> Res<u32> {
        match &f.int {
            Internal::Closure(_) | Internal::Native(_) => Ok(f.alen),
            Internal::Bound(b) => self.realm_of(b.target),
            Internal::Proxy(p) => match p.0.to_obj() {
                Some(t) => self.realm_of(t),
                None => self.type_err("Cannot use a proxy that has been revoked"),
            },
            _ => Ok(self.realm),
        }
    }
    /// The default prototype `p` of realm `id`.
    pub(crate) fn realm_proto(&self, id: u32, p: P) -> Obj {
        match &self.realms[id as usize].state {
            Some(r) => r.protos[p as usize],
            None => self.protos[p as usize],
        }
    }
    /// Whether `c` is the Array constructor of a realm other than the current one.
    pub(crate) fn foreign_array(&mut self, c: Obj) -> Res<bool> {
        let r = self.realm_of(c)?;
        Ok(self.realms[r as usize].state.as_ref().is_some_and(|r| r.intr.array == Some(c)))
    }
    /// Marks the realms that calls are inside of; the others are reached from their functions.
    pub(crate) fn trace_realms(&self, m: &mut Marker) {
        for (i, s) in self.realms.iter().enumerate() {
            if s.uses > 0 {
                m.realm(i as u32);
            }
        }
    }
    pub(crate) fn trace_realm(&self, id: u32, m: &mut Marker) {
        if let Some(r) = &self.realms[id as usize].state {
            r.trace(m);
        }
        self.modules.trace(m, id);
    }
    pub(crate) fn sweep_realms(&mut self, m: &Marker) {
        for i in 1..self.realms.len() {
            if self.realms[i].state.is_some() && !m.has_realm(i as u32) {
                self.realms[i].state = None;
                self.modules.forget(i as u32);
            }
        }
    }
}
