use super::*;

pub fn make(vm: &mut Vm, x: &[Value], p: P, mi: usize) -> Res<Obj> {
    let nt = if vm.nt.is_undef() { vm.callee } else { vm.nt };
    let o = vm.from_ctor(nt, p, Class::Error, Internal::None)?;
    let m = arg(x, mi);
    let msg = if m.is_undef() { None } else { Some(Value::str(vm.to_str(m)?)) };
    vm.capture_stack(o, msg);
    if let Some(m) = msg {
        vm.define(o, a::message, m, WC);
    }
    if let Some(q) = arg(x, mi + 1).to_obj() {
        if vm.has(q, a::cause)? {
            let c = vm.get(q, a::cause)?;
            vm.define(o, a::cause, c, WC);
        }
    }
    Ok(o)
}
pub fn init(vm: &mut Vm) {
    let ec = ctor(vm, "Error", 1, |vm, _, x| Ok(Value::obj(make(vm, x, P::Error, 0)?)), P::Error);
    vm.method(ec, "captureStackTrace", 2, |vm, _, x| {
        if let Some(o) = arg(x, 0).to_obj() {
            let n = vm.get(o, a::name)?;
            let n = if n.is_str() { n.as_str().to_rust() } else { "Error".into() };
            let m = vm.get(o, a::message)?;
            let m =
                if m.is_str() && m.as_str().len() > 0 { format!(": {}", m.as_str().to_rust()) } else { String::new() };
            let s = format!("{n}{m}{}", vm.stack_trace());
            let v = vm.str(&s);
            vm.define(o, a::stack, v, WC);
        }
        Ok(Value::UNDEF)
    });
    vm.method(ec, "isError", 1, |_, _, x| Ok(Value::bool(arg(x, 0).to_obj().is_some_and(|o| o.class == Class::Error))));
    let k = vm.intern("stackTraceLimit");
    vm.define(ec, k, Value::int(10), WEC);
    macro_rules! sub { ($($n:ident),*) => { $({ let c = ctor(vm, stringify!($n), 1, |vm, _, x| Ok(Value::obj(make(vm, x, P::$n, 0)?)), P::$n); vm.set_proto_raw(c, Some(ec)); })* }; }
    sub!(TypeError, RangeError, SyntaxError, ReferenceError, EvalError, URIError);
    let c = ctor(
        vm,
        "AggregateError",
        2,
        |vm, _, x| {
            let o = make(vm, x, P::AggregateError, 1)?;
            let v = vm.collect(arg(x, 0))?;
            let arr = vm.new_array(v.clone());
            vm.define(o, a::errors, Value::obj(arr), WC);
            Ok(Value::obj(o))
        },
        P::AggregateError,
    );
    vm.set_proto_raw(c, Some(ec));
    let c = ctor(
        vm,
        "SuppressedError",
        3,
        |vm, _, x| {
            let o = make(vm, &x[..x.len().min(3)], P::SuppressedError, 2)?;
            vm.define(o, a::error, arg(x, 0), WC);
            vm.define(o, a::suppressed, arg(x, 1), WC);
            Ok(Value::obj(o))
        },
        P::SuppressedError,
    );
    vm.set_proto_raw(c, Some(ec));
    for (p, n) in [
        (P::Error, "Error"),
        (P::TypeError, "TypeError"),
        (P::RangeError, "RangeError"),
        (P::SyntaxError, "SyntaxError"),
        (P::ReferenceError, "ReferenceError"),
        (P::EvalError, "EvalError"),
        (P::URIError, "URIError"),
        (P::AggregateError, "AggregateError"),
        (P::SuppressedError, "SuppressedError"),
        (P::CompileError, "CompileError"),
        (P::LinkError, "LinkError"),
        (P::RuntimeError, "RuntimeError"),
    ] {
        let o = vm.protos[p as usize];
        let v = vm.str(n);
        vm.define(o, a::name, v, WC);
        let v = vm.str("");
        vm.define(o, a::message, v, WC);
    }
    let p = vm.protos[P::Error as usize];
    let get: NativeFn = |vm, t, _| match t.to_obj() {
        None => vm.type_err("The receiver of Error.prototype.stack must be an object"),
        Some(o) if o.class == Class::Error => Ok(if o.prim().is_str() { o.prim() } else { vm.str("") }),
        Some(_) => Ok(Value::UNDEF),
    };
    let set: NativeFn = |vm, t, x| {
        let (Some(o), true) = (t.to_obj(), arg(x, 0).is_str()) else {
            return vm.type_err("Error.prototype.stack can only be set to a string, on an object");
        };
        if o == vm.protos[P::Error as usize] {
            return vm.type_err("Cannot assign to the stack property of Error.prototype");
        }
        if vm.get_own(o, a::stack)?.is_some() {
            vm.put(o, a::stack, x[0])?;
        } else {
            vm.create_data_throw(o, a::stack, x[0])?;
        }
        Ok(Value::UNDEF)
    };
    vm.accessor(p, a::stack, Some(get), Some(set));
    vm.method(p, "toString", 0, |vm, t, _| {
        let Some(o) = t.to_obj() else {
            return vm.type_err("Error.prototype.toString requires that 'this' be an Object");
        };
        let n = vm.get(o, a::name)?;
        let n = if n.is_undef() { "Error".into() } else { vm.to_rust(n)? };
        let m = vm.get(o, a::message)?;
        let m = if m.is_undef() { String::new() } else { vm.to_rust(m)? };
        let s = if n.is_empty() {
            m
        } else if m.is_empty() {
            n
        } else {
            format!("{n}: {m}")
        };
        Ok(vm.str(&s))
    });
}
