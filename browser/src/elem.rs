//! HTML element behaviour for scripts: attribute reflection, forms, style
//! objects, token lists and what clicking does.
use crate::bind::*;
use crate::css::{self, Decl, Len, Style, K};
use crate::dom::*;
use crate::layout;
use crate::net::Url;
use crate::node::{insert, live, remove_attr, set_attr, set_text_content, Kind};
use crate::page::*;
use crate::props::{Ty as PTy, P};
use js::object::Desc;
use js::object::*;
use js::string::PropKey;
use js::value::*;
use js::{Res, Vm};

pub fn get(vm: &mut Vm, o: Obj, n: &str, f: NativeFn) {
    vm.getter(o, n, f);
}
pub fn gs(vm: &mut Vm, o: Obj, n: &str, g: NativeFn, s: NativeFn) {
    let k = vm.intern(n);
    vm.accessor(o, k, Some(g), Some(s));
}
pub fn m(vm: &mut Vm, o: Obj, n: &str, l: u16, f: NativeFn) {
    vm.method(o, n, l, f);
}
const OK: Res = Ok(Value::UNDEF);

/// Constructor shared by all HTML element classes: creates or upgrades
/// custom elements.
pub fn html_ctor(vm: &mut Vm, _: Value, _: &[Value]) -> Res {
    let nt = vm.nt;
    let p = pg();
    let Some((n, ext)) = p.custom.iter().find(|c| c.1.ctor == nt).map(|c| (*c.0, c.1.extends)) else {
        return vm.type_err("Illegal constructor");
    };
    let pr = vm.get(nt.as_obj(), js::string::a::prototype)?.to_obj();
    let i = match p.upgrading.last_mut() {
        Some(i) if *i != 0 => std::mem::replace(i, 0),
        _ => {
            let i = p.d.create(ext.unwrap_or(n).s());
            if ext.is_some() {
                p.d.set_attr(i, "is", n.s());
            }
            p.d.extra(i).custom = true;
            i
        }
    };
    let w = wrap(vm, i);
    vm.set_proto_raw(w.as_obj(), pr);
    Ok(w)
}

// ---------------------------------------------------------------- reflection
/// Defines the accessors described by an interface's attribute list.
pub fn reflect(vm: &mut Vm, o: Obj, spec: &str) {
    for s in spec.split(' ').filter(|s| !s.is_empty()) {
        let (na, kind) = s.split_once(':').unwrap_or((s, ""));
        let (n, a) = na.split_once('=').unwrap_or((na, na));
        let k = vm.intern(n);
        let a = vm.str(a);
        let kd = Value::int(kind.bytes().next().unwrap_or(b'S') as i32);
        let def = vm.str(kind.get(1..).unwrap_or(""));
        let aria = n.starts_with("aria") || n == "role";
        let data = vec![a, if aria { Value::int(b'N' as i32) } else { kd }, def];
        let g = vm.native_fn(
            k,
            0,
            |vm, t, _| {
                let i = node(vm, t)?;
                let d = vm.callee.as_obj().native().data.clone();
                let an = d[0].as_str().to_rust();
                let v = pg().d.attr(i, &an).map(String::from);
                let def = d[2].as_str().to_rust();
                Ok(match d[1].as_int() as u8 {
                    b'B' => Value::bool(v.is_some()),
                    b'I' => {
                        let p = v.and_then(|v| {
                            let v = v.trim();
                            let e = v
                                .char_indices()
                                .find(|(i, c)| !(c.is_ascii_digit() || *i == 0 && matches!(c, '-' | '+')))
                                .map_or(v.len(), |x| x.0);
                            v[..e].parse::<i32>().ok()
                        });
                        Value::int(p.unwrap_or(def.parse().unwrap_or(0)))
                    }
                    b'F' => {
                        Value::num(v.and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(def.parse().unwrap_or(0.0)))
                    }
                    b'U' => match v {
                        Some(v) if !v.is_empty() || an != "src" => {
                            vm.str(&Url::parse(&v, Some(&pg().base)).map_or(v, |u| u.href()))
                        }
                        None if an == "action" => vm.str(&pg().url.href()),
                        _ => vm.str(""),
                    },
                    b'L' => {
                        let v = v.map(|v| v.to_ascii_lowercase()).unwrap_or(def);
                        vm.str(&v)
                    }
                    b'N' => v.map_or(Value::NULL, |v| vm.str(&v)),
                    _ => vm.str(&v.unwrap_or(def)),
                })
            },
            data.clone(),
        );
        let st = vm.native_fn(
            k,
            1,
            |vm, t, x| {
                let i = node(vm, t)?;
                let d = vm.callee.as_obj().native().data.clone();
                let an = d[0].as_str().to_rust();
                let v = arg(x, 0);
                match d[1].as_int() as u8 {
                    b'B' => {
                        if v.truthy() {
                            set_attr(vm, i, &an, "")
                        } else {
                            remove_attr(vm, i, &an)
                        }
                    }
                    b'N' if v.is_nullish() => remove_attr(vm, i, &an),
                    b'I' => {
                        let n = vm.to_i32(v)?;
                        set_attr(vm, i, &an, &n.to_string())
                    }
                    _ => {
                        let s = vm.to_rust(v)?;
                        set_attr(vm, i, &an, &s)
                    }
                }
                OK
            },
            data,
        );
        let _ = vm.define_own(
            o,
            k,
            Desc {
                get: Some(Value::obj(g)),
                set: Some(Value::obj(st)),
                mask: C | E,
                bits: C | E,
                ..Default::default()
            },
        );
    }
}

// ---------------------------------------------------------------- token lists and data-*
/// Keeps one helper object per element under a hidden key.
pub fn once(vm: &mut Vm, o: Obj, key: &str, f: impl FnOnce(&mut Vm) -> Obj) -> Value {
    let k = vm.intern(key);
    if let Some(Prop::Data(v, _)) = vm.own_raw(o, k) {
        return v;
    }
    let v = Value::obj(f(vm));
    vm.define(o, k, v, 0);
    v
}
pub fn token_list(vm: &mut Vm, o: Obj, i: Id, attr: &str) -> Res {
    let a = vm.str(attr);
    Ok(once(vm, o, &format!("\u{1}tl{attr}"), |vm| {
        let p = proto(vm, "DOMTokenList");
        let l = host(vm, p, T_TOKENS, i as u64, Some(&TOKENS), None);
        l.host().unwrap().vals = vec![a];
        l
    }))
}
fn tokens(o: Obj) -> Vec<String> {
    let h = o.host().unwrap();
    let mut v: Vec<String> = vec![];
    if let Some(s) = pg().d.attr(h.id as Id, &h.vals[0].as_str().to_rust()) {
        for t in s.split_ascii_whitespace() {
            if !v.iter().any(|x| x == t) {
                v.push(t.into());
            }
        }
    }
    v
}
fn store_tokens(vm: &mut Vm, o: Obj, v: &[String]) {
    let h = o.host().unwrap();
    let a = h.vals[0].as_str().to_rust();
    let i = h.id as Id;
    if v.is_empty() && pg().d.attr(i, &a).is_none() {
        return;
    }
    set_attr(vm, i, &a, &v.join(" "));
}
static TOKENS: Exotic = Exotic {
    get: |vm, o, k| {
        if !k.is_index() {
            return Ok(None);
        }
        Ok(tokens(o).get(k.idx()).map(|s| vm.str(s)))
    },
    set: |_, _, k, _| Ok(k.is_index()),
    delete: |_, _, _| Ok(false),
    keys: |_, o| (0..tokens(o).len()).map(|i| PropKey::index(i as u32)).collect(),
};
fn token(vm: &mut Vm, x: &[Value], i: usize) -> Res<String> {
    let s = sarg(vm, x, i)?;
    if s.is_empty() {
        return dom_err(vm, "SyntaxError", "The token provided must not be empty.");
    }
    if s.contains(|c: char| c.is_ascii_whitespace()) {
        let m = format!("The token provided ('{s}') contains HTML space characters, which are not valid in tokens.");
        return dom_err(vm, "InvalidCharacterError", &m);
    }
    Ok(s)
}
fn token_proto(vm: &mut Vm, o: Obj) {
    fn me(vm: &mut Vm, t: Value) -> Res<Obj> {
        this(vm, t, T_TOKENS)?;
        Ok(t.as_obj())
    }
    get(vm, o, "length", |vm, t, _| {
        let o = me(vm, t)?;
        Ok(Value::int(tokens(o).len() as i32))
    });
    gs(
        vm,
        o,
        "value",
        |vm, t, _| {
            let o = me(vm, t)?;
            let h = o.host().unwrap();
            Ok(vm.str(pg().d.attr(h.id as Id, &h.vals[0].as_str().to_rust()).unwrap_or("")))
        },
        |vm, t, x| {
            let o = me(vm, t)?;
            let s = sarg(vm, x, 0)?;
            let h = o.host().unwrap();
            let a = h.vals[0].as_str().to_rust();
            set_attr(vm, h.id as Id, &a, &s);
            OK
        },
    );
    m(vm, o, "contains", 1, |vm, t, x| {
        let o = me(vm, t)?;
        let s = sarg(vm, x, 0)?;
        let h = o.host().unwrap();
        let d = &pg().d;
        Ok(Value::bool(if vm.to_rust(h.vals[0])? == "class" {
            d.has_class(h.id as Id, &s)
        } else {
            tokens(o).contains(&s)
        }))
    });
    m(vm, o, "add", 0, |vm, t, x| {
        let o = me(vm, t)?;
        let mut v = tokens(o);
        let n = v.len();
        for i in 0..x.len() {
            let s = token(vm, x, i)?;
            if !v.contains(&s) {
                v.push(s);
            }
        }
        if v.len() != n {
            store_tokens(vm, o, &v);
        }
        OK
    });
    m(vm, o, "remove", 0, |vm, t, x| {
        let o = me(vm, t)?;
        let mut v = tokens(o);
        let n = v.len();
        for i in 0..x.len() {
            let s = token(vm, x, i)?;
            v.retain(|z| *z != s);
        }
        if v.len() != n {
            store_tokens(vm, o, &v);
        }
        OK
    });
    m(vm, o, "toggle", 1, |vm, t, x| {
        let o = me(vm, t)?;
        let s = token(vm, x, 0)?;
        let mut v = tokens(o);
        let has = v.contains(&s);
        let want = if x.len() > 1 && !x[1].is_undef() { x[1].truthy() } else { !has };
        if want != has {
            if want {
                v.push(s);
            } else {
                v.retain(|z| *z != s);
            }
            store_tokens(vm, o, &v);
        }
        Ok(Value::bool(want))
    });
    m(vm, o, "replace", 2, |vm, t, x| {
        let o = me(vm, t)?;
        let (a, b) = (token(vm, x, 0)?, token(vm, x, 1)?);
        let mut v = tokens(o);
        let Some(i) = v.iter().position(|z| *z == a) else { return Ok(Value::FALSE) };
        if v.contains(&b) && a != b {
            v.remove(i);
        } else {
            v[i] = b;
        }
        store_tokens(vm, o, &v);
        Ok(Value::TRUE)
    });
    m(vm, o, "item", 1, |vm, t, x| {
        let o = me(vm, t)?;
        let i = vm.to_num(arg(x, 0))? as usize;
        Ok(tokens(o).get(i).map_or(Value::NULL, |s| vm.str(s)))
    });
    m(vm, o, "toString", 0, |vm, t, _| {
        let k = vm.intern("value");
        vm.get_v(t, k)
    });
    m(vm, o, "supports", 1, |_, _, _| Ok(Value::TRUE));
    let ap = vm.protos[js::P::Array as usize];
    for n in ["forEach", "keys", "entries", "values"] {
        let v = vm.get_str(ap, n).unwrap();
        put(vm, o, n, v);
    }
    let v = vm.get_str(ap, "values").unwrap();
    let it = vm.sym.iterator.key;
    vm.define(o, it, v, WC);
}
fn data_attr(s: &str) -> String {
    let mut o = String::from("data-");
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            o.push('-');
            o.push(c.to_ascii_lowercase());
        } else {
            o.push(c);
        }
    }
    o
}
static DATASET: Exotic = Exotic {
    get: |vm, o, k| {
        if vm.key_is_sym(k) {
            return Ok(None);
        }
        let n = data_attr(&vm.key_name(k));
        Ok(pg().d.attr(o.host().unwrap().id as Id, &n).map(|s| vm.str(s)))
    },
    set: |vm, o, k, v| {
        if vm.key_is_sym(k) {
            return Ok(false);
        }
        let n = data_attr(&vm.key_name(k));
        let s = vm.to_rust(v)?;
        set_attr(vm, o.host().unwrap().id as Id, &n, &s);
        Ok(true)
    },
    delete: |vm, o, k| {
        let n = data_attr(&vm.key_name(k));
        remove_attr(vm, o.host().unwrap().id as Id, &n);
        Ok(true)
    },
    keys: |vm, o| {
        let v: Vec<String> = pg().d.elem(o.host().unwrap().id as Id).map_or(vec![], |e| {
            e.attrs
                .iter()
                .filter_map(|a| a.0.s().strip_prefix("data-"))
                .map(|s| {
                    let mut o = String::new();
                    let mut up = false;
                    for c in s.chars() {
                        if c == '-' {
                            up = true;
                        } else if up {
                            o.push(c.to_ascii_uppercase());
                            up = false;
                        } else {
                            o.push(c);
                        }
                    }
                    o
                })
                .collect()
        });
        v.iter().map(|s| vm.key(s)).collect()
    },
};

