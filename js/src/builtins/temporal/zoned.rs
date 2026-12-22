//! `Temporal.ZonedDateTime`.
use super::relative::*;
use super::*;

pub enum Wall {
    Plain(Date),
    Zoned(i128, Tz),
}
/// Reads an object with fields or a string as a point in a time zone. Where
/// `plain` allows it, the time zone may be missing and only the date counts.
/// `opts` reads the options when it is their turn.
pub fn wall(
    vm: &mut Vm,
    v: Value,
    plain: bool,
    opts: &mut dyn FnMut(&mut Vm) -> Res<(Pick, OnOffset, bool)>,
) -> Res<Wall> {
    if let Some(o) = v.to_obj() {
        calendar_of(vm, o)?;
        let f = fields(vm, o, YEAR | MONTH | DAY | TIME | OFFSET | ZONE)?;
        if f.zone.is_none() && !plain {
            return vm.type_err("The time zone is missing");
        }
        let (pick, on, constrain) = opts(vm)?;
        let t = f.datetime(vm, constrain)?;
        let Some(z) = f.zone else { return Ok(Wall::Plain(t.date)) };
        let ns = resolve(z, t, f.offset.map(|o| parse::Offset { exact: true, ..o }), pick, on).thrown(vm)?;
        return Ok(Wall::Zoned(ns, z));
    }
    if !v.is_str() {
        return vm.type_err("A date must be a string or an object");
    }
    let goals: &[Goal] = if plain { &[Goal::Zoned, Goal::DateTime] } else { &[Goal::Zoned] };
    let p = parse(&v.as_str().to_rust(), goals).thrown(vm)?;
    let z = match &p.zone {
        Some(z) => Some(zone_name(vm, z)?),
        None => None,
    };
    check_calendar(vm, &p)?;
    let (pick, on, _) = opts(vm)?;
    let Some(z) = z else { return Ok(Wall::Plain(p.date())) };
    let t = p.datetime();
    let ns = if p.z {
        t.date.check().and_then(|_| check_instant(t.utc()))
    } else if p.time.is_none() {
        z.start_of_day(t.date)
    } else {
        resolve(z, t, p.offset, pick, on)
    };
    Ok(Wall::Zoned(ns.thrown(vm)?, z))
}
/// The instant of a local time that may come with an offset.
fn resolve(z: Tz, t: DateTime, o: Option<parse::Offset>, pick: Pick, on: OnOffset) -> R<i128> {
    let Some(o) = o.filter(|_| on != OnOffset::Ignore) else { return z.instant(t, pick) };
    if on == OnOffset::Use {
        return check_instant(t.utc() - o.ns as i128);
    }
    if t.date.days().abs() > 100_000_000 {
        return Err(LIMIT);
    }
    let v = z.instants(t)?;
    let utc = t.utc();
    for n in &v {
        let real = utc - n;
        // Offsets are often written without their seconds.
        if real == o.ns as i128 || !o.exact && round(real, 60_000_000_000, Mode::HalfExpand) == o.ns as i128 {
            return Ok(*n);
        }
    }
    if on == OnOffset::Reject {
        return Err("The offset does not fit the time zone");
    }
    z.choose(&v, t, pick)
}
fn read_options(vm: &mut Vm, v: Value, default: OnOffset) -> Res<(Pick, OnOffset, bool)> {
    let o = options(vm, v)?;
    let pick = disambiguation(vm, o)?;
    let on = on_offset(vm, o, default)?;
    Ok((pick, on, overflow(vm, o)?))
}
fn to_zoned(vm: &mut Vm, v: Value, opts: Value) -> Res<(i128, Tz)> {
    if let Some(T::Zoned(n, z)) = data(v) {
        read_options(vm, opts, OnOffset::Reject)?;
        return Ok((n, z));
    }
    match wall(vm, v, false, &mut |vm| read_options(vm, opts, OnOffset::Reject))? {
        Wall::Zoned(n, z) => Ok((n, z)),
        Wall::Plain(_) => unreachable!(),
    }
}
/// An offset as hours and minutes.
pub fn short_offset(ns: i64) -> String {
    tz::format_offset(round(ns as i128, 60_000_000_000, Mode::HalfExpand) as i64)
}
fn format(n: i128, z: Tz, p: Precision, cal: ShowCalendar, zone: Option<&str>, offset: bool) -> String {
    let t = z.local(n);
    let o = if offset { short_offset(z.offset(n)) } else { String::new() };
    let zone = zone.map_or(String::new(), |f| format!("[{f}{}]", z.id()));
    format!("{}T{}{o}{zone}{}", format_date(t.date), format_time(t.time, p), format_calendar(cal))
}
macro_rules! this {
    ($vm:expr, $t:expr) => {
        match data($t) {
            Some(T::Zoned(n, z)) => (n, z),
            _ => return $vm.type_err("this is not a Temporal.ZonedDateTime"),
        }
    };
}
fn day_length(n: i128, z: Tz) -> R<i128> {
    let d = z.local(n).date;
    Ok(z.start_of_day(d.add_days(1))? - z.start_of_day(d)?)
}

