//! Durations measured from a point in time: rounding to calendar units and
//! to days of varying length.
use super::*;

/// The starting point: a local time, in a time zone or not.
#[derive(Clone, Copy)]
pub struct Origin {
    pub at: DateTime,
    pub zone: Option<Tz>,
    /// `at` in nanoseconds since 1970.
    pub ns: i128,
}
impl Origin {
    pub fn plain(at: DateTime) -> Origin {
        Origin { at, zone: None, ns: at.utc() }
    }
    pub fn zoned(ns: i128, z: Tz) -> Origin {
        Origin { at: z.local(ns), zone: Some(z), ns }
    }
    fn instant(&self, t: DateTime) -> R<i128> {
        match self.zone {
            Some(z) => z.instant(t, Pick::Compatible),
            None => Ok(t.utc()),
        }
    }
    /// The point in time after a date duration.
    fn after(&self, d: DateDur) -> R<i128> {
        self.instant(self.at.date.add(d, true)?.at(self.at.time))
    }
    /// The point in time after a duration.
    pub fn add(&self, s: Span) -> R<i128> {
        match self.zone {
            Some(z) => add_zoned(self.ns, z, s, true),
            None => {
                let (time, days) = self.at.time.add(s.time);
                let date = self.at.date.add(DateDur { d: s.date.d + days, ..s.date }, true)?;
                Ok(date.at(time).utc())
            }
        }
    }
    fn until(&self, to: i128, largest: Unit) -> R<Span> {
        match self.zone {
            Some(z) => until_zoned(self.ns, to, z, largest),
            None => {
                let to = DateTime::from_utc(to);
                self.at.check()?;
                to.check()?;
                self.at.until(to, largest)
            }
        }
    }
    /// The rounded distance to another point in time.
    pub fn rounded(&self, to: i128, d: Diff) -> R<Span> {
        if self.zone.is_none() && self.ns == to {
            return Ok(Span::default());
        }
        if self.zone.is_some() && !d.largest.is_date() {
            return Ok(Span { time: round(to - self.ns, d.inc * d.smallest.ns(), d.mode), ..Span::default() });
        }
        let s = self.until(to, d.largest)?;
        self.round(s, to, d)
    }
    /// The distance to another point in time in one unit, with a fraction.
    pub fn total(&self, to: i128, unit: Unit) -> R<f64> {
        if self.zone.is_none() && self.ns == to {
            return Ok(0.0);
        }
        if self.zone.is_some() && !unit.is_date() {
            return Ok(ratio(to - self.ns, unit.ns()));
        }
        let s = self.until(to, unit)?;
        if unit.is_calendar() || self.zone.is_some() && unit == Unit::Day {
            let sign = if s.sign() < 0 { -1 } else { 1 };
            return Ok(self.nudge_calendar(sign, s, to, 1, unit, Mode::Trunc)?.total);
        }
        Ok(ratio(add_days(s.time, s.date.d)?, unit.ns()))
    }

