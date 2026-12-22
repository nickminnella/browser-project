//! Reading of option objects and of objects with calendar fields.
use super::*;

pub type Opts = Option<Obj>;

pub fn options(vm: &mut Vm, v: Value) -> Res<Opts> {
    if v.is_undef() {
        return Ok(None);
    }
    match v.to_obj() {
        Some(o) => Ok(Some(o)),
        None => vm.type_err("Options must be an object"),
    }
}
/// Options of `round` and `total`, where a string names the unit.
pub fn unit_or_options(vm: &mut Vm, v: Value, key: &str) -> Res<Opts> {
    if v.is_str() {
        let o = vm.new_obj_with(None, Class::Object, Internal::None);
        let k = vm.intern(key);
        vm.define(o, k, v, WEC);
        return Ok(Some(o));
    }
    if v.is_undef() {
        return vm.type_err("A unit or an options object is needed");
    }
    options(vm, v)
}
fn string(vm: &mut Vm, o: Opts, key: &str) -> Res<Option<String>> {
    let Some(o) = o else { return Ok(None) };
    let v = vm.get_str(o, key)?;
    if v.is_undef() {
        return Ok(None);
    }
    vm.to_rust(v).map(Some)
}
fn choice<T: Copy>(vm: &mut Vm, o: Opts, key: &str, all: &[(&str, T)], default: T) -> Res<T> {
    let Some(s) = string(vm, o, key)? else { return Ok(default) };
    match all.iter().find(|x| x.0 == s) {
        Some(x) => Ok(x.1),
        None => vm.range_err(&format!("Invalid value for the option {key}: {s}")),
    }
}
/// True for "constrain".
pub fn overflow(vm: &mut Vm, o: Opts) -> Res<bool> {
    choice(vm, o, "overflow", &[("constrain", true), ("reject", false)], true)
}
/// The same for options that have not been checked yet.
pub fn overflow_of(vm: &mut Vm, v: Value) -> Res<bool> {
    let o = options(vm, v)?;
    overflow(vm, o)
}
pub fn disambiguation(vm: &mut Vm, o: Opts) -> Res<Pick> {
    let all = [
        ("compatible", Pick::Compatible),
        ("earlier", Pick::Earlier),
        ("later", Pick::Later),
        ("reject", Pick::Reject),
    ];
    choice(vm, o, "disambiguation", &all, Pick::Compatible)
}
/// What to do when an offset does not fit the time zone.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OnOffset {
    Prefer,
    Use,
    Ignore,
    Reject,
}
pub fn on_offset(vm: &mut Vm, o: Opts, default: OnOffset) -> Res<OnOffset> {
    let all = [
        ("prefer", OnOffset::Prefer),
        ("use", OnOffset::Use),
        ("ignore", OnOffset::Ignore),
        ("reject", OnOffset::Reject),
    ];
    choice(vm, o, "offset", &all, default)
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShowCalendar {
    Auto,
    Always,
    Never,
    Critical,
}
pub fn show_calendar(vm: &mut Vm, o: Opts) -> Res<ShowCalendar> {
    let all = [
        ("auto", ShowCalendar::Auto),
        ("always", ShowCalendar::Always),
        ("never", ShowCalendar::Never),
        ("critical", ShowCalendar::Critical),
    ];
    choice(vm, o, "calendarName", &all, ShowCalendar::Auto)
}
pub fn show_offset(vm: &mut Vm, o: Opts) -> Res<bool> {
    choice(vm, o, "offset", &[("auto", true), ("never", false)], true)
}
/// The text before the name in the annotation, or None to leave it out.
pub fn show_zone(vm: &mut Vm, o: Opts) -> Res<Option<&'static str>> {
    choice(vm, o, "timeZoneName", &[("auto", Some("")), ("never", None), ("critical", Some("!"))], Some(""))
}
/// True for "next".
pub fn direction(vm: &mut Vm, o: Opts) -> Res<bool> {
    match choice(vm, o, "direction", &[("next", Some(true)), ("previous", Some(false))], None)? {
        Some(d) => Ok(d),
        None => vm.range_err("The option direction is needed"),
    }
}
pub fn rounding_mode(vm: &mut Vm, o: Opts, default: Mode) -> Res<Mode> {
    let all = [
        ("ceil", Mode::Ceil),
        ("floor", Mode::Floor),
        ("expand", Mode::Expand),
        ("trunc", Mode::Trunc),
        ("halfCeil", Mode::HalfCeil),
        ("halfFloor", Mode::HalfFloor),
        ("halfExpand", Mode::HalfExpand),
        ("halfTrunc", Mode::HalfTrunc),
        ("halfEven", Mode::HalfEven),
    ];
    choice(vm, o, "roundingMode", &all, default)
}
pub fn increment(vm: &mut Vm, o: Opts) -> Res<i128> {
    let Some(o) = o else { return Ok(1) };
    let v = vm.get_str(o, "roundingIncrement")?;
    if v.is_undef() {
        return Ok(1);
    }
    let n = integer(vm, v)?;
    if !(1.0..=1e9).contains(&n) {
        return vm.range_err("roundingIncrement is out of range");
    }
    Ok(n as i128)
}
/// Increments must divide the next larger unit.
pub fn check_increment(vm: &mut Vm, inc: i128, max: i128, inclusive: bool) -> Res<()> {
    if inc > if inclusive { max } else { max - 1 } || max % inc != 0 {
        return vm.range_err("roundingIncrement does not divide the next larger unit");
    }
    Ok(())
}
/// A unit option as it was given. `Auto` is only valid for largestUnit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UnitOpt {
    Missing,
    Auto,
    Unit(Unit),
}
pub fn unit(vm: &mut Vm, o: Opts, key: &str) -> Res<UnitOpt> {
    let Some(s) = string(vm, o, key)? else { return Ok(UnitOpt::Missing) };
    if s == "auto" {
        return Ok(UnitOpt::Auto);
    }
    match UNITS.iter().find(|(_, n)| *n == s || n[..n.len() - 1] == s) {
        Some(u) => Ok(UnitOpt::Unit(u.0)),
        None => vm.range_err(&format!("Invalid value for the option {key}: {s}")),
    }
}
/// A unit that must be given and lie between two units.
pub fn need_unit(vm: &mut Vm, u: UnitOpt, from: Unit, to: Unit) -> Res<Unit> {
    match u {
        UnitOpt::Unit(u) if from <= u && u <= to => Ok(u),
        _ => vm.range_err("The unit is missing or not allowed here"),
    }
}

