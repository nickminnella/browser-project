//! The standard library.
pub mod array;
pub mod asyncs;
pub mod atomics;
pub mod console;
pub mod date;
pub mod decorators;
pub mod error;
pub mod function;
pub mod intl;
pub mod iterator;
pub mod json;
pub mod map;
pub mod math;
pub mod number;
pub mod object;
pub mod promise;
pub mod proxy;
pub mod regexp;
pub mod shadow;
pub mod string;
pub mod symbol;
pub mod temporal;
pub mod typed;

use crate::object::*;
use crate::string::*;
use crate::value::*;
use crate::{Res, Vm, P};

#[inline(always)]
pub fn arg(a: &[Value], i: usize) -> Value {
    if i < a.len() {
        a[i]
    } else {
        Value::UNDEF
    }
}

/// Creates a constructor bound to `proto` and publishes it as a global.
pub fn ctor(vm: &mut Vm, name: &str, len: u16, f: NativeFn, p: P) -> Obj {
    let proto = vm.protos[p as usize];
    let c = ctor_with(vm, name, len, f, proto);
    let g = vm.global;
    let k = vm.intern(name);
    vm.define(g, k, Value::obj(c), WC);
    c
}
pub fn ctor_with(vm: &mut Vm, name: &str, len: u16, f: NativeFn, proto: Obj) -> Obj {
    let mut c = vm.func(name, len, f);
    c.flags |= F_CTOR;
    vm.materialize(c);
    vm.define(c, a::prototype, Value::obj(proto), 0);
    vm.define(proto, a::constructor, Value::obj(c), WC);
    c
}
pub fn tag(vm: &mut Vm, o: Obj, name: &str) {
    let v = vm.str(name);
    let k = vm.sym.to_string_tag.key;
    vm.define(o, k, v, C);
}
pub fn species_getter(vm: &mut Vm, c: Obj) {
    let k = vm.sym.species.key;
    vm.accessor(c, k, Some(|_, t, _| Ok(t)), None);
}

