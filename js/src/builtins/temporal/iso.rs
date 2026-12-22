//! Calendar and clock arithmetic on plain numbers, free of the engine.
use crate::builtins::date::{civil, days_from_civil};
use num_bigint::BigInt;
use num_traits::ToPrimitive;

/// The message of a RangeError.
pub type R<T> = Result<T, &'static str>;

pub const DAY_NS: i128 = 86_400_000_000_000;
pub const MAX_NS: i128 = 100_000_000 * DAY_NS;
/// Durations hold less than 2^53 seconds.
const MAX_TIME: i128 = (1 << 53) * 1_000_000_000 - 1;
pub const LIMIT: &str = "Date is outside of the supported range";
pub const LONG: &str = "Duration is too long";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Date {
    pub y: i64,
    pub m: i64,
    pub d: i64,
}
/// Nanoseconds since midnight.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Time(pub i64);
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct DateTime {
    pub date: Date,
    pub time: Time,
}
/// Years, months, weeks and days.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct DateDur {
    pub y: i64,
    pub m: i64,
    pub w: i64,
    pub d: i64,
}
/// A duration whose time part is one count of nanoseconds.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Span {
    pub date: DateDur,
    pub time: i128,
}
/// The ten fields of a duration, years first.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Dur(pub [f64; 10]);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Unit {
    Year,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
    Ms,
    Us,
    Ns,
}
pub const UNITS: [(Unit, &str); 10] = [
    (Unit::Year, "years"),
    (Unit::Month, "months"),
    (Unit::Week, "weeks"),
    (Unit::Day, "days"),
    (Unit::Hour, "hours"),
    (Unit::Minute, "minutes"),
    (Unit::Second, "seconds"),
    (Unit::Ms, "milliseconds"),
    (Unit::Us, "microseconds"),
    (Unit::Ns, "nanoseconds"),
];
impl Unit {
    pub fn is_date(self) -> bool {
        self <= Unit::Day
    }
    pub fn is_calendar(self) -> bool {
        self < Unit::Day
    }
    /// Length in nanoseconds of a day or a smaller unit.
    pub fn ns(self) -> i128 {
        match self {
            Unit::Hour => 3_600_000_000_000,
            Unit::Minute => 60_000_000_000,
            Unit::Second => 1_000_000_000,
            Unit::Ms => 1_000_000,
            Unit::Us => 1_000,
            Unit::Ns => 1,
            _ => DAY_NS,
        }
    }
    /// How many of this unit make up the next larger one.
    pub fn max_increment(self) -> Option<i128> {
        match self {
            Unit::Hour => Some(24),
            Unit::Minute | Unit::Second => Some(60),
            Unit::Ms | Unit::Us | Unit::Ns => Some(1000),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Ceil,
    Floor,
    Expand,
    Trunc,
    HalfCeil,
    HalfFloor,
    HalfExpand,
    HalfTrunc,
    HalfEven,
}
impl Mode {
    pub fn negate(self) -> Mode {
        match self {
            Mode::Ceil => Mode::Floor,
            Mode::Floor => Mode::Ceil,
            Mode::HalfCeil => Mode::HalfFloor,
            Mode::HalfFloor => Mode::HalfCeil,
            m => m,
        }
    }
    /// Whether a value at `part` of `whole` between two steps goes to the one
    /// further from zero. `odd` tells about the step nearer to zero.
    fn away(self, neg: bool, part: i128, whole: i128, odd: bool) -> bool {
        if part == 0 {
            return false;
        }
        let half = (part * 2).cmp(&whole);
        match self {
            Mode::Ceil => !neg,
            Mode::Floor => neg,
            Mode::Expand => true,
            Mode::Trunc => false,
            Mode::HalfEven => half.is_gt() || half.is_eq() && odd,
            _ => {
                half.is_gt()
                    || half.is_eq()
                        && match self {
                            Mode::HalfCeil => !neg,
                            Mode::HalfFloor => neg,
                            m => m == Mode::HalfExpand,
                        }
            }
        }
    }
}
/// Rounds to a multiple of `inc`.
pub fn round(x: i128, inc: i128, mode: Mode) -> i128 {
    let (q, r) = (x / inc, (x % inc).abs());
    (q + if mode.away(x < 0, r, inc, q % 2 != 0) { x.signum() } else { 0 }) * inc
}
/// Rounds a point in time: "expand" and "trunc" go to the future and the past
/// on both sides of 1970.
pub fn round_instant(x: i128, inc: i128, mode: Mode) -> i128 {
    let mode = match mode {
        Mode::Expand => Mode::Ceil,
        Mode::Trunc => Mode::Floor,
        Mode::HalfExpand => Mode::HalfCeil,
        Mode::HalfTrunc => Mode::HalfFloor,
        m => m,
    };
    let (q, r) = (x.div_euclid(inc), x.rem_euclid(inc));
    (q + mode.away(false, r, inc, q % 2 != 0) as i128) * inc
}
/// The double nearest to n / d.
pub fn ratio(n: i128, d: i128) -> f64 {
    const EXACT: i128 = 1 << 53;
    if n.abs() <= EXACT && d.abs() <= EXACT {
        return n as f64 / d as f64;
    }
    let bits = |x: i128| 128 - x.unsigned_abs().leading_zeros() as i32;
    let shift = 66 - (bits(n) - bits(d));
    let (mut a, mut b) = (BigInt::from(n.abs()), BigInt::from(d.abs()));
    if shift > 0 {
        a <<= shift;
    } else {
        b <<= -shift;
    }
    let (q, r) = (&a / &b, &a % &b);
    // The lowest bit keeps ties apart from values just above them.
    let q = q.to_u128().unwrap() | (r != BigInt::from(0)) as u128;
    let f = q as f64 * 2f64.powi(-shift);
    if (n < 0) != (d < 0) {
        -f
    } else {
        f
    }
}

pub fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}
pub fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 => 28 + is_leap(y) as i64,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
impl Date {
    /// Days since 1970.
    pub fn days(self) -> i64 {
        days_from_civil(self.y, self.m, self.d)
    }
    pub fn from_days(n: i64) -> Date {
        let (y, m, d) = civil(n as f64);
        Date { y, m: m + 1, d }
    }
    pub fn add_days(self, n: i64) -> Date {
        Date::from_days(self.days() + n)
    }
    /// Fits month and day into their ranges, or fails when `constrain` is off.
    pub fn regulate(y: i64, m: i64, d: i64, constrain: bool) -> R<Date> {
        if constrain {
            let m = m.clamp(1, 12);
            return Ok(Date { y, m, d: d.clamp(1, days_in_month(y, m)) });
        }
        if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
            return Err("Date does not exist");
        }
        Ok(Date { y, m, d })
    }
    pub fn check(self) -> R<Date> {
        if (-100_000_001..=100_000_000).contains(&self.days()) {
            Ok(self)
        } else {
            Err(LIMIT)
        }
    }
    pub fn check_month(self) -> R<Date> {
        if (-271_821, 4) <= (self.y, self.m) && (self.y, self.m) <= (275_760, 9) {
            Ok(self)
        } else {
            Err(LIMIT)
        }
    }
    pub fn add(self, n: DateDur, constrain: bool) -> R<Date> {
        let (y, m) = balance_month(self.y + n.y, self.m + n.m);
        let d = Date::regulate(y, m, self.d, constrain)?;
        let days = d.days() + n.d + n.w * 7;
        if days.abs() > 100_000_001 {
            return Err(LIMIT);
        }
        Date::from_days(days).check()
    }
    /// The calendar distance to `to`, with nothing larger than `largest`.
    pub fn until(self, to: Date, largest: Unit) -> DateDur {
        let mut r = DateDur::default();
        let sign = to.cmp(&self) as i64;
        if sign == 0 {
            return r;
        }
        let mut from = self;
        if largest <= Unit::Month {
            let mut n = (to.y - self.y) * 12 + to.m - self.m;
            // The last month counts only if its day is not past the target.
            if sign * (self.d - to.d) > 0 {
                n -= sign;
            }
            let (y, m) = balance_month(self.y, self.m + n);
            from = Date::regulate(y, m, self.d, true).unwrap();
            r.m = n;
            if largest == Unit::Year {
                r.y = n / 12;
                r.m = n % 12;
            }
        }
        r.d = to.days() - from.days();
        if largest == Unit::Week {
            r.w = r.d / 7;
            r.d %= 7;
        }
        r
    }
    pub fn weekday(self) -> i64 {
        (self.days() + 3).rem_euclid(7) + 1
    }
    pub fn day_of_year(self) -> i64 {
        self.days() - Date { m: 1, d: 1, ..self }.days() + 1
    }
    /// ISO week number and the year it belongs to.
    pub fn week(self) -> (i64, i64) {
        let thursday = self.add_days(4 - self.weekday());
        ((thursday.day_of_year() - 1) / 7 + 1, thursday.y)
    }
    pub fn at(self, time: Time) -> DateTime {
        DateTime { date: self, time }
    }
}
fn balance_month(y: i64, m: i64) -> (i64, i64) {
    (y + (m - 1).div_euclid(12), (m - 1).rem_euclid(12) + 1)
}
impl Time {
    pub const MIDNIGHT: Time = Time(0);
    /// Hour, minute, second, millisecond, microsecond, nanosecond.
    pub fn parts(self) -> [i64; 6] {
        let n = self.0;
        [
            n / 3_600_000_000_000,
            n / 60_000_000_000 % 60,
            n / 1_000_000_000 % 60,
            n / 1_000_000 % 1000,
            n / 1000 % 1000,
            n % 1000,
        ]
    }
    pub fn from_parts(p: [i64; 6]) -> Time {
        Time(((((p[0] * 60 + p[1]) * 60 + p[2]) * 1000 + p[3]) * 1000 + p[4]) * 1000 + p[5])
    }
    pub fn regulate(p: [f64; 6], constrain: bool) -> R<Time> {
        let mut o = [0; 6];
        for (i, max) in [23.0, 59.0, 59.0, 999.0, 999.0, 999.0].into_iter().enumerate() {
            if !constrain && !(0.0..=max).contains(&p[i]) {
                return Err("Time does not exist");
            }
            o[i] = p[i].clamp(0.0, max) as i64;
        }
        Ok(Time::from_parts(o))
    }
    /// The new time and the number of days passed.
    pub fn add(self, ns: i128) -> (Time, i64) {
        let t = self.0 as i128 + ns;
        (Time(t.rem_euclid(DAY_NS) as i64), t.div_euclid(DAY_NS) as i64)
    }
}
impl DateTime {
    /// Nanoseconds since 1970 if this were UTC.
    pub fn utc(self) -> i128 {
        self.date.days() as i128 * DAY_NS + self.time.0 as i128
    }
    pub fn from_utc(ns: i128) -> DateTime {
        let (time, days) = Time(0).add(ns);
        Date::from_days(days).at(time)
    }
    pub fn check(self) -> R<DateTime> {
        if self.utc().abs() < MAX_NS + DAY_NS {
            Ok(self)
        } else {
            Err(LIMIT)
        }
    }
    pub fn round(self, inc: i128, mode: Mode) -> R<DateTime> {
        let (time, days) = Time(0).add(round(self.time.0 as i128, inc, mode));
        self.date.add_days(days).at(time).check()
    }
    pub fn until(self, to: DateTime, largest: Unit) -> R<Span> {
        let mut time = (to.time.0 - self.time.0) as i128;
        let mut date = to.date;
        if time.signum() == self.date.cmp(&to.date) as i128 {
            date = date.add_days(time.signum() as i64);
            time -= time.signum() * DAY_NS;
        }
        let mut d = self.date.until(date, largest.min(Unit::Day));
        if largest > Unit::Day {
            time = add_days(time, d.d)?;
            d.d = 0;
        }
        Ok(Span { date: d, time })
    }
}
pub fn check_instant(ns: i128) -> R<i128> {
    if ns.abs() <= MAX_NS {
        Ok(ns)
    } else {
        Err(LIMIT)
    }
}
/// The sum of a time span and whole days.
pub fn add_days(time: i128, days: i64) -> R<i128> {
    check_time(time + days as i128 * DAY_NS)
}
pub fn check_time(t: i128) -> R<i128> {
    if t.abs() <= MAX_TIME {
        Ok(t)
    } else {
        Err(LONG)
    }
}