/// How many digits of a second to show.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    Auto,
    Minute,
    Digits(u8),
}
/// Precision and rounding of `toString`.
#[derive(Clone, Copy)]
pub struct Show {
    pub precision: Precision,
    pub inc: i128,
    pub mode: Mode,
}
pub fn digits(vm: &mut Vm, o: Opts) -> Res<Precision> {
    let Some(o) = o else { return Ok(Precision::Auto) };
    let v = vm.get_str(o, "fractionalSecondDigits")?;
    if v.is_undef() {
        return Ok(Precision::Auto);
    }
    if !v.is_num() {
        if vm.to_rust(v)? == "auto" {
            return Ok(Precision::Auto);
        }
    } else if (0.0..10.0).contains(&v.as_num().floor()) {
        return Ok(Precision::Digits(v.as_num().floor() as u8));
    }
    vm.range_err("fractionalSecondDigits must be \"auto\" or 0 to 9")
}
/// Combines digits with a smallest unit, which wins when given.
pub fn show(vm: &mut Vm, digits: Precision, mode: Mode, smallest: UnitOpt) -> Res<Show> {
    let (precision, inc) = match smallest {
        UnitOpt::Missing => match digits {
            Precision::Digits(n) => (digits, 10i128.pow(9 - n as u32)),
            _ => (digits, 1),
        },
        u => {
            let u = need_unit(vm, u, Unit::Minute, Unit::Ns)?;
            let p = if u == Unit::Minute { Precision::Minute } else { Precision::Digits((u as u8 - 6) * 3) };
            (p, u.ns())
        }
    };
    Ok(Show { precision, inc, mode })
}
/// The options of `toString` for types without other options.
pub fn show_options(vm: &mut Vm, v: Value) -> Res<Show> {
    let o = options(vm, v)?;
    let d = digits(vm, o)?;
    let mode = rounding_mode(vm, o, Mode::Trunc)?;
    let u = unit(vm, o, "smallestUnit")?;
    show(vm, d, mode, u)
}

