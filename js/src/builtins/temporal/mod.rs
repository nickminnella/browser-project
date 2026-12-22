//! `Temporal`. `iso` holds the arithmetic, `parse` the string formats and `tz`
//! the time zones; the rest connects them to objects. Only the ISO 8601
//! calendar is built in.
mod dates;
mod duration;
mod instant;
mod iso;
mod options;
mod parse;
mod relative;
mod times;
pub mod tz;
mod zoned;

use super::*;
use iso::*;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use options::*;
use parse::{parse, Goal};
use tz::{Pick, Tz};

/// The value inside a Temporal object.
#[derive(Clone, Copy)]
pub enum Data {
    Instant(i128),
    Date(Date),
    DateTime(DateTime),
    Time(Time),
    YearMonth(Date),
    MonthDay(Date),
    Zoned(i128, Tz),
    Duration(Dur),
}
use Data as T;

fn data(v: Value) -> Option<Data> {
    match &v.to_obj()?.int {
        Internal::Temporal(d) => Some(**d),
        _ => None,
    }
}
/// Turns a failed calculation into a RangeError.
trait OrRange<T> {
    fn thrown(self, vm: &mut Vm) -> Res<T>;
}
impl<T> OrRange<T> for R<T> {
    fn thrown(self, vm: &mut Vm) -> Res<T> {
        self.or_else(|m| vm.range_err(m))
    }
}

/// Creates an object after checking its limits. `nt` is new.target, if any.
fn make(vm: &mut Vm, d: Data, nt: Value) -> Res {
    let (d, p) = match d {
        T::Instant(n) => (check_instant(n).map(T::Instant), P::Instant),
        T::Date(x) => (x.check().map(T::Date), P::PlainDate),
        T::DateTime(x) => (x.check().map(T::DateTime), P::PlainDateTime),
        T::Time(x) => (Ok(T::Time(x)), P::PlainTime),
        T::YearMonth(x) => (x.check_month().map(T::YearMonth), P::PlainYearMonth),
        T::MonthDay(x) => (x.check().map(T::MonthDay), P::PlainMonthDay),
        T::Zoned(n, z) => (check_instant(n).map(|n| T::Zoned(n, z)), P::ZonedDateTime),
        T::Duration(x) => (x.check().map(T::Duration), P::Duration),
    };
    let d = d.thrown(vm)?;
    Ok(Value::obj(vm.from_ctor(nt, p, Class::Object, Internal::Temporal(Box::new(d)))?))
}
fn new(vm: &mut Vm, d: Data) -> Res {
    make(vm, d, Value::UNDEF)
}

/// Reads `this` as one kind of object.
macro_rules! this {
    ($vm:expr, $t:expr, $k:ident) => {
        match data($t) {
            Some(Data::$k(d)) => d,
            _ => return $vm.type_err(concat!("this is not a Temporal.", stringify!($k))),
        }
    };
}
use this;

/// Defines getters that compute a value from the object's data.
macro_rules! getters {
    ($vm:ident, $p:expr, $k:ident, |$v:ident, $d:ident| $($n:literal: $e:expr),* $(,)?) => {
        $($vm.getter($p, $n, |$v, t, _| { let $d = this!($v, t, $k); let _ = &$d; Ok($e.into_value($v)) });)*
    };
}
use getters;
trait IntoValue {
    fn into_value(self, vm: &mut Vm) -> Value;
}
impl IntoValue for i64 {
    fn into_value(self, _: &mut Vm) -> Value {
        Value::num(self as f64)
    }
}
impl IntoValue for f64 {
    fn into_value(self, _: &mut Vm) -> Value {
        Value::num(self)
    }
}
impl IntoValue for bool {
    fn into_value(self, _: &mut Vm) -> Value {
        Value::bool(self)
    }
}
impl IntoValue for String {
    fn into_value(self, vm: &mut Vm) -> Value {
        vm.str(&self)
    }
}
impl IntoValue for &str {
    fn into_value(self, vm: &mut Vm) -> Value {
        vm.str(self)
    }
}
impl IntoValue for Value {
    fn into_value(self, _: &mut Vm) -> Value {
        self
    }
}
impl IntoValue for BigInt {
    fn into_value(self, vm: &mut Vm) -> Value {
        vm.new_big(self)
    }
}

/// The class object, stored in the `Temporal` namespace.
fn class(vm: &mut Vm, ns: Obj, name: &str, len: u16, p: P, f: NativeFn) -> (Obj, Obj) {
    let proto = vm.protos[p as usize];
    let c = ctor_with(vm, name, len, f, proto);
    let k = vm.intern(name);
    vm.define(ns, k, Value::obj(c), WC);
    tag(vm, proto, &format!("Temporal.{name}"));
    vm.method(proto, "valueOf", 0, |vm, _, _| {
        vm.type_err("Temporal objects have no primitive value; use compare() or equals()")
    });
    (c, proto)
}
fn need_new(vm: &mut Vm) -> Res<Value> {
    if vm.nt.is_undef() {
        return vm.type_err("Temporal constructors must be called with 'new'");
    }
    Ok(vm.nt)
}
fn order<T: Ord>(a: T, b: T) -> Value {
    Value::int(a.cmp(&b) as i32)
}
/// ToBigInt for a count of nanoseconds, with everything out of range alike.
fn big_ns(vm: &mut Vm, v: Value) -> Res<i128> {
    Ok(vm.to_big(v)?.to_i128().unwrap_or(i128::MAX / 4))
}

