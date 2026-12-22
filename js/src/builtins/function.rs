use super::*;
use crate::ast::FnKind;
use crate::bytecode::Source;
use crate::gc::RVec;

pub fn has_instance(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let Some(c) = t.to_obj() else { return Ok(Value::FALSE) };
    Ok(Value::bool(vm.ordinary_instance(c, arg(x, 0))?))
}

/// Shared by Function, GeneratorFunction, AsyncFunction and AsyncGeneratorFunction.
fn dynamic(vm: &mut Vm, x: &[Value], pre: &str, p: P) -> Res {
    let nt = vm.nt;
    let callee = vm.callee;
    let mut lone = false;
    let mut text = |vm: &mut Vm, v: Value| -> Res<String> {
        let (s, l) = vm.to_str(v)?.view().to_source();
        lone |= l;
        Ok(s)
    };
    let mut ps = vec![];
    for v in &x[..x.len().saturating_sub(1)] {
        ps.push(text(vm, *v)?);
    }
    let body = if x.is_empty() { String::new() } else { text(vm, x[x.len() - 1])? };
    let params = ps.join(",");
    let src = format!("({pre} anonymous({params}\n) {{\n{body}\n}})");
    // Parameters and body must each be valid on their own.
    for t in [format!("({pre} anonymous(\n) {{\n{body}\n}})"), format!("({pre} anonymous({params}\n) {{\n}})")] {
        let s = Source::new(&t, "anonymous");
        let mut e = None;
        let old = std::mem::replace(&mut vm.lone, lone);
        let r = crate::parser::parse_function_expr(vm, &s.text.clone());
        vm.lone = old;
        if let Err(x) = r {
            e = Some(vm.syntax_error(&x.msg, &s, x.pos));
        }
        if let Some(e) = e {
            return Err(e);
        }
    }
    let len = src.len() as u32;
    let s = Source::inside((src, lone), "anonymous", vm.referrer());
    let c = vm.compile(&s, FnKind::Program, vec![], Default::default())?;
    let f = vm.closure_from(c, None);
    let g = Value::obj(vm.global);
    let r = vm.call(Value::obj(f), g, &[])?;
    let o = r.as_obj();
    let rg = o.closure().unwrap().code;
    rg.m().range = (1, len - 1);
    let pr = vm.proto_from_ctor(if nt.is_undef() { callee } else { nt }, p)?;
    if o.shape.proto != Some(pr) {
        vm.materialize(o);
        vm.set_proto_raw(o, Some(pr));
    }
    Ok(r)
}
pub fn to_source(vm: &Vm, o: Obj) -> String {
    match &o.int {
        Internal::Closure(c) if c.code.src.name == "native" => {
            let n = if c.code.name == PropKey::NONE { String::new() } else { vm.key_name(c.code.name) };
            format!("function {n}() {{ [native code] }}")
        }
        Internal::Closure(c) => {
            c.code.src.text.get(c.code.range.0 as usize..c.code.range.1 as usize).unwrap_or("").to_string()
        }
        Internal::Native(n) => format!(
            "function {}() {{ [native code] }}",
            if n.name == PropKey::NONE {
                String::new()
            } else {
                let s = vm.key_name(n.name);
                if s.contains(['$', '&', '`', '\'', '+']) {
                    // Not a property name, as in `RegExp["$&"]`.
                    String::new()
                } else if vm.key_is_sym(n.name) {
                    format!("[{}]", &s[7..s.len() - 1])
                } else {
                    s
                }
            }
        ),
        _ => "function () { [native code] }".into(),
    }
}
/// Gives the wrapper `f` the name and the remaining length of `target`.
pub fn copy_name(vm: &mut Vm, f: Obj, target: Obj, args: f64, pre: &str) -> Res<()> {
    let mut len = 0.0;
    if vm.get_own(target, a::length)?.is_some() {
        let l = vm.get(target, a::length)?;
        if l.is_num() {
            let l = l.as_num();
            len = if l == f64::INFINITY { l } else { (l.trunc() - args).max(0.0) };
        }
    }
    vm.define(f, a::length, Value::num(len), C);
    let n = vm.get(target, a::name)?;
    let n = if n.is_str() { n } else { vm.str("") };
    let pre = vm.str(pre);
    let n = vm.concat(pre.as_str(), n.as_str())?;
    vm.define(f, a::name, n, C);
    Ok(())
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Function as usize];
    let f = ctor(vm, "Function", 1, |vm, _, x| dynamic(vm, x, "function", P::Function), P::Function);
    let tte = vm.native_fn(PropKey::NONE, 0, |vm, t, _| {
        // Reading these from a sloppy function is not an error.
        if t.to_obj().and_then(|o| o.closure()).is_some_and(|c| {
            let c = c.code;
            !(c.strict || c.arrow || c.is_gen || c.is_async) && t.as_obj().is_ctor()
        }) {
            return Ok(Value::UNDEF);
        }
        vm.type_err("'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions or the arguments objects for calls to them")
    }, vec![]);
    vm.materialize(tte);
    for k in [a::length, a::name] {
        let v = if k == a::length { Value::int(0) } else { vm.str("") };
        let _ = vm.define_own(tte, k, Desc::data(v, 0));
    }
    let _ = vm.prevent_ext(tte);
    vm.intr.throw_type_error = Some(tte);
    for k in ["caller", "arguments"] {
        let k = vm.intern(k);
        let t = Some(Value::obj(tte));
        let _ = vm.define_own(p, k, Desc { get: t, set: t, mask: E | C, bits: C, value: None });
    }
    vm.method(p, "call", 1, |vm, t, x| {
        if !vm.is_callable(t) {
            return vm.type_err("Function.prototype.call was called on a non-function");
        }
        vm.call(t, arg(x, 0), x.get(1..).unwrap_or(&[]))
    });
    vm.method(p, "apply", 2, |vm, t, x| {
        if !vm.is_callable(t) {
            return vm.type_err("Function.prototype.apply was called on a non-function");
        }
        if arg(x, 1).is_nullish() {
            return vm.call(t, arg(x, 0), &[]);
        }
        let v = vm.list_from(x[1])?;
        vm.call(t, x[0], &v)
    });
    vm.method(p, "bind", 1, |vm, t, x| {
        let Some(o) = t.to_obj().filter(|o| o.callable()) else {
            return vm.type_err("Bind must be called on a function");
        };
        let args = x.get(1..).unwrap_or(&[]).to_vec();
        let n = args.len() as f64;
        let pr = vm.get_proto(o)?;
        let mut b =
            vm.new_obj_with(pr, Class::Function, Internal::Bound(Box::new(Bound { target: o, this: arg(x, 0), args })));
        b.flags |= F_CALLABLE | o.flags & F_CTOR;
        copy_name(vm, b, o, n, "bound ")?;
        Ok(Value::obj(b))
    });
    vm.method(p, "toString", 0, |vm, t, _| {
        let Some(o) = t.to_obj().filter(|o| o.callable()) else {
            return vm.type_err("Function.prototype.toString requires that 'this' be a Function");
        };
        let mut s: Vec<u16> = to_source(vm, o).encode_utf16().collect();
        if o.closure().is_some_and(|c| c.code.src.lone) {
            restore_lone(&mut s);
        }
        Ok(vm.str16(s))
    });
    let h = vm.func("[Symbol.hasInstance]", 1, has_instance);
    let k = vm.sym.has_instance.key;
    vm.define(p, k, Value::obj(h), 0);
    // The other function kinds are not globals.
    for (n, p, pre, tp) in [
        ("GeneratorFunction", P::GenFn, 0, Some(P::Generator)),
        ("AsyncFunction", P::AsyncFn, 1, None),
        ("AsyncGeneratorFunction", P::AsyncGenFn, 2, Some(P::AsyncGenerator)),
    ] {
        let pr = vm.protos[p as usize];
        let fs: [NativeFn; 3] = [
            |vm, _, x| dynamic(vm, x, "function*", P::GenFn),
            |vm, _, x| dynamic(vm, x, "async function", P::AsyncFn),
            |vm, _, x| dynamic(vm, x, "async function*", P::AsyncGenFn),
        ];
        let c = ctor_with(vm, n, 1, fs[pre], pr);
        vm.set_proto_raw(c, Some(f));
        vm.define(pr, a::constructor, Value::obj(c), C);
        tag(vm, pr, n);
        if let Some(q) = tp {
            let q = vm.protos[q as usize];
            vm.define(pr, a::prototype, Value::obj(q), C);
            vm.define(q, a::constructor, Value::obj(pr), C);
        }
    }
    let _ = RVec::new();
}