pub fn init(vm: &mut Vm) {
    // Prototype objects first, so that everything can refer to them.
    let op = vm.new_obj_with(None, Class::Object, Internal::None);
    vm.protos = vec![op; P::Count as usize];
    vm.obj_shape = vm.root_shape(Some(op));
    let fp = vm.new_obj_with(
        Some(op),
        Class::Function,
        Internal::Native(Box::new(Native { f: |_, _, _| Ok(Value::UNDEF), name: PropKey::NONE, len: 0, data: vec![] })),
    );
    fp.m().flags |= F_CALLABLE | F_LAZY;
    fp.m().alen = vm.realm;
    vm.protos[P::Function as usize] = fp;
    vm.materialize(fp);
    let mk = |vm: &mut Vm, p: P, parent: P, c: Class, i: Internal| {
        let q = vm.protos[parent as usize];
        let mut o = vm.new_obj_with(Some(q), c, i);
        if c == Class::String {
            o.flags |= F_EXOTIC;
        }
        vm.protos[p as usize] = o;
    };
    let e = vm.str("");
    mk(vm, P::Array, P::Object, Class::Array, Internal::None);
    mk(vm, P::String, P::Object, Class::String, Internal::Prim(e));
    mk(vm, P::Number, P::Object, Class::Number, Internal::Prim(Value::int(0)));
    mk(vm, P::Boolean, P::Object, Class::Boolean, Internal::Prim(Value::FALSE));
    for p in [
        P::Symbol,
        P::BigInt,
        P::Error,
        P::Iterator,
        P::AsyncIterator,
        P::Promise,
        P::RegExp,
        P::Date,
        P::Map,
        P::Set,
        P::WeakMap,
        P::WeakSet,
        P::WeakRef,
        P::FinReg,
        P::ShadowRealm,
        P::ArrayBuffer,
        P::SharedArrayBuffer,
        P::DataView,
        P::TypedArray,
        P::ForIn,
        P::DisposableStack,
        P::AsyncDisposableStack,
        P::WasmModule,
        P::WasmInstance,
        P::WasmMemory,
        P::WasmTable,
        P::WasmGlobal,
        P::Instant,
        P::PlainDate,
        P::PlainDateTime,
        P::PlainTime,
        P::PlainYearMonth,
        P::PlainMonthDay,
        P::ZonedDateTime,
        P::Duration,
    ] {
        mk(vm, p, P::Object, Class::Object, Internal::None);
    }
    for p in [
        P::TypeError,
        P::RangeError,
        P::SyntaxError,
        P::ReferenceError,
        P::EvalError,
        P::URIError,
        P::AggregateError,
        P::SuppressedError,
        P::CompileError,
        P::LinkError,
        P::RuntimeError,
    ] {
        mk(vm, p, P::Error, Class::Object, Internal::None);
    }
    for p in
        [P::ArrayIter, P::StringIter, P::MapIter, P::SetIter, P::RegExpIter, P::IterHelper, P::WrapIter, P::Generator]
    {
        mk(vm, p, P::Iterator, Class::Object, Internal::None);
    }
    for p in [P::AsyncGenerator, P::AsyncFromSync] {
        mk(vm, p, P::AsyncIterator, Class::Object, Internal::None);
    }
    for p in [P::GenFn, P::AsyncFn, P::AsyncGenFn] {
        mk(vm, p, P::Function, Class::Object, Internal::None);
    }
    for i in 0..12 {
        let q = vm.protos[P::TypedArray as usize];
        vm.protos[P::Typed0 as usize + i] = vm.new_obj_with(Some(q), Class::Object, Internal::None);
    }
    let ap = vm.protos[P::Array as usize];
    vm.arr_shape = vm.root_shape(Some(ap));
    let tmp = vm.new_object();
    vm.add_prop(tmp, a::value, Value::UNDEF, WEC);
    vm.add_prop(tmp, a::done, Value::UNDEF, WEC);
    vm.iter_shape = tmp.shape;
    vm.global = vm.new_obj_with(Some(op), Class::Object, Internal::None);
    let g = vm.global;
    let gl = vm.new_obj_with(None, Class::Object, Internal::None);
    vm.global_lex = gl;
    vm.define(g, a::undefined, Value::UNDEF, 0);
    for (n, v) in [("NaN", f64::NAN), ("Infinity", f64::INFINITY)] {
        let k = vm.intern(n);
        vm.define(g, k, Value::num(v), 0);
    }
    let k = vm.intern("globalThis");
    vm.define(g, k, Value::obj(g), WC);
    function::init(vm);
    object::init(vm);
    error::init(vm);
    symbol::init(vm);
    iterator::init(vm);
    array::init(vm);
    string::init(vm);
    number::init(vm);
    math::init(vm);
    regexp::init(vm);
    map::init(vm);
    promise::init(vm);
    asyncs::init(vm);
    typed::init(vm);
    proxy::init(vm);
    json::init(vm);
    date::init(vm);
    intl::init(vm);
    temporal::init(vm);
    shadow::init(vm);
    init_globals(vm);
}

