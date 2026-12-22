//! `Temporal.PlainTime` and `Temporal.PlainDateTime`.
use super::relative::*;
use super::*;

pub fn to_time(vm: &mut Vm, v: Value, opts: Value) -> Res<Time> {
    if let Some(o) = v.to_obj() {
        let t = match data(v) {
            Some(T::Time(t)) => t,
            Some(T::DateTime(t)) => t.time,
            Some(T::Zoned(n, z)) => z.local(n).time,
            _ => {
                let f = time_fields(vm, o)?;
                let constrain = overflow_of(vm, opts)?;
                return f.clock(vm, constrain);
            }
        };
        overflow_of(vm, opts)?;
        return Ok(t);
    }
    if !v.is_str() {
        return vm.type_err("A time must be a string or an object");
    }
    let p = parse(&v.as_str().to_rust(), &[Goal::Time]).thrown(vm)?;
    overflow_of(vm, opts)?;
    Ok(p.time.unwrap())
}
/// A time argument where leaving it out means midnight.
pub fn time_or_midnight(vm: &mut Vm, v: Value) -> Res<Time> {
    if v.is_undef() {
        return Ok(Time::MIDNIGHT);
    }
    to_time(vm, v, Value::UNDEF)
}
fn to_datetime(vm: &mut Vm, v: Value, opts: Value) -> Res<DateTime> {
    if let Some(o) = v.to_obj() {
        let t = match data(v) {
            Some(T::DateTime(t)) => t,
            Some(T::Date(d)) => d.at(Time::MIDNIGHT),
            Some(T::Zoned(n, z)) => z.local(n),
            _ => {
                calendar_of(vm, o)?;
                let f = fields(vm, o, YEAR | MONTH | DAY | TIME)?;
                let constrain = overflow_of(vm, opts)?;
                return f.datetime(vm, constrain)?.check().thrown(vm);
            }
        };
        overflow_of(vm, opts)?;
        return t.check().thrown(vm);
    }
    if !v.is_str() {
        return vm.type_err("A date and time must be a string or an object");
    }
    let p = parse(&v.as_str().to_rust(), &[Goal::DateTime]).thrown(vm)?;
    check_calendar(vm, &p)?;
    overflow_of(vm, opts)?;
    p.datetime().check().thrown(vm)
}
/// The step and mode of `round` for types with a date, in nanoseconds.
pub fn round_step(vm: &mut Vm, v: Value) -> Res<(i128, Mode)> {
    let (u, inc, mode) = round_options(vm, v)?;
    match u.max_increment() {
        Some(max) => check_increment(vm, inc, max, false)?,
        None => check_increment(vm, inc, 1, true)?,
    }
    Ok((inc * u.ns(), mode))
}
/// Up to six optional clock fields of a constructor.
fn clock_args(vm: &mut Vm, x: &[Value]) -> Res<[f64; 6]> {
    let mut f = [0.0; 6];
    for (i, v) in x.iter().take(6).enumerate() {
        if !v.is_undef() {
            f[i] = integer(vm, *v)?;
        }
    }
    Ok(f)
}
fn format(t: DateTime, p: Precision, cal: ShowCalendar) -> String {
    format!("{}T{}{}", format_date(t.date), format_time(t.time, p), format_calendar(cal))
}