fn format_date(d: Date) -> String {
    format!("{}-{:02}-{:02}", format_year(d.y), d.m, d.d)
}
fn format_year(y: i64) -> String {
    if (0..=9999).contains(&y) {
        format!("{y:04}")
    } else {
        format!("{}{:06}", if y < 0 { '-' } else { '+' }, y.abs())
    }
}
fn format_time(t: Time, p: Precision) -> String {
    let [h, m, s, ..] = t.parts();
    let mut o = format!("{h:02}:{m:02}");
    if p != Precision::Minute {
        o.push_str(&format!(":{s:02}{}", format_fraction(t.0 % 1_000_000_000, p)));
    }
    o
}
fn format_fraction(ns: i64, p: Precision) -> String {
    let f = format!(".{ns:09}");
    match p {
        Precision::Digits(0) => String::new(),
        Precision::Digits(n) => f[..=n as usize].to_string(),
        _ if ns == 0 => String::new(),
        _ => f.trim_end_matches('0').to_string(),
    }
}
/// The calendar as an annotation, if it is to be shown.
fn format_calendar(show: ShowCalendar) -> &'static str {
    match show {
        ShowCalendar::Always => "[u-ca=iso8601]",
        ShowCalendar::Critical => "[!u-ca=iso8601]",
        _ => "",
    }
}

/// toLocaleString through `Intl`.
fn locale(vm: &mut Vm, t: Value, x: &[Value]) -> Res {
    // Values without a time zone are formatted as if they were UTC.
    let (ns, zone, kind) = match data(t) {
        Some(T::Instant(n)) => (n, None, "any"),
        Some(T::Zoned(n, z)) => (n, Some(z), "any"),
        Some(T::Date(d)) => (d.at(Time::MIDNIGHT).utc(), Some(tz::UTC), "date"),
        Some(T::DateTime(d)) => (d.utc(), Some(tz::UTC), "any"),
        Some(T::Time(d)) => (d.0 as i128, Some(tz::UTC), "time"),
        Some(T::YearMonth(d)) => (d.at(Time::MIDNIGHT).utc(), Some(tz::UTC), "year-month"),
        Some(T::MonthDay(d)) => (d.at(Time::MIDNIGHT).utc(), Some(tz::UTC), "month-day"),
        _ => return Ok(Value::UNDEF),
    };
    let ms = Value::num(ns.div_euclid(1_000_000) as f64);
    let zone = match zone {
        Some(z) => vm.str(&z.id()),
        None => Value::UNDEF,
    };
    let kind = vm.str(kind);
    super::intl::temporal_locale(vm, &[ms, arg(x, 0), arg(x, 1), kind, zone])
}

/// Offset of a named zone in minutes at a time in milliseconds, for `Intl`.
pub fn zone_minutes(name: &str, ms: f64) -> Option<(String, f64)> {
    let z = tz::named(name)?;
    Some((z.id(), z.offset(ms as i128 * 1_000_000) as f64 / 6e10))
}

fn now() -> i128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128)
}
/// The current local date and time, in the given zone or the system's.
fn local_now(vm: &mut Vm, zone: Value) -> Res<DateTime> {
    Ok(now_zone(vm, zone)?.local(now()))
}
fn now_zone(vm: &mut Vm, zone: Value) -> Res<Tz> {
    if zone.is_undef() {
        return Ok(tz::named(&(vm.tz_name)()).unwrap_or(tz::UTC));
    }
    to_zone(vm, zone)
}

pub fn init(vm: &mut Vm) {
    let ns = vm.new_object();
    tag(vm, ns, "Temporal");
    let (g, k) = (vm.global, vm.intern("Temporal"));
    vm.define(g, k, Value::obj(ns), WC);
    instant::init(vm, ns);
    dates::init(vm, ns);
    times::init(vm, ns);
    zoned::init(vm, ns);
    duration::init(vm, ns);
    let n = vm.new_object();
    tag(vm, n, "Temporal.Now");
    let k = vm.intern("Now");
    vm.define(ns, k, Value::obj(n), WC);
    vm.method(n, "timeZoneId", 0, |vm, _, _| Ok(now_zone(vm, Value::UNDEF)?.id().into_value(vm)));
    vm.method(n, "instant", 0, |vm, _, _| new(vm, T::Instant(now())));
    vm.method(n, "plainDateTimeISO", 0, |vm, _, x| {
        let t = local_now(vm, arg(x, 0))?;
        new(vm, T::DateTime(t))
    });
    vm.method(n, "zonedDateTimeISO", 0, |vm, _, x| {
        let z = now_zone(vm, arg(x, 0))?;
        new(vm, T::Zoned(now(), z))
    });
    vm.method(n, "plainDateISO", 0, |vm, _, x| {
        let t = local_now(vm, arg(x, 0))?;
        new(vm, T::Date(t.date))
    });
    vm.method(n, "plainTimeISO", 0, |vm, _, x| {
        let t = local_now(vm, arg(x, 0))?;
        new(vm, T::Time(t.time))
    });
    let p = vm.protos[P::Date as usize];
    vm.method(p, "toTemporalInstant", 0, |vm, t, _| {
        let ms = super::date::this(vm, t)?;
        if ms != ms {
            return vm.range_err("Invalid time value");
        }
        new(vm, T::Instant(ms as i128 * 1_000_000))
    });
}