fn init_globals(vm: &mut Vm) {
    let g = vm.global;
    let e = vm.method(g, "eval", 1, |vm, _, x| {
        let v = arg(x, 0);
        if !v.is_str() {
            return Ok(v);
        }
        vm.indirect_eval(v.as_str())
    });
    vm.intr.eval = Some(e);
    vm.method(g, "isNaN", 1, |vm, _, x| {
        let n = vm.to_num(arg(x, 0))?;
        Ok(Value::bool(n != n))
    });
    vm.method(g, "isFinite", 1, |vm, _, x| Ok(Value::bool(vm.to_num(arg(x, 0))?.is_finite())));
    vm.method(g, "decodeURIComponent", 1, |vm, _, x| decode(vm, arg(x, 0), ""));
    vm.method(g, "decodeURI", 1, |vm, _, x| decode(vm, arg(x, 0), ";/?:@&=+$,#"));
    vm.method(g, "encodeURIComponent", 1, |vm, _, x| encode(vm, arg(x, 0), "-_.!~*'()"));
    vm.method(g, "encodeURI", 1, |vm, _, x| encode(vm, arg(x, 0), "-_.!~*'();/?:@&=+$,#"));
    vm.method(g, "escape", 1, |vm, _, x| {
        let s = vm.to_str(arg(x, 0))?;
        let mut o = String::new();
        for c in s.view().iter() {
            if c < 128 && ((c as u8).is_ascii_alphanumeric() || b"@*_+-./".contains(&(c as u8))) {
                o.push(c as u8 as char);
            } else if c < 256 {
                o.push_str(&format!("%{c:02X}"));
            } else {
                o.push_str(&format!("%u{c:04X}"));
            }
        }
        Ok(vm.str(&o))
    });
    vm.method(g, "unescape", 1, |vm, _, x| {
        let s: Vec<u16> = vm.to_str(arg(x, 0))?.view().iter().collect();
        let hex = |a: usize, n: usize| -> Option<u16> {
            let mut v = 0;
            for i in a..a + n {
                v = v * 16 + char::from_u32(*s.get(i)? as u32)?.to_digit(16)? as u16;
            }
            Some(v)
        };
        let (mut o, mut i) = (vec![], 0);
        while i < s.len() {
            if s[i] == 37 {
                if s.get(i + 1) == Some(&117) {
                    if let Some(v) = hex(i + 2, 4) {
                        o.push(v);
                        i += 6;
                        continue;
                    }
                } else if let Some(v) = hex(i + 1, 2) {
                    o.push(v);
                    i += 3;
                    continue;
                }
            }
            o.push(s[i]);
            i += 1;
        }
        Ok(vm.str16(o))
    });
}
fn encode(vm: &mut Vm, v: Value, keep: &str) -> Res {
    let s = vm.to_str(v)?;
    let v = s.view();
    let (mut o, mut i) = (String::with_capacity(v.len()), 0);
    while i < v.len() {
        let (c, n) = v.cp(i);
        i += n;
        if c < 128 && ((c as u8).is_ascii_alphanumeric() || keep.as_bytes().contains(&(c as u8))) {
            o.push(c as u8 as char);
            continue;
        }
        let Some(ch) = char::from_u32(c) else { return Err(vm.new_error(P::URIError, "URI malformed")) };
        for b in ch.encode_utf8(&mut [0; 4]).bytes() {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(vm.str(&o))
}
fn decode(vm: &mut Vm, v: Value, keep: &str) -> Res {
    let s = vm.to_str(v)?;
    let v = s.view();
    let (mut o, mut i): (Vec<u16>, usize) = (vec![], 0);
    let hex = |i: usize| -> Option<u8> {
        if i + 2 >= v.len() + 0 && i + 3 > v.len() || v.at(i) != 37 {
            return None;
        }
        let d = |c: u16| char::from_u32(c as u32).and_then(|c| c.to_digit(16));
        Some((d(v.at(i + 1))? * 16 + d(v.at(i + 2))?) as u8)
    };
    while i < v.len() {
        let c = v.at(i);
        if c != 37 {
            o.push(c);
            i += 1;
            continue;
        }
        let r = (|| {
            let b = hex(i)?;
            if b < 128 {
                return Some((b as char, 3));
            }
            let n = b.leading_ones() as usize;
            if !(2..=4).contains(&n) {
                return None;
            }
            let mut y = vec![b];
            for k in 1..n {
                if i + k * 3 >= v.len() {
                    return None;
                }
                y.push(hex(i + k * 3)?);
            }
            Some((std::str::from_utf8(&y).ok()?.chars().next()?, n * 3))
        })();
        let Some((c, n)) = r else { return Err(vm.new_error(P::URIError, "URI malformed")) };
        if c.is_ascii() && keep.contains(c) {
            o.extend((i..i + 3).map(|j| v.at(j)));
        } else {
            o.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
        i += n;
    }
    Ok(vm.str16(o))
}
