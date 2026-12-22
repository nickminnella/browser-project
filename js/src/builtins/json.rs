use super::*;
use crate::gc::RVec;

struct Pj<'a> {
    v: View<'a>,
    i: usize,
    depth: usize,
    /// What was parsed, kept for a reviver.
    log: Option<Log>,
}
#[derive(Default)]
struct Log {
    vals: RVec,
    /// Nodes whose parent is not finished yet.
    open: Vec<Node>,
}
/// A parsed value with the source text of a primitive.
struct Node {
    val: usize,
    text: (usize, usize),
    /// Its name in the object around it.
    key: PropKey,
    kids: Vec<Node>,
}
impl Pj<'_> {
    fn ws(&mut self) {
        while self.i < self.v.len() && matches!(self.v.at(self.i), 32 | 9 | 10 | 13) {
            self.i += 1;
        }
    }
    fn err<T>(&self, vm: &mut Vm) -> Res<T> {
        let m = if self.i >= self.v.len() {
            "Unexpected end of JSON input".to_string()
        } else {
            format!(
                "Unexpected token '{}', \"{}\" is not valid JSON",
                self.v.slice(self.i, self.v.cp(self.i).1 + self.i).to_rust(),
                self.v.slice(0, self.v.len().min(30)).to_rust()
            )
        };
        Err(vm.new_error(P::SyntaxError, &m))
    }
    fn word(&mut self, vm: &mut Vm, w: &str, v: Value) -> Res {
        for c in w.bytes() {
            if self.i >= self.v.len() || self.v.at(self.i) != c as u16 {
                return self.err(vm);
            }
            self.i += 1;
        }
        Ok(v)
    }
    fn string(&mut self, vm: &mut Vm) -> Res<Str> {
        self.i += 1;
        let s = self.i;
        while self.i < self.v.len() {
            let c = self.v.at(self.i);
            if c == 34 || c == 92 || c < 32 {
                break;
            }
            self.i += 1;
        }
        if self.i < self.v.len() && self.v.at(self.i) == 34 {
            let r = self.v.slice(s, self.i);
            self.i += 1;
            if r.len() < 32 {
                if let Some(k) = vm.atoms.lookup(r) {
                    return Ok(vm.atom_str(k));
                }
            }
            return Ok(vm.str_view(r).as_str());
        }
        let mut o: Vec<u16> = self.v.slice(s, self.i).iter().collect();
        loop {
            if self.i >= self.v.len() {
                return self.err(vm);
            }
            let c = self.v.at(self.i);
            if c < 32 {
                return self.err(vm);
            }
            self.i += 1;
            if c == 34 {
                return Ok(vm.str16(o).as_str());
            }
            if c != 92 {
                o.push(c);
                continue;
            }
            if self.i >= self.v.len() {
                return self.err(vm);
            }
            let e = self.v.at(self.i);
            o.push(match e {
                34 | 92 | 47 => e,
                98 => 8,
                102 => 12,
                110 => 10,
                114 => 13,
                116 => 9,
                117 => {
                    let mut n = 0;
                    for _ in 0..4 {
                        self.i += 1;
                        let Some(d) = (if self.i < self.v.len() {
                            char::from_u32(self.v.at(self.i) as u32).and_then(|c| c.to_digit(16))
                        } else {
                            None
                        }) else {
                            return self.err(vm);
                        };
                        n = n * 16 + d as u16;
                    }
                    n
                }
                _ => return self.err(vm),
            });
            self.i += 1;
        }
    }
    fn value(&mut self, vm: &mut Vm) -> Res {
        self.ws();
        let (at, open) = (self.i, self.log.as_ref().map_or(0, |l| l.open.len()));
        let v = self.item(vm)?;
        if let Some(l) = &mut self.log {
            let kids = l.open.split_off(open);
            l.open.push(Node { val: l.vals.len(), text: (at, self.i), key: PropKey::NONE, kids });
            l.vals.push(v);
        }
        Ok(v)
    }
    fn item(&mut self, vm: &mut Vm) -> Res {
        if self.i >= self.v.len() {
            return self.err(vm);
        }
        match self.v.at(self.i) {
            123 => {
                if self.depth > 5000 {
                    return vm.range_err("Maximum call stack size exceeded");
                }
                self.depth += 1;
                self.i += 1;
                let o = vm.new_object();
                self.ws();
                if self.i < self.v.len() && self.v.at(self.i) == 125 {
                    self.i += 1;
                    self.depth -= 1;
                    return Ok(Value::obj(o));
                }
                loop {
                    self.ws();
                    if self.i >= self.v.len() || self.v.at(self.i) != 34 {
                        return self.err(vm);
                    }
                    let s = self.string(vm)?;
                    let k = vm.key_of_str(s);
                    self.ws();
                    if self.i >= self.v.len() || self.v.at(self.i) != 58 {
                        return self.err(vm);
                    }
                    self.i += 1;
                    let v = self.value(vm)?;
                    if let Some(l) = &mut self.log {
                        l.open.last_mut().unwrap().key = k;
                    }
                    vm.define(o, k, v, WEC);
                    self.ws();
                    if self.i >= self.v.len() {
                        return self.err(vm);
                    }
                    match self.v.at(self.i) {
                        44 => self.i += 1,
                        125 => {
                            self.i += 1;
                            self.depth -= 1;
                            return Ok(Value::obj(o));
                        }
                        _ => return self.err(vm),
                    }
                }
            }
            91 => {
                if self.depth > 5000 {
                    return vm.range_err("Maximum call stack size exceeded");
                }
                self.depth += 1;
                self.i += 1;
                let mut l = vec![];
                self.ws();
                if self.i < self.v.len() && self.v.at(self.i) == 93 {
                    self.i += 1;
                    self.depth -= 1;
                    return Ok(Value::obj(vm.new_array(l)));
                }
                loop {
                    l.push(self.value(vm)?);
                    self.ws();
                    if self.i >= self.v.len() {
                        return self.err(vm);
                    }
                    match self.v.at(self.i) {
                        44 => self.i += 1,
                        93 => {
                            self.i += 1;
                            self.depth -= 1;
                            return Ok(Value::obj(vm.new_array(l)));
                        }
                        _ => return self.err(vm),
                    }
                }
            }
            34 => Ok(Value::str(self.string(vm)?)),
            116 => self.word(vm, "true", Value::TRUE),
            102 => self.word(vm, "false", Value::FALSE),
            110 => self.word(vm, "null", Value::NULL),
            45 | 48..=57 => {
                let s = self.i;
                let at = |p: &Self| if p.i < p.v.len() { p.v.at(p.i) } else { 0 };
                if at(self) == 45 {
                    self.i += 1;
                }
                if at(self) == 48 {
                    self.i += 1;
                } else if (49..58).contains(&at(self)) {
                    while (48..58).contains(&at(self)) {
                        self.i += 1;
                    }
                } else {
                    return self.err(vm);
                }
                let mut int = true;
                if at(self) == 46 {
                    int = false;
                    self.i += 1;
                    if !(48..58).contains(&at(self)) {
                        return self.err(vm);
                    }
                    while (48..58).contains(&at(self)) {
                        self.i += 1;
                    }
                }
                if matches!(at(self), 69 | 101) {
                    int = false;
                    self.i += 1;
                    if matches!(at(self), 43 | 45) {
                        self.i += 1;
                    }
                    if !(48..58).contains(&at(self)) {
                        return self.err(vm);
                    }
                    while (48..58).contains(&at(self)) {
                        self.i += 1;
                    }
                }
                let t = self.v.slice(s, self.i);
                if int && t.len() < 10 && t.at(0) != 45 {
                    return Ok(Value::int(t.iter().fold(0, |a, c| a * 10 + (c as i32 - 48))));
                }
                Ok(Value::num(t.to_rust().parse().unwrap_or(f64::NAN)))
            }
            _ => self.err(vm),
        }
    }
}
pub fn parse(vm: &mut Vm, s: Str) -> Res {
    Ok(parse_with(vm, s, false)?.0)
}
fn parse_with(vm: &mut Vm, s: Str, log: bool) -> Res<(Value, Option<Log>)> {
    let mut p = Pj { v: s.view(), i: 0, depth: 0, log: log.then(Log::default) };
    let v = p.value(vm)?;
    p.ws();
    if p.i < p.v.len() {
        return p.err(vm);
    }
    Ok((v, p.log))
}
/// InternalizeJSONProperty. `n` describes the value as long as it is unmodified.
fn revive(vm: &mut Vm, h: Obj, k: PropKey, f: Value, s: Str, l: &Log, n: Option<&Node>) -> Res {
    vm.check_native_stack()?;
    let v = vm.get(h, k)?;
    let n = n.filter(|n| Vm::same_value(l.vals[n.val], v));
    if let Some(o) = v.to_obj() {
        let array = vm.is_array(v)?;
        let keys = if array {
            let n = vm.length_of(o)?;
            (0..n as u32).map(|i| vm.idx_key(i as f64)).collect()
        } else {
            vm.enum_keys(o)?
        };
        for (i, k) in keys.into_iter().enumerate() {
            let kid = n.and_then(|n| {
                if array {
                    n.kids.get(i)
                } else {
                    // The last one if the text repeats the key.
                    n.kids.iter().rev().find(|c| c.key == k)
                }
            });
            let n = revive(vm, o, k, f, s, l, kid)?;
            if n.is_undef() {
                vm.delete(o, k)?;
            } else {
                vm.create_data(o, k, n)?;
            }
        }
    }
    let kv = vm.key_value(k);
    let kv = Value::str(vm.to_str(kv)?);
    let ctx = vm.new_object();
    if let Some(n) = n.filter(|_| !v.is_obj()) {
        let t = vm.str_view(s.view().slice(n.text.0, n.text.1));
        vm.add_prop(ctx, a::source, t, WEC);
    }
    vm.call(f, Value::obj(h), &[kv, v, Value::obj(ctx)])
}
fn quote(o: &mut Vec<u16>, v: View) {
    o.push(34);
    let n = v.len();
    for i in 0..n {
        let c = v.at(i);
        match c {
            34 | 92 => {
                o.push(92);
                o.push(c);
            }
            8 => o.extend([92, 98]),
            9 => o.extend([92, 116]),
            10 => o.extend([92, 110]),
            12 => o.extend([92, 102]),
            13 => o.extend([92, 114]),
            0..=31 => o.extend(format!("\\u{c:04x}").encode_utf16()),
            0xD800..=0xDFFF => {
                let ok = if c < 0xDC00 {
                    i + 1 < n && v.at(i + 1) & 0xFC00 == 0xDC00
                } else {
                    i > 0 && v.at(i - 1) & 0xFC00 == 0xD800
                };
                if ok {
                    o.push(c);
                } else {
                    o.extend(format!("\\u{c:04x}").encode_utf16());
                }
            }
            _ => o.push(c),
        }
    }
    o.push(34);
}
struct Sj {
    out: Vec<u16>,
    gap: Vec<u16>,
    ind: Vec<u16>,
    f: Value,
    allow: Option<Vec<PropKey>>,
    stack: RVec,
}
impl Sj {
    fn s(&mut self, t: &str) {
        self.out.extend(t.bytes().map(|b| b as u16));
    }
    fn nl(&mut self) {
        if !self.gap.is_empty() {
            self.out.push(10);
            self.out.extend_from_slice(&self.ind);
        }
    }
    /// Returns false when the value is not serialisable.
    fn prop(&mut self, vm: &mut Vm, h: Value, k: PropKey, mut v: Value) -> Res<bool> {
        if v.is_obj() || v.is_big() {
            let t = vm.get_v(v, a::to_json)?;
            if vm.is_callable(t) {
                let kv = vm.key_value(k);
                let kv = Value::str(vm.to_str(kv)?);
                v = vm.call(t, v, &[kv])?;
            }
        }
        if self.f.is_obj() {
            let kv = vm.key_value(k);
            let kv = Value::str(vm.to_str(kv)?);
            let h = if h.is_undef() {
                let w = vm.new_object();
                vm.define(w, a::empty, v, WEC);
                Value::obj(w)
            } else {
                h
            };
            v = vm.call(self.f, h, &[kv, v])?;
        }
        if let Some(o) = v.to_obj() {
            match o.class {
                Class::Number => v = Value::num(vm.to_num(v)?),
                Class::String => v = Value::str(vm.to_str(v)?),
                Class::Boolean | Class::BigInt => v = o.prim(),
                Class::RawJson => {
                    let k = vm.intern("rawJSON");
                    let t = vm.get(o, k)?;
                    self.out.extend(t.as_str().view().iter());
                    return Ok(true);
                }
                _ => {}
            }
        }
        if v.is_int() {
            let n = v.as_int();
            if (0..10).contains(&n) {
                self.out.push(48 + n as u16);
            } else {
                self.s(&n.to_string());
            }
            return Ok(true);
        }
        if v.is_double() {
            let d = v.as_double();
            if d.is_finite() {
                self.s(&num_to_string(d));
            } else {
                self.s("null");
            }
            return Ok(true);
        }
        if v.is_str() {
            quote(&mut self.out, v.as_str().view());
            return Ok(true);
        }
        if v.is_null() {
            self.s("null");
            return Ok(true);
        }
        if v.is_bool() {
            self.s(if v == Value::TRUE { "true" } else { "false" });
            return Ok(true);
        }
        if v.is_big() {
            return vm.type_err("Do not know how to serialize a BigInt");
        }
        let Some(o) = v.to_obj().filter(|o| !o.callable()) else { return Ok(false) };
        if self.stack.contains(&v) {
            return vm.type_err("Converting circular structure to JSON");
        }
        vm.check_native_stack()?;
        self.stack.push(v);
        let ol = self.ind.len();
        self.ind.extend_from_slice(&self.gap.clone());
        if vm.is_array(v)? {
            self.out.push(91);
            let n = vm.length_of(o)? as u32;
            for i in 0..n {
                if i > 0 {
                    self.out.push(44);
                }
                self.nl();
                let x = vm.get(o, PropKey::index(i))?;
                if !self.prop(vm, v, PropKey::index(i), x)? {
                    self.s("null");
                }
            }
            self.ind.truncate(ol);
            if n > 0 {
                self.nl();
            }
            self.out.push(93);
        } else {
            self.out.push(123);
            let keys = match &self.allow {
                Some(k) => k.clone(),
                None => vm.enum_keys(o)?,
            };
            let mut any = false;
            for k in keys {
                let at = self.out.len();
                let x = vm.get(o, k)?;
                if x.is_undef() && self.f.is_undef() {
                    continue;
                }
                if any {
                    self.out.push(44);
                }
                self.nl();
                if k.is_index() {
                    self.out.push(34);
                    self.s(&k.idx().to_string());
                    self.out.push(34);
                } else {
                    let s = vm.atom_str(k);
                    quote(&mut self.out, s.view());
                }
                self.out.push(58);
                if !self.gap.is_empty() {
                    self.out.push(32);
                }
                if self.prop(vm, v, k, x)? {
                    any = true;
                } else {
                    self.out.truncate(at);
                }
            }
            self.ind.truncate(ol);
            if any {
                self.nl();
            }
            self.out.push(125);
        }
        self.stack.pop();
        Ok(true)
    }
}
pub fn stringify(vm: &mut Vm, v: Value, rep: Value, space: Value) -> Res {
    let mut allow = None;
    let mut f = Value::UNDEF;
    if vm.is_callable(rep) {
        f = rep;
    } else if rep.is_obj() && vm.is_array(rep)? {
        let (o, mut l) = (rep.as_obj(), vec![]);
        for i in 0..vm.length_of(o)? as u32 {
            let x = vm.get(o, PropKey::index(i))?;
            if x.is_str() || x.is_num() || x.to_obj().is_some_and(|o| matches!(o.class, Class::String | Class::Number))
            {
                let s = vm.to_str(x)?;
                let k = vm.key_of_str(s);
                if !l.contains(&k) {
                    l.push(k);
                }
            }
        }
        allow = Some(l);
    }
    let mut sp = space;
    if let Some(o) = sp.to_obj() {
        if o.class == Class::Number {
            sp = Value::num(vm.to_num(sp)?);
        } else if o.class == Class::String {
            sp = Value::str(vm.to_str(sp)?);
        }
    }
    let gap: Vec<u16> = if sp.is_num() {
        vec![32; vm.to_integer(sp)?.clamp(0.0, 10.0) as usize]
    } else if sp.is_str() {
        sp.as_str().view().iter().take(10).collect()
    } else {
        vec![]
    };
    let mut j = Sj { out: vec![], gap, ind: vec![], f, allow, stack: RVec::new() };
    if !j.prop(vm, Value::UNDEF, a::empty, v)? {
        return Ok(Value::UNDEF);
    }
    Ok(vm.str16(j.out))
}
pub fn init(vm: &mut Vm) {
    let j = vm.new_object();
    let g = vm.global;
    let k = vm.intern("JSON");
    vm.define(g, k, Value::obj(j), WC);
    vm.method(j, "parse", 2, |vm, _, x| {
        let s = vm.to_str(arg(x, 0))?;
        let (v, log) = parse_with(vm, s, vm.is_callable(arg(x, 1)))?;
        if let Some(l) = log {
            let h = vm.new_object();
            vm.define(h, a::empty, v, WEC);
            return revive(vm, h, a::empty, x[1], s, &l, l.open.first());
        }
        Ok(v)
    });
    vm.method(j, "rawJSON", 1, |vm, _, x| {
        let s = vm.to_str(arg(x, 0))?;
        let v = s.view();
        let bad = |c: u16| matches!(c, 9 | 10 | 13 | 32);
        if v.len() == 0 || bad(v.at(0)) || bad(v.at(v.len() - 1)) || matches!(v.at(0), 91 | 123) {
            return Err(vm.new_error(P::SyntaxError, "JSON.rawJSON expects the text of a primitive value"));
        }
        parse(vm, s)?;
        let o = vm.new_obj_with(None, Class::RawJson, Internal::None);
        let k = vm.intern("rawJSON");
        vm.add_prop(o, k, Value::str(s), E);
        vm.prevent_ext(o)?;
        Ok(Value::obj(o))
    });
    vm.method(j, "isRawJSON", 1, |_, _, x| {
        Ok(Value::bool(arg(x, 0).to_obj().is_some_and(|o| o.class == Class::RawJson)))
    });
    vm.method(j, "stringify", 3, |vm, _, x| stringify(vm, arg(x, 0), arg(x, 1), arg(x, 2)));
    tag(vm, j, "JSON");
}
