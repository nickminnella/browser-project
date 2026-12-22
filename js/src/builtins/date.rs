//! Date with the proleptic Gregorian calendar.
use super::*;

pub const DAY: f64 = 86400000.0;
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
/// (year, month 0-11, day)
pub fn civil(days: f64) -> (i64, i64, i64) {
    let z = days as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m - 1, doy - (153 * mp + 2) / 5 + 1)
}
pub fn make_day(y: f64, m: f64, d: f64) -> f64 {
    if !(y.is_finite() && m.is_finite() && d.is_finite()) {
        return f64::NAN;
    }
    let (y, m, d) = (y.trunc(), m.trunc(), d.trunc());
    let ym = y + (m / 12.0).floor();
    if ym.abs() > 400000.0 {
        return f64::NAN;
    }
    days_from_civil(ym as i64, m.rem_euclid(12.0) as i64 + 1, 1) as f64 + d - 1.0
}
fn make_time(h: f64, m: f64, s: f64, ms: f64) -> f64 {
    if !(h.is_finite() && m.is_finite() && s.is_finite() && ms.is_finite()) {
        return f64::NAN;
    }
    h.trunc() * 3600000.0 + m.trunc() * 60000.0 + s.trunc() * 1000.0 + ms.trunc()
}
pub fn clip(t: f64) -> f64 {
    if t.abs() <= 8.64e15 {
        t.trunc() + 0.0
    } else {
        f64::NAN
    }
}
fn local(vm: &Vm, t: f64) -> f64 {
    t + (vm.tz_offset)(t, true)
}
fn utc(vm: &Vm, t: f64) -> f64 {
    if !t.is_finite() {
        return f64::NAN;
    }
    t - (vm.tz_offset)(t, false)
}
/// [year, month, day, hours, minutes, seconds, ms, weekday]
pub fn fields(t: f64) -> [f64; 8] {
    let d = (t / DAY).floor();
    let r = t - d * DAY;
    let (y, m, dd) = civil(d);
    [
        y as f64,
        m as f64,
        dd as f64,
        (r / 3600000.0).floor(),
        (r / 60000.0).floor() % 60.0,
        (r / 1000.0).floor() % 60.0,
        r % 1000.0,
        (d + 4.0).rem_euclid(7.0),
    ]
}
pub const WD: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
pub const MN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
fn year(y: f64) -> String {
    if y < 0.0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    }
}
pub fn iso(t: f64) -> Option<String> {
    if t != t {
        return None;
    }
    let f = fields(t);
    let y = if (0.0..=9999.0).contains(&f[0]) {
        format!("{:04}", f[0])
    } else {
        format!("{}{:06}", if f[0] < 0.0 { '-' } else { '+' }, f[0].abs())
    };
    Some(format!("{y}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", f[1] + 1.0, f[2], f[3], f[4], f[5], f[6]))
}
fn date_str(f: &[f64; 8]) -> String {
    format!("{} {} {:02} {}", &WD[f[7] as usize][..3], &MN[f[1] as usize][..3], f[2], year(f[0]))
}
fn time_str(vm: &Vm, t: f64, f: &[f64; 8]) -> String {
    let o = ((vm.tz_offset)(t, true) / 60000.0) as i64;
    format!(
        "{:02}:{:02}:{:02} GMT{}{:02}{:02} ({})",
        f[3],
        f[4],
        f[5],
        if o < 0 { '-' } else { '+' },
        o.abs() / 60,
        o.abs() % 60,
        if o == 0 {
            "Coordinated Universal Time".to_string()
        } else {
            format!("GMT{}{:02}:{:02}", if o < 0 { '-' } else { '+' }, o.abs() / 60, o.abs() % 60)
        }
    )
}
pub fn to_string(vm: &Vm, t: f64) -> String {
    if t != t {
        return "Invalid Date".into();
    }
    let f = fields(local(vm, t));
    format!("{} {}", date_str(&f), time_str(vm, t, &f))
}

