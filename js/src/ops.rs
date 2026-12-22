//! Abstract operations: conversions, property access, calls, errors.
use crate::gc::RVec;
use crate::object::*;
use crate::string::*;
use crate::value::*;
use crate::{Res, Vm, P};
use num_bigint::BigInt;
use num_traits::ToPrimitive;

impl Vm {
    // ---- errors ----
    pub fn new_error(&mut self, p: P, msg: &str) -> Value {
        let proto = self.protos[p as usize];
        let o = self.new_obj_with(Some(proto), Class::Error, Internal::None);
        let m = self.str(msg);
        self.capture_stack(o, Some(m));
        self.add_prop(o, a::message, m, WC);
        Value::obj(o)
    }
    pub(crate) fn capture_stack(&mut self, o: Obj, msg: Option<Value>) {
        let n = self
            .get(o.shape.proto.unwrap_or(o), a::name)
            .ok()
            .filter(|v| v.is_str())
            .map_or("Error".into(), |v| v.as_str().to_rust());
        let mut s = n;
        if let Some(m) = msg.filter(|m| m.is_str() && m.as_str().len() > 0) {
            s.push_str(": ");
            s.push_str(&m.as_str().to_rust());
        }
        s.push_str(&self.stack_trace());
        o.m().int = Internal::Prim(self.str(&s));
    }
    /// The stack text to show for an error; runs no user code.
    pub(crate) fn error_stack(&mut self, o: Obj) -> Option<String> {
        let v = match self.own_raw(o, a::stack) {
            Some(Prop::Data(v, _)) => v,
            _ => o.prim(),
        };
        (v.is_str() && v.as_str().len() > 0).then(|| v.as_str().to_rust())
    }
    /// The script or module that is running, which imports are relative to.
    pub(crate) fn referrer(&self) -> String {
        self.frames.last().map_or(String::new(), |f| f.code.src.referrer().into())
    }
    pub fn stack_trace(&self) -> String {
        let mut s = String::new();
        for f in self.frames.iter().rev().take(10) {
            let (l, c) = f.code.src.line_col(f.pos());
            let n = if f.code.name == PropKey::NONE || f.code.name.is_index() {
                String::new()
            } else {
                self.atom_str(f.code.name).to_rust()
            };
            if n.is_empty() {
                s.push_str(&format!("\n    at {}:{l}:{c}", f.code.src.name));
            } else {
                s.push_str(&format!("\n    at {n} ({}:{l}:{c})", f.code.src.name));
            }
        }
        s
    }
    #[cold]
    pub fn type_err<T>(&mut self, m: &str) -> Res<T> {
        Err(self.new_error(P::TypeError, m))
    }
    #[cold]
    pub fn range_err<T>(&mut self, m: &str) -> Res<T> {
        Err(self.new_error(P::RangeError, m))
    }
    #[cold]
    pub fn ref_err<T>(&mut self, m: &str) -> Res<T> {
        Err(self.new_error(P::ReferenceError, m))
    }
    pub fn key_name(&self, k: PropKey) -> String {
        if k.is_index() {
            return k.idx().to_string();
        }
        let v = self.atoms.vals[k.0 as usize];
        if v.is_sym() && !v.as_sym().private {
            format!("Symbol({})", self.atom_str(k).to_rust())
        } else {
            self.atom_str(k).to_rust()
        }
    }

    // ---- conversions ----
    pub fn to_prim(&mut self, v: Value, hint: &str) -> Res {
        let Some(o) = v.to_obj() else { return Ok(v) };
        let f = self.get(o, self.sym.to_primitive.key)?;
        if !f.is_nullish() {
            let h = self.str(hint);
            let r = self.call(f, v, &[h])?;
            if r.is_obj() {
                return self.type_err("Cannot convert object to primitive value");
            }
            return Ok(r);
        }
        for k in if hint == "string" { [a::to_string, a::value_of] } else { [a::value_of, a::to_string] } {
            let f = self.get(o, k)?;
            if self.is_callable(f) {
                let r = self.call(f, v, &[])?;
                if !r.is_obj() {
                    return Ok(r);
                }
            }
        }
        self.type_err("Cannot convert object to primitive value")
    }
    /// ToNumber.
    #[inline]
    pub fn to_num(&mut self, v: Value) -> Res<f64> {
        if v.is_num() {
            Ok(v.as_num())
        } else {
            self.to_num_slow(v)
        }
    }
    fn to_num_slow(&mut self, v: Value) -> Res<f64> {
        if v.is_str() {
            return Ok(str_to_num(v.as_str().view()));
        }
        if v.is_undef() {
            return Ok(f64::NAN);
        }
        if v.is_null() || v == Value::FALSE {
            return Ok(0.0);
        }
        if v == Value::TRUE {
            return Ok(1.0);
        }
        if v.is_sym() {
            return self.type_err("Cannot convert a Symbol value to a number");
        }
        if v.is_big() {
            return self.type_err("Cannot convert a BigInt value to a number");
        }
        let p = self.to_prim(v, "number")?;
        self.to_num(p)
    }
    /// ToNumeric: a number or BigInt value.
    #[inline]
    pub fn to_numeric(&mut self, v: Value) -> Res {
        if v.is_num() || v.is_big() {
            return Ok(v);
        }
        let p = self.to_prim(v, "number")?;
        if p.is_big() {
            return Ok(p);
        }
        Ok(Value::num(self.to_num(p)?))
    }
    pub fn to_i32(&mut self, v: Value) -> Res<i32> {
        if v.is_int() {
            return Ok(v.as_int());
        }
        Ok(to_int32(self.to_num(v)?))
    }
    /// ToIntegerOrInfinity.
    pub fn to_integer(&mut self, v: Value) -> Res<f64> {
        if v.is_int() {
            return Ok(v.as_int() as f64);
        }
        let n = self.to_num(v)?;
        Ok(if n != n { 0.0 } else { n.trunc() + 0.0 })
    }
    pub fn to_length(&mut self, v: Value) -> Res<f64> {
        Ok(self.to_integer(v)?.clamp(0.0, 9007199254740991.0))
    }
    pub fn to_index(&mut self, v: Value) -> Res<usize> {
        let n = self.to_integer(v)?;
        if !(0.0..=9007199254740991.0).contains(&n) {
            return self.range_err("Invalid index");
        }
        Ok(n as usize)
    }
    /// Relative index clamped into 0..=len; undefined gives `def`.
    pub fn rel_index(&mut self, v: Value, len: f64, def: f64) -> Res<f64> {
        if v.is_undef() {
            return Ok(def);
        }
        let n = self.to_integer(v)?;
        Ok(if n < 0.0 { (len + n).max(0.0) } else { n.min(len) })
    }
    pub fn to_str_prim(&mut self, v: Value) -> Str {
        if v.is_str() {
            return v.as_str();
        }
        if v.is_int() {
            let i = v.as_int();
            if (0..10).contains(&i) {
                return self.char_str(48 + i as u16).as_str();
            }
            return self.new_str(&i.to_string());
        }
        if v.is_double() {
            return self.new_str(&num_to_string(v.as_double()));
        }
        if v.is_big() {
            return self.new_str(&v.as_big().to_string());
        }
        self.atom_str(if v.is_undef() {
            a::undefined
        } else if v.is_null() {
            a::null
        } else if v == Value::TRUE {
            a::true_
        } else {
            a::false_
        })
    }
    #[inline]
    pub fn to_str(&mut self, v: Value) -> Res<Str> {
        if v.is_str() {
            return Ok(v.as_str());
        }
        if v.is_sym() {
            return self.type_err("Cannot convert a Symbol value to a string");
        }
        if v.is_obj() {
            let p = self.to_prim(v, "string")?;
            return self.to_str(p);
        }
        Ok(self.to_str_prim(v))
    }
    pub fn to_rust(&mut self, v: Value) -> Res<String> {
        Ok(self.to_str(v)?.to_rust())
    }
    #[inline]
    pub fn to_key(&mut self, v: Value) -> Res<PropKey> {
        if v.is_int() && v.as_int() >= 0 {
            return Ok(PropKey::index(v.as_int() as u32));
        }
        if v.is_str() {
            return Ok(self.key_of_str(v.as_str()));
        }
        if v.is_sym() {
            return Ok(v.as_sym().key);
        }
        let p = self.to_prim(v, "string")?;
        if p.is_sym() {
            return Ok(p.as_sym().key);
        }
        let s = self.to_str_prim(p);
        Ok(self.key_of_str(s))
    }
    pub fn to_object(&mut self, v: Value) -> Res<Obj> {
        if v.is_obj() {
            return Ok(v.as_obj());
        }
        if v.is_nullish() || v.is_empty() {
            return self.type_err("Cannot convert undefined or null to object");
        }
        let (p, c) = self.prim_proto(v);
        let mut o = self.new_obj_with(Some(p), c, Internal::Prim(v));
        if c == Class::String {
            o.flags |= F_EXOTIC;
        }
        Ok(o)
    }
    pub(crate) fn prim_proto(&self, v: Value) -> (Obj, Class) {
        let (p, c) = if v.is_str() {
            (P::String, Class::String)
        } else if v.is_num() {
            (P::Number, Class::Number)
        } else if v.is_bool() {
            (P::Boolean, Class::Boolean)
        } else if v.is_sym() {
            (P::Symbol, Class::Symbol)
        } else {
            (P::BigInt, Class::BigInt)
        };
        (self.protos[p as usize], c)
    }
    pub fn to_big(&mut self, v: Value) -> Res<BigInt> {
        let p = self.to_prim(v, "number")?;
        if p.is_big() {
            return Ok((*p.as_big()).clone());
        }
        if p.is_bool() {
            return Ok(BigInt::from((p == Value::TRUE) as i32));
        }
        if p.is_str() {
            if let Some(b) = str_to_big(p.as_str().view()) {
                return Ok(b);
            }
            let m = format!("Cannot convert {} to a BigInt", p.as_str().to_rust());
            return Err(self.new_error(P::SyntaxError, &m));
        }
        let m = format!("Cannot convert {} to a BigInt", self.inspect(p));
        self.type_err(&m)
    }
    pub fn is_callable(&self, v: Value) -> bool {
        v.is_obj() && v.as_obj().callable()
    }
    pub fn is_ctor(&self, v: Value) -> bool {
        v.is_obj() && v.as_obj().is_ctor()
    }
    pub fn is_array(&mut self, v: Value) -> Res<bool> {
        let Some(o) = v.to_obj() else { return Ok(false) };
        if let Internal::Proxy(p) = &o.int {
            let t = p.0;
            if t.is_null() {
                return self.type_err("Cannot perform 'IsArray' on a proxy that has been revoked");
            }
            self.check_native_stack()?;
            return self.is_array(t);
        }
        Ok(o.class == Class::Array)
    }
    /// Short human-readable form for messages and the console.
    pub fn inspect(&mut self, v: Value) -> String {
        crate::builtins::console::inspect(self, v, 0)
    }

