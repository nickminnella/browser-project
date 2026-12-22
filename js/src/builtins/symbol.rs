use super::*;

fn this_sym(vm: &mut Vm, t: Value) -> Res<Sym> {
    if t.is_sym() {
        return Ok(t.as_sym());
    }
    if let Some(o) = t.to_obj() {
        if o.class == Class::Symbol {
            return Ok(o.prim().as_sym());
        }
    }
    vm.type_err("not a symbol")
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Symbol as usize];
    let c = ctor(
        vm,
        "Symbol",
        0,
        |vm, _, x| {
            if !vm.nt.is_undef() {
                return vm.type_err("Symbol is not a constructor");
            }
            let d = arg(x, 0);
            let d = if d.is_undef() { None } else { Some(vm.to_str(d)?) };
            Ok(Value::sym(vm.atoms.symbol(&mut vm.heap, d, false)))
        },
        P::Symbol,
    );
    let s = &vm.sym;
    let all = [
        ("iterator", s.iterator),
        ("asyncIterator", s.async_iterator),
        ("hasInstance", s.has_instance),
        ("toPrimitive", s.to_primitive),
        ("toStringTag", s.to_string_tag),
        ("species", s.species),
        ("isConcatSpreadable", s.is_concat_spreadable),
        ("unscopables", s.unscopables),
        ("match", s.match_),
        ("matchAll", s.match_all),
        ("replace", s.replace),
        ("search", s.search),
        ("split", s.split),
        ("dispose", s.dispose),
        ("asyncDispose", s.async_dispose),
    ];
    for (n, s) in all {
        let k = vm.intern(n);
        vm.define(c, k, Value::sym(s), 0);
    }
    vm.method(c, "for", 1, |vm, _, x| {
        let s = vm.to_str(arg(x, 0))?;
        let k = s.to_rust();
        if let Some(s) = vm.symbols.get(&k) {
            return Ok(Value::sym(*s));
        }
        let y = vm.atoms.symbol(&mut vm.heap, Some(s), false);
        y.m().registered = true;
        vm.symbols.insert(k, y);
        Ok(Value::sym(y))
    });
    vm.method(c, "keyFor", 1, |vm, _, x| {
        let s = arg(x, 0);
        if !s.is_sym() {
            let m = format!("{} is not a symbol", vm.inspect(s));
            return vm.type_err(&m);
        }
        let s = s.as_sym();
        Ok(if s.registered { Value::str(s.desc.unwrap()) } else { Value::UNDEF })
    });
    vm.method(p, "toString", 0, |vm, t, _| {
        let s = this_sym(vm, t)?;
        let s = vm.key_name(s.key);
        Ok(vm.str(&s))
    });
    vm.method(p, "valueOf", 0, |vm, t, _| Ok(Value::sym(this_sym(vm, t)?)));
    vm.getter(p, "description", |vm, t, _| Ok(this_sym(vm, t)?.desc.map_or(Value::UNDEF, Value::str)));
    tag(vm, p, "Symbol");
    let f = vm.func("[Symbol.toPrimitive]", 1, |vm, t, _| Ok(Value::sym(this_sym(vm, t)?)));
    let k = vm.sym.to_primitive.key;
    vm.define(p, k, Value::obj(f), C);
}
