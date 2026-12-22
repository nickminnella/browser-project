//! Local time zone offsets from the system's zone files.
use std::cell::OnceCell;

/// Transition times with offsets in seconds, then the rule for later years.
struct Zone {
    at: Vec<(i64, i32)>,
    first: i32,
    rule: Option<Rule>,
}
struct Rule {
    std: i32,
    dst: i32,
    from: (u32, u32, u32, i32),
    to: (u32, u32, u32, i32),
}
thread_local! { static ZONE: OnceCell<Zone> = const { OnceCell::new() }; }

fn load() -> Zone {
    let utc = Zone { at: vec![], first: 0, rule: None };
    let path = match std::env::var("TZ") {
        Ok(z) if z.is_empty() || z == "UTC" => return utc,
        Ok(z) => {
            let z = z.trim_start_matches(':');
            if z.starts_with('/') {
                z.to_string()
            } else {
                format!("/usr/share/zoneinfo/{z}")
            }
        }
        Err(_) => "/etc/localtime".into(),
    };
    #[cfg(windows)]
    if let Some(z) = registry() {
        return z;
    }
    std::fs::read(path).ok().and_then(|b| parse(&b)).unwrap_or(utc)
}
/// The zone set in Windows, which has a rule for each year.
#[cfg(windows)]
fn registry() -> Option<Zone> {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::Time::*};
    // A date with a year is one day; otherwise it is, say, the last Sunday.
    let when = |y: i64, s: &SYSTEMTIME, off: i32| {
        let t = s.wHour as i32 * 3600 + s.wMinute as i32 * 60 + s.wSecond as i32;
        if s.wYear != 0 {
            days(y, s.wMonth as i64, s.wDay as i64) * 86400 + t as i64 - off as i64
        } else {
            change(y, (s.wMonth as u32, s.wDay as u32, s.wDayOfWeek as u32, t), off)
        }
    };
    let mut z = Zone { at: vec![], first: 0, rule: None };
    for y in 1970..=2037 {
        let mut i: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetTimeZoneInformationForYear(y as u16, std::ptr::null(), &mut i) } == 0 {
            return None;
        }
        let std = -(i.Bias + i.StandardBias) * 60;
        let start = days(y, 1, 1) * 86400;
        if i.StandardDate.wMonth == 0 || i.DaylightDate.wMonth == 0 {
            z.at.push((start - std as i64, std));
            z.rule = Some(Rule { std, dst: std, from: (1, 1, 0, 0), to: (1, 1, 0, 0) });
            continue;
        }
        let dst = -(i.Bias + i.DaylightBias) * 60;
        let (a, b) = (when(y, &i.DaylightDate, std), when(y, &i.StandardDate, dst));
        // South of the equator the year starts in summer time.
        let first = if a < b { std } else { dst };
        z.at.push((start - first as i64, first));
        z.at.extend(if a < b { [(a, dst), (b, std)] } else { [(b, std), (a, dst)] });
        let part = |s: &SYSTEMTIME| {
            let t = s.wHour as i32 * 3600 + s.wMinute as i32 * 60 + s.wSecond as i32;
            (s.wMonth as u32, s.wDay as u32, s.wDayOfWeek as u32, t)
        };
        z.rule = Some(Rule { std, dst, from: part(&i.DaylightDate), to: part(&i.StandardDate) });
    }
    z.first = z.at[0].1;
    z.at.dedup_by_key(|x| x.1);
    Some(z)
}
fn parse(b: &[u8]) -> Option<Zone> {
    let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize);
    if b.get(..4)? != b"TZif" || b[4] < b'2' {
        return None;
    }
    let size = |h: usize, w: usize| {
        Some(be(h + 32)? * (w + 1) + be(h + 36)? * 6 + be(h + 40)? + be(h + 28)? * (w + 4) + be(h + 24)? + be(h + 20)?)
    };
    let h = 44 + size(0, 4)?;
    let (times, types) = (be(h + 32)?, be(h + 36)?);
    let t = h + 44;
    let kinds = t + times * 8;
    let info = kinds + times;
    let off = |k: usize| Some(be(info + k * 6)? as i32);
    let mut at = vec![];
    for i in 0..times {
        at.push((
            i64::from_be_bytes(b.get(t + i * 8..t + i * 8 + 8)?.try_into().ok()?),
            off(*b.get(kinds + i)? as usize)?,
        ));
    }
    let first = if types > 0 { off(0)? } else { 0 };
    let tail = std::str::from_utf8(b.get(h + 44 + size(h, 8)?..)?).ok()?.trim();
    Some(Zone { at, first, rule: rule(tail) })
}
/// A POSIX rule such as CET-1CEST,M3.5.0,M10.5.0/3.
fn rule(s: &str) -> Option<Rule> {
    fn name(s: &str) -> &str {
        if let Some(r) = s.strip_prefix('<') {
            return r.split_once('>').map_or("", |x| x.1);
        }
        s.trim_start_matches(|c: char| c.is_ascii_alphabetic())
    }
    fn time(s: &str) -> (i32, &str) {
        let (neg, s) = match s.as_bytes().first() {
            Some(b'-') => (true, &s[1..]),
            Some(b'+') => (false, &s[1..]),
            _ => (false, s),
        };
        let e = s.find(|c: char| !c.is_ascii_digit() && c != ':').unwrap_or(s.len());
        let v = s[..e].split(':').zip([3600, 60, 1]).map(|(n, k)| n.parse::<i32>().unwrap_or(0) * k).sum::<i32>();
        (if neg { -v } else { v }, &s[e..])
    }
    fn day(s: &str) -> Option<(u32, u32, u32, i32)> {
        let (d, t) = s.split_once('/').unwrap_or((s, "2"));
        let mut n = d.strip_prefix('M')?.split('.').map(|n| n.parse::<u32>().ok());
        Some((n.next()??, n.next()??, n.next()??, time(t).0))
    }
    let (std, r) = time(name(s));
    let std = -std;
    if r.is_empty() {
        return Some(Rule { std, dst: std, from: (1, 1, 0, 0), to: (1, 1, 0, 0) });
    }
    let r = name(r);
    let (dst, r) = if r.starts_with(',') {
        (std + 3600, r)
    } else {
        let (o, r) = time(r);
        (-o, r)
    };
    let mut p = r.split(',').skip(1);
    Some(Rule { std, dst, from: day(p.next()?)?, to: day(p.next()?)? })
}
/// Days since 1970 for a civil date.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let e = y.div_euclid(400);
    let yoe = y - e * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    e * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}
