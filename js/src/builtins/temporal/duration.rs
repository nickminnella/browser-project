//! `Temporal.Duration`.
use super::relative::*;
use super::*;

const FIELDS: [(&str, usize); 10] = [
    ("days", 3),
    ("hours", 4),
    ("microseconds", 8),
    ("milliseconds", 7),
    ("minutes", 5),
    ("months", 1),
    ("nanoseconds", 9),
    ("seconds", 6),
    ("weeks", 2),
    ("years", 0),
];
/// Reads fields over those of `base`; at least one must be there.
fn read(vm: &mut Vm, o: Obj, base: Dur) -> Res<Dur> {
    let (mut d, mut any) = (base, false);
    for (n, i) in FIELDS {
        let v = vm.get_str(o, n)?;
        if !v.is_undef() {
            any = true;
            d.0[i] = integral(vm, v)?;
        }
    }
    if !any {
        return vm.type_err("The object has no duration fields");
    }
    d.check().thrown(vm)
}
pub fn to_duration(vm: &mut Vm, v: Value) -> Res<Dur> {
    if let Some(T::Duration(d)) = data(v) {
        return Ok(d);
    }
    if let Some(o) = v.to_obj() {
        return read(vm, o, Dur::default());
    }
    if !v.is_str() {
        return vm.type_err("A duration must be a string or an object");
    }
    parse::duration(&v.as_str().to_rust()).thrown(vm)
}
/// The `relativeTo` option.
fn relative_to(vm: &mut Vm, o: Opts) -> Res<Option<Origin>> {
    let Some(o) = o else { return Ok(None) };
    let v = vm.get_str(o, "relativeTo")?;
    if v.is_undef() {
        return Ok(None);
    }
    let day = |d: Date| Some(Origin::plain(d.at(Time::MIDNIGHT)));
    match data(v) {
        Some(T::Zoned(n, z)) => return Ok(Some(Origin::zoned(n, z))),
        Some(T::Date(d)) => return Ok(day(d)),
        Some(T::DateTime(d)) => return Ok(day(d.date)),
        _ => {}
    }
    let w = zoned::wall(vm, v, true, &mut |_| Ok((Pick::Compatible, OnOffset::Reject, true)))?;
    Ok(match w {
        zoned::Wall::Plain(d) => day(d.check().thrown(vm)?),
        zoned::Wall::Zoned(n, z) => Some(Origin::zoned(n, z)),
    })
}
fn add(vm: &mut Vm, t: Value, x: &[Value], sub: bool) -> Res {
    let a = this!(vm, t, Duration);
    let mut b = to_duration(vm, arg(x, 0))?;
    if sub {
        b = b.negate();
    }
    let largest = a.largest().min(b.largest());
    if largest.is_calendar() {
        return vm.range_err("Durations with years, months or weeks cannot be added; add them to a date");
    }
    let time = a.time_with_days().and_then(|a| Ok(a + b.time_with_days()?)).and_then(check_time).thrown(vm)?;
    let d = Span { time, ..Span::default() }.to_dur(largest).thrown(vm)?;
    new(vm, T::Duration(d))
}
fn round_to(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let d = this!(vm, t, Duration);
    let o = unit_or_options(vm, arg(x, 0), "smallestUnit")?;
    let largest = unit(vm, o, "largestUnit")?;
    let origin = relative_to(vm, o)?;
    let inc = increment(vm, o)?;
    let mode = rounding_mode(vm, o, Mode::HalfExpand)?;
    let small = unit(vm, o, "smallestUnit")?;
    let smallest = if small == UnitOpt::Missing { Unit::Ns } else { need_unit(vm, small, Unit::Year, Unit::Ns)? };
    if largest == UnitOpt::Missing && small == UnitOpt::Missing {
        return vm.range_err("smallestUnit or largestUnit is needed");
    }
    let largest = match largest {
        UnitOpt::Unit(u) => u,
        _ => d.largest().min(smallest),
    };
    if largest > smallest {
        return vm.range_err("smallestUnit must not be larger than largestUnit");
    }
    if let Some(max) = smallest.max_increment() {
        check_increment(vm, inc, max, false)?;
    }
    if inc > 1 && largest != smallest && smallest.is_date() {
        return vm.range_err("roundingIncrement needs largestUnit and smallestUnit to be the same here");
    }
    let opt = Diff { largest, smallest, inc, mode };
    let r = if let Some(o) = origin {
        let span = if o.zone.is_some() {
            d.span()
        } else {
            d.time_with_days().map(|time| Span { date: DateDur { d: 0, ..d.date() }, time })
        };
        let to = span.and_then(|s| o.add(s)).thrown(vm)?;
        let unit = if o.zone.is_some() && largest.is_date() { Unit::Hour } else { largest };
        o.rounded(to, opt).and_then(|s| s.to_dur(unit))
    } else {
        if largest.is_calendar() || d.largest().is_calendar() {
            return vm.range_err("Years, months and weeks need the option relativeTo");
        }
        d.time_with_days()
            .and_then(|t| check_time(round(t, inc * smallest.ns(), mode)))
            .and_then(|time| Span { time, ..Span::default() }.to_dur(largest))
    };
    let r = r.thrown(vm)?;
    new(vm, T::Duration(r))
}
fn total(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    let d = this!(vm, t, Duration);
    let o = unit_or_options(vm, arg(x, 0), "unit")?;
    let origin = relative_to(vm, o)?;
    let u = unit(vm, o, "unit")?;
    let u = need_unit(vm, u, Unit::Year, Unit::Ns)?;
    let r = if let Some(o) = origin {
        let span = if o.zone.is_some() {
            d.span()
        } else {
            d.time_with_days().map(|time| Span { date: DateDur { d: 0, ..d.date() }, time })
        };
        span.and_then(|s| o.add(s)).and_then(|to| o.total(to, u))
    } else {
        if u.is_calendar() || d.largest().is_calendar() {
            return vm.range_err("Years, months and weeks need the option relativeTo");
        }
        d.time_with_days().map(|t| ratio(t, u.ns()))
    };
    Ok(Value::num(r.thrown(vm)?))
}
fn compare(vm: &mut Vm, x: &[Value]) -> Res {
    let a = to_duration(vm, arg(x, 0))?;
    let b = to_duration(vm, arg(x, 1))?;
    let o = options(vm, arg(x, 2))?;
    let origin = relative_to(vm, o)?;
    if a == b {
        return Ok(Value::int(0));
    }
    let r = if let Some(Origin { ns, zone: Some(z), .. }) =
        origin.filter(|_| a.largest().is_date() || b.largest().is_date())
    {
        let end = |d: Dur| add_zoned(ns, z, d.span()?, true);
        end(a).and_then(|a| Ok(order(a, end(b)?)))
    } else if a.largest().is_calendar() || b.largest().is_calendar() {
        let Some(o) = origin else { return vm.range_err("Years, months and weeks need the option relativeTo") };
        let end = |d: Dur| {
            let date = d.date();
            let start = o.at.date.add(DateDur { d: 0, ..date }, true)?;
            add_days(d.time()?, start.days() - o.at.date.days() + date.d)
        };
        end(a).and_then(|a| Ok(order(a, end(b)?)))
    } else {
        a.time_with_days().and_then(|a| Ok(order(a, b.time_with_days()?)))
    };
    r.thrown(vm)
}
fn format(d: Dur, p: Precision) -> String {
    let f = d.0.map(f64::abs);
    let mut s = String::from(if d.sign() < 0 { "-P" } else { "P" });
    let part = |s: &mut String, i: usize, c: char| {
        if f[i] != 0.0 {
            s.push_str(&format!("{}{c}", f[i]));
        }
    };
    for (i, c) in ['Y', 'M', 'W', 'D'].into_iter().enumerate() {
        part(&mut s, i, c);
    }
    let mut t = String::new();
    part(&mut t, 4, 'H');
    part(&mut t, 5, 'M');
    let ns: i128 = (6..10).map(|i| f[i] as i128 * UNITS[i].0.ns()).sum();
    if ns != 0 || d.0[..6] == [0.0; 6] || p != Precision::Auto {
        t.push_str(&format!("{}{}S", ns / 1_000_000_000, format_fraction((ns % 1_000_000_000) as i64, p)));
    }
    if !t.is_empty() {
        s.push('T');
        s.push_str(&t);
    }
    s
}