    /// Rounds the distance `s` between this point and `to`.
    pub fn round(&self, s: Span, to: i128, d: Diff) -> R<Span> {
        if d.smallest == Unit::Ns && d.inc == 1 {
            return Ok(s);
        }
        let sign = if s.sign() < 0 { -1 } else { 1 };
        let n = if d.smallest.is_calendar() || self.zone.is_some() && d.smallest == Unit::Day {
            self.nudge_calendar(sign, s, to, d.inc, d.smallest, d.mode)?
        } else if let Some(z) = self.zone {
            self.nudge_zoned(sign, s, z, d)?
        } else {
            nudge_time(s, to, d)?
        };
        if n.grew && d.smallest != Unit::Week {
            return self.bubble(sign, n, d.largest, d.smallest.min(Unit::Day));
        }
        Ok(n.span)
    }
    /// Two neighbouring multiples of the unit and the times they stand for.
    fn window(&self, sign: i64, s: Span, inc: i128, unit: Unit, next: bool) -> R<Window> {
        let d = s.date;
        let steps = |n: i64| {
            let r1 = round(n as i128, inc, Mode::Trunc) as i64 + if next { inc as i64 * sign } else { 0 };
            (r1, r1 + inc as i64 * sign)
        };
        let ((r1, r2), make): (_, fn(DateDur, i64) -> DateDur) = match unit {
            Unit::Year => (steps(d.y), |_, y| DateDur { y, ..DateDur::default() }),
            Unit::Month => (steps(d.m), |d, m| DateDur { y: d.y, m, ..DateDur::default() }),
            Unit::Week => {
                let start = self.at.date.add(DateDur { w: 0, d: 0, ..d }, true)?;
                let w = start.until(start.add_days(d.d), Unit::Week).w;
                (steps(d.w + w), |d, w| DateDur { w, d: 0, ..d })
            }
            _ => (steps(d.d), |d, n| DateDur { d: n, ..d }),
        };
        let (from, to) = (make(d, r1), make(d, r2));
        Ok(Window {
            r1,
            start: if r1 == 0 && from.sign() == 0 { self.ns } else { self.after(from)? },
            end: self.after(to)?,
            from,
            to,
        })
    }
    fn nudge_calendar(&self, sign: i64, s: Span, to: i128, inc: i128, unit: Unit, mode: Mode) -> R<Nudged> {
        let within = |w: &Window| {
            let k = sign as i128;
            w.start * k <= to * k && to * k <= w.end * k
        };
        let mut w = self.window(sign, s, inc, unit, false)?;
        let mut grew = false;
        if !within(&w) {
            // A clock change moved the target past the end.
            w = self.window(sign, s, inc, unit, true)?;
            grew = true;
        }
        let (part, whole) = ((to - w.start).abs(), (w.end - w.start).abs());
        if whole == 0 || !within(&w) {
            return Err(LIMIT);
        }
        let total = ratio(w.r1 as i128 * whole + part * inc * sign as i128, whole);
        let up = nudge(mode, sign < 0, w.r1, inc, part, whole);
        let (date, at) = if up { (w.to, w.end) } else { (w.from, w.start) };
        Ok(Nudged { span: Span { date, time: 0 }, at, grew: grew || up, total })
    }
    fn nudge_zoned(&self, sign: i64, s: Span, z: Tz, d: Diff) -> R<Nudged> {
        let start = self.at.date.add(s.date, true)?;
        let (time, step) = (self.at.time, d.inc * d.smallest.ns());
        let from = z.instant(start.at(time), Pick::Compatible)?;
        let to = z.instant(start.add_days(sign).at(time), Pick::Compatible)?;
        let mut t = round(s.time, step, d.mode);
        let beyond = t - (to - from);
        let grew = beyond.signum() != -sign as i128;
        let mut date = s.date;
        let mut at = from + t;
        if grew {
            date.d += sign;
            t = round(beyond, step, d.mode);
            at = to + t;
        }
        Ok(Nudged { span: Span { date, time: t }, at, grew, total: 0.0 })
    }
    /// Carries a rounded-up duration into larger units.
    fn bubble(&self, sign: i64, n: Nudged, largest: Unit, smallest: Unit) -> R<Span> {
        let mut s = n.span;
        for unit in [Unit::Week, Unit::Month, Unit::Year] {
            if unit >= smallest || unit < largest || unit == Unit::Week && largest != Unit::Week {
                continue;
            }
            let d = s.date;
            let next = match unit {
                Unit::Year => DateDur { y: d.y + sign, ..DateDur::default() },
                Unit::Month => DateDur { y: d.y, m: d.m + sign, ..DateDur::default() },
                _ => DateDur { w: d.w + sign, d: 0, ..d },
            };
            if (n.at - self.after(next)?).signum() == -sign as i128 {
                break;
            }
            s = Span { date: next, time: 0 };
        }
        Ok(s)
    }
}
struct Window {
    r1: i64,
    start: i128,
    end: i128,
    from: DateDur,
    to: DateDur,
}
struct Nudged {
    span: Span,
    /// The point in time after the rounded duration.
    at: i128,
    /// Rounding may have filled up a larger unit.
    grew: bool,
    total: f64,
}
fn nudge_time(s: Span, to: i128, d: Diff) -> R<Nudged> {
    let t = add_days(s.time, s.date.d)?;
    let r = check_time(round(t, d.inc * d.smallest.ns(), d.mode))?;
    let (before, after) = (t / DAY_NS, r / DAY_NS);
    let days = if d.largest.is_date() { after } else { 0 };
    Ok(Nudged {
        span: Span { date: DateDur { d: days as i64, ..s.date }, time: r - days * DAY_NS },
        at: to + r - t,
        grew: (after - before).signum() == t.signum(),
        total: 0.0,
    })
}
pub fn add_zoned(ns: i128, z: Tz, s: Span, constrain: bool) -> R<i128> {
    if s.date.sign() == 0 {
        return check_instant(ns + s.time);
    }
    let t = z.local(ns);
    let t = t.date.add(s.date, constrain)?.at(t.time).check()?;
    check_instant(z.instant(t, Pick::Compatible)? + s.time)
}
fn until_zoned(a: i128, b: i128, z: Tz, largest: Unit) -> R<Span> {
    let (from, to) = (z.local(a), z.local(b));
    if from.date == to.date {
        return Ok(Span { time: b - a, ..Span::default() });
    }
    let sign = if b < a { -1 } else { 1 };
    // Leave out days until the rest goes in the right direction.
    let behind = (to.time.0 - from.time.0).signum() == -sign;
    for n in behind as i64..=if sign == 1 { 2 } else { 1 } {
        let mid = to.date.add_days(-n * sign);
        let time = b - z.instant(mid.at(from.time), Pick::Compatible)?;
        if time.signum() != -sign as i128 {
            return Ok(Span { date: from.date.until(mid, largest.min(Unit::Day)), time });
        }
    }
    Err(LIMIT)
}