// ---------------------------------------------------------------- styles
fn css_name(s: &str) -> String {
    if s.contains('-') {
        return s.into();
    }
    if s == "cssFloat" {
        return "float".into();
    }
    let mut o = String::new();
    if s.starts_with("webkit") && s.len() > 6 && s.as_bytes()[6].is_ascii_uppercase()
        || s.starts_with("moz") && s.len() > 3 && s.as_bytes()[3].is_ascii_uppercase()
    {
        o.push('-');
    }
    for c in s.chars() {
        if c.is_ascii_uppercase() {
            o.push('-');
            o.push(c.to_ascii_lowercase());
        } else {
            o.push(c);
        }
    }
    o
}
fn inline(i: Id) -> Vec<Decl> {
    pg().d.attr(i, "style").map_or(vec![], css::decls)
}
fn inline_get(d: &[Decl], n: &str) -> (String, bool) {
    if n.starts_with("--") {
        return d
            .iter()
            .rev()
            .find(|x| x.p == P::Custom && x.name.s() == n)
            .map_or((String::new(), false), |x| (css::css_text(&x.v), x.imp));
    }
    let Some(p) = P::parse(n) else { return (String::new(), false) };
    if let Some(x) = d.iter().rev().find(|x| x.p == p) {
        return (css::css_text(&x.v), x.imp);
    }
    if p.ty() == PTy::Short {
        let parts: Vec<&str> = p.info().4.split(' ').collect();
        let own: Vec<Decl> = d
            .iter()
            .filter(|x| {
                parts.contains(&x.p.name())
                    || P::parse(x.p.name()).is_some_and(|q| {
                        parts.iter().any(|y| {
                            P::parse(y)
                                .is_some_and(|z| z.ty() == PTy::Short && z.info().4.split(' ').any(|w| w == q.name()))
                        })
                    })
            })
            .cloned()
            .collect();
        let c = css::collapse(&own);
        if let Some(x) = c.iter().find(|x| x.0 == p.name()) {
            return (x.1.clone(), x.2);
        }
        if own.len() == parts.len() && !own.is_empty() {
            let init = Style::initial();
            let v: Vec<String> = own
                .iter()
                .map(|x| css::css_text(&x.v))
                .zip(&own)
                .filter(|(s, x)| *s != init.css(x.p) && s != "initial")
                .map(|x| x.0)
                .collect();
            return (if v.is_empty() { "none".into() } else { v.join(" ") }, own[0].imp);
        }
    }
    (String::new(), false)
}
fn inline_set(vm: &mut Vm, i: Id, n: &str, v: &str, imp: bool) {
    let mut d = inline(i);
    let v = v.trim();
    if v.is_empty() {
        let k = d.len();
        drop_prop(&mut d, n);
        if d.len() == k {
            return;
        }
    } else {
        let mut o = vec![];
        let t = css::tokens(v);
        if t.iter().any(|k| matches!(k, css::Tk::Op('!'))) || !css::declare(n, t, imp, &mut o) {
            return;
        }
        for x in &o {
            d.retain(|y| y.p != x.p || x.p == P::Custom && y.name != x.name);
        }
        d.extend(o);
    }
    let s = css::decl_text(&d);
    set_attr(vm, i, "style", &s);
}
fn drop_prop(d: &mut Vec<Decl>, n: &str) {
    if n.starts_with("--") {
        d.retain(|x| !(x.p == P::Custom && x.name.s() == n));
        return;
    }
    let Some(p) = P::parse(n) else { return };
    fn go(d: &mut Vec<Decl>, p: P) {
        d.retain(|x| x.p != p);
        if p.ty() == PTy::Short {
            for q in p.info().4.split(' ') {
                if let Some(q) = P::parse(q) {
                    if q != p {
                        go(d, q);
                    }
                }
            }
        }
    }
    go(d, p);
}
/// getComputedStyle's answer for one property.
fn computed_get(i: Id, ps: u8, n: &str) -> String {
    let p = pg();
    if p.d.elem(i).is_none() || !p.d.connected(i) {
        return String::new();
    }
    p.styles();
    let s = if ps == 0 { p.st.style_of(&mut p.d, i) } else { p.st.pseudo_of(&mut p.d, i, ps) };
    if n.starts_with("--") {
        return s.var(Name::new(n)).map_or(String::new(), |t| css::css_text(t));
    }
    let Some(q) = P::parse(n) else { return String::new() };
    if ps == 0
        && matches!(
            q,
            P::Width
                | P::Height
                | P::MarginTop
                | P::MarginRight
                | P::MarginBottom
                | P::MarginLeft
                | P::PaddingTop
                | P::PaddingRight
                | P::PaddingBottom
                | P::PaddingLeft
                | P::Top
                | P::Right
                | P::Bottom
                | P::Left
                | P::Transform
        )
    {
        p.layout();
        if let Some(b) = p.tree.of.get(&i) {
            let x = &p.tree.b[*b as usize];
            let inl = s.display() == K::Inline && x.kind != layout::Kind::Replaced;
            let bb = s.k(P::BoxSizing) == K::BorderBox;
            let e = |a: usize| if bb { 0.0 } else { s.border(a) + x.pad[a] + s.border(a + 2) + x.pad[a + 2] };
            let up = layout::up(&p.tree.b, *b);
            let c = &p.tree.b[up as usize];
            let cw = c.w - c.style.border(1) - c.style.border(3) - c.pad[1] - c.pad[3];
            let v = match q {
                P::Width if !inl => Some(x.w - e(1)),
                P::Height if !inl => Some(x.h - e(0)),
                P::PaddingTop => Some(x.pad[0]),
                P::PaddingRight => Some(x.pad[1]),
                P::PaddingBottom => Some(x.pad[2]),
                P::PaddingLeft => Some(x.pad[3]),
                P::MarginTop | P::MarginBottom => s.l(q).px(cw).or(Some(0.0)),
                P::MarginLeft | P::MarginRight => s.l(q).px(cw).or_else(|| {
                    let free = cw - x.w - s.l(P::MarginLeft).or0(cw) - s.l(P::MarginRight).or0(cw);
                    let n = s.l(P::MarginLeft).auto() as u8 + s.l(P::MarginRight).auto() as u8;
                    Some((free / n.max(1) as f32).max(0.0))
                }),
                P::Top | P::Left | P::Right | P::Bottom if s.positioned() => {
                    let ab = s.out_of_flow();
                    let hor = matches!(q, P::Left | P::Right);
                    s.l(q).px(if hor { cw } else { c.h - c.style.border(0) - c.style.border(2) }).or_else(|| {
                        if ab {
                            let o = layout::origin(&p.tree.b, *b);
                            let mut k = up;
                            while k > 1 && !p.tree.b[k as usize].style.positioned() {
                                k = layout::up(&p.tree.b, k);
                            }
                            let z = &p.tree.b[k as usize];
                            let zo = layout::origin(&p.tree.b, k);
                            Some(match q {
                                P::Left => o.0 - zo.0 - z.style.border(3) - s.l(P::MarginLeft).or0(cw),
                                P::Top => o.1 - zo.1 - z.style.border(0) - s.l(P::MarginTop).or0(cw),
                                P::Right => zo.0 + z.w - z.style.border(1) - o.0 - x.w - s.l(P::MarginRight).or0(cw),
                                _ => zo.1 + z.h - z.style.border(2) - o.1 - x.h - s.l(P::MarginBottom).or0(cw),
                            })
                        } else {
                            None
                        }
                    })
                }
                P::Transform => {
                    return s.some(P::Transform).map_or("none".into(), |t| {
                        let m = crate::paint::transform_of(t, x.w, x.h).0;
                        format!(
                            "matrix({})",
                            m.iter()
                                .map(|v| js::value::num_to_string((*v as f64 * 1e6).round() / 1e6))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
                }
                _ => None,
            };
            if let Some(v) = v {
                return css::px((v * 1000.0).round() / 1000.0);
            }
            if s.l(q) == Len::K(K::Auto) || inl {
                return "auto".into();
            }
        }
    }
    s.css(q)
}
fn style_get(o: Obj, n: &str) -> String {
    let h = o.host().unwrap();
    if h.vals[0].is_undef() {
        inline_get(&inline(h.id as Id), n).0
    } else {
        computed_get(h.id as Id, h.vals[0].as_int() as u8, n)
    }
}
static STYLE: Exotic = Exotic {
    get: |vm, o, k| {
        if vm.key_is_sym(k) {
            return Ok(None);
        }
        if k.is_index() {
            let h = o.host().unwrap();
            return Ok(if h.vals[0].is_undef() {
                names(h.id as Id).get(k.idx()).map(|s| vm.str(s))
            } else {
                crate::props::PROPS.get(k.idx()).map(|p| vm.str(p.1))
            });
        }
        let n = vm.key_name(k);
        if n.starts_with('\u{1}') {
            return Ok(None);
        }
        let c = css_name(&n);
        if P::parse(&c).is_none() || c.starts_with("--") {
            return Ok(None);
        }
        Ok(Some(vm.str(&style_get(o, &c))))
    },
    set: |vm, o, k, v| {
        if vm.key_is_sym(k) || k.is_index() {
            return Ok(false);
        }
        let c = css_name(&vm.key_name(k));
        if P::parse(&c).is_none() || c.starts_with("--") {
            return Ok(false);
        }
        let h = o.host().unwrap();
        if !h.vals[0].is_undef() {
            return dom_err(
                vm,
                "NoModificationAllowedError",
                "These styles are computed, and therefore the property is read-only.",
            );
        }
        let s = if v.is_null() { String::new() } else { vm.to_rust(v)? };
        let i = h.id as Id;
        inline_set(vm, i, &c, &s, false);
        Ok(true)
    },
    delete: |_, _, _| Ok(false),
    keys: |_, o| {
        let h = o.host().unwrap();
        (0..if h.vals[0].is_undef() { names(h.id as Id).len() } else { 0 }).map(|i| PropKey::index(i as u32)).collect()
    },
};
fn names(i: Id) -> Vec<String> {
    inline(i).iter().map(|d| if d.p == P::Custom { d.name.s().into() } else { d.p.name().to_string() }).collect()
}
fn style_obj(vm: &mut Vm, i: Id, ps: Value) -> Obj {
    let p = proto(vm, "CSSStyleDeclaration");
    let o = host(vm, p, T_STYLE, i as u64, Some(&STYLE), None);
    o.host().unwrap().vals = vec![ps];
    o
}
pub fn computed(vm: &mut Vm, i: Id, ps: u8) -> Value {
    Value::obj(style_obj(vm, i, Value::int(ps as i32)))
}
fn style_proto(vm: &mut Vm, o: Obj) {
    fn me(vm: &mut Vm, t: Value) -> Res<Obj> {
        this(vm, t, T_STYLE)?;
        Ok(t.as_obj())
    }
    m(vm, o, "getPropertyValue", 1, |vm, t, x| {
        let o = me(vm, t)?;
        let n = sarg(vm, x, 0)?;
        let n = if n.starts_with("--") { n } else { n.to_ascii_lowercase() };
        Ok(vm.str(&style_get(o, &n)))
    });
    m(vm, o, "getPropertyPriority", 1, |vm, t, x| {
        let o = me(vm, t)?;
        let n = sarg(vm, x, 0)?;
        let h = o.host().unwrap();
        Ok(vm.str(if h.vals[0].is_undef() && inline_get(&inline(h.id as Id), &n).1 { "important" } else { "" }))
    });
    m(vm, o, "setProperty", 2, |vm, t, x| {
        let o = me(vm, t)?;
        let n = sarg(vm, x, 0)?;
        let v = if arg(x, 1).is_null() { String::new() } else { sarg(vm, x, 1)? };
        let imp = if arg(x, 2).is_nullish() { false } else { sarg(vm, x, 2)?.eq_ignore_ascii_case("important") };
        let h = o.host().unwrap();
        if !h.vals[0].is_undef() {
            return dom_err(
                vm,
                "NoModificationAllowedError",
                "These styles are computed, and therefore the property is read-only.",
            );
        }
        let n = if n.starts_with("--") { n } else { n.to_ascii_lowercase() };
        inline_set(vm, h.id as Id, &n, &v, imp);
        OK
    });
    m(vm, o, "removeProperty", 1, |vm, t, x| {
        let o = me(vm, t)?;
        let n = sarg(vm, x, 0)?;
        let i = o.host().unwrap().id as Id;
        let old = inline_get(&inline(i), &n).0;
        inline_set(vm, i, &n, "", false);
        Ok(vm.str(&old))
    });
    m(vm, o, "item", 1, |vm, t, x| {
        let k = vm.to_key(arg(x, 0))?;
        let v = vm.get_v(t, k)?;
        Ok(if v.is_undef() { vm.str("") } else { v })
    });
    get(vm, o, "length", |vm, t, _| {
        let o = me(vm, t)?;
        let h = o.host().unwrap();
        Ok(Value::int(if h.vals[0].is_undef() { inline(h.id as Id).len() } else { crate::props::PROPS.len() } as i32))
    });
    put(vm, o, "parentRule", Value::NULL);
    gs(
        vm,
        o,
        "cssText",
        |vm, t, _| {
            let o = me(vm, t)?;
            let h = o.host().unwrap();
            Ok(if h.vals[0].is_undef() { vm.str(&css::decl_text(&inline(h.id as Id))) } else { vm.str("") })
        },
        |vm, t, x| {
            let o = me(vm, t)?;
            let s = sarg(vm, x, 0)?;
            let s = css::decl_text(&css::decls(&s));
            set_attr(vm, o.host().unwrap().id as Id, "style", &s);
            OK
        },
    );
    let ap = vm.protos[js::P::Array as usize];
    let v = vm.get_str(ap, "values").unwrap();
    let it = vm.sym.iterator.key;
    vm.define(o, it, v, WC);
}

// ---------------------------------------------------------------- forms
pub fn form_of(d: &Dom, i: Id) -> Id {
    if let Some(f) = d.attr(i, "form") {
        return d.descend(DOC).find(|k| d.tag(*k) == "form" && d.attr(*k, "id") == Some(f)).unwrap_or(0);
    }
    let mut p = d.n(i).parent;
    while p != 0 && d.tag(p) != "form" {
        p = d.n(p).parent;
    }
    p
}
pub fn controls(d: &Dom, f: Id) -> Vec<Id> {
    let r = d.root(f);
    let id = d.attr(f, "id");
    let is = |k: Id| {
        matches!(d.tag(k), "input" | "button" | "select" | "textarea" | "fieldset" | "output" | "object")
            && d.attr(k, "type") != Some("image")
    };
    if d.tag(f) == "fieldset" {
        return d.descend(f).filter(|k| is(*k)).collect();
    }
    if id.is_none() {
        return d.descend(f).filter(|k| is(*k) && d.attr(*k, "form").is_none()).collect();
    }
    d.descend(r).filter(|k| is(*k) && form_of(d, *k) == f).collect()
}
pub fn label_target(d: &Dom, l: Id) -> Id {
    let ok = |k: Id| {
        matches!(d.tag(k), "input" | "button" | "select" | "textarea" | "meter" | "progress" | "output")
            && d.attr(k, "type") != Some("hidden")
    };
    if let Some(f) = d.attr(l, "for") {
        return d.descend(DOC).find(|k| d.attr(*k, "id") == Some(f)).filter(|k| ok(*k)).unwrap_or(0);
    }
    d.descend(l).find(|k| ok(*k)).unwrap_or(0)
}
/// Access to controls as properties of a form, and options of a select.
pub static NAMED: Exotic = Exotic {
    get: |vm, o, k| {
        let i = o.host().unwrap().id as Id;
        let d = &pg().d;
        let sel = d.tag(i) == "select";
        if k.is_index() {
            let v = if sel { d.options(i) } else { controls(d, i) };
            return Ok(v.get(k.idx()).map(|k| wrap(vm, *k)));
        }
        if sel || vm.key_is_sym(k) {
            return Ok(None);
        }
        let n = vm.key_name(k);
        if n.is_empty() || n.starts_with('\u{1}') {
            return Ok(None);
        }
        let v: Vec<Id> = controls(d, i)
            .into_iter()
            .filter(|c| d.attr(*c, "name") == Some(&n) || d.attr(*c, "id") == Some(&n))
            .collect();
        match v.len() {
            0 => Ok(None),
            1 => Ok(Some(wrap(vm, v[0]))),
            _ => Ok(Some(crate::node::list(vm, v))),
        }
    },
    set: |vm, o, k, v| {
        let i = o.host().unwrap().id as Id;
        if k.is_index() && pg().d.tag(i) == "select" {
            let p = live(vm, Kind::Options, i, vec![], false);
            let q = p.as_obj();
            vm.put(q, k, v)?;
            return Ok(true);
        }
        Ok(false)
    },
    delete: |_, _, _| Ok(false),
    keys: |vm, o| {
        o.shape
            .table()
            .ents
            .iter()
            .map(|e| e.key)
            .filter(|k| *k != PropKey::NONE && !vm.key_name(*k).starts_with('\u{1}'))
            .collect()
    },
};
/// Name/value pairs a form submits. Values with a third part are files.
pub fn entries(d: &Dom, f: Id, by: Id) -> Vec<(String, String)> {
    let mut o = vec![];
    for c in controls(d, f) {
        if d.disabled(c) || {
            let mut p = d.n(c).parent;
            let mut dl = false;
            while p != 0 {
                dl |= d.tag(p) == "datalist";
                p = d.n(p).parent;
            }
            dl
        } {
            continue;
        }
        let Some(n) = d.attr(c, "name").filter(|n| !n.is_empty()) else { continue };
        let ty = d.attr(c, "type").unwrap_or("").to_ascii_lowercase();
        match d.tag(c) {
            "select" => {
                for k in d.options(c) {
                    let on = if d.attr(c, "multiple").is_some() { d.checked(k) } else { d.selected(c) == k };
                    if on && !d.disabled(k) {
                        o.push((n.into(), d.value(k)));
                    }
                }
            }
            "button" => {
                if c == by {
                    o.push((n.into(), d.value(c)));
                }
            }
            "input" => match &ty[..] {
                "submit" | "button" | "reset" => {
                    if c == by {
                        o.push((n.into(), d.value(c)));
                    }
                }
                "checkbox" | "radio" => {
                    if d.checked(c) {
                        o.push((n.into(), d.value(c)));
                    }
                }
                "file" => {}
                _ => o.push((n.into(), d.value(c))),
            },
            "textarea" => o.push((n.into(), d.value(c).replace("\r\n", "\n").replace('\n', "\r\n"))),
            _ => {}
        }
    }
    o
}
pub fn form_text(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b' ' => o.push('+'),
            b if b.is_ascii_alphanumeric() || b"*-._".contains(&b) => o.push(b as char),
            b => o += &format!("%{b:02X}"),
        }
    }
    o
}
fn form_encode(v: &[(String, String)]) -> String {
    v.iter().map(|(a, b)| format!("{}={}", form_text(a), form_text(b))).collect::<Vec<_>>().join("&")
}
/// Checks constraints; the first bad control gets focus.
fn check(vm: &mut Vm, f: Id, ui: bool) -> bool {
    let d = &pg().d;
    let bad: Vec<Id> = controls(d, f).into_iter().filter(|c| !d.disabled(*c) && !valid(d, *c)).collect();
    for (k, c) in bad.iter().enumerate() {
        if fire(vm, Tgt::Node(*c), "invalid", CANCEL) && ui && k == 0 {
            focus(vm, *c, true);
        }
    }
    bad.is_empty()
}
pub fn valid(d: &Dom, i: Id) -> bool {
    if d.disabled(i)
        || matches!(d.attr(i, "type"), Some("hidden" | "button" | "reset"))
        || !matches!(d.tag(i), "input" | "select" | "textarea")
    {
        return d.ex(i).is_none_or(|x| x.result.is_empty());
    }
    css::valid(d, i) && d.ex(i).is_none_or(|x| x.result.is_empty())
}
/// Fires submit and sends the form unless that was cancelled.
fn submit(vm: &mut Vm, f: Id, by: Id) {
    let p = pg();
    if p.d.attr(f, "novalidate").is_none()
        && (by == 0 || p.d.attr(by, "formnovalidate").is_none())
        && !check(vm, f, true)
    {
        return;
    }
    let s = wrap(vm, by);
    if !fire_with(vm, Tgt::Node(f), "SubmitEvent", "submit", BUBBLES | CANCEL, &[("submitter", s)]) {
        return;
    }
    if p.d.elem(f).is_none() || !p.d.connected(f) {
        return;
    }
    if let Err(e) = send_form(vm, f, by) {
        report(vm, e);
    }
}
pub fn send_form(vm: &mut Vm, f: Id, by: Id) -> Res<()> {
    let p = pg();
    let at =
        |n: &str| (if by != 0 { p.d.attr(by, &format!("form{n}")) } else { None }).or(p.d.attr(f, n)).unwrap_or("");
    let method = at("method").to_ascii_lowercase();
    let e = entries(&p.d, f, by);
    if method == "dialog" {
        let mut q = f;
        while q != 0 && p.d.tag(q) != "dialog" {
            q = p.d.n(q).parent;
        }
        if q != 0 {
            let v = if by != 0 { p.d.value(by) } else { String::new() };
            close_dialog(vm, q, Some(v));
        }
        return Ok(());
    }
    let a = at("action");
    let here = p.url.href();
    let Some(mut u) = Url::parse(if a.is_empty() { &here } else { a }, Some(&p.base)) else { return Ok(()) };
    if u.scheme == "javascript" {
        p.navigate(u.href(), false);
        return Ok(());
    }
    if method != "post" {
        u.query = Some(form_encode(&e));
        p.nav =
            Some(Nav::Go { url: u.href(), method: "GET".into(), body: vec![], ctype: String::new(), replace: false });
        return Ok(());
    }
    let (body, ctype) = if at("enctype").eq_ignore_ascii_case("multipart/form-data") {
        let b = format!("----FormBoundary{:016x}", {
            vm.rng = vm.rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            vm.rng
        });
        let mut s = String::new();
        for (n, v) in &e {
            s += &format!("--{b}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{v}\r\n", n.replace('"', "%22"));
        }
        s += &format!("--{b}--\r\n");
        (s, format!("multipart/form-data; boundary={b}"))
    } else {
        (form_encode(&e), "application/x-www-form-urlencoded".into())
    };
    p.nav = Some(Nav::Go { url: u.href(), method: "POST".into(), body: body.into_bytes(), ctype, replace: false });
    Ok(())
}
pub fn implicit_submit(vm: &mut Vm, i: Id) {
    let d = &pg().d;
    if d.tag(i) == "input" && matches!(d.attr(i, "type"), Some("checkbox" | "radio")) {
        return;
    }
    let f = form_of(d, i);
    if f == 0 {
        let _ = fire(vm, Tgt::Node(i), "change", BUBBLES);
        return;
    }
    let _ = fire(vm, Tgt::Node(i), "change", BUBBLES);
    let d = &pg().d;
    match controls(d, f).into_iter().find(|c| is_submit(d, *c)) {
        Some(b) => {
            if !d.disabled(b) {
                click(vm, b);
            }
        }
        None => submit(vm, f, 0),
    }
}
fn is_submit(d: &Dom, c: Id) -> bool {
    let t = d.attr(c, "type").map(|t| t.to_ascii_lowercase());
    match d.tag(c) {
        "button" => !matches!(t.as_deref(), Some("button" | "reset")),
        "input" => matches!(t.as_deref(), Some("submit" | "image")),
        _ => false,
    }
}
fn reset(vm: &mut Vm, f: Id) {
    if !fire(vm, Tgt::Node(f), "reset", BUBBLES | CANCEL) {
        return;
    }
    let d = &mut pg().d;
    for c in controls(d, f) {
        if let Some(e) = d.elem_mut(c) {
            if let Some(x) = &mut e.extra {
                x.value = None;
                x.checked = None;
                x.caret = (0, 0);
            }
        }
        if d.tag(c) == "select" {
            for o in d.options(c) {
                if d.ex(o).is_some() {
                    d.extra(o).checked = None;
                }
            }
        }
    }
    d.version += 1;
    d.style_version += 1;
}
/// Group members of a radio button.
fn radios(d: &Dom, i: Id) -> Vec<Id> {
    let n = d.attr(i, "name").unwrap_or("");
    if n.is_empty() {
        return vec![];
    }
    let f = form_of(d, i);
    d.descend(d.root(i))
        .filter(|k| {
            *k != i
                && d.tag(*k) == "input"
                && d.attr(*k, "type").is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                && d.attr(*k, "name") == Some(n)
                && form_of(d, *k) == f
        })
        .collect()
}
fn set_checked(d: &mut Dom, i: Id, on: bool) {
    if on && d.attr(i, "type").is_some_and(|t| t.eq_ignore_ascii_case("radio")) {
        for k in radios(d, i) {
            d.extra(k).checked = Some(false);
        }
    }
    d.extra(i).checked = Some(on);
    d.version += 1;
    d.style_version += 1;
}
/// What a click changed before listeners ran, so that it can be undone.
pub struct Act {
    i: Id,
    was: bool,
    other: Id,
    ind: bool,
}
pub fn pre_click(d: &mut Dom, i: Id) -> Option<Act> {
    if d.tag(i) != "input" || d.disabled(i) {
        return None;
    }
    let ty = d.attr(i, "type")?.to_ascii_lowercase();
    let was = d.checked(i);
    let ind = d.ex(i).is_some_and(|x| x.indeterminate);
    match &ty[..] {
        "checkbox" => {
            d.extra(i).indeterminate = false;
            set_checked(d, i, !was);
            Some(Act { i, was, other: 0, ind })
        }
        "radio" => {
            let other = radios(d, i).into_iter().find(|k| d.checked(*k)).unwrap_or(0);
            set_checked(d, i, true);
            Some(Act { i, was, other, ind })
        }
        _ => None,
    }
}
pub fn post_click(vm: &mut Vm, i: Id, act: Option<Act>, ok: bool, ev: Obj) {
    let p = pg();
    if let Some(a) = act {
        if !ok {
            set_checked(&mut p.d, a.i, a.was);
            if a.other != 0 {
                set_checked(&mut p.d, a.other, true);
            }
            p.d.extra(a.i).indeterminate = a.ind;
        } else if a.was != p.d.checked(a.i) {
            fire(vm, Tgt::Node(a.i), "input", BUBBLES | COMPOSED);
            fire(vm, Tgt::Node(a.i), "change", BUBBLES);
        }
        return;
    }
    if !ok {
        return;
    }
    let mut k = i;
    while k != 0 && k != DOC {
        let tag = p.d.tag(k);
        match tag {
            "a" | "area" if p.d.attr(k, "href").is_some() => {
                let h = p.d.attr(k, "href").unwrap().to_string();
                let t = p.d.attr(k, "target").unwrap_or("").to_ascii_lowercase();
                if p.d.attr(k, "download").is_some() {
                    if let Some(u) = Url::parse(&h, Some(&p.base)) {
                        (p.env.log)("download", &u.href());
                    }
                    return;
                }
                let new = p.key_mods & (CTRL | META) != 0 || t == "_blank";
                if new {
                    if let Some(u) = Url::parse(&h, Some(&p.base)) {
                        if u.scheme != "javascript" {
                            (p.env.log)("open", &u.href());
                            return;
                        }
                    }
                }
                if t == "_top" || t == "_parent" {
                    if let Some(mut q) = p.parent {
                        if t == "_top" {
                            while let Some(z) = unsafe { (*q).parent } {
                                q = z;
                            }
                        }
                        if let Some(u) = Url::parse(&h, Some(&p.base)) {
                            unsafe { (*q).navigate(u.href(), false) };
                        }
                        return;
                    }
                }
                p.navigate(h, false);
                return;
            }
            "button" | "input" => {
                if p.d.disabled(k) {
                    return;
                }
                let ty = p.d.attr(k, "type").unwrap_or("").to_ascii_lowercase();
                let f = form_of(&p.d, k);
                if is_submit(&p.d, k) {
                    if f != 0 {
                        submit(vm, f, k);
                    }
                } else if ty == "reset" && f != 0 {
                    reset(vm, f);
                }
                if let Some(t) = p.d.attr(k, "popovertarget").map(String::from) {
                    let q = p.d.by_id(&t);
                    if q != 0 {
                        let a = p.d.attr(k, "popovertargetaction").unwrap_or("toggle");
                        let open = p.d.attr(q, "-popover").is_some();
                        if a == "show" && !open || a == "hide" && open || a == "toggle" {
                            popover(vm, q, !open);
                        }
                    }
                }
                if let Some(t) = p.d.attr(k, "commandfor").map(String::from) {
                    let q = p.d.by_id(&t);
                    match p.d.attr(k, "command").unwrap_or("") {
                        "show-modal" => {
                            p.d.set_attr(q, "open", "");
                            p.d.set_attr(q, "-modal", "");
                        }
                        "close" => close_dialog(vm, q, None),
                        _ => {}
                    }
                }
                return;
            }
            "label" => {
                let t = label_target(&p.d, k);
                if t != 0 && !p.d.contains(t, i) {
                    let _ = ev;
                    if p.focusable(t) && !matches!(p.d.attr(t, "type"), Some("checkbox" | "radio")) {
                        focus(vm, t, false);
                    }
                    click(vm, t);
                }
                return;
            }
            "summary" => {
                let q = p.d.n(k).parent;
                if p.d.tag(q) == "details" && p.d.kid_elems(q).find(|z| p.d.tag(*z) == "summary") == Some(k) {
                    let open = p.d.attr(q, "open").is_some();
                    if open {
                        p.d.remove_attr(q, "open");
                    } else {
                        if let Some(n) = p.d.attr(q, "name").map(String::from) {
                            for z in
                                p.d.descend(DOC)
                                    .filter(|z| *z != q && p.d.tag(*z) == "details" && p.d.attr(*z, "name") == Some(&n))
                                    .collect::<Vec<_>>()
                            {
                                p.d.remove_attr(z, "open");
                            }
                        }
                        p.d.set_attr(q, "open", "");
                    }
                    p.tasks.push_back(Box::new(move |vm| {
                        fire(vm, Tgt::Node(q), "toggle", 0);
                    }));
                }
                return;
            }
            "select" | "textarea" | "option" => return,
            _ => {}
        }
        k = crate::style::flat_parent(&p.d, k);
    }
}
fn close_dialog(vm: &mut Vm, i: Id, v: Option<String>) {
    let p = pg();
    if p.d.attr(i, "open").is_none() {
        return;
    }
    p.d.remove_attr(i, "open");
    p.d.remove_attr(i, "-modal");
    if let Some(v) = v {
        p.d.extra(i).result = v;
    }
    after_dom(vm);
    p.tasks.push_back(Box::new(move |vm| {
        fire(vm, Tgt::Node(i), "close", 0);
    }));
}
fn popover(vm: &mut Vm, i: Id, open: bool) {
    let p = pg();
    let (a, b) = (vm.str(if open { "closed" } else { "open" }), vm.str(if open { "open" } else { "closed" }));
    fire_with(vm, Tgt::Node(i), "ToggleEvent", "beforetoggle", CANCEL, &[("oldState", a), ("newState", b)]);
    if open {
        p.d.set_attr(i, "-popover", "");
    } else {
        p.d.remove_attr(i, "-popover");
    }
    after_dom(vm);
    p.tasks.push_back(Box::new(move |vm| {
        if pg().d.elem(i).is_none() {
            return;
        }
        let (a, b) = (vm.str(if open { "closed" } else { "open" }), vm.str(if open { "open" } else { "closed" }));
        fire_with(vm, Tgt::Node(i), "ToggleEvent", "toggle", 0, &[("oldState", a), ("newState", b)]);
    }));
}
pub fn canvas_resized(p: &mut Page, i: Id) {
    if p.d.tag(i) == "canvas" && p.d.ex(i).is_some_and(|x| x.canvas.is_some()) {
        let (w, h) = canvas_size(&p.d, i);
        p.d.extra(i).canvas = Some(Box::new(crate::canvas::Canvas::new(w, h)));
    }
    let (w, h) = canvas_size(&p.d, i);
    if let Some(g) = p.d.ex(i).and_then(|x| x.gl.as_ref()) {
        g.borrow_mut().resize(w, h);
        p.repaint = true;
    }
}
pub fn canvas_size(d: &Dom, i: Id) -> (i32, i32) {
    let g = |n: &str, v: i32| d.attr(i, n).and_then(|s| s.trim().parse().ok()).filter(|x| *x >= 0).unwrap_or(v);
    (g("width", 300), g("height", 150))
}

// Selection offsets are UTF-16 units for scripts and bytes inside.
fn to_units(s: &str, b: usize) -> i32 {
    let mut b = b.min(s.len());
    while !s.is_char_boundary(b) {
        b -= 1;
    }
    s[..b].encode_utf16().count() as i32
}
fn to_bytes(s: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

// ---------------------------------------------------------------- interfaces
macro_rules! id {
    ($vm:expr, $t:expr) => {
        node($vm, $t)?
    };
}
macro_rules! num {
    ($vm:expr, $o:expr, $n:expr, $f:expr) => {
        get($vm, $o, $n, |vm, t, _| {
            let i = node(vm, t)?;
            let f: fn(&mut Page, Id) -> f32 = $f;
            Ok(Value::num(f(pg().layout(), i).round() as f64))
        })
    };
}
macro_rules! link {
    ($vm:expr, $o:expr, $n:expr, $f:expr) => {
        get($vm, $o, $n, |vm, t, _| {
            let i = node(vm, t)?;
            let f: fn(&Dom, Id) -> Id = $f;
            let r = f(&pg().d, i);
            Ok(wrap(vm, r))
        })
    };
}
macro_rules! list {
    ($vm:expr, $o:expr, $n:expr, $k:expr) => {
        get($vm, $o, $n, |vm, t, _| {
            let i = node(vm, t)?;
            Ok(once(vm, t.as_obj(), concat!("\u{1}", $n), |vm| live(vm, $k, i, vec![], false).as_obj()))
        })
    };
}
pub fn setup(vm: &mut Vm, name: &str, o: Obj) {
    if matches!(name, "HTMLElement" | "SVGElement" | "MathMLElement") {
        gs(
            vm,
            o,
            "style",
            |vm, t, _| {
                let i = id!(vm, t);
                Ok(once(vm, t.as_obj(), "\u{1}style", |vm| style_obj(vm, i, Value::UNDEF)))
            },
            |vm, t, x| {
                let i = id!(vm, t);
                let s = sarg(vm, x, 0)?;
                let s = css::decl_text(&css::decls(&s));
                set_attr(vm, i, "style", &s);
                OK
            },
        );
        get(vm, o, "dataset", |vm, t, _| {
            let i = id!(vm, t);
            Ok(once(vm, t.as_obj(), "\u{1}data", |vm| {
                let p = proto(vm, "DOMStringMap");
                host(vm, p, T_DATASET, i as u64, Some(&DATASET), None)
            }))
        });
        gs(
            vm,
            o,
            "tabIndex",
            |vm, t, _| {
                let i = id!(vm, t);
                let p = pg();
                Ok(Value::int(p.d.attr(i, "tabindex").and_then(|s| s.trim().parse().ok()).unwrap_or(
                    if p.focusable(i) || matches!(p.d.tag(i), "button" | "input" | "select" | "textarea") {
                        0
                    } else {
                        -1
                    },
                )))
            },
            |vm, t, x| {
                let i = id!(vm, t);
                let n = vm.to_i32(arg(x, 0))?;
                set_attr(vm, i, "tabindex", &n.to_string());
                OK
            },
        );
        m(vm, o, "focus", 0, |vm, t, _| {
            let i = id!(vm, t);
            let p = pg();
            if p.focusable(i) && p.d.connected(i) {
                p.layout();
                if p.tree.of.contains_key(&i) {
                    let k = p.key_mods == 0 && p.down == 0;
                    focus(vm, i, false);
                    p.d.focus_ring |= k;
                }
            }
            OK
        });
        m(vm, o, "blur", 0, |vm, t, _| {
            let i = id!(vm, t);
            if pg().d.focus == i {
                focus(vm, 0, false);
            }
            OK
        });
    }
    if matches!(
        name,
        "HTMLButtonElement"
            | "HTMLInputElement"
            | "HTMLSelectElement"
            | "HTMLTextAreaElement"
            | "HTMLFieldSetElement"
            | "HTMLOutputElement"
            | "HTMLObjectElement"
    ) {
        link!(vm, o, "form", form_of);
        get(vm, o, "willValidate", |vm, t, _| {
            let i = id!(vm, t);
            let d = &pg().d;
            Ok(Value::bool(!d.disabled(i) && !matches!(d.attr(i, "type"), Some("hidden" | "button" | "reset"))))
        });
        m(vm, o, "checkValidity", 0, |vm, t, _| {
            let i = id!(vm, t);
            let ok = valid(&pg().d, i);
            if !ok {
                fire(vm, Tgt::Node(i), "invalid", CANCEL);
            }
            Ok(Value::bool(ok))
        });
        m(vm, o, "reportValidity", 0, |vm, t, _| {
            let i = id!(vm, t);
            let ok = valid(&pg().d, i);
            if !ok && fire(vm, Tgt::Node(i), "invalid", CANCEL) {
                focus(vm, i, true);
            }
            Ok(Value::bool(ok))
        });
        m(vm, o, "setCustomValidity", 1, |vm, t, x| {
            let i = id!(vm, t);
            let s = sarg(vm, x, 0)?;
            pg().d.extra(i).result = s;
            pg().d.style_version += 1;
            OK
        });
        get(vm, o, "validity", |vm, t, _| lib(vm, 4, "validity", &[t]));
        get(vm, o, "validationMessage", |vm, t, _| lib(vm, 4, "validationMessage", &[t]));
        list!(vm, o, "labels", Kind::Labels);
    }
    if matches!(name, "HTMLInputElement" | "HTMLTextAreaElement") {
        gs(
            vm,
            o,
            "value",
            |vm, t, _| {
                let i = id!(vm, t);
                let s = pg().d.value(i);
                Ok(vm.str(&s))
            },
            |vm, t, x| {
                let i = id!(vm, t);
                let s = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
                let d = &mut pg().d;
                if d.tag(i) == "input"
                    && matches!(
                        d.attr(i, "type"),
                        Some("checkbox" | "radio" | "hidden" | "submit" | "button" | "reset" | "image")
                    )
                {
                    set_attr(vm, i, "value", &s);
                    return OK;
                }
                let s = if d.tag(i) == "input" { s.replace(['\n', '\r'], "") } else { s.replace("\r\n", "\n") };
                let s = match d.attr(i, "type") {
                    Some("number") if s.trim().parse::<f64>().is_err() => String::new(),
                    Some("range") => {
                        let g = |n: &str, v: f64| d.attr(i, n).and_then(|x| x.parse().ok()).unwrap_or(v);
                        let (a, b) = (g("min", 0.0), g("max", 100.0));
                        js::value::num_to_string(s.parse::<f64>().unwrap_or((a + b) / 2.0).clamp(a, b.max(a)))
                    }
                    _ => s,
                };
                let n = s.len();
                let e = d.extra(i);
                if e.value.as_ref() != Some(&s) {
                    e.caret = (n, n);
                    e.value = Some(s);
                    d.version += 1;
                    d.style_version += 1;
                }
                OK
            },
        );
        macro_rules! sel {
            ($n:expr, $lo:expr) => {
                gs(
                    vm,
                    o,
                    $n,
                    |vm, t, _| {
                        let i = id!(vm, t);
                        let d = &pg().d;
                        let v = d.value(i);
                        let c = d.ex(i).map_or((v.len(), v.len()), |x| x.caret);
                        Ok(Value::int(to_units(&v, if $lo { c.0.min(c.1) } else { c.0.max(c.1) })))
                    },
                    |vm, t, x| {
                        let i = id!(vm, t);
                        let n = vm.to_num(arg(x, 0))?.max(0.0) as usize;
                        let d = &mut pg().d;
                        let v = d.value(i);
                        let b = to_bytes(&v, n);
                        let e = d.extra(i);
                        if $lo {
                            e.caret = (b, e.caret.1.max(b));
                        } else {
                            e.caret = (e.caret.0.min(b), b);
                        }
                        e.value = Some(v);
                        OK
                    },
                )
            };
        }
        sel!("selectionStart", true);
        sel!("selectionEnd", false);
        gs(
            vm,
            o,
            "selectionDirection",
            |vm, t, _| {
                let i = id!(vm, t);
                let c = pg().d.ex(i).map_or((0, 0), |x| x.caret);
                Ok(vm.str(if c.1 < c.0 { "backward" } else { "forward" }))
            },
            |_, _, _| OK,
        );
        m(vm, o, "setSelectionRange", 2, |vm, t, x| {
            let i = id!(vm, t);
            let (a, b) = (vm.to_num(arg(x, 0))?.max(0.0) as usize, vm.to_num(arg(x, 1))?.max(0.0) as usize);
            let p = pg();
            let v = p.d.value(i);
            let (a, b) = (to_bytes(&v, a.min(b)), to_bytes(&v, b));
            let back = !arg(x, 2).is_undef() && sarg(vm, x, 2)? == "backward";
            let e = p.d.extra(i);
            e.caret = if back { (b, a) } else { (a, b) };
            e.value = Some(v);
            p.repaint = true;
            fire(vm, Tgt::Node(i), "select", BUBBLES);
            OK
        });
        m(vm, o, "select", 0, |vm, t, _| {
            let i = id!(vm, t);
            let p = pg();
            let v = p.d.value(i);
            let e = p.d.extra(i);
            e.caret = (0, v.len());
            e.value = Some(v);
            p.repaint = true;
            if p.focusable(i) && p.d.connected(i) {
                focus(vm, i, false);
            }
            fire(vm, Tgt::Node(i), "select", BUBBLES);
            OK
        });
        m(vm, o, "setRangeText", 1, |vm, t, x| {
            let i = id!(vm, t);
            let s = sarg(vm, x, 0)?;
            let d = &mut pg().d;
            let v = d.value(i);
            let c = d.ex(i).map_or((0, 0), |e| e.caret);
            let (a, b) = if x.len() > 2 {
                (to_bytes(&v, vm.to_num(x[1])? as usize), to_bytes(&v, vm.to_num(x[2])? as usize))
            } else {
                (c.0.min(c.1), c.0.max(c.1))
            };
            let n = format!("{}{s}{}", &v[..a.min(v.len())], &v[b.min(v.len())..]);
            let e = d.extra(i);
            e.value = Some(n);
            e.caret = (a + s.len(), a + s.len());
            d.version += 1;
            OK
        });
    }
    match name {
        "DOMTokenList" => token_proto(vm, o),
        "CSSStyleDeclaration" => style_proto(vm, o),
        "HTMLElement" => html_element(vm, o),
        "CanvasRenderingContext2D" | "CanvasGradient" | "CanvasPattern" | "TextMetrics" => {
            crate::canvas::setup(vm, name, o)
        }
        "SVGElement" => {
            get(vm, o, "className", |vm, t, _| {
                let i = id!(vm, t);
                let r = vm.new_object();
                let s = vm.str(pg().d.attr(i, "class").unwrap_or(""));
                put(vm, r, "baseVal", s);
                put(vm, r, "animVal", s);
                Ok(Value::obj(r))
            });
            link!(vm, o, "ownerSVGElement", |d, i| {
                let mut p = d.n(i).parent;
                while p != 0 && d.tag(p) != "svg" {
                    p = d.n(p).parent;
                }
                p
            });
            link!(vm, o, "viewportElement", |d, i| {
                let mut p = d.n(i).parent;
                while p != 0 && d.tag(p) != "svg" {
                    p = d.n(p).parent;
                }
                p
            });
        }
        "SVGGraphicsElement" => {
            m(vm, o, "getBBox", 0, |vm, t, _| {
                let i = id!(vm, t);
                let p = pg();
                let q = crate::svg::shape(&p.d, i, p.vw, p.vh).map(|q| q.bounds());
                let mut b = q;
                if b.is_none() {
                    for k in p.d.descend(i) {
                        if let Some(q) = crate::svg::shape(&p.d, k, p.vw, p.vh) {
                            let q = q.bounds();
                            b = Some(b.map_or(q, |b| b.join(q)));
                        }
                    }
                }
                let b = b.unwrap_or(crate::raster::Rect::new(0.0, 0.0, 0.0, 0.0));
                let a = [b.x, b.y, b.w, b.h].map(|v| Value::num(v as f64));
                lib(vm, 4, "makeRect", &a)
            });
            m(vm, o, "getScreenCTM", 0, |vm, t, _| {
                let mut i = id!(vm, t);
                let p = pg().layout();
                while i != 0 && !p.tree.of.contains_key(&i) {
                    i = p.d.n(i).parent;
                }
                let r = p.rect(i);
                let a = [Value::num(r.x as f64), Value::num(r.y as f64)];
                lib(vm, 4, "makeShift", &a)
            });
            let f = vm.get_str(o, "getScreenCTM").unwrap();
            put(vm, o, "getCTM", f);
        }
        "SVGGeometryElement" => {
            m(vm, o, "getTotalLength", 0, |vm, t, _| {
                let i = id!(vm, t);
                let p = pg();
                Ok(Value::num(
                    crate::svg::shape(&p.d, i, p.vw, p.vh).map_or(0.0, |q| crate::canvas::along(&q, f32::MAX).0) as f64,
                ))
            });
            m(vm, o, "getPointAtLength", 1, |vm, t, x| {
                let i = id!(vm, t);
                let l = farg(vm, x, 0)?;
                let p = pg();
                let q = crate::svg::shape(&p.d, i, p.vw, p.vh).map_or((0.0, 0.0), |q| crate::canvas::along(&q, l).1);
                lib(vm, 4, "makePoint", &[Value::num(q.0 as f64), Value::num(q.1 as f64)])
            });
        }
        "SVGSVGElement" => {
            m(vm, o, "createSVGPoint", 0, |vm, _, _| lib(vm, 4, "makePoint", &[Value::int(0), Value::int(0)]));
            m(vm, o, "createSVGRect", 0, |vm, _, _| lib(vm, 4, "makeRect", &[]));
            m(vm, o, "createSVGMatrix", 0, |vm, _, _| lib(vm, 4, "makeShift", &[Value::int(0), Value::int(0)]));
        }
        "HTMLAnchorElement" | "HTMLAreaElement" => {
            gs(
                vm,
                o,
                "href",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let p = pg();
                    let s =
                        p.d.attr(i, "href")
                            .map_or(String::new(), |h| Url::parse(h, Some(&p.base)).map_or(h.into(), |u| u.href()));
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_attr(vm, i, "href", &s);
                    OK
                },
            );
            for n in
                ["protocol", "host", "hostname", "port", "pathname", "search", "hash", "username", "password", "origin"]
            {
                let k = vm.intern(n);
                let s = vm.str(n);
                let g = vm.native_fn(
                    k,
                    0,
                    |vm, t, _| {
                        let n = vm.callee.as_obj().native().data[0].as_str().to_rust();
                        let i = id!(vm, t);
                        let p = pg();
                        let s =
                            p.d.attr(i, "href")
                                .and_then(|h| Url::parse(h, Some(&p.base)))
                                .map_or(if n == "protocol" { ":".into() } else { String::new() }, |u| u.part(&n));
                        Ok(vm.str(&s))
                    },
                    vec![s],
                );
                let st = vm.native_fn(
                    k,
                    1,
                    |vm, t, x| {
                        let n = vm.callee.as_obj().native().data[0].as_str().to_rust();
                        let i = id!(vm, t);
                        let v = sarg(vm, x, 0)?;
                        let p = pg();
                        if let Some(mut u) = p.d.attr(i, "href").and_then(|h| Url::parse(h, Some(&p.base))) {
                            u.set(&n, &v);
                            let h = u.href();
                            set_attr(vm, i, "href", &h);
                        }
                        OK
                    },
                    vec![s],
                );
                let _ = vm.define_own(
                    o,
                    k,
                    Desc {
                        get: Some(Value::obj(g)),
                        set: Some(Value::obj(st)),
                        mask: C | E,
                        bits: C | E,
                        ..Default::default()
                    },
                );
            }
            gs(
                vm,
                o,
                "text",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.text_of(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_text_content(vm, i, &s);
                    OK
                },
            );
            get(vm, o, "relList", |vm, t, _| {
                let i = id!(vm, t);
                token_list(vm, t.as_obj(), i, "rel")
            });
            m(vm, o, "toString", 0, |vm, t, _| {
                let k = vm.intern("href");
                vm.get_v(t, k)
            });
        }
        "HTMLLinkElement" => {
            get(vm, o, "relList", |vm, t, _| {
                let i = id!(vm, t);
                token_list(vm, t.as_obj(), i, "rel")
            });
            get(vm, o, "sheet", |vm, t, _| lib(vm, 5, "sheetOf", &[t]));
        }
        "HTMLStyleElement" => {
            get(vm, o, "sheet", |vm, t, _| lib(vm, 5, "sheetOf", &[t]));
            gs(
                vm,
                o,
                "disabled",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::bool(pg().d.attr(i, "-disabled").is_some()))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    if arg(x, 0).truthy() {
                        pg().d.set_attr(i, "-disabled", "");
                    } else {
                        pg().d.remove_attr(i, "-disabled");
                    }
                    pg().order_sheets();
                    OK
                },
            );
        }
        "HTMLImageElement" => {
            gs(
                vm,
                o,
                "src",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let p = pg();
                    let s = p.d.attr(i, "src").map_or(String::new(), |h| {
                        if h.is_empty() {
                            String::new()
                        } else {
                            Url::parse(h, Some(&p.base)).map_or(h.into(), |u| u.href())
                        }
                    });
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_attr(vm, i, "src", &s);
                    OK
                },
            );
            get(vm, o, "currentSrc", |vm, t, _| {
                let i = id!(vm, t);
                let s = pg().img_state(i).0;
                Ok(vm.str(&s))
            });
            get(vm, o, "complete", |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::bool(pg().img_state(i).1))
            });
            fn sz(i: Id) -> (f32, f32) {
                pg().d.ex(i).and_then(|x| x.image.as_ref()).map_or((0.0, 0.0), |i| i.size())
            }
            get(vm, o, "naturalWidth", |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::num(sz(i).0.round() as f64))
            });
            get(vm, o, "naturalHeight", |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::num(sz(i).1.round() as f64))
            });
            fn dim(p: &mut Page, i: Id, w: bool) -> f32 {
                if p.d.connected(i) {
                    if let Some(b) = p.layout().tree.of.get(&i).copied() {
                        let x = &p.tree.b[b as usize];
                        let s = &x.style;
                        return if w {
                            x.w - s.border(1) - s.border(3) - x.pad[1] - x.pad[3]
                        } else {
                            x.h - s.border(0) - s.border(2) - x.pad[0] - x.pad[2]
                        };
                    }
                }
                p.d.attr(i, if w { "width" } else { "height" }).and_then(|s| s.parse().ok()).unwrap_or(if w {
                    sz(i).0
                } else {
                    sz(i).1
                })
            }
            gs(
                vm,
                o,
                "width",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::num(dim(pg(), i, true).round() as f64))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let n = vm.to_i32(arg(x, 0))?;
                    set_attr(vm, i, "width", &n.to_string());
                    OK
                },
            );
            gs(
                vm,
                o,
                "height",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::num(dim(pg(), i, false).round() as f64))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let n = vm.to_i32(arg(x, 0))?;
                    set_attr(vm, i, "height", &n.to_string());
                    OK
                },
            );
            m(vm, o, "decode", 0, |vm, t, _| lib(vm, 4, "decodeImage", &[t]));
        }
        "HTMLInputElement" => {
            gs(
                vm,
                o,
                "type",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.attr(i, "type").unwrap_or("text").to_ascii_lowercase();
                    let ok = [
                        "hidden",
                        "text",
                        "search",
                        "tel",
                        "url",
                        "email",
                        "password",
                        "date",
                        "month",
                        "week",
                        "time",
                        "datetime-local",
                        "number",
                        "range",
                        "color",
                        "checkbox",
                        "radio",
                        "file",
                        "submit",
                        "image",
                        "reset",
                        "button",
                    ]
                    .contains(&&s[..]);
                    Ok(vm.str(if ok { &s } else { "text" }))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_attr(vm, i, "type", &s);
                    OK
                },
            );
            gs(
                vm,
                o,
                "checked",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::bool(pg().d.checked(i)))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    set_checked(&mut pg().d, i, arg(x, 0).truthy());
                    OK
                },
            );
            gs(
                vm,
                o,
                "indeterminate",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::bool(pg().d.ex(i).is_some_and(|x| x.indeterminate)))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let d = &mut pg().d;
                    d.extra(i).indeterminate = arg(x, 0).truthy();
                    d.style_version += 1;
                    d.version += 1;
                    OK
                },
            );
            gs(
                vm,
                o,
                "valueAsNumber",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = vm.str(&pg().d.value(i));
                    let ty = vm.str(pg().d.attr(i, "type").unwrap_or(""));
                    lib(vm, 4, "asNumber", &[s, ty])
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = vm.to_rust(arg(x, 0))?;
                    pg().d.extra(i).value = Some(if s == "NaN" { String::new() } else { s });
                    pg().d.version += 1;
                    OK
                },
            );
            get(vm, o, "valueAsDate", |vm, t, _| {
                let i = id!(vm, t);
                let s = vm.str(&pg().d.value(i));
                lib(vm, 4, "asDate", &[s])
            });
            m(vm, o, "stepUp", 0, |vm, t, x| lib(vm, 4, "step", &[t, arg(x, 0), Value::int(1)]));
            m(vm, o, "stepDown", 0, |vm, t, x| lib(vm, 4, "step", &[t, arg(x, 0), Value::int(-1)]));
            m(vm, o, "showPicker", 0, |_, _, _| OK);
            gs(
                vm,
                o,
                "files",
                |vm, t, _| {
                    let i = id!(vm, t);
                    if pg().d.attr(i, "type") != Some("file") {
                        return Ok(Value::NULL);
                    }
                    let k = vm.intern("\u{1}files");
                    if let Some(Prop::Data(v, _)) = vm.own_raw(t.as_obj(), k) {
                        return Ok(v);
                    }
                    let v = lib(vm, 1, "noFiles", &[])?;
                    vm.define(t.as_obj(), k, v, W);
                    Ok(v)
                },
                |vm, t, x| {
                    let k = vm.intern("\u{1}files");
                    vm.define(t.as_obj(), k, arg(x, 0), W);
                    OK
                },
            );
            link!(vm, o, "list", |d, i| d
                .attr(i, "list")
                .and_then(|l| d.descend(DOC).find(|k| d.tag(*k) == "datalist" && d.attr(*k, "id") == Some(l)))
                .unwrap_or(0));
        }
        "HTMLTextAreaElement" => {
            get(vm, o, "type", |vm, _, _| Ok(vm.str("textarea")));
            gs(
                vm,
                o,
                "defaultValue",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.text_of(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_text_content(vm, i, &s);
                    OK
                },
            );
            get(vm, o, "textLength", |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::int(pg().d.value(i).encode_utf16().count() as i32))
            });
        }
        "HTMLButtonElement" => gs(
            vm,
            o,
            "type",
            |vm, t, _| {
                let i = id!(vm, t);
                let s = pg().d.attr(i, "type").unwrap_or("").to_ascii_lowercase();
                Ok(vm.str(if matches!(&s[..], "button" | "reset") { &s } else { "submit" }))
            },
            |vm, t, x| {
                let i = id!(vm, t);
                let s = sarg(vm, x, 0)?;
                set_attr(vm, i, "type", &s);
                OK
            },
        ),
        "HTMLSelectElement" => {
            gs(
                vm,
                o,
                "value",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.value(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    let p = pg();
                    let k = p.d.options(i).into_iter().find(|k| p.d.value(*k) == s).unwrap_or(0);
                    select(p, i, k);
                    p.d.extra(i).started = true;
                    OK
                },
            );
            gs(
                vm,
                o,
                "selectedIndex",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let d = &pg().d;
                    let s = d.selected(i);
                    Ok(Value::int(d.options(i).iter().position(|k| *k == s).map_or(-1, |i| i as i32)))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let n = vm.to_num(arg(x, 0))?;
                    let p = pg();
                    let k = if n >= 0.0 { p.d.options(i).get(n as usize).copied().unwrap_or(0) } else { 0 };
                    select(p, i, k);
                    p.d.extra(i).started = true;
                    OK
                },
            );
            list!(vm, o, "options", Kind::Options);
            list!(vm, o, "selectedOptions", Kind::Selected);
            get(vm, o, "type", |vm, t, _| {
                let i = id!(vm, t);
                Ok(vm.str(if pg().d.attr(i, "multiple").is_some() { "select-multiple" } else { "select-one" }))
            });
            get(vm, o, "length", |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::int(pg().d.options(i).len() as i32))
            });
            m(vm, o, "item", 1, |vm, t, x| {
                let i = id!(vm, t);
                let n = vm.to_num(arg(x, 0))? as usize;
                let k = pg().d.options(i).get(n).copied().unwrap_or(0);
                Ok(wrap(vm, k))
            });
            m(vm, o, "namedItem", 1, |vm, t, x| {
                let i = id!(vm, t);
                let n = sarg(vm, x, 0)?;
                let d = &pg().d;
                let k = d
                    .options(i)
                    .into_iter()
                    .find(|k| d.attr(*k, "id") == Some(&n) || d.attr(*k, "name") == Some(&n))
                    .unwrap_or(0);
                Ok(wrap(vm, k))
            });
            m(vm, o, "add", 1, |vm, t, x| {
                let i = id!(vm, t);
                let k = node_arg(vm, x, 0)?;
                let b = if arg(x, 1).is_obj() {
                    node_arg(vm, x, 1)?
                } else if arg(x, 1).is_num() {
                    let n = vm.to_num(x[1])? as usize;
                    pg().d.options(i).get(n).copied().unwrap_or(0)
                } else {
                    0
                };
                let p = if b != 0 { pg().d.n(b).parent } else { i };
                insert(vm, p, k, b)?;
                OK
            });
            m(vm, o, "remove", 0, |vm, t, x| {
                let i = id!(vm, t);
                if x.is_empty() {
                    pg().d.detach(i);
                } else {
                    let n = vm.to_num(x[0])? as usize;
                    if let Some(k) = pg().d.options(i).get(n).copied() {
                        pg().d.detach(k);
                    }
                }
                after_dom(vm);
                OK
            });
        }
        "HTMLOptionElement" => {
            gs(
                vm,
                o,
                "value",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.value(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_attr(vm, i, "value", &s);
                    OK
                },
            );
            gs(
                vm,
                o,
                "text",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.text_of(i).split_ascii_whitespace().collect::<Vec<_>>().join(" ");
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_text_content(vm, i, &s);
                    OK
                },
            );
            gs(
                vm,
                o,
                "label",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = layout::option_text(&pg().d, i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_attr(vm, i, "label", &s);
                    OK
                },
            );
            fn sel(d: &Dom, i: Id) -> Id {
                let mut p = d.n(i).parent;
                while p != 0 && d.tag(p) != "select" {
                    p = d.n(p).parent;
                }
                p
            }
            gs(
                vm,
                o,
                "selected",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let d = &pg().d;
                    let s = sel(d, i);
                    Ok(Value::bool(if s != 0 && d.attr(s, "multiple").is_none() {
                        d.selected(s) == i
                    } else {
                        d.checked(i)
                    }))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let p = pg();
                    let s = sel(&p.d, i);
                    let on = arg(x, 0).truthy();
                    if on && s != 0 && p.d.attr(s, "multiple").is_none() {
                        select(p, s, i);
                    } else {
                        p.d.extra(i).checked = Some(on);
                        p.d.version += 1;
                        p.d.style_version += 1;
                    }
                    OK
                },
            );
            get(vm, o, "index", |vm, t, _| {
                let i = id!(vm, t);
                let d = &pg().d;
                let s = sel(d, i);
                Ok(Value::int(if s == 0 { 0 } else { d.options(s).iter().position(|k| *k == i).unwrap_or(0) as i32 }))
            });
            link!(vm, o, "form", form_of);
        }
        "HTMLFormElement" => {
            list!(vm, o, "elements", Kind::Elements);
            get(vm, o, "length", |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::int(controls(&pg().d, i).len() as i32))
            });
            m(vm, o, "submit", 0, |vm, t, _| {
                let i = id!(vm, t);
                if pg().d.connected(i) {
                    send_form(vm, i, 0)?;
                }
                OK
            });
            m(vm, o, "requestSubmit", 0, |vm, t, x| {
                let i = id!(vm, t);
                let b = if arg(x, 0).is_obj() { node_arg(vm, x, 0)? } else { 0 };
                submit(vm, i, b);
                OK
            });
            m(vm, o, "reset", 0, |vm, t, _| {
                let i = id!(vm, t);
                reset(vm, i);
                OK
            });
            m(vm, o, "checkValidity", 0, |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::bool(check(vm, i, false)))
            });
            m(vm, o, "reportValidity", 0, |vm, t, _| {
                let i = id!(vm, t);
                Ok(Value::bool(check(vm, i, true)))
            });
        }
        "HTMLFieldSetElement" => {
            list!(vm, o, "elements", Kind::Elements);
            get(vm, o, "type", |vm, _, _| Ok(vm.str("fieldset")));
        }
        "HTMLOutputElement" => gs(
            vm,
            o,
            "value",
            |vm, t, _| {
                let i = id!(vm, t);
                let s = pg().d.text_of(i);
                Ok(vm.str(&s))
            },
            |vm, t, x| {
                let i = id!(vm, t);
                let s = sarg(vm, x, 0)?;
                set_text_content(vm, i, &s);
                OK
            },
        ),
        "HTMLLabelElement" => {
            link!(vm, o, "control", label_target);
            link!(vm, o, "form", |d, i| {
                let c = label_target(d, i);
                if c != 0 {
                    form_of(d, c)
                } else {
                    0
                }
            });
        }
        "HTMLDataListElement" => list!(vm, o, "options", Kind::Options),
        "HTMLMapElement" => list!(vm, o, "areas", Kind::Areas),
        "HTMLProgressElement" => {
            gs(
                vm,
                o,
                "value",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let d = &pg().d;
                    let mx = d.attr(i, "max").and_then(|s| s.parse::<f64>().ok()).unwrap_or(1.0);
                    Ok(Value::num(d.attr(i, "value").and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0).clamp(0.0, mx)))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = vm.to_rust(arg(x, 0))?;
                    set_attr(vm, i, "value", &s);
                    OK
                },
            );
            get(vm, o, "position", |vm, t, _| {
                let i = id!(vm, t);
                let d = &pg().d;
                let g = |n: &str| d.attr(i, n).and_then(|s| s.parse::<f64>().ok());
                Ok(Value::num(g("value").map_or(-1.0, |v| v / g("max").unwrap_or(1.0))))
            });
        }
        "HTMLScriptElement" => {
            gs(
                vm,
                o,
                "text",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.text_of(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    set_text_content(vm, i, &s);
                    OK
                },
            );
            gs(
                vm,
                o,
                "async",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let d = &pg().d;
                    Ok(Value::bool(
                        d.attr(i, "async").is_some() || !d.ex(i).is_some_and(|x| x.flag) && d.attr(i, "src").is_none(),
                    ))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let on = arg(x, 0).truthy();
                    pg().d.extra(i).flag = !on;
                    if on {
                        set_attr(vm, i, "async", "");
                    } else {
                        remove_attr(vm, i, "async");
                    }
                    OK
                },
            );
            let c = vm.get(o, js::string::a::constructor).unwrap();
            m(vm, c.as_obj(), "supports", 1, |vm, _, x| {
                let s = sarg(vm, x, 0)?;
                Ok(Value::bool(matches!(&s[..], "classic" | "module" | "importmap")))
            });
        }
        "HTMLTemplateElement" => link!(vm, o, "content", |d, i| d.ex(i).map_or(0, |x| x.content)),
        "HTMLTitleElement" => gs(
            vm,
            o,
            "text",
            |vm, t, _| {
                let i = id!(vm, t);
                let s = pg().d.text_of(i);
                Ok(vm.str(&s))
            },
            |vm, t, x| {
                let i = id!(vm, t);
                let s = sarg(vm, x, 0)?;
                set_text_content(vm, i, &s);
                OK
            },
        ),
        "HTMLSlotElement" => {
            fn asg(d: &Dom, i: Id, flat: bool, el: bool) -> Vec<Id> {
                let mut v = crate::style::assigned(d, i);
                if v.is_empty() && flat {
                    v = d.kids(i).collect();
                }
                if el {
                    v.retain(|k| d.elem(*k).is_some());
                }
                v
            }
            m(vm, o, "assignedNodes", 0, |vm, t, x| {
                let i = id!(vm, t);
                let f = opt(vm, arg(x, 0), "flatten")?.truthy();
                let v = asg(&pg().d, i, f, false);
                let v = wraps(vm, &v);
                Ok(Value::obj(vm.new_array(v)))
            });
            m(vm, o, "assignedElements", 0, |vm, t, x| {
                let i = id!(vm, t);
                let f = opt(vm, arg(x, 0), "flatten")?.truthy();
                let v = asg(&pg().d, i, f, true);
                let v = wraps(vm, &v);
                Ok(Value::obj(vm.new_array(v)))
            });
        }
        "HTMLDialogElement" => {
            m(vm, o, "show", 0, |vm, t, _| {
                let i = id!(vm, t);
                set_attr(vm, i, "open", "");
                OK
            });
            m(vm, o, "showModal", 0, |vm, t, _| {
                let i = id!(vm, t);
                let p = pg();
                if p.d.attr(i, "open").is_some() && p.d.attr(i, "-modal").is_none() || !p.d.connected(i) {
                    return dom_err(
                        vm,
                        "InvalidStateError",
                        "The element already has an 'open' attribute, or is not in a document.",
                    );
                }
                p.d.set_attr(i, "open", "");
                p.d.set_attr(i, "-modal", "");
                after_dom(vm);
                let f =
                    p.d.descend(i)
                        .find(|k| p.d.attr(*k, "autofocus").is_some())
                        .or_else(|| p.d.descend(i).find(|k| p.focusable(*k)))
                        .unwrap_or(0);
                if f != 0 {
                    focus(vm, f, false);
                }
                OK
            });
            m(vm, o, "close", 0, |vm, t, x| {
                let i = id!(vm, t);
                let v = if arg(x, 0).is_undef() { None } else { Some(sarg(vm, x, 0)?) };
                close_dialog(vm, i, v);
                OK
            });
            gs(
                vm,
                o,
                "returnValue",
                |vm, t, _| {
                    let i = id!(vm, t);
                    let s = pg().d.ex(i).map_or(String::new(), |x| x.result.clone());
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let s = sarg(vm, x, 0)?;
                    pg().d.extra(i).result = s;
                    OK
                },
            );
        }
        "HTMLTableElement" => {
            list!(vm, o, "rows", Kind::Rows);
            list!(vm, o, "tBodies", Kind::Bodies);
            link!(vm, o, "tHead", |d, i| d.kid_elems(i).find(|k| d.tag(*k) == "thead").unwrap_or(0));
            link!(vm, o, "tFoot", |d, i| d.kid_elems(i).find(|k| d.tag(*k) == "tfoot").unwrap_or(0));
            link!(vm, o, "caption", |d, i| d.kid_elems(i).find(|k| d.tag(*k) == "caption").unwrap_or(0));
            for n in ["createTHead", "createTFoot", "createTBody", "createCaption"] {
                let f: NativeFn = match n {
                    "createTHead" => |vm, t, _| part(vm, t, "thead"),
                    "createTFoot" => |vm, t, _| part(vm, t, "tfoot"),
                    "createTBody" => |vm, t, _| part(vm, t, "tbody"),
                    _ => |vm, t, _| part(vm, t, "caption"),
                };
                m(vm, o, n, 0, f);
            }
            fn part(vm: &mut Vm, t: Value, tag: &str) -> Res {
                let i = id!(vm, t);
                let d = &mut pg().d;
                if tag != "tbody" {
                    if let Some(k) = d.kid_elems(i).find(|k| d.tag(*k) == tag) {
                        return Ok(wrap(vm, k));
                    }
                }
                let k = d.create(tag);
                let b = match tag {
                    "caption" => d.n(i).first,
                    "thead" => d.kid_elems(i).find(|k| !matches!(d.tag(*k), "caption" | "colgroup")).unwrap_or(0),
                    _ => 0,
                };
                d.insert(i, k, b);
                Ok(wrap(vm, k))
            }
            m(vm, o, "insertRow", 0, |vm, t, x| {
                let i = id!(vm, t);
                let n = if x.is_empty() { -1 } else { vm.to_i32(x[0])? };
                let d = &mut pg().d;
                let rows: Vec<Id> = d.descend(i).filter(|k| d.tag(*k) == "tr").collect();
                let r = d.create("tr");
                if n >= 0 && (n as usize) < rows.len() {
                    let q = rows[n as usize];
                    let p = d.n(q).parent;
                    d.insert(p, r, q);
                } else {
                    let p = match rows.last() {
                        Some(q) => d.n(*q).parent,
                        None => {
                            let b = d.create("tbody");
                            d.append(i, b);
                            b
                        }
                    };
                    d.append(p, r);
                }
                Ok(wrap(vm, r))
            });
            m(vm, o, "deleteRow", 1, |vm, t, x| {
                let i = id!(vm, t);
                let n = vm.to_i32(arg(x, 0))?;
                let d = &mut pg().d;
                let rows: Vec<Id> = d.descend(i).filter(|k| d.tag(*k) == "tr").collect();
                let n = if n < 0 { rows.len() as i32 - 1 } else { n };
                if let Some(r) = rows.get(n as usize) {
                    d.detach(*r);
                }
                OK
            });
        }
        "HTMLTableSectionElement" => {
            list!(vm, o, "rows", Kind::Rows);
            m(vm, o, "insertRow", 0, |vm, t, x| {
                let i = id!(vm, t);
                let n = if x.is_empty() { -1 } else { vm.to_i32(x[0])? };
                let d = &mut pg().d;
                let r = d.create("tr");
                let b = if n < 0 { 0 } else { d.kid_elems(i).nth(n as usize).unwrap_or(0) };
                d.insert(i, r, b);
                Ok(wrap(vm, r))
            });
            m(vm, o, "deleteRow", 1, |vm, t, x| {
                let i = id!(vm, t);
                let n = vm.to_i32(arg(x, 0))?;
                let d = &mut pg().d;
                let v: Vec<Id> = d.kid_elems(i).collect();
                let n = if n < 0 { v.len() as i32 - 1 } else { n };
                if let Some(r) = v.get(n as usize) {
                    d.detach(*r);
                }
                OK
            });
        }
        "HTMLTableRowElement" => {
            list!(vm, o, "cells", Kind::Cells);
            get(vm, o, "rowIndex", |vm, t, _| {
                let i = id!(vm, t);
                let d = &pg().d;
                let mut p = d.n(i).parent;
                while p != 0 && d.tag(p) != "table" {
                    p = d.n(p).parent;
                }
                Ok(Value::int(if p == 0 {
                    -1
                } else {
                    d.descend(p).filter(|k| d.tag(*k) == "tr").position(|k| k == i).map_or(-1, |x| x as i32)
                }))
            });
            get(vm, o, "sectionRowIndex", |vm, t, _| {
                let i = id!(vm, t);
                let d = &pg().d;
                Ok(Value::int(d.kid_elems(d.n(i).parent).position(|k| k == i).map_or(-1, |x| x as i32)))
            });
            m(vm, o, "insertCell", 0, |vm, t, x| {
                let i = id!(vm, t);
                let n = if x.is_empty() { -1 } else { vm.to_i32(x[0])? };
                let d = &mut pg().d;
                let r = d.create("td");
                let b = if n < 0 { 0 } else { d.kid_elems(i).nth(n as usize).unwrap_or(0) };
                d.insert(i, r, b);
                Ok(wrap(vm, r))
            });
            m(vm, o, "deleteCell", 1, |vm, t, x| {
                let i = id!(vm, t);
                let n = vm.to_i32(arg(x, 0))?;
                let d = &mut pg().d;
                let v: Vec<Id> = d.kid_elems(i).collect();
                let n = if n < 0 { v.len() as i32 - 1 } else { n };
                if let Some(r) = v.get(n as usize) {
                    d.detach(*r);
                }
                OK
            });
        }
        "HTMLTableCellElement" => get(vm, o, "cellIndex", |vm, t, _| {
            let i = id!(vm, t);
            let d = &pg().d;
            let p = d.n(i).parent;
            Ok(Value::int(if p == 0 { -1 } else { d.kid_elems(p).position(|k| k == i).map_or(-1, |x| x as i32) }))
        }),
        "HTMLIFrameElement" => {
            get(vm, o, "contentWindow", |vm, t, _| lib(vm, 6, "frameWindow", &[t]));
            get(vm, o, "contentDocument", |_, _, _| Ok(Value::NULL));
        }
        "HTMLCanvasElement" => {
            gs(
                vm,
                o,
                "width",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::int(canvas_size(&pg().d, i).0))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let n = vm.to_i32(arg(x, 0))?;
                    pg().d.set_attr(i, "width", &n.to_string());
                    canvas_resized(pg(), i);
                    OK
                },
            );
            gs(
                vm,
                o,
                "height",
                |vm, t, _| {
                    let i = id!(vm, t);
                    Ok(Value::int(canvas_size(&pg().d, i).1))
                },
                |vm, t, x| {
                    let i = id!(vm, t);
                    let n = vm.to_i32(arg(x, 0))?;
                    pg().d.set_attr(i, "height", &n.to_string());
                    canvas_resized(pg(), i);
                    OK
                },
            );
            m(vm, o, "getContext", 1, |vm, t, x| {
                let i = id!(vm, t);
                let k = sarg(vm, x, 0)?;
                if matches!(&k[..], "webgl" | "experimental-webgl" | "webgl2") {
                    return crate::gl::api::context(vm, i, t, &k, arg(x, 1));
                }
                if k != "2d" || pg().d.ex(i).is_some_and(|x| x.gl.is_some()) {
                    return Ok(Value::NULL);
                }
                let p = pg();
                if p.d.ex(i).is_none_or(|x| x.canvas.is_none()) {
                    let (w, h) = canvas_size(&p.d, i);
                    p.d.extra(i).canvas = Some(Box::new(crate::canvas::Canvas::new(w, h)));
                }
                Ok(once(vm, t.as_obj(), "\u{1}ctx", |vm| {
                    let p = proto(vm, "CanvasRenderingContext2D");
                    let c = host(vm, p, T_CTX, i as u64, None, None);
                    put(vm, c, "canvas", t);
                    c
                }))
            });
            m(vm, o, "toDataURL", 0, |vm, t, _| {
                let i = id!(vm, t);
                let b = crate::canvas::png(&pg().d, i);
                let s = format!("data:image/png;base64,{}", js::builtins::typed::base64(&b, false, true));
                Ok(vm.str(&s))
            });
            m(vm, o, "toBlob", 1, |vm, t, x| {
                let i = id!(vm, t);
                let b = crate::canvas::png(&pg().d, i);
                let b = js::builtins::typed::new_buffer(vm, b);
                lib(vm, 1, "canvasBlob", &[Value::obj(b), arg(x, 0)])
            });
            m(vm, o, "transferControlToOffscreen", 0, |_, t, _| Ok(t));
            m(vm, o, "captureStream", 0, |_, _, _| Ok(Value::NULL));
        }
        "HTMLMediaElement" => crate::player::setup(vm, o),
        "HTMLVideoElement" => {
            get(vm, o, "videoWidth", |vm, t, _| Ok(Value::int(crate::player::size(id!(vm, t), false))));
            get(vm, o, "videoHeight", |vm, t, _| Ok(Value::int(crate::player::size(id!(vm, t), true))));
        }
        _ => {}
    }
}
fn html_element(vm: &mut Vm, o: Obj) {
    m(vm, o, "click", 0, |vm, t, _| {
        let i = id!(vm, t);
        if !pg().d.disabled(i) {
            click(vm, i);
        }
        OK
    });
    gs(
        vm,
        o,
        "innerText",
        |vm, t, _| {
            let i = id!(vm, t);
            let s = crate::node::inner_text(pg().layout(), i);
            Ok(vm.str(&s))
        },
        |vm, t, x| {
            let i = id!(vm, t);
            let s = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
            if !s.contains('\n') {
                set_text_content(vm, i, &s);
                return OK;
            }
            let d = &mut pg().d;
            while d.n(i).first != 0 {
                let k = d.n(i).first;
                d.detach(k);
            }
            for (k, l) in s.split('\n').enumerate() {
                if k > 0 {
                    let b = d.create("br");
                    d.append(i, b);
                }
                if !l.is_empty() {
                    let t = d.text(l);
                    d.append(i, t);
                }
            }
            after_dom(vm);
            OK
        },
    );
    get(vm, o, "outerText", |vm, t, _| {
        let i = id!(vm, t);
        let s = crate::node::inner_text(pg().layout(), i);
        Ok(vm.str(&s))
    });
    fn parent(p: &Page, i: Id) -> Id {
        let Some(b) = p.tree.of.get(&i) else { return 0 };
        if i == p.d.body() || p.tree.b[*b as usize].style.k(P::Position) == K::Fixed {
            return 0;
        }
        let mut q = p.d.n(i).parent;
        while q != 0 && q != DOC {
            if q == p.d.body() {
                return q;
            }
            if let Some(s) = p.d.elem(q).and_then(|e| e.style.as_ref()) {
                if s.positioned() || s.transformed() || matches!(p.d.tag(q), "td" | "th" | "table") {
                    return q;
                }
            }
            q = p.d.n(q).parent;
            if q != 0 && matches!(p.d.n(q).data, Data::Fragment(_)) {
                q = p.d.host_of(q);
            }
        }
        0
    }
    fn off(p: &Page, i: Id) -> (f32, f32) {
        let Some(b) = p.tree.of.get(&i) else { return (0.0, 0.0) };
        let o = layout::origin(&p.tree.b, *b);
        let q = parent(p, i);
        if q == 0 || q == p.d.body() && !p.d.elem(q).and_then(|e| e.style.as_ref()).is_some_and(|s| s.positioned()) {
            return o;
        }
        match p.tree.of.get(&q) {
            Some(b) => {
                let z = layout::origin(&p.tree.b, *b);
                let s = &p.tree.b[*b as usize].style;
                (o.0 - z.0 - s.border(3), o.1 - z.1 - s.border(0))
            }
            None => o,
        }
    }
    get(vm, o, "offsetParent", |vm, t, _| {
        let i = id!(vm, t);
        let r = parent(pg().layout(), i);
        Ok(wrap(vm, r))
    });
    num!(vm, o, "offsetTop", |p, i| off(p, i).1);
    num!(vm, o, "offsetLeft", |p, i| off(p, i).0);
    num!(vm, o, "offsetWidth", |p, i| p.tree.of.get(&i).map_or(0.0, |b| p.tree.b[*b as usize].w));
    num!(vm, o, "offsetHeight", |p, i| p.tree.of.get(&i).map_or(0.0, |b| p.tree.b[*b as usize].h));
    gs(
        vm,
        o,
        "contentEditable",
        |vm, t, _| {
            let i = id!(vm, t);
            Ok(vm.str(match pg().d.attr(i, "contenteditable") {
                Some("false") => "false",
                Some("plaintext-only") => "plaintext-only",
                Some(_) => "true",
                None => "inherit",
            }))
        },
        |vm, t, x| {
            let i = id!(vm, t);
            let s = sarg(vm, x, 0)?;
            if s == "inherit" {
                remove_attr(vm, i, "contenteditable");
            } else {
                set_attr(vm, i, "contenteditable", &s);
            }
            OK
        },
    );
    get(vm, o, "isContentEditable", |vm, t, _| {
        let mut i = id!(vm, t);
        let d = &pg().d;
        while i != 0 {
            if let Some(v) = d.attr(i, "contenteditable") {
                return Ok(Value::bool(v != "false"));
            }
            i = d.n(i).parent;
        }
        Ok(Value::FALSE)
    });
    gs(
        vm,
        o,
        "draggable",
        |vm, t, _| {
            let i = id!(vm, t);
            let d = &pg().d;
            Ok(Value::bool(match d.attr(i, "draggable") {
                Some(v) => v == "true",
                None => d.tag(i) == "img" || d.tag(i) == "a" && d.attr(i, "href").is_some(),
            }))
        },
        |vm, t, x| {
            let i = id!(vm, t);
            set_attr(vm, i, "draggable", if arg(x, 0).truthy() { "true" } else { "false" });
            OK
        },
    );
    gs(
        vm,
        o,
        "spellcheck",
        |vm, t, _| {
            let i = id!(vm, t);
            Ok(Value::bool(pg().d.attr(i, "spellcheck") != Some("false")))
        },
        |vm, t, x| {
            let i = id!(vm, t);
            set_attr(vm, i, "spellcheck", if arg(x, 0).truthy() { "true" } else { "false" });
            OK
        },
    );
    m(vm, o, "showPopover", 0, |vm, t, _| {
        let i = id!(vm, t);
        if pg().d.attr(i, "-popover").is_none() {
            popover(vm, i, true);
        }
        OK
    });
    m(vm, o, "hidePopover", 0, |vm, t, _| {
        let i = id!(vm, t);
        if pg().d.attr(i, "-popover").is_some() {
            popover(vm, i, false);
        }
        OK
    });
    m(vm, o, "togglePopover", 0, |vm, t, _| {
        let i = id!(vm, t);
        let open = pg().d.attr(i, "-popover").is_some();
        popover(vm, i, !open);
        Ok(Value::bool(!open))
    });
    m(vm, o, "attachInternals", 0, |vm, t, _| lib(vm, 4, "internals", &[t]));
}
/// Helpers for the JavaScript parts that concern elements.
pub fn helpers(vm: &mut Vm, o: Obj) {
    m(vm, o, "entries", 2, |vm, _, x| {
        let f = node_arg(vm, x, 0)?;
        let b = if arg(x, 1).is_obj() { node_arg(vm, x, 1)? } else { 0 };
        let v = entries(&pg().d, f, b);
        let mut a = vec![];
        for (k, v) in v {
            let (k, v) = (vm.str(&k), vm.str(&v));
            a.push(Value::obj(vm.new_array(vec![k, v])));
        }
        Ok(Value::obj(vm.new_array(a)))
    });
    m(vm, o, "valid", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        Ok(Value::bool(valid(&pg().d, i)))
    });
    m(vm, o, "attrs", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let v: Vec<(&str, String)> = pg().d.elem(i).map_or(vec![], |e| {
            e.attrs.iter().filter(|a| !a.0.s().starts_with('-')).map(|a| (a.0.s(), a.1.to_string())).collect()
        });
        let mut a = vec![];
        for (k, v) in v {
            let (k, v) = (vm.str(k), vm.str(&v));
            a.push(Value::obj(vm.new_array(vec![k, v])));
        }
        Ok(Value::obj(vm.new_array(a)))
    });
    // The user's or script's text selection: anchor and focus positions.
    m(vm, o, "sel", 0, |vm, _, _| {
        let p = pg();
        fn conv(d: &Dom, i: Id, n: usize) -> i32 {
            if let Data::Text(t) = &d.n(i).data {
                to_units(t, n)
            } else {
                n as i32
            }
        }
        let Some((a, b)) = p.sel else { return Ok(Value::NULL) };
        if p.d.root(a.0) != DOC || p.d.root(b.0) != DOC {
            return Ok(Value::NULL);
        }
        let (n, k) = (wrap(vm, a.0), wrap(vm, b.0));
        let v = vec![n, Value::int(conv(&p.d, a.0, a.1)), k, Value::int(conv(&p.d, b.0, b.1))];
        Ok(Value::obj(vm.new_array(v)))
    });
    m(vm, o, "setSel", 4, |vm, _, x| {
        let p = pg();
        p.repaint = true;
        if !arg(x, 0).is_obj() {
            p.sel = None;
            return OK;
        }
        let (a, b) = (node_arg(vm, x, 0)?, node_arg(vm, x, 2)?);
        let (i, j) = (vm.to_num(x[1])? as usize, vm.to_num(x[3])? as usize);
        let f = |i: Id, n: usize| (i, if let Data::Text(t) = &p.d.n(i).data { to_bytes(t, n) } else { n });
        p.sel = Some((f(a, i), f(b, j)));
        OK
    });
    m(vm, o, "doc", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let d = crate::node::doc_of(&pg().d, i);
        Ok(wrap(vm, d))
    });
    m(vm, o, "order", 2, |vm, _, x| {
        let (a, b) = (node_arg(vm, x, 0)?, node_arg(vm, x, 1)?);
        Ok(Value::bool(crate::node::order(&pg().d, a, b)))
    });
}