pub fn init(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "Duration", 0, P::Duration, |vm, _, x| {
        let nt = need_new(vm)?;
        let mut d = Dur::default();
        for (i, v) in x.iter().take(10).enumerate() {
            if !v.is_undef() {
                d.0[i] = integral(vm, *v)?;
            }
        }
        make(vm, T::Duration(d), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let d = to_duration(vm, arg(x, 0))?;
        new(vm, T::Duration(d))
    });
    vm.method(c, "compare", 2, |vm, _, x| compare(vm, x));
    getters!(vm, p, Duration, |vm, d|
        "years": d.0[0],
        "months": d.0[1],
        "weeks": d.0[2],
        "days": d.0[3],
        "hours": d.0[4],
        "minutes": d.0[5],
        "seconds": d.0[6],
        "milliseconds": d.0[7],
        "microseconds": d.0[8],
        "nanoseconds": d.0[9],
        "sign": d.sign(),
        "blank": d.sign() == 0,
    );
    vm.method(p, "with", 1, |vm, t, x| {
        let d = this!(vm, t, Duration);
        let Some(o) = arg(x, 0).to_obj() else { return vm.type_err("The argument must be an object") };
        let d = read(vm, o, d)?;
        new(vm, T::Duration(d))
    });
    vm.method(p, "negated", 0, |vm, t, _| {
        let d = this!(vm, t, Duration);
        new(vm, T::Duration(d.negate()))
    });
    vm.method(p, "abs", 0, |vm, t, _| {
        let d = this!(vm, t, Duration);
        new(vm, T::Duration(Dur(d.0.map(f64::abs))))
    });
    vm.method(p, "add", 1, |vm, t, x| add(vm, t, x, false));
    vm.method(p, "subtract", 1, |vm, t, x| add(vm, t, x, true));
    vm.method(p, "round", 1, round_to);
    vm.method(p, "total", 1, total);
    vm.method(p, "toString", 0, |vm, t, x| {
        let d = this!(vm, t, Duration);
        let o = options(vm, arg(x, 0))?;
        let n = digits(vm, o)?;
        let mode = rounding_mode(vm, o, Mode::Trunc)?;
        let u = unit(vm, o, "smallestUnit")?;
        if u == UnitOpt::Unit(Unit::Minute) {
            return vm.range_err("smallestUnit must be seconds or smaller");
        }
        let s = show(vm, n, mode, u)?;
        if s.inc == 1 {
            return Ok(vm.str(&format(d, s.precision)));
        }
        let r = d.span().and_then(|x| {
            let time = check_time(round(x.time, s.inc, s.mode))?;
            Span { time, ..x }.to_dur(d.largest().min(Unit::Second))
        });
        let r = r.thrown(vm)?;
        Ok(vm.str(&format(r, s.precision)))
    });
    for n in ["toJSON", "toLocaleString"] {
        vm.method(p, n, 0, |vm, t, _| {
            let d = this!(vm, t, Duration);
            Ok(vm.str(&format(d, Precision::Auto)))
        });
    }
}
