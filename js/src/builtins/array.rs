use super::*;
use crate::gc::RVec;

fn make(vm: &mut Vm, n: f64) -> Res<Obj> {
    if n > 4294967295.0 {
        return vm.range_err("Invalid array length");
    }
    let mut a = vm.new_array(vec![]);
    a.alen = n as u32;
    Ok(a)
}
/// ArraySpeciesCreate.
fn species_new(vm: &mut Vm, o: Obj, n: f64) -> Res<Obj> {
    if !vm.is_array(Value::obj(o))? {
        return make(vm, n);
    }
    let mut c = vm.get(o, a::constructor)?;
    if let Some(x) = c.to_obj().filter(|x| x.is_ctor()) {
        if vm.foreign_array(x)? {
            c = Value::UNDEF;
        }
    }
    if let Some(x) = c.to_obj() {
        let k = vm.sym.species.key;
        c = vm.get(x, k)?;
        if c.is_null() {
            c = Value::UNDEF;
        }
    }
    if c.is_undef() || c.to_obj() == vm.intr.array {
        return make(vm, n);
    }
    if !vm.is_ctor(c) {
        return vm.type_err("object.constructor[Symbol.species] is not a constructor");
    }
    Ok(vm.construct(c, &[Value::num(n)], None)?.as_obj())
}
/// Dense plain array whose elements can be used directly.
#[inline]
pub(crate) fn dense(o: Obj) -> bool {
    o.class == Class::Array
        && !o.has(F_SPARSE | F_EXOTIC | F_FROZEN_EL | F_SEALED_EL | F_LEN_RO)
        && o.has(F_EXT)
        && o.elements.len() == o.alen as usize
}
fn full(o: Obj) -> bool {
    dense(o) && !o.elements.iter().any(|e| e.is_empty())
}
/// A new array without elements or special attributes.
fn fresh(o: Obj) -> bool {
    o.class == Class::Array
        && !o.has(F_SPARSE | F_EXOTIC | F_FROZEN_EL | F_SEALED_EL | F_LEN_RO)
        && o.has(F_EXT)
        && o.elements.is_empty()
}
fn cb(vm: &mut Vm, f: Value) -> Res<()> {
    if vm.is_callable(f) {
        return Ok(());
    }
    let m = format!("{} is not a function", vm.inspect(f));
    vm.type_err(&m)
}
#[inline]
fn at(vm: &mut Vm, o: Obj, i: f64) -> Res {
    if let Some(v) = o.elements.get(i as usize) {
        if !v.is_empty() && !o.has(F_EXOTIC) {
            return Ok(*v);
        }
    }
    let k = vm.idx_key(i);
    vm.get(o, k)
}
fn put_at(vm: &mut Vm, o: Obj, i: f64, v: Value) -> Res<()> {
    let k = vm.idx_key(i);
    vm.put(o, k, v)
}
fn set_len(vm: &mut Vm, o: Obj, n: f64) -> Res<()> {
    vm.put(o, a::length, Value::num(n))
}

