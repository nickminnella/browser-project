//! Map, Set, WeakMap, WeakSet, WeakRef and FinalizationRegistry.
use super::iterator::new_iter;
use super::*;

fn this(vm: &mut Vm, t: Value, c: Class, n: &str) -> Res<Obj> {
    match t.to_obj() {
        Some(o) if o.class == c => Ok(o),
        _ => {
            let m = format!("Method {n} called on incompatible receiver {}", vm.inspect(t));
            vm.type_err(&m)
        }
    }
}
fn new_coll(vm: &mut Vm, p: P, c: Class, n: &str) -> Res<Obj> {
    if vm.nt.is_undef() {
        let m = format!("Constructor {n} requires 'new'");
        return vm.type_err(&m);
    }
    let nt = vm.nt;
    vm.from_ctor(nt, p, c, Internal::Map(Box::default()))
}
fn weak_ok(v: Value) -> bool {
    v.is_obj() || v.is_sym() && !v.as_sym().registered
}
fn fill(vm: &mut Vm, o: Obj, src: Value, add: Atom, pairs: bool, fast: Option<Obj>) -> Res {
    if !src.is_nullish() {
        let f = vm.get(o, add)?;
        if !vm.is_callable(f) {
            return vm.type_err("adder is not a function");
        }
        let direct = fast.is_some() && f.to_obj() == fast;
        vm.for_each_iter(src, |vm, e| {
            if !pairs {
                if direct {
                    o.map().set(e, e);
                } else {
                    vm.call(f, Value::obj(o), &[e])?;
                }
                return Ok(());
            }
            let Some(eo) = e.to_obj() else {
                let m = format!("Iterator value {} is not an entry object", vm.inspect(e));
                return vm.type_err(&m);
            };
            let k = vm.get(eo, PropKey::index(0))?;
            let v = vm.get(eo, PropKey::index(1))?;
            if direct {
                o.map().set(k, v);
            } else {
                vm.call(f, Value::obj(o), &[k, v])?;
            }
            Ok(())
        })?;
        vm.heap.allocated += o.map().ents.len() * 24;
    }
    Ok(Value::obj(o))
}
fn coll_next(vm: &mut Vm, t: Value, lo: u8) -> Res {
    let Some(o) = t.to_obj().filter(|o| matches!(&o.int, Internal::Iter(d) if d.kind >= lo && d.kind < lo + 3)) else {
        return vm.type_err("next method called on incompatible receiver");
    };
    let d = o.iter();
    let Some(m) = d.src.to_obj() else { return Ok(vm.iter_result(Value::UNDEF, true)) };
    match m.map().next(&mut d.i, &mut d.epoch) {
        None => {
            d.src = Value::UNDEF;
            Ok(vm.iter_result(Value::UNDEF, true))
        }
        Some((k, v)) => {
            let x = match d.kind - lo {
                0 => k,
                1 => v,
                _ => Value::obj(vm.new_array(vec![k, v])),
            };
            Ok(vm.iter_result(x, false))
        }
    }
}
fn coll_iter(vm: &mut Vm, o: Obj, p: P, kind: u8) -> Value {
    let i = new_iter(vm, p, kind, Value::obj(o), vec![]);
    i.as_obj().iter().epoch = o.map().epoch;
    i
}
fn for_each(vm: &mut Vm, o: Obj, x: &[Value]) -> Res {
    let f = arg(x, 0);
    if !vm.is_callable(f) {
        let m = format!("{} is not a function", vm.inspect(f));
        return vm.type_err(&m);
    }
    let (mut i, mut e) = (0, o.map().epoch);
    while let Some((k, v)) = o.map().next(&mut i, &mut e) {
        vm.call(f, arg(x, 1), &[v, k, Value::obj(o)])?;
    }
    Ok(Value::UNDEF)
}
/// Set record for the set-algebra methods: (object, size, has, keys).
fn record(vm: &mut Vm, v: Value) -> Res<(Obj, f64, Value, Value)> {
    let Some(o) = v.to_obj() else { return vm.type_err("The argument must be a set-like object") };
    let s = vm.get(o, a::size)?;
    let n = vm.to_num(s)?;
    if n != n {
        return vm.type_err("The 'size' property must be a number");
    }
    let n = vm.to_integer(Value::num(n))?;
    if n < 0.0 {
        return vm.range_err("The 'size' property must be non-negative");
    }
    let h = vm.get(o, a::has)?;
    if !vm.is_callable(h) {
        return vm.type_err("The 'has' property must be a function");
    }
    let k = vm.get(o, a::keys)?;
    if !vm.is_callable(k) {
        return vm.type_err("The 'keys' property must be a function");
    }
    Ok((o, n, h, k))
}
fn rec_iter(vm: &mut Vm, r: &(Obj, f64, Value, Value)) -> Res<(Value, Value)> {
    let it = vm.call(r.3, Value::obj(r.0), &[])?;
    let Some(o) = it.to_obj() else { return vm.type_err("keys() result is not an object") };
    let n = vm.get(o, a::next)?;
    Ok((it, n))
}
fn algebra(vm: &mut Vm, t: Value, x: &[Value], op: u8) -> Res {
    let o = this(vm, t, Class::Set, "Set.prototype method")?;
    let r = record(vm, arg(x, 0))?;
    let has = |vm: &mut Vm, v: Value| -> Res<bool> { Ok(vm.call(r.2, Value::obj(r.0), &[v])?.truthy()) };
    let sp = vm.protos[P::Set as usize];
    let out = vm.new_obj_with(Some(sp), Class::Set, Internal::Map(Box::default()));
    let mine = |vm: &mut Vm, f: &mut dyn FnMut(&mut Vm, Value) -> Res<bool>| -> Res<()> {
        let (mut i, mut e) = (0, o.map().epoch);
        while let Some((k, _)) = o.map().next(&mut i, &mut e) {
            if f(vm, k)? {
                break;
            }
        }
        Ok(())
    };
    let size = o.map().size as f64;
    let mut ans = true;
    match op {
        0 => {
            let it = rec_iter(vm, &r)?;
            for (k, _) in o.map().ents.iter().filter(|e| !e.0.is_empty()) {
                out.map().set(*k, *k);
            }
            while let Some(v) = vm.iter_step(it)? {
                out.map().set(v, v);
            }
        }
        1 => {
            if size <= r.1 {
                mine(vm, &mut |vm, k| {
                    if has(vm, k)? {
                        out.map().set(k, k);
                    }
                    Ok(false)
                })?;
            } else {
                let it = rec_iter(vm, &r)?;
                while let Some(v) = vm.iter_step(it)? {
                    if o.map().find(MapData::norm(v)).is_some() {
                        out.map().set(v, v);
                    }
                }
            }
        }
        2 => {
            for (k, _) in o.map().ents.iter().filter(|e| !e.0.is_empty()) {
                out.map().set(*k, *k);
            }
            if size <= r.1 {
                mine(vm, &mut |vm, k| {
                    if has(vm, k)? {
                        out.map().delete(k);
                    }
                    Ok(false)
                })?;
            } else {
                let it = rec_iter(vm, &r)?;
                while let Some(v) = vm.iter_step(it)? {
                    out.map().delete(v);
                }
            }
        }
        3 => {
            let it = rec_iter(vm, &r)?;
            for (k, _) in o.map().ents.iter().filter(|e| !e.0.is_empty()) {
                out.map().set(*k, *k);
            }
            while let Some(v) = vm.iter_step(it)? {
                let v = MapData::norm(v);
                if o.map().find(v).is_some() {
                    out.map().delete(v);
                } else {
                    out.map().set(v, v);
                }
            }
        }
        4 => {
            if size > r.1 {
                return Ok(Value::FALSE);
            }
            mine(vm, &mut |vm, k| {
                ans = has(vm, k)?;
                Ok(!ans)
            })?;
            return Ok(Value::bool(ans));
        }
        5 => {
            if size < r.1 {
                return Ok(Value::FALSE);
            }
            let it = rec_iter(vm, &r)?;
            while let Some(v) = vm.iter_step(it)? {
                if o.map().find(MapData::norm(v)).is_none() {
                    vm.iter_close(it.0)?;
                    return Ok(Value::FALSE);
                }
            }
            return Ok(Value::TRUE);
        }
        _ => {
            if size <= r.1 {
                mine(vm, &mut |vm, k| {
                    ans = !has(vm, k)?;
                    Ok(!ans)
                })?;
                return Ok(Value::bool(ans));
            }
            let it = rec_iter(vm, &r)?;
            while let Some(v) = vm.iter_step(it)? {
                if o.map().find(MapData::norm(v)).is_some() {
                    vm.iter_close(it.0)?;
                    return Ok(Value::FALSE);
                }
            }
            return Ok(Value::TRUE);
        }
    }
    Ok(Value::obj(out))
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Map as usize];
    let c = ctor(
        vm,
        "Map",
        0,
        |vm, _, x| {
            let o = new_coll(vm, P::Map, Class::Map, "Map")?;
            let f = vm.intr.map_set;
            fill(vm, o, arg(x, 0), a::set, true, f)
        },
        P::Map,
    );
    species_getter(vm, c);
    vm.method(c, "groupBy", 2, |vm, _, x| {
        let g = object::group_by(vm, arg(x, 0), arg(x, 1), true)?;
        let mp = vm.protos[P::Map as usize];
        let o = vm.new_obj_with(Some(mp), Class::Map, Internal::Map(Box::default()));
        for (k, v) in g {
            let a = vm.new_array(v);
            o.map().set(k, Value::obj(a));
        }
        Ok(Value::obj(o))
    });
    vm.method(p, "get", 1, |vm, t, x| {
        Ok(this(vm, t, Class::Map, "Map.prototype.get")?.map().get(arg(x, 0)).unwrap_or(Value::UNDEF))
    });
    let f = vm.method(p, "set", 2, |vm, t, x| {
        let o = this(vm, t, Class::Map, "Map.prototype.set")?;
        o.map().set(arg(x, 0), arg(x, 1));
        vm.heap.allocated += 24;
        Ok(t)
    });
    vm.intr.map_set = Some(f);
    vm.method(p, "has", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::Map, "Map.prototype.has")?.map().get(arg(x, 0)).is_some()))
    });
    vm.method(p, "delete", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::Map, "Map.prototype.delete")?.map().delete(arg(x, 0))))
    });
    vm.method(p, "clear", 0, |vm, t, _| {
        this(vm, t, Class::Map, "Map.prototype.clear")?.map().clear();
        Ok(Value::UNDEF)
    });
    vm.method(p, "forEach", 1, |vm, t, x| {
        let o = this(vm, t, Class::Map, "Map.prototype.forEach")?;
        for_each(vm, o, x)
    });
    vm.method(p, "getOrInsert", 2, |vm, t, x| {
        let o = this(vm, t, Class::Map, "Map.prototype.getOrInsert")?;
        if let Some(v) = o.map().get(arg(x, 0)) {
            return Ok(v);
        }
        o.map().set(arg(x, 0), arg(x, 1));
        Ok(arg(x, 1))
    });
    vm.method(p, "getOrInsertComputed", 2, |vm, t, x| {
        let o = this(vm, t, Class::Map, "Map.prototype.getOrInsertComputed")?;
        if !vm.is_callable(arg(x, 1)) {
            return vm.type_err("callback is not a function");
        }
        if let Some(v) = o.map().get(x[0]) {
            return Ok(v);
        }
        let v = vm.call(x[1], Value::UNDEF, &[MapData::norm(x[0])])?;
        o.map().set(x[0], v);
        Ok(v)
    });
    vm.getter(p, "size", |vm, t, _| Ok(Value::from(this(vm, t, Class::Map, "get Map.prototype.size")?.map().size)));
    vm.method(p, "keys", 0, |vm, t, _| {
        let o = this(vm, t, Class::Map, "Map.prototype.keys")?;
        Ok(coll_iter(vm, o, P::MapIter, 4))
    });
    vm.method(p, "values", 0, |vm, t, _| {
        let o = this(vm, t, Class::Map, "Map.prototype.values")?;
        Ok(coll_iter(vm, o, P::MapIter, 5))
    });
    let e = vm.method(p, "entries", 0, |vm, t, _| {
        let o = this(vm, t, Class::Map, "Map.prototype.entries")?;
        Ok(coll_iter(vm, o, P::MapIter, 6))
    });
    let k = vm.sym.iterator.key;
    vm.define(p, k, Value::obj(e), WC);
    tag(vm, p, "Map");
    let ip = vm.protos[P::MapIter as usize];
    vm.method(ip, "next", 0, |vm, t, _| coll_next(vm, t, 4));
    tag(vm, ip, "Map Iterator");

    let p = vm.protos[P::Set as usize];
    let c = ctor(
        vm,
        "Set",
        0,
        |vm, _, x| {
            let o = new_coll(vm, P::Set, Class::Set, "Set")?;
            let f = vm.intr.set_add;
            fill(vm, o, arg(x, 0), a::add, false, f)
        },
        P::Set,
    );
    species_getter(vm, c);
    let f = vm.method(p, "add", 1, |vm, t, x| {
        let o = this(vm, t, Class::Set, "Set.prototype.add")?;
        let v = MapData::norm(arg(x, 0));
        o.map().set(v, v);
        vm.heap.allocated += 24;
        Ok(t)
    });
    vm.intr.set_add = Some(f);
    vm.method(p, "has", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::Set, "Set.prototype.has")?.map().get(arg(x, 0)).is_some()))
    });
    vm.method(p, "delete", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::Set, "Set.prototype.delete")?.map().delete(arg(x, 0))))
    });
    vm.method(p, "clear", 0, |vm, t, _| {
        this(vm, t, Class::Set, "Set.prototype.clear")?.map().clear();
        Ok(Value::UNDEF)
    });
    vm.method(p, "forEach", 1, |vm, t, x| {
        let o = this(vm, t, Class::Set, "Set.prototype.forEach")?;
        for_each(vm, o, x)
    });
    vm.getter(p, "size", |vm, t, _| Ok(Value::from(this(vm, t, Class::Set, "get Set.prototype.size")?.map().size)));
    let v = vm.method(p, "values", 0, |vm, t, _| {
        let o = this(vm, t, Class::Set, "Set.prototype.values")?;
        Ok(coll_iter(vm, o, P::SetIter, 7))
    });
    vm.define(p, a::keys, Value::obj(v), WC);
    vm.define(p, k, Value::obj(v), WC);
    vm.method(p, "entries", 0, |vm, t, _| {
        let o = this(vm, t, Class::Set, "Set.prototype.entries")?;
        Ok(coll_iter(vm, o, P::SetIter, 9))
    });
    vm.method(p, "union", 1, |vm, t, x| algebra(vm, t, x, 0));
    vm.method(p, "intersection", 1, |vm, t, x| algebra(vm, t, x, 1));
    vm.method(p, "difference", 1, |vm, t, x| algebra(vm, t, x, 2));
    vm.method(p, "symmetricDifference", 1, |vm, t, x| algebra(vm, t, x, 3));
    vm.method(p, "isSubsetOf", 1, |vm, t, x| algebra(vm, t, x, 4));
    vm.method(p, "isSupersetOf", 1, |vm, t, x| algebra(vm, t, x, 5));
    vm.method(p, "isDisjointFrom", 1, |vm, t, x| algebra(vm, t, x, 6));
    tag(vm, p, "Set");
    let ip = vm.protos[P::SetIter as usize];
    vm.method(ip, "next", 0, |vm, t, _| coll_next(vm, t, 7));
    tag(vm, ip, "Set Iterator");

    let p = vm.protos[P::WeakMap as usize];
    ctor(
        vm,
        "WeakMap",
        0,
        |vm, _, x| {
            let o = new_coll(vm, P::WeakMap, Class::WeakMap, "WeakMap")?;
            fill(vm, o, arg(x, 0), a::set, true, None)
        },
        P::WeakMap,
    );
    vm.method(p, "get", 1, |vm, t, x| {
        Ok(this(vm, t, Class::WeakMap, "WeakMap.prototype.get")?.map().get(arg(x, 0)).unwrap_or(Value::UNDEF))
    });
    vm.method(p, "set", 2, |vm, t, x| {
        let o = this(vm, t, Class::WeakMap, "WeakMap.prototype.set")?;
        if !weak_ok(arg(x, 0)) {
            let m = format!("Invalid value used as weak map key: {}", vm.inspect(arg(x, 0)));
            return vm.type_err(&m);
        }
        o.map().set(x[0], arg(x, 1));
        vm.heap.allocated += 24;
        Ok(t)
    });
    vm.method(p, "has", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::WeakMap, "WeakMap.prototype.has")?.map().get(arg(x, 0)).is_some()))
    });
    vm.method(p, "delete", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::WeakMap, "WeakMap.prototype.delete")?.map().delete(arg(x, 0))))
    });
    vm.method(p, "getOrInsert", 2, |vm, t, x| {
        let o = this(vm, t, Class::WeakMap, "WeakMap.prototype.getOrInsert")?;
        if !weak_ok(arg(x, 0)) {
            return vm.type_err("Invalid value used as weak map key");
        }
        if let Some(v) = o.map().get(x[0]) {
            return Ok(v);
        }
        o.map().set(x[0], arg(x, 1));
        Ok(arg(x, 1))
    });
    vm.method(p, "getOrInsertComputed", 2, |vm, t, x| {
        let o = this(vm, t, Class::WeakMap, "WeakMap.prototype.getOrInsertComputed")?;
        if !weak_ok(arg(x, 0)) {
            return vm.type_err("Invalid value used as weak map key");
        }
        if !vm.is_callable(arg(x, 1)) {
            return vm.type_err("callback is not a function");
        }
        if let Some(v) = o.map().get(x[0]) {
            return Ok(v);
        }
        let v = vm.call(x[1], Value::UNDEF, &[x[0]])?;
        o.map().set(x[0], v);
        Ok(v)
    });
    tag(vm, p, "WeakMap");
    let p = vm.protos[P::WeakSet as usize];
    ctor(
        vm,
        "WeakSet",
        0,
        |vm, _, x| {
            let o = new_coll(vm, P::WeakSet, Class::WeakSet, "WeakSet")?;
            fill(vm, o, arg(x, 0), a::add, false, None)
        },
        P::WeakSet,
    );
    vm.method(p, "add", 1, |vm, t, x| {
        let o = this(vm, t, Class::WeakSet, "WeakSet.prototype.add")?;
        if !weak_ok(arg(x, 0)) {
            return vm.type_err("Invalid value used in weak set");
        }
        o.map().set(x[0], Value::TRUE);
        vm.heap.allocated += 24;
        Ok(t)
    });
    vm.method(p, "has", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::WeakSet, "WeakSet.prototype.has")?.map().get(arg(x, 0)).is_some()))
    });
    vm.method(p, "delete", 1, |vm, t, x| {
        Ok(Value::bool(this(vm, t, Class::WeakSet, "WeakSet.prototype.delete")?.map().delete(arg(x, 0))))
    });
    tag(vm, p, "WeakSet");
    let p = vm.protos[P::WeakRef as usize];
    ctor(
        vm,
        "WeakRef",
        1,
        |vm, _, x| {
            if vm.nt.is_undef() {
                return vm.type_err("Constructor WeakRef requires 'new'");
            }
            if !weak_ok(arg(x, 0)) {
                return vm.type_err("WeakRef: target must be an object");
            }
            let nt = vm.nt;
            let o = vm.from_ctor(nt, P::WeakRef, Class::WeakRef, Internal::Prim(x[0]))?;
            vm.kept.push(x[0]);
            Ok(Value::obj(o))
        },
        P::WeakRef,
    );
    vm.method(p, "deref", 0, |vm, t, _| {
        let v = this(vm, t, Class::WeakRef, "WeakRef.prototype.deref")?.prim();
        vm.kept.push(v);
        Ok(v)
    });
    tag(vm, p, "WeakRef");
    let p = vm.protos[P::FinReg as usize];
    ctor(
        vm,
        "FinalizationRegistry",
        1,
        |vm, _, x| {
            if vm.nt.is_undef() {
                return vm.type_err("Constructor FinalizationRegistry requires 'new'");
            }
            if !vm.is_callable(arg(x, 0)) {
                return vm.type_err("FinalizationRegistry: cleanup must be callable");
            }
            let nt = vm.nt;
            let o = vm.from_ctor(nt, P::FinReg, Class::FinReg, Internal::Vals(Box::new(vec![x[0]])))?;
            vm.finreg.push(o);
            Ok(Value::obj(o))
        },
        P::FinReg,
    );
    vm.method(p, "register", 2, |vm, t, x| {
        let o = this(vm, t, Class::FinReg, "FinalizationRegistry.prototype.register")?;
        let (tg, h, tk) = (arg(x, 0), arg(x, 1), arg(x, 2));
        if !weak_ok(tg) || Vm::same_value(tg, h) {
            return vm.type_err("FinalizationRegistry.prototype.register: invalid target");
        }
        if !weak_ok(tk) && !tk.is_undef() {
            return vm.type_err("Invalid unregister token");
        }
        o.vals().extend([tg, h, tk]);
        Ok(Value::UNDEF)
    });
    vm.method(p, "unregister", 1, |vm, t, x| {
        let o = this(vm, t, Class::FinReg, "FinalizationRegistry.prototype.unregister")?;
        if !weak_ok(arg(x, 0)) {
            return vm.type_err("Invalid unregister token");
        }
        let v = o.vals();
        let mut i = 1;
        let mut any = false;
        while i < v.len() {
            if v[i + 2] == x[0] {
                v.drain(i..i + 3);
                any = true;
            } else {
                i += 3;
            }
        }
        Ok(Value::bool(any))
    });
    tag(vm, p, "FinalizationRegistry");
}
