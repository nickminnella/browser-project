//! `Temporal.PlainDate`, `Temporal.PlainYearMonth` and `Temporal.PlainMonthDay`.
use super::relative::*;
use super::*;

/// Getters of everything that has a whole date.
macro_rules! date_getters {
    ($vm:ident, $p:expr, $k:ident, |$t:ident| $e:expr) => {
        getters!($vm, $p, $k, |vm, $t|
            "calendarId": "iso8601",
            "era": Value::UNDEF,
            "eraYear": Value::UNDEF,
            "year": $e.y,
            "month": $e.m,
            "monthCode": format!("M{:02}", $e.m),
            "day": $e.d,
            "dayOfWeek": $e.weekday(),
            "dayOfYear": $e.day_of_year(),
            "weekOfYear": $e.week().0,
            "yearOfWeek": $e.week().1,
            "daysInWeek": 7i64,
            "daysInMonth": days_in_month($e.y, $e.m),
            "daysInYear": 365 + is_leap($e.y) as i64,
            "monthsInYear": 12i64,
            "inLeapYear": is_leap($e.y),
        )
    };
}
pub(super) use date_getters;

fn to_date(vm: &mut Vm, v: Value, opts: Value) -> Res<Date> {
    if let Some(o) = v.to_obj() {
        let d = match data(v) {
            Some(T::Date(d)) => d,
            Some(T::DateTime(t)) => t.date,
            Some(T::Zoned(n, z)) => z.local(n).date,
            _ => {
                calendar_of(vm, o)?;
                let f = fields(vm, o, YEAR | MONTH | DAY)?;
                let constrain = overflow_of(vm, opts)?;
                return f.date(vm, constrain);
            }
        };
        overflow_of(vm, opts)?;
        return Ok(d);
    }
    if !v.is_str() {
        return vm.type_err("A date must be a string or an object");
    }
    let p = parse(&v.as_str().to_rust(), &[Goal::DateTime]).thrown(vm)?;
    check_calendar(vm, &p)?;
    overflow_of(vm, opts)?;
    p.date().check().thrown(vm)
}
fn to_year_month(vm: &mut Vm, v: Value, opts: Value) -> Res<Date> {
    if let Some(o) = v.to_obj() {
        if let Some(T::YearMonth(d)) = data(v) {
            overflow_of(vm, opts)?;
            return Ok(d);
        }
        calendar_of(vm, o)?;
        let f = fields(vm, o, YEAR | MONTH)?;
        let constrain = overflow_of(vm, opts)?;
        return f.year_month(vm, constrain);
    }
    if !v.is_str() {
        return vm.type_err("A month must be a string or an object");
    }
    let p = parse(&v.as_str().to_rust(), &[Goal::YearMonth]).thrown(vm)?;
    check_calendar(vm, &p)?;
    overflow_of(vm, opts)?;
    Date { d: 1, ..p.date() }.check_month().thrown(vm)
}
fn to_month_day(vm: &mut Vm, v: Value, opts: Value) -> Res<Date> {
    if let Some(o) = v.to_obj() {
        if let Some(T::MonthDay(d)) = data(v) {
            overflow_of(vm, opts)?;
            return Ok(d);
        }
        calendar_of(vm, o)?;
        let f = fields(vm, o, YEAR | MONTH | DAY)?;
        let constrain = overflow_of(vm, opts)?;
        return f.month_day(vm, constrain);
    }
    if !v.is_str() {
        return vm.type_err("A month and day must be a string or an object");
    }
    let p = parse(&v.as_str().to_rust(), &[Goal::MonthDay]).thrown(vm)?;
    check_calendar(vm, &p)?;
    overflow_of(vm, opts)?;
    Ok(Date { y: 1972, ..p.date() })
}
/// The three numbers of a constructor, which must name a real date.
fn exact(vm: &mut Vm, y: f64, m: f64, d: f64) -> Res<Date> {
    Date::regulate(to_int(y), to_int(m), to_int(d), false).thrown(vm)
}

