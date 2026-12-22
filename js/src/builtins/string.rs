use super::*;
use crate::lexer::is_ws;
use unicode_normalization::UnicodeNormalization;

fn this(vm: &mut Vm, t: Value) -> Res<Str> {
    if t.is_str() {
        return Ok(t.as_str());
    }
    if t.is_nullish() {
        return vm.type_err("String.prototype method called on null or undefined");
    }
    vm.to_str(t)
}
fn pad(vm: &mut Vm, t: Value, x: &[Value], start: bool) -> Res {
    let s = this(vm, t)?;
    let n = vm.to_length(arg(x, 0))?;
    if n <= s.len() as f64 {
        return Ok(Value::str(s));
    }
    let f = if arg(x, 1).is_undef() { vm.new_str(" ") } else { vm.to_str(x[1])? };
    if f.len() == 0 {
        return Ok(Value::str(s));
    }
    if n > 536870888.0 {
        return vm.range_err("Invalid string length");
    }
    let fill = (0..n as usize - s.len()).map(|i| f.at(i % f.len()));
    let v: Vec<u16> = if start { fill.chain(s.view().iter()).collect() } else { s.view().iter().chain(fill).collect() };
    Ok(vm.str16(v))
}
fn trim(vm: &mut Vm, t: Value, l: bool, r: bool) -> Res {
    let s = this(vm, t)?;
    let v = s.view();
    let (mut i, mut j) = (0, v.len());
    if l {
        while i < j && is_ws(v.at(i) as u32) {
            i += 1;
        }
    }
    if r {
        while j > i && is_ws(v.at(j - 1) as u32) {
            j -= 1;
        }
    }
    if i == 0 && j == v.len() {
        return Ok(Value::str(s));
    }
    Ok(vm.str_view(v.slice(i, j)))
}
fn case(vm: &mut Vm, t: Value, up: bool) -> Res {
    let s = this(vm, t)?;
    if let View::L(b) = s.view() {
        if b.is_ascii() {
            if !b.iter().any(|c| if up { c.is_ascii_lowercase() } else { c.is_ascii_uppercase() }) {
                return Ok(Value::str(s));
            }
            let v = if up { b.to_ascii_uppercase() } else { b.to_ascii_lowercase() };
            return Ok(vm.str_view(View::L(&v)));
        }
    }
    let v = s.view();
    let mut o: Vec<u16> = vec![];
    let mut i = 0;
    while i < v.len() {
        let (c, n) = v.cp(i);
        match char::from_u32(c) {
            None => o.push(c as u16),
            Some('\u{3A3}') if !up => {
                // Final sigma depends on the surrounding letters.
                let ign = |c: u32| {
                    char::from_u32(c).is_some_and(|c| {
                        unicode_normalization::char::is_combining_mark(c)
                            || matches!(
                                c,
                                '\'' | '.'
                                    | ':'
                                    | '^'
                                    | '`'
                                    | '\u{ad}'
                                    | '\u{b7}'
                                    | '\u{2019}'
                                    | '\u{180e}'
                                    | '\u{200b}'..='\u{200f}'
                            )
                    })
                };
                let cased = |c: u32| char::from_u32(c).is_some_and(|c| c.is_lowercase() || c.is_uppercase());
                let mut b = i;
                let mut before = false;
                while b > 0 {
                    b -= 1;
                    if b > 0 && v.at(b) & 0xFC00 == 0xDC00 {
                        b -= 1;
                    }
                    let c = v.cp(b).0;
                    if ign(c) {
                        continue;
                    }
                    before = cased(c);
                    break;
                }
                let mut f = i + n;
                let mut after = false;
                while f < v.len() {
                    let (c, m) = v.cp(f);
                    f += m;
                    if ign(c) {
                        continue;
                    }
                    after = cased(c);
                    break;
                }
                o.push(if before && !after { 0x3C2 } else { 0x3C3 });
            }
            Some(c) => {
                let mut b = [0; 2];
                if up {
                    for c in c.to_uppercase() {
                        o.extend_from_slice(c.encode_utf16(&mut b));
                    }
                } else {
                    for c in c.to_lowercase() {
                        o.extend_from_slice(c.encode_utf16(&mut b));
                    }
                }
            }
        }
        i += n;
    }
    Ok(vm.str16(o))
}
/// Delegates to a regexp-like argument's symbol method.
fn delegate(vm: &mut Vm, t: Value, x: &[Value], s: Sym, rest: &[Value]) -> Res<Option<Value>> {
    if t.is_nullish() {
        return vm.type_err("String.prototype method called on null or undefined");
    }
    let r = arg(x, 0);
    if !r.is_obj() {
        return Ok(None);
    }
    let f = vm.get_method(r, s.key)?;
    if f.is_undef() {
        return Ok(None);
    }
    let mut v = vec![t];
    v.extend_from_slice(rest);
    Ok(Some(vm.call(f, r, &v)?))
}
fn regex_call(vm: &mut Vm, t: Value, r: Value, s: Sym, flags: &str) -> Res {
    let st = this(vm, t)?;
    let src = if r.is_undef() { vm.atom_str(a::empty) } else { vm.to_str(r)? };
    let f = vm.new_str(flags);
    let re = regexp::create(vm, src, f)?;
    vm.invoke(re, s.key, &[Value::str(st)])
}
fn replace(vm: &mut Vm, t: Value, x: &[Value], all: bool) -> Res {
    if all && arg(x, 0).is_obj() {
        let k = vm.sym.match_.key;
        let o = x[0].as_obj();
        let m = vm.get(o, k)?;
        if if m.is_undef() { o.class == Class::RegExp } else { m.truthy() } {
            let f = vm.get(o, a::flags)?;
            if f.is_nullish() {
                return vm.type_err("flags is null or undefined");
            }
            if !vm.to_rust(f)?.contains('g') {
                return vm.type_err("replaceAll must be called with a global RegExp");
            }
        }
    }
    if let Some(v) = delegate(vm, t, x, vm.sym.replace, &[arg(x, 1)])? {
        return Ok(v);
    }
    let s = this(vm, t)?;
    let q = vm.to_str(arg(x, 0))?;
    let mut rep = arg(x, 1);
    let func = vm.is_callable(rep);
    if !func {
        rep = Value::str(vm.to_str(rep)?);
    }
    let mut out = vec![];
    let (mut end, mut at) = (0, 0);
    let mut any = false;
    while let Some(p) = s.view().find(q.view(), at) {
        any = true;
        out.extend(s.view().slice(end, p).iter());
        if func {
            let r = vm.call(rep, Value::UNDEF, &[Value::str(q), Value::from(p), Value::str(s)])?;
            let r = vm.to_str(r)?;
            out.extend(r.view().iter());
        } else {
            regexp::expand(vm, &mut out, rep.as_str().view(), s, (p, p + q.len()), &[], Value::UNDEF)?;
        }
        end = p + q.len();
        at = end + (q.len() == 0) as usize;
        if !all || at > s.len() {
            break;
        }
    }
    if !any {
        return Ok(Value::str(s));
    }
    out.extend(s.view().slice(end, s.len()).iter());
    Ok(vm.str16(out))
}
fn this_prim(vm: &mut Vm, t: Value) -> Res {
    if t.is_str() {
        return Ok(t);
    }
    if let Some(o) = t.to_obj() {
        if o.class == Class::String {
            return Ok(o.prim());
        }
    }
    vm.type_err("String.prototype.toString requires that 'this' be a String")
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::String as usize];
    let c = ctor(
        vm,
        "String",
        1,
        |vm, _, x| {
            let nt = vm.nt;
            let v = if x.is_empty() {
                vm.str("")
            } else if nt.is_undef() && x[0].is_sym() {
                let s = vm.key_name(x[0].as_sym().key);
                vm.str(&s)
            } else {
                Value::str(vm.to_str(x[0])?)
            };
            if nt.is_undef() {
                return Ok(v);
            }
            let mut o = vm.from_ctor(nt, P::String, Class::String, Internal::Prim(v))?;
            o.flags |= F_EXOTIC;
            Ok(Value::obj(o))
        },
        P::String,
    );
    vm.method(c, "fromCharCode", 1, |vm, _, x| {
        if x.len() == 1 {
            let c = vm.to_i32(x[0])? as u16;
            return Ok(vm.char_str(c));
        }
        let mut v = vec![];
        for c in x {
            v.push(vm.to_i32(*c)? as u16);
        }
        Ok(vm.str16(v))
    });
    vm.method(c, "fromCodePoint", 1, |vm, _, x| {
        let mut v = vec![];
        for c in x {
            let n = vm.to_num(*c)?;
            if n.fract() != 0.0 || !(0.0..=1114111.0).contains(&n) {
                let m = format!("Invalid code point {}", vm.inspect(*c));
                return vm.range_err(&m);
            }
            let n = n as u32;
            if n > 0xFFFF {
                v.push(0xD7C0 + (n >> 10) as u16);
                v.push(0xDC00 | (n & 0x3FF) as u16);
            } else {
                v.push(n as u16);
            }
        }
        Ok(vm.str16(v))
    });
    vm.method(c, "raw", 1, |vm, _, x| {
        let o = vm.to_object(arg(x, 0))?;
        let r = vm.get(o, a::raw)?;
        let r = vm.to_object(r)?;
        let n = vm.length_of(r)? as u32;
        let mut out = vec![];
        for i in 0..n {
            let s = vm.get(r, PropKey::index(i))?;
            out.extend(vm.to_str(s)?.view().iter());
            if i + 1 < n && (i as usize + 1) < x.len() {
                out.extend(vm.to_str(x[i as usize + 1])?.view().iter());
            }
        }
        Ok(vm.str16(out))
    });
    vm.method(p, "at", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let i = vm.to_integer(arg(x, 0))?;
        let i = if i < 0.0 { s.len() as f64 + i } else { i };
        if i < 0.0 || i >= s.len() as f64 {
            return Ok(Value::UNDEF);
        }
        let c = s.at(i as usize);
        Ok(vm.char_str(c))
    });
    vm.method(p, "charAt", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let i = vm.to_integer(arg(x, 0))?;
        if i < 0.0 || i >= s.len() as f64 {
            return Ok(vm.str(""));
        }
        let c = s.at(i as usize);
        Ok(vm.char_str(c))
    });
    vm.method(p, "charCodeAt", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let i = vm.to_integer(arg(x, 0))?;
        if i < 0.0 || i >= s.len() as f64 {
            return Ok(Value::num(f64::NAN));
        }
        Ok(Value::int(s.at(i as usize) as i32))
    });
    vm.method(p, "codePointAt", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let i = vm.to_integer(arg(x, 0))?;
        if i < 0.0 || i >= s.len() as f64 {
            return Ok(Value::UNDEF);
        }
        Ok(Value::from(s.view().cp(i as usize).0))
    });
    vm.method(p, "concat", 1, |vm, t, x| {
        let mut s = this(vm, t)?;
        for v in x {
            let v = vm.to_str(*v)?;
            s = vm.concat(s, v)?.as_str();
        }
        Ok(Value::str(s))
    });
    vm.method(p, "endsWith", 1, |vm, t, x| {
        let s = this(vm, t)?;
        regexp::check_not_regexp(vm, arg(x, 0), "endsWith")?;
        let q = vm.to_str(arg(x, 0))?;
        let e = if arg(x, 1).is_undef() { s.len() } else { vm.to_integer(x[1])?.clamp(0.0, s.len() as f64) as usize };
        Ok(Value::bool(q.len() <= e && s.view().slice(e - q.len(), e).eq(q.view())))
    });
    vm.method(p, "startsWith", 1, |vm, t, x| {
        let s = this(vm, t)?;
        regexp::check_not_regexp(vm, arg(x, 0), "startsWith")?;
        let q = vm.to_str(arg(x, 0))?;
        let b = vm.to_integer(arg(x, 1))?.clamp(0.0, s.len() as f64) as usize;
        Ok(Value::bool(q.len() + b <= s.len() && s.view().slice(b, b + q.len()).eq(q.view())))
    });
    vm.method(p, "includes", 1, |vm, t, x| {
        let s = this(vm, t)?;
        regexp::check_not_regexp(vm, arg(x, 0), "includes")?;
        let q = vm.to_str(arg(x, 0))?;
        let b = vm.to_integer(arg(x, 1))?.clamp(0.0, s.len() as f64) as usize;
        Ok(Value::bool(s.view().find(q.view(), b).is_some()))
    });
    vm.method(p, "indexOf", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let q = vm.to_str(arg(x, 0))?;
        let b = vm.to_integer(arg(x, 1))?.clamp(0.0, s.len() as f64) as usize;
        Ok(s.view().find(q.view(), b).map_or(Value::int(-1), Value::from))
    });
    vm.method(p, "lastIndexOf", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let q = vm.to_str(arg(x, 0))?;
        let n = vm.to_num(arg(x, 1))?;
        let b = if n != n { s.len() } else { n.trunc().clamp(0.0, s.len() as f64) as usize };
        Ok(s.view().rfind(q.view(), b).map_or(Value::int(-1), Value::from))
    });
    vm.method(p, "isWellFormed", 0, |vm, t, _| {
        let s = this(vm, t)?;
        let v = s.view();
        let mut i = 0;
        while i < v.len() {
            let (c, n) = v.cp(i);
            if char::from_u32(c).is_none() {
                return Ok(Value::FALSE);
            }
            i += n;
        }
        Ok(Value::TRUE)
    });
    vm.method(p, "toWellFormed", 0, |vm, t, _| {
        let s = this(vm, t)?;
        let s = s.to_rust();
        Ok(vm.str(&s))
    });
    vm.method(p, "localeCompare", 1, |vm, t, x| {
        let s = this(vm, t)?.to_rust();
        let q = vm.to_rust(arg(x, 0))?;
        Ok(Value::int(intl::compare(&s, &q)))
    });
    vm.method(p, "normalize", 0, |vm, t, x| {
        let s = this(vm, t)?;
        let f = if arg(x, 0).is_undef() { "NFC".into() } else { vm.to_rust(x[0])? };
        let r = s.to_rust();
        let r: String = match &*f {
            "NFC" => r.nfc().collect(),
            "NFD" => r.nfd().collect(),
            "NFKC" => r.nfkc().collect(),
            "NFKD" => r.nfkd().collect(),
            _ => return vm.range_err(&format!("The normalization form should be one of NFC, NFD, NFKC, NFKD.")),
        };
        Ok(vm.str(&r))
    });
    vm.method(p, "padEnd", 1, |vm, t, x| pad(vm, t, x, false));
    vm.method(p, "padStart", 1, |vm, t, x| pad(vm, t, x, true));
    vm.method(p, "repeat", 1, |vm, t, x| {
        let s = this(vm, t)?;
        let n = vm.to_integer(arg(x, 0))?;
        if n < 0.0 || n.is_infinite() {
            let m = format!("Invalid count value: {}", vm.inspect(arg(x, 0)));
            return vm.range_err(&m);
        }
        if s.len() == 0 {
            return Ok(Value::str(s));
        }
        if n * s.len() as f64 > 536870888.0 {
            return vm.range_err("Invalid string length");
        }
        let r = match s.view() {
            View::L(b) => JsStr::latin1(b.repeat(n as usize)),
            View::W(b) => JsStr::wide(b.repeat(n as usize)),
        };
        Ok(Value::str(vm.heap.alloc(r)))
    });
    vm.method(p, "slice", 2, |vm, t, x| {
        let s = this(vm, t)?;
        let n = s.len() as f64;
        let (b, e) = (vm.rel_index(arg(x, 0), n, 0.0)?, vm.rel_index(arg(x, 1), n, n)?);
        if b >= e {
            return Ok(vm.str(""));
        }
        Ok(vm.str_view(s.view().slice(b as usize, e as usize)))
    });
    vm.method(p, "substring", 2, |vm, t, x| {
        let s = this(vm, t)?;
        let n = s.len() as f64;
        let b = vm.to_integer(arg(x, 0))?.clamp(0.0, n);
        let e = if arg(x, 1).is_undef() { n } else { vm.to_integer(x[1])?.clamp(0.0, n) };
        Ok(vm.str_view(s.view().slice(b.min(e) as usize, b.max(e) as usize)))
    });
    vm.method(p, "substr", 2, |vm, t, x| {
        let s = this(vm, t)?;
        let n = s.len() as f64;
        let b = vm.rel_index(arg(x, 0), n, 0.0)?;
        let l = if arg(x, 1).is_undef() { n - b } else { vm.to_integer(x[1])?.clamp(0.0, n - b) };
        Ok(vm.str_view(s.view().slice(b as usize, (b + l) as usize)))
    });
    vm.method(p, "split", 2, |vm, t, x| {
        if let Some(v) = delegate(vm, t, x, vm.sym.split, &[arg(x, 1)])? {
            return Ok(v);
        }
        let s = this(vm, t)?;
        let lim = if arg(x, 1).is_undef() { u32::MAX } else { to_int32(vm.to_num(x[1])?) as u32 } as usize;
        let q = vm.to_str(arg(x, 0))?;
        if lim == 0 {
            return Ok(Value::obj(vm.new_array(vec![])));
        }
        if arg(x, 0).is_undef() {
            return Ok(Value::obj(vm.new_array(vec![Value::str(s)])));
        }
        let v = s.view();
        let mut o = vec![];
        if q.len() == 0 {
            for i in 0..v.len().min(lim) {
                o.push(vm.char_str(v.at(i)));
            }
            return Ok(Value::obj(vm.new_array(o)));
        }
        let mut i = 0;
        while let Some(j) = v.find(q.view(), i) {
            o.push(vm.str_view(v.slice(i, j)));
            if o.len() >= lim {
                return Ok(Value::obj(vm.new_array(o)));
            }
            i = j + q.len();
        }
        o.push(vm.str_view(v.slice(i, v.len())));
        Ok(Value::obj(vm.new_array(o)))
    });
    vm.method(p, "match", 1, |vm, t, x| {
        if let Some(v) = delegate(vm, t, x, vm.sym.match_, &[])? {
            return Ok(v);
        }
        regex_call(vm, t, arg(x, 0), vm.sym.match_, "")
    });
    vm.method(p, "matchAll", 1, |vm, t, x| {
        if let Some(o) = arg(x, 0).to_obj() {
            if t.is_nullish() {
                return vm.type_err("String.prototype.matchAll called on null or undefined");
            }
            let k = vm.sym.match_.key;
            let m = vm.get(o, k)?;
            if if m.is_undef() { o.class == Class::RegExp } else { m.truthy() } {
                let f = vm.get(o, a::flags)?;
                if f.is_nullish() {
                    return vm.type_err("flags is null or undefined");
                }
                if !vm.to_rust(f)?.contains('g') {
                    return vm.type_err("String.prototype.matchAll called with a non-global RegExp argument");
                }
            }
        }
        if let Some(v) = delegate(vm, t, x, vm.sym.match_all, &[])? {
            return Ok(v);
        }
        regex_call(vm, t, arg(x, 0), vm.sym.match_all, "g")
    });
    vm.method(p, "search", 1, |vm, t, x| {
        if let Some(v) = delegate(vm, t, x, vm.sym.search, &[])? {
            return Ok(v);
        }
        regex_call(vm, t, arg(x, 0), vm.sym.search, "")
    });
    vm.method(p, "replace", 2, |vm, t, x| replace(vm, t, x, false));
    vm.method(p, "replaceAll", 2, |vm, t, x| replace(vm, t, x, true));
    vm.method(p, "toLowerCase", 0, |vm, t, _| case(vm, t, false));
    vm.method(p, "toUpperCase", 0, |vm, t, _| case(vm, t, true));
    vm.method(p, "toLocaleLowerCase", 0, |vm, t, _| case(vm, t, false));
    vm.method(p, "toLocaleUpperCase", 0, |vm, t, _| case(vm, t, true));
    vm.method(p, "trim", 0, |vm, t, _| trim(vm, t, true, true));
    let ts = vm.method(p, "trimStart", 0, |vm, t, _| trim(vm, t, true, false));
    let te = vm.method(p, "trimEnd", 0, |vm, t, _| trim(vm, t, false, true));
    for (n, f) in [("trimLeft", ts), ("trimRight", te)] {
        let k = vm.intern(n);
        vm.define(p, k, Value::obj(f), WC);
    }
    vm.method(p, "toString", 0, |vm, t, _| this_prim(vm, t));
    vm.method(p, "valueOf", 0, |vm, t, _| this_prim(vm, t));
    vm.sym_method(p, vm.sym.iterator, "[Symbol.iterator]", 0, |vm, t, _| {
        let s = this(vm, t)?;
        Ok(iterator::new_iter(vm, P::StringIter, 3, Value::str(s), vec![]))
    });
    let ip = vm.protos[P::StringIter as usize];
    vm.method(ip, "next", 0, |vm, t, _| {
        let Some(o) = t.to_obj().filter(|o| matches!(&o.int, Internal::Iter(d) if d.kind == 3)) else {
            return vm.type_err("next method called on incompatible receiver");
        };
        let d = o.iter();
        let s = d.src.as_str();
        if d.i >= s.len() {
            return Ok(vm.iter_result(Value::UNDEF, true));
        }
        let n = s.view().cp(d.i).1;
        let v = vm.str_view(s.view().slice(d.i, d.i + n));
        d.i += n;
        Ok(vm.iter_result(v, false))
    });
    tag(vm, ip, "String Iterator");
    macro_rules! html { ($($n:expr, $tag:expr, $at:expr);*) => { $(vm.method(p, $n, if $at == "" { 0 } else { 1 }, |vm, t, x| { let s = this(vm, t)?.to_rust(); let at = if $at == "" { String::new() } else { format!(" {}=\"{}\"", $at, vm.to_rust(arg(x, 0))?.replace('"', "&quot;")) }; Ok(vm.str(&format!("<{}{at}>{s}</{}>", $tag, $tag))) });)* }; }
    html!("anchor", "a", "name"; "big", "big", ""; "blink", "blink", ""; "bold", "b", ""; "fixed", "tt", ""; "fontcolor", "font", "color"; "fontsize", "font", "size"; "italics", "i", ""; "link", "a", "href"; "small", "small", ""; "strike", "strike", ""; "sub", "sub", ""; "sup", "sup", "");
}
