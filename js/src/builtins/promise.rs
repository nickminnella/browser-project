//! Promises and the microtask jobs behind them.
use super::*;
use crate::gc::RVec;
use crate::Job;

pub struct Cap {
    pub promise: Value,
    pub resolve: Value,
    pub reject: Value,
}

fn mk(vm: &mut Vm, proto: Obj) -> Obj {
    vm.new_obj_with(
        Some(proto),
        Class::Promise,
        Internal::Promise(Box::new(PromiseData { state: 0, handled: false, value: Value::UNDEF, reactions: vec![] })),
    )
}
pub fn new_promise(vm: &mut Vm) -> Obj {
    let p = vm.protos[P::Promise as usize];
    mk(vm, p)
}

fn settle(vm: &mut Vm, p: Obj, v: Value, reject: bool) {
    let d = p.promise();
    if d.state != 0 {
        return;
    }
    d.state = if reject { 2 } else { 1 };
    d.value = v;
    for r in std::mem::take(&mut d.reactions) {
        vm.jobs.push_back(Job::Reaction { handler: if reject { r.err } else { r.ok }, reaction: r, arg: v, reject });
    }
    if reject && !d.handled {
        vm.unhandled.push(p);
    }
}
pub fn reject_promise(vm: &mut Vm, p: Obj, e: Value) {
    settle(vm, p, e, true)
}
/// The body of a promise resolve function.
pub fn resolve_promise(vm: &mut Vm, p: Obj, v: Value) {
    let Some(o) = v.to_obj() else { return settle(vm, p, v, false) };
    if o == p {
        let e = vm.new_error(P::TypeError, "Chaining cycle detected for promise #<Promise>");
        return settle(vm, p, e, true);
    }
    match vm.get(o, a::then) {
        Err(e) => settle(vm, p, e, true),
        Ok(t) if vm.is_callable(t) => vm.jobs.push_back(Job::Thenable { promise: p, thenable: v, then: t }),
        Ok(_) => settle(vm, p, v, false),
    }
}
/// The resolve/reject function pair, which only works once.
pub fn resolvers(vm: &mut Vm, p: Obj) -> (Value, Value) {
    let flag = Value::obj(vm.new_obj_with(None, Class::Object, Internal::Vals(Box::new(vec![Value::FALSE]))));
    fn go(vm: &mut Vm, x: &[Value], rej: bool) -> Res {
        let d = vm.callee.as_obj().native();
        let (p, f) = (d.data[0].as_obj(), d.data[1].as_obj());
        if f.vals()[0] == Value::TRUE {
            return Ok(Value::UNDEF);
        }
        f.vals()[0] = Value::TRUE;
        if rej {
            settle(vm, p, arg(x, 0), true)
        } else {
            resolve_promise(vm, p, arg(x, 0))
        }
        Ok(Value::UNDEF)
    }
    let a1 = vm.native_fn(a::empty, 1, |vm, _, x| go(vm, x, false), vec![Value::obj(p), flag]);
    let b1 = vm.native_fn(a::empty, 1, |vm, _, x| go(vm, x, true), vec![Value::obj(p), flag]);
    (Value::obj(a1), Value::obj(b1))
}
pub fn new_cap(vm: &mut Vm, c: Value) -> Res<Cap> {
    if c.to_obj() == vm.intr.promise && c.is_obj() {
        let p = new_promise(vm);
        let (resolve, reject) = resolvers(vm, p);
        return Ok(Cap { promise: Value::obj(p), resolve, reject });
    }
    if !vm.is_ctor(c) {
        return vm.type_err("Promise resolve or reject function is not callable");
    }
    let st = vm.new_obj_with(None, Class::Object, Internal::Vals(Box::new(vec![Value::UNDEF, Value::UNDEF])));
    let ex = vm.native_fn(
        a::empty,
        2,
        |vm, _, x| {
            let s = vm.callee.as_obj().native().data[0].as_obj().vals();
            if !s[0].is_undef() || !s[1].is_undef() {
                return vm.type_err("Promise executor has already been invoked with non-undefined arguments");
            }
            s[0] = arg(x, 0);
            s[1] = arg(x, 1);
            Ok(Value::UNDEF)
        },
        vec![Value::obj(st)],
    );
    let p = vm.construct(c, &[Value::obj(ex)], None)?;
    let s = st.vals();
    if !vm.is_callable(s[0]) || !vm.is_callable(s[1]) {
        return vm.type_err("Promise resolve or reject function is not callable");
    }
    Ok(Cap { promise: p, resolve: s[0], reject: s[1] })
}
/// PromiseResolve for a constructor `c`.
pub fn promise_resolve(vm: &mut Vm, c: Value, v: Value) -> Res {
    if let Some(o) = v.to_obj() {
        if o.class == Class::Promise && vm.get(o, a::constructor)? == c {
            return Ok(v);
        }
    }
    if c.to_obj() == vm.intr.promise {
        let p = new_promise(vm);
        resolve_promise(vm, p, v);
        return Ok(Value::obj(p));
    }
    let cap = new_cap(vm, c)?;
    vm.call(cap.resolve, Value::UNDEF, &[v])?;
    Ok(cap.promise)
}
pub fn intrinsic(vm: &Vm) -> Value {
    Value::obj(vm.intr.promise.unwrap())
}
pub fn perform_then(vm: &mut Vm, p: Obj, r: Reaction) {
    let d = p.promise();
    match d.state {
        0 => d.reactions.push(r),
        s => {
            let rej = s == 2;
            if rej && !d.handled {
                vm.unhandled.retain(|u| *u != p);
            }
            let arg = d.value;
            vm.jobs.push_back(Job::Reaction { handler: if rej { r.err } else { r.ok }, reaction: r, arg, reject: rej });
        }
    }
    d.handled = true;
}
pub fn run_job(vm: &mut Vm, j: Job) {
    match j {
        Job::Callback(f, x) => {
            let x = RVec::from(x);
            if let Err(e) = vm.call(f, Value::UNDEF, &x) {
                let p = new_promise(vm);
                reject_promise(vm, p, e);
            }
        }
        Job::Native(f) => f(vm),
        Job::Thenable { promise, thenable, then } => {
            let t = thenable.as_obj();
            if t.class == Class::Promise
                && then.to_obj() == vm.intr.promise_then
                && t.shape.count == 0
                && t.shape.proto == Some(vm.protos[P::Promise as usize])
            {
                return perform_then(
                    vm,
                    t,
                    Reaction {
                        ok: Value::UNDEF,
                        err: Value::UNDEF,
                        resolve: Value::UNDEF,
                        reject: Value::UNDEF,
                        promise: Value::obj(promise),
                    },
                );
            }
            let (a1, b1) = resolvers(vm, promise);
            if let Err(e) = vm.call(then, thenable, &[a1, b1]) {
                let _ = vm.call(b1, Value::UNDEF, &[e]);
            }
        }
        Job::Reaction { handler, reaction: r, arg, reject } => {
            let res = match handler.to_obj() {
                Some(g) if matches!(g.class, Class::Generator | Class::AsyncGenerator) => {
                    return vm.async_step(g, reject as u8, arg)
                }
                Some(_) => vm.call(handler, Value::UNDEF, &[arg]),
                None => {
                    if reject {
                        Err(arg)
                    } else {
                        Ok(arg)
                    }
                }
            };
            if r.resolve.is_undef() {
                if let Some(p) = r.promise.to_obj() {
                    match res {
                        Ok(v) => resolve_promise(vm, p, v),
                        Err(e) => settle(vm, p, e, true),
                    }
                }
                return;
            }
            let _ = match res {
                Ok(v) => vm.call(r.resolve, Value::UNDEF, &[v]),
                Err(e) => vm.call(r.reject, Value::UNDEF, &[e]),
            };
        }
    }
}
/// `promise.then` for engine code; `ok`/`err` may be undefined.
pub fn then(vm: &mut Vm, p: Obj, ok: Value, err: Value) -> Obj {
    let q = new_promise(vm);
    perform_then(vm, p, Reaction { ok, err, resolve: Value::UNDEF, reject: Value::UNDEF, promise: Value::obj(q) });
    q
}

