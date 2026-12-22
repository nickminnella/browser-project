//! ShadowRealm: code that runs against its own set of built-ins and shares
//! only primitives and wrapped functions with the outside.
use super::*;
use crate::ast::FnKind;
use crate::bytecode::Source;
use crate::gc::RVec;
use crate::module;
use crate::object::Reaction;
use promise::{new_promise, perform_then};

fn realm(vm: &mut Vm, t: Value) -> Res<u32> {
    match t.to_obj().filter(|o| o.class == Class::ShadowRealm) {
        Some(o) => Ok(o.alen),
        None => vm.type_err("ShadowRealm method called on incompatible receiver"),
    }
}
/// The TypeError that stands for `e`, thrown in another realm. Runs no code of that realm.
fn foreign_error(vm: &mut Vm, e: Value) -> Value {
    let s = match e.to_obj() {
        None => vm.inspect(e),
        Some(o) => {
            let mut part = |mut o: Obj, k| loop {
                if o.has(F_EXOTIC) {
                    return None;
                }
                match (vm.own_raw(o, k), o.shape.proto) {
                    (Some(Prop::Data(v, _)), _) if v.is_str() => return Some(v.as_str().to_rust()),
                    (None, Some(p)) => o = p,
                    _ => return None,
                }
            };
            match (part(o, a::name), part(o, a::message)) {
                (Some(n), Some(m)) if m.is_empty() => n,
                (Some(n), Some(m)) => format!("{n}: {m}"),
                _ => "an object".into(),
            }
        }
    };
    vm.new_error(P::TypeError, &format!("ShadowRealm code threw {s}"))
}
/// GetWrappedValue for the current realm.
fn wrap(vm: &mut Vm, v: Value) -> Res {
    let Some(o) = v.to_obj() else { return Ok(v) };
    if !o.callable() {
        return vm.type_err("Only primitives and functions can cross a ShadowRealm boundary");
    }
    let f = vm.native_fn(a::empty, 0, call_wrapped, vec![v]);
    f.m().flags &= !F_LAZY;
    if let Err(e) = function::copy_name(vm, f, o, 0.0, "") {
        return Err(foreign_error(vm, e));
    }
    Ok(Value::obj(f))
}
fn call_wrapped(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let f = vm.callee.as_obj().native().data[0];
    let r = vm.realm_of(f.as_obj())?;
    let mut args = RVec::new();
    for v in x.iter().chain([&t]) {
        if v.to_obj().is_some_and(|o| !o.callable()) {
            wrap(vm, *v)?;
        }
        // Errors must belong to this realm, the functions to the other one.
        match vm.in_realm(r, |vm| wrap(vm, *v)) {
            Ok(v) => args.push(v),
            Err(e) => return Err(foreign_error(vm, e)),
        }
    }
    let this = args.pop().unwrap();
    match vm.call(f, this, &args) {
        Ok(v) => wrap(vm, v),
        Err(e) => Err(foreign_error(vm, e)),
    }
}
pub fn init(vm: &mut Vm) {
    let make: NativeFn = |vm, _, _| {
        let nt = vm.nt;
        if nt.is_undef() {
            return vm.type_err("Constructor ShadowRealm requires 'new'");
        }
        let mut o = vm.from_ctor(nt, P::ShadowRealm, Class::ShadowRealm, Internal::None)?;
        o.alen = vm.create_realm();
        Ok(Value::obj(o))
    };
    ctor(vm, "ShadowRealm", 0, make, P::ShadowRealm);
    let p = vm.protos[P::ShadowRealm as usize];
    tag(vm, p, "ShadowRealm");
    vm.method(p, "evaluate", 1, |vm, t, x| {
        let r = realm(vm, t)?;
        let v = arg(x, 0);
        if !v.is_str() {
            return vm.type_err("ShadowRealm.prototype.evaluate expects a string");
        }
        let s = Source::inside(v.as_str().view().to_source(), "<eval>", vm.referrer());
        let c = vm.compile(&s, FnKind::Eval, vec![], Default::default())?;
        let v = vm.in_realm(r, |vm| {
            let f = vm.closure_from(c, None);
            vm.call(Value::obj(f), Value::obj(vm.global), &[])
        });
        match v {
            Ok(v) => wrap(vm, v),
            Err(e) => Err(foreign_error(vm, e)),
        }
    });
    vm.method(p, "importValue", 2, |vm, t, x| {
        let r = realm(vm, t)?;
        let s = Value::str(vm.to_str(arg(x, 0))?);
        let n = arg(x, 1);
        if !n.is_str() {
            return vm.type_err("The export name must be a string");
        }
        let from = vm.referrer();
        let q = vm.in_realm(r, |vm| module::import_call(vm, s, Value::UNDEF, &from, module::Phase::Evaluate)).as_obj();
        let p = new_promise(vm);
        let ok = vm.native_fn(
            a::empty,
            1,
            |vm, _, x| {
                let k = vm.key_of_str(vm.callee.as_obj().native().data[0].as_str());
                let o = x[0].as_obj();
                match vm.get_own(o, k) {
                    Ok(None) => {
                        let m = format!("The module has no export named '{}'", vm.key_name(k));
                        vm.type_err(&m)
                    }
                    _ => match vm.get(o, k) {
                        Ok(v) => wrap(vm, v),
                        Err(e) => Err(foreign_error(vm, e)),
                    },
                }
            },
            vec![n],
        );
        let err = vm.native_fn(a::empty, 1, |vm, _, x| Err(foreign_error(vm, x[0])), vec![]);
        perform_then(
            vm,
            q,
            Reaction {
                ok: Value::obj(ok),
                err: Value::obj(err),
                resolve: Value::UNDEF,
                reject: Value::UNDEF,
                promise: Value::obj(p),
            },
        );
        Ok(Value::obj(p))
    });
}
