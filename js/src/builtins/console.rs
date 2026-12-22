//! Human-readable value formatting, in the style of developer tools.
use super::*;

fn quoted(s: &str) -> String {
    let q = if !s.contains('\'') {
        '\''
    } else if !s.contains('"') {
        '"'
    } else {
        '`'
    };
    format!("{q}{}{q}", s.replace('\\', "\\\\").replace('\n', "\\n"))
}
fn ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(crate::lexer::is_id_start) && c.all(crate::lexer::is_id_part)
}
fn ctor_name(vm: &mut Vm, o: Obj) -> Option<String> {
    let mut p = Some(o);
    while let Some(q) = p {
        if q.has(F_EXOTIC) && !matches!(q.class, Class::Typed | Class::String | Class::Host) {
            return None;
        }
        if let Some(Prop::Data(c, _)) = vm.own_raw(q, a::constructor) {
            if let Some(c) = c.to_obj() {
                if let Some(Prop::Data(n, _)) = vm.own_raw(c, a::name) {
                    if n.is_str() {
                        return Some(n.as_str().to_rust());
                    }
                }
            }
        }
        p = q.shape.proto;
    }
    None
}
/// Never runs user code.
pub fn inspect(vm: &mut Vm, v: Value, depth: usize) -> String {
    go(vm, v, depth, &mut vec![], false)
}
pub fn go(vm: &mut Vm, v: Value, depth: usize, seen: &mut Vec<Obj>, top: bool) -> String {
    let Some(o) = v.to_obj() else {
        if v.is_str() {
            let s = v.as_str().to_rust();
            return if top { s } else { quoted(&s) };
        }
        if v.is_sym() {
            return vm.key_name(v.as_sym().key);
        }
        if v.is_double() && v.as_double() == 0.0 && v.as_double().is_sign_negative() {
            return "-0".into();
        }
        let s = vm.to_str_prim(v).to_rust();
        return if v.is_big() { s + "n" } else { s };
    };
    if seen.contains(&o) {
        return "[Circular *1]".into();
    }
    if let Internal::Proxy(p) = &o.int {
        return if p.0.is_null() { "<Revoked Proxy>".into() } else { go(vm, p.0, depth, seen, false) };
    }
    let name = ctor_name(vm, o);
    let head = |def: &str| match &name {
        Some(n) if n == def => String::new(),
        Some(n) => format!("{n} "),
        None => format!("[{def}: null prototype] "),
    };
    let mut items = vec![];
    let (mut open, mut close, mut pre) = ("{", "}", String::new());
    let mut skip_idx = false;
    match o.class {
        Class::Function => {
            let n = match vm.own_raw(o, a::name) {
                Some(Prop::Data(n, _)) if n.is_str() => n.as_str().to_rust(),
                _ => String::new(),
            };
            let k = if o.has(F_CLASS_CTOR) { "class" } else { "Function" };
            pre = if k == "class" {
                format!("[class {}]", if n.is_empty() { "(anonymous)" } else { &n })
            } else if n.is_empty() {
                "[Function (anonymous)]".into()
            } else {
                format!("[Function: {n}]")
            };
        }
        Class::Error => {
            let s = match vm.error_stack(o) {
                Some(s) => s,
                _ => {
                    let g = |vm: &mut Vm, k| {
                        let mut p = Some(o);
                        while let Some(q) = p {
                            if let Some(Prop::Data(v, _)) = vm.own_raw(q, k) {
                                if v.is_str() {
                                    return v.as_str().to_rust();
                                }
                            }
                            p = q.shape.proto;
                        }
                        String::new()
                    };
                    let (n, m) = (g(vm, a::name), g(vm, a::message));
                    if m.is_empty() {
                        n
                    } else {
                        format!("{n}: {m}")
                    }
                }
            };
            pre = if depth == 0 { s.lines().next().unwrap_or("").to_string() } else { s };
        }
        Class::Number | Class::String | Class::Boolean | Class::Symbol | Class::BigInt if !o.prim().is_undef() => {
            pre = format!("[{:?}: {}]", o.class, go(vm, o.prim(), 0, seen, false));
            skip_idx = true;
        }
        Class::Date => {
            if let Internal::Date(t) = o.int {
                return date::iso(t).unwrap_or("Invalid Date".into());
            }
        }
        Class::RegExp => {
            if let Internal::RegExp(r) = &o.int {
                pre = format!("/{}/{}", r.source.to_rust(), r.flags);
            }
        }
        _ => {}
    }
    let arr = matches!(o.class, Class::Array | Class::Typed);
    if depth == 0 && pre.is_empty() && seen.len() > 0 {
        return if arr { "[Array]".into() } else { format!("[{}]", name.unwrap_or("Object".into())) };
    }
    if depth == 0 && pre.is_empty() {
        return if o.class == Class::Array {
            "[object Array]".into()
        } else {
            format!("#<{}>", name.unwrap_or("Object".into()))
        };
    }
    seen.push(o);
    let d = depth.saturating_sub(1);
    match o.class {
        Class::Array => {
            let n = o.alen as usize;
            pre = if name.as_deref() == Some("Array") {
                String::new()
            } else {
                format!("{}({n}) ", name.clone().unwrap_or_default())
            };
            open = "[";
            close = "]";
            let mut holes = 0;
            for i in 0..n.min(100) {
                match vm.own_raw(o, PropKey::index(i as u32)) {
                    Some(Prop::Data(v, _)) => {
                        if holes > 0 {
                            items.push(format!("<{holes} empty item{}>", if holes > 1 { "s" } else { "" }));
                            holes = 0;
                        }
                        items.push(go(vm, v, d, seen, false));
                    }
                    Some(_) => items.push("[Getter]".into()),
                    None => holes += 1,
                }
            }
            if holes > 0 {
                items.push(format!("<{holes} empty item{}>", if holes > 1 { "s" } else { "" }));
            }
            if n > 100 {
                items.push(format!("... {} more items", n - 100));
            }
            skip_idx = true;
        }
        Class::Typed => {
            let n = o.typed_len().unwrap_or(0);
            pre = format!("{}({n}) ", name.clone().unwrap_or_default());
            open = "[";
            close = "]";
            for i in 0..n.min(100) {
                let v = typed::get_elem(vm, o, i).unwrap_or(Value::UNDEF);
                items.push(go(vm, v, d, seen, false));
            }
            if n > 100 {
                items.push(format!("... {} more items", n - 100));
            }
            skip_idx = true;
        }
        Class::Map | Class::Set => {
            let e = o.map().ents.clone();
            pre = format!("{}({}) ", name.clone().unwrap_or_default(), o.map().size);
            for (k, v) in e {
                if k.is_empty() {
                    continue;
                }
                let ks = go(vm, k, d, seen, false);
                items.push(if o.class == Class::Map { format!("{ks} => {}", go(vm, v, d, seen, false)) } else { ks });
            }
        }
        Class::Promise => {
            let p = o.promise();
            pre = "Promise ".into();
            let v = p.value;
            items.push(match p.state {
                0 => "<pending>".into(),
                1 => go(vm, v, d, seen, false),
                _ => format!("<rejected> {}", go(vm, v, d, seen, false)),
            });
        }
        Class::ArrayBuffer => {
            pre = "ArrayBuffer ".into();
            items.push(format!("byteLength: {}", o.buf().data.len()));
        }
        Class::Generator => pre = "Object [Generator] ".into(),
        Class::Arguments => {
            pre = "[Arguments] ".into();
            open = "[";
            close = "]";
        }
        _ => {
            if pre.is_empty() {
                pre = head("Object");
            }
        }
    }
    if !o.has(F_EXOTIC) || o.class == Class::Typed || o.class == Class::Host {
        let keys: Vec<PropKey> = if o.class == Class::Host {
            o.shape.table().ents.iter().map(|e| e.key).filter(|k| *k != PropKey::NONE).collect()
        } else {
            vm.own_keys(o).unwrap_or_default()
        };
        for k in keys {
            if skip_idx && k.is_index() || vm.key_is_private(k) {
                continue;
            }
            let Some(p) = vm.own_raw(o, k) else { continue };
            if p.flags() & E == 0 {
                continue;
            }
            let ks = if vm.key_is_sym(k) {
                format!("[{}]", vm.key_name(k))
            } else {
                let n = vm.key_name(k);
                if ident(&n) || k.is_index() {
                    n
                } else {
                    quoted(&n)
                }
            };
            let vs = match p {
                Prop::Data(v, _) => go(vm, v, d, seen, false),
                Prop::Acc(g, s, _) => match (g.is_undef(), s.is_undef()) {
                    (false, false) => "[Getter/Setter]".into(),
                    (false, _) => "[Getter]".into(),
                    _ => "[Setter]".into(),
                },
            };
            items.push(if o.class == Class::Arguments && k.is_index() { vs } else { format!("{ks}: {vs}") });
        }
    }
    seen.pop();
    let bare = matches!(
        o.class,
        Class::Function
            | Class::Error
            | Class::RegExp
            | Class::Number
            | Class::String
            | Class::Boolean
            | Class::Symbol
            | Class::BigInt
    );
    if items.is_empty() {
        return if bare && !pre.is_empty() { pre } else { format!("{pre}{open}{close}") };
    }
    if bare && !pre.is_empty() {
        pre.push(' ');
    }
    let len: usize = items.iter().map(|s| s.len() + 2).sum();
    if len + pre.len() > 72 || items.iter().any(|s| s.contains('\n')) {
        let ind = "  ";
        let b: Vec<String> = items.iter().map(|s| format!("{ind}{}", s.replace('\n', "\n  "))).collect();
        return format!("{pre}{open}\n{}\n{close}", b.join(",\n"));
    }
    format!("{pre}{open} {} {close}", items.join(", "))
}
/// console.log formatting including % directives.
pub fn format_args(vm: &mut Vm, x: &[Value]) -> String {
    let mut out = String::new();
    let mut i = 0;
    if x.len() > 1 && x[0].is_str() {
        let f = x[0].as_str().to_rust();
        i = 1;
        let mut c = f.chars().peekable();
        while let Some(ch) = c.next() {
            if ch != '%' {
                out.push(ch);
                continue;
            }
            match c.peek() {
                Some('%') => {
                    c.next();
                    out.push('%');
                }
                Some('s' | 'd' | 'i' | 'f' | 'o' | 'O' | 'j' | 'c') if i < x.len() => {
                    let k = c.next().unwrap();
                    let v = x[i];
                    i += 1;
                    match k {
                        's' => {
                            let s = if v.is_obj() {
                                go(vm, v, 1, &mut vec![], false)
                            } else {
                                go(vm, v, 0, &mut vec![], true)
                            };
                            out.push_str(&s);
                        }
                        'd' | 'i' | 'f' => {
                            let n = if v.is_obj() || v.is_sym() || v.is_big() {
                                f64::NAN
                            } else {
                                vm.to_num(v).unwrap_or(f64::NAN)
                            };
                            out.push_str(&num_to_string(if k == 'i' { n.trunc() } else { n }));
                        }
                        'c' => {}
                        _ => {
                            let s = inspect(vm, v, 4);
                            out.push_str(&s);
                        }
                    }
                }
                _ => out.push('%'),
            }
        }
        if i < x.len() {
            out.push(' ');
        }
    }
    let rest: Vec<String> = x[i.min(x.len())..].iter().map(|v| go(vm, *v, 3, &mut vec![], true)).collect();
    out + &rest.join(" ")
}