/// The options of `until` and `since`.
#[derive(Clone, Copy)]
pub struct Diff {
    pub largest: Unit,
    pub smallest: Unit,
    pub inc: i128,
    pub mode: Mode,
}
/// Units must lie between `from` and `to`; the default largest one is `def`.
pub fn difference(vm: &mut Vm, v: Value, since: bool, from: Unit, to: Unit, def: Unit) -> Res<Diff> {
    let o = options(vm, v)?;
    let largest = unit(vm, o, "largestUnit")?;
    let inc = increment(vm, o)?;
    let mode = rounding_mode(vm, o, Mode::Trunc)?;
    let smallest = unit(vm, o, "smallestUnit")?;
    let smallest = if smallest == UnitOpt::Missing { to } else { need_unit(vm, smallest, from, to)? };
    let largest = match largest {
        UnitOpt::Missing | UnitOpt::Auto => def.min(smallest),
        u => need_unit(vm, u, from, to)?,
    };
    if largest > smallest {
        return vm.range_err("smallestUnit must not be larger than largestUnit");
    }
    if let Some(max) = smallest.max_increment() {
        check_increment(vm, inc, max, false)?;
    }
    Ok(Diff { largest, smallest, inc, mode: if since { mode.negate() } else { mode } })
}
/// The options of `round` for types with a clock.
pub fn round_options(vm: &mut Vm, v: Value) -> Res<(Unit, i128, Mode)> {
    let o = unit_or_options(vm, v, "smallestUnit")?;
    let inc = increment(vm, o)?;
    let mode = rounding_mode(vm, o, Mode::HalfExpand)?;
    let u = unit(vm, o, "smallestUnit")?;
    let u = need_unit(vm, u, Unit::Day, Unit::Ns)?;
    Ok((u, inc, mode))
}

// ---- numbers ----
/// ToIntegerWithTruncation.
pub fn integer(vm: &mut Vm, v: Value) -> Res<f64> {
    let n = vm.to_num(v)?;
    if !n.is_finite() {
        return vm.range_err("Number must be finite");
    }
    Ok(n.trunc() + 0.0)
}
/// ToPositiveIntegerWithTruncation.
fn positive(vm: &mut Vm, v: Value) -> Res<f64> {
    let n = integer(vm, v)?;
    if n <= 0.0 {
        return vm.range_err("Number must be positive");
    }
    Ok(n)
}
/// ToIntegerIfIntegral.
pub fn integral(vm: &mut Vm, v: Value) -> Res<f64> {
    let n = vm.to_num(v)?;
    if !n.is_finite() || n.trunc() != n {
        return vm.range_err("Duration fields must be whole numbers");
    }
    Ok(n + 0.0)
}
/// Numbers of any size as an integer that keeps being out of range.
pub fn to_int(n: f64) -> i64 {
    n.clamp(-1e9, 1e9) as i64
}

// ---- calendars and time zones ----
/// Checks a calendar name; `iso8601` is the only one there is.
pub fn calendar_name(vm: &mut Vm, s: &str) -> Res<()> {
    if s.eq_ignore_ascii_case("iso8601") {
        return Ok(());
    }
    vm.range_err(&format!("Calendar {s} is not supported"))
}
/// The calendar argument of a constructor.
pub fn calendar_arg(vm: &mut Vm, v: Value) -> Res<()> {
    if v.is_undef() {
        return Ok(());
    }
    if !v.is_str() {
        return vm.type_err("Calendar must be a string");
    }
    calendar_name(vm, &v.as_str().to_rust())
}
const ANY: [Goal; 6] = [Goal::DateTime, Goal::Instant, Goal::Zoned, Goal::Time, Goal::MonthDay, Goal::YearMonth];
/// Checks a calendar given as a name, a date string or an object with one.
pub fn to_calendar(vm: &mut Vm, v: Value) -> Res<()> {
    if matches!(data(v), Some(T::Date(_) | T::DateTime(_) | T::Zoned(..) | T::YearMonth(_) | T::MonthDay(_))) {
        return Ok(());
    }
    if !v.is_str() {
        return vm.type_err("Calendar must be a string");
    }
    let s = v.as_str().to_rust();
    if !s.eq_ignore_ascii_case("iso8601") {
        if let Ok(p) = parse(&s, &ANY) {
            return check_calendar(vm, &p);
        }
    }
    calendar_name(vm, &s)
}
/// The calendar of an object with calendar fields.
pub fn calendar_of(vm: &mut Vm, o: Obj) -> Res<()> {
    if matches!(data(o.into()), Some(T::Date(_) | T::DateTime(_) | T::Zoned(..) | T::YearMonth(_) | T::MonthDay(_))) {
        return Ok(());
    }
    let v = vm.get_str(o, "calendar")?;
    if v.is_undef() {
        return Ok(());
    }
    to_calendar(vm, v)
}
pub fn check_calendar(vm: &mut Vm, p: &parse::Parsed) -> Res<()> {
    match &p.calendar {
        Some(c) => calendar_name(vm, c),
        None => Ok(()),
    }
}
/// A time zone given as a name or an offset, and nothing else.
pub fn zone_name(vm: &mut Vm, s: &str) -> Res<Tz> {
    if let Some(m) = parse::offset_zone(s) {
        return Ok(Tz::Offset(m));
    }
    match tz::named(s) {
        Some(z) => Ok(z),
        None => vm.range_err(&format!("Unknown time zone {s}")),
    }
}
/// A time zone given as a name, a date string or a ZonedDateTime.
pub fn to_zone(vm: &mut Vm, v: Value) -> Res<Tz> {
    if let Some(T::Zoned(_, z)) = data(v) {
        return Ok(z);
    }
    if !v.is_str() {
        return vm.type_err("Time zone must be a string");
    }
    let s = v.as_str().to_rust();
    if parse::offset_zone(&s).is_none() && tz::named(&s).is_none() {
        if let Ok(p) = parse(&s, &ANY) {
            if let Some(z) = &p.zone {
                return zone_name(vm, z);
            }
            if p.z {
                return Ok(tz::UTC);
            }
            if let Some(o) = p.offset.filter(|o| !o.exact) {
                return Ok(Tz::Offset((o.ns / 60_000_000_000) as i32));
            }
        }
    }
    zone_name(vm, &s)
}

