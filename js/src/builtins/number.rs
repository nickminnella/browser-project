//! Number, Boolean and BigInt.
use super::*;
use num_bigint::BigInt;
use num_traits::{One, Signed, ToPrimitive, Zero};

pub fn this_num(vm: &mut Vm, t: Value) -> Res<f64> {
    if t.is_num() {
        return Ok(t.as_num());
    }
    if let Some(o) = t.to_obj() {
        if o.class == Class::Number {
            return Ok(o.prim().as_num());
        }
    }
    vm.type_err("Number.prototype.valueOf requires that 'this' be a Number")
}
/// Exact decimal expansion rounded half-up to `d` fraction digits.
pub fn to_fixed(x: f64, d: usize) -> String {
    // Work on the exact binary value: x = m * 2^e
    let b = x.abs().to_bits();
    let (mut m, mut e) = (BigInt::from(b & ((1 << 52) - 1)), (b >> 52) as i32);
    if e == 0 {
        e = 1;
    } else {
        m += BigInt::from(1u64 << 52);
    }
    e -= 1075;
    let mut n = m * BigInt::from(10).pow(d as u32);
    if e >= 0 {
        n <<= e as usize;
    } else {
        n = (n + (BigInt::one() << (-e as usize - 1))) >> (-e as usize);
    }
    let mut s = n.to_string();
    if d > 0 {
        while s.len() <= d {
            s.insert(0, '0');
        }
        s.insert(s.len() - d, '.');
    }
    if x < 0.0 && !n.is_zero() || x < 0.0 && x != 0.0 {
        s.insert(0, '-');
    }
    s
}
/// (digits, exponent) with `p` significant digits, half-up.
fn sig(x: f64, p: usize) -> (String, i32) {
    if x == 0.0 {
        return ("0".repeat(p), 0);
    }
    let mut e = x.abs().log10().floor() as i32 - 1;
    loop {
        let b = x.abs().to_bits();
        let (mut m, mut q) = (BigInt::from(b & ((1 << 52) - 1)), (b >> 52) as i32);
        if q == 0 {
            q = 1;
        } else {
            m += BigInt::from(1u64 << 52);
        }
        q -= 1075;
        let k = p as i32 - 1 - e;
        let mut den = BigInt::one();
        if k >= 0 {
            m *= BigInt::from(10).pow(k as u32);
        } else {
            den *= BigInt::from(10).pow(-k as u32);
        }
        if q >= 0 {
            m <<= q as usize;
        } else {
            den <<= -q as usize;
        }
        let n: BigInt = (m * 2 + &den) / (den * 2);
        let s = n.to_string();
        if s.len() > p {
            e += 1;
            continue;
        }
        if s.len() < p {
            e -= 1;
            continue;
        }
        return (s, e);
    }
}
fn to_radix(mut x: f64, r: u32) -> String {
    let neg = x < 0.0;
    x = x.abs();
    let mut i = x.trunc();
    let mut f = x - i;
    let mut s = vec![];
    if i >= 9007199254740992.0 {
        s = <BigInt as num_traits::FromPrimitive>::from_f64(i).unwrap().to_str_radix(r).into_bytes();
        s.reverse();
    } else if i == 0.0 {
        s.push(b'0');
    } else {
        while i > 0.0 {
            s.push(std::char::from_digit((i % r as f64) as u32, r).unwrap() as u8);
            i = (i / r as f64).trunc();
        }
    }
    if neg {
        s.push(b'-');
    }
    s.reverse();
    if f > 0.0 {
        s.push(b'.');
        let mut delta = (0.5 * (f64::from_bits(x.to_bits() + 1) - x)).max(f64::MIN_POSITIVE);
        loop {
            f *= r as f64;
            delta *= r as f64;
            let d = f.trunc() as u32;
            s.push(std::char::from_digit(d, r).unwrap() as u8);
            f -= d as f64;
            if f > 0.5 || f == 0.5 && d & 1 == 1 {
                if f + delta > 1.0 {
                    loop {
                        let n = s.len() - 1;
                        if s[n] == b'.' {
                            break;
                        }
                        let v = (s[n] as char).to_digit(r).unwrap() + 1;
                        if v < r {
                            s[n] = std::char::from_digit(v, r).unwrap() as u8;
                            break;
                        }
                        s.pop();
                    }
                    break;
                }
            }
            if f < delta {
                break;
            }
        }
    }
    String::from_utf8(s).unwrap()
}
fn parse_float(s: Str) -> f64 {
    let v = s.view();
    let mut i = 0;
    while i < v.len() && crate::lexer::is_ws(v.at(i) as u32) {
        i += 1;
    }
    let t: String = v.iter().skip(i).take_while(|c| *c < 128).map(|c| c as u8 as char).collect();
    let b = t.as_bytes();
    let mut p = 0;
    if p < b.len() && (b[p] == b'+' || b[p] == b'-') {
        p += 1;
    }
    if t[p..].starts_with("Infinity") {
        return if b[0] == b'-' { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    let d0 = p;
    while p < b.len() && b[p].is_ascii_digit() {
        p += 1;
    }
    let mut digits = p - d0;
    if p < b.len() && b[p] == b'.' {
        let q = p + 1;
        let mut r = q;
        while r < b.len() && b[r].is_ascii_digit() {
            r += 1;
        }
        digits += r - q;
        if digits > 0 {
            p = r;
        }
    }
    if digits == 0 {
        return f64::NAN;
    }
    if p < b.len() && b[p] | 32 == b'e' {
        let mut q = p + 1;
        if q < b.len() && (b[q] == b'+' || b[q] == b'-') {
            q += 1;
        }
        let s = q;
        while q < b.len() && b[q].is_ascii_digit() {
            q += 1;
        }
        if q > s {
            p = q;
        }
    }
    t[..p].parse().unwrap_or(f64::NAN)
}
fn parse_int(vm: &mut Vm, x: &[Value]) -> Res {
    if arg(x, 0).is_int() && arg(x, 1).is_undef() {
        return Ok(x[0]);
    }
    let s = vm.to_str(arg(x, 0))?;
    let mut r = vm.to_i32(arg(x, 1))?;
    let v = s.view();
    let mut i = 0;
    while i < v.len() && crate::lexer::is_ws(v.at(i) as u32) {
        i += 1;
    }
    let mut neg = false;
    if i < v.len() && (v.at(i) == 43 || v.at(i) == 45) {
        neg = v.at(i) == 45;
        i += 1;
    }
    let hex = i + 1 < v.len() && v.at(i) == 48 && v.at(i + 1) | 32 == 120;
    if r == 0 {
        r = 10;
        if hex {
            r = 16;
            i += 2;
        }
    } else if r == 16 && hex {
        i += 2;
    }
    if !(2..=36).contains(&r) {
        return Ok(Value::num(f64::NAN));
    }
    let t: String = v.iter().skip(i).map_while(|c| char::from_u32(c as u32).filter(|c| c.is_digit(r as u32))).collect();
    if t.is_empty() {
        return Ok(Value::num(f64::NAN));
    }
    let n = if r == 10 { t.parse().unwrap() } else { crate::lexer::parse_radix(&t, r as u32) };
    Ok(Value::num(if neg { -n } else { n }))
}
fn this_big(vm: &mut Vm, t: Value) -> Res<Value> {
    if t.is_big() {
        return Ok(t);
    }
    if let Some(o) = t.to_obj() {
        if o.class == Class::BigInt {
            return Ok(o.prim());
        }
    }
    vm.type_err("not a BigInt")
}
fn exp_str(s: &str, e: i32) -> String {
    format!("{}{}{}e{}{}", &s[..1], if s.len() > 1 { "." } else { "" }, &s[1..], if e < 0 { '-' } else { '+' }, e.abs())
}

pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Number as usize];
    let c = ctor(
        vm,
        "Number",
        1,
        |vm, _, x| {
            let nt = vm.nt;
            let v = if x.is_empty() {
                Value::int(0)
            } else {
                let n = vm.to_numeric(x[0])?;
                if n.is_big() {
                    Value::num(crate::ops::big_to_f64(&n.as_big()))
                } else {
                    n
                }
            };
            if nt.is_undef() {
                return Ok(v);
            }
            Ok(Value::obj(vm.from_ctor(nt, P::Number, Class::Number, Internal::Prim(v))?))
        },
        P::Number,
    );
    for (n, v) in [
        ("EPSILON", f64::EPSILON),
        ("MAX_SAFE_INTEGER", 9007199254740991.0),
        ("MIN_SAFE_INTEGER", -9007199254740991.0),
        ("MAX_VALUE", f64::MAX),
        ("MIN_VALUE", 5e-324),
        ("NaN", f64::NAN),
        ("POSITIVE_INFINITY", f64::INFINITY),
        ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
    ] {
        let k = vm.intern(n);
        vm.define(c, k, Value::num(v), 0);
    }
    vm.method(c, "isFinite", 1, |_, _, x| Ok(Value::bool(arg(x, 0).is_num() && x[0].as_num().is_finite())));
    vm.method(c, "isNaN", 1, |_, _, x| Ok(Value::bool(arg(x, 0).is_num() && x[0].as_num().is_nan())));
    vm.method(c, "isInteger", 1, |_, _, x| {
        Ok(Value::bool(arg(x, 0).is_num() && x[0].as_num().is_finite() && x[0].as_num().fract() == 0.0))
    });
    vm.method(c, "isSafeInteger", 1, |_, _, x| {
        Ok(Value::bool(arg(x, 0).is_num() && x[0].as_num().fract() == 0.0 && x[0].as_num().abs() <= 9007199254740991.0))
    });
    let g = vm.global;
    let f = vm.method(g, "parseFloat", 1, |vm, _, x| {
        let s = vm.to_str(arg(x, 0))?;
        Ok(Value::num(parse_float(s)))
    });
    let k = vm.intern("parseFloat");
    vm.define(c, k, Value::obj(f), WC);
    let f = vm.method(g, "parseInt", 2, |vm, _, x| parse_int(vm, x));
    let k = vm.intern("parseInt");
    vm.define(c, k, Value::obj(f), WC);
    vm.method(p, "toString", 1, |vm, t, x| {
        let n = this_num(vm, t)?;
        let r = if arg(x, 0).is_undef() { 10.0 } else { vm.to_integer(x[0])? };
        if !(2.0..=36.0).contains(&r) {
            return vm.range_err("toString() radix must be between 2 and 36");
        }
        let s = if r == 10.0 || !n.is_finite() { num_to_string(n) } else { to_radix(n, r as u32) };
        Ok(vm.str(&s))
    });
    vm.method(p, "valueOf", 0, |vm, t, _| Ok(Value::num(this_num(vm, t)?)));
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        let n = this_num(vm, t)?;
        let s = intl::format_number(vm, n, arg(x, 1))?;
        Ok(vm.str(&s))
    });
    vm.method(p, "toFixed", 1, |vm, t, x| {
        let n = this_num(vm, t)?;
        let d = vm.to_integer(arg(x, 0))?;
        if !(0.0..=100.0).contains(&d) {
            return vm.range_err("toFixed() digits argument must be between 0 and 100");
        }
        let s = if !n.is_finite() || n.abs() >= 1e21 { num_to_string(n) } else { to_fixed(n, d as usize) };
        Ok(vm.str(&s))
    });
    vm.method(p, "toExponential", 1, |vm, t, x| {
        let n = this_num(vm, t)?;
        let d = vm.to_integer(arg(x, 0))?;
        if !n.is_finite() {
            let s = num_to_string(n);
            return Ok(vm.str(&s));
        }
        if !(0.0..=100.0).contains(&d) {
            return vm.range_err("toExponential() argument must be between 0 and 100");
        }
        let (s, e) = if arg(x, 0).is_undef() {
            let s = format!("{:e}", n.abs());
            let (m, e) = s.split_once('e').unwrap();
            (m.replace('.', ""), e.parse().unwrap())
        } else {
            sig(n, d as usize + 1)
        };
        let s = format!("{}{}", if n < 0.0 { "-" } else { "" }, exp_str(&s, e));
        Ok(vm.str(&s))
    });
    vm.method(p, "toPrecision", 1, |vm, t, x| {
        let n = this_num(vm, t)?;
        if arg(x, 0).is_undef() {
            let s = num_to_string(n);
            return Ok(vm.str(&s));
        }
        let d = vm.to_integer(x[0])?;
        if !n.is_finite() {
            let s = num_to_string(n);
            return Ok(vm.str(&s));
        }
        if !(1.0..=100.0).contains(&d) {
            return vm.range_err("toPrecision() argument must be between 1 and 100");
        }
        let (s, e) = sig(n, d as usize);
        let r = if e < -6 || e >= d as i32 {
            exp_str(&s, e)
        } else if e == d as i32 - 1 {
            s
        } else if e >= 0 {
            format!("{}.{}", &s[..e as usize + 1], &s[e as usize + 1..])
        } else {
            format!("0.{}{}", "0".repeat((-e - 1) as usize), s)
        };
        let r = format!("{}{r}", if n < 0.0 { "-" } else { "" });
        Ok(vm.str(&r))
    });

    let p = vm.protos[P::Boolean as usize];
    ctor(
        vm,
        "Boolean",
        1,
        |vm, _, x| {
            let v = Value::bool(arg(x, 0).truthy());
            let nt = vm.nt;
            if nt.is_undef() {
                return Ok(v);
            }
            Ok(Value::obj(vm.from_ctor(nt, P::Boolean, Class::Boolean, Internal::Prim(v))?))
        },
        P::Boolean,
    );
    fn this_bool(vm: &mut Vm, t: Value) -> Res {
        if t.is_bool() {
            return Ok(t);
        }
        if let Some(o) = t.to_obj() {
            if o.class == Class::Boolean {
                return Ok(o.prim());
            }
        }
        vm.type_err("not a boolean")
    }
    vm.method(p, "toString", 0, |vm, t, _| {
        let b = this_bool(vm, t)?;
        Ok(Value::str(vm.to_str_prim(b)))
    });
    vm.method(p, "valueOf", 0, |vm, t, _| this_bool(vm, t));

    let p = vm.protos[P::BigInt as usize];
    let c = ctor(
        vm,
        "BigInt",
        1,
        |vm, _, x| {
            if !vm.nt.is_undef() {
                return vm.type_err("BigInt is not a constructor");
            }
            let v = vm.to_prim(arg(x, 0), "number")?;
            if v.is_num() {
                let n = v.as_num();
                if n.fract() != 0.0 || !n.is_finite() {
                    let m = format!(
                        "The number {} cannot be converted to a BigInt because it is not an integer",
                        num_to_string(n)
                    );
                    return vm.range_err(&m);
                }
                return Ok(vm.new_big(<BigInt as num_traits::FromPrimitive>::from_f64(n).unwrap()));
            }
            let b = vm.to_big(v)?;
            Ok(vm.new_big(b))
        },
        P::BigInt,
    );
    vm.method(c, "asUintN", 2, |vm, _, x| {
        let n = vm.to_index(arg(x, 0))?;
        let b = vm.to_big(arg(x, 1))?;
        let r = if !b.is_negative() && b.bits() <= n as u64 {
            b
        } else {
            let m = BigInt::one() << n;
            ((b % &m) + &m) % &m
        };
        Ok(vm.new_big(r))
    });
    vm.method(c, "asIntN", 2, |vm, _, x| {
        let n = vm.to_index(arg(x, 0))?;
        let b = vm.to_big(arg(x, 1))?;
        if n == 0 {
            return Ok(vm.new_big(BigInt::zero()));
        }
        if b.bits() < n as u64 {
            return Ok(vm.new_big(b));
        }
        let m = BigInt::one() << n;
        let r = ((b % &m) + &m) % &m;
        let r = if r >= BigInt::one() << (n - 1) { r - m } else { r };
        Ok(vm.new_big(r))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let b = this_big(vm, t)?;
        let r = if arg(x, 0).is_undef() { 10.0 } else { vm.to_integer(x[0])? };
        if !(2.0..=36.0).contains(&r) {
            return vm.range_err("toString() radix must be between 2 and 36");
        }
        let s = b.as_big().to_str_radix(r as u32);
        Ok(vm.str(&s))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, _| {
        let b = this_big(vm, t)?;
        let s = intl::group(&b.as_big().to_string());
        Ok(vm.str(&s))
    });
    vm.method(p, "valueOf", 0, |vm, t, _| this_big(vm, t));
    tag(vm, p, "BigInt");
    let _ = BigInt::zero().to_f64();
}