fn init_time(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "PlainTime", 0, P::PlainTime, |vm, _, x| {
        let nt = need_new(vm)?;
        let f = clock_args(vm, x)?;
        let t = Time::regulate(f, false).thrown(vm)?;
        make(vm, T::Time(t), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let t = to_time(vm, arg(x, 0), arg(x, 1))?;
        new(vm, T::Time(t))
    });
    vm.method(c, "compare", 2, |vm, _, x| {
        let a = to_time(vm, arg(x, 0), Value::UNDEF)?;
        let b = to_time(vm, arg(x, 1), Value::UNDEF)?;
        Ok(order(a, b))
    });
    getters!(vm, p, Time, |vm, t|
        "hour": t.parts()[0],
        "minute": t.parts()[1],
        "second": t.parts()[2],
        "millisecond": t.parts()[3],
        "microsecond": t.parts()[4],
        "nanosecond": t.parts()[5],
    );
    fn add(vm: &mut Vm, t: Value, x: &[Value], sub: bool) -> Res {
        let t = this!(vm, t, Time);
        let d = duration::to_duration(vm, arg(x, 0))?.time().thrown(vm)?;
        new(vm, T::Time(t.add(if sub { -d } else { d }).0))
    }
    vm.method(p, "add", 1, |vm, t, x| add(vm, t, x, false));
    vm.method(p, "subtract", 1, |vm, t, x| add(vm, t, x, true));
    vm.method(p, "with", 1, |vm, t, x| {
        let t = this!(vm, t, Time);
        let f = partial(vm, arg(x, 0), TIME)?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let t = Fields::from_time(t).merge(f).clock(vm, constrain)?;
        new(vm, T::Time(t))
    });
    fn diff(vm: &mut Vm, t: Value, x: &[Value], since: bool) -> Res {
        let t = this!(vm, t, Time);
        let o = to_time(vm, arg(x, 0), Value::UNDEF)?;
        let d = difference(vm, arg(x, 1), since, Unit::Hour, Unit::Ns, Unit::Hour)?;
        let r = instant::between(t.0 as i128, o.0 as i128, d).thrown(vm)?;
        new(vm, T::Duration(if since { r.negate() } else { r }))
    }
    vm.method(p, "until", 1, |vm, t, x| diff(vm, t, x, false));
    vm.method(p, "since", 1, |vm, t, x| diff(vm, t, x, true));
    vm.method(p, "round", 1, |vm, t, x| {
        let t = this!(vm, t, Time);
        let (step, mode) = round_step(vm, arg(x, 0))?;
        if step == DAY_NS {
            return vm.range_err("Times cannot be rounded to days");
        }
        new(vm, T::Time(Time(0).add(round(t.0 as i128, step, mode)).0))
    });
    vm.method(p, "equals", 1, |vm, t, x| {
        let t = this!(vm, t, Time);
        Ok(Value::bool(t == to_time(vm, arg(x, 0), Value::UNDEF)?))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let t = this!(vm, t, Time);
        let s = show_options(vm, arg(x, 0))?;
        let t = Time(0).add(round(t.0 as i128, s.inc, s.mode)).0;
        Ok(vm.str(&format_time(t, s.precision)))
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let t = this!(vm, t, Time);
        Ok(vm.str(&format_time(t, Precision::Auto)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t, Time);
        locale(vm, t, x)
    });
}

pub fn init(vm: &mut Vm, ns: Obj) {
    init_time(vm, ns);
    let (c, p) = class(vm, ns, "PlainDateTime", 3, P::PlainDateTime, |vm, _, x| {
        let nt = need_new(vm)?;
        let (y, m, d) = (integer(vm, arg(x, 0))?, integer(vm, arg(x, 1))?, integer(vm, arg(x, 2))?);
        let t = clock_args(vm, x.get(3..).unwrap_or(&[]))?;
        calendar_arg(vm, arg(x, 9))?;
        let d = Date::regulate(to_int(y), to_int(m), to_int(d), false).thrown(vm)?;
        let t = Time::regulate(t, false).thrown(vm)?;
        make(vm, T::DateTime(d.at(t)), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let t = to_datetime(vm, arg(x, 0), arg(x, 1))?;
        new(vm, T::DateTime(t))
    });
    vm.method(c, "compare", 2, |vm, _, x| {
        let a = to_datetime(vm, arg(x, 0), Value::UNDEF)?;
        let b = to_datetime(vm, arg(x, 1), Value::UNDEF)?;
        Ok(order(a, b))
    });
    dates::date_getters!(vm, p, DateTime, |t| t.date);
    getters!(vm, p, DateTime, |vm, t|
        "hour": t.time.parts()[0],
        "minute": t.time.parts()[1],
        "second": t.time.parts()[2],
        "millisecond": t.time.parts()[3],
        "microsecond": t.time.parts()[4],
        "nanosecond": t.time.parts()[5],
    );
    vm.method(p, "with", 1, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        let f = partial(vm, arg(x, 0), YEAR | MONTH | DAY | TIME)?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let t = Fields::from_time(t.time).merge(Fields::from_date(t.date)).merge(f).datetime(vm, constrain)?;
        new(vm, T::DateTime(t))
    });
    vm.method(p, "withPlainTime", 0, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        let time = time_or_midnight(vm, arg(x, 0))?;
        new(vm, T::DateTime(t.date.at(time)))
    });
    vm.method(p, "withCalendar", 1, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        to_calendar(vm, arg(x, 0))?;
        new(vm, T::DateTime(t))
    });
    fn add(vm: &mut Vm, t: Value, x: &[Value], sub: bool) -> Res {
        let t = this!(vm, t, DateTime);
        let d = duration::to_duration(vm, arg(x, 0))?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let d = if sub { d.negate() } else { d };
        let r = d.time_with_days().and_then(|ns| {
            let (time, days) = t.time.add(ns);
            Ok(t.date.add(DateDur { d: days, ..d.date() }, constrain)?.at(time))
        });
        let t = r.thrown(vm)?;
        new(vm, T::DateTime(t))
    }
    vm.method(p, "add", 1, |vm, t, x| add(vm, t, x, false));
    vm.method(p, "subtract", 1, |vm, t, x| add(vm, t, x, true));
    fn diff(vm: &mut Vm, t: Value, x: &[Value], since: bool) -> Res {
        let t = this!(vm, t, DateTime);
        let o = to_datetime(vm, arg(x, 0), Value::UNDEF)?;
        let d = difference(vm, arg(x, 1), since, Unit::Year, Unit::Ns, Unit::Day)?;
        let r = Origin::plain(t).rounded(o.utc(), d).and_then(|s| s.to_dur(d.largest)).thrown(vm)?;
        new(vm, T::Duration(if since { r.negate() } else { r }))
    }
    vm.method(p, "until", 1, |vm, t, x| diff(vm, t, x, false));
    vm.method(p, "since", 1, |vm, t, x| diff(vm, t, x, true));
    vm.method(p, "round", 1, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        let (step, mode) = round_step(vm, arg(x, 0))?;
        let t = t.round(step, mode).thrown(vm)?;
        new(vm, T::DateTime(t))
    });
    vm.method(p, "equals", 1, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        Ok(Value::bool(t == to_datetime(vm, arg(x, 0), Value::UNDEF)?))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        let o = options(vm, arg(x, 0))?;
        let cal = show_calendar(vm, o)?;
        let s = show_options(vm, arg(x, 0))?;
        let t = t.round(s.inc, s.mode).thrown(vm)?;
        Ok(vm.str(&format(t, s.precision, cal)))
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let t = this!(vm, t, DateTime);
        Ok(vm.str(&format(t, Precision::Auto, ShowCalendar::Auto)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t, DateTime);
        locale(vm, t, x)
    });
    vm.method(p, "toZonedDateTime", 1, |vm, t, x| {
        let t = this!(vm, t, DateTime);
        let z = to_zone(vm, arg(x, 0))?;
        let o = options(vm, arg(x, 1))?;
        let pick = disambiguation(vm, o)?;
        let n = z.instant(t, pick).thrown(vm)?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(p, "toPlainDate", 0, |vm, t, _| {
        let t = this!(vm, t, DateTime);
        new(vm, T::Date(t.date))
    });
    vm.method(p, "toPlainTime", 0, |vm, t, _| {
        let t = this!(vm, t, DateTime);
        new(vm, T::Time(t.time))
    });
}