    // ---- equality ----
    pub fn strict_eq(a: Value, b: Value) -> bool {
        if a.is_num() && b.is_num() {
            return a.as_num() == b.as_num();
        }
        a == b
            || a.is_str() && b.is_str() && a.as_str().eq_str(b.as_str())
            || a.is_big() && b.is_big() && *a.as_big() == *b.as_big()
    }
    pub fn same_value(a: Value, b: Value) -> bool {
        if a.is_num() && b.is_num() {
            let (x, y) = (a.as_num(), b.as_num());
            return x.to_bits() == y.to_bits() || x != x && y != y;
        }
        Self::strict_eq(a, b)
    }
    pub fn same_value_zero(a: Value, b: Value) -> bool {
        Self::strict_eq(a, b)
            || a.is_double() && b.is_double() && a.as_double() != a.as_double() && b.as_double() != b.as_double()
    }
    pub fn loose_eq(&mut self, a: Value, b: Value) -> Res<bool> {
        let dda = |v: Value| v.is_obj() && v.as_obj().has(F_HTMLDDA);
        if a.is_nullish() {
            return Ok(b.is_nullish() || dda(b));
        }
        if b.is_nullish() {
            return Ok(dda(a));
        }
        if a.is_num() && b.is_num() || a.tag() == b.tag() {
            return Ok(Self::strict_eq(a, b));
        }
        if a.is_obj() {
            let p = self.to_prim(a, "default")?;
            return self.loose_eq(p, b);
        }
        if b.is_obj() {
            let p = self.to_prim(b, "default")?;
            return self.loose_eq(a, p);
        }
        if a.is_sym() || b.is_sym() {
            return Ok(false);
        }
        if a.is_big() || b.is_big() {
            let (g, o) = if a.is_big() { (a, b) } else { (b, a) };
            if o.is_str() {
                return Ok(str_to_big(o.as_str().view()).is_some_and(|x| x == *g.as_big()));
            }
            let n = self.to_num(o)?;
            return Ok(crate::interp::cmp_big_num(&g.as_big(), n) == Some(std::cmp::Ordering::Equal));
        }
        Ok(self.to_num(a)? == self.to_num(b)?)
    }

    // ---- lazily created function properties ----
    #[cold]
    pub(crate) fn materialize(&mut self, mut o: Obj) {
        if o.alen != self.realm && o.class == Class::Function {
            return self.in_realm(o.alen, |vm| vm.materialize(o));
        }
        o.flags &= !F_LAZY;
        match &o.int {
            Internal::Closure(c) => {
                let c = c.code;
                self.add_prop(o, a::length, Value::int(c.len as i32), C);
                let anon_class = c.name == PropKey::NONE && o.has(F_CLASS_CTOR);
                let n = if anon_class { self.str("") } else { self.fn_name_value(c.name, "") };
                self.add_prop(o, a::name, n, C);
                if o.is_ctor() && !o.has(F_CLASS_CTOR) {
                    let p = self.new_object();
                    self.add_prop(p, a::constructor, Value::obj(o), WC);
                    self.add_prop(o, a::prototype, Value::obj(p), W);
                } else if c.is_gen {
                    let base = self.protos[if c.is_async { P::AsyncGenerator } else { P::Generator } as usize];
                    let p = self.new_obj_with(Some(base), Class::Object, Internal::None);
                    self.add_prop(o, a::prototype, Value::obj(p), W);
                }
            }
            Internal::Native(n) => {
                let (l, n) = (n.len, n.name);
                self.add_prop(o, a::length, Value::int(l as i32), C);
                let v = self.fn_name_value(n, "");
                self.add_prop(o, a::name, v, C);
            }
            _ => {}
        }
    }
    pub(crate) fn fn_name_value(&mut self, k: PropKey, pre: &str) -> Value {
        let s = if k == PropKey::NONE {
            String::new()
        } else if self.key_is_sym(k) {
            let s = self.atoms.vals[k.0 as usize].as_sym();
            if s.private {
                s.desc.unwrap().to_rust()
            } else {
                s.desc.map_or(String::new(), |d| format!("[{}]", d.to_rust()))
            }
        } else if k.is_index() {
            k.idx().to_string()
        } else if pre.is_empty() {
            return Value::str(self.atom_str(k));
        } else {
            self.atom_str(k).to_rust()
        };
        self.str(&format!("{pre}{s}"))
    }
    #[inline]
    fn lazy(&mut self, o: Obj, k: PropKey) {
        if o.has(F_LAZY) && (k == a::name || k == a::length || k == a::prototype) {
            self.materialize(o);
        }
    }

