use super::*;
use num_bigint::{BigInt, BigUint, Sign};
use num_traits::ToPrimitive;

pub fn pow(x: f64, y: f64) -> f64 {
    if y != y {
        return f64::NAN;
    }
    if y == 0.0 {
        return 1.0;
    }
    if (x == 1.0 || x == -1.0) && y.is_infinite() {
        return f64::NAN;
    }
    x.powf(y)
}
pub fn rand(vm: &mut Vm) -> f64 {
    let mut x = vm.rng;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    vm.rng = x;
    (x.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64 / (1u64 << 53) as f64
}
pub(crate) fn round(x: f64) -> f64 {
    if x == 0.0 || !x.is_finite() || x.abs() >= 4503599627370496.0 {
        return x;
    }
    if (-0.5..0.0).contains(&x) {
        return -0.0;
    }
    let f = x.floor();
    if x - f >= 0.5 {
        f + 1.0
    } else {
        f
    }
}
pub fn f16round(x: f64) -> f64 {
    f16_to_f64(f64_to_f16(x))
}
pub fn f64_to_f16(x: f64) -> u16 {
    let s = if x.is_sign_negative() { 0x8000 } else { 0 };
    let a = x.abs();
    if a != a {
        return 0x7E00;
    }
    if a >= 65520.0 {
        return s | 0x7C00;
    }
    let rte = |v: f64| {
        let f = v.floor();
        let d = v - f;
        if d > 0.5 || d == 0.5 && f % 2.0 == 1.0 {
            f + 1.0
        } else {
            f
        }
    };
    if a < 6.103515625e-5 {
        return s | rte(a * 16777216.0) as u16;
    }
    let e = ((a.to_bits() >> 52) as i32) - 1023;
    let m = rte(a / 2f64.powi(e) * 1024.0) as u32;
    s | (((e + 15) as u32) * 1024 + m - 1024) as u16
}
pub fn f16_to_f64(h: u16) -> f64 {
    let s = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (e, m) = ((h >> 10 & 31) as i32, (h & 1023) as f64);
    s * if e == 0 {
        m / 16777216.0
    } else if e == 31 {
        if m == 0.0 {
            f64::INFINITY
        } else {
            f64::NAN
        }
    } else {
        (1.0 + m / 1024.0) * 2f64.powi(e - 15)
    }
}
pub fn init(vm: &mut Vm) {
    let m = vm.new_object();
    let g = vm.global;
    let k = vm.intern("Math");
    vm.define(g, k, Value::obj(m), WC);
    tag(vm, m, "Math");
    use std::f64::consts::*;
    for (n, v) in [
        ("E", E),
        ("LN10", LN_10),
        ("LN2", LN_2),
        ("LOG10E", LOG10_E),
        ("LOG2E", LOG2_E),
        ("PI", PI),
        ("SQRT1_2", FRAC_1_SQRT_2),
        ("SQRT2", SQRT_2),
    ] {
        let k = vm.intern(n);
        vm.define(m, k, Value::num(v), 0);
    }
    macro_rules! f1 { ($($n:expr, $f:expr);* $(;)?) => { $(vm.method(m, $n, 1, |vm, _, x| { let v = vm.to_num(arg(x, 0))?; let f: fn(f64) -> f64 = $f; Ok(Value::num(f(v))) });)* }; }
    vm.method(m, "abs", 1, |vm, _, x| {
        let v = arg(x, 0);
        if v.is_int() && v.as_int() != i32::MIN {
            return Ok(Value::int(v.as_int().abs()));
        }
        Ok(Value::num(vm.to_num(v)?.abs()))
    });
    vm.method(m, "floor", 1, |vm, _, x| {
        let v = arg(x, 0);
        if v.is_int() {
            return Ok(v);
        }
        Ok(Value::num(vm.to_num(v)?.floor()))
    });
    f1! {
        "acos", f64::acos; "acosh", f64::acosh; "asin", f64::asin; "asinh", |x| if x == 0.0 || x.is_infinite() { x } else { x.asinh() }; "atan", f64::atan; "atanh", |x| if x == 0.0 { x } else { x.atanh() }; "cbrt", f64::cbrt; "ceil", f64::ceil;
        "cos", f64::cos; "cosh", f64::cosh; "exp", f64::exp; "expm1", f64::exp_m1; "fround", |x| x as f32 as f64; "log", f64::ln; "log1p", f64::ln_1p; "log10", f64::log10; "log2", f64::log2; "round", round;
        "sign", |x| if x == 0.0 || x != x { x } else { x.signum() }; "sin", f64::sin; "sinh", f64::sinh; "sqrt", f64::sqrt; "tan", f64::tan; "tanh", f64::tanh; "trunc", f64::trunc; "f16round", f16round;
        "clz32", |x| (to_int32(x) as u32).leading_zeros() as f64;
    }
    vm.method(m, "atan2", 2, |vm, _, x| {
        let a = vm.to_num(arg(x, 0))?;
        let b = vm.to_num(arg(x, 1))?;
        Ok(Value::num(a.atan2(b)))
    });
    vm.method(m, "pow", 2, |vm, _, x| {
        let a = vm.to_num(arg(x, 0))?;
        let b = vm.to_num(arg(x, 1))?;
        Ok(Value::num(pow(a, b)))
    });
    vm.method(m, "imul", 2, |vm, _, x| {
        let a = vm.to_i32(arg(x, 0))?;
        let b = vm.to_i32(arg(x, 1))?;
        Ok(Value::int(a.wrapping_mul(b)))
    });
    vm.method(m, "random", 0, |vm, _, _| Ok(Value::double(rand(vm))));
    vm.method(m, "max", 2, |vm, _, x| {
        let mut r = f64::NEG_INFINITY;
        for v in x {
            let n = vm.to_num(*v)?;
            if n != n || r != r {
                r = f64::NAN;
            } else if n > r || n == 0.0 && r == 0.0 && !n.is_sign_negative() {
                r = n;
            }
        }
        Ok(Value::num(r))
    });
    vm.method(m, "min", 2, |vm, _, x| {
        let mut r = f64::INFINITY;
        for v in x {
            let n = vm.to_num(*v)?;
            if n != n || r != r {
                r = f64::NAN;
            } else if n < r || n == 0.0 && r == 0.0 && n.is_sign_negative() {
                r = n;
            }
        }
        Ok(Value::num(r))
    });
    vm.method(m, "hypot", 2, |vm, _, x| {
        let mut v = vec![];
        for a in x {
            v.push(vm.to_num(*a)?);
        }
        if v.iter().any(|n| n.is_infinite()) {
            return Ok(Value::num(f64::INFINITY));
        }
        let mx = v.iter().fold(0.0f64, |a, b| if b.abs() > a || b != b { b.abs() } else { a });
        if v.iter().any(|n| n != n) {
            return Ok(Value::num(f64::NAN));
        }
        if mx == 0.0 {
            return Ok(Value::int(0));
        }
        let (mut s, mut c) = (0.0, 0.0);
        for n in v {
            let y = (n / mx) * (n / mx) - c;
            let t = s + y;
            c = t - s - y;
            s = t;
        }
        Ok(Value::num(s.sqrt() * mx))
    });
    vm.method(m, "sumPrecise", 1, |vm, _, x| {
        let it = arg(x, 0);
        if it.is_nullish() {
            return vm.type_err("undefined is not iterable");
        }
        // The exact sum in units of the smallest subnormal number.
        let (mut sum, mut special, mut any) = (BigInt::ZERO, 0.0, false);
        vm.for_each_iter(it, |vm, v| {
            if !v.is_num() {
                return vm.type_err("Math.sumPrecise: value is not a number");
            }
            let x = v.as_num();
            any |= x != 0.0 || x.is_sign_positive();
            if !x.is_finite() {
                special += x;
                return Ok(());
            }
            let (m, e) = (x.to_bits() & ((1 << 52) - 1), x.to_bits() >> 52 & 0x7FF);
            let m = if e == 0 { BigInt::from(m) } else { BigInt::from(m | 1 << 52) << (e - 1) };
            sum += if x < 0.0 { -m } else { m };
            Ok(())
        })?;
        if special != 0.0 || special != special {
            return Ok(Value::num(special));
        }
        if !any {
            return Ok(Value::num(-0.0));
        }
        // The top 64 bits, with a sticky bit so that the conversion rounds right.
        let m = sum.magnitude();
        let e = m.bits().saturating_sub(64);
        let mut top: BigUint = m >> e;
        if m.trailing_zeros().is_some_and(|z| z < e) {
            top |= BigUint::from(1u8);
        }
        let t = e as i32 - 1074;
        let r = top.to_u64().unwrap() as f64 * 2f64.powi(t / 2) * 2f64.powi(t - t / 2);
        Ok(Value::num(if sum.sign() == Sign::Minus { -r } else { r }))
    });
}