/// Shared by all, allSettled, any (kinds 0, 1, 2), race (3), allKeyed (4) and allSettledKeyed (5).
fn combine(vm: &mut Vm, t: Value, x: &[Value], kind: i32) -> Res {
    if !t.is_obj() {
        return vm.type_err("Promise combinator called on non-object");
    }
    let cap = new_cap(vm, t)?;
    let r = combine_inner(vm, t, arg(x, 0), &cap, kind);
    if let Err(e) = r {
        vm.call(cap.reject, Value::UNDEF, &[e])?;
    }
    Ok(cap.promise)
}
fn combine_inner(vm: &mut Vm, c: Value, items: Value, cap: &Cap, kind: i32) -> Res<()> {
    let res = vm.get(c.as_obj(), a::resolve)?;
    if !vm.is_callable(res) {
        return vm.type_err("Promise resolve or reject function is not callable");
    }
    let keyed = kind >= 4;
    let mut keys = vec![];
    let mut it = (Value::UNDEF, Value::UNDEF);
    if !keyed {
        it = vm.get_iter(items)?;
    } else if let Some(o) = items.to_obj() {
        keys = vm.own_keys(o)?;
    } else {
        return vm.type_err("Promise.allKeyed expects an object");
    }
    // State: [remaining, values array, resolve, reject]
    let vals = if keyed { vm.new_obj_with(None, Class::Object, Internal::None) } else { vm.new_array(vec![]) };
    let st = Value::obj(vm.new_obj_with(
        None,
        Class::Object,
        Internal::Vals(Box::new(vec![Value::int(1), Value::obj(vals), cap.resolve, cap.reject])),
    ));
    fn finish(vm: &mut Vm, s: Obj, kind: i32) -> Res {
        let v = s.vals();
        v[0] = Value::int(v[0].as_int() - 1);
        if v[0].as_int() > 0 {
            return Ok(Value::UNDEF);
        }
        if kind == 2 {
            let e = vm.new_error(P::AggregateError, "All promises were rejected");
            vm.define(e.as_obj(), a::errors, v[1], WC);
            return vm.call(v[3], Value::UNDEF, &[e]);
        }
        vm.call(v[2], Value::UNDEF, &[v[1]])
    }
    // Element function data: [state, index, called flag, mode]; mode 0 value, 1 fulfilled, 2 rejected, 3 any
    fn elem(vm: &mut Vm, _: Value, x: &[Value]) -> Res {
        let d = &vm.callee.as_obj().native().data;
        let (s, i, f, m) = (d[0].as_obj(), d[1], d[2].as_obj(), d[3].as_int());
        if f.vals()[0] == Value::TRUE {
            return Ok(Value::UNDEF);
        }
        f.vals()[0] = Value::TRUE;
        let mut v = arg(x, 0);
        if m == 1 || m == 2 {
            let o = vm.new_object();
            let t = vm.atom_str(if m == 1 { a::fulfilled } else { a::rejected });
            vm.add_prop(o, a::status, Value::str(t), WEC);
            vm.add_prop(o, if m == 1 { a::value } else { a::reason }, v, WEC);
            v = Value::obj(o);
        }
        let arr = s.vals()[1].as_obj();
        let k = if i.is_int() { PropKey::index(i.as_int() as u32) } else { vm.to_key(i)? };
        vm.define(arr, k, v, WEC);
        finish(vm, s, if m == 3 { 2 } else { 0 })
    }
    let mut i = 0;
    let mut nkey = 0;
    loop {
        let mut k = PropKey::index(i);
        let v = if keyed {
            loop {
                let Some(q) = keys.get(nkey) else { break None };
                nkey += 1;
                k = *q;
                if vm.get_own(items.as_obj(), k)?.is_some_and(|p| p.flags() & E != 0) {
                    break Some(vm.get(items.as_obj(), k)?);
                }
            }
        } else {
            vm.iter_step(it)?
        };
        let Some(v) = v else {
            if kind != 3 {
                finish(vm, st.as_obj(), kind)?;
            }
            return Ok(());
        };
        let r = (|| {
            let (mut ok, mut err) = (cap.resolve, cap.reject);
            if kind != 3 {
                vm.define(vals, k, Value::UNDEF, WEC);
            }
            let next = vm.call(res, c, &[v])?;
            if kind != 3 {
                let flag =
                    Value::obj(vm.new_obj_with(None, Class::Object, Internal::Vals(Box::new(vec![Value::FALSE]))));
                let slot = if keyed { vm.key_value(k) } else { Value::int(i as i32) };
                let f = |vm: &mut Vm, m: i32| {
                    Value::obj(vm.native_fn(a::empty, 1, elem, vec![st, slot, flag, Value::int(m)]))
                };
                match kind % 4 {
                    0 => ok = f(vm, 0),
                    1 => {
                        ok = f(vm, 1);
                        err = f(vm, 2);
                    }
                    _ => err = f(vm, 3),
                }
                let s = st.as_obj().vals();
                s[0] = Value::int(s[0].as_int() + 1);
            }
            vm.invoke(next, a::then, &[ok, err])
        })();
        if let Err(e) = r {
            return Err(if keyed { e } else { vm.iter_close_err(it.0, e) });
        }
        i += 1;
    }
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Promise as usize];
    let c = ctor(
        vm,
        "Promise",
        1,
        |vm, _, x| {
            let nt = vm.nt;
            if nt.is_undef() {
                return vm.type_err("Promise constructor cannot be invoked without 'new'");
            }
            let ex = arg(x, 0);
            if !vm.is_callable(ex) {
                let m = format!("Promise resolver {} is not a function", vm.inspect(ex));
                return vm.type_err(&m);
            }
            let pr = vm.proto_from_ctor(nt, P::Promise)?;
            let p = mk(vm, pr);
            let (a1, b1) = resolvers(vm, p);
            if let Err(e) = vm.call(ex, Value::UNDEF, &[a1, b1]) {
                vm.call(b1, Value::UNDEF, &[e])?;
            }
            Ok(Value::obj(p))
        },
        P::Promise,
    );
    vm.intr.promise = Some(c);
    species_getter(vm, c);
    vm.method(c, "all", 1, |vm, t, x| combine(vm, t, x, 0));
    vm.method(c, "allSettled", 1, |vm, t, x| combine(vm, t, x, 1));
    vm.method(c, "any", 1, |vm, t, x| combine(vm, t, x, 2));
    vm.method(c, "race", 1, |vm, t, x| combine(vm, t, x, 3));
    vm.method(c, "allKeyed", 1, |vm, t, x| combine(vm, t, x, 4));
    vm.method(c, "allSettledKeyed", 1, |vm, t, x| combine(vm, t, x, 5));
    let r = vm.method(c, "resolve", 1, |vm, t, x| {
        if !t.is_obj() {
            return vm.type_err("PromiseResolve called on non-object");
        }
        promise_resolve(vm, t, arg(x, 0))
    });
    vm.intr.promise_resolve = Some(r);
    vm.method(c, "reject", 1, |vm, t, x| {
        let c = new_cap(vm, t)?;
        vm.call(c.reject, Value::UNDEF, &[arg(x, 0)])?;
        Ok(c.promise)
    });
    vm.method(c, "withResolvers", 0, |vm, t, _| {
        let c = new_cap(vm, t)?;
        let o = vm.new_object();
        for (k, v) in [(a::promise, c.promise), (a::resolve, c.resolve), (a::reject, c.reject)] {
            vm.add_prop(o, k, v, WEC);
        }
        Ok(Value::obj(o))
    });
    vm.method(c, "try", 1, |vm, t, x| {
        if !t.is_obj() {
            return vm.type_err("Promise.try called on non-object");
        }
        match vm.call(arg(x, 0), Value::UNDEF, x.get(1..).unwrap_or(&[])) {
            Ok(v) => promise_resolve(vm, t, v),
            Err(e) => {
                let c = new_cap(vm, t)?;
                vm.call(c.reject, Value::UNDEF, &[e])?;
                Ok(c.promise)
            }
        }
    });
    let th = vm.method(p, "then", 2, |vm, t, x| {
        let Some(o) = t.to_obj().filter(|o| o.class == Class::Promise) else {
            let m = format!("Method Promise.prototype.then called on incompatible receiver {}", vm.inspect(t));
            return vm.type_err(&m);
        };
        let f = |vm: &Vm, v: Value| if vm.is_callable(v) { v } else { Value::UNDEF };
        let (ok, err) = (f(vm, arg(x, 0)), f(vm, arg(x, 1)));
        let def = vm.intr.promise.unwrap();
        let c = vm.species(o, def)?;
        if c == def {
            return Ok(Value::obj(then(vm, o, ok, err)));
        }
        let cap = new_cap(vm, Value::obj(c))?;
        perform_then(vm, o, Reaction { ok, err, resolve: cap.resolve, reject: cap.reject, promise: cap.promise });
        Ok(cap.promise)
    });
    vm.intr.promise_then = Some(th);
    vm.method(p, "catch", 1, |vm, t, x| vm.invoke(t, a::then, &[Value::UNDEF, arg(x, 0)]));
    vm.method(p, "finally", 1, |vm, t, x| {
        let Some(o) = t.to_obj() else { return vm.type_err("Promise.prototype.finally called on a non-object") };
        let c = vm.species(o, vm.intr.promise.unwrap())?;
        let f = arg(x, 0);
        if !vm.is_callable(f) {
            return vm.invoke(t, a::then, &[f, f]);
        }
        fn run(vm: &mut Vm, x: &[Value], rej: bool) -> Res {
            let d = vm.callee.as_obj().native().data.clone();
            let r = vm.call(d[1], Value::UNDEF, &[])?;
            let p = promise_resolve(vm, d[0], r)?;
            let k = vm.native_fn(
                a::empty,
                0,
                if rej {
                    |vm, _, _| Err(vm.callee.as_obj().native().data[0])
                } else {
                    |vm, _, _| Ok(vm.callee.as_obj().native().data[0])
                },
                vec![arg(x, 0)],
            );
            vm.invoke(p, a::then, &[Value::obj(k)])
        }
        let a1 = vm.native_fn(a::empty, 1, |vm, _, x| run(vm, x, false), vec![Value::obj(c), f]);
        let b1 = vm.native_fn(a::empty, 1, |vm, _, x| run(vm, x, true), vec![Value::obj(c), f]);
        vm.invoke(t, a::then, &[Value::obj(a1), Value::obj(b1)])
    });
    tag(vm, p, "Promise");
}
