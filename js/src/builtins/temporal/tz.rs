//! Time zones: fixed offsets, and named zones from the IANA database, which
//! `jiff-tzdb` carries as compiled TZif files.
use super::iso::*;
use crate::builtins::date::days_from_civil;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
pub enum Tz {
    /// Minutes east of UTC.
    Offset(i32),
    Named(&'static str),
}
/// How to read a local time that a clock change repeats or skips.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Compatible,
    Earlier,
    Later,
    Reject,
}
pub const UTC: Tz = Tz::Named("UTC");
const SEC: i128 = 1_000_000_000;
const DAY: i64 = 86400;

/// One day in the year at which clocks change.
#[derive(Clone, Copy)]
enum When {
    /// Month, week and weekday.
    Month(i64, i64, i64),
    /// Day 1 to 365, never counting 29 February.
    Julian(i64),
    /// Day 0 to 365.
    Day(i64),
}
struct Rule {
    std: i64,
    /// Summer time offset, its start and its end in local seconds of the day.
    dst: Option<(i64, (When, i64), (When, i64))>,
}
struct Zone {
    /// Times in seconds with the offset that starts there.
    at: Vec<(i64, i64)>,
    first: i64,
    rule: Option<Rule>,
}
thread_local! { static ZONES: RefCell<HashMap<&'static str, Rc<Zone>>> = RefCell::default(); }

fn zone(name: &'static str) -> Rc<Zone> {
    ZONES.with(|z| {
        let load = || {
            let data = jiff_tzdb::get(name).and_then(|(_, b)| Zone::parse(b));
            Rc::new(data.unwrap_or(Zone { at: vec![], first: 0, rule: None }))
        };
        z.borrow_mut().entry(name).or_insert_with(load).clone()
    })
}
impl Zone {
    fn parse(b: &[u8]) -> Option<Zone> {
        let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize);
        // Counts of UTC flags, standard flags, leap seconds, times, types, names.
        let counts = |h: usize| Some([be(h + 20)?, be(h + 24)?, be(h + 28)?, be(h + 32)?, be(h + 36)?, be(h + 40)?]);
        let size = |c: [usize; 6], w: usize| c[3] * (w + 1) + c[4] * 6 + c[5] + c[2] * (w + 4) + c[1] + c[0];
        // The first part repeats the data with 32-bit times.
        let h = 44 + size(counts(0)?, 4);
        let c = counts(h)?;
        let (times, body) = (c[3], h + 44);
        let kinds = body + times * 8;
        let offset = |k: usize| Some(be(kinds + times + k * 6)? as i32 as i64);
        let mut at: Vec<(i64, i64)> = vec![];
        let first = offset(0)?;
        for i in 0..times {
            let t = i64::from_be_bytes(b.get(body + i * 8..body + i * 8 + 8)?.try_into().ok()?);
            let o = offset(*b.get(kinds + i)? as usize)?;
            // Changes of only the name do not matter here.
            if at.last().map_or(first, |x| x.1) != o {
                at.push((t, o));
            }
        }
        let tail = std::str::from_utf8(b.get(body + size(c, 8)..)?).ok()?.trim();
        Some(Zone { at, first, rule: Rule::parse(tail) })
    }
    fn offset(&self, t: i64) -> i64 {
        match self.at.partition_point(|x| x.0 <= t) {
            n if n == self.at.len() => match &self.rule {
                Some(r) => r.offset(t),
                None => self.at.last().map_or(self.first, |x| x.1),
            },
            0 => self.first,
            n => self.at[n - 1].1,
        }
    }
    /// The change nearest to `t` in one direction, not counting `t` itself.
    fn change(&self, t: i64, forward: bool) -> Option<i64> {
        let last = self.at.last().map_or(i64::MIN, |x| x.0);
        let ruled = |from: i64, to: i64| {
            let rule = self.rule.as_ref()?;
            rule.dst?;
            let mut v: Vec<i64> = (from..=to).flat_map(|y| rule.changes(y)).filter(|x| *x > last).collect();
            v.sort();
            if forward {
                v.into_iter().find(|x| *x > t)
            } else {
                v.into_iter().rfind(|x| *x < t)
            }
        };
        let y = Date::from_days(t.div_euclid(DAY)).y;
        if forward {
            let next = self.at.iter().find(|x| x.0 > t).map(|x| x.0);
            let start = Date::from_days(last.max(-1 << 40).div_euclid(DAY)).y.max(y);
            next.or_else(|| ruled(start - 1, start + 2))
        } else {
            ruled(y - 2, y + 1).or_else(|| self.at.iter().rfind(|x| x.0 < t).map(|x| x.0))
        }
    }
}
impl Rule {
    /// A POSIX rule such as CET-1CEST,M3.5.0,M10.5.0/3.
    fn parse(s: &str) -> Option<Rule> {
        fn name(s: &str) -> &str {
            match s.strip_prefix('<') {
                Some(r) => r.split_once('>').map_or("", |x| x.1),
                None => s.trim_start_matches(|c: char| c.is_ascii_alphabetic()),
            }
        }
        fn time(s: &str) -> (i64, &str) {
            let t = s.trim_start_matches(['+', '-']);
            let e = t.find(|c: char| !c.is_ascii_digit() && c != ':').unwrap_or(t.len());
            let v = t[..e].split(':').zip([3600, 60, 1]).map(|(n, k)| n.parse().unwrap_or(0) * k).sum::<i64>();
            (if s.starts_with('-') { -v } else { v }, &t[e..])
        }
        fn day(s: &str) -> Option<(When, i64)> {
            let (d, t) = s.split_once('/').unwrap_or((s, "2"));
            let when = if let Some(m) = d.strip_prefix('M') {
                let mut n = m.split('.').map_while(|n| n.parse().ok());
                When::Month(n.next()?, n.next()?, n.next()?)
            } else if let Some(j) = d.strip_prefix('J') {
                When::Julian(j.parse().ok()?)
            } else {
                When::Day(d.parse().ok()?)
            };
            Some((when, time(t).0))
        }
        if s.is_empty() {
            return None;
        }
        let (std, r) = time(name(s));
        let std = -std;
        if r.is_empty() {
            return Some(Rule { std, dst: None });
        }
        let r = name(r);
        let (dst, r) = if r.starts_with(',') {
            (std + 3600, r)
        } else {
            let (o, r) = time(r);
            (-o, r)
        };
        let mut p = r.split(',').skip(1);
        Some(Rule { std, dst: Some((dst, day(p.next()?)?, day(p.next()?)?)) })
    }
    /// Start and end of summer time in a year.
    fn changes(&self, y: i64) -> [i64; 2] {
        let Some((dst, from, to)) = self.dst else { return [i64::MAX; 2] };
        let at = |(w, t): (When, i64), off: i64| {
            let d = match w {
                When::Month(m, week, wd) => {
                    let first = days_from_civil(y, m, 1);
                    let d = (wd - (first + 4).rem_euclid(7)).rem_euclid(7) + (week - 1) * 7;
                    first + if d >= days_in_month(y, m) { d - 7 } else { d }
                }
                When::Julian(n) => days_from_civil(y, 1, 1) + n - 1 + (is_leap(y) && n > 59) as i64,
                When::Day(n) => days_from_civil(y, 1, 1) + n,
            };
            d * DAY + t - off
        };
        [at(from, self.std), at(to, dst)]
    }
    fn offset(&self, t: i64) -> i64 {
        let Some((dst, ..)) = self.dst else { return self.std };
        let y = Date::from_days((t + self.std).div_euclid(DAY)).y;
        let [a, b] = self.changes(y);
        if if a < b { t >= a && t < b } else { t >= a || t < b } {
            dst
        } else {
            self.std
        }
    }
}