    // ---- [[GetOwnProperty]] ----
    /// Ordinary own lookup, no exotic behaviour.
    #[inline]
    pub fn own_raw(&mut self, o: Obj, k: PropKey) -> Option<Prop> {
        if k.is_index() {
            let i = k.idx();
            if i < o.elements.len() {
                let v = o.elements[i];
                if !v.is_empty() {
                    return Some(Prop::Data(
                        v,
                        if o.has(F_FROZEN_EL) {
                            E
                        } else if o.has(F_SEALED_EL) {
                            W | E
                        } else {
                            WEC
                        },
                    ));
                }
            }
            if !o.has(F_SPARSE) {
                return None;
            }
        } else if o.class == Class::Array && k == a::length {
            return Some(Prop::Data(Value::from(o.alen), if o.has(F_LEN_RO) { 0 } else { W }));
        }
        self.lazy(o, k);
        let (i, f) = o.shape.find(k)?;
        let v = o.slots[i];
        Some(if f & ACC != 0 {
            let c = v.as_cell::<Accessor>();
            Prop::Acc(c.get, c.set, f & !ACC)
        } else {
            Prop::Data(v, f)
        })
    }
    pub fn get_own(&mut self, o: Obj, k: PropKey) -> Res<Option<Prop>> {
        if o.has(F_EXOTIC) {
            match &o.int {
                Internal::Proxy(_) => return crate::builtins::proxy::get_own(self, o, k),
                Internal::Prim(s) if s.is_str() => {
                    let s = s.as_str();
                    if k == a::length {
                        return Ok(Some(Prop::Data(Value::from(s.len()), 0)));
                    }
                    if k.is_index() && k.idx() < s.len() {
                        let c = s.at(k.idx());
                        return Ok(Some(Prop::Data(self.char_str(c), E)));
                    }
                }
                Internal::Typed(_) if o.class == Class::Typed => match self.typed_key(k) {
                    Some(Some(i)) => {
                        return Ok(crate::builtins::typed::get_elem(self, o, i)
                            .map(|v| Prop::Data(v, if o.typed().buf.buf().fixed { E } else { WEC })))
                    }
                    Some(None) => return Ok(None),
                    None => {}
                },
                Internal::Host(h) => {
                    if let Some(e) = h.ex {
                        if let Some(v) = (e.get)(self, o, k)? {
                            return Ok(Some(Prop::Data(v, WEC)));
                        }
                    }
                }
                Internal::Args(_) => {
                    if let Some(v) = arg_var(o, k) {
                        let f = self.own_raw(o, k).map_or(WEC, |p| p.flags());
                        return Ok(Some(Prop::Data(*v, f)));
                    }
                }
                Internal::Vals(_) if o.class == Class::Namespace => return crate::module::ns_get_own(self, o, k),
                _ => {}
            }
        }
        Ok(self.own_raw(o, k))
    }
    /// For typed arrays: Some(Some(i)) for integer keys, Some(None) for other
    /// canonical numeric strings, None for ordinary keys.
    pub(crate) fn typed_key(&mut self, k: PropKey) -> Option<Option<usize>> {
        if k.is_index() {
            return Some(Some(k.idx()));
        }
        let v = self.atoms.vals[k.0 as usize];
        if !v.is_str() {
            return None;
        }
        let s = v.as_str();
        let c = if s.len() == 0 { return None } else { s.at(0) };
        if !(c < 58 || c == b'I' as u16 || c == b'N' as u16) {
            return None;
        }
        let r = s.to_rust();
        if r == "-0" {
            return Some(None);
        }
        let n = str_to_num(s.view());
        if num_to_string(n) == r {
            if n >= 0.0 && n.trunc() == n && n < 1e15 {
                Some(Some(n as usize))
            } else {
                Some(None)
            }
        } else {
            None
        }
    }

