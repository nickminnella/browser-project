//! The RFC 9557 strings that Temporal reads.
use super::iso::*;

/// What a string has to describe.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    DateTime,
    /// Needs a time zone in brackets.
    Zoned,
    /// Needs a time and an offset.
    Instant,
    Time,
    YearMonth,
    MonthDay,
}
#[derive(Clone, Default)]
pub struct Parsed {
    pub year: Option<i64>,
    pub month: i64,
    pub day: i64,
    pub time: Option<Time>,
    /// The time was given in UTC with a Z.
    pub z: bool,
    pub offset: Option<Offset>,
    pub zone: Option<String>,
    pub calendar: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Offset {
    pub ns: i64,
    /// Seconds were given.
    pub exact: bool,
}
impl Parsed {
    pub fn date(&self) -> Date {
        Date { y: self.year.unwrap_or(1972), m: self.month, d: self.day }
    }
    pub fn datetime(&self) -> DateTime {
        self.date().at(self.time.unwrap_or(Time::MIDNIGHT))
    }
}

struct Cursor<'a> {
    s: &'a [u8],
    i: usize,
}
impl Cursor<'_> {
    fn peek(&self) -> u8 {
        self.s.get(self.i).copied().unwrap_or(0)
    }
    fn end(&self) -> bool {
        self.i >= self.s.len()
    }
    fn eat(&mut self, c: u8) -> bool {
        let y = !self.end() && self.peek() == c;
        self.i += y as usize;
        y
    }
    /// Exactly `n` digits with a value in the range.
    fn num(&mut self, n: usize, lo: i64, hi: i64) -> Option<i64> {
        let t = self.s.get(self.i..self.i + n)?;
        if !t.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.i += n;
        Some(t.iter().fold(0, |a, c| a * 10 + (c - b'0') as i64)).filter(|v| (lo..=hi).contains(v))
    }
    /// Up to nine digits after a decimal separator, in billionths.
    fn fraction(&mut self) -> Option<Option<i64>> {
        if !matches!(self.peek(), b'.' | b',') {
            return Some(None);
        }
        self.i += 1;
        let start = self.i;
        let mut v = 0;
        while self.peek().is_ascii_digit() {
            v = v * 10 + (self.peek() - b'0') as i64;
            self.i += 1;
            if self.i - start > 9 {
                return None;
            }
        }
        let n = self.i - start;
        (n > 0).then(|| Some(v * 10i64.pow(9 - n as u32)))
    }
    fn year(&mut self) -> Option<i64> {
        let neg = self.peek() == b'-';
        if neg || self.peek() == b'+' {
            self.i += 1;
            let y = self.num(6, 0, 999_999)?;
            return if neg { (y != 0).then_some(-y) } else { Some(y) };
        }
        self.num(4, 0, 9999)
    }
    /// Hours with optional minutes and seconds, in nanoseconds, and whether
    /// seconds were given.
    fn clock(&mut self, max_sec: i64) -> Option<(i64, bool)> {
        let h = self.num(2, 0, 23)?;
        let sep = self.eat(b':');
        if !sep && !self.peek().is_ascii_digit() {
            return Some((h * 3_600_000_000_000, false));
        }
        let m = self.num(2, 0, 59)?;
        let more = if sep { self.eat(b':') } else { self.peek().is_ascii_digit() };
        let (mut s, mut f) = (0, 0);
        if more {
            s = self.num(2, 0, max_sec)?.min(59);
            f = self.fraction()?.unwrap_or(0);
        }
        Some((((h * 60 + m) * 60 + s) * 1_000_000_000 + f, more))
    }
    fn offset(&mut self) -> Option<Offset> {
        let neg = self.peek() == b'-';
        self.i += 1;
        let (ns, exact) = self.clock(59)?;
        Some(Offset { ns: if neg { -ns } else { ns }, exact })
    }
    /// A time, then an optional offset.
    fn time(&mut self, out: &mut Parsed) -> Option<()> {
        out.time = Some(Time(self.clock(60)?.0));
        match self.peek() {
            b'Z' | b'z' => {
                self.i += 1;
                out.z = true;
            }
            b'+' | b'-' => out.offset = Some(self.offset()?),
            _ => {}
        }
        Some(())
    }
    fn datetime(&mut self, out: &mut Parsed) -> Option<()> {
        out.year = Some(self.year()?);
        let sep = self.eat(b'-');
        out.month = self.num(2, 1, 12)?;
        if sep != self.eat(b'-') {
            return None;
        }
        out.day = self.num(2, 1, days_in_month(out.year?, out.month))?;
        if matches!(self.peek(), b'T' | b't' | b' ') {
            self.i += 1;
            self.time(out)?;
        }
        Some(())
    }
    fn year_month(&mut self, out: &mut Parsed) -> Option<()> {
        out.year = Some(self.year()?);
        self.eat(b'-');
        out.month = self.num(2, 1, 12)?;
        out.day = 1;
        Some(())
    }
    fn month_day(&mut self, out: &mut Parsed) -> Option<()> {
        if self.eat(b'-') && !self.eat(b'-') {
            return None;
        }
        out.month = self.num(2, 1, 12)?;
        self.eat(b'-');
        out.day = self.num(2, 1, days_in_month(1972, out.month))?;
        Some(())
    }
    /// The bracketed parts up to the end of the string.
    fn annotations(&mut self, out: &mut Parsed) -> Option<()> {
        let (mut first, mut calendars, mut critical_calendar) = (true, 0, false);
        while self.eat(b'[') {
            let critical = self.eat(b'!');
            let n = self.s[self.i..].iter().position(|c| *c == b']')?;
            let t = std::str::from_utf8(&self.s[self.i..self.i + n]).ok()?;
            self.i += n + 1;
            match t.split_once('=') {
                Some((k, v)) => {
                    let ok = |c: u8, lead: bool| {
                        c.is_ascii_lowercase() || c == b'_' || !lead && (c.is_ascii_digit() || c == b'-')
                    };
                    if k.is_empty() || !k.bytes().enumerate().all(|(i, c)| ok(c, i == 0)) || !annotation_value(v) {
                        return None;
                    }
                    if k == "u-ca" {
                        calendars += 1;
                        critical_calendar |= critical;
                        if out.calendar.is_none() {
                            out.calendar = Some(v.into());
                        }
                    } else if critical {
                        return None;
                    }
                }
                None if first && (zone_name(t) || offset_zone(t).is_some()) => out.zone = Some(t.into()),
                None => return None,
            }
            first = false;
        }
        (self.end() && !(calendars > 1 && critical_calendar)).then_some(())
    }
}
/// Groups of letters and digits joined by hyphens.
pub fn annotation_value(s: &str) -> bool {
    s.split('-').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric()))
}
fn zone_name(s: &str) -> bool {
    s.split('/').all(|p| {
        p.bytes().enumerate().all(|(i, c)| {
            c.is_ascii_alphabetic()
                || matches!(c, b'.' | b'_')
                || i > 0 && (c.is_ascii_digit() || matches!(c, b'-' | b'+'))
        }) && !p.is_empty()
    })
}
/// Minutes of a time zone such as +05:30.
pub fn offset_zone(s: &str) -> Option<i32> {
    let o = offset(s)?;
    (!o.exact).then_some((o.ns / 60_000_000_000) as i32)
}
/// A whole string that is a UTC offset.
pub fn offset(s: &str) -> Option<Offset> {
    let mut c = Cursor { s: s.as_bytes(), i: 0 };
    if !matches!(c.peek(), b'+' | b'-') {
        return None;
    }
    c.offset().filter(|_| c.end())
}