fn parse_iso(vm: &Vm, s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = 0;
    let num = |i: &mut usize, n: usize| -> Option<f64> {
        let t = s.get(*i..*i + n)?;
        if !t.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *i += n;
        t.parse().ok()
    };
    let y = if matches!(b.first(), Some(b'+' | b'-')) {
        let neg = b[0] == b'-';
        i = 1;
        let y = num(&mut i, 6)?;
        if neg && y == 0.0 {
            return None;
        }
        if neg {
            -y
        } else {
            y
        }
    } else {
        num(&mut i, 4)?
    };
    let (mut mo, mut d, mut dash) = (1.0, 1.0, 0);
    while dash < 2 && b.get(i) == Some(&b'-') {
        i += 1;
        let v = num(&mut i, 2)?;
        if dash == 0 {
            mo = v
        } else {
            d = v
        }
        dash += 1;
    }
    if !(1.0..=12.0).contains(&mo) || d < 1.0 || d > (make_day(y, mo, 1.0) - make_day(y, mo - 1.0, 1.0)) {
        return None;
    }
    let day = make_day(y, mo - 1.0, d);
    if i == b.len() {
        return Some(day * DAY);
    }
    if !matches!(b[i], b'T' | b't' | b' ') {
        return None;
    }
    i += 1;
    let h = num(&mut i, 2)?;
    if b.get(i) != Some(&b':') {
        return None;
    }
    i += 1;
    let mi = num(&mut i, 2)?;
    let (mut sec, mut ms) = (0.0, 0.0);
    if b.get(i) == Some(&b':') {
        i += 1;
        sec = num(&mut i, 2)?;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let st = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if st == i {
                return None;
            }
            ms = (format!("0.{}", &s[st..i]).parse::<f64>().ok()? * 1000.0 + 1e-6).floor();
        }
    }
    if h > 24.0 || mi > 59.0 || sec > 59.0 || h == 24.0 && (mi > 0.0 || sec > 0.0 || ms > 0.0) {
        return None;
    }
    let t = day * DAY + make_time(h, mi, sec, ms);
    match b.get(i) {
        None => Some(utc(vm, t)),
        Some(b'Z' | b'z') if i + 1 == b.len() => Some(t),
        Some(c @ (b'+' | b'-')) => {
            let neg = *c == b'-';
            i += 1;
            let oh = num(&mut i, 2)?;
            if b.get(i) == Some(&b':') {
                i += 1;
            }
            let om = num(&mut i, 2)?;
            if i != b.len() || oh > 23.0 || om > 59.0 {
                return None;
            }
            let o = (oh * 60.0 + om) * 60000.0;
            Some(if neg { t + o } else { t - o })
        }
        _ => None,
    }
}
/// Free-form parsing of the formats browsers accept in practice.
fn parse_loose(vm: &Vm, s: &str) -> Option<f64> {
    let (y, d): (Option<f64>, Option<f64>);
    let (mut mo, mut time, mut tz, mut pm): (Option<f64>, Option<(f64, f64, f64, f64)>, Option<f64>, Option<bool>) =
        (None, None, None, None);
    let mut t = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => t.push(c),
            _ => {}
        }
    }
    let b: Vec<char> = t.chars().collect();
    let mut i = 0;
    let mut nums: Vec<(f64, usize)> = vec![];
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() {
            let st = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let v: f64 = b[st..i].iter().collect::<String>().parse().ok()?;
            if i < b.len() && b[i] == ':' && time.is_none() {
                let mut p = vec![v];
                while i < b.len() && b[i] == ':' {
                    i += 1;
                    let st = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    p.push(b[st..i].iter().collect::<String>().parse().ok()?);
                }
                let mut ms = 0.0;
                if i < b.len() && b[i] == '.' {
                    i += 1;
                    let st = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    ms = (format!("0.{}", b[st..i].iter().collect::<String>()).parse::<f64>().ok()? * 1000.0).floor();
                }
                time = Some((p[0], p[1], *p.get(2).unwrap_or(&0.0), ms));
            } else {
                nums.push((v, i - st));
            }
        } else if c.is_alphabetic() {
            let st = i;
            while i < b.len() && b[i].is_alphabetic() {
                i += 1;
            }
            let w: String = b[st..i].iter().collect::<String>().to_lowercase();
            match &*w {
                "am" => pm = Some(false),
                "pm" => pm = Some(true),
                "z" | "gmt" | "utc" | "ut" => tz = Some(tz.unwrap_or(0.0)),
                "est" => tz = Some(-300.0),
                "edt" => tz = Some(-240.0),
                "cst" => tz = Some(-360.0),
                "cdt" => tz = Some(-300.0),
                "mst" => tz = Some(-420.0),
                "mdt" => tz = Some(-360.0),
                "pst" => tz = Some(-480.0),
                "pdt" => tz = Some(-420.0),
                "t" | "at" | "of" | "th" | "st" | "nd" | "rd" if !nums.is_empty() => {}
                _ => {
                    if w.len() < 3 {
                        return None;
                    }
                    if let Some(k) = MN
                        .iter()
                        .position(|m| m.to_lowercase().starts_with(&w) || w.starts_with(&m.to_lowercase()[..3]))
                    {
                        mo = Some(k as f64);
                    } else if !WD.iter().any(|m| m.to_lowercase().starts_with(&w[..3])) {
                        return None;
                    }
                }
            }
        } else if (c == '+' || c == '-')
            && (time.is_some() || tz.is_some())
            && i + 1 < b.len()
            && b[i + 1].is_ascii_digit()
        {
            i += 1;
            let st = i;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == ':') {
                i += 1;
            }
            let t: String = b[st..i].iter().filter(|c| **c != ':').collect();
            let v: f64 = t.parse().ok()?;
            let m = if t.len() <= 2 { v * 60.0 } else { (v / 100.0).floor() * 60.0 + v % 100.0 };
            tz = Some(if c == '-' { -m } else { m });
        } else {
            i += 1;
        }
    }
    let mut n = nums.into_iter();
    if mo.is_some() {
        let a1 = n.next()?;
        match n.next() {
            Some(b1) => {
                if a1.1 > 2 || a1.0 > 31.0 {
                    y = Some(a1.0);
                    d = Some(b1.0);
                } else {
                    d = Some(a1.0);
                    y = Some(b1.0);
                }
            }
            None => {
                if a1.0 > 31.0 {
                    y = Some(a1.0);
                    d = Some(1.0);
                } else {
                    d = Some(a1.0);
                    y = Some(2001.0);
                }
            }
        }
    } else {
        let a1 = n.next()?;
        let b1 = n.next()?;
        let c1 = n.next();
        if a1.1 > 2 {
            y = Some(a1.0);
            mo = Some(b1.0 - 1.0);
            d = Some(c1.map_or(1.0, |c| c.0));
        } else {
            mo = Some(a1.0 - 1.0);
            d = Some(b1.0);
            y = Some(c1.map_or(2001.0, |c| c.0));
        }
    }
    let (mut y, mo, d) = (y?, mo?, d?);
    if y < 50.0 {
        y += 2000.0;
    } else if y < 100.0 {
        y += 1900.0;
    }
    if !(0.0..12.0).contains(&mo) || !(1.0..=31.0).contains(&d) {
        return None;
    }
    let (mut h, m, sec, ms) = time.unwrap_or((0.0, 0.0, 0.0, 0.0));
    if let Some(p) = pm {
        if h > 12.0 {
            return None;
        }
        h = h % 12.0 + if p { 12.0 } else { 0.0 };
    }
    if h > 24.0 || m > 59.0 || sec > 59.0 {
        return None;
    }
    let t = make_day(y, mo, d) * DAY + make_time(h, m, sec, ms);
    Some(match tz {
        Some(z) => t - z * 60000.0,
        None => utc(vm, t),
    })
}
pub fn parse(vm: &Vm, s: &str) -> f64 {
    let s = s.trim();
    if s.starts_with("-000000") {
        return f64::NAN;
    }
    clip(parse_iso(vm, s).or_else(|| parse_loose(vm, s)).unwrap_or(f64::NAN))
}
fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}
pub fn this(vm: &mut Vm, t: Value) -> Res<f64> {
    if let Some(o) = t.to_obj() {
        if let Internal::Date(d) = o.int {
            return Ok(d);
        }
    }
    vm.type_err("this is not a Date object.")
}
fn from_parts(vm: &mut Vm, x: &[Value]) -> Res<f64> {
    let mut v = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (i, a1) in x.iter().take(7).enumerate() {
        v[i] = vm.to_num(*a1)?;
    }
    if v[0] == v[0] && (0.0..=99.0).contains(&v[0].trunc()) {
        v[0] = 1900.0 + v[0].trunc();
    }
    Ok(make_day(v[0], v[1], v[2]) * DAY + make_time(v[3], v[4], v[5], v[6]))
}
/// Shared setter: `first` is the index of the first field written.
fn setter(vm: &mut Vm, t: Value, x: &[Value], first: usize, max: usize, is_utc: bool) -> Res {
    let d = this(vm, t)?;
    set_from(vm, t, d, x, first, max, is_utc)
}
/// Changes some fields of the time `d` and stores the result in `t`.
fn set_from(vm: &mut Vm, t: Value, d: f64, x: &[Value], first: usize, max: usize, is_utc: bool) -> Res {
    let mut v = vec![];
    for y in x.iter().take(max) {
        v.push(vm.to_num(*y)?);
    }
    if v.is_empty() {
        v.push(f64::NAN);
    }
    let base = if d != d {
        if first != 0 {
            return Ok(Value::num(f64::NAN));
        }
        0.0
    } else if is_utc {
        d
    } else {
        local(vm, d)
    };
    let mut f = fields(base);
    for (i, y) in v.iter().enumerate() {
        f[first + i] = *y;
    }
    let r = make_day(f[0], f[1], f[2]) * DAY + make_time(f[3], f[4], f[5], f[6]);
    let r = clip(if is_utc { r } else { utc(vm, r) });
    t.as_obj().m().int = Internal::Date(r);
    Ok(Value::num(r))
}
pub fn init(vm: &mut Vm) {
    let p = vm.protos[P::Date as usize];
    let c = ctor(
        vm,
        "Date",
        7,
        |vm, _, x| {
            let nt = vm.nt;
            if nt.is_undef() {
                let s = to_string(vm, now());
                return Ok(vm.str(&s));
            }
            let t = match x.len() {
                0 => now(),
                1 => {
                    if x[0].to_obj().is_some_and(|o| o.class == Class::Date) {
                        this(vm, x[0])?
                    } else {
                        let v = vm.to_prim(x[0], "default")?;
                        if v.is_str() {
                            let s = v.as_str().to_rust();
                            parse(vm, &s)
                        } else {
                            clip(vm.to_num(v)?)
                        }
                    }
                }
                _ => {
                    let t = from_parts(vm, x)?;
                    clip(utc(vm, t))
                }
            };
            Ok(Value::obj(vm.from_ctor(nt, P::Date, Class::Date, Internal::Date(t))?))
        },
        P::Date,
    );
    vm.method(c, "now", 0, |_, _, _| Ok(Value::num(now())));
    vm.method(c, "parse", 1, |vm, _, x| {
        let s = vm.to_rust(arg(x, 0))?;
        Ok(Value::num(parse(vm, &s)))
    });
    vm.method(c, "UTC", 7, |vm, _, x| Ok(Value::num(clip(from_parts(vm, x)?))));
    macro_rules! get { ($($n:literal $i:expr),*) => { $(vm.method(p, concat!("get", $n), 0, |vm, t, _| { let d = this(vm, t)?; Ok(Value::num(if d != d { d } else { fields(local(vm, d))[$i] })) }); vm.method(p, concat!("getUTC", $n), 0, |vm, t, _| { let d = this(vm, t)?; Ok(Value::num(if d != d { d } else { fields(d)[$i] })) });)* }; }
    get!("FullYear" 0, "Month" 1, "Date" 2, "Hours" 3, "Minutes" 4, "Seconds" 5, "Milliseconds" 6, "Day" 7);
    macro_rules! set { ($($n:literal $i:expr, $m:expr);*) => { $(vm.method(p, concat!("set", $n), $m, |vm, t, x| setter(vm, t, x, $i, $m, false)); vm.method(p, concat!("setUTC", $n), $m, |vm, t, x| setter(vm, t, x, $i, $m, true));)* }; }
    set!("FullYear" 0, 3; "Month" 1, 2; "Date" 2, 1; "Hours" 3, 4; "Minutes" 4, 3; "Seconds" 5, 2; "Milliseconds" 6, 1);
    vm.method(p, "getTime", 0, |vm, t, _| Ok(Value::num(this(vm, t)?)));
    vm.method(p, "valueOf", 0, |vm, t, _| Ok(Value::num(this(vm, t)?)));
    vm.method(p, "setTime", 1, |vm, t, x| {
        this(vm, t)?;
        let n = clip(vm.to_num(arg(x, 0))?);
        t.as_obj().m().int = Internal::Date(n);
        Ok(Value::num(n))
    });
    vm.method(p, "getTimezoneOffset", 0, |vm, t, _| {
        let d = this(vm, t)?;
        Ok(Value::num(if d != d { d } else { -(vm.tz_offset)(d, true) / 60000.0 + 0.0 }))
    });
    vm.method(p, "getYear", 0, |vm, t, _| {
        let d = this(vm, t)?;
        Ok(Value::num(if d != d { d } else { fields(local(vm, d))[0] - 1900.0 }))
    });
    vm.method(p, "setYear", 1, |vm, t, x| {
        let d = this(vm, t)?;
        let y = vm.to_num(arg(x, 0))?;
        let y = if y == y && (0.0..=99.0).contains(&y.trunc()) { y.trunc() + 1900.0 } else { y };
        set_from(vm, t, d, &[Value::num(y)], 0, 1, false)
    });
    vm.method(p, "toString", 0, |vm, t, _| {
        let d = this(vm, t)?;
        let s = to_string(vm, d);
        Ok(vm.str(&s))
    });
    vm.method(p, "toDateString", 0, |vm, t, _| {
        let d = this(vm, t)?;
        let s = if d != d { "Invalid Date".into() } else { date_str(&fields(local(vm, d))) };
        Ok(vm.str(&s))
    });
    vm.method(p, "toTimeString", 0, |vm, t, _| {
        let d = this(vm, t)?;
        let s = if d != d { "Invalid Date".into() } else { time_str(vm, d, &fields(local(vm, d))) };
        Ok(vm.str(&s))
    });
    vm.method(p, "toISOString", 0, |vm, t, _| {
        let d = this(vm, t)?;
        match iso(d) {
            Some(s) => Ok(vm.str(&s)),
            None => vm.range_err("Invalid time value"),
        }
    });
    let u = vm.method(p, "toUTCString", 0, |vm, t, _| {
        let d = this(vm, t)?;
        let s = if d != d {
            "Invalid Date".into()
        } else {
            let f = fields(d);
            format!(
                "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
                &WD[f[7] as usize][..3],
                f[2],
                &MN[f[1] as usize][..3],
                year(f[0]),
                f[3],
                f[4],
                f[5]
            )
        };
        Ok(vm.str(&s))
    });
    let k = vm.intern("toGMTString");
    vm.define(p, k, Value::obj(u), WC);
    vm.method(p, "toJSON", 1, |vm, t, _| {
        let o = vm.to_object(t)?;
        let v = vm.to_prim(t, "number")?;
        if v.is_num() && !v.as_num().is_finite() {
            return Ok(Value::NULL);
        }
        let k = vm.intern("toISOString");
        vm.invoke(Value::obj(o), k, &[])
    });
    for (n, m) in [("toLocaleString", 0), ("toLocaleDateString", 1), ("toLocaleTimeString", 2)] {
        let f: NativeFn = match m {
            0 => |vm, t, x| {
                this(vm, t)?;
                intl::date_locale(vm, t, x, "any")
            },
            1 => |vm, t, x| {
                this(vm, t)?;
                intl::date_locale(vm, t, x, "date")
            },
            _ => |vm, t, x| {
                this(vm, t)?;
                intl::date_locale(vm, t, x, "time")
            },
        };
        vm.method(p, n, 0, f);
    }
    let s = vm.sym.to_primitive;
    let f = vm.sym_method(p, s, "[Symbol.toPrimitive]", 1, |vm, t, x| {
        let Some(o) = t.to_obj() else { return vm.type_err("Date.prototype[Symbol.toPrimitive] called on non-object") };
        let h = arg(x, 0);
        let h = if h.is_str() { h.as_str().to_rust() } else { String::new() };
        let order = match &*h {
            "string" | "default" => [a::to_string, a::value_of],
            "number" => [a::value_of, a::to_string],
            _ => return vm.type_err("Invalid hint"),
        };
        for k in order {
            let f = vm.get(o, k)?;
            if vm.is_callable(f) {
                let r = vm.call(f, t, &[])?;
                if !r.is_obj() {
                    return Ok(r);
                }
            }
        }
        vm.type_err("Cannot convert object to primitive value")
    });
    vm.define(p, s.key, Value::obj(f), C);
}
