//! Decorators and auto-accessors of classes. The compiler collects the
//! decorated elements of a class in one object and has them applied once all
//! elements are defined.
use super::*;

/// Kinds of decorated things, and what is added for static and private ones.
pub const FIELD: u16 = 0;
pub const ACCESSOR: u16 = 1;
pub const METHOD: u16 = 2;
pub const GETTER: u16 = 3;
pub const SETTER: u16 = 4;
const CLASS: u16 = 5;
pub const STATIC: u16 = 8;
pub const PRIVATE: u16 = 16;

// Parts of a record of a decorated element.
const LIST: usize = 0;
const KEY: usize = 1;
const KIND: usize = 2;
/// The method, or the initial value or its function.
const VALUE: usize = 3;
/// Functions that change the initial value.
const INITS: usize = 4;
/// Functions given to `addInitializer`.
const EXTRA: usize = 5;

fn vals(vm: &mut Vm, v: Vec<Value>) -> Value {
    Value::obj(vm.new_obj_with(None, Class::Object, Internal::Vals(Box::new(v))))
}
fn data(vm: &Vm, i: usize) -> Value {
    vm.callee.as_obj().native().data[i]
}
fn func(vm: &mut Vm, n: u16, f: NativeFn, data: Vec<Value>) -> Value {
    Value::obj(vm.native_fn(a::empty, n, f, data))
}
/// A function that calls all functions of a list with its own `this`.
fn runner(vm: &mut Vm, list: Value) -> Value {
    let f: NativeFn = |vm, t, _| {
        let l = data(vm, 0).as_obj();
        for i in 0..l.vals().len() {
            vm.call(l.vals()[i], t, &[])?;
        }
        Ok(Value::UNDEF)
    };
    func(vm, 0, f, vec![list])
}
/// Starts the collection of a class. Also gives the functions that run the
/// initialisers added by methods: those of instances, then of the class.
pub fn start(vm: &mut Vm) -> [Value; 3] {
    let (i, s) = (vals(vm, vec![]), vals(vm, vec![]));
    [vals(vm, vec![i, s]), runner(vm, i), runner(vm, s)]
}
/// Adds an element. For a field it gives the functions that make the initial
/// value and that run once the field is there.
pub fn add(vm: &mut Vm, all: Value, kind: u16, key: Value, value: Value, list: Value) -> [Value; 2] {
    let (inits, extra) = (vals(vm, vec![]), vals(vm, vec![]));
    let r = vals(vm, vec![list, key, Value::int(kind as i32), value, inits, extra]);
    all.as_obj().vals().push(r);
    if kind & 7 > ACCESSOR {
        return [value, Value::UNDEF];
    }
    let init: NativeFn = |vm, t, _| {
        let r = data(vm, 0).as_obj().vals();
        let mut v = r[VALUE];
        if v.is_obj() {
            v = vm.call(v, t, &[])?;
            let k = vm.to_key(r[KEY])?;
            vm.name_if_anon(v, k);
        }
        for f in r[INITS].as_obj().vals().iter() {
            v = vm.call(*f, t, &[v])?;
        }
        Ok(v)
    };
    [func(vm, 0, init, vec![r]), runner(vm, extra)]
}
/// Defines the getter and setter of an `accessor` field and gives the private
/// name under which the value is kept.
pub fn auto_accessor(vm: &mut Vm, c: Value, proto: Value, kind: u16, key: Value) -> Res {
    let k = vm.to_key(key)?;
    let name = vm.fn_name_value(k, "").as_str();
    let store = Value::sym(vm.atoms.symbol(&mut vm.heap, Some(name), true));
    let mut mk = |pre: &str, n: u16, f: NativeFn| {
        let s = vm.fn_name_value(k, pre).as_str();
        let s = vm.key_of_str(s);
        Value::obj(vm.native_fn(s, n, f, vec![store]))
    };
    let get = mk("get ", 0, |vm, t, _| vm.get_priv(t, data(vm, 0)));
    let set = mk("set ", 1, |vm, t, x| {
        vm.set_priv(t, data(vm, 0), arg(x, 0))?;
        Ok(Value::UNDEF)
    });
    if kind & PRIVATE == 0 {
        let d = Desc { get: Some(get), set: Some(set), mask: E | C, bits: C, ..Default::default() };
        vm.define_throw(if kind & STATIC != 0 { c } else { proto }.as_obj(), k, d)?;
    } else if kind & STATIC != 0 {
        let p = vm.heap.alloc(Accessor { get, set });
        vm.add_private(c.as_obj(), k, Value::cell(p), ACC)?;
    } else {
        vm.add_field(c.as_obj(), key, get, 3);
        vm.add_field(c.as_obj(), key, set, 4);
    }
    Ok(store)
}
/// Applies the decorators of all elements.
pub fn apply(vm: &mut Vm, all: Value, c: Value, proto: Value) -> Res<()> {
    let l = all.as_obj().vals();
    for (field, stat) in [(false, STATIC), (false, 0), (true, STATIC), (true, 0)] {
        for r in l[2..].iter() {
            let r = r.as_obj().vals();
            let kind = r[KIND].as_int() as u16;
            if (kind & 7 == FIELD) == field && kind & STATIC == stat {
                let extra = if kind & 7 > ACCESSOR { l[(stat != 0) as usize] } else { r[EXTRA] };
                element(vm, r, kind, extra, c, proto)?;
            }
        }
    }
    Ok(())
}
fn element(vm: &mut Vm, r: &mut [Value], kind: u16, extra: Value, c: Value, proto: Value) -> Res<()> {
    let key = vm.to_key(r[KEY])?;
    let list = r[LIST].as_obj();
    let home = if kind & STATIC != 0 { c } else { proto }.as_obj();
    let place = Place { class: c.as_obj(), home, key, kind };
    // The first decorator is applied last, but is the first to change the initial value.
    for i in (0..list.elements.len()).step_by(2).rev() {
        let (this, f) = (list.elements[i], list.elements[i + 1]);
        if kind & 7 == ACCESSOR {
            let (get, set) = (place.read(vm, GETTER)?, place.read(vm, SETTER)?);
            let o = vm.new_object();
            vm.define(o, a::get, get, WEC);
            vm.define(o, a::set, set, WEC);
            let x = call(vm, f, this, Value::obj(o), kind, r[KEY], extra)?;
            if x.is_undef() {
                continue;
            }
            let Some(o) = x.to_obj() else {
                return vm.type_err("An accessor decorator must return an object or undefined");
            };
            for (k, part) in [(a::get, GETTER), (a::set, SETTER), (a::init, FIELD)] {
                let f = vm.get(o, k)?;
                if f.is_undef() {
                    continue;
                }
                check(vm, f)?;
                match part {
                    GETTER => place.write(vm, part, get, f)?,
                    SETTER => place.write(vm, part, set, f)?,
                    _ => r[INITS].as_obj().vals().insert(0, f),
                }
            }
            continue;
        }
        let v = if kind & 7 == FIELD { Value::UNDEF } else { r[VALUE] };
        let x = call(vm, f, this, v, kind, r[KEY], extra)?;
        if x.is_undef() {
            continue;
        }
        check(vm, x)?;
        if kind & 7 == FIELD {
            r[INITS].as_obj().vals().insert(0, x);
        } else {
            place.write(vm, kind & 7, v, x)?;
            r[VALUE] = x;
        }
    }
    Ok(())
}
fn check(vm: &mut Vm, f: Value) -> Res<()> {
    if vm.is_callable(f) {
        return Ok(());
    }
    vm.type_err("A decorator must return a function or undefined")
}
/// Where the class keeps an element.
struct Place {
    class: Obj,
    home: Obj,
    key: PropKey,
    kind: u16,
}
impl Place {
    /// The value of a private element; `part` is a method, getter or setter.
    fn private(&self, part: u16) -> Option<&mut Value> {
        if self.kind & STATIC == 0 {
            // These are installed on each instance; see `Vm::init_fields`.
            let v = self.class.closure()?.fields.as_obj().vals();
            return v.chunks_mut(3).find_map(|e| {
                let kind = e[2].as_int() as u16;
                (kind == part && e[0].is_sym() && e[0].as_sym().key == self.key).then_some(&mut e[1])
            });
        }
        let (i, f) = self.home.shape.find(self.key)?;
        if f & ACC == 0 {
            return Some(&mut self.home.m().slots[i]);
        }
        let cell = self.home.slots[i].as_cell::<Accessor>();
        let c: &mut Accessor = unsafe { &mut *(cell.m() as *mut Accessor) };
        Some(if part == GETTER { &mut c.get } else { &mut c.set })
    }
    fn read(&self, vm: &mut Vm, part: u16) -> Res {
        if self.kind & PRIVATE != 0 {
            return Ok(self.private(part).map_or(Value::UNDEF, |v| *v));
        }
        Ok(match (vm.get_own(self.home, self.key)?, part) {
            (Some(Prop::Data(v, _)), METHOD) => v,
            (Some(Prop::Acc(g, ..)), GETTER) => g,
            (Some(Prop::Acc(_, s, _)), SETTER) => s,
            _ => Value::UNDEF,
        })
    }
    /// Replaces `old`, unless a later element of the same name has done so.
    fn write(&self, vm: &mut Vm, part: u16, old: Value, new: Value) -> Res<()> {
        if self.read(vm, part)? != old {
            return Ok(());
        }
        if self.kind & PRIVATE != 0 {
            *self.private(part).unwrap() = new;
            return Ok(());
        }
        let v = Some(new);
        let d = match part {
            GETTER => Desc { get: v, ..Default::default() },
            SETTER => Desc { set: v, ..Default::default() },
            _ => Desc { value: v, ..Default::default() },
        };
        vm.define_throw(self.home, self.key, d)
    }
}
/// Calls a decorator with the value and its context.
fn call(vm: &mut Vm, f: Value, this: Value, v: Value, kind: u16, key: Value, extra: Value) -> Res {
    let o = vm.new_object();
    let name = match kind & 7 {
        FIELD => "field",
        ACCESSOR => "accessor",
        METHOD => "method",
        GETTER => "getter",
        SETTER => "setter",
        _ => "class",
    };
    let put = |vm: &mut Vm, o: Obj, k: &str, v: Value| {
        let k = vm.intern(k);
        vm.define(o, k, v, WEC);
    };
    let s = vm.str(name);
    put(vm, o, "kind", s);
    let name = if kind & PRIVATE != 0 { Value::str(key.as_sym().desc.unwrap()) } else { key };
    put(vm, o, "name", name);
    if kind & 7 != CLASS {
        put(vm, o, "static", Value::bool(kind & STATIC != 0));
        put(vm, o, "private", Value::bool(kind & PRIVATE != 0));
        let acc = vm.new_object();
        put(vm, o, "access", Value::obj(acc));
        let has: NativeFn = |vm, _, x| {
            let (o, k) = target(vm, x)?;
            Ok(Value::bool(if vm.key_is_private(k) { o.shape.find(k).is_some() } else { vm.has(o, k)? }))
        };
        let get: NativeFn = |vm, _, x| {
            let (o, k) = target(vm, x)?;
            if vm.key_is_private(k) {
                return vm.get_priv(x[0], data(vm, 0));
            }
            vm.get(o, k)
        };
        let set: NativeFn = |vm, _, x| {
            let (o, k) = target(vm, x)?;
            if vm.key_is_private(k) {
                vm.set_priv(x[0], data(vm, 0), arg(x, 1))?;
            } else {
                vm.put(o, k, arg(x, 1))?;
            }
            Ok(Value::UNDEF)
        };
        for (k, n, f) in [("has", 1, has), ("get", 1, get), ("set", 2, set)] {
            let skip = match k {
                "get" => kind & 7 == SETTER,
                "set" => matches!(kind & 7, METHOD | GETTER),
                _ => false,
            };
            if !skip {
                let k2 = vm.intern(k);
                let f = Value::obj(vm.native_fn(k2, n, f, vec![key]));
                put(vm, acc, k, f);
            }
        }
    }
    // `addInitializer` works until the decorator returns.
    let open = vals(vm, vec![Value::TRUE, extra]);
    let k = vm.intern("addInitializer");
    let add: NativeFn = |vm, _, x| {
        let s = data(vm, 0).as_obj().vals();
        if !s[0].truthy() {
            return vm.type_err("addInitializer was called after the decorator had finished");
        }
        if !vm.is_callable(arg(x, 0)) {
            return vm.type_err("An initializer must be a function");
        }
        s[1].as_obj().vals().push(x[0]);
        Ok(Value::UNDEF)
    };
    let add = Value::obj(vm.native_fn(k, 1, add, vec![open]));
    vm.define(o, k, add, WEC);
    let r = vm.call(f, this, &[v, Value::obj(o)]);
    open.as_obj().vals()[0] = Value::FALSE;
    r
}
/// Object and key for the functions of `context.access`.
fn target(vm: &mut Vm, x: &[Value]) -> Res<(Obj, PropKey)> {
    let Some(o) = arg(x, 0).to_obj() else { return vm.type_err("The first argument must be an object") };
    let k = data(vm, 0);
    Ok((o, vm.to_key(k)?))
}
/// Applies decorators to a class. Gives the class that takes its place and the
/// function that runs the added initialisers.
pub fn class(vm: &mut Vm, mut c: Value, name: Value, list: Value) -> Res<[Value; 2]> {
    let extra = vals(vm, vec![]);
    let list = list.as_obj();
    for i in (0..list.elements.len()).step_by(2).rev() {
        let (this, f) = (list.elements[i], list.elements[i + 1]);
        let x = call(vm, f, this, c, CLASS, name, extra)?;
        if !x.is_undef() {
            check(vm, x)?;
            c = x;
        }
    }
    Ok([c, runner(vm, extra)])
}