fn parse_as(s: &str, goal: Goal) -> Option<Parsed> {
    let full = |time_only: bool| -> Option<Parsed> {
        let mut out = Parsed::default();
        let mut c = Cursor { s: s.as_bytes(), i: 0 };
        if time_only {
            let marked = matches!(c.peek(), b'T' | b't');
            c.i += marked as usize;
            c.time(&mut out)?;
            // Without the T, what could also be a date is not a time.
            let head = &s.as_bytes()[..c.i];
            let is = |f: fn(&mut Cursor, &mut Parsed) -> Option<()>| {
                let mut c = Cursor { s: head, i: 0 };
                f(&mut c, &mut Parsed::default()).is_some() && c.end()
            };
            if !marked && (is(|c, o| c.year_month(o)) || is(|c, o| c.month_day(o))) {
                return None;
            }
        } else {
            c.datetime(&mut out)?;
        }
        c.annotations(&mut out)?;
        Some(out)
    };
    let short = |f: fn(&mut Cursor, &mut Parsed) -> Option<()>| -> Option<Parsed> {
        let mut out = Parsed::default();
        let mut c = Cursor { s: s.as_bytes(), i: 0 };
        f(&mut c, &mut out)?;
        c.annotations(&mut out)?;
        Some(out).filter(|o| o.calendar.as_ref().is_none_or(|c| c.eq_ignore_ascii_case("iso8601")))
    };
    let local = |p: &Parsed| !p.z;
    match goal {
        Goal::DateTime => full(false).filter(local),
        Goal::Zoned => full(false).filter(|p| p.zone.is_some()),
        Goal::Instant => full(false).filter(|p| p.time.is_some() && (p.z || p.offset.is_some())),
        Goal::Time => full(true).or_else(|| full(false).filter(|p| p.time.is_some())).filter(local),
        Goal::YearMonth => short(|c, o| c.year_month(o)).or_else(|| full(false).filter(local)),
        Goal::MonthDay => short(|c, o| c.month_day(o)).or_else(|| full(false).filter(local)),
    }
}
/// Reads a string that fits any of the goals.
pub fn parse(s: &str, goals: &[Goal]) -> R<Parsed> {
    goals.iter().find_map(|g| parse_as(s, *g)).ok_or("Cannot parse the string as the wanted date or time")
}