    // ---- [[DefineOwnProperty]] ----
    pub fn define_own(&mut self, o: Obj, k: PropKey, d: Desc) -> Res<bool> {
        if o.has(F_EXOTIC) {
            match &o.int {
                Internal::Proxy(_) => return crate::builtins::proxy::define(self, o, k, d),
                Internal::Prim(s) if s.is_str() && (k == a::length || k.is_index() && k.idx() < s.as_str().len()) => {
                    let c = self.get_own(o, k)?;
                    return Ok(Self::validate(self.m_ext(o), d, c));
                }
                Internal::Typed(_) if o.class == Class::Typed => {
                    if let Some(i) = self.typed_key(k) {
                        let Some(i) = i else { return Ok(false) };
                        if o.typed().buf.buf().fixed {
                            let c = self.get_own(o, k)?;
                            return Ok(c.is_some() && Self::validate(false, d, c));
                        }
                        if o.typed_len().is_none_or(|n| i >= n) || d.is_acc() || d.mask & !d.bits & WEC != 0 {
                            return Ok(false);
                        }
                        if let Some(v) = d.value {
                            crate::builtins::typed::set_elem(self, o, i, v)?;
                        }
                        return Ok(true);
                    }
                }
                Internal::Host(h) => {
                    if let (Some(e), Some(v)) = (h.ex, d.value) {
                        if (e.set)(self, o, k, v)? {
                            return Ok(true);
                        }
                    }
                }
                Internal::Args(_) => {
                    if let Some(var) = arg_var(o, k) {
                        return self.define_arg(o, k, d, var);
                    }
                }
                Internal::Vals(_) if o.class == Class::Namespace => {
                    let c = self.get_own(o, k)?;
                    return Ok(match c {
                        None => false,
                        Some(c) => {
                            !d.is_acc()
                                && d.mask & (C | E | W) & (d.bits ^ c.flags()) == 0
                                && d.value.is_none_or(|v| matches!(c, Prop::Data(w, _) if Self::same_value(v, w)))
                        }
                    });
                }
                _ => {}
            }
        }
        if o.class == Class::Array && k == a::length {
            return self.define_array_len(o, d);
        }
        if o.class == Class::Array {
            if let Some(i) = self.elem_index(k).filter(|i| *i >= o.alen) {
                if o.has(F_LEN_RO) {
                    return Ok(false);
                }
                if o.has(F_EXT) {
                    o.m().alen = i + 1;
                }
            }
        }
        self.define_ordinary(o, k, d)
    }
    /// Defines an element of an arguments object that stands for the variable `var`.
    fn define_arg(&mut self, mut o: Obj, k: PropKey, d: Desc, var: &mut Value) -> Res<bool> {
        let i = k.idx();
        match o.shape.find(k) {
            Some((j, _)) => o.slots[j] = *var,
            None => o.elements[i] = *var,
        }
        let ok = self.define_ordinary(o, k, d)?;
        let mut mapped = true;
        if ok {
            mapped = !d.is_acc() && d.mask & !d.bits & W == 0;
            if let Some(v) = d.value {
                *var = v;
            }
        }
        if !mapped {
            unmap(o, i);
        } else if let Some(e) = o.elements.get_mut(i) {
            *e = Value::EMPTY;
        }
        Ok(ok)
    }
    /// The array index that `k` stands for. The upper half of them are atoms.
    #[inline]
    pub(crate) fn elem_index(&self, k: PropKey) -> Option<u32> {
        if k.is_index() {
            return Some(k.idx() as u32);
        }
        let v = self.atoms.vals[k.0 as usize];
        if !v.is_str() || v.as_str().len() != 10 {
            return None;
        }
        full_index(v.as_str().view())
    }
    fn m_ext(&self, o: Obj) -> bool {
        o.has(F_EXT)
    }
    pub(crate) fn validate(ext: bool, d: Desc, cur: Option<Prop>) -> bool {
        let Some(c) = cur else { return ext };
        let f = c.flags();
        if f & C == 0 {
            if d.mask & d.bits & C != 0 || d.mask & E != 0 && (d.bits ^ f) & E != 0 {
                return false;
            }
            match c {
                Prop::Data(v, _) => {
                    if d.is_acc() {
                        return false;
                    }
                    if f & W == 0 {
                        if d.mask & d.bits & W != 0 {
                            return false;
                        }
                        if let Some(n) = d.value {
                            if !Self::same_value(n, v) {
                                return false;
                            }
                        }
                    }
                }
                Prop::Acc(g, s, _) => {
                    if d.value.is_some() || d.mask & W != 0 {
                        return false;
                    }
                    if d.get.is_some_and(|x| x != g) || d.set.is_some_and(|x| x != s) {
                        return false;
                    }
                }
            }
        }
        true
    }
    pub(crate) fn define_ordinary(&mut self, o: Obj, k: PropKey, d: Desc) -> Res<bool> {
        let cur = self.own_raw(o, k);
        if !Self::validate(o.has(F_EXT), d, cur) {
            return Ok(false);
        }
        let Some(cur) = cur else {
            let f = d.bits & d.mask;
            if d.is_acc() {
                let c = self
                    .heap
                    .alloc(Accessor { get: d.get.unwrap_or(Value::UNDEF), set: d.set.unwrap_or(Value::UNDEF) });
                self.unelement(o, k);
                self.add_prop(o, k, Value::cell(c), f & !W | ACC);
            } else {
                self.add_data(o, k, d.value.unwrap_or(Value::UNDEF), f);
            }
            return Ok(true);
        };
        let of = cur.flags();
        let f = of & !d.mask | d.bits & d.mask;
        if k.is_index() && k.idx() < o.elements.len() && !o.elements[k.idx()].is_empty() {
            if f == WEC && of == WEC && !d.is_acc() {
                if let Some(v) = d.value {
                    o.m().elements[k.idx()] = v;
                }
                return Ok(true);
            }
            if f == of && !d.is_acc() && d.value.is_none() {
                return Ok(true);
            }
            self.make_sparse(o);
        }
        let (i, raw) = o.shape.find(k).unwrap();
        let (v, nf) = match cur {
            _ if d.is_acc() => {
                let (g, s) = if let Prop::Acc(g, s, _) = cur { (g, s) } else { (Value::UNDEF, Value::UNDEF) };
                (
                    Value::cell(self.heap.alloc(Accessor { get: d.get.unwrap_or(g), set: d.set.unwrap_or(s) })),
                    f & !W | ACC,
                )
            }
            Prop::Acc(..) if d.value.is_none() && d.mask & W == 0 => (o.slots[i], f | ACC),
            Prop::Acc(..) => (d.value.unwrap_or(Value::UNDEF), f & (d.mask | E | C)),
            Prop::Data(v, _) => (d.value.unwrap_or(v), f),
        };
        o.m().slots[i] = v;
        if nf != raw {
            self.set_prop_flags(o, i, nf);
        }
        Ok(true)
    }
    /// Accessors on indices force the object out of dense mode.
    fn unelement(&mut self, o: Obj, k: PropKey) {
        if k.is_index() && !o.elements.is_empty() {
            self.make_sparse(o);
        }
    }
    /// Adds an absent data property, choosing dense storage when possible.
    pub(crate) fn add_data(&mut self, o: Obj, k: PropKey, v: Value, f: u8) {
        if k.is_index() {
            let i = k.idx();
            let n = o.elements.len();
            if f == WEC && !o.has(F_SPARSE | F_FROZEN_EL | F_SEALED_EL) && i <= n + 1024 + n / 2 {
                let cap = o.elements.capacity();
                let e = &mut o.m().elements;
                if i < n {
                    e[i] = v;
                } else {
                    while e.len() < i {
                        e.push(Value::EMPTY);
                    }
                    e.push(v);
                }
                self.heap.allocated += (o.elements.capacity() - cap) * 8;
                return;
            }
            self.unelement(o, k);
        }
        self.add_prop(o, k, v, f);
    }
    fn define_array_len(&mut self, o: Obj, d: Desc) -> Res<bool> {
        let mut n = o.alen;
        if let Some(v) = d.value {
            let x = self.to_num(v)?;
            n = to_int32(x) as u32;
            let y = self.to_num(v)?;
            if n as f64 != y {
                return self.range_err("Invalid array length");
            }
        }
        if !Self::validate(
            true,
            Desc { value: d.value.map(|_| Value::from(n)), ..d },
            Some(Prop::Data(Value::from(o.alen), if o.has(F_LEN_RO) { 0 } else { W })),
        ) {
            return Ok(false);
        }
        let ok = n >= o.alen || self.set_array_len(o, n);
        if n > o.alen {
            o.m().alen = n;
        }
        if d.mask & !d.bits & W != 0 {
            o.m().flags |= F_LEN_RO;
        }
        Ok(ok)
    }
    /// Truncates; returns false when a non-configurable element stops it.
    pub(crate) fn set_array_len(&mut self, o: Obj, n: u32) -> bool {
        if (n as usize) < o.elements.len() {
            if o.has(F_FROZEN_EL | F_SEALED_EL) {
                return false;
            }
            o.m().elements.truncate(n as usize);
        }
        if o.has(F_SPARSE) || o.alen > 0x7FFF_FFFF {
            let mut ks: Vec<(u32, PropKey)> = o
                .shape
                .table()
                .ents
                .iter()
                .filter_map(|e| Some((self.elem_index(e.key).filter(|i| *i >= n)?, e.key)))
                .collect();
            ks.sort_by_key(|k| std::cmp::Reverse(k.0));
            for (j, k) in ks {
                let (i, f) = o.shape.find(k).unwrap();
                if f & C == 0 {
                    o.m().alen = j + 1;
                    return false;
                }
                self.remove_prop(o, i);
            }
        }
        o.m().alen = n;
        true
    }
    /// Convenience definition that ignores failure.
    pub fn define(&mut self, o: Obj, k: PropKey, v: Value, f: u8) {
        let _ = self.define_own(o, k, Desc::data(v, f));
    }
    pub fn create_data(&mut self, o: Obj, k: PropKey, v: Value) -> Res<bool> {
        self.define_own(o, k, Desc::data(v, WEC))
    }
    pub fn create_data_throw(&mut self, o: Obj, k: PropKey, v: Value) -> Res<()> {
        self.define_throw(o, k, Desc::data(v, WEC))
    }
    pub fn define_throw(&mut self, o: Obj, k: PropKey, d: Desc) -> Res<()> {
        if self.define_own(o, k, d)? {
            return Ok(());
        }
        let m = if o.has(F_EXT) {
            format!("Cannot redefine property: {}", self.key_name(k))
        } else {
            format!("Cannot define property {}, object is not extensible", self.key_name(k))
        };
        self.type_err(&m)
    }