impl DateDur {
    pub fn sign(self) -> i64 {
        [self.y, self.m, self.w, self.d].into_iter().find(|v| *v != 0).unwrap_or(0).signum()
    }
    /// Checks the limits of a duration without a time part.
    pub fn check(self) -> R<DateDur> {
        Span { date: self, time: 0 }.to_dur(Unit::Day)?;
        Ok(self)
    }
}
impl Span {
    pub fn sign(self) -> i64 {
        match self.date.sign() {
            0 => self.time.signum() as i64,
            s => s,
        }
    }
    /// Splits the time part into fields no larger than `largest`.
    pub fn to_dur(self, largest: Unit) -> R<Dur> {
        let mut f = [0.0; 10];
        let (neg, mut t) = (self.time < 0, self.time.unsigned_abs() as i128);
        let mut days = 0;
        for (u, _) in UNITS.iter().skip(3) {
            if *u < largest {
                continue;
            }
            let n = if neg { -(t / u.ns()) } else { t / u.ns() };
            t %= u.ns();
            if *u == Unit::Day {
                days = n;
            } else {
                f[*u as usize] = n as f64;
            }
        }
        let d = self.date;
        f[0] = d.y as f64;
        f[1] = d.m as f64;
        f[2] = d.w as f64;
        f[3] = (d.d as i128 + days) as f64;
        Dur(f).check()
    }
}
impl Dur {
    pub fn sign(self) -> i64 {
        self.0.into_iter().find(|v| *v != 0.0).map_or(0, |v| if v < 0.0 { -1 } else { 1 })
    }
    pub fn negate(self) -> Dur {
        Dur(self.0.map(|v| 0.0 - v))
    }
    pub fn check(self) -> R<Dur> {
        let s = self.sign();
        for (i, v) in self.0.into_iter().enumerate() {
            if v != 0.0 && (v < 0.0) != (s < 0) {
                return Err("Duration fields must not have mixed signs");
            }
            if !v.is_finite() || i < 3 && v.abs() >= 4_294_967_296.0 || v.abs() > 1e26 {
                return Err(LONG);
            }
        }
        self.time_with_days()?;
        // Adding zero turns -0 into 0.
        Ok(Dur(self.0.map(|v| v + 0.0)))
    }
    fn sum(self, from: usize) -> R<i128> {
        check_time(UNITS[from..].iter().map(|(u, _)| self.0[*u as usize] as i128 * u.ns()).sum())
    }
    /// The time fields as nanoseconds.
    pub fn time(self) -> R<i128> {
        self.sum(4)
    }
    /// The same with days of 24 hours.
    pub fn time_with_days(self) -> R<i128> {
        self.sum(3)
    }
    pub fn date(self) -> DateDur {
        let [y, m, w, d, ..] = self.0.map(|v| v as i64);
        DateDur { y, m, w, d }
    }
    pub fn span(self) -> R<Span> {
        Ok(Span { date: self.date(), time: self.time()? })
    }
    /// The date part, with full days of the time part moved into it.
    pub fn whole_days(self) -> R<DateDur> {
        DateDur { d: (self.time_with_days()? / DAY_NS) as i64, ..self.date() }.check()
    }
    pub fn largest(self) -> Unit {
        UNITS[self.0.into_iter().position(|v| v != 0.0).unwrap_or(9)].0
    }
}
/// The step of `unit` steps between `r1` and its neighbour that a value at
/// `part` of `whole` rounds to: true for the neighbour.
pub fn nudge(mode: Mode, neg: bool, r1: i64, inc: i128, part: i128, whole: i128) -> bool {
    part == whole || mode.away(neg, part, whole, r1 as i128 / inc % 2 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounding() {
        let r = |m| [-15, -5, -4, 4, 5, 15].map(|x| round(x, 10, m));
        assert_eq!(r(Mode::HalfEven), [-20, 0, 0, 0, 0, 20]);
        assert_eq!(r(Mode::HalfExpand), [-20, -10, 0, 0, 10, 20]);
        assert_eq!(r(Mode::HalfCeil), [-10, 0, 0, 0, 10, 20]);
        assert_eq!(r(Mode::Floor), [-20, -10, -10, 0, 0, 10]);
        assert_eq!(round_instant(-15, 10, Mode::Trunc), -20);
        assert_eq!(round_instant(-15, 10, Mode::HalfEven), -20);
    }
    #[test]
    fn ratios() {
        assert_eq!(ratio(1, 3), 1.0 / 3.0);
        assert_eq!(ratio(-(1 << 60), 1 << 61), -0.5);
        assert_eq!(ratio((1 << 80) + 1, 1 << 80), 1.0);
        assert_eq!(ratio(i128::MAX / 4, 1), (i128::MAX / 4) as f64);
    }
    #[test]
    fn date_math() {
        let d = |y, m, d| Date { y, m, d };
        assert_eq!(d(2024, 1, 31).until(d(2024, 2, 29), Unit::Month), DateDur { d: 29, ..Default::default() });
        assert_eq!(d(2024, 3, 31).until(d(2024, 2, 29), Unit::Month), DateDur { m: -1, ..Default::default() });
        assert_eq!(d(2020, 2, 29).until(d(2021, 2, 28), Unit::Year), DateDur { m: 11, d: 30, ..Default::default() });
        assert_eq!(d(2021, 1, 1).week(), (53, 2020));
        assert_eq!(d(2024, 12, 30).week(), (1, 2025));
    }
}