/// An ISO 8601 duration such as P1Y2M3DT4H5M6.7S.
pub fn duration(s: &str) -> R<Dur> {
    read_duration(s).ok_or("Cannot parse the string as a duration")?.check()
}
fn read_duration(s: &str) -> Option<Dur> {
    let up = s.to_ascii_uppercase();
    let mut c = Cursor { s: up.as_bytes(), i: 0 };
    let neg = c.eat(b'-');
    if !neg {
        c.eat(b'+');
    }
    if !c.eat(b'P') {
        return None;
    }
    let mut f = [0.0; 10];
    // The designators still allowed at this point.
    let (mut next, mut any, mut in_time) = (0, false, false);
    const NAMES: &[u8; 7] = b"YMWDHMS";
    while !c.end() {
        if !in_time && c.eat(b'T') {
            in_time = true;
            next = 4;
            any = false;
            continue;
        }
        let st = c.i;
        while c.peek().is_ascii_digit() {
            c.i += 1;
        }
        let v: f64 = up.get(st..c.i).filter(|t| !t.is_empty())?.parse().ok()?;
        let frac = c.fraction()?;
        let (lo, hi) = if in_time { (next, 7) } else { (next, 4) };
        let k = lo + NAMES[lo..hi].iter().position(|n| *n == c.peek())?;
        c.i += 1;
        f[k] = v;
        any = true;
        next = k + 1;
        if let Some(frac) = frac {
            if !in_time || !c.end() {
                return None;
            }
            // Hours are 3600 seconds and minutes 60, so this is exact.
            let mut ns = frac * [3600, 60, 1][k - 4];
            for (j, (u, _)) in UNITS.iter().enumerate().skip(k + 1) {
                f[j] = (ns / u.ns() as i64) as f64;
                ns %= u.ns() as i64;
            }
        }
    }
    any.then_some(Dur(if neg { f.map(|v| 0.0 - v) } else { f }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ok(s: &str, g: Goal) -> bool {
        parse(s, &[g]).is_ok()
    }
    #[test]
    fn dates() {
        for s in
            ["2024-02-29", "20240229T10", "+002024-02-29 10:11:60.123456789", "2024-02-29T10:11+01:30[!u-ca=iso8601]"]
        {
            assert!(ok(s, Goal::DateTime), "{s}");
        }
        for s in [
            "2023-02-29",
            "-000000-01-01",
            "2024-0229",
            "2024-02-29+01",
            "2024-02-29T10:1130",
            "2024-02-29T10Z",
            "2024-02-29[!x=y]",
        ] {
            assert!(!ok(s, Goal::DateTime), "{s}");
        }
    }
    #[test]
    fn times() {
        for s in ["10", "T1214", "1314", "10:30:00.5", "0230", "2021-13", "2024-01-01T10"] {
            assert!(ok(s, Goal::Time), "{s}");
        }
        for s in ["1214", "0229", "12-14", "202112", "2021-12", "2024-01-01", "24:00"] {
            assert!(!ok(s, Goal::Time), "{s}");
        }
    }
    #[test]
    fn durations() {
        assert_eq!(
            duration("-P1Y2M3W4DT5H6M7.008009001S").unwrap().0,
            [-1.0, -2.0, -3.0, -4.0, -5.0, -6.0, -7.0, -8.0, -9.0, -1.0]
        );
        assert_eq!(duration("PT1.5H").unwrap().0[5], 30.0);
        for s in ["P", "PT", "P1H", "PT1.5H1M", "P1DT", "P1.5D", "P1M1Y"] {
            assert!(duration(s).is_err(), "{s}");
        }
    }
}
