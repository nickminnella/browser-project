//! `Temporal.Instant`.
use super::*;

pub fn to_instant(vm: &mut Vm, v: Value) -> Res<i128> {
    match data(v) {
        Some(T::Instant(n) | T::Zoned(n, _)) => return Ok(n),
        _ => {}
    }
    let s = vm.to_prim(v, "string")?;
    if !s.is_str() {
        return vm.type_err("An instant must be a string or a Temporal object");
    }
    let p = parse(&s.as_str().to_rust(), &[Goal::Instant]).thrown(vm)?;
    check_instant(p.datetime().utc() - p.offset.map_or(0, |o| o.ns) as i128).thrown(vm)
}
/// Difference of two instants as a duration.
pub fn between(a: i128, b: i128, d: Diff) -> R<Dur> {
    Span { time: round(b - a, d.inc * d.smallest.ns(), d.mode), ..Span::default() }.to_dur(d.largest)
}
/// A duration that can be added to an instant, in nanoseconds.
pub fn time_only(vm: &mut Vm, v: Value) -> Res<i128> {
    let d = duration::to_duration(vm, v)?;
    if d.0[..4] != [0.0; 4] {
        return vm.range_err("Instants cannot be moved by days or larger units");
    }
    d.time().thrown(vm)
}
/// Rounds a point in time to units that divide a day.
pub fn round_options_instant(vm: &mut Vm, v: Value) -> Res<(i128, Mode)> {
    let (u, inc, mode) = round_options(vm, v)?;
    if u == Unit::Day {
        return vm.range_err("Instants cannot be rounded to days");
    }
    check_increment(vm, inc, DAY_NS / u.ns(), true)?;
    Ok((inc * u.ns(), mode))
}
fn format(n: i128, zone: Option<Tz>, p: Precision) -> String {
    let t = zone.unwrap_or(tz::UTC).local(n);
    let o = match zone {
        Some(z) => zoned::short_offset(z.offset(n)),
        None => "Z".into(),
    };
    format!("{}T{}{o}", format_date(t.date), format_time(t.time, p))
}

pub fn init(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "Instant", 1, P::Instant, |vm, _, x| {
        let nt = need_new(vm)?;
        let n = big_ns(vm, arg(x, 0))?;
        make(vm, T::Instant(n), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let n = to_instant(vm, arg(x, 0))?;
        new(vm, T::Instant(n))
    });
    vm.method(c, "fromEpochMilliseconds", 1, |vm, _, x| {
        let n = vm.to_num(arg(x, 0))?;
        if !n.is_finite() || n.trunc() != n {
            return vm.range_err("Milliseconds must be a whole number");
        }
        new(vm, T::Instant((n.clamp(-1e16, 1e16) as i128) * 1_000_000))
    });
    vm.method(c, "fromEpochNanoseconds", 1, |vm, _, x| {
        let n = big_ns(vm, arg(x, 0))?;
        new(vm, T::Instant(n))
    });
    vm.method(c, "compare", 2, |vm, _, x| {
        let a = to_instant(vm, arg(x, 0))?;
        let b = to_instant(vm, arg(x, 1))?;
        Ok(order(a, b))
    });
    getters!(vm, p, Instant, |vm, n|
        "epochMilliseconds": n.div_euclid(1_000_000) as i64,
        "epochNanoseconds": BigInt::from(n),
    );
    vm.method(p, "add", 1, |vm, t, x| {
        let n = this!(vm, t, Instant);
        let d = time_only(vm, arg(x, 0))?;
        new(vm, T::Instant(n + d))
    });
    vm.method(p, "subtract", 1, |vm, t, x| {
        let n = this!(vm, t, Instant);
        let d = time_only(vm, arg(x, 0))?;
        new(vm, T::Instant(n - d))
    });
    fn diff(vm: &mut Vm, t: Value, x: &[Value], since: bool) -> Res {
        let n = this!(vm, t, Instant);
        let o = to_instant(vm, arg(x, 0))?;
        let d = difference(vm, arg(x, 1), since, Unit::Hour, Unit::Ns, Unit::Second)?;
        let r = between(n, o, d).thrown(vm)?;
        new(vm, T::Duration(if since { r.negate() } else { r }))
    }
    vm.method(p, "until", 1, |vm, t, x| diff(vm, t, x, false));
    vm.method(p, "since", 1, |vm, t, x| diff(vm, t, x, true));
    vm.method(p, "round", 1, |vm, t, x| {
        let n = this!(vm, t, Instant);
        let (inc, mode) = round_options_instant(vm, arg(x, 0))?;
        new(vm, T::Instant(round_instant(n, inc, mode)))
    });
    vm.method(p, "equals", 1, |vm, t, x| {
        let n = this!(vm, t, Instant);
        Ok(Value::bool(n == to_instant(vm, arg(x, 0))?))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let n = this!(vm, t, Instant);
        let o = options(vm, arg(x, 0))?;
        let d = digits(vm, o)?;
        let mode = rounding_mode(vm, o, Mode::Trunc)?;
        let u = unit(vm, o, "smallestUnit")?;
        let z = match o {
            Some(o) => vm.get_str(o, "timeZone")?,
            None => Value::UNDEF,
        };
        let show = show(vm, d, mode, u)?;
        let z = if z.is_undef() { None } else { Some(to_zone(vm, z)?) };
        let n = check_instant(round_instant(n, show.inc, show.mode)).thrown(vm)?;
        Ok(vm.str(&format(n, z, show.precision)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t, Instant);
        locale(vm, t, x)
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let n = this!(vm, t, Instant);
        Ok(vm.str(&format(n, None, Precision::Auto)))
    });
    vm.method(p, "toZonedDateTimeISO", 1, |vm, t, x| {
        let n = this!(vm, t, Instant);
        let z = to_zone(vm, arg(x, 0))?;
        new(vm, T::Zoned(n, z))
    });
}