/// UTC time in seconds of a change in a year: month, week, weekday and local
/// time, with the offset before the change.
fn change(y: i64, r: (u32, u32, u32, i32), off: i32) -> i64 {
    let (m, first) = (r.0 as i64, days(y, r.0 as i64, 1));
    let wd = (first + 4).rem_euclid(7);
    let mut d = first + (r.2 as i64 - wd).rem_euclid(7) + (r.1 as i64 - 1) * 7;
    let end = if m == 12 { days(y + 1, 1, 1) } else { days(y, m + 1, 1) };
    while d >= end {
        d -= 7;
    }
    d * 86400 + r.3 as i64 - off as i64
}
impl Rule {
    /// Offset at a UTC time in seconds.
    fn at(&self, t: i64) -> i32 {
        if self.std == self.dst {
            return self.std;
        }
        let mut y = 1970 + t.div_euclid(31_556_952);
        if t >= days(y + 1, 1, 1) * 86400 {
            y += 1;
        } else if t < days(y, 1, 1) * 86400 {
            y -= 1;
        }
        let (a, b) = (change(y, self.from, self.std), change(y, self.to, self.dst));
        if if a < b { t >= a && t < b } else { t >= a || t < b } {
            self.dst
        } else {
            self.std
        }
    }
}
impl Zone {
    fn at(&self, t: i64) -> i32 {
        match self.at.partition_point(|x| x.0 <= t) {
            0 if self.at.is_empty() => self.rule.as_ref().map_or(self.first, |r| r.at(t)),
            0 => self.first,
            n if n == self.at.len() => self.rule.as_ref().map_or(self.at[n - 1].1, |r| r.at(t)),
            n => self.at[n - 1].1,
        }
    }
}
/// Offset from UTC in milliseconds at a time in milliseconds. `utc` says
/// whether that time is in UTC or itself local.
pub fn offset(ms: f64, utc: bool) -> f64 {
    if !ms.is_finite() {
        return 0.0;
    }
    ZONE.with(|z| {
        let z = z.get_or_init(load);
        let t = (ms / 1000.0).floor() as i64;
        if utc {
            return z.at(t) as f64 * 1000.0;
        }
        // Skipped local times use the offset from before the change.
        let (before, after) = (z.at(t - 86400), z.at(t + 86400));
        if z.at(t - before as i64) == before || before == after {
            return before as f64 * 1000.0;
        }
        if z.at(t - after as i64) == after {
            after as f64 * 1000.0
        } else {
            before as f64 * 1000.0
        }
    })
}