    // ---- prototype, extensibility ----
    pub fn get_proto(&mut self, o: Obj) -> Res<Option<Obj>> {
        if let Internal::Proxy(_) = o.int {
            return crate::builtins::proxy::get_proto(self, o);
        }
        Ok(o.shape.proto)
    }
    pub fn set_proto(&mut self, o: Obj, p: Option<Obj>) -> Res<bool> {
        if let Internal::Proxy(_) = o.int {
            return crate::builtins::proxy::set_proto(self, o, p);
        }
        if o.shape.proto == p {
            return Ok(true);
        }
        if !o.has(F_EXT) || o == self.protos[P::Object as usize] || o.class == Class::Namespace {
            return Ok(false);
        }
        let mut q = p;
        while let Some(x) = q {
            if x == o {
                return Ok(false);
            }
            if let Internal::Proxy(_) = x.int {
                break;
            }
            q = x.shape.proto;
        }
        if o.has(F_LAZY) {
            self.materialize(o);
        }
        self.set_proto_raw(o, p);
        Ok(true)
    }
    pub fn is_extensible(&mut self, o: Obj) -> Res<bool> {
        if let Internal::Proxy(_) = o.int {
            return crate::builtins::proxy::is_ext(self, o);
        }
        Ok(o.has(F_EXT))
    }
    pub fn prevent_ext(&mut self, o: Obj) -> Res<bool> {
        if let Internal::Proxy(_) = o.int {
            return crate::builtins::proxy::prevent_ext(self, o);
        }
        if o.class == Class::Typed {
            let t = o.typed();
            if t.len.is_none() || t.buf.buf().max.is_some() && !t.buf.buf().shared {
                return Ok(false);
            }
        }
        if o.has(F_LAZY) {
            self.materialize(o);
        }
        o.m().flags &= !F_EXT;
        Ok(true)
    }

