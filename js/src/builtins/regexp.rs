use super::*;
use crate::gc::RVec;
use crate::regexp::*;
use std::rc::Rc;

pub fn create(vm: &mut Vm, src: Str, flags: Str) -> Res {
    let p = vm.protos[P::RegExp as usize];
    let o = alloc(vm, p)?;
    init_re(vm, o, src, flags)?;
    Ok(Value::obj(o))
}
fn alloc(vm: &mut Vm, p: Obj) -> Res<Obj> {
    let o = vm.new_obj_with(Some(p), Class::RegExp, Internal::None);
    vm.add_prop(o, a::last_index, Value::int(0), W);
    Ok(o)
}
thread_local! { static CACHE: std::cell::RefCell<Vec<(String, String, Rc<Program>)>> = const { std::cell::RefCell::new(vec![]) }; }
fn init_re(vm: &mut Vm, o: Obj, src: Str, flags: Str) -> Res<()> {
    let (fs, ss) = (flags.to_rust(), src.to_rust());
    let hit = CACHE.with(|c| c.borrow().iter().find(|e| e.0 == ss && e.1 == fs).map(|e| e.2.clone()));
    let prog = match hit {
        Some(p) => p,
        None => {
            let r = parse_flags(&fs).and_then(|f| compile(src.view(), f));
            match r {
                Ok(p) => {
                    let p = Rc::new(p);
                    if ss.len() < 500 {
                        CACHE.with(|c| {
                            let mut c = c.borrow_mut();
                            if c.len() >= 64 {
                                c.remove(0);
                            }
                            c.push((ss, fs.clone(), p.clone()));
                        });
                    }
                    p
                }
                Err(m) => {
                    let m = if m.contains("flags") {
                        format!("Invalid flags supplied to RegExp constructor '{fs}'")
                    } else {
                        format!("Invalid regular expression: /{ss}/{fs}: {m}")
                    };
                    return Err(vm.new_error(P::SyntaxError, &m));
                }
            }
        }
    };
    let realm = data(o).map_or(vm.realm, |d| d.realm);
    o.m().int = Internal::RegExp(Box::new(RegData { prog, source: src, flags: fs, realm }));
    vm.put(o, a::last_index, Value::int(0))
}
fn data<'a>(o: Obj) -> Option<&'a RegData> {
    if let Internal::RegExp(r) = &o.int {
        Some(unsafe { &*(&**r as *const RegData) })
    } else {
        None
    }
}
fn is_regexp(vm: &mut Vm, v: Value) -> Res<bool> {
    let Some(o) = v.to_obj() else { return Ok(false) };
    let k = vm.sym.match_.key;
    let m = vm.get(o, k)?;
    Ok(if m.is_undef() { o.class == Class::RegExp } else { m.truthy() })
}
pub fn check_not_regexp(vm: &mut Vm, v: Value, n: &str) -> Res<()> {
    if is_regexp(vm, v)? {
        let m = format!("First argument to String.prototype.{n} must not be a regular expression");
        return vm.type_err(&m);
    }
    Ok(())
}
/// RegExpBuiltinExec returning raw captures.
fn exec_raw(vm: &mut Vm, o: Obj, s: Str) -> Res<Option<Vec<usize>>> {
    let r = data(o).unwrap();
    let li = vm.get(o, a::last_index)?;
    let li = vm.to_length(li)?;
    let f = r.prog.flags;
    let stateful = f.g || f.y;
    let at = if stateful { li } else { 0.0 };
    if at > s.len() as f64 {
        if stateful {
            vm.put(o, a::last_index, Value::int(0))?;
        }
        return Ok(None);
    }
    let mut at = at as usize;
    if (f.u || f.v) && at > 0 && at < s.len() && s.at(at) & 0xFC00 == 0xDC00 && s.at(at - 1) & 0xFC00 == 0xD800 {
        at -= 1;
    }
    let prog = r.prog.clone();
    let m = if f.y { prog.match_at(s.view(), at) } else { prog.search(s.view(), at) };
    let Ok(m) = m else { return vm.range_err("Regular expression too complex") };
    if let Some(c) = &m {
        remember(vm, s, c);
    }
    match &m {
        None => {
            if stateful {
                vm.put(o, a::last_index, Value::int(0))?;
            }
        }
        Some(c) => {
            if stateful {
                vm.put(o, a::last_index, Value::from(c[1]))?;
            }
        }
    }
    Ok(m)
}
/// Backs the legacy `RegExp.$1`, `RegExp.lastMatch` and friends.
fn remember(vm: &mut Vm, s: Str, c: &[usize]) {
    let l = &mut vm.last_match;
    l.0 = Value::str(s);
    l.1.clear();
    l.1.extend_from_slice(&c[..c.len().min(20)]);
}
fn legacy_this(vm: &mut Vm, t: Value) -> Res<()> {
    if t.to_obj().is_none_or(|o| vm.intr.regexp != Some(o)) {
        return vm.type_err("RegExp static accessor called on incompatible receiver");
    }
    Ok(())
}
fn legacy(vm: &mut Vm, t: Value, n: usize) -> Res {
    legacy_this(vm, t)?;
    let (s, c) = (vm.last_match.0, vm.last_match.1.clone());
    if !s.is_str() {
        return Ok(vm.str(""));
    }
    let v = s.as_str().view();
    let (b, e) = match n {
        10 => return Ok(s),
        11 => (0, c[0]),
        12 => (c[1], v.len()),
        13 => {
            if c.len() > 2 {
                (c[c.len() - 2], c[c.len() - 1])
            } else {
                (0, 0)
            }
        }
        n => (*c.get(n * 2).unwrap_or(&NONE), *c.get(n * 2 + 1).unwrap_or(&NONE)),
    };
    if b == NONE || e == NONE {
        return Ok(vm.str(""));
    }
    Ok(vm.str_view(v.slice(b, e)))
}
fn cap(vm: &mut Vm, s: Str, c: &[usize], i: usize) -> Value {
    if c[i * 2] == NONE || c[i * 2 + 1] == NONE {
        Value::UNDEF
    } else {
        vm.str_view(s.view().slice(c[i * 2], c[i * 2 + 1]))
    }
}
fn result(vm: &mut Vm, o: Obj, s: Str, c: &[usize]) -> Value {
    let r = data(o).unwrap();
    let n = c.len() / 2;
    let v: Vec<Value> = (0..n).map(|i| cap(vm, s, c, i)).collect();
    let arr = vm.new_array(v.clone());
    vm.add_prop(arr, a::index, Value::from(c[0]), WEC);
    vm.add_prop(arr, a::input, Value::str(s), WEC);
    let mk = |vm: &mut Vm, vals: &[Value]| -> Value {
        if r.prog.names.is_empty() {
            return Value::UNDEF;
        }
        let g = vm.new_obj_with(None, Class::Object, Internal::None);
        for (n, gs) in &r.prog.names {
            let v = gs.iter().map(|i| vals[*i as usize]).find(|v| !v.is_undef()).unwrap_or(Value::UNDEF);
            let k = vm.key(n);
            vm.add_data(g, k, v, WEC);
        }
        Value::obj(g)
    };
    let g = mk(vm, &v);
    vm.add_prop(arr, a::groups, g, WEC);
    if r.prog.flags.d {
        let iv: Vec<Value> = (0..n)
            .map(|i| {
                if c[i * 2] == NONE {
                    Value::UNDEF
                } else {
                    Value::obj(vm.new_array(vec![Value::from(c[i * 2]), Value::from(c[i * 2 + 1])]))
                }
            })
            .collect();
        let ia = vm.new_array(iv.clone());
        let g = mk(vm, &iv);
        vm.add_prop(ia, a::groups, g, WEC);
        vm.add_prop(arr, a::indices, Value::obj(ia), WEC);
    }
    Value::obj(arr)
}
/// RegExpExec: honours a user-defined `exec`.
fn exec(vm: &mut Vm, o: Obj, s: Str) -> Res {
    let e = vm.get(o, a::exec)?;
    if vm.is_callable(e) && !(e.to_obj() == vm.intr.regexp_exec && o.class == Class::RegExp) {
        let r = vm.call(e, Value::obj(o), &[Value::str(s)])?;
        if !r.is_obj() && !r.is_null() {
            return vm.type_err("object null is not a function");
        }
        return Ok(r);
    }
    if data(o).is_none() {
        return vm.type_err("RegExp.prototype.exec called on incompatible receiver");
    }
    Ok(match exec_raw(vm, o, s)? {
        Some(c) => result(vm, o, s, &c),
        None => Value::NULL,
    })
}
/// True when nothing about this regexp's protocol has been overridden.
fn pristine(vm: &mut Vm, o: Obj) -> bool {
    let p = vm.protos[P::RegExp as usize];
    o.class == Class::RegExp
        && data(o).is_some()
        && o.shape.proto == Some(p)
        && o.shape.count == 1
        && matches!(vm.own_raw(p, a::exec), Some(Prop::Data(v, _)) if v.to_obj() == vm.intr.regexp_exec)
        && matches!(vm.own_raw(p, a::flags), Some(Prop::Acc(g, _, _)) if vm.roots.first() == Some(&g))
}
fn adv(s: Str, i: f64, uni: bool) -> f64 {
    if uni && i < s.len() as f64 {
        i + s.view().cp(i as usize).1 as f64
    } else {
        i + 1.0
    }
}
fn this_obj(vm: &mut Vm, t: Value) -> Res<Obj> {
    match t.to_obj() {
        Some(o) => Ok(o),
        None => vm.type_err("RegExp method called on incompatible receiver"),
    }
}
fn flags_of(vm: &mut Vm, o: Obj) -> Res<String> {
    let f = vm.get(o, a::flags)?;
    vm.to_rust(f)
}

