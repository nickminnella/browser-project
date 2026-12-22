use super::*;

pub fn to_desc(vm: &mut Vm, v: Value) -> Res<Desc> {
    let Some(o) = v.to_obj() else {
        let m = format!("Property description must be an object: {}", vm.inspect(v));
        return vm.type_err(&m);
    };
    let mut d = Desc::default();
    for (k, b) in [(a::enumerable, E), (a::configurable, C)] {
        if vm.has(o, k)? {
            d.mask |= b;
            if vm.get(o, k)?.truthy() {
                d.bits |= b;
            }
        }
    }
    if vm.has(o, a::value)? {
        d.value = Some(vm.get(o, a::value)?);
    }
    if vm.has(o, a::writable)? {
        d.mask |= W;
        if vm.get(o, a::writable)?.truthy() {
            d.bits |= W;
        }
    }
    for (k, g) in [(a::get, true), (a::set, false)] {
        if vm.has(o, k)? {
            let f = vm.get(o, k)?;
            if !f.is_undef() && !vm.is_callable(f) {
                let m = format!("{} must be a function: {}", if g { "Getter" } else { "Setter" }, vm.inspect(f));
                return vm.type_err(&m);
            }
            if g {
                d.get = Some(f);
            } else {
                d.set = Some(f);
            }
        }
    }
    if d.is_acc() && (d.value.is_some() || d.mask & W != 0) {
        return vm
            .type_err("Invalid property descriptor. Cannot both specify accessors and a value or writable attribute");
    }
    Ok(d)
}
pub fn from_desc(vm: &mut Vm, p: Option<Prop>) -> Value {
    let Some(p) = p else { return Value::UNDEF };
    let o = vm.new_object();
    let f = p.flags();
    match p {
        Prop::Data(v, _) => {
            vm.add_prop(o, a::value, v, WEC);
            vm.add_prop(o, a::writable, Value::bool(f & W != 0), WEC);
        }
        Prop::Acc(g, s, _) => {
            vm.add_prop(o, a::get, g, WEC);
            vm.add_prop(o, a::set, s, WEC);
        }
    }
    vm.add_prop(o, a::enumerable, Value::bool(f & E != 0), WEC);
    vm.add_prop(o, a::configurable, Value::bool(f & C != 0), WEC);
    Value::obj(o)
}
fn define_props(vm: &mut Vm, o: Obj, ps: Value) -> Res<()> {
    let p = vm.to_object(ps)?;
    let mut ds = vec![];
    // Later getters can run the collector, so what was read so far is rooted.
    let mut keep = crate::gc::RVec::new();
    for k in vm.own_keys(p)? {
        if vm.get_own(p, k)?.is_some_and(|x| x.flags() & E != 0) {
            let v = vm.get(p, k)?;
            let d = to_desc(vm, v)?;
            keep.extend([d.value, d.get, d.set].into_iter().flatten());
            ds.push((k, d));
        }
    }
    for (k, d) in ds {
        vm.define_throw(o, k, d)?;
    }
    Ok(())
}
/// SetIntegrityLevel.
pub fn integrity(vm: &mut Vm, o: Obj, frozen: bool) -> Res<bool> {
    if !vm.prevent_ext(o)? {
        return Ok(false);
    }
    if !o.has(F_EXOTIC) {
        // Dense elements switch attributes as a group.
        if !o.elements.is_empty() {
            o.m().flags |= if frozen { F_FROZEN_EL } else { F_SEALED_EL };
        }
        if o.class == Class::Array && frozen {
            o.m().flags |= F_LEN_RO;
        }
        for i in 0..o.slots.len() {
            let e = o.shape.table().ents[i];
            if e.key == PropKey::NONE || vm.key_is_private(e.key) {
                continue;
            }
            let f = e.flags & !C & if frozen && e.flags & ACC == 0 { !W } else { !0 };
            if f != e.flags {
                vm.set_prop_flags(o, i, f);
            }
        }
        return Ok(true);
    }
    for k in vm.own_keys(o)? {
        let d = if !frozen {
            Desc { mask: C, ..Default::default() }
        } else {
            match vm.get_own(o, k)? {
                None => continue,
                Some(Prop::Acc(..)) => Desc { mask: C, ..Default::default() },
                _ => Desc { mask: C | W, ..Default::default() },
            }
        };
        vm.define_throw(o, k, d)?;
    }
    Ok(true)
}
fn test_integrity(vm: &mut Vm, o: Obj, frozen: bool) -> Res<bool> {
    if vm.is_extensible(o)? {
        return Ok(false);
    }
    for k in vm.own_keys(o)? {
        if let Some(p) = vm.get_own(o, k)? {
            if p.flags() & C != 0 || frozen && matches!(p, Prop::Data(_, f) if f & W != 0) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
fn list(vm: &mut Vm, v: Value, mode: u8) -> Res {
    let o = vm.to_object(v)?;
    let mut out = crate::gc::RVec::new();
    for k in vm.own_keys(o)? {
        if vm.key_is_sym(k) || vm.get_own(o, k)?.is_none_or(|p| p.flags() & E == 0) {
            continue;
        }
        let kv = if mode != 1 { vm.key_value(k) } else { Value::UNDEF };
        let x = match mode {
            0 => kv,
            1 => vm.get(o, k)?,
            _ => {
                let x = vm.get(o, k)?;
                Value::obj(vm.new_array(vec![kv, x]))
            }
        };
        out.push(x);
    }
    Ok(Value::obj(vm.new_array(out.clone())))
}
pub fn class_tag(vm: &mut Vm, t: Value) -> Res<String> {
    if t.is_undef() {
        return Ok("[object Undefined]".into());
    }
    if t.is_null() {
        return Ok("[object Null]".into());
    }
    let o = vm.to_object(t)?;
    let b = if vm.is_array(Value::obj(o))? {
        "Array"
    } else {
        match o.class {
            Class::Function => "Function",
            Class::Error => "Error",
            Class::Boolean => "Boolean",
            Class::Number => "Number",
            Class::String => "String",
            Class::Date => "Date",
            Class::RegExp => "RegExp",
            Class::Arguments => "Arguments",
            _ => {
                if o.callable() {
                    "Function"
                } else {
                    "Object"
                }
            }
        }
    };
    let k = vm.sym.to_string_tag.key;
    let s = vm.get(o, k)?;
    Ok(format!("[object {}]", if s.is_str() { s.as_str().to_rust() } else { b.into() }))
}
pub fn group_by(vm: &mut Vm, items: Value, f: Value, map: bool) -> Res<Vec<(Value, Vec<Value>)>> {
    if items.is_nullish() {
        return vm.type_err("groupBy called on null or undefined");
    }
    if !vm.is_callable(f) {
        return vm.type_err("callback is not a function");
    }
    let mut keep = crate::gc::RVec::new();
    let mut out: Vec<(Value, Vec<Value>)> = vec![];
    let mut i = 0;
    vm.for_each_iter(items, |vm, x| {
        let mut k = vm.call(f, Value::UNDEF, &[x, Value::num(i as f64)])?;
        i += 1;
        if map {
            k = MapData::norm(k);
        } else {
            let q = vm.to_key(k)?;
            k = vm.key_value(q);
        }
        keep.push(k);
        keep.push(x);
        match out.iter_mut().find(|e| Vm::same_value_zero(e.0, k)) {
            Some(e) => e.1.push(x),
            None => out.push((k, vec![x])),
        }
        Ok(())
    })?;
    Ok(out)
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Object as usize];
    let c = ctor(
        vm,
        "Object",
        1,
        |vm, _, x| {
            let nt = vm.nt;
            if !nt.is_undef() && nt != vm.callee {
                return Ok(Value::obj(vm.from_ctor(nt, P::Object, Class::Object, Internal::None)?));
            }
            if arg(x, 0).is_nullish() {
                Ok(Value::obj(vm.new_object()))
            } else {
                Ok(Value::obj(vm.to_object(x[0])?))
            }
        },
        P::Object,
    );
    vm.method(c, "assign", 2, |vm, _, x| {
        let t = vm.to_object(arg(x, 0))?;
        for s in x.iter().skip(1) {
            if s.is_nullish() {
                continue;
            }
            let o = vm.to_object(*s)?;
            for k in vm.own_keys(o)? {
                if vm.get_own(o, k)?.is_some_and(|p| p.flags() & E != 0) {
                    let v = vm.get(o, k)?;
                    vm.put(t, k, v)?;
                }
            }
        }
        Ok(Value::obj(t))
    });
    vm.method(c, "create", 2, |vm, _, x| {
        let p = arg(x, 0);
        if !p.is_obj() && !p.is_null() {
            let m = format!("Object prototype may only be an Object or null: {}", vm.inspect(p));
            return vm.type_err(&m);
        }
        let o = vm.new_obj_with(p.to_obj(), Class::Object, Internal::None);
        if !arg(x, 1).is_undef() {
            define_props(vm, o, x[1])?;
        }
        Ok(Value::obj(o))
    });
    vm.method(c, "defineProperty", 3, |vm, _, x| {
        let Some(o) = arg(x, 0).to_obj() else { return vm.type_err("Object.defineProperty called on non-object") };
        let k = vm.to_key(arg(x, 1))?;
        let d = to_desc(vm, arg(x, 2))?;
        vm.define_throw(o, k, d)?;
        Ok(x[0])
    });
    vm.method(c, "defineProperties", 2, |vm, _, x| {
        let Some(o) = arg(x, 0).to_obj() else { return vm.type_err("Object.defineProperties called on non-object") };
        define_props(vm, o, arg(x, 1))?;
        Ok(x[0])
    });
    vm.method(c, "entries", 1, |vm, _, x| list(vm, arg(x, 0), 2));
    vm.method(c, "keys", 1, |vm, _, x| list(vm, arg(x, 0), 0));
    vm.method(c, "values", 1, |vm, _, x| list(vm, arg(x, 0), 1));
    vm.method(c, "freeze", 1, |vm, _, x| {
        if let Some(o) = arg(x, 0).to_obj() {
            if o.class == Class::Typed && o.typed_len().unwrap_or(0) > 0 && !o.typed().buf.buf().fixed {
                return vm.type_err("Cannot freeze array buffer views with elements");
            }
            if !integrity(vm, o, true)? {
                return vm.type_err("Cannot freeze");
            }
        }
        Ok(arg(x, 0))
    });
    vm.method(c, "seal", 1, |vm, _, x| {
        if let Some(o) = arg(x, 0).to_obj() {
            if !integrity(vm, o, false)? {
                return vm.type_err("Cannot seal");
            }
        }
        Ok(arg(x, 0))
    });
    vm.method(c, "preventExtensions", 1, |vm, _, x| {
        if let Some(o) = arg(x, 0).to_obj() {
            if !vm.prevent_ext(o)? {
                return vm.type_err("Cannot prevent extensions");
            }
        }
        Ok(arg(x, 0))
    });
    vm.method(c, "isFrozen", 1, |vm, _, x| {
        Ok(Value::bool(match arg(x, 0).to_obj() {
            Some(o) => test_integrity(vm, o, true)?,
            None => true,
        }))
    });
    vm.method(c, "isSealed", 1, |vm, _, x| {
        Ok(Value::bool(match arg(x, 0).to_obj() {
            Some(o) => test_integrity(vm, o, false)?,
            None => true,
        }))
    });
    vm.method(c, "isExtensible", 1, |vm, _, x| {
        Ok(Value::bool(match arg(x, 0).to_obj() {
            Some(o) => vm.is_extensible(o)?,
            None => false,
        }))
    });
    vm.method(c, "fromEntries", 1, |vm, _, x| {
        if arg(x, 0).is_nullish() {
            return vm.type_err("undefined is not iterable");
        }
        let o = vm.new_object();
        let keep = Value::obj(o);
        vm.for_each_iter(x[0], |vm, e| {
            let Some(e) = e.to_obj() else {
                let m = format!("Iterator value {} is not an entry object", vm.inspect(e));
                return vm.type_err(&m);
            };
            let k = vm.get(e, PropKey::index(0))?;
            let v = vm.get(e, PropKey::index(1))?;
            let k = vm.to_key(k)?;
            vm.create_data(keep.as_obj(), k, v)?;
            Ok(())
        })?;
        Ok(keep)
    });
    vm.method(c, "getOwnPropertyDescriptor", 2, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        let k = vm.to_key(arg(x, 1))?;
        let p = vm.get_own(o, k)?;
        Ok(from_desc(vm, p))
    });
    vm.method(c, "getOwnPropertyDescriptors", 1, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        let r = vm.new_object();
        for k in vm.own_keys(o)? {
            if let Some(p) = vm.get_own(o, k)? {
                let d = from_desc(vm, Some(p));
                vm.create_data(r, k, d)?;
            }
        }
        Ok(Value::obj(r))
    });
    vm.method(c, "getOwnPropertyNames", 1, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        let v: Vec<Value> = vm
            .own_keys(o)?
            .into_iter()
            .filter(|k| !vm.key_is_sym(*k))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|k| vm.key_value(k))
            .collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(c, "getOwnPropertySymbols", 1, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        let v: Vec<Value> = vm
            .own_keys(o)?
            .into_iter()
            .filter(|k| vm.key_is_sym(*k))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|k| vm.key_value(k))
            .collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    vm.method(c, "getPrototypeOf", 1, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        Ok(vm.get_proto(o)?.map_or(Value::NULL, Value::obj))
    });
    vm.method(c, "setPrototypeOf", 2, |vm, _, x| {
        let (o, p) = (arg(x, 0), arg(x, 1));
        if o.is_nullish() {
            return vm.type_err("Object.setPrototypeOf called on null or undefined");
        }
        if !p.is_obj() && !p.is_null() {
            let m = format!("Object prototype may only be an Object or null: {}", vm.inspect(p));
            return vm.type_err(&m);
        }
        if let Some(o) = o.to_obj() {
            if !vm.set_proto(o, p.to_obj())? {
                return vm.type_err(if o.has(F_EXT) {
                    "Cyclic __proto__ value or immutable prototype"
                } else {
                    "#<Object> is not extensible"
                });
            }
        }
        Ok(o)
    });
    vm.method(c, "is", 2, |_, _, x| Ok(Value::bool(Vm::same_value(arg(x, 0), arg(x, 1)))));
    vm.method(c, "hasOwn", 2, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        let k = vm.to_key(arg(x, 1))?;
        Ok(Value::bool(vm.get_own(o, k)?.is_some()))
    });
    vm.method(c, "groupBy", 2, |vm, _, x| {
        let g = group_by(vm, arg(x, 0), arg(x, 1), false)?;
        let o = vm.new_obj_with(None, Class::Object, Internal::None);
        for (k, v) in g {
            let k = vm.to_key(k)?;
            let a = vm.new_array(v);
            vm.create_data(o, k, Value::obj(a))?;
        }
        Ok(Value::obj(o))
    });

    vm.method(p, "hasOwnProperty", 1, |vm, t, x| {
        let k = vm.to_key(arg(x, 0))?;
        let o = vm.to_object(t)?;
        Ok(Value::bool(vm.get_own(o, k)?.is_some()))
    });
    vm.method(p, "isPrototypeOf", 1, |vm, t, x| {
        let Some(v) = arg(x, 0).to_obj() else { return Ok(Value::FALSE) };
        let o = vm.to_object(t)?;
        let mut v = v;
        while let Some(q) = vm.get_proto(v)? {
            if q == o {
                return Ok(Value::TRUE);
            }
            v = q;
        }
        Ok(Value::FALSE)
    });
    vm.method(p, "propertyIsEnumerable", 1, |vm, t, x| {
        let k = vm.to_key(arg(x, 0))?;
        let o = vm.to_object(t)?;
        Ok(Value::bool(vm.get_own(o, k)?.is_some_and(|p| p.flags() & E != 0)))
    });
    let f = vm.method(p, "toString", 0, |vm, t, _| {
        let s = class_tag(vm, t)?;
        Ok(vm.str(&s))
    });
    vm.intr.obj_to_string = Some(f);
    vm.method(p, "toLocaleString", 0, |vm, t, _| vm.invoke(t, a::to_string, &[]));
    vm.method(p, "valueOf", 0, |vm, t, _| Ok(Value::obj(vm.to_object(t)?)));
    vm.accessor(
        p,
        a::proto,
        Some(|vm, t, _| {
            let o = vm.to_object(t)?;
            Ok(vm.get_proto(o)?.map_or(Value::NULL, Value::obj))
        }),
        Some(|vm, t, x| {
            if t.is_nullish() {
                return vm.type_err("Object.prototype.__proto__ called on null or undefined");
            }
            let p = arg(x, 0);
            if let (Some(o), true) = (t.to_obj(), p.is_obj() || p.is_null()) {
                if !vm.set_proto(o, p.to_obj())? {
                    return vm.type_err("Cyclic __proto__ value");
                }
            }
            Ok(Value::UNDEF)
        }),
    );
    macro_rules! legacy {
        ($n:expr, $g:expr) => {
            vm.method(p, $n, 2, |vm, t, x| {
                let o = vm.to_object(t)?;
                if !vm.is_callable(arg(x, 1)) {
                    return vm.type_err("Expecting function");
                }
                let k = vm.to_key(arg(x, 0))?;
                let f = Some(x[1]);
                let d = Desc {
                    get: if $g { f } else { None },
                    set: if $g { None } else { f },
                    mask: E | C,
                    bits: E | C,
                    value: None,
                };
                vm.define_throw(o, k, d)?;
                Ok(Value::UNDEF)
            });
        };
    }
    legacy!("__defineGetter__", true);
    legacy!("__defineSetter__", false);
    macro_rules! lookup {
        ($n:expr, $g:expr) => {
            vm.method(p, $n, 1, |vm, t, x| {
                let mut o = Some(vm.to_object(t)?);
                let k = vm.to_key(arg(x, 0))?;
                while let Some(q) = o {
                    match vm.get_own(q, k)? {
                        Some(Prop::Acc(g, s, _)) => return Ok(if $g { g } else { s }),
                        Some(_) => return Ok(Value::UNDEF),
                        None => o = vm.get_proto(q)?,
                    }
                }
                Ok(Value::UNDEF)
            });
        };
    }
    lookup!("__lookupGetter__", true);
    lookup!("__lookupSetter__", false);
}