pub fn init(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "ZonedDateTime", 2, P::ZonedDateTime, |vm, _, x| {
        let nt = need_new(vm)?;
        let n = big_ns(vm, arg(x, 0))?;
        check_instant(n).thrown(vm)?;
        let z = arg(x, 1);
        if !z.is_str() {
            return vm.type_err("Time zone must be a string");
        }
        let z = zone_name(vm, &z.as_str().to_rust())?;
        calendar_arg(vm, arg(x, 2))?;
        make(vm, T::Zoned(n, z), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let (n, z) = to_zoned(vm, arg(x, 0), arg(x, 1))?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(c, "compare", 2, |vm, _, x| {
        let a = to_zoned(vm, arg(x, 0), Value::UNDEF)?;
        let b = to_zoned(vm, arg(x, 1), Value::UNDEF)?;
        Ok(order(a.0, b.0))
    });
    macro_rules! get {
        (|$vm:ident, $n:ident, $z:ident| $($name:literal: $e:expr),* $(,)?) => {
            $(vm.getter(p, $name, |$vm, t, _| { let ($n, $z) = this!($vm, t); Ok($e.into_value($vm)) });)*
        };
    }
    get!(|vm, n, z|
        "calendarId": { let _ = (n, z); "iso8601" },
        "timeZoneId": { let _ = n; z.id() },
        "era": { let _ = (n, z); Value::UNDEF },
        "eraYear": { let _ = (n, z); Value::UNDEF },
        "epochMilliseconds": { let _ = z; n.div_euclid(1_000_000) as i64 },
        "epochNanoseconds": { let _ = z; BigInt::from(n) },
        "hoursInDay": ratio(day_length(n, z).thrown(vm)?, Unit::Hour.ns()),
        "offsetNanoseconds": z.offset(n),
        "offset": tz::format_offset(z.offset(n)),
    );
    macro_rules! local {
        (|$d:ident| $($name:literal: $e:expr),* $(,)?) => {
            $(vm.getter(p, $name, |vm, t, _| { let (n, z) = this!(vm, t); let $d = z.local(n); Ok($e.into_value(vm)) });)*
        };
    }
    local!(|t|
        "year": t.date.y,
        "month": t.date.m,
        "monthCode": format!("M{:02}", t.date.m),
        "day": t.date.d,
        "hour": t.time.parts()[0],
        "minute": t.time.parts()[1],
        "second": t.time.parts()[2],
        "millisecond": t.time.parts()[3],
        "microsecond": t.time.parts()[4],
        "nanosecond": t.time.parts()[5],
        "dayOfWeek": t.date.weekday(),
        "dayOfYear": t.date.day_of_year(),
        "weekOfYear": t.date.week().0,
        "yearOfWeek": t.date.week().1,
        "daysInWeek": { let _ = t; 7i64 },
        "daysInMonth": days_in_month(t.date.y, t.date.m),
        "daysInYear": 365 + is_leap(t.date.y) as i64,
        "monthsInYear": { let _ = t; 12i64 },
        "inLeapYear": is_leap(t.date.y),
    );
    vm.method(p, "with", 1, |vm, t, x| {
        let (n, z) = this!(vm, t);
        let part = partial(vm, arg(x, 0), YEAR | MONTH | DAY | TIME | OFFSET)?;
        let (pick, on, constrain) = read_options(vm, arg(x, 1), OnOffset::Prefer)?;
        let t = z.local(n);
        let f = Fields {
            offset: Some(parse::Offset { ns: z.offset(n), exact: true }),
            ..Fields::from_time(t.time).merge(Fields::from_date(t.date))
        }
        .merge(part);
        let t = f.datetime(vm, constrain)?;
        let offset = f.offset.map(|o| parse::Offset { exact: true, ..o });
        let n = resolve(z, t, offset, pick, on).thrown(vm)?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(p, "withPlainTime", 0, |vm, t, x| {
        let (n, z) = this!(vm, t);
        let d = z.local(n).date;
        let r = if arg(x, 0).is_undef() {
            z.start_of_day(d)
        } else {
            let t = times::to_time(vm, x[0], Value::UNDEF)?;
            z.instant(d.at(t), Pick::Compatible)
        };
        let n = r.thrown(vm)?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(p, "withTimeZone", 1, |vm, t, x| {
        let (n, _) = this!(vm, t);
        let z = to_zone(vm, arg(x, 0))?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(p, "withCalendar", 1, |vm, t, x| {
        let (n, z) = this!(vm, t);
        to_calendar(vm, arg(x, 0))?;
        new(vm, T::Zoned(n, z))
    });
    fn add(vm: &mut Vm, t: Value, x: &[Value], sub: bool) -> Res {
        let (n, z) = this!(vm, t);
        let d = duration::to_duration(vm, arg(x, 0))?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let d = if sub { d.negate() } else { d };
        let n = d.span().and_then(|s| add_zoned(n, z, s, constrain)).thrown(vm)?;
        new(vm, T::Zoned(n, z))
    }
    vm.method(p, "add", 1, |vm, t, x| add(vm, t, x, false));
    vm.method(p, "subtract", 1, |vm, t, x| add(vm, t, x, true));
    fn diff(vm: &mut Vm, t: Value, x: &[Value], since: bool) -> Res {
        let (n, z) = this!(vm, t);
        let (o, oz) = to_zoned(vm, arg(x, 0), Value::UNDEF)?;
        let d = difference(vm, arg(x, 1), since, Unit::Year, Unit::Ns, Unit::Hour)?;
        let r = if !d.largest.is_date() {
            instant::between(n, o, d)
        } else if !z.same(oz) {
            Err("The time zones must be the same for days and larger units")
        } else if n == o {
            Ok(Dur::default())
        } else {
            Origin::zoned(n, z).rounded(o, d).and_then(|s| s.to_dur(Unit::Hour))
        };
        let r = r.thrown(vm)?;
        new(vm, T::Duration(if since { r.negate() } else { r }))
    }
    vm.method(p, "until", 1, |vm, t, x| diff(vm, t, x, false));
    vm.method(p, "since", 1, |vm, t, x| diff(vm, t, x, true));
    vm.method(p, "round", 1, |vm, t, x| {
        let (n, z) = this!(vm, t);
        let (step, mode) = times::round_step(vm, arg(x, 0))?;
        let t = z.local(n);
        let r = if step == DAY_NS {
            // Days may be longer or shorter than 24 hours.
            day_length(n, z).and_then(|len| {
                let start = z.start_of_day(t.date)?;
                // Clocks set back past midnight can lead to times after the end.
                Ok(start + round((n - start).min(len - 1), len, mode))
            })
        } else {
            t.round(step, mode).and_then(|t| {
                let o = parse::Offset { ns: z.offset(n), exact: true };
                resolve(z, t, Some(o), Pick::Compatible, OnOffset::Prefer)
            })
        };
        let n = r.thrown(vm)?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(p, "equals", 1, |vm, t, x| {
        let (n, z) = this!(vm, t);
        let (o, oz) = to_zoned(vm, arg(x, 0), Value::UNDEF)?;
        Ok(Value::bool(n == o && z.same(oz)))
    });
    vm.method(p, "startOfDay", 0, |vm, t, _| {
        let (n, z) = this!(vm, t);
        let n = z.start_of_day(z.local(n).date).thrown(vm)?;
        new(vm, T::Zoned(n, z))
    });
    vm.method(p, "getTimeZoneTransition", 1, |vm, t, x| {
        let (n, z) = this!(vm, t);
        let o = unit_or_options(vm, arg(x, 0), "direction")?;
        let next = direction(vm, o)?;
        match z.change(n, next) {
            Some(n) => new(vm, T::Zoned(n, z)),
            None => Ok(Value::NULL),
        }
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let (n, z) = this!(vm, t);
        let o = options(vm, arg(x, 0))?;
        let cal = show_calendar(vm, o)?;
        let d = digits(vm, o)?;
        let offset = show_offset(vm, o)?;
        let mode = rounding_mode(vm, o, Mode::Trunc)?;
        let u = unit(vm, o, "smallestUnit")?;
        let zone = show_zone(vm, o)?;
        let s = show(vm, d, mode, u)?;
        let n = check_instant(round_instant(n, s.inc, s.mode)).thrown(vm)?;
        Ok(vm.str(&format(n, z, s.precision, cal, zone, offset)))
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let (n, z) = this!(vm, t);
        Ok(vm.str(&format(n, z, Precision::Auto, ShowCalendar::Auto, Some(""), true)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t);
        locale(vm, t, x)
    });
    vm.method(p, "toInstant", 0, |vm, t, _| {
        let (n, _) = this!(vm, t);
        new(vm, T::Instant(n))
    });
    vm.method(p, "toPlainDate", 0, |vm, t, _| {
        let (n, z) = this!(vm, t);
        new(vm, T::Date(z.local(n).date))
    });
    vm.method(p, "toPlainTime", 0, |vm, t, _| {
        let (n, z) = this!(vm, t);
        new(vm, T::Time(z.local(n).time))
    });
    vm.method(p, "toPlainDateTime", 0, |vm, t, _| {
        let (n, z) = this!(vm, t);
        new(vm, T::DateTime(z.local(n)))
    });
}
