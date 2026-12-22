//! Internationalisation. Only English data is built in; the constructors
//! live in `intl.js`, compiled when a page first touches `Intl`.
use super::*;

pub fn group(s: &str) -> String {
    let (neg, s) = match s.strip_prefix('-') {
        Some(s) => ("-", s),
        None => ("", s),
    };
    let (i, f) = s.split_once('.').map_or((s, None), |(a, b)| (a, Some(b)));
    let mut o = String::new();
    for (k, c) in i.chars().enumerate() {
        if k > 0 && (i.len() - k) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    if let Some(f) = f {
        o.push('.');
        o.push_str(f);
    }
    format!("{neg}{o}")
}
pub fn format_number(vm: &mut Vm, n: f64, opts: Value) -> Res<String> {
    if opts.is_undef() {
        if n != n {
            return Ok("NaN".into());
        }
        if n.is_infinite() {
            return Ok(if n < 0.0 { "-∞" } else { "∞" }.into());
        }
        let s = format!("{:.3}", n);
        let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
        return Ok(group(if s == "-0" && n < 0.0 { "-0" } else { &s }));
    }
    let f = make(vm, "NumberFormat", &[Value::UNDEF, opts])?;
    let k = vm.intern("format");
    let r = vm.get(f.as_obj(), k)?;
    let r = vm.call(r, f, &[Value::num(n)])?;
    vm.to_rust(r)
}
fn make(vm: &mut Vm, n: &str, x: &[Value]) -> Res {
    let i = intl(vm)?;
    let c = vm.get_str(i.as_obj(), n)?;
    vm.construct(c, x, None)
}
pub fn date_locale(vm: &mut Vm, t: Value, x: &[Value], kind: &str) -> Res {
    let i = intl(vm)?;
    let k = vm.str(kind);
    let f = vm.get_str(i.as_obj(), "%date")?;
    vm.call(f, i, &[t, arg(x, 0), arg(x, 1), k])
}
/// Formats a Temporal value: [milliseconds, locales, options, kind, time zone].
pub fn temporal_locale(vm: &mut Vm, x: &[Value]) -> Res {
    let i = intl(vm)?;
    let f = vm.get_str(i.as_obj(), "%temporal")?;
    vm.call(f, i, x)
}
fn intl(vm: &mut Vm) -> Res {
    if let Some(o) = vm.intl {
        return Ok(Value::obj(o));
    }
    let f = vm.eval(include_str!("intl.js"), "native")?;
    let at = vm.func("zoneAt", 2, |vm, _, x| {
        let (n, t) = (vm.to_rust(arg(x, 0))?, vm.to_num(arg(x, 1))?);
        let Some((name, m)) = temporal::zone_minutes(&n, t) else { return Ok(Value::UNDEF) };
        let name = vm.str(&name);
        Ok(Value::obj(vm.new_array(vec![name, Value::num(m)])))
    });
    let names = vm.func("zoneNames", 0, |vm, _, _| {
        let v = temporal::tz::names().map(|n| vm.str(n)).collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    let v = vm.call(f, Value::UNDEF, &[Value::obj(at), Value::obj(names)])?;
    let o = v.as_obj();
    tag(vm, o, "Intl");
    vm.intl = Some(o);
    Ok(v)
}
/// Approximate root collation: letters by base form, then accents, then case.
pub fn compare(x: &str, y: &str) -> i32 {
    use unicode_normalization::UnicodeNormalization;
    let base = |s: &str| -> Vec<(u8, String)> {
        s.nfd()
            .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
            .map(|c| {
                (
                    if c.is_whitespace() {
                        0
                    } else if c.is_alphabetic() {
                        3
                    } else if c.is_numeric() {
                        2
                    } else {
                        1
                    },
                    c.to_lowercase().collect(),
                )
            })
            .collect()
    };
    let sw = |s: &str| -> String {
        s.nfc()
            .map(|c| if c.is_uppercase() { c.to_lowercase().next().unwrap() } else { c.to_uppercase().next().unwrap() })
            .collect()
    };
    let acc = |s: &str| -> String { s.nfd().collect::<String>().to_lowercase() };
    base(x).cmp(&base(y)).then_with(|| acc(x).cmp(&acc(y))).then_with(|| sw(x).cmp(&sw(y))) as i32
}
pub fn init(vm: &mut Vm) {
    let g = vm.global;
    let k = vm.intern("Intl");
    vm.accessor(
        g,
        k,
        Some(|vm, _, _| {
            let v = intl(vm)?;
            let g = vm.global;
            let k = vm.intern("Intl");
            vm.define(g, k, v, WC);
            Ok(v)
        }),
        Some(|vm, _, x| {
            let g = vm.global;
            let k = vm.intern("Intl");
            vm.define(g, k, arg(x, 0), WC);
            Ok(Value::UNDEF)
        }),
    );
}
