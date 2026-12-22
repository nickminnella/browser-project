//! Iterator constructor and iterator helpers.
use super::*;

/// Creates an engine-internal iterator object. Kinds: 0-2 array, 3 string,
/// 4-6 map, 7-9 set, 10 regexp, 20.. helpers.
pub fn new_iter(vm: &mut Vm, p: P, kind: u8, src: Value, extra: Vec<Value>) -> Value {
    let p = vm.protos[p as usize];
    Value::obj(vm.new_obj_with(
        Some(p),
        Class::Iter,
        Internal::Iter(Box::new(IterData { kind, src, i: 0, epoch: 0, extra })),
    ))
}
fn direct(vm: &mut Vm, t: Value) -> Res<(Value, Value)> {
    let Some(o) = t.to_obj() else { return vm.type_err("Iterator helper called on non-object") };
    let n = vm.get(o, a::next)?;
    Ok((t, n))
}
fn need_fn(vm: &mut Vm, t: Value, f: Value) -> Res<()> {
    if vm.is_callable(f) {
        return Ok(());
    }
    let m = format!("{} is not a function", vm.inspect(f));
    let e = vm.new_error(P::TypeError, &m);
    Err(vm.iter_close_err(t, e))
}
/// GetIteratorFlattenable; strings are allowed only for Iterator.from.
fn flattenable(vm: &mut Vm, v: Value, strings: bool) -> Res<(Value, Value)> {
    if !v.is_obj() && !(strings && v.is_str()) {
        let m = format!("{} is not an object", vm.inspect(v));
        return vm.type_err(&m);
    }
    let k = vm.sym.iterator.key;
    let f = vm.get_method(v, k)?;
    let it = if f.is_undef() { v } else { vm.call(f, v, &[])? };
    if !it.is_obj() {
        let m = format!("{} is not an object", vm.inspect(it));
        return vm.type_err(&m);
    }
    direct(vm, it)
}
// Helper layout: src = underlying iterator, extra = [next, fn, inner iterator, inner next], i = counter, epoch = remaining
fn helper(vm: &mut Vm, t: Value, kind: u8, f: Value, n: u32) -> Res {
    let (it, nx) = direct(vm, t)?;
    let h = new_iter(vm, P::IterHelper, kind, it, vec![nx, f, Value::UNDEF, Value::UNDEF, Value::FALSE]);
    h.as_obj().iter().epoch = n;
    Ok(h)
}
/// Closes `t` and throws a new error.
fn refuse<T>(vm: &mut Vm, t: Value, p: P, m: &str) -> Res<T> {
    let e = vm.new_error(p, m);
    Err(vm.iter_close_err(t, e))
}
/// Checks an argument that must be an integer number, without converting it.
fn integer(vm: &mut Vm, t: Value, v: Value, what: &str, inf: bool, min: f64, max: f64) -> Res<f64> {
    let n = if v.is_num() { v.as_num() } else { f64::NAN };
    if n != n || n.trunc() != n || n.is_infinite() && !inf {
        return refuse(vm, t, P::TypeError, &format!("{what} must be an integer"));
    }
    if n < min || n > max && n.is_finite() {
        return refuse(vm, t, P::RangeError, &format!("{what} is out of range"));
    }
    Ok(n)
}
const MAX_SAFE: f64 = 9007199254740991.0;
fn limit(vm: &mut Vm, t: Value, v: Value) -> Res<f64> {
    let r = vm.to_num(v);
    let n = match r {
        Ok(n) => n,
        Err(e) => return Err(vm.iter_close_err(t, e)),
    };
    if n != n || n.trunc() < 0.0 || n.trunc() > MAX_SAFE && n.is_finite() {
        return refuse(vm, t, P::RangeError, &format!("{} is not a valid limit", num_to_string(n)));
    }
    Ok(n.trunc())
}
/// IteratorCloseAll for the open iterators of a zip.
fn close_all(vm: &mut Vm, its: &[Value], mut err: Option<Value>) -> Res<()> {
    for c in its.chunks(3).rev().filter(|c| c[0].is_obj()) {
        err = match err {
            Some(e) => Some(vm.iter_close_err(c[0], e)),
            None => vm.iter_close(c[0]).err(),
        };
    }
    err.map_or(Ok(()), Err)
}
const SHORTEST: i32 = 0;
const LONGEST: i32 = 1;
const STRICT: i32 = 2;
/// Start of the (iterator or null, next, padding)* list in a zip helper.
const ITERS: usize = 6;
// zip: extra = [mode, _, _, _, running, keys or undefined, (iterator, next, padding)*]
fn step_zip(vm: &mut Vm, d: &mut IterData) -> Res<Option<Value>> {
    let mode = d.extra[0].as_int();
    let n = (d.extra.len() - ITERS) / 3;
    let mut out = crate::gc::RVec::new();
    for i in 0..n {
        let k = ITERS + i * 3;
        if d.extra[k].is_null() {
            out.push(d.extra[k + 2]);
            continue;
        }
        let r = vm.iter_step((d.extra[k], d.extra[k + 1]));
        if let Ok(Some(v)) = r {
            out.push(v);
            continue;
        }
        d.extra[k] = Value::NULL;
        if let Err(e) = r {
            close_all(vm, &d.extra[ITERS..], Some(e))?;
        }
        if mode == LONGEST {
            if d.extra[ITERS..].iter().step_by(3).all(|v| v.is_null()) {
                return Ok(None);
            }
            out.push(d.extra[k + 2]);
            continue;
        }
        if mode == STRICT {
            let mut uneven = i > 0;
            for k in (k + 3..d.extra.len()).step_by(3) {
                if uneven {
                    break;
                }
                match vm.iter_advance((d.extra[k], d.extra[k + 1])) {
                    Ok(Some(_)) => uneven = true,
                    r => {
                        d.extra[k] = Value::NULL;
                        if let Err(e) = r {
                            close_all(vm, &d.extra[ITERS..], Some(e))?;
                        }
                    }
                }
            }
            if uneven {
                let e = vm.new_error(P::TypeError, "Iterators passed to Iterator.zip have different lengths");
                close_all(vm, &d.extra[ITERS..], Some(e))?;
            }
        }
        close_all(vm, &d.extra[ITERS..], None)?;
        return Ok(None);
    }
    if n == 0 {
        return Ok(None);
    }
    let Some(keys) = d.extra[5].to_obj() else { return Ok(Some(Value::obj(vm.new_array(out.to_vec())))) };
    let o = vm.new_obj_with(None, Class::Object, Internal::None);
    for (k, v) in keys.elements.iter().zip(out.iter()) {
        let k = vm.to_key(*k)?;
        vm.define(o, k, *v, WEC);
    }
    Ok(Some(Value::obj(o)))
}
/// Iterator.zip and Iterator.zipKeyed.
fn zip(vm: &mut Vm, x: &[Value], keyed: bool) -> Res {
    let Some(src) = arg(x, 0).to_obj() else { return vm.type_err("The iterables must be an object") };
    let opt = match arg(x, 1) {
        v if v.is_undef() => None,
        v => match v.to_obj() {
            Some(o) => Some(o),
            None => return vm.type_err("The options must be an object"),
        },
    };
    let mode = match opt {
        Some(o) => vm.get_str(o, "mode")?,
        None => Value::UNDEF,
    };
    let mode = match mode {
        v if v.is_undef() => SHORTEST,
        v if v.is_str() && v.as_str().to_rust() == "shortest" => SHORTEST,
        v if v.is_str() && v.as_str().to_rust() == "longest" => LONGEST,
        v if v.is_str() && v.as_str().to_rust() == "strict" => STRICT,
        _ => return vm.type_err("The mode must be 'shortest', 'longest' or 'strict'"),
    };
    let mut padding = None;
    if let (Some(o), LONGEST) = (opt, mode) {
        let p = vm.get_str(o, "padding")?;
        if !p.is_undef() && !p.is_obj() {
            return vm.type_err("The padding must be an object");
        }
        padding = p.to_obj();
    }
    let und = Value::UNDEF;
    let h = new_iter(vm, P::IterHelper, 26, und, vec![Value::int(mode), und, und, und, Value::FALSE, und]);
    let d = h.as_obj().iter();
    if keyed {
        let keys = vm.new_array(vec![]);
        d.extra[5] = Value::obj(keys);
        for k in vm.own_keys(src)? {
            let r = (|| {
                if vm.get_own(src, k)?.is_none_or(|p| p.flags() & E == 0) {
                    return Ok(None);
                }
                let v = vm.get(src, k)?;
                if v.is_undef() {
                    return Ok(None);
                }
                flattenable(vm, v, false).map(Some)
            })();
            match r {
                Err(e) => close_all(vm, &d.extra[ITERS..], Some(e))?,
                Ok(None) => {}
                Ok(Some((a, b))) => {
                    let k = vm.key_value(k);
                    keys.m().elements.push(k);
                    keys.m().alen += 1;
                    d.extra.extend([a, b, und]);
                }
            }
        }
        if let Some(p) = padding {
            for i in 0..keys.elements.len() {
                let k = vm.to_key(keys.elements[i])?;
                match vm.get(p, k) {
                    Ok(v) => d.extra[ITERS + i * 3 + 2] = v,
                    Err(e) => close_all(vm, &d.extra[ITERS..], Some(e))?,
                }
            }
        }
        return Ok(h);
    }
    let it = vm.get_iter(x[0])?;
    loop {
        let v = match vm.iter_step(it) {
            Ok(Some(v)) => v,
            Ok(None) => break,
            Err(e) => {
                close_all(vm, &d.extra[ITERS..], Some(e))?;
                break;
            }
        };
        match flattenable(vm, v, false) {
            Ok((a, b)) => d.extra.extend([a, b, und]),
            Err(e) => {
                let e = close_all(vm, &d.extra[ITERS..], Some(e)).unwrap_err();
                return Err(vm.iter_close_err(it.0, e));
            }
        }
    }
    if let Some(p) = padding {
        let r = (|| {
            let it = vm.get_iter(Value::obj(p))?;
            for k in (ITERS..d.extra.len()).step_by(3) {
                match vm.iter_step(it)? {
                    Some(v) => d.extra[k + 2] = v,
                    None => return Ok(()),
                }
            }
            vm.iter_close(it.0)
        })();
        if let Err(e) = r {
            close_all(vm, &d.extra[ITERS..], Some(e))?;
        }
    }
    Ok(h)
}
fn step(vm: &mut Vm, h: Obj) -> Res<Option<Value>> {
    let d = h.iter();
    let (it, f) = ((d.src, d.extra[0]), d.extra[1]);
    macro_rules! close {
        ($e:expr) => {
            match $e {
                Ok(v) => v,
                Err(e) => return Err(vm.iter_close_err(it.0, e)),
            }
        };
    }
    match d.kind {
        20 => {
            let Some(v) = vm.iter_step(it)? else { return Ok(None) };
            let i = d.i;
            d.i += 1;
            Ok(Some(close!(vm.call(f, Value::UNDEF, &[v, Value::from(i)]))))
        }
        21 => loop {
            let Some(v) = vm.iter_step(it)? else { return Ok(None) };
            let i = d.i;
            d.i += 1;
            if close!(vm.call(f, Value::UNDEF, &[v, Value::from(i)])).truthy() {
                return Ok(Some(v));
            }
        },
        22 => {
            let n = d.extra[1].as_num();
            if n <= 0.0 {
                vm.iter_close(it.0)?;
                return Ok(None);
            }
            d.extra[1] = Value::num(n - 1.0);
            vm.iter_step(it)
        }
        23 => {
            while d.extra[1].as_num() > 0.0 {
                let n = d.extra[1].as_num();
                d.extra[1] = Value::num(n - 1.0);
                if vm.iter_advance(it)?.is_none() {
                    return Ok(None);
                }
            }
            vm.iter_step(it)
        }
        24 => loop {
            if d.extra[2].is_obj() {
                match close!(vm.iter_step((d.extra[2], d.extra[3]))) {
                    Some(v) => return Ok(Some(v)),
                    None => d.extra[2] = Value::UNDEF,
                }
                continue;
            }
            let Some(v) = vm.iter_step(it)? else { return Ok(None) };
            let i = d.i;
            d.i += 1;
            let m = close!(vm.call(f, Value::UNDEF, &[v, Value::from(i)]));
            let (a, b) = close!(flattenable(vm, m, false));
            d.extra[2] = a;
            d.extra[3] = b;
        },
        26 => step_zip(vm, d),
        // chunks: extra = [next, size, ended]
        27 => {
            let mut v = crate::gc::RVec::new();
            while d.extra[2].is_undef() && (v.len() as f64) < f.as_num() {
                match vm.iter_step(it)? {
                    Some(x) => v.push(x),
                    None => d.extra[2] = Value::TRUE,
                }
            }
            Ok((!v.is_empty()).then(|| Value::obj(vm.new_array(v.to_vec()))))
        }
        // windows: extra = [next, size, ended, items], epoch = whether to give a short window
        28 => loop {
            if !d.extra[2].is_undef() {
                return Ok(None);
            }
            if d.extra[3].is_undef() {
                d.extra[3] = Value::obj(vm.new_array(vec![]));
            }
            let b = d.extra[3].as_obj();
            let n = f.as_num();
            match vm.iter_step(it)? {
                Some(x) => {
                    let e = &mut b.m().elements;
                    if e.len() as f64 == n {
                        e.remove(0);
                    }
                    e.push(x);
                }
                None => {
                    d.extra[2] = Value::TRUE;
                    if d.epoch == 0 || b.elements.is_empty() || b.elements.len() as f64 == n {
                        return Ok(None);
                    }
                }
            }
            if b.elements.len() as f64 == n || !d.extra[2].is_undef() {
                return Ok(Some(Value::obj(vm.new_array(b.elements.clone()))));
            }
        },
        // concat: extra = [_, _, inner, next, running, (iterable, method)*]
        _ => loop {
            if d.extra[2].is_obj() {
                match vm.iter_step((d.extra[2], d.extra[3]))? {
                    Some(v) => return Ok(Some(v)),
                    None => d.extra[2] = Value::UNDEF,
                }
                continue;
            }
            let i = 5 + d.i * 2;
            if i >= d.extra.len() {
                return Ok(None);
            }
            d.i += 1;
            let (a, b) = vm.iter_from(d.extra[i], d.extra[i + 1])?;
            d.extra[2] = a;
            d.extra[3] = b;
        },
    }
}
fn is_helper(t: Value) -> Option<Obj> {
    t.to_obj().filter(|o| matches!(&o.int, Internal::Iter(d) if d.kind >= 20 && d.kind < 30))
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Iterator as usize];
    let k = vm.sym.iterator.key;
    vm.sym_method(p, vm.sym.iterator, "[Symbol.iterator]", 0, |_, t, _| Ok(t));
    let ap = vm.protos[P::AsyncIterator as usize];
    vm.sym_method(ap, vm.sym.async_iterator, "[Symbol.asyncIterator]", 0, |_, t, _| Ok(t));
    vm.sym_method(ap, vm.sym.async_dispose, "[Symbol.asyncDispose]", 0, |vm, t, _| {
        let r = (|| {
            let f = vm.get_method(t, a::return_)?;
            let v = if f.is_undef() { f } else { vm.call(f, t, &[])? };
            let c = Value::obj(vm.intr.promise.unwrap());
            promise::promise_resolve(vm, c, v)
        })();
        Ok(Value::obj(match r {
            Ok(p) => {
                let f = vm.native_fn(PropKey::NONE, 1, |_, _, _| Ok(Value::UNDEF), vec![]);
                promise::then(vm, p.as_obj(), Value::obj(f), Value::UNDEF)
            }
            Err(e) => {
                let p = promise::new_promise(vm);
                promise::reject_promise(vm, p, e);
                p
            }
        }))
    });
    vm.sym_method(p, vm.sym.dispose, "[Symbol.dispose]", 0, |vm, t, _| {
        let f = vm.get_method(t, a::return_)?;
        if !f.is_undef() {
            vm.call(f, t, &[])?;
        }
        Ok(Value::UNDEF)
    });
    let _ = k;
    let c = ctor(
        vm,
        "Iterator",
        0,
        |vm, _, _| {
            if vm.nt.is_undef() || vm.nt == vm.callee {
                return vm.type_err("Abstract class Iterator not directly constructable");
            }
            let nt = vm.nt;
            Ok(Value::obj(vm.from_ctor(nt, P::Iterator, Class::Object, Internal::None)?))
        },
        P::Iterator,
    );
    vm.intr.iterator_ctor = Some(c);
    // toStringTag and constructor are weird accessors for web compatibility.
    macro_rules! weird {
        ($k:expr, $v:expr) => {
            let k = $k;
            vm.accessor(
                p,
                k,
                Some($v),
                Some(|vm, t, x| {
                    let Some(o) = t.to_obj() else {
                        return vm.type_err("Iterator.prototype setter called on non-object");
                    };
                    let k = if vm.callee.as_obj().native().name == vm.intern("set constructor") {
                        a::constructor
                    } else {
                        vm.sym.to_string_tag.key
                    };
                    if o == vm.protos[P::Iterator as usize] {
                        return vm.type_err("Cannot assign to this property on Iterator.prototype");
                    }
                    if vm.get_own(o, k)?.is_some() {
                        vm.put(o, k, arg(x, 0))?;
                    } else {
                        vm.create_data_throw(o, k, arg(x, 0))?;
                    }
                    Ok(Value::UNDEF)
                }),
            );
        };
    }
    let tk = vm.sym.to_string_tag.key;
    let _ = vm.delete(p, a::constructor);
    weird!(tk, |vm, _, _| Ok(vm.str("Iterator")));
    weird!(a::constructor, |vm, _, _| Ok(Value::obj(vm.intr.iterator_ctor.unwrap())));
    vm.method(c, "from", 1, |vm, _, x| {
        let it = flattenable(vm, arg(x, 0), true)?;
        let c = Value::obj(vm.intr.iterator_ctor.unwrap());
        if vm.ordinary_instance(c.as_obj(), it.0)? {
            return Ok(it.0);
        }
        Ok(new_iter(vm, P::WrapIter, 30, it.0, vec![it.1]))
    });
    vm.method(c, "concat", 0, |vm, _, x| {
        let mut e = vec![Value::UNDEF, Value::UNDEF, Value::UNDEF, Value::UNDEF, Value::FALSE];
        for v in x {
            if !v.is_obj() {
                let m = format!("{} is not an object", vm.inspect(*v));
                return vm.type_err(&m);
            }
            let k = vm.sym.iterator.key;
            let f = vm.get_method(*v, k)?;
            if f.is_undef() {
                return vm.type_err("object is not iterable");
            }
            e.push(*v);
            e.push(f);
        }
        Ok(new_iter(vm, P::IterHelper, 25, Value::UNDEF, e))
    });
    vm.method(c, "zip", 1, |vm, _, x| zip(vm, x, false));
    vm.method(c, "zipKeyed", 1, |vm, _, x| zip(vm, x, true));
    let wp = vm.protos[P::WrapIter as usize];
    fn wrapped(vm: &mut Vm, t: Value) -> Res<Obj> {
        match t.to_obj().filter(|o| matches!(&o.int, Internal::Iter(d) if d.kind == 30)) {
            Some(o) => Ok(o),
            None => vm.type_err("not a wrapped iterator"),
        }
    }
    vm.method(wp, "next", 0, |vm, t, _| {
        let o = wrapped(vm, t)?;
        let d = o.iter();
        vm.call(d.extra[0], d.src, &[])
    });
    vm.method(wp, "return", 0, |vm, t, _| {
        let o = wrapped(vm, t)?;
        let s = o.iter().src;
        let f = vm.get_method(s, a::return_)?;
        if f.is_undef() {
            return Ok(vm.iter_result(Value::UNDEF, true));
        }
        vm.call(f, s, &[])
    });
    let hp = vm.protos[P::IterHelper as usize];
    tag(vm, hp, "Iterator Helper");
    vm.method(hp, "next", 0, |vm, t, _| {
        let Some(h) = is_helper(t) else { return vm.type_err("not an iterator helper") };
        let d = h.iter();
        if d.extra[4] == Value::TRUE {
            return vm.type_err("Generator is already running");
        }
        if d.extra[4] == Value::NULL {
            return Ok(vm.iter_result(Value::UNDEF, true));
        }
        d.extra[4] = Value::TRUE;
        let r = step(vm, h);
        d.extra[4] = if matches!(r, Ok(Some(_))) { Value::int(1) } else { Value::NULL };
        match r? {
            Some(v) => Ok(vm.iter_result(v, false)),
            None => Ok(vm.iter_result(Value::UNDEF, true)),
        }
    });
    vm.method(hp, "return", 0, |vm, t, _| {
        let Some(h) = is_helper(t) else { return vm.type_err("not an iterator helper") };
        let d = h.iter();
        if d.extra[4] == Value::TRUE {
            return vm.type_err("Generator is already running");
        }
        if d.extra[4] != Value::NULL {
            let started = d.extra[4] != Value::FALSE;
            d.extra[4] = if started { Value::TRUE } else { Value::NULL };
            let inner = d.extra[2];
            let r = (|| {
                if d.kind == 26 {
                    return close_all(vm, &d.extra[ITERS..], None);
                }
                if matches!(d.kind, 27 | 28) && !d.extra[2].is_undef() {
                    return Ok(());
                }
                if inner.is_obj() && started {
                    let r = vm.iter_close(inner);
                    if let Err(e) = r {
                        if d.kind == 25 {
                            return Err(e);
                        }
                        return Err(vm.iter_close_err(d.src, e));
                    }
                }
                if d.kind != 25 {
                    vm.iter_close(d.src)?;
                }
                Ok(())
            })();
            d.extra[4] = Value::NULL;
            r?;
        }
        Ok(vm.iter_result(Value::UNDEF, true))
    });
    macro_rules! obj {
        ($vm:ident, $t:ident) => {
            if !$t.is_obj() {
                return $vm.type_err("Iterator.prototype method called on incompatible receiver");
            }
        };
    }
    vm.method(p, "map", 1, |vm, t, x| {
        obj!(vm, t);
        need_fn(vm, t, arg(x, 0))?;
        helper(vm, t, 20, x[0], 0)
    });
    vm.method(p, "filter", 1, |vm, t, x| {
        obj!(vm, t);
        need_fn(vm, t, arg(x, 0))?;
        helper(vm, t, 21, x[0], 0)
    });
    vm.method(p, "take", 1, |vm, t, x| {
        obj!(vm, t);
        let n = limit(vm, t, arg(x, 0))?;
        helper(vm, t, 22, Value::num(n), 0)
    });
    vm.method(p, "drop", 1, |vm, t, x| {
        obj!(vm, t);
        let n = limit(vm, t, arg(x, 0))?;
        helper(vm, t, 23, Value::num(n), 0)
    });
    vm.method(p, "chunks", 1, |vm, t, x| {
        obj!(vm, t);
        let n = integer(vm, t, arg(x, 0), "The chunk size", false, 1.0, u32::MAX as f64)?;
        helper(vm, t, 27, Value::num(n), 0)
    });
    vm.method(p, "windows", 1, |vm, t, x| {
        obj!(vm, t);
        let n = integer(vm, t, arg(x, 0), "The window size", false, 1.0, u32::MAX as f64)?;
        let partial = match arg(x, 1) {
            v if v.is_undef() => false,
            v if v.is_str() && v.as_str().to_rust() == "only-full" => false,
            v if v.is_str() && v.as_str().to_rust() == "allow-partial" => true,
            _ => return refuse(vm, t, P::TypeError, "The second argument must be 'only-full' or 'allow-partial'"),
        };
        helper(vm, t, 28, Value::num(n), partial as u32)
    });
    vm.method(p, "includes", 1, |vm, t, x| {
        obj!(vm, t);
        let skip = match arg(x, 1) {
            v if v.is_undef() => 0.0,
            v => integer(vm, t, v, "The number of skipped elements", true, 0.0, MAX_SAFE)?,
        };
        let it = direct(vm, t)?;
        let mut i = 0.0;
        while let Some(v) = vm.iter_step(it)? {
            if i < skip {
                i += 1.0;
            } else if Vm::same_value_zero(v, arg(x, 0)) {
                vm.iter_close(t)?;
                return Ok(Value::TRUE);
            }
        }
        Ok(Value::FALSE)
    });
    vm.method(p, "join", 1, |vm, t, x| {
        obj!(vm, t);
        let str = |vm: &mut Vm, v: Value| match vm.to_str(v) {
            Ok(s) => Ok(s),
            Err(e) => Err(vm.iter_close_err(t, e)),
        };
        let sep = if arg(x, 0).is_undef() { vm.new_str(",") } else { str(vm, x[0])? };
        let it = direct(vm, t)?;
        let mut out: Option<Str> = None;
        while let Some(v) = vm.iter_step(it)? {
            let s = if v.is_nullish() { vm.new_str("") } else { str(vm, v)? };
            out = Some(match out {
                None => s,
                Some(o) => {
                    let o = vm.concat(o, sep)?.as_str();
                    vm.concat(o, s)?.as_str()
                }
            });
        }
        Ok(out.map_or_else(|| vm.str(""), Value::str))
    });
    vm.method(p, "flatMap", 1, |vm, t, x| {
        obj!(vm, t);
        need_fn(vm, t, arg(x, 0))?;
        helper(vm, t, 24, x[0], 0)
    });
    vm.method(p, "reduce", 1, |vm, t, x| {
        obj!(vm, t);
        let f = arg(x, 0);
        need_fn(vm, t, f)?;
        let it = direct(vm, t)?;
        let mut i = 0;
        let mut acc = if x.len() > 1 {
            x[1]
        } else {
            i = 1;
            match vm.iter_step(it)? {
                Some(v) => v,
                None => return vm.type_err("Reduce of a done iterator with no initial value"),
            }
        };
        while let Some(v) = vm.iter_step(it)? {
            acc = match vm.call(f, Value::UNDEF, &[acc, v, Value::int(i)]) {
                Ok(v) => v,
                Err(e) => return Err(vm.iter_close_err(t, e)),
            };
            i += 1;
        }
        Ok(acc)
    });
    vm.method(p, "toArray", 0, |vm, t, _| {
        obj!(vm, t);
        let it = direct(vm, t)?;
        let mut v = crate::gc::RVec::new();
        while let Some(x) = vm.iter_step(it)? {
            v.push(x);
        }
        Ok(Value::obj(vm.new_array(v.clone())))
    });
    macro_rules! consume {
        ($n:expr, $init:expr, |$v:ident, $r:ident| $stop:expr, $res:expr) => {
            vm.method(p, $n, 1, |vm, t, x| {
                obj!(vm, t);
                let f = arg(x, 0);
                need_fn(vm, t, f)?;
                let it = direct(vm, t)?;
                let mut i = 0;
                while let Some($v) = vm.iter_step(it)? {
                    let $r = match vm.call(f, Value::UNDEF, &[$v, Value::int(i)]) {
                        Ok(v) => v.truthy(),
                        Err(e) => return Err(vm.iter_close_err(t, e)),
                    };
                    i += 1;
                    if $stop {
                        vm.iter_close(t)?;
                        return Ok($res);
                    }
                }
                Ok($init)
            });
        };
    }
    consume!(
        "forEach",
        Value::UNDEF,
        |v, r| {
            let _ = r;
            false
        },
        v
    );
    consume!("some", Value::FALSE, |v, r| r, {
        let _ = v;
        Value::TRUE
    });
    consume!("every", Value::TRUE, |v, r| !r, {
        let _ = v;
        Value::FALSE
    });
    consume!("find", Value::UNDEF, |v, r| r, v);
}