/// GetSubstitution.
pub fn expand(
    vm: &mut Vm,
    out: &mut Vec<u16>,
    tpl: View,
    s: Str,
    m: (usize, usize),
    caps: &[Value],
    groups: Value,
) -> Res<()> {
    let mut i = 0;
    while i < tpl.len() {
        let c = tpl.at(i);
        if c != 36 || i + 1 >= tpl.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let d = tpl.at(i + 1);
        match d {
            36 => {
                out.push(36);
                i += 2;
            }
            38 => {
                out.extend(s.view().slice(m.0, m.1).iter());
                i += 2;
            }
            96 => {
                out.extend(s.view().slice(0, m.0).iter());
                i += 2;
            }
            39 => {
                out.extend(s.view().slice(m.1.min(s.len()), s.len()).iter());
                i += 2;
            }
            48..=57 => {
                let mut n = (d - 48) as usize;
                let mut l = 2;
                if i + 2 < tpl.len() && (48..58).contains(&tpl.at(i + 2)) {
                    let n2 = n * 10 + (tpl.at(i + 2) - 48) as usize;
                    if n2 >= 1 && n2 <= caps.len() {
                        n = n2;
                        l = 3;
                    }
                }
                if n >= 1 && n <= caps.len() {
                    if !caps[n - 1].is_undef() {
                        out.extend(caps[n - 1].as_str().view().iter());
                    }
                    i += l;
                } else {
                    out.push(36);
                    i += 1;
                }
            }
            60 if !groups.is_undef() => match tpl.find(View::L(b">"), i) {
                None => {
                    out.push(36);
                    i += 1;
                }
                Some(e) => {
                    let n = vm.str_view(tpl.slice(i + 2, e));
                    let k = vm.to_key(n)?;
                    let v = vm.get(groups.as_obj(), k)?;
                    if !v.is_undef() {
                        let v = vm.to_str(v)?;
                        out.extend(v.view().iter());
                    }
                    i = e + 1;
                }
            },
            _ => {
                out.push(36);
                i += 1;
            }
        }
    }
    Ok(())
}
fn replace(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let o = this_obj(vm, t)?;
    let s = vm.to_str(arg(x, 0))?;
    let mut rep = arg(x, 1);
    let func = vm.is_callable(rep);
    if !func {
        rep = Value::str(vm.to_str(rep)?);
    }
    let mut out: Vec<u16> = vec![];
    let mut pos = 0;
    if pristine(vm, o) {
        // Fast path: no observable protocol steps.
        let r = data(o).unwrap();
        let f = r.prog.flags;
        let prog = r.prog.clone();
        let mut at = 0;
        if f.g {
            vm.put(o, a::last_index, Value::int(0))?;
        } else if f.y {
            let l = vm.get(o, a::last_index)?;
            let l = vm.to_length(l)?;
            if l > s.len() as f64 {
                vm.put(o, a::last_index, Value::int(0))?;
                return Ok(Value::str(s));
            }
            at = l as usize;
        }
        let mut any = false;
        while at <= s.len() {
            let m = if f.y { prog.match_at(s.view(), at) } else { prog.search(s.view(), at) };
            let Ok(m) = m else { return vm.range_err("Regular expression too complex") };
            let Some(c) = m else {
                if f.y {
                    vm.put(o, a::last_index, Value::int(0))?;
                }
                break;
            };
            any = true;
            remember(vm, s, &c);
            out.extend(s.view().slice(pos, c[0]).iter());
            let n = c.len() / 2;
            if func || n > 1 || rep.as_str().view().find(View::L(b"$"), 0).is_some() {
                let mut v = RVec::from((0..n).map(|i| cap(vm, s, &c, i)).collect());
                let groups = if prog.names.is_empty() {
                    Value::UNDEF
                } else {
                    let g = vm.new_obj_with(None, Class::Object, Internal::None);
                    for (n, gs) in &prog.names {
                        let y = gs.iter().map(|i| v[*i as usize]).find(|v| !v.is_undef()).unwrap_or(Value::UNDEF);
                        let k = vm.key(n);
                        vm.add_data(g, k, y, WEC);
                    }
                    Value::obj(g)
                };
                if func {
                    v.push(Value::from(c[0]));
                    v.push(Value::str(s));
                    if !groups.is_undef() {
                        v.push(groups);
                    }
                    let r = vm.call(rep, Value::UNDEF, &v)?;
                    let r = vm.to_str(r)?;
                    out.extend(r.view().iter());
                } else {
                    expand(vm, &mut out, rep.as_str().view(), s, (c[0], c[1]), &v[1..], groups)?;
                }
            } else {
                out.extend(rep.as_str().view().iter());
            }
            pos = c[1];
            if !f.g {
                if f.y {
                    vm.put(o, a::last_index, Value::from(c[1]))?;
                }
                break;
            }
            at = if c[1] == c[0] { adv(s, c[1] as f64, f.u || f.v) as usize } else { c[1] };
        }
        if !any {
            return Ok(Value::str(s));
        }
        out.extend(s.view().slice(pos, s.len()).iter());
        return Ok(vm.str16(out));
    }
    let fl = flags_of(vm, o)?;
    let (g, uni) = (fl.contains('g'), fl.contains(['u', 'v']));
    if g {
        vm.put(o, a::last_index, Value::int(0))?;
    }
    let mut results = RVec::new();
    loop {
        let r = exec(vm, o, s)?;
        if r.is_null() {
            break;
        }
        results.push(r);
        if !g {
            break;
        }
        let m = vm.get(r.as_obj(), PropKey::index(0))?;
        if vm.to_str(m)?.len() == 0 {
            let l = vm.get(o, a::last_index)?;
            let l = vm.to_length(l)?;
            vm.put(o, a::last_index, Value::num(adv(s, l, uni)))?;
        }
    }
    for i in 0..results.len() {
        let r = results[i].as_obj();
        let n = (vm.length_of(r)? - 1.0).max(0.0) as u32;
        let m = vm.get(r, PropKey::index(0))?;
        let m = vm.to_str(m)?;
        let p = vm.get(r, a::index)?;
        let p = vm.to_integer(p)?.clamp(0.0, s.len() as f64) as usize;
        let mut caps = RVec::new();
        for j in 1..=n {
            let c = vm.get(r, PropKey::index(j))?;
            caps.push(if c.is_undef() { c } else { Value::str(vm.to_str(c)?) });
        }
        let mut gr = vm.get(r, a::groups)?;
        let mut piece = vec![];
        if func {
            let mut v = RVec::from(vec![Value::str(m)]);
            v.extend_from_slice(&caps);
            v.push(Value::from(p));
            v.push(Value::str(s));
            if !gr.is_undef() {
                v.push(gr);
            }
            let y = vm.call(rep, Value::UNDEF, &v)?;
            piece.extend(vm.to_str(y)?.view().iter());
        } else {
            if !gr.is_undef() {
                gr = Value::obj(vm.to_object(gr)?);
            }
            // `$&` must use the reported match text, which may differ from the slice.
            let tmp_end = (p + m.len()).min(s.len());
            if s.view().slice(p, tmp_end).eq(m.view()) {
                expand(vm, &mut piece, rep.as_str().view(), s, (p, tmp_end), &caps, gr)?;
            } else {
                let j: Vec<u16> = s
                    .view()
                    .slice(0, p)
                    .iter()
                    .chain(m.view().iter())
                    .chain(s.view().slice(tmp_end, s.len()).iter())
                    .collect();
                let js = vm.str16(j).as_str();
                expand(vm, &mut piece, rep.as_str().view(), js, (p, p + m.len()), &caps, gr)?;
            }
        }
        if p >= pos {
            out.extend(s.view().slice(pos, p).iter());
            out.extend(piece);
            pos = p + m.len();
        }
    }
    if pos < s.len() {
        out.extend(s.view().slice(pos, s.len()).iter());
    }
    Ok(vm.str16(out))
}
fn split(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let o = this_obj(vm, t)?;
    let s = vm.to_str(arg(x, 0))?;
    let g = vm.global;
    let k = vm.intern("RegExp");
    let _ = (g, k);
    let def = vm.get(vm.protos[P::RegExp as usize], a::constructor)?;
    let c = if pristine(vm, o) { def.as_obj() } else { vm.species(o, def.as_obj())? };
    let fl = flags_of(vm, o)?;
    let uni = fl.contains(['u', 'v']);
    let nf = if fl.contains('y') { fl } else { format!("{fl}y") };
    let nfv = vm.str(&nf);
    let sp = vm.construct(Value::obj(c), &[t, nfv], None)?.as_obj();
    let lim = if arg(x, 1).is_undef() { u32::MAX } else { to_int32(vm.to_num(x[1])?) as u32 };
    let mut out = RVec::new();
    if lim == 0 {
        return Ok(Value::obj(vm.new_array(vec![])));
    }
    if s.len() == 0 {
        if exec(vm, sp, s)?.is_null() {
            out.push(Value::str(s));
        }
        return Ok(Value::obj(vm.new_array(out.clone())));
    }
    if pristine(vm, sp) {
        // Unanchored search is equivalent and much faster than sticky probing.
        let prog = data(sp).unwrap().prog.clone();
        let (mut p, mut q) = (0, 0);
        while q < s.len() {
            let Ok(m) = prog.search(s.view(), q) else { return vm.range_err("Regular expression too complex") };
            let Some(m) = m else { break };
            if m[0] >= s.len() {
                break;
            }
            if m[1] == p || m[1] == m[0] && m[0] == p {
                q = adv(s, m[0].max(q) as f64, uni) as usize;
                if m[1] == m[0] || m[1] == p {
                    continue;
                }
            }
            out.push(vm.str_view(s.view().slice(p, m[0])));
            if out.len() == lim as usize {
                return Ok(Value::obj(vm.new_array(out.clone())));
            }
            for i in 1..m.len() / 2 {
                out.push(cap(vm, s, &m, i));
                if out.len() == lim as usize {
                    return Ok(Value::obj(vm.new_array(out.clone())));
                }
            }
            p = m[1];
            q = if m[1] == m[0] { adv(s, p as f64, uni) as usize } else { p };
        }
        out.push(vm.str_view(s.view().slice(p, s.len())));
        return Ok(Value::obj(vm.new_array(out.clone())));
    }
    let (mut p, mut q) = (0usize, 0usize);
    while q < s.len() {
        vm.put(sp, a::last_index, Value::from(q))?;
        let z = exec(vm, sp, s)?;
        if z.is_null() {
            q = adv(s, q as f64, uni) as usize;
            continue;
        }
        let e = vm.get(sp, a::last_index)?;
        let e = vm.to_length(e)?.min(s.len() as f64) as usize;
        if e == p {
            q = adv(s, q as f64, uni) as usize;
            continue;
        }
        out.push(vm.str_view(s.view().slice(p, q)));
        if out.len() == lim as usize {
            return Ok(Value::obj(vm.new_array(out.clone())));
        }
        p = e;
        let n = (vm.length_of(z.as_obj())? - 1.0).max(0.0) as u32;
        for i in 1..=n {
            let c = vm.get(z.as_obj(), PropKey::index(i))?;
            out.push(c);
            if out.len() == lim as usize {
                return Ok(Value::obj(vm.new_array(out.clone())));
            }
        }
        q = p;
    }
    out.push(vm.str_view(s.view().slice(p, s.len())));
    Ok(Value::obj(vm.new_array(out.clone())))
}
fn escape_source(s: &str) -> String {
    if s.is_empty() {
        return "(?:)".into();
    }
    let (mut o, mut cls, mut esc) = (String::new(), false, false);
    for c in s.chars() {
        if esc {
            esc = false;
            match c {
                '\n' => o.push('n'),
                '\r' => o.push('r'),
                '\u{2028}' => o.push_str("u2028"),
                '\u{2029}' => o.push_str("u2029"),
                c => o.push(c),
            }
            continue;
        }
        match c {
            '\\' => {
                esc = true;
                o.push(c);
            }
            '[' => {
                cls = true;
                o.push(c);
            }
            ']' => {
                cls = false;
                o.push(c);
            }
            '/' if !cls => o.push_str("\\/"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\u{2028}' => o.push_str("\\u2028"),
            '\u{2029}' => o.push_str("\\u2029"),
            c => o.push(c),
        }
    }
    o
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::RegExp as usize];
    let c = ctor(
        vm,
        "RegExp",
        2,
        |vm, _, x| {
            let (mut pat, mut fl) = (arg(x, 0), arg(x, 1));
            let callee = vm.callee;
            let mut nt = vm.nt;
            let isre = is_regexp(vm, pat)?;
            if nt.is_undef() {
                nt = callee;
                if isre && fl.is_undef() {
                    let c = vm.get(pat.as_obj(), a::constructor)?;
                    if c == callee {
                        return Ok(pat);
                    }
                }
            }
            if let Some(r) = pat.to_obj().and_then(data) {
                pat = Value::str(r.source);
                if fl.is_undef() {
                    fl = vm.str(&r.flags);
                }
            } else if isre {
                let o = pat.as_obj();
                pat = vm.get(o, a::source)?;
                if fl.is_undef() {
                    fl = vm.get(o, a::flags)?;
                }
            }
            let pr = vm.proto_from_ctor(nt, P::RegExp)?;
            let o = alloc(vm, pr)?;
            let s = if pat.is_undef() { vm.atom_str(a::empty) } else { vm.to_str(pat)? };
            let f = if fl.is_undef() { vm.atom_str(a::empty) } else { vm.to_str(fl)? };
            init_re(vm, o, s, f)?;
            if nt != callee {
                if let Internal::RegExp(r) = &mut o.m().int {
                    r.realm = u32::MAX;
                }
            }
            Ok(Value::obj(o))
        },
        P::RegExp,
    );
    vm.intr.regexp = Some(c);
    species_getter(vm, c);
    macro_rules! old { ($($n:literal $a:literal $i:expr),*) => { $(for n in [$n, $a] { if n.is_empty() { continue; } let k = vm.intern(n); vm.accessor(c, k, Some(|vm, t, _| legacy(vm, t, $i)), if $i == 10 { Some(|vm, t, x| { legacy_this(vm, t)?; let s = vm.to_str(arg(x, 0))?; vm.last_match.0 = Value::str(s); Ok(Value::UNDEF) }) } else { None }); })* }; }
    old!("$1" "" 1, "$2" "" 2, "$3" "" 3, "$4" "" 4, "$5" "" 5, "$6" "" 6, "$7" "" 7, "$8" "" 8, "$9" "" 9, "lastMatch" "$&" 0, "input" "$_" 10, "leftContext" "$`" 11, "rightContext" "$'" 12, "lastParen" "$+" 13);
    vm.method(c, "escape", 1, |vm, _, x| {
        let v = arg(x, 0);
        if !v.is_str() {
            return vm.type_err("RegExp.escape requires a string");
        }
        let s = v.as_str();
        let (mut o, mut i): (Vec<u16>, usize) = (vec![], 0);
        while i < s.len() {
            let (c, n) = s.view().cp(i);
            i += n;
            let ch = char::from_u32(c);
            let e = if i == n && ch.is_some_and(|c| c.is_ascii_alphanumeric()) {
                format!("\\x{c:02x}")
            } else {
                match ch {
                    Some(k) if "^$\\.*+?()[]{}|/".contains(k) => format!("\\{k}"),
                    Some('\t') => "\\t".into(),
                    Some('\n') => "\\n".into(),
                    Some('\u{b}') => "\\v".into(),
                    Some('\u{c}') => "\\f".into(),
                    Some('\r') => "\\r".into(),
                    Some(k) if ",-=<>#&!%:;@~'`\"".contains(k) || crate::lexer::is_ws(c) => {
                        if c < 256 {
                            format!("\\x{c:02x}")
                        } else {
                            format!("\\u{c:04x}")
                        }
                    }
                    None => format!("\\u{c:04x}"),
                    Some(k) => k.to_string(),
                }
            };
            o.extend(e.encode_utf16());
        }
        Ok(vm.str16(o))
    });
    let e = vm.method(p, "exec", 1, |vm, t, x| {
        let o = this_obj(vm, t)?;
        if data(o).is_none() {
            return vm.type_err("RegExp.prototype.exec called on incompatible receiver");
        }
        let s = vm.to_str(arg(x, 0))?;
        Ok(match exec_raw(vm, o, s)? {
            Some(c) => result(vm, o, s, &c),
            None => Value::NULL,
        })
    });
    vm.intr.regexp_exec = Some(e);
    vm.method(p, "test", 1, |vm, t, x| {
        let o = this_obj(vm, t)?;
        let s = vm.to_str(arg(x, 0))?;
        if pristine(vm, o) {
            return Ok(Value::bool(exec_raw(vm, o, s)?.is_some()));
        }
        Ok(Value::bool(!exec(vm, o, s)?.is_null()))
    });
    vm.method(p, "toString", 0, |vm, t, _| {
        let o = this_obj(vm, t)?;
        let s = vm.get(o, a::source)?;
        let s = vm.to_rust(s)?;
        let f = vm.get(o, a::flags)?;
        let f = vm.to_rust(f)?;
        Ok(vm.str(&format!("/{s}/{f}")))
    });
    vm.method(p, "compile", 2, |vm, t, x| {
        let o = this_obj(vm, t)?;
        if data(o).is_none_or(|d| d.realm != vm.realm) {
            return vm.type_err("RegExp.prototype.compile called on incompatible receiver");
        }
        let (s, f) = if let Some(r) = arg(x, 0).to_obj().and_then(data) {
            if !arg(x, 1).is_undef() {
                return vm.type_err("Invalid flags");
            }
            (r.source, vm.new_str(&r.flags))
        } else {
            (
                if arg(x, 0).is_undef() { vm.atom_str(a::empty) } else { vm.to_str(x[0])? },
                if arg(x, 1).is_undef() { vm.atom_str(a::empty) } else { vm.to_str(x[1])? },
            )
        };
        init_re(vm, o, s, f)?;
        Ok(t)
    });
    vm.accessor(
        p,
        a::flags,
        Some(|vm, t, _| {
            let o = this_obj(vm, t)?;
            let mut s = String::new();
            for (k, c) in [
                (a::has_indices, 'd'),
                (a::global, 'g'),
                (a::ignore_case, 'i'),
                (a::multiline, 'm'),
                (a::dot_all, 's'),
                (a::unicode, 'u'),
                (a::unicode_sets, 'v'),
                (a::sticky, 'y'),
            ] {
                if vm.get(o, k)?.truthy() {
                    s.push(c);
                }
            }
            Ok(vm.str(&s))
        }),
        None,
    );
    if let Some(Prop::Acc(g, _, _)) = vm.own_raw(p, a::flags) {
        vm.roots.insert(0, g);
    }
    vm.accessor(
        p,
        a::source,
        Some(|vm, t, _| {
            let o = this_obj(vm, t)?;
            match data(o) {
                Some(r) => {
                    if r.source.view().iter().any(|c| c & 0xF800 == 0xD800) {
                        return Ok(Value::str(r.source));
                    }
                    let s = escape_source(&r.source.to_rust());
                    Ok(vm.str(&s))
                }
                None if o == vm.protos[P::RegExp as usize] => Ok(vm.str("(?:)")),
                None => vm.type_err("RegExp.prototype.source getter called on non-RegExp object"),
            }
        }),
        None,
    );
    macro_rules! fl {
        ($k:expr, $c:expr) => {
            vm.accessor(
                p,
                $k,
                Some(|vm, t, _| {
                    let o = this_obj(vm, t)?;
                    match data(o) {
                        Some(r) => Ok(Value::bool(r.flags.contains($c))),
                        None if o == vm.protos[P::RegExp as usize] => Ok(Value::UNDEF),
                        None => vm.type_err("RegExp flag getter called on non-RegExp object"),
                    }
                }),
                None,
            );
        };
    }
    fl!(a::global, 'g');
    fl!(a::ignore_case, 'i');
    fl!(a::multiline, 'm');
    fl!(a::dot_all, 's');
    fl!(a::unicode, 'u');
    fl!(a::unicode_sets, 'v');
    fl!(a::sticky, 'y');
    fl!(a::has_indices, 'd');
    vm.sym_method(p, vm.sym.match_, "[Symbol.match]", 1, |vm, t, x| {
        let o = this_obj(vm, t)?;
        let s = vm.to_str(arg(x, 0))?;
        let fl = flags_of(vm, o)?;
        if !fl.contains('g') {
            return exec(vm, o, s);
        }
        vm.put(o, a::last_index, Value::int(0))?;
        let uni = fl.contains(['u', 'v']);
        let mut out = RVec::new();
        let fast = pristine(vm, o);
        loop {
            let m = if fast {
                match exec_raw(vm, o, s)? {
                    None => break,
                    Some(c) => cap(vm, s, &c, 0),
                }
            } else {
                let r = exec(vm, o, s)?;
                if r.is_null() {
                    break;
                }
                let m = vm.get(r.as_obj(), PropKey::index(0))?;
                Value::str(vm.to_str(m)?)
            };
            out.push(m);
            if m.as_str().len() == 0 {
                let l = vm.get(o, a::last_index)?;
                let l = vm.to_length(l)?;
                vm.put(o, a::last_index, Value::num(adv(s, l, uni)))?;
            }
        }
        if out.is_empty() {
            Ok(Value::NULL)
        } else {
            Ok(Value::obj(vm.new_array(out.clone())))
        }
    });
    vm.sym_method(p, vm.sym.match_all, "[Symbol.matchAll]", 1, |vm, t, x| {
        let o = this_obj(vm, t)?;
        let s = vm.to_str(arg(x, 0))?;
        let def = vm.get(vm.protos[P::RegExp as usize], a::constructor)?.as_obj();
        let c = vm.species(o, def)?;
        let f = vm.get(o, a::flags)?;
        let f = vm.to_str(f)?;
        let m = vm.construct(Value::obj(c), &[t, Value::str(f)], None)?;
        let l = vm.get(o, a::last_index)?;
        let l = vm.to_length(l)?;
        vm.put(m.as_obj(), a::last_index, Value::num(l))?;
        let f = f.to_rust();
        Ok(iterator::new_iter(
            vm,
            P::RegExpIter,
            10,
            m,
            vec![Value::str(s), Value::bool(f.contains('g')), Value::bool(f.contains(['u', 'v']))],
        ))
    });
    vm.sym_method(p, vm.sym.replace, "[Symbol.replace]", 2, replace);
    vm.sym_method(p, vm.sym.search, "[Symbol.search]", 1, |vm, t, x| {
        let o = this_obj(vm, t)?;
        let s = vm.to_str(arg(x, 0))?;
        let prev = vm.get(o, a::last_index)?;
        if !Vm::same_value(prev, Value::int(0)) {
            vm.put(o, a::last_index, Value::int(0))?;
        }
        let r = exec(vm, o, s)?;
        let cur = vm.get(o, a::last_index)?;
        if !Vm::same_value(prev, cur) {
            vm.put(o, a::last_index, prev)?;
        }
        if r.is_null() {
            Ok(Value::int(-1))
        } else {
            vm.get(r.as_obj(), a::index)
        }
    });
    vm.sym_method(p, vm.sym.split, "[Symbol.split]", 2, split);
    let ip = vm.protos[P::RegExpIter as usize];
    vm.method(ip, "next", 0, |vm, t, _| {
        let Some(o) = t.to_obj().filter(|o| matches!(&o.int, Internal::Iter(d) if d.kind == 10)) else {
            return vm.type_err("next method called on incompatible receiver");
        };
        let d = o.iter();
        if d.i == 1 {
            return Ok(vm.iter_result(Value::UNDEF, true));
        }
        let (r, s) = (d.src.as_obj(), d.extra[0].as_str());
        let m = exec(vm, r, s)?;
        if m.is_null() {
            d.i = 1;
            return Ok(vm.iter_result(m, true)).map(|_| vm.iter_result(Value::UNDEF, true));
        }
        if d.extra[1] == Value::FALSE {
            d.i = 1;
            return Ok(vm.iter_result(m, false));
        }
        let z = vm.get(m.as_obj(), PropKey::index(0))?;
        if vm.to_str(z)?.len() == 0 {
            let l = vm.get(r, a::last_index)?;
            let l = vm.to_length(l)?;
            vm.put(r, a::last_index, Value::num(adv(s, l, d.extra[2].truthy())))?;
        }
        Ok(vm.iter_result(m, false))
    });
    tag(vm, ip, "RegExp String Iterator");
}
