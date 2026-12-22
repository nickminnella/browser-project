//! Proxy and Reflect.
use super::*;
use crate::gc::RVec;

fn trap(vm: &mut Vm, o: Obj, k: PropKey) -> Res<(Obj, Value, Value)> {
    let Internal::Proxy(p) = &o.int else { unreachable!() };
    let (t, h) = **p;
    let n = vm.key_name(k);
    if h.is_null() {
        let m = format!("Cannot perform '{n}' on a proxy that has been revoked");
        return vm.type_err(&m);
    }
    vm.check_native_stack()?;
    let f = vm.get_method(h, k)?;
    Ok((t.as_obj(), h, f))
}
fn bad<T>(vm: &mut Vm, t: PropKey, k: PropKey, why: &str) -> Res<T> {
    let m = format!("'{}' on proxy: trap {why} for property '{}'", vm.key_name(t), vm.key_name(k));
    vm.type_err(&m)
}
fn bad0<T>(vm: &mut Vm, t: PropKey, why: &str) -> Res<T> {
    let m = format!("'{}' on proxy: {why}", vm.key_name(t));
    vm.type_err(&m)
}
/// IsCompatiblePropertyDescriptor against a possibly missing current property.
fn compatible(ext: bool, d: &Desc, cur: Option<Prop>) -> bool {
    let Some(c) = cur else { return ext };
    if c.flags() & C != 0 {
        return true;
    }
    if d.bits & d.mask & C != 0 || d.mask & E != 0 && (d.bits ^ c.flags()) & E != 0 {
        return false;
    }
    match c {
        Prop::Data(v, f) => {
            !d.is_acc() && (f & W != 0 || d.bits & d.mask & W == 0 && d.value.is_none_or(|x| Vm::same_value(x, v)))
        }
        Prop::Acc(g, s, _) => {
            d.value.is_none() && d.mask & W == 0 && d.get.is_none_or(|x| x == g) && d.set.is_none_or(|x| x == s)
        }
    }
}
pub fn get_own(vm: &mut Vm, o: Obj, k: PropKey) -> Res<Option<Prop>> {
    let (t, h, f) = trap(vm, o, a::get_own_pd)?;
    if f.is_undef() {
        return vm.get_own(t, k);
    }
    let kv = vm.key_value(k);
    let r = vm.call(f, h, &[Value::obj(t), kv])?;
    let tp = vm.get_own(t, k)?;
    if r.is_undef() {
        let Some(p) = tp else { return Ok(None) };
        if p.flags() & C == 0 {
            return bad(vm, a::get_own_pd, k, "returned undefined for a non-configurable property");
        }
        if !vm.is_extensible(t)? {
            return bad(vm, a::get_own_pd, k, "returned undefined on a non-extensible target");
        }
        return Ok(None);
    }
    if !r.is_obj() {
        return bad(vm, a::get_own_pd, k, "returned neither object nor undefined");
    }
    let ext = vm.is_extensible(t)?;
    let mut d = object::to_desc(vm, r)?;
    if !d.is_acc() && d.value.is_none() {
        d.value = Some(Value::UNDEF);
    }
    d.mask |= if d.is_acc() { E | C } else { WEC };
    if !compatible(ext, &d, tp) {
        return bad(vm, a::get_own_pd, k, "returned an incompatible descriptor");
    }
    if d.bits & C == 0 {
        match tp {
            None => return bad(vm, a::get_own_pd, k, "reported non-configurability for a missing property"),
            Some(p) => {
                if p.flags() & C != 0 || matches!(p, Prop::Data(_, f) if f & W != 0 && d.bits & W == 0) {
                    return bad(vm, a::get_own_pd, k, "reported non-configurability for a configurable property");
                }
            }
        }
    }
    Ok(Some(if d.is_acc() {
        Prop::Acc(d.get.unwrap_or(Value::UNDEF), d.set.unwrap_or(Value::UNDEF), d.bits & (E | C))
    } else {
        Prop::Data(d.value.unwrap(), d.bits & WEC)
    }))
}
fn partial_desc(vm: &mut Vm, d: &Desc) -> Value {
    let o = vm.new_object();
    if let Some(v) = d.value {
        vm.add_prop(o, a::value, v, WEC);
    }
    if d.mask & W != 0 {
        vm.add_prop(o, a::writable, Value::bool(d.bits & W != 0), WEC);
    }
    if let Some(v) = d.get {
        vm.add_prop(o, a::get, v, WEC);
    }
    if let Some(v) = d.set {
        vm.add_prop(o, a::set, v, WEC);
    }
    if d.mask & E != 0 {
        vm.add_prop(o, a::enumerable, Value::bool(d.bits & E != 0), WEC);
    }
    if d.mask & C != 0 {
        vm.add_prop(o, a::configurable, Value::bool(d.bits & C != 0), WEC);
    }
    Value::obj(o)
}
pub fn define(vm: &mut Vm, o: Obj, k: PropKey, d: Desc) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::define_property)?;
    if f.is_undef() {
        return vm.define_own(t, k, d);
    }
    let (kv, dv) = (vm.key_value(k), partial_desc(vm, &d));
    if !vm.call(f, h, &[Value::obj(t), kv, dv])?.truthy() {
        return Ok(false);
    }
    let tp = vm.get_own(t, k)?;
    let ext = vm.is_extensible(t)?;
    let nc = d.mask & C != 0 && d.bits & C == 0;
    match tp {
        None => {
            if !ext || nc {
                return bad(
                    vm,
                    a::define_property,
                    k,
                    "returned truish for adding a property that the target does not allow",
                );
            }
        }
        Some(p) => {
            if !compatible(ext, &d, tp)
                || nc && p.flags() & C != 0
                || matches!(p, Prop::Data(_, f) if f & (C | W) == W && d.mask & W != 0 && d.bits & W == 0)
            {
                return bad(vm, a::define_property, k, "returned truish for an incompatible property descriptor");
            }
        }
    }
    Ok(true)
}
pub fn get_proto(vm: &mut Vm, o: Obj) -> Res<Option<Obj>> {
    let (t, h, f) = trap(vm, o, a::get_proto_of)?;
    if f.is_undef() {
        return vm.get_proto(t);
    }
    let r = vm.call(f, h, &[Value::obj(t)])?;
    if !r.is_obj() && !r.is_null() {
        return bad0(vm, a::get_proto_of, "trap returned neither object nor null");
    }
    if !vm.is_extensible(t)? && vm.get_proto(t)? != r.to_obj() {
        return bad0(
            vm,
            a::get_proto_of,
            "proxy target is non-extensible but the trap did not return its actual prototype",
        );
    }
    Ok(r.to_obj())
}
pub fn set_proto(vm: &mut Vm, o: Obj, p: Option<Obj>) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::set_proto_of)?;
    if f.is_undef() {
        return vm.set_proto(t, p);
    }
    if !vm.call(f, h, &[Value::obj(t), p.map_or(Value::NULL, Value::obj)])?.truthy() {
        return Ok(false);
    }
    if !vm.is_extensible(t)? && vm.get_proto(t)? != p {
        return bad0(
            vm,
            a::set_proto_of,
            "trap returned truish for setting a new prototype on the non-extensible proxy target",
        );
    }
    Ok(true)
}
pub fn is_ext(vm: &mut Vm, o: Obj) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::is_extensible)?;
    if f.is_undef() {
        return vm.is_extensible(t);
    }
    let r = vm.call(f, h, &[Value::obj(t)])?.truthy();
    if r != vm.is_extensible(t)? {
        return bad0(vm, a::is_extensible, "trap result does not reflect extensibility of proxy target");
    }
    Ok(r)
}
pub fn prevent_ext(vm: &mut Vm, o: Obj) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::prevent_ext)?;
    if f.is_undef() {
        return vm.prevent_ext(t);
    }
    let r = vm.call(f, h, &[Value::obj(t)])?.truthy();
    if r && vm.is_extensible(t)? {
        return bad0(vm, a::prevent_ext, "trap returned truish but the proxy target is extensible");
    }
    Ok(r)
}
pub fn has(vm: &mut Vm, o: Obj, k: PropKey) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::has)?;
    if f.is_undef() {
        return vm.has(t, k);
    }
    let kv = vm.key_value(k);
    let r = vm.call(f, h, &[Value::obj(t), kv])?.truthy();
    if !r {
        if let Some(p) = vm.get_own(t, k)? {
            if p.flags() & C == 0 || !vm.is_extensible(t)? {
                return bad(vm, a::has, k, "returned falsish");
            }
        }
    }
    Ok(r)
}
pub fn get(vm: &mut Vm, o: Obj, k: PropKey, recv: Value) -> Res {
    let (t, h, f) = trap(vm, o, a::get)?;
    if f.is_undef() {
        return vm.get_recv(t, k, recv);
    }
    let kv = vm.key_value(k);
    let v = vm.call(f, h, &[Value::obj(t), kv, recv])?;
    match vm.get_own(t, k)? {
        Some(Prop::Data(w, f)) if f & (W | C) == 0 && !Vm::same_value(v, w) => {
            bad(vm, a::get, k, "returned a different value than the read-only target property")
        }
        Some(Prop::Acc(g, _, f)) if f & C == 0 && g.is_undef() && !v.is_undef() => {
            bad(vm, a::get, k, "returned a value although the target accessor has no getter")
        }
        _ => Ok(v),
    }
}
pub fn set(vm: &mut Vm, o: Obj, k: PropKey, v: Value, recv: Value) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::set)?;
    if f.is_undef() {
        return vm.set_recv(t, k, v, recv);
    }
    let kv = vm.key_value(k);
    if !vm.call(f, h, &[Value::obj(t), kv, v, recv])?.truthy() {
        return Ok(false);
    }
    match vm.get_own(t, k)? {
        Some(Prop::Data(w, f)) if f & (W | C) == 0 && !Vm::same_value(v, w) => {
            bad(vm, a::set, k, "returned truish although the target property is read-only")
        }
        Some(Prop::Acc(_, s, f)) if f & C == 0 && s.is_undef() => {
            bad(vm, a::set, k, "returned truish although the target accessor has no setter")
        }
        _ => Ok(true),
    }
}
pub fn delete(vm: &mut Vm, o: Obj, k: PropKey) -> Res<bool> {
    let (t, h, f) = trap(vm, o, a::delete_property)?;
    if f.is_undef() {
        return vm.delete(t, k);
    }
    let kv = vm.key_value(k);
    if !vm.call(f, h, &[Value::obj(t), kv])?.truthy() {
        return Ok(false);
    }
    if let Some(p) = vm.get_own(t, k)? {
        if p.flags() & C == 0 || !vm.is_extensible(t)? {
            return bad(vm, a::delete_property, k, "returned truish");
        }
    }
    Ok(true)
}
pub fn own_keys(vm: &mut Vm, o: Obj) -> Res<Vec<PropKey>> {
    let (t, h, f) = trap(vm, o, a::own_keys)?;
    if f.is_undef() {
        return vm.own_keys(t);
    }
    let r = vm.call(f, h, &[Value::obj(t)])?;
    let l = vm.list_from(r)?;
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    for v in l.iter() {
        if !v.is_str() && !v.is_sym() {
            return bad0(vm, a::own_keys, "trap result contains a non-string, non-symbol value");
        }
        let k = vm.to_key(*v)?;
        if !seen.insert(k.0) {
            return bad0(vm, a::own_keys, "trap returned duplicate entries");
        }
        out.push(k);
    }
    let ext = vm.is_extensible(t)?;
    let tk = vm.own_keys(t)?;
    let mut n = 0;
    for k in tk {
        let nc = vm.get_own(t, k)?.is_some_and(|p| p.flags() & C == 0);
        if seen.contains(&k.0) {
            n += 1;
        } else if nc || !ext {
            let m = format!("trap result did not include '{}'", vm.key_name(k));
            return bad0(vm, a::own_keys, &m);
        }
    }
    if !ext && n != out.len() {
        return bad0(vm, a::own_keys, "trap returned extra keys but proxy target is non-extensible");
    }
    Ok(out)
}
pub fn call(vm: &mut Vm, o: Obj, this: Value, args: &[Value], nt: Option<Value>) -> Res {
    let (t, h, f) = trap(vm, o, if nt.is_some() { a::construct } else { a::apply })?;
    let Some(nt) = nt else {
        if f.is_undef() {
            return vm.call(Value::obj(t), this, args);
        }
        let l = vm.new_array(args.to_vec());
        return vm.call(f, h, &[Value::obj(t), this, Value::obj(l)]);
    };
    if f.is_undef() {
        return vm.construct(Value::obj(t), args, Some(nt));
    }
    let l = vm.new_array(args.to_vec());
    let r = vm.call(f, h, &[Value::obj(t), Value::obj(l), nt])?;
    if !r.is_obj() {
        return bad0(vm, a::construct, "trap returned a non-object");
    }
    Ok(r)
}
fn create(vm: &mut Vm, x: &[Value]) -> Res<Obj> {
    let (Some(t), Some(_)) = (arg(x, 0).to_obj(), arg(x, 1).to_obj()) else {
        return vm.type_err("Cannot create proxy with a non-object as target or handler");
    };
    let mut o = vm.new_obj_with(None, Class::Proxy, Internal::Proxy(Box::new((x[0], x[1]))));
    o.flags |= F_EXOTIC | t.flags & (F_CALLABLE | F_CTOR);
    Ok(o)
}
pub fn init(vm: &mut Vm) {
    let c = vm.func("Proxy", 2, |vm, _, x| {
        if vm.nt.is_undef() {
            return vm.type_err("Constructor Proxy requires 'new'");
        }
        Ok(Value::obj(create(vm, x)?))
    });
    c.m().flags |= F_CTOR;
    let g = vm.global;
    let k = vm.intern("Proxy");
    vm.define(g, k, Value::obj(c), WC);
    vm.method(c, "revocable", 2, |vm, _, x| {
        let p = create(vm, x)?;
        let r = vm.native_fn(
            a::empty,
            0,
            |vm, _, _| {
                let d = vm.callee.as_obj().native();
                if let Some(p) = d.data[0].to_obj() {
                    p.m().int = Internal::Proxy(Box::new((Value::NULL, Value::NULL)));
                    d.data[0] = Value::NULL;
                }
                Ok(Value::UNDEF)
            },
            vec![Value::obj(p)],
        );
        let o = vm.new_object();
        vm.add_prop(o, a::proxy, Value::obj(p), WEC);
        vm.add_prop(o, a::revoke, Value::obj(r), WEC);
        Ok(Value::obj(o))
    });
    let r = vm.new_object();
    let k = vm.intern("Reflect");
    vm.define(g, k, Value::obj(r), WC);
    tag(vm, r, "Reflect");
    fn tgt(vm: &mut Vm, x: &[Value], n: &str) -> Res<Obj> {
        match arg(x, 0).to_obj() {
            Some(o) => Ok(o),
            None => {
                let m = format!("Reflect.{n} called on non-object");
                vm.type_err(&m)
            }
        }
    }
    vm.method(r, "apply", 3, |vm, _, x| {
        if !vm.is_callable(arg(x, 0)) {
            return vm.type_err("Function.prototype.apply was called on a non-function");
        }
        let l = vm.list_from(arg(x, 2))?;
        vm.call(x[0], arg(x, 1), &l)
    });
    vm.method(r, "construct", 2, |vm, _, x| {
        if !vm.is_ctor(arg(x, 0)) {
            let m = format!("{} is not a constructor", vm.inspect(arg(x, 0)));
            return vm.type_err(&m);
        }
        let nt = if x.len() > 2 { x[2] } else { x[0] };
        if !vm.is_ctor(nt) {
            let m = format!("{} is not a constructor", vm.inspect(nt));
            return vm.type_err(&m);
        }
        let l: RVec = vm.list_from(arg(x, 1))?;
        vm.construct(x[0], &l, Some(nt))
    });
    vm.method(r, "defineProperty", 3, |vm, _, x| {
        let o = tgt(vm, x, "defineProperty")?;
        let k = vm.to_key(arg(x, 1))?;
        let d = object::to_desc(vm, arg(x, 2))?;
        Ok(Value::bool(vm.define_own(o, k, d)?))
    });
    vm.method(r, "deleteProperty", 2, |vm, _, x| {
        let o = tgt(vm, x, "deleteProperty")?;
        let k = vm.to_key(arg(x, 1))?;
        Ok(Value::bool(vm.delete(o, k)?))
    });
    vm.method(r, "get", 2, |vm, _, x| {
        let o = tgt(vm, x, "get")?;
        let k = vm.to_key(arg(x, 1))?;
        vm.get_recv(o, k, if x.len() > 2 { x[2] } else { x[0] })
    });
    vm.method(r, "getOwnPropertyDescriptor", 2, |vm, _, x| {
        let o = tgt(vm, x, "getOwnPropertyDescriptor")?;
        let k = vm.to_key(arg(x, 1))?;
        let p = vm.get_own(o, k)?;
        Ok(object::from_desc(vm, p))
    });
    vm.method(r, "getPrototypeOf", 1, |vm, _, x| {
        let o = tgt(vm, x, "getPrototypeOf")?;
        Ok(vm.get_proto(o)?.map_or(Value::NULL, Value::obj))
    });
    vm.method(r, "has", 2, |vm, _, x| {
        let o = tgt(vm, x, "has")?;
        let k = vm.to_key(arg(x, 1))?;
        Ok(Value::bool(vm.has(o, k)?))
    });
    vm.method(r, "isExtensible", 1, |vm, _, x| {
        let o = tgt(vm, x, "isExtensible")?;
        Ok(Value::bool(vm.is_extensible(o)?))
    });
    vm.method(r, "ownKeys", 1, |vm, _, x| {
        let o = tgt(vm, x, "ownKeys")?;
        let k = vm.own_keys(o)?;
        let v = k.into_iter().map(|k| vm.key_value(k)).collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(r, "preventExtensions", 1, |vm, _, x| {
        let o = tgt(vm, x, "preventExtensions")?;
        Ok(Value::bool(vm.prevent_ext(o)?))
    });
    vm.method(r, "set", 3, |vm, _, x| {
        let o = tgt(vm, x, "set")?;
        let k = vm.to_key(arg(x, 1))?;
        Ok(Value::bool(vm.set_recv(o, k, arg(x, 2), if x.len() > 3 { x[3] } else { x[0] })?))
    });
    vm.method(r, "setPrototypeOf", 2, |vm, _, x| {
        let o = tgt(vm, x, "setPrototypeOf")?;
        let p = arg(x, 1);
        if !p.is_obj() && !p.is_null() {
            return vm.type_err("Object prototype may only be an Object or null");
        }
        Ok(Value::bool(vm.set_proto(o, p.to_obj())?))
    });
}