/// Shared driver for forEach/map/filter/some/every/find*.
fn each(
    vm: &mut Vm,
    t: Value,
    x: &[Value],
    skip_holes: bool,
    rev: bool,
    mut f: impl FnMut(&mut Vm, f64, Value, Value) -> Res<bool>,
) -> Res<()> {
    let o = vm.to_object(t)?;
    let n = vm.length_of(o)?;
    let g = arg(x, 0);
    cb(vm, g)?;
    let this = arg(x, 1);
    let ov = Value::obj(o);
    let mut i = if rev { n - 1.0 } else { 0.0 };
    while i >= 0.0 && i < n {
        let direct = if o.has(F_EXOTIC) { None } else { o.elements.get(i as usize).copied().filter(|v| !v.is_empty()) };
        let v = match direct {
            Some(v) => v,
            None => {
                let k = vm.idx_key(i);
                if skip_holes && !vm.has(o, k)? {
                    i += if rev { -1.0 } else { 1.0 };
                    continue;
                }
                vm.get(o, k)?
            }
        };
        let r = vm.call(g, this, &[v, Value::num(i), ov])?;
        if f(vm, i, v, r)? {
            break;
        }
        i += if rev { -1.0 } else { 1.0 };
    }
    Ok(())
}
fn reduce(vm: &mut Vm, t: Value, x: &[Value], rev: bool) -> Res {
    let o = vm.to_object(t)?;
    let n = vm.length_of(o)?;
    let g = arg(x, 0);
    cb(vm, g)?;
    let mut acc = if x.len() > 1 { Some(x[1]) } else { None };
    let mut i = 0.0;
    while i < n {
        let j = if rev { n - 1.0 - i } else { i };
        i += 1.0;
        let k = vm.idx_key(j);
        if !vm.has(o, k)? {
            continue;
        }
        let v = vm.get(o, k)?;
        acc = Some(match acc {
            None => v,
            Some(a) => vm.call(g, Value::UNDEF, &[a, v, Value::num(j), Value::obj(o)])?,
        });
    }
    match acc {
        Some(v) => Ok(v),
        None => vm.type_err("Reduce of empty array with no initial value"),
    }
}
/// Stable merge sort that survives throwing comparators.
pub fn merge_sort(vm: &mut Vm, v: &mut RVec, f: Value) -> Res<()> {
    let n = v.len();
    if n < 2 {
        return Ok(());
    }
    if f.is_undef() {
        // Default order compares strings; numbers are formatted once.
        if v.iter().all(|x| x.is_str()) {
            v.sort_by(|a, b| a.as_str().view().cmp(b.as_str().view()));
            return Ok(());
        }
        let mut ks: Vec<(Vec<u16>, Value)> = Vec::with_capacity(n);
        for i in 0..n {
            let x = v[i];
            ks.push((vm.to_str(x)?.view().iter().collect(), x));
        }
        ks.sort_by(|a, b| a.0.cmp(&b.0));
        for (i, k) in ks.into_iter().enumerate() {
            v[i] = k.1;
        }
        return Ok(());
    }
    let less_eq = |vm: &mut Vm, a: Value, b: Value| -> Res<bool> {
        let r = vm.call(f, Value::UNDEF, &[a, b])?;
        let r = vm.to_num(r)?;
        Ok(!(r > 0.0))
    };
    let mut w = 8.min(n);
    for s in (0..n).step_by(w) {
        for i in s + 1..(s + w).min(n) {
            let x = v[i];
            let mut j = i;
            while j > s && !less_eq(vm, v[j - 1], x)? {
                v[j] = v[j - 1];
                j -= 1;
                v[j] = x;
            }
        }
    }
    let mut tmp = RVec::from(v.clone());
    while w < n {
        for s in (0..n).step_by(2 * w) {
            let (m, e) = ((s + w).min(n), (s + 2 * w).min(n));
            let (mut i, mut j) = (s, m);
            for k in s..e {
                if i < m && (j >= e || less_eq(vm, v[i], v[j])?) {
                    tmp[k] = v[i];
                    i += 1;
                } else {
                    tmp[k] = v[j];
                    j += 1;
                }
            }
        }
        for i in 0..n {
            v[i] = tmp[i];
        }
        w *= 2;
    }
    Ok(())
}
/// Appends to `out` from index `at` on.
fn flatten(vm: &mut Vm, out: Obj, at: &mut f64, src: Obj, n: f64, depth: f64, f: Option<(Value, Value)>) -> Res<()> {
    vm.check_native_stack()?;
    let mut i = 0.0;
    while i < n {
        let k = vm.idx_key(i);
        if vm.has(src, k)? {
            let mut v = vm.get(src, k)?;
            if let Some((g, t)) = f {
                v = vm.call(g, t, &[v, Value::num(i), Value::obj(src)])?;
            }
            if depth > 0.0 && vm.is_array(v)? {
                let n = vm.length_of(v.as_obj())?;
                flatten(vm, out, at, v.as_obj(), n, depth - 1.0, None)?;
            } else {
                let k = vm.idx_key(*at);
                vm.create_data_throw(out, k, v)?;
                *at += 1.0;
            }
        }
        i += 1.0;
    }
    Ok(())
}
pub fn join(vm: &mut Vm, o: Obj, sep: &str, n: f64, locale: bool) -> Res {
    if vm.roots.contains(&Value::obj(o)) {
        return Ok(vm.str(""));
    }
    vm.roots.push(Value::obj(o));
    let r = (|| {
        let mut wide = false;
        let mut buf: Vec<u16> = vec![];
        let s16: Vec<u16> = sep.encode_utf16().collect();
        let mut i = 0.0;
        while i < n {
            if i > 0.0 {
                buf.extend_from_slice(&s16);
            }
            let v = at(vm, o, i)?;
            if !v.is_nullish() {
                let v = if locale {
                    let k = vm.intern("toLocaleString");
                    vm.invoke(v, k, &[])?
                } else {
                    v
                };
                let s = vm.to_str(v)?;
                match s.view() {
                    View::L(a) => buf.extend(a.iter().map(|c| *c as u16)),
                    View::W(a) => {
                        wide = true;
                        buf.extend_from_slice(a)
                    }
                }
            }
            if buf.len() > 536870888 {
                return vm.range_err("Invalid string length");
            }
            i += 1.0;
        }
        let _ = wide;
        Ok(vm.str16(buf))
    })();
    vm.roots.pop();
    r
}
/// kind: 0 keys, 1 values, 2 entries
fn iter(vm: &mut Vm, t: Value, kind: u8) -> Res {
    let o = vm.to_object(t)?;
    let p = vm.protos[P::ArrayIter as usize];
    Ok(Value::obj(vm.new_obj_with(
        Some(p),
        Class::Iter,
        Internal::Iter(Box::new(IterData { kind, src: Value::obj(o), i: 0, epoch: 0, extra: vec![] })),
    )))
}
fn iter_next(vm: &mut Vm, t: Value, _: &[Value]) -> Res {
    let Some(o) = t.to_obj().filter(|o| o.class == Class::Iter && matches!(&o.int, Internal::Iter(d) if d.kind < 3))
    else {
        return vm.type_err("next method called on incompatible receiver");
    };
    let d = o.iter();
    let i = d.i;
    let Some(s) = d.src.to_obj() else { return Ok(vm.iter_result(Value::UNDEF, true)) };
    let n = if s.class == Class::Typed {
        match s.typed_len() {
            Some(n) => n as f64,
            None => return vm.type_err("Cannot perform %ArrayIteratorPrototype%.next on a detached ArrayBuffer"),
        }
    } else {
        vm.length_of(s)?
    };
    if i as f64 >= n {
        d.src = Value::UNDEF;
        return Ok(vm.iter_result(Value::UNDEF, true));
    }
    d.i = i + 1;
    let v = match d.kind {
        0 => Value::from(i),
        1 => at(vm, s, i as f64)?,
        _ => {
            let v = at(vm, s, i as f64)?;
            Value::obj(vm.new_array(vec![Value::from(i), v]))
        }
    };
    Ok(vm.iter_result(v, false))
}
fn splice_range(vm: &mut Vm, x: &[Value], n: f64) -> Res<(f64, f64)> {
    let s = vm.rel_index(arg(x, 0), n, 0.0)?;
    let d = if x.is_empty() {
        0.0
    } else if x.len() == 1 {
        n - s
    } else {
        vm.to_integer(x[1])?.clamp(0.0, n - s)
    };
    Ok((s, d))
}
fn index_of(vm: &mut Vm, t: Value, x: &[Value], includes: bool) -> Res {
    let o = vm.to_object(t)?;
    let n = vm.length_of(o)?;
    let none = if includes { Value::FALSE } else { Value::int(-1) };
    if n == 0.0 {
        return Ok(none);
    }
    let k = vm.to_integer(arg(x, 1))?;
    let mut i = if k < 0.0 { (n + k).max(0.0) } else { k };
    let v = arg(x, 0);
    while i < n {
        if includes {
            if Vm::same_value_zero(at(vm, o, i)?, v) {
                return Ok(Value::TRUE);
            }
        } else {
            let k = vm.idx_key(i);
            if (i as usize) < o.elements.len() && !o.has(F_EXOTIC) && !o.elements[i as usize].is_empty()
                || vm.has(o, k)?
            {
                let e = at(vm, o, i)?;
                if Vm::strict_eq(e, v) {
                    return Ok(Value::num(i));
                }
            } else if o.class == Class::Array
                && !o.has(F_SPARSE)
                && i as usize >= o.elements.len()
                && o.alen <= 0x7FFF_FFFF
                && !vm.protos[P::Array as usize].has(F_SPARSE)
            {
                break;
            }
        }
        i += 1.0;
    }
    Ok(none)
}
fn new_len(vm: &mut Vm, n: f64) -> Res<()> {
    if n > 4294967295.0 {
        vm.range_err("Invalid array length")
    } else {
        Ok(())
    }
}

pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Array as usize];
    let c = ctor(
        vm,
        "Array",
        1,
        |vm, _, x| {
            let nt = if vm.nt.is_undef() { vm.callee } else { vm.nt };
            let pr = vm.proto_from_ctor(nt, P::Array)?;
            let mut o = vm.new_array(vec![]);
            if o.shape.proto != Some(pr) {
                o.shape = vm.root_shape(Some(pr));
            }
            if x.len() == 1 && x[0].is_num() {
                let n = x[0].as_num();
                if n < 0.0 || n > 4294967295.0 || n.trunc() != n {
                    return vm.range_err("Invalid array length");
                }
                o.alen = n as u32;
                if n <= 100000.0 {
                    o.elements = vec![Value::EMPTY; n as usize];
                    vm.heap.allocated += n as usize * 8;
                }
            } else {
                o.elements = x.to_vec();
                o.alen = x.len() as u32;
            }
            Ok(Value::obj(o))
        },
        P::Array,
    );
    vm.intr.array = Some(c);
    species_getter(vm, c);
    vm.method(c, "isArray", 1, |vm, _, x| Ok(Value::bool(vm.is_array(arg(x, 0))?)));
    vm.method(c, "of", 0, |vm, t, x| {
        let o = if vm.is_ctor(t) && t.to_obj() != vm.intr.array {
            vm.construct(t, &[Value::from(x.len())], None)?.as_obj()
        } else {
            return Ok(Value::obj(vm.new_array(x.to_vec())));
        };
        for (i, v) in x.iter().enumerate() {
            vm.create_data_throw(o, PropKey::index(i as u32), *v)?;
        }
        set_len(vm, o, x.len() as f64)?;
        Ok(Value::obj(o))
    });
    vm.method(c, "from", 1, |vm, t, x| {
        let (items, f, this) = (arg(x, 0), arg(x, 1), arg(x, 2));
        if !f.is_undef() {
            cb(vm, f)?;
        }
        let k = vm.sym.iterator.key;
        let m = vm.get_method(items, k)?;
        let ct = vm.is_ctor(t) && t.to_obj() != vm.intr.array;
        if !m.is_undef() {
            let o = if ct { vm.construct(t, &[], None)?.as_obj() } else { vm.new_array(vec![]) };
            let it = vm.iter_from(items, m)?;
            let mut i = 0.0;
            while let Some(v) = vm.iter_step(it)? {
                let r = (|| {
                    let v = if f.is_undef() { v } else { vm.call(f, this, &[v, Value::num(i)])? };
                    let k = vm.idx_key(i);
                    vm.create_data_throw(o, k, v)
                })();
                if let Err(e) = r {
                    return Err(vm.iter_close_err(it.0, e));
                }
                i += 1.0;
            }
            set_len(vm, o, i)?;
            return Ok(Value::obj(o));
        }
        let src = vm.to_object(items)?;
        let n = vm.length_of(src)?;
        let o = if ct { vm.construct(t, &[Value::num(n)], None)?.as_obj() } else { make(vm, n)? };
        let mut i = 0.0;
        while i < n {
            let v = at(vm, src, i)?;
            let v = if f.is_undef() { v } else { vm.call(f, this, &[v, Value::num(i)])? };
            let k = vm.idx_key(i);
            vm.create_data_throw(o, k, v)?;
            i += 1.0;
        }
        set_len(vm, o, n)?;
        Ok(Value::obj(o))
    });
    vm.method(c, "fromAsync", 1, |vm, t, x| super::asyncs::array_from_async(vm, t, x));

    vm.method(p, "at", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let i = vm.to_integer(arg(x, 0))?;
        let i = if i < 0.0 { n + i } else { i };
        if i < 0.0 || i >= n {
            return Ok(Value::UNDEF);
        }
        at(vm, o, i)
    });
    vm.method(p, "concat", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let out = species_new(vm, o, 0.0)?;
        let mut n = 0.0;
        for v in std::iter::once(&Value::obj(o)).chain(x) {
            let mut spread = false;
            if let Some(e) = v.to_obj() {
                let k = vm.sym.is_concat_spreadable.key;
                let s = vm.get(e, k)?;
                spread = if s.is_undef() { vm.is_array(*v)? } else { s.truthy() };
            }
            if spread {
                let e = v.as_obj();
                let m = vm.length_of(e)?;
                if n + m > 9007199254740991.0 {
                    return vm.type_err("Invalid array length");
                }
                if e != out && full(e) && dense(out) && out.alen as f64 == n {
                    let mut out = out;
                    out.elements.extend_from_slice(&e.elements);
                    out.alen = out.elements.len() as u32;
                    vm.heap.allocated += e.elements.len() * 8;
                    n += m;
                    continue;
                }
                let mut i = 0.0;
                while i < m {
                    let k = vm.idx_key(i);
                    if vm.has(e, k)? {
                        let y = vm.get(e, k)?;
                        let k = vm.idx_key(n);
                        vm.create_data_throw(out, k, y)?;
                    }
                    n += 1.0;
                    i += 1.0;
                    if o.class == Class::Array
                        && i as usize >= e.elements.len()
                        && !e.has(F_SPARSE | F_EXOTIC)
                        && m > 1e6
                    {
                        n += m - i;
                        break;
                    }
                }
            } else {
                if n >= 9007199254740991.0 {
                    return vm.type_err("Invalid array length");
                }
                let k = vm.idx_key(n);
                vm.create_data_throw(out, k, *v)?;
                n += 1.0;
            }
        }
        set_len(vm, out, n)?;
        Ok(Value::obj(out))
    });
    vm.method(p, "copyWithin", 2, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let (mut to, mut from) = (vm.rel_index(arg(x, 0), n, 0.0)?, vm.rel_index(arg(x, 1), n, 0.0)?);
        let end = vm.rel_index(arg(x, 2), n, n)?;
        let mut c = (end - from).min(n - to);
        let d = if from < to && to < from + c {
            from += c - 1.0;
            to += c - 1.0;
            -1.0
        } else {
            1.0
        };
        while c > 0.0 {
            let k = vm.idx_key(from);
            if vm.has(o, k)? {
                let v = vm.get(o, k)?;
                put_at(vm, o, to, v)?;
            } else {
                let k = vm.idx_key(to);
                vm.delete_throw(o, k)?;
            }
            from += d;
            to += d;
            c -= 1.0;
        }
        Ok(Value::obj(o))
    });
    vm.method(p, "entries", 0, |vm, t, _| iter(vm, t, 2));
    vm.method(p, "every", 1, |vm, t, x| {
        let mut r = true;
        each(vm, t, x, true, false, |_, _, _, v| {
            r = v.truthy();
            Ok(!r)
        })?;
        Ok(Value::bool(r))
    });
    vm.method(p, "fill", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let (mut i, e) = (vm.rel_index(arg(x, 1), n, 0.0)?, vm.rel_index(arg(x, 2), n, n)?);
        if dense(o) && e <= o.elements.len() as f64 {
            for v in o.m().elements.get_mut(i as usize..e as usize).unwrap_or(&mut []) {
                *v = arg(x, 0);
            }
            return Ok(Value::obj(o));
        }
        while i < e {
            put_at(vm, o, i, arg(x, 0))?;
            i += 1.0;
        }
        Ok(Value::obj(o))
    });
    vm.method(p, "filter", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        vm.length_of(o)?;
        cb(vm, arg(x, 0))?;
        let out = species_new(vm, o, 0.0)?;
        let mut n = 0.0;
        each(vm, Value::obj(o), x, true, false, |vm, _, v, r| {
            if r.truthy() {
                let k = vm.idx_key(n);
                vm.create_data_throw(out, k, v)?;
                n += 1.0;
            }
            Ok(false)
        })?;
        Ok(Value::obj(out))
    });
    vm.method(p, "find", 1, |vm, t, x| {
        let mut r = Value::UNDEF;
        each(vm, t, x, false, false, |_, _, v, b| {
            if b.truthy() {
                r = v;
            }
            Ok(b.truthy())
        })?;
        Ok(r)
    });
    vm.method(p, "findIndex", 1, |vm, t, x| {
        let mut r = Value::int(-1);
        each(vm, t, x, false, false, |_, i, _, b| {
            if b.truthy() {
                r = Value::num(i);
            }
            Ok(b.truthy())
        })?;
        Ok(r)
    });
    vm.method(p, "findLast", 1, |vm, t, x| {
        let mut r = Value::UNDEF;
        each(vm, t, x, false, true, |_, _, v, b| {
            if b.truthy() {
                r = v;
            }
            Ok(b.truthy())
        })?;
        Ok(r)
    });
    vm.method(p, "findLastIndex", 1, |vm, t, x| {
        let mut r = Value::int(-1);
        each(vm, t, x, false, true, |_, i, _, b| {
            if b.truthy() {
                r = Value::num(i);
            }
            Ok(b.truthy())
        })?;
        Ok(r)
    });
    vm.method(p, "flat", 0, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let d = if arg(x, 0).is_undef() { 1.0 } else { vm.to_integer(x[0])? };
        let out = species_new(vm, o, 0.0)?;
        flatten(vm, out, &mut 0.0, o, n, d, None)?;
        Ok(Value::obj(out))
    });
    vm.method(p, "flatMap", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        cb(vm, arg(x, 0))?;
        let out = species_new(vm, o, 0.0)?;
        flatten(vm, out, &mut 0.0, o, n, 1.0, Some((x[0], arg(x, 1))))?;
        Ok(Value::obj(out))
    });
    vm.method(p, "forEach", 1, |vm, t, x| {
        each(vm, t, x, true, false, |_, _, _, _| Ok(false))?;
        Ok(Value::UNDEF)
    });
    vm.method(p, "includes", 1, |vm, t, x| index_of(vm, t, x, true));
    vm.method(p, "indexOf", 1, |vm, t, x| index_of(vm, t, x, false));
    vm.method(p, "join", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let s = if arg(x, 0).is_undef() { ",".into() } else { vm.to_rust(x[0])? };
        join(vm, o, &s, n, false)
    });
    vm.method(p, "keys", 0, |vm, t, _| iter(vm, t, 0));
    vm.method(p, "lastIndexOf", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        if n == 0.0 {
            return Ok(Value::int(-1));
        }
        let k = if x.len() > 1 { vm.to_integer(x[1])? } else { n - 1.0 };
        let mut i = if k >= 0.0 { k.min(n - 1.0) } else { n + k };
        while i >= 0.0 {
            let k = vm.idx_key(i);
            if vm.has(o, k)? {
                let e = vm.get(o, k)?;
                if Vm::strict_eq(e, arg(x, 0)) {
                    return Ok(Value::num(i));
                }
            }
            i -= 1.0;
        }
        Ok(Value::int(-1))
    });
    vm.method(p, "map", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        cb(vm, arg(x, 0))?;
        let out = species_new(vm, o, n)?;
        if out.class == Class::Array && n < 1e7 && out.elements.is_empty() {
            out.m().elements.reserve_exact(n as usize);
            vm.heap.allocated += n as usize * 8;
        }
        each(vm, Value::obj(o), x, true, false, |vm, i, _, r| {
            let k = vm.idx_key(i);
            vm.create_data_throw(out, k, r)?;
            Ok(false)
        })?;
        Ok(Value::obj(out))
    });
    vm.method(p, "pop", 0, |vm, t, _| {
        if let Some(mut o) = t.to_obj() {
            if dense(o) && o.alen > 0 && !o.elements[o.alen as usize - 1].is_empty() {
                o.alen -= 1;
                return Ok(o.elements.pop().unwrap());
            }
        }
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        if n == 0.0 {
            set_len(vm, o, 0.0)?;
            return Ok(Value::UNDEF);
        }
        let k = vm.idx_key(n - 1.0);
        let v = vm.get(o, k)?;
        vm.delete_throw(o, k)?;
        set_len(vm, o, n - 1.0)?;
        Ok(v)
    });
    vm.method(p, "push", 1, |vm, t, x| {
        if let Some(mut o) = t.to_obj() {
            if dense(o)
                && !o.has(F_IS_PROTO)
                && !vm.protos[P::Array as usize].has(F_SPARSE)
                && !vm.protos[P::Object as usize].has(F_SPARSE)
            {
                let c = o.elements.capacity();
                o.elements.extend_from_slice(x);
                vm.heap.allocated += (o.elements.capacity() - c) * 8;
                o.alen = o.elements.len() as u32;
                return Ok(Value::from(o.alen));
            }
        }
        let o = vm.to_object(t)?;
        let mut n = vm.length_of(o)?;
        if n + x.len() as f64 > 9007199254740991.0 {
            return vm.type_err("Pushing elements past 2^53-1");
        }
        for v in x {
            put_at(vm, o, n, *v)?;
            n += 1.0;
        }
        set_len(vm, o, n)?;
        Ok(Value::num(n))
    });
    vm.method(p, "reduce", 1, |vm, t, x| reduce(vm, t, x, false));
    vm.method(p, "reduceRight", 1, |vm, t, x| reduce(vm, t, x, true));
    vm.method(p, "reverse", 0, |vm, t, _| {
        let o = vm.to_object(t)?;
        if full(o) {
            o.m().elements.reverse();
            return Ok(Value::obj(o));
        }
        let n = vm.length_of(o)?;
        let mut i = 0.0;
        while i < (n / 2.0).floor() {
            let (lk, hk) = (vm.idx_key(i), vm.idx_key(n - 1.0 - i));
            let l = if vm.has(o, lk)? { Some(vm.get(o, lk)?) } else { None };
            let h = if vm.has(o, hk)? { Some(vm.get(o, hk)?) } else { None };
            match h {
                Some(h) => vm.put(o, lk, h)?,
                None => {
                    if l.is_some() {
                        vm.delete_throw(o, lk)?
                    }
                }
            }
            match l {
                Some(l) => vm.put(o, hk, l)?,
                None => {
                    if h.is_some() {
                        vm.delete_throw(o, hk)?
                    }
                }
            }
            i += 1.0;
        }
        Ok(Value::obj(o))
    });
    vm.method(p, "shift", 0, |vm, t, _| {
        if let Some(mut o) = t.to_obj() {
            if full(o) && o.alen > 0 {
                o.alen -= 1;
                return Ok(o.elements.remove(0));
            }
        }
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        if n == 0.0 {
            set_len(vm, o, 0.0)?;
            return Ok(Value::UNDEF);
        }
        let first = at(vm, o, 0.0)?;
        let mut i = 1.0;
        while i < n {
            let (f, to) = (vm.idx_key(i), vm.idx_key(i - 1.0));
            if vm.has(o, f)? {
                let v = vm.get(o, f)?;
                vm.put(o, to, v)?;
            } else {
                vm.delete_throw(o, to)?;
            }
            i += 1.0;
        }
        let k = vm.idx_key(n - 1.0);
        vm.delete_throw(o, k)?;
        set_len(vm, o, n - 1.0)?;
        Ok(first)
    });
    vm.method(p, "slice", 2, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let (mut s, e) = (vm.rel_index(arg(x, 0), n, 0.0)?, vm.rel_index(arg(x, 1), n, n)?);
        let c = (e - s).max(0.0);
        let out = species_new(vm, o, c)?;
        if full(o) && fresh(out) && e as usize <= o.elements.len() {
            let mut out = out;
            if c > 0.0 {
                out.elements = o.elements[s as usize..e as usize].to_vec();
                vm.heap.allocated += c as usize * 8;
            }
            out.alen = c as u32;
            return Ok(Value::obj(out));
        }
        let mut i = 0.0;
        while s < e {
            let k = vm.idx_key(s);
            if vm.has(o, k)? {
                let v = vm.get(o, k)?;
                let k = vm.idx_key(i);
                vm.create_data_throw(out, k, v)?;
            }
            s += 1.0;
            i += 1.0;
        }
        set_len(vm, out, i)?;
        Ok(Value::obj(out))
    });
    vm.method(p, "some", 1, |vm, t, x| {
        let mut r = false;
        each(vm, t, x, true, false, |_, _, _, v| {
            r = v.truthy();
            Ok(r)
        })?;
        Ok(Value::bool(r))
    });
    vm.method(p, "sort", 1, |vm, t, x| {
        let f = arg(x, 0);
        if !f.is_undef() && !vm.is_callable(f) {
            return vm.type_err("The comparison function must be either a function or undefined");
        }
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        if n <= 1.0 {
            return Ok(Value::obj(o));
        }
        let mut v = RVec::new();
        let mut und = 0;
        let mut i = 0.0;
        while i < n {
            let k = vm.idx_key(i);
            if vm.has(o, k)? {
                let e = vm.get(o, k)?;
                if e.is_undef() {
                    und += 1;
                } else {
                    v.push(e);
                }
            }
            i += 1.0;
            if i as usize >= o.elements.len()
                && o.class == Class::Array
                && !o.has(F_SPARSE | F_EXOTIC)
                && !vm.protos[P::Array as usize].has(F_SPARSE)
            {
                break;
            }
        }
        merge_sort(vm, &mut v, f)?;
        let m = v.len();
        for i in 0..m + und {
            put_at(vm, o, i as f64, if i < m { v[i] } else { Value::UNDEF })?;
        }
        let mut i = (m + und) as f64;
        while i < n && !(o.class == Class::Array && !o.has(F_SPARSE) && i as usize >= o.elements.len()) {
            let k = vm.idx_key(i);
            vm.delete_throw(o, k)?;
            i += 1.0;
        }
        Ok(Value::obj(o))
    });
    vm.method(p, "splice", 2, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let (s, d) = splice_range(vm, x, n)?;
        let ins = x.get(2..).unwrap_or(&[]);
        if n + ins.len() as f64 - d > 9007199254740991.0 {
            return vm.type_err("Invalid array length");
        }
        let out = species_new(vm, o, d)?;
        // Arguments and the species constructor ran scripts, which may have
        // changed the length.
        if full(o) && o.alen as f64 == n && out != o && fresh(out) {
            let (mut o, mut out) = (o, out);
            out.elements = o.elements.splice(s as usize..(s + d) as usize, ins.iter().copied()).collect();
            out.alen = d as u32;
            o.alen = o.elements.len() as u32;
            vm.heap.allocated += (d as usize + ins.len()) * 8;
            return Ok(Value::obj(out));
        }
        let mut i = 0.0;
        while i < d {
            let k = vm.idx_key(s + i);
            if vm.has(o, k)? {
                let v = vm.get(o, k)?;
                let k = vm.idx_key(i);
                vm.create_data_throw(out, k, v)?;
            }
            i += 1.0;
        }
        set_len(vm, out, d)?;
        let c = ins.len() as f64;
        let mv = |vm: &mut Vm, f: f64, to: f64| -> Res<()> {
            let (f, to) = (vm.idx_key(f), vm.idx_key(to));
            if vm.has(o, f)? {
                let v = vm.get(o, f)?;
                vm.put(o, to, v)
            } else {
                vm.delete_throw(o, to)
            }
        };
        if c < d {
            let mut k = s;
            while k < n - d {
                mv(vm, k + d, k + c)?;
                k += 1.0;
            }
            let mut k = n;
            while k > n - d + c {
                let q = vm.idx_key(k - 1.0);
                vm.delete_throw(o, q)?;
                k -= 1.0;
            }
        } else if c > d {
            let mut k = n - d;
            while k > s {
                mv(vm, k + d - 1.0, k + c - 1.0)?;
                k -= 1.0;
            }
        }
        for (i, v) in ins.iter().enumerate() {
            put_at(vm, o, s + i as f64, *v)?;
        }
        set_len(vm, o, n - d + c)?;
        Ok(Value::obj(out))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, _| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        join(vm, o, ",", n, true)
    });
    vm.method(p, "toReversed", 0, |vm, t, _| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        new_len(vm, n)?;
        let mut v = RVec::new();
        let mut i = n;
        while i > 0.0 {
            i -= 1.0;
            let y = at(vm, o, i)?;
            v.push(y);
        }
        Ok(Value::obj(vm.new_array(v.clone())))
    });
    vm.method(p, "toSorted", 1, |vm, t, x| {
        let f = arg(x, 0);
        if !f.is_undef() && !vm.is_callable(f) {
            return vm.type_err("The comparison function must be either a function or undefined");
        }
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        new_len(vm, n)?;
        let (mut v, mut und, mut i) = (RVec::new(), 0, 0.0);
        while i < n {
            let y = at(vm, o, i)?;
            if y.is_undef() {
                und += 1;
            } else {
                v.push(y);
            }
            i += 1.0;
        }
        merge_sort(vm, &mut v, f)?;
        for _ in 0..und {
            v.push(Value::UNDEF);
        }
        Ok(Value::obj(vm.new_array(v.clone())))
    });
    vm.method(p, "toSpliced", 2, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let (s, d) = splice_range(vm, x, n)?;
        let ins = x.get(2..).unwrap_or(&[]);
        let m = n + ins.len() as f64 - d;
        if m > 9007199254740991.0 {
            return vm.type_err("Invalid array length");
        }
        new_len(vm, m)?;
        let mut v = RVec::new();
        let mut i = 0.0;
        while i < s {
            let y = at(vm, o, i)?;
            v.push(y);
            i += 1.0;
        }
        v.extend_from_slice(ins);
        i = s + d;
        while i < n {
            let y = at(vm, o, i)?;
            v.push(y);
            i += 1.0;
        }
        Ok(Value::obj(vm.new_array(v.clone())))
    });
    vm.method(p, "toString", 0, |vm, t, _| {
        let o = vm.to_object(t)?;
        let f = vm.get(o, a::join)?;
        if vm.is_callable(f) {
            return vm.call(f, Value::obj(o), &[]);
        }
        let s = super::object::class_tag(vm, Value::obj(o))?;
        Ok(vm.str(&s))
    });
    vm.method(p, "unshift", 1, |vm, t, x| {
        let o = vm.to_object(t)?;
        if full(o) && o.alen > 0 {
            let mut o = o;
            o.elements.splice(0..0, x.iter().copied());
            o.alen = o.elements.len() as u32;
            vm.heap.allocated += x.len() * 8;
            return Ok(Value::from(o.alen));
        }
        let n = vm.length_of(o)?;
        let c = x.len() as f64;
        if c > 0.0 {
            if n + c > 9007199254740991.0 {
                return vm.type_err("Invalid array length");
            }
            let mut k = n;
            while k > 0.0 {
                let (f, to) = (vm.idx_key(k - 1.0), vm.idx_key(k + c - 1.0));
                if vm.has(o, f)? {
                    let v = vm.get(o, f)?;
                    vm.put(o, to, v)?;
                } else {
                    vm.delete_throw(o, to)?;
                }
                k -= 1.0;
            }
            for (i, v) in x.iter().enumerate() {
                put_at(vm, o, i as f64, *v)?;
            }
        }
        set_len(vm, o, n + c)?;
        Ok(Value::num(n + c))
    });
    let v = vm.method(p, "values", 0, |vm, t, _| iter(vm, t, 1));
    vm.intr.array_values = Some(v);
    let k = vm.sym.iterator.key;
    vm.define(p, k, Value::obj(v), WC);
    vm.method(p, "with", 2, |vm, t, x| {
        let o = vm.to_object(t)?;
        let n = vm.length_of(o)?;
        let i = vm.to_integer(arg(x, 0))?;
        let i = if i < 0.0 { n + i } else { i };
        if i < 0.0 || i >= n {
            return vm.range_err("Invalid index");
        }
        new_len(vm, n)?;
        let mut v = RVec::new();
        let mut j = 0.0;
        while j < n {
            let y = if j == i { arg(x, 1) } else { at(vm, o, j)? };
            v.push(y);
            j += 1.0;
        }
        Ok(Value::obj(vm.new_array(v.clone())))
    });
    let u = vm.new_obj_with(None, Class::Object, Internal::None);
    for n in [
        "at",
        "copyWithin",
        "entries",
        "fill",
        "find",
        "findIndex",
        "findLast",
        "findLastIndex",
        "flat",
        "flatMap",
        "includes",
        "keys",
        "toReversed",
        "toSorted",
        "toSpliced",
        "values",
    ] {
        let k = vm.intern(n);
        vm.define(u, k, Value::TRUE, WEC);
    }
    let k = vm.sym.unscopables.key;
    vm.define(p, k, Value::obj(u), C);
    let ip = vm.protos[P::ArrayIter as usize];
    let f = vm.method(ip, "next", 0, iter_next);
    vm.intr.array_iter_next = Some(f);
    tag(vm, ip, "Array Iterator");
}