    // ---- [[HasProperty]], [[Get]], [[Set]], [[Delete]] ----
    pub fn has(&mut self, o: Obj, k: PropKey) -> Res<bool> {
        let mut o = o;
        loop {
            if let Internal::Proxy(_) = o.int {
                return crate::builtins::proxy::has(self, o, k);
            }
            if o.class == Class::Namespace {
                return crate::module::ns_has(self, o, k);
            }
            if self.get_own(o, k)?.is_some() {
                return Ok(true);
            }
            if o.class == Class::Typed && self.typed_key(k).is_some() {
                return Ok(false);
            }
            match o.shape.proto {
                Some(p) => o = p,
                None => return Ok(false),
            }
        }
    }
    pub fn get(&mut self, o: Obj, k: PropKey) -> Res {
        self.get_recv(o, k, Value::obj(o))
    }
    pub fn get_recv(&mut self, o: Obj, k: PropKey, recv: Value) -> Res {
        let mut o = o;
        loop {
            let p = if o.has(F_EXOTIC) {
                if let Internal::Proxy(_) = o.int {
                    return crate::builtins::proxy::get(self, o, k, recv);
                }
                let p = self.get_own(o, k)?;
                if p.is_none() && o.class == Class::Typed && self.typed_key(k).is_some() {
                    return Ok(Value::UNDEF);
                }
                p
            } else {
                self.own_raw(o, k)
            };
            match p {
                Some(Prop::Data(v, _)) => return Ok(v),
                Some(Prop::Acc(g, _, _)) => return if g.is_undef() { Ok(g) } else { self.call(g, recv, &[]) },
                None => match o.shape.proto {
                    Some(p) => o = p,
                    None => return Ok(Value::UNDEF),
                },
            }
        }
    }
    /// Property read on any value.
    pub fn get_v(&mut self, v: Value, k: PropKey) -> Res {
        if let Some(o) = v.to_obj() {
            return self.get(o, k);
        }
        if v.is_str() {
            let s = v.as_str();
            if k == a::length {
                return Ok(Value::from(s.len()));
            }
            if k.is_index() && k.idx() < s.len() {
                let c = s.at(k.idx());
                return Ok(self.char_str(c));
            }
        }
        if v.is_nullish() || v.is_empty() {
            let m = format!(
                "Cannot read properties of {} (reading '{}')",
                if v.is_null() { "null" } else { "undefined" },
                self.key_name(k)
            );
            return self.type_err(&m);
        }
        let (p, _) = self.prim_proto(v);
        self.get_recv(p, k, v)
    }
    pub fn get_str(&mut self, o: Obj, k: &str) -> Res {
        let k = self.key(k);
        self.get(o, k)
    }
    pub fn get_method(&mut self, v: Value, k: PropKey) -> Res {
        let f = self.get_v(v, k)?;
        if f.is_nullish() {
            return Ok(Value::UNDEF);
        }
        if !self.is_callable(f) {
            let m = format!("{} is not a function", self.inspect(f));
            return self.type_err(&m);
        }
        Ok(f)
    }
    pub fn invoke(&mut self, v: Value, k: PropKey, args: &[Value]) -> Res {
        let f = self.get_v(v, k)?;
        if !self.is_callable(f) {
            let m = format!("{} is not a function", self.key_name(k));
            return self.type_err(&m);
        }
        self.call(f, v, args)
    }
    pub fn set(&mut self, o: Obj, k: PropKey, v: Value) -> Res<bool> {
        self.set_recv(o, k, v, Value::obj(o))
    }
    /// Strict-mode store.
    pub fn put(&mut self, o: Obj, k: PropKey, v: Value) -> Res<()> {
        if self.set(o, k, v)? {
            return Ok(());
        }
        self.set_failed(o, k)
    }
    #[cold]
    pub(crate) fn set_failed(&mut self, o: Obj, k: PropKey) -> Res<()> {
        let n = self.key_name(k);
        let own = if o.class == Class::Namespace { Some(Prop::Data(Value::UNDEF, 0)) } else { self.get_own(o, k)? };
        let m = match own {
            None if !o.has(F_EXT) => format!("Cannot add property {n}, object is not extensible"),
            Some(Prop::Acc(..)) => format!("Cannot set property {n} of {} which has only a getter", self.brief(o)),
            _ => format!("Cannot assign to read only property '{n}' of object '{}'", self.brief(o)),
        };
        self.type_err(&m)
    }
    fn brief(&mut self, o: Obj) -> String {
        if o.class == Class::Array {
            "[object Array]".into()
        } else if o.callable() {
            "[object Function]".into()
        } else {
            "#<Object>".into()
        }
    }
    pub fn set_recv(&mut self, start: Obj, k: PropKey, v: Value, recv: Value) -> Res<bool> {
        let mut o = start;
        loop {
            if o.has(F_EXOTIC) {
                match &o.int {
                    Internal::Proxy(_) => return crate::builtins::proxy::set(self, o, k, v, recv),
                    Internal::Typed(_) if o.class == Class::Typed => {
                        if let Some(i) = self.typed_key(k) {
                            if o.typed().buf.buf().fixed {
                                return Ok(false);
                            }
                            if recv == Value::obj(o) {
                                if let Some(i) = i {
                                    crate::builtins::typed::set_elem(self, o, i, v)?;
                                } else if o.typed().ty.is_big() {
                                    self.to_big(v)?;
                                } else {
                                    self.to_num(v)?;
                                }
                                return Ok(true);
                            }
                            if i.is_none_or(|i| o.typed_len().is_none_or(|n| i >= n)) {
                                return Ok(true);
                            }
                        }
                    }
                    Internal::Host(h) => {
                        if let Some(e) = h.ex {
                            if recv == Value::obj(o) && (e.set)(self, o, k, v)? {
                                return Ok(true);
                            }
                        }
                    }
                    Internal::Args(_) if recv == Value::obj(o) => {
                        if let Some(var) = arg_var(o, k) {
                            *var = v;
                            return Ok(true);
                        }
                    }
                    Internal::Vals(_) if o.class == Class::Namespace => return Ok(false),
                    _ => {}
                }
            }
            let own = if o.has(F_EXOTIC) { self.get_own(o, k)? } else { self.own_raw(o, k) };
            match own {
                Some(Prop::Data(_, f)) => {
                    if f & W == 0 {
                        return Ok(false);
                    }
                    if recv == Value::obj(o) && !(o.class == Class::Array && k == a::length) {
                        // Fast in-place store.
                        if k.is_index() && k.idx() < o.elements.len() && !o.elements[k.idx()].is_empty() {
                            o.m().elements[k.idx()] = v;
                            return Ok(true);
                        }
                        if let Some((i, _)) = o.shape.find(k) {
                            o.m().slots[i] = v;
                            return Ok(true);
                        }
                    }
                    break;
                }
                Some(Prop::Acc(_, s, _)) => {
                    if s.is_undef() {
                        return Ok(false);
                    }
                    self.call(s, recv, &[v])?;
                    return Ok(true);
                }
                None => match o.shape.proto {
                    Some(p) => o = p,
                    None => break,
                },
            }
        }
        let Some(r) = recv.to_obj() else { return Ok(false) };
        if r.has(F_EXOTIC) || o == r && r.class == Class::Array && k == a::length {
            return match self.get_own(r, k)? {
                Some(Prop::Acc(..)) => Ok(false),
                Some(Prop::Data(_, f)) => {
                    if f & W == 0 {
                        Ok(false)
                    } else {
                        self.define_own(r, k, Desc { value: Some(v), ..Default::default() })
                    }
                }
                None => self.define_own(r, k, Desc::data(v, WEC)),
            };
        }
        if r != start || o == start {
            match self.own_raw(r, k) {
                Some(Prop::Acc(..)) => return Ok(false),
                Some(Prop::Data(_, f)) => {
                    return if f & W == 0 {
                        Ok(false)
                    } else {
                        self.define_own(r, k, Desc { value: Some(v), ..Default::default() })
                    }
                }
                None => {}
            }
        }
        if !r.has(F_EXT) {
            return Ok(false);
        }
        if r.class == Class::Array {
            if let Some(i) = self.elem_index(k).filter(|i| *i >= r.alen) {
                if r.has(F_LEN_RO) {
                    return Ok(false);
                }
                r.m().alen = i + 1;
            }
        }
        self.add_data(r, k, v, WEC);
        Ok(true)
    }
    pub fn delete(&mut self, o: Obj, k: PropKey) -> Res<bool> {
        if o.has(F_EXOTIC) {
            match &o.int {
                Internal::Proxy(_) => return crate::builtins::proxy::delete(self, o, k),
                Internal::Prim(s) if s.is_str() && (k == a::length || k.is_index() && k.idx() < s.as_str().len()) => {
                    return Ok(false)
                }
                Internal::Typed(_) if o.class == Class::Typed => {
                    if let Some(i) = self.typed_key(k) {
                        return Ok(i.is_none_or(|i| o.typed_len().is_none_or(|n| i >= n)));
                    }
                }
                Internal::Host(h) => {
                    if let Some(e) = h.ex {
                        if (e.delete)(self, o, k)? {
                            return Ok(true);
                        }
                    }
                }
                Internal::Args(_) => {
                    if arg_var(o, k).is_some() {
                        if self.own_raw(o, k).is_some_and(|p| p.flags() & C == 0) {
                            return Ok(false);
                        }
                        unmap(o, k.idx());
                    }
                }
                Internal::Vals(_) if o.class == Class::Namespace => return Ok(!crate::module::ns_has(self, o, k)?),
                _ => {}
            }
        }
        if o.class == Class::Array && k == a::length {
            return Ok(false);
        }
        if k.is_index() && k.idx() < o.elements.len() {
            if !o.elements[k.idx()].is_empty() {
                if o.has(F_FROZEN_EL | F_SEALED_EL) {
                    return Ok(false);
                }
                o.m().elements[k.idx()] = Value::EMPTY;
            }
            return Ok(true);
        }
        self.lazy(o, k);
        let Some((i, f)) = o.shape.find(k) else { return Ok(true) };
        if f & C == 0 {
            return Ok(false);
        }
        self.remove_prop(o, i);
        Ok(true)
    }
    pub fn delete_throw(&mut self, o: Obj, k: PropKey) -> Res<()> {
        if self.delete(o, k)? {
            return Ok(());
        }
        let m = format!("Cannot delete property '{}' of {}", self.key_name(k), self.brief(o));
        self.type_err(&m)
    }
    /// [[OwnPropertyKeys]]: indices ascending, strings, then symbols.
    pub fn own_keys(&mut self, o: Obj) -> Res<Vec<PropKey>> {
        let mut v = vec![];
        if o.has(F_EXOTIC) {
            match &o.int {
                Internal::Proxy(_) => return crate::builtins::proxy::own_keys(self, o),
                Internal::Prim(s) if s.is_str() => v.extend((0..s.as_str().len() as u32).map(PropKey::index)),
                Internal::Typed(_) if o.class == Class::Typed => {
                    v.extend((0..o.typed_len().unwrap_or(0) as u32).map(PropKey::index))
                }
                Internal::Host(h) => {
                    if let Some(e) = h.ex {
                        v = (e.keys)(self, o);
                    }
                }
                Internal::Args(a) => {
                    v.extend((0..a.1.len()).filter(|i| a.1[*i] != u16::MAX).map(|i| PropKey::index(i as u32)))
                }
                Internal::Vals(_) if o.class == Class::Namespace => v = crate::module::ns_keys(self, o)?,
                _ => {}
            }
        }
        if o.has(F_LAZY) {
            self.materialize(o);
        }
        for (i, e) in o.elements.iter().enumerate() {
            if !e.is_empty() {
                v.push(PropKey::index(i as u32));
            }
        }
        let t = &o.shape.table().ents;
        if o.has(F_SPARSE) || matches!(o.int, Internal::Args(_)) {
            v.extend(t.iter().map(|e| e.key).filter(|k| k.is_index()));
            v.sort_by_key(|k| if k.is_index() { k.idx() } else { usize::MAX });
            v.dedup();
        }
        let (at, mut large) = (v.len(), vec![]);
        if o.class == Class::Array {
            v.push(a::length);
        }
        if o.has(F_EXOTIC) && matches!(&o.int, Internal::Prim(s) if s.is_str()) {
            v.push(a::length);
        }
        let mut syms = vec![];
        for e in t {
            if e.key.is_index() || e.key == PropKey::NONE {
                continue;
            }
            let s = self.atoms.vals[e.key.0 as usize];
            if self.elem_index(e.key).is_some() {
                large.push(e.key);
            } else if s.is_sym() {
                if !s.as_sym().private {
                    syms.push(e.key);
                }
            } else {
                v.push(e.key);
            }
        }
        v.extend(syms);
        if !large.is_empty() {
            large.sort_by_key(|k| self.elem_index(*k));
            v.splice(at..at, large);
        }
        Ok(v)
    }
    /// Enumerable own string keys.
    pub fn enum_keys(&mut self, o: Obj) -> Res<Vec<PropKey>> {
        let ks = self.own_keys(o)?;
        let mut out = Vec::with_capacity(ks.len());
        for k in ks {
            if !self.key_is_sym(k) && self.get_own(o, k)?.is_some_and(|p| p.flags() & E != 0) {
                out.push(k);
            }
        }
        Ok(out)
    }
    pub fn length_of(&mut self, o: Obj) -> Res<f64> {
        if o.class == Class::Array {
            return Ok(o.alen as f64);
        }
        let v = self.get(o, a::length)?;
        self.to_length(v)
    }
    /// Key for a possibly huge integer index.
    pub fn idx_key(&mut self, i: f64) -> PropKey {
        if i < 2147483647.0 {
            PropKey::index(i as u32)
        } else {
            let s = num_to_string(i);
            self.intern(&s)
        }
    }