fn init_date(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "PlainDate", 3, P::PlainDate, |vm, _, x| {
        let nt = need_new(vm)?;
        let (y, m, d) = (integer(vm, arg(x, 0))?, integer(vm, arg(x, 1))?, integer(vm, arg(x, 2))?);
        calendar_arg(vm, arg(x, 3))?;
        let d = exact(vm, y, m, d)?;
        make(vm, T::Date(d), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let d = to_date(vm, arg(x, 0), arg(x, 1))?;
        new(vm, T::Date(d))
    });
    vm.method(c, "compare", 2, |vm, _, x| {
        let a = to_date(vm, arg(x, 0), Value::UNDEF)?;
        let b = to_date(vm, arg(x, 1), Value::UNDEF)?;
        Ok(order(a, b))
    });
    date_getters!(vm, p, Date, |d| d);
    vm.method(p, "with", 1, |vm, t, x| {
        let d = this!(vm, t, Date);
        let f = partial(vm, arg(x, 0), YEAR | MONTH | DAY)?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let d = Fields::from_date(d).merge(f).date(vm, constrain)?;
        new(vm, T::Date(d))
    });
    vm.method(p, "withCalendar", 1, |vm, t, x| {
        let d = this!(vm, t, Date);
        to_calendar(vm, arg(x, 0))?;
        new(vm, T::Date(d))
    });
    fn add(vm: &mut Vm, t: Value, x: &[Value], sub: bool) -> Res {
        let d = this!(vm, t, Date);
        let n = duration::to_duration(vm, arg(x, 0))?;
        let n = if sub { n.negate() } else { n }.whole_days().thrown(vm)?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let d = d.add(n, constrain).thrown(vm)?;
        new(vm, T::Date(d))
    }
    vm.method(p, "add", 1, |vm, t, x| add(vm, t, x, false));
    vm.method(p, "subtract", 1, |vm, t, x| add(vm, t, x, true));
    fn diff(vm: &mut Vm, t: Value, x: &[Value], since: bool) -> Res {
        let a = this!(vm, t, Date);
        let b = to_date(vm, arg(x, 0), Value::UNDEF)?;
        let d = difference(vm, arg(x, 1), since, Unit::Year, Unit::Day, Unit::Day)?;
        between(vm, a, b, d, Unit::Day, since)
    }
    vm.method(p, "until", 1, |vm, t, x| diff(vm, t, x, false));
    vm.method(p, "since", 1, |vm, t, x| diff(vm, t, x, true));
    vm.method(p, "equals", 1, |vm, t, x| {
        let d = this!(vm, t, Date);
        Ok(Value::bool(d == to_date(vm, arg(x, 0), Value::UNDEF)?))
    });
    vm.method(p, "toPlainDateTime", 0, |vm, t, x| {
        let d = this!(vm, t, Date);
        let time = times::time_or_midnight(vm, arg(x, 0))?;
        new(vm, T::DateTime(d.at(time)))
    });
    vm.method(p, "toZonedDateTime", 1, |vm, t, x| {
        let d = this!(vm, t, Date);
        let v = arg(x, 0);
        let (mut zone, mut time) = (v, Value::UNDEF);
        if let Some(o) = v.to_obj().filter(|_| !matches!(data(v), Some(T::Zoned(..)))) {
            let z = vm.get_str(o, "timeZone")?;
            if !z.is_undef() {
                zone = z;
                let z = to_zone(vm, zone)?;
                time = vm.get_str(o, "plainTime")?;
                return at_time(vm, d, z, time);
            }
        }
        let z = to_zone(vm, zone)?;
        at_time(vm, d, z, time)
    });
    fn at_time(vm: &mut Vm, d: Date, z: Tz, time: Value) -> Res {
        let n = if time.is_undef() {
            z.start_of_day(d)
        } else {
            let t = d.at(times::to_time(vm, time, Value::UNDEF)?);
            t.check().and_then(|t| z.instant(t, Pick::Compatible))
        };
        let n = n.thrown(vm)?;
        new(vm, T::Zoned(n, z))
    }
    vm.method(p, "toPlainYearMonth", 0, |vm, t, _| {
        let d = this!(vm, t, Date);
        new(vm, T::YearMonth(Date { d: 1, ..d }))
    });
    vm.method(p, "toPlainMonthDay", 0, |vm, t, _| {
        let d = this!(vm, t, Date);
        new(vm, T::MonthDay(Date { y: 1972, ..d }))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let d = this!(vm, t, Date);
        let o = options(vm, arg(x, 0))?;
        let cal = show_calendar(vm, o)?;
        Ok(vm.str(&(format_date(d) + format_calendar(cal))))
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let d = this!(vm, t, Date);
        Ok(vm.str(&format_date(d)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t, Date);
        locale(vm, t, x)
    });
}
/// The rounded calendar distance between two dates as an object. Distances in
/// units of `least` need no rounding.
fn between(vm: &mut Vm, a: Date, b: Date, d: Diff, least: Unit, since: bool) -> Res {
    let r = (|| {
        let s = Span { date: a.until(b, d.largest), time: 0 };
        if a == b || d.smallest == least && d.inc == 1 {
            return s.to_dur(Unit::Day);
        }
        let (a, b) = (a.at(Time::MIDNIGHT), b.at(Time::MIDNIGHT));
        Origin::plain(a).round(s, b.utc(), d)?.to_dur(Unit::Day)
    })();
    let r = r.thrown(vm)?;
    new(vm, T::Duration(if since { r.negate() } else { r }))
}

fn format_month(d: Date, cal: ShowCalendar) -> String {
    let day = if matches!(cal, ShowCalendar::Always | ShowCalendar::Critical) {
        format!("-{:02}", d.d)
    } else {
        String::new()
    };
    format!("{}-{:02}{day}{}", format_year(d.y), d.m, format_calendar(cal))
}
fn init_year_month(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "PlainYearMonth", 2, P::PlainYearMonth, |vm, _, x| {
        let nt = need_new(vm)?;
        let (y, m) = (integer(vm, arg(x, 0))?, integer(vm, arg(x, 1))?);
        calendar_arg(vm, arg(x, 2))?;
        let d = if arg(x, 3).is_undef() { 1.0 } else { integer(vm, x[3])? };
        let d = exact(vm, y, m, d)?;
        make(vm, T::YearMonth(d), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let d = to_year_month(vm, arg(x, 0), arg(x, 1))?;
        new(vm, T::YearMonth(d))
    });
    vm.method(c, "compare", 2, |vm, _, x| {
        let a = to_year_month(vm, arg(x, 0), Value::UNDEF)?;
        let b = to_year_month(vm, arg(x, 1), Value::UNDEF)?;
        Ok(order(a, b))
    });
    getters!(vm, p, YearMonth, |vm, d|
        "calendarId": "iso8601",
        "era": Value::UNDEF,
        "eraYear": Value::UNDEF,
        "year": d.y,
        "month": d.m,
        "monthCode": format!("M{:02}", d.m),
        "daysInMonth": days_in_month(d.y, d.m),
        "daysInYear": 365 + is_leap(d.y) as i64,
        "monthsInYear": 12i64,
        "inLeapYear": is_leap(d.y),
    );
    vm.method(p, "with", 1, |vm, t, x| {
        let d = this!(vm, t, YearMonth);
        let f = partial(vm, arg(x, 0), YEAR | MONTH)?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let d = Fields::from_date(d).merge(f).year_month(vm, constrain)?;
        new(vm, T::YearMonth(d))
    });
    fn add(vm: &mut Vm, t: Value, x: &[Value], sub: bool) -> Res {
        let d = this!(vm, t, YearMonth);
        let n = duration::to_duration(vm, arg(x, 0))?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        if n.largest() > Unit::Month && n.sign() != 0 || n.0[2..] != [0.0; 8] {
            return vm.range_err("Months can only be moved by years and months");
        }
        let n = if sub { n.negate() } else { n }.date();
        let d = Date { d: 1, ..d }.check().and_then(|d| d.add(n, constrain)).thrown(vm)?;
        new(vm, T::YearMonth(d))
    }
    vm.method(p, "add", 1, |vm, t, x| add(vm, t, x, false));
    vm.method(p, "subtract", 1, |vm, t, x| add(vm, t, x, true));
    fn diff(vm: &mut Vm, t: Value, x: &[Value], since: bool) -> Res {
        let a = this!(vm, t, YearMonth);
        let b = to_year_month(vm, arg(x, 0), Value::UNDEF)?;
        let d = difference(vm, arg(x, 1), since, Unit::Year, Unit::Month, Unit::Year)?;
        if a == b {
            return new(vm, T::Duration(Dur::default()));
        }
        let a = Date { d: 1, ..a }.check().thrown(vm)?;
        let b = Date { d: 1, ..b }.check().thrown(vm)?;
        between(vm, a, b, d, Unit::Month, since)
    }
    vm.method(p, "until", 1, |vm, t, x| diff(vm, t, x, false));
    vm.method(p, "since", 1, |vm, t, x| diff(vm, t, x, true));
    vm.method(p, "equals", 1, |vm, t, x| {
        let d = this!(vm, t, YearMonth);
        Ok(Value::bool(d == to_year_month(vm, arg(x, 0), Value::UNDEF)?))
    });
    vm.method(p, "toPlainDate", 1, |vm, t, x| {
        let d = this!(vm, t, YearMonth);
        let Some(o) = arg(x, 0).to_obj() else { return vm.type_err("The argument must be an object with a day") };
        let f = fields(vm, o, DAY)?;
        let d = Fields { day: f.day, ..Fields::from_date(d) }.date(vm, true)?;
        new(vm, T::Date(d))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let d = this!(vm, t, YearMonth);
        let o = options(vm, arg(x, 0))?;
        let cal = show_calendar(vm, o)?;
        Ok(vm.str(&format_month(d, cal)))
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let d = this!(vm, t, YearMonth);
        Ok(vm.str(&format_month(d, ShowCalendar::Auto)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t, YearMonth);
        locale(vm, t, x)
    });
}

fn format_day(d: Date, cal: ShowCalendar) -> String {
    let year = if matches!(cal, ShowCalendar::Always | ShowCalendar::Critical) {
        format_year(d.y) + "-"
    } else {
        String::new()
    };
    format!("{year}{:02}-{:02}{}", d.m, d.d, format_calendar(cal))
}
fn init_month_day(vm: &mut Vm, ns: Obj) {
    let (c, p) = class(vm, ns, "PlainMonthDay", 2, P::PlainMonthDay, |vm, _, x| {
        let nt = need_new(vm)?;
        let (m, d) = (integer(vm, arg(x, 0))?, integer(vm, arg(x, 1))?);
        calendar_arg(vm, arg(x, 2))?;
        let y = if arg(x, 3).is_undef() { 1972.0 } else { integer(vm, x[3])? };
        let d = exact(vm, y, m, d)?;
        make(vm, T::MonthDay(d), nt)
    });
    vm.method(c, "from", 1, |vm, _, x| {
        let d = to_month_day(vm, arg(x, 0), arg(x, 1))?;
        new(vm, T::MonthDay(d))
    });
    getters!(vm, p, MonthDay, |vm, d|
        "calendarId": "iso8601",
        "monthCode": format!("M{:02}", d.m),
        "day": d.d,
    );
    vm.method(p, "with", 1, |vm, t, x| {
        let d = this!(vm, t, MonthDay);
        let f = partial(vm, arg(x, 0), YEAR | MONTH | DAY)?;
        let constrain = overflow_of(vm, arg(x, 1))?;
        let d = Fields { year: None, ..Fields::from_date(d) }.merge(f).month_day(vm, constrain)?;
        new(vm, T::MonthDay(d))
    });
    vm.method(p, "equals", 1, |vm, t, x| {
        let d = this!(vm, t, MonthDay);
        Ok(Value::bool(d == to_month_day(vm, arg(x, 0), Value::UNDEF)?))
    });
    vm.method(p, "toPlainDate", 1, |vm, t, x| {
        let d = this!(vm, t, MonthDay);
        let Some(o) = arg(x, 0).to_obj() else { return vm.type_err("The argument must be an object with a year") };
        let f = fields(vm, o, YEAR)?;
        let d = Fields { year: f.year, ..Fields::from_date(d) }.date(vm, true)?;
        new(vm, T::Date(d))
    });
    vm.method(p, "toString", 0, |vm, t, x| {
        let d = this!(vm, t, MonthDay);
        let o = options(vm, arg(x, 0))?;
        let cal = show_calendar(vm, o)?;
        Ok(vm.str(&format_day(d, cal)))
    });
    vm.method(p, "toJSON", 0, |vm, t, _| {
        let d = this!(vm, t, MonthDay);
        Ok(vm.str(&format_day(d, ShowCalendar::Auto)))
    });
    vm.method(p, "toLocaleString", 0, |vm, t, x| {
        this!(vm, t, MonthDay);
        locale(vm, t, x)
    });
}
pub fn init(vm: &mut Vm, ns: Obj) {
    init_date(vm, ns);
    init_year_month(vm, ns);
    init_month_day(vm, ns);
}