/// Finds a zone by its name in any case.
pub fn named(name: &str) -> Option<Tz> {
    if name.eq_ignore_ascii_case("UTC") {
        return Some(UTC);
    }
    jiff_tzdb::get(name).map(|(n, _)| Tz::Named(n))
}
/// All zones, leaving out other names for the same zone.
pub fn names() -> impl Iterator<Item = &'static str> {
    jiff_tzdb::available().filter(|n| primary(n) == *n)
}
/// The name that all names of the same zone share.
fn primary(name: &'static str) -> &'static str {
    let links = include_str!("links.txt").lines().filter_map(|l| l.split_once(' '));
    links.filter(|l| l.0 == name).map(|l| l.1).next().unwrap_or(name)
}
/// Hours, minutes and, where needed, seconds of an offset in nanoseconds.
pub fn format_offset(ns: i64) -> String {
    let t = Time(ns.abs()).parts();
    let mut s = format!("{}{:02}:{:02}", if ns < 0 { '-' } else { '+' }, t[0], t[1]);
    if t[2..] != [0; 4] {
        s.push_str(&format!(":{:02}", t[2]));
        let f = ns.abs() % SEC as i64;
        if f != 0 {
            s.push_str(format!(".{f:09}").trim_end_matches('0'));
        }
    }
    s
}
impl Tz {
    pub fn id(self) -> String {
        match self {
            Tz::Offset(m) => format_offset(m as i64 * 60 * SEC as i64),
            Tz::Named(n) => n.into(),
        }
    }
    pub fn same(self, o: Tz) -> bool {
        match (self, o) {
            (Tz::Offset(a), Tz::Offset(b)) => a == b,
            (Tz::Named(a), Tz::Named(b)) => a == b || primary(a) == primary(b),
            _ => false,
        }
    }
    /// Offset from UTC in nanoseconds at an instant.
    pub fn offset(self, ns: i128) -> i64 {
        SEC as i64
            * match self {
                Tz::Offset(m) => m as i64 * 60,
                Tz::Named("UTC") => 0,
                Tz::Named(n) => zone(n).offset(ns.div_euclid(SEC) as i64),
            }
    }
    pub fn local(self, ns: i128) -> DateTime {
        DateTime::from_utc(ns + self.offset(ns) as i128)
    }
    /// The instants at which clocks show `t`, in order.
    pub fn instants(self, t: DateTime) -> R<Vec<i128>> {
        let utc = t.utc();
        let days = |ns: i128| if ns.abs() <= MAX_NS + DAY_NS { Ok(()) } else { Err(LIMIT) };
        let v = match self {
            Tz::Offset(m) => {
                let ns = utc - m as i128 * 60 * SEC;
                days(ns)?;
                vec![ns]
            }
            Tz::Named("UTC") => {
                days(utc)?;
                vec![utc]
            }
            Tz::Named(n) => {
                days(utc)?;
                let z = zone(n);
                let local = utc.div_euclid(SEC) as i64;
                let mut offsets = vec![z.offset(local - DAY)];
                let mut at = local - DAY;
                while let Some(c) = z.change(at, true).filter(|c| *c <= local + DAY) {
                    offsets.push(z.offset(c));
                    at = c;
                }
                let mut v: Vec<i128> =
                    offsets.into_iter().filter(|o| z.offset(local - o) == *o).map(|o| utc - o as i128 * SEC).collect();
                v.sort();
                v.dedup();
                v
            }
        };
        v.into_iter().map(check_instant).collect()
    }
    /// The instant at which clocks show `t`.
    pub fn instant(self, t: DateTime, pick: Pick) -> R<i128> {
        let v = self.instants(t)?;
        self.choose(&v, t, pick)
    }
    pub fn choose(self, v: &[i128], t: DateTime, pick: Pick) -> R<i128> {
        match (v, pick) {
            (&[one], _) => return Ok(one),
            (_, Pick::Reject) => return Err("Local time is repeated or skipped by a clock change"),
            (&[first, .., last], _) => return Ok(if pick == Pick::Later { last } else { first }),
            _ => {}
        }
        // Skipped: use the offset from before or after the gap.
        let utc = t.utc();
        let (before, after) = (self.offset(utc - DAY_NS), self.offset(utc + DAY_NS));
        check_instant(utc - if pick == Pick::Earlier { after } else { before } as i128)
    }
    pub fn start_of_day(self, d: Date) -> R<i128> {
        let t = d.at(Time::MIDNIGHT);
        if let Some(first) = self.instants(t)?.first() {
            return Ok(*first);
        }
        // Midnight is skipped: the day starts with the clock change.
        let before = t.utc() - DAY_NS;
        check_instant(self.change(before, true).unwrap_or(before))
    }
    /// The nearest clock change after or before an instant.
    pub fn change(self, ns: i128, forward: bool) -> Option<i128> {
        let Tz::Named(n) = self else { return None };
        if n == "UTC" {
            return None;
        }
        let sec = if forward { ns.div_euclid(SEC) } else { -(-ns).div_euclid(SEC) };
        zone(n).change(sec as i64, forward).map(|t| t as i128 * SEC).filter(|t| t.abs() <= MAX_NS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(y: i64, m: i64, d: i64, h: i64) -> DateTime {
        Date { y, m, d }.at(Time::from_parts([h, 30, 0, 0, 0, 0]))
    }
    #[test]
    fn clock_changes() {
        let ny = named("america/new_york").unwrap();
        assert_eq!(ny.id(), "America/New_York");
        assert_eq!(ny.instants(at(2024, 3, 10, 2)).unwrap().len(), 0);
        assert_eq!(ny.instants(at(2024, 11, 3, 1)).unwrap().len(), 2);
        assert_eq!(ny.local(ny.instant(at(2024, 3, 10, 2), Pick::Compatible).unwrap()), at(2024, 3, 10, 3));
        assert_eq!(ny.local(ny.instant(at(2090, 3, 12, 2), Pick::Earlier).unwrap()), at(2090, 3, 12, 1));
        let next = ny.change(at(2024, 6, 1, 0).utc(), true).unwrap();
        assert_eq!(DateTime::from_utc(next), Date { y: 2024, m: 11, d: 3 }.at(Time(6 * 3600 * SEC as i64)));
        assert!(ny.change(next, false).unwrap() < next);
        assert!(ny.change(at(1800, 1, 1, 0).utc(), false).is_none());
    }
    #[test]
    fn unusual_zones() {
        // Samoa skipped a whole day.
        let apia = named("Pacific/Apia").unwrap();
        assert!(apia.instants(at(2011, 12, 30, 12)).unwrap().is_empty());
        // Summer time in Lord Howe is half an hour.
        let howe = named("Australia/Lord_Howe").unwrap();
        assert_eq!(howe.offset(at(2050, 1, 1, 0).utc()), 11 * 3600 * SEC as i64);
        assert_eq!(howe.offset(at(2050, 7, 1, 0).utc()), 21 * 1800 * SEC as i64);
        assert_eq!(named("Africa/Monrovia").unwrap().offset(0), -2670 * SEC as i64);
        assert!(named("Asia/Calcutta").unwrap().same(named("Asia/Kolkata").unwrap()));
        assert!(!named("Europe/Oslo").unwrap().same(named("Europe/Berlin").unwrap()));
    }
}