// ---- calendar fields ----
/// Fields read from an object. Numbers are whole but may be out of range.
#[derive(Clone, Copy, Default)]
pub struct Fields {
    pub year: Option<f64>,
    pub month: Option<f64>,
    /// Month number of a month code, and whether it names a leap month.
    pub code: Option<(i64, bool)>,
    pub day: Option<f64>,
    /// Hour to nanosecond.
    pub time: [Option<f64>; 6],
    pub offset: Option<parse::Offset>,
    pub zone: Option<Tz>,
}
/// The groups of fields to read.
pub const YEAR: u8 = 1;
pub const MONTH: u8 = 2;
pub const DAY: u8 = 4;
pub const TIME: u8 = 8;
pub const OFFSET: u8 = 16;
pub const ZONE: u8 = 32;
const TIMES: [&str; 6] = ["hour", "minute", "second", "millisecond", "microsecond", "nanosecond"];

/// Reads fields in alphabetical order.
pub fn fields(vm: &mut Vm, o: Obj, which: u8) -> Res<Fields> {
    const ALL: [(&str, u8, usize); 12] = [
        ("day", DAY, 0),
        ("hour", TIME, 0),
        ("microsecond", TIME, 4),
        ("millisecond", TIME, 3),
        ("minute", TIME, 1),
        ("month", MONTH, 0),
        ("monthCode", MONTH, 1),
        ("nanosecond", TIME, 5),
        ("offset", OFFSET, 0),
        ("second", TIME, 2),
        ("timeZone", ZONE, 0),
        ("year", YEAR, 0),
    ];
    let mut f = Fields::default();
    for (name, group, i) in ALL {
        if which & group == 0 {
            continue;
        }
        let v = vm.get_str(o, name)?;
        if v.is_undef() {
            continue;
        }
        match (group, i) {
            (DAY, _) => f.day = Some(positive(vm, v)?),
            (TIME, i) => f.time[i] = Some(integer(vm, v)?),
            (MONTH, 0) => f.month = Some(positive(vm, v)?),
            (MONTH, _) => f.code = Some(month_code(vm, v)?),
            (OFFSET, _) => f.offset = Some(offset_field(vm, v)?),
            (ZONE, _) => f.zone = Some(to_zone(vm, v)?),
            _ => f.year = Some(integer(vm, v)?),
        }
    }
    Ok(f)
}
/// The argument of `with`: an object with at least one field and without a
/// calendar or time zone of its own.
pub fn partial(vm: &mut Vm, v: Value, which: u8) -> Res<Fields> {
    let Some(o) = v.to_obj().filter(|_| !matches!(data(v), Some(d) if !matches!(d, T::Instant(_) | T::Duration(_))))
    else {
        return vm.type_err("The argument must be a plain object with fields to change");
    };
    for k in ["calendar", "timeZone"] {
        if !vm.get_str(o, k)?.is_undef() {
            return vm.type_err(&format!("The argument must not have a property {k}"));
        }
    }
    let f = fields(vm, o, which)?;
    let any = f.year.is_some() || f.month.is_some() || f.code.is_some() || f.day.is_some() || f.offset.is_some();
    if !any && f.time.iter().all(|t| t.is_none()) {
        return vm.type_err("The argument has no known fields");
    }
    Ok(f)
}
fn primitive_string(vm: &mut Vm, v: Value) -> Res<String> {
    let p = vm.to_prim(v, "string")?;
    if !p.is_str() {
        return vm.type_err("Field must be a string");
    }
    Ok(p.as_str().to_rust())
}
fn month_code(vm: &mut Vm, v: Value) -> Res<(i64, bool)> {
    let s = primitive_string(vm, v)?;
    let (t, leap) = s.strip_suffix('L').map_or((&*s, false), |t| (t, true));
    let n = t.strip_prefix('M').filter(|n| n.len() == 2 && n.bytes().all(|c| c.is_ascii_digit()));
    match n.and_then(|n| n.parse().ok()).filter(|n| *n > 0 || leap) {
        Some(n) => Ok((n, leap)),
        None => vm.range_err(&format!("Invalid month code {s}")),
    }
}
fn offset_field(vm: &mut Vm, v: Value) -> Res<parse::Offset> {
    let s = primitive_string(vm, v)?;
    match parse::offset(&s) {
        Some(o) => Ok(o),
        None => vm.range_err(&format!("Invalid offset {s}")),
    }
}
impl Fields {
    /// Year, month and day, after checking that everything in `need` is there.
    fn resolve(&self, vm: &mut Vm, need: u8) -> Res<(i64, i64, i64)> {
        if need & YEAR != 0 && self.year.is_none() || need & DAY != 0 && self.day.is_none() {
            return vm.type_err("Date fields are incomplete");
        }
        let m = match (self.month, self.code) {
            (None, None) => return vm.type_err("The month is missing"),
            (Some(m), None) => to_int(m),
            (m, Some((c, leap))) => {
                if leap || c > 12 || m.is_some_and(|m| m != c as f64) {
                    return vm.range_err("The month code does not exist or differs from the month");
                }
                c
            }
        };
        Ok((to_int(self.year.unwrap_or(1972.0)), m, to_int(self.day.unwrap_or(1.0))))
    }
    pub fn date(&self, vm: &mut Vm, constrain: bool) -> Res<Date> {
        let (y, m, d) = self.resolve(vm, YEAR | DAY)?;
        Date::regulate(y, m, d, constrain).and_then(Date::check).thrown(vm)
    }
    pub fn year_month(&self, vm: &mut Vm, constrain: bool) -> Res<Date> {
        let (y, m, _) = self.resolve(vm, YEAR)?;
        Date::regulate(y, m, 1, constrain).and_then(Date::check_month).thrown(vm)
    }
    /// A given year only decides whether 29 February exists.
    pub fn month_day(&self, vm: &mut Vm, constrain: bool) -> Res<Date> {
        let (_, m, d) = self.resolve(vm, DAY)?;
        let y = self.year.map_or(1972.0, |y| y.rem_euclid(400.0));
        Ok(Date { y: 1972, ..Date::regulate(y as i64, m, d, constrain).thrown(vm)? })
    }
    pub fn clock(&self, vm: &mut Vm, constrain: bool) -> Res<Time> {
        Time::regulate(self.time.map(|v| v.unwrap_or(0.0)), constrain).thrown(vm)
    }
    pub fn datetime(&self, vm: &mut Vm, constrain: bool) -> Res<DateTime> {
        let d = self.date(vm, constrain)?;
        Ok(d.at(self.clock(vm, constrain)?))
    }
    pub fn from_date(d: Date) -> Fields {
        Fields { year: Some(d.y as f64), code: Some((d.m, false)), day: Some(d.d as f64), ..Fields::default() }
    }
    pub fn from_time(t: Time) -> Fields {
        Fields { time: t.parts().map(|v| Some(v as f64)), ..Fields::default() }
    }
    /// These fields with others put over them.
    pub fn merge(self, o: Fields) -> Fields {
        let month = o.month.is_some() || o.code.is_some();
        let mut time = self.time;
        for (a, b) in time.iter_mut().zip(o.time) {
            *a = b.or(*a);
        }
        Fields {
            year: o.year.or(self.year),
            month: if month { o.month } else { self.month },
            code: if month { o.code } else { self.code },
            day: o.day.or(self.day),
            time,
            offset: o.offset.or(self.offset),
            zone: o.zone.or(self.zone),
        }
    }
}
/// The clock fields of an object, of which at least one must be there.
pub fn time_fields(vm: &mut Vm, o: Obj) -> Res<Fields> {
    let f = fields(vm, o, TIME)?;
    if f.time.iter().all(|t| t.is_none()) {
        return vm.type_err(&format!("The object has none of the fields {}", TIMES.join(", ")));
    }
    Ok(f)
}