    // ---- objects and functions ----
    pub fn native_fn(&mut self, name: PropKey, len: u16, f: NativeFn, data: Vec<Value>) -> Obj {
        let p = self.protos[P::Function as usize];
        let mut o =
            self.new_obj_with(Some(p), Class::Function, Internal::Native(Box::new(Native { f, name, len, data })));
        o.flags |= F_CALLABLE | F_LAZY;
        o.alen = self.realm;
        o
    }
    pub fn func(&mut self, name: &str, len: u16, f: NativeFn) -> Obj {
        let n = self.intern(name);
        self.native_fn(n, len, f, vec![])
    }
    /// Defines a method on `o`.
    pub fn method(&mut self, o: Obj, name: &str, len: u16, f: NativeFn) -> Obj {
        let k = self.key(name);
        let g = self.native_fn(k, len, f, vec![]);
        self.define(o, k, Value::obj(g), WC);
        g
    }
    pub fn sym_method(&mut self, o: Obj, s: Sym, name: &str, len: u16, f: NativeFn) -> Obj {
        let n = self.intern(name);
        let g = self.native_fn(n, len, f, vec![]);
        self.define(o, s.key, Value::obj(g), WC);
        g
    }
    pub fn accessor(&mut self, o: Obj, k: PropKey, get: Option<NativeFn>, set: Option<NativeFn>) {
        let mut mk = |f: Option<NativeFn>, pre: &str, n: u16| {
            f.map(|f| {
                let v = self.fn_name_value(k, pre).as_str();
                let nk = self.key_of_str(v);
                Value::obj(self.native_fn(nk, n, f, vec![]))
            })
        };
        let (g, s) = (mk(get, "get ", 0), mk(set, "set ", 1));
        let _ = self.define_own(
            o,
            k,
            Desc {
                get: Some(g.unwrap_or(Value::UNDEF)),
                set: Some(s.unwrap_or(Value::UNDEF)),
                mask: E | C,
                bits: C,
                value: None,
            },
        );
    }
    pub fn getter(&mut self, o: Obj, name: &str, f: NativeFn) {
        let k = self.key(name);
        self.accessor(o, k, Some(f), None)
    }
    pub fn arg(args: &[Value], i: usize) -> Value {
        args.get(i).copied().unwrap_or(Value::UNDEF)
    }
    /// Object created by `new` for a builtin: honours new.target.prototype.
    pub fn from_ctor(&mut self, nt: Value, p: P, class: Class, int: Internal) -> Res<Obj> {
        let pr = self.proto_from_ctor(nt, p)?;
        Ok(self.new_obj_with(Some(pr), class, int))
    }
    pub fn proto_from_ctor(&mut self, nt: Value, p: P) -> Res<Obj> {
        if let Some(c) = nt.to_obj() {
            if let Some(o) = self.get(c, a::prototype)?.to_obj() {
                return Ok(o);
            }
            let r = self.realm_of(c)?;
            return Ok(self.realm_proto(r, p));
        }
        Ok(self.protos[p as usize])
    }
    pub fn species(&mut self, o: Obj, def: Obj) -> Res<Obj> {
        let c = self.get(o, a::constructor)?;
        if c.is_undef() {
            return Ok(def);
        }
        let Some(c) = c.to_obj() else { return self.type_err("The .constructor property is not an object") };
        let s = self.get(c, self.sym.species.key)?;
        if s.is_nullish() {
            return Ok(def);
        }
        if self.is_ctor(s) {
            Ok(s.as_obj())
        } else {
            self.type_err("object.constructor[Symbol.species] is not a constructor")
        }
    }
    pub fn instance_of(&mut self, v: Value, c: Value) -> Res<bool> {
        let Some(co) = c.to_obj() else { return self.type_err("Right-hand side of 'instanceof' is not callable") };
        let h = self.get_method(c, self.sym.has_instance.key)?;
        if !h.is_undef() {
            if let Internal::Native(n) = &h.as_obj().int {
                if n.f as usize == crate::builtins::function::has_instance as *const () as usize {
                    return self.ordinary_instance(co, v);
                }
            }
            return Ok(self.call(h, c, &[v])?.truthy());
        }
        if !co.callable() {
            return self.type_err("Right-hand side of 'instanceof' is not callable");
        }
        self.ordinary_instance(co, v)
    }
    pub fn ordinary_instance(&mut self, c: Obj, v: Value) -> Res<bool> {
        if !c.callable() {
            return Ok(false);
        }
        if let Internal::Bound(b) = &c.int {
            let t = b.target;
            return self.instance_of(v, Value::obj(t));
        }
        let Some(mut o) = v.to_obj() else { return Ok(false) };
        let Some(p) = self.get(c, a::prototype)?.to_obj() else {
            return self.type_err("Function has non-object prototype in instanceof check");
        };
        while let Some(q) = self.get_proto(o)? {
            if q == p {
                return Ok(true);
            }
            o = q;
        }
        Ok(false)
    }

    // ---- iteration ----
    pub fn iter_result(&mut self, v: Value, done: bool) -> Value {
        let mut o = self.alloc_obj(self.iter_shape, Class::Object, Internal::None);
        o.slots = vec![v, Value::bool(done)];
        Value::obj(o)
    }
    /// True when iterating `v` with for-of is unobservable array iteration.
    pub(crate) fn plain_array(&mut self, v: Value) -> bool {
        let Some(o) = v.to_obj() else { return false };
        let ap = self.protos[P::Array as usize];
        if o.class != Class::Array
            || o.shape.proto != Some(ap)
            || o.shape.count != 0 && o.shape.find(self.sym.iterator.key).is_some()
        {
            return false;
        }
        let (k, ip) = (self.sym.iterator.key, self.protos[P::ArrayIter as usize]);
        matches!(self.own_raw(ap, k), Some(Prop::Data(f, _)) if f.to_obj() == self.intr.array_values)
            && matches!(self.own_raw(ip, a::next), Some(Prop::Data(f, _)) if f.to_obj() == self.intr.array_iter_next)
    }
    /// GetIterator (sync): (iterator, next method).
    pub fn get_iter(&mut self, v: Value) -> Res<(Value, Value)> {
        let f = self.get_v(v, self.sym.iterator.key)?;
        if !self.is_callable(f) {
            let m = format!("{} is not iterable", if v.is_obj() { "object".into() } else { self.inspect(v) });
            return self.type_err(&m);
        }
        self.iter_from(v, f)
    }
    pub fn iter_from(&mut self, v: Value, f: Value) -> Res<(Value, Value)> {
        let it = self.call(f, v, &[])?;
        if !it.is_obj() {
            return self.type_err("Result of the Symbol.iterator method is not an object");
        }
        let n = self.get(it.as_obj(), a::next)?;
        Ok((it, n))
    }
    /// Next value, or None when exhausted.
    pub fn iter_step(&mut self, it: (Value, Value)) -> Res<Option<Value>> {
        match self.iter_advance(it)? {
            Some(o) => self.get(o, a::value).map(Some),
            None => Ok(None),
        }
    }
    /// The result object of the next step, or None at the end.
    pub fn iter_advance(&mut self, it: (Value, Value)) -> Res<Option<Obj>> {
        let r = self.call(it.1, it.0, &[])?;
        let Some(o) = r.to_obj() else {
            let m = format!("Iterator result {} is not an object", self.inspect(r));
            return self.type_err(&m);
        };
        if self.get(o, a::done)?.truthy() {
            return Ok(None);
        }
        Ok(Some(o))
    }
    /// Closes after an error `e`, which is returned.
    pub fn iter_close_err(&mut self, it: Value, e: Value) -> Value {
        let r = RVec::from(vec![e, it]);
        if let Ok(f) = self.get_method(it, a::return_) {
            if !f.is_undef() {
                let _ = self.call(f, it, &[]);
            }
        }
        r[0]
    }
    pub fn iter_close(&mut self, it: Value) -> Res<()> {
        let f = self.get_method(it, a::return_)?;
        if f.is_undef() {
            return Ok(());
        }
        if self.call(f, it, &[])?.is_obj() {
            Ok(())
        } else {
            self.type_err("iterator.return() returned a non-object value")
        }
    }
    /// Runs `f` for every item; closes the iterator if it fails.
    pub fn for_each_iter(&mut self, v: Value, mut f: impl FnMut(&mut Vm, Value) -> Res<()>) -> Res<()> {
        if self.plain_array(v) {
            let o = v.as_obj();
            let mut i = 0;
            while i < o.alen {
                let x = self.get(o, PropKey::index(i))?;
                f(self, x)?;
                i += 1;
            }
            return Ok(());
        }
        let it = self.get_iter(v)?;
        while let Some(x) = self.iter_step(it)? {
            if let Err(e) = f(self, x) {
                return Err(self.iter_close_err(it.0, e));
            }
        }
        Ok(())
    }
    pub fn collect(&mut self, v: Value) -> Res<RVec> {
        let mut out = RVec::new();
        self.for_each_iter(v, |_, x| {
            out.push(x);
            Ok(())
        })?;
        Ok(out)
    }
    /// CreateListFromArrayLike.
    pub fn list_from(&mut self, v: Value) -> Res<RVec> {
        let Some(o) = v.to_obj() else { return self.type_err("CreateListFromArrayLike called on non-object") };
        if o.class == Class::Array
            && !o.has(F_SPARSE)
            && o.elements.len() == o.alen as usize
            && !o.elements.iter().any(|e| e.is_empty())
        {
            return Ok(RVec::from(o.elements.clone()));
        }
        let n = self.length_of(o)?;
        if n > 2_000_000.0 {
            return self.range_err("Invalid array length");
        }
        let mut out = RVec::new();
        for i in 0..n as u32 {
            let x = self.get(o, PropKey::index(i))?;
            out.push(x);
        }
        Ok(out)
    }
}

/// The variable that element `k` of an arguments object stands for.
fn arg_var<'a>(o: Obj, k: PropKey) -> Option<&'a mut Value> {
    let Internal::Args(a) = &o.m().int else { return None };
    let x = if k.is_index() { *a.1.get(k.idx())? } else { u16::MAX };
    let v: *mut Value = a.0.m().vals.get_mut(x as usize)?;
    Some(unsafe { &mut *v })
}
fn unmap(o: Obj, i: usize) {
    if let Internal::Args(a) = &mut o.m().int {
        a.1[i] = u16::MAX;
    }
}
pub fn str_to_num(v: View) -> f64 {
    let n = v.len();
    if n == 1 {
        let c = v.at(0);
        if (48..58).contains(&c) {
            return (c - 48) as f64;
        }
    }
    let (mut a, mut b) = (0, n);
    while a < b && crate::lexer::is_ws(v.at(a) as u32) {
        a += 1;
    }
    while b > a && crate::lexer::is_ws(v.at(b - 1) as u32) {
        b -= 1;
    }
    if a == b {
        return 0.0;
    }
    let mut s = String::with_capacity(b - a);
    for i in a..b {
        let c = v.at(i);
        if c > 127 {
            return f64::NAN;
        }
        s.push(c as u8 as char);
    }
    parse_num_literal(&s)
}
fn parse_num_literal(s: &str) -> f64 {
    let y = s.as_bytes();
    if y.len() > 2 && y[0] == b'0' {
        let r = match y[1] | 32 {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            _ => 0,
        };
        if r != 0 {
            return if s[2..].chars().all(|c| c.is_digit(r)) {
                crate::lexer::parse_radix(&s[2..], r)
            } else {
                f64::NAN
            };
        }
    }
    match s {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    if !y.iter().all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return f64::NAN;
    }
    s.parse().unwrap_or(f64::NAN)
}
pub fn str_to_big(v: View) -> Option<BigInt> {
    let s = v.to_rust();
    let s = s.trim_matches(|c| crate::lexer::is_ws(c as u32));
    if s.is_empty() {
        return Some(BigInt::from(0));
    }
    if s.contains('_') {
        return None;
    }
    if s.len() > 2 && s.as_bytes()[0] == b'0' {
        let r = match s.as_bytes()[1] | 32 {
            b'x' => 16,
            b'o' => 8,
            b'b' => 2,
            _ => 0,
        };
        if r != 0 {
            if matches!(s.as_bytes()[2], b'+' | b'-') {
                return None;
            }
            return BigInt::parse_bytes(&s.as_bytes()[2..], r);
        }
    }
    BigInt::parse_bytes(s.as_bytes(), 10)
}
pub fn big_to_f64(b: &BigInt) -> f64 {
    b.to_f64().unwrap_or(f64::NAN)
}
