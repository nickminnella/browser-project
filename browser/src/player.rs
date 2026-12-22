//! The audio and video elements: what scripts see, and the controls.
use crate::audio;
use crate::bind::*;
use crate::css::Color;
use crate::dom::{Id, DOC};
use crate::media::{self, Player};
use crate::net::{Event, Request, Url};
use crate::page::{next_id, pg, Page};
use crate::raster::{Bitmap, Clip, Mat, Path, Rect, Src, Surf};
use crate::text::Tx;
use js::value::*;
use js::{Res, Vm};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

const OK: Res = Ok(Value::UNDEF);
/// A picture for the screen, the number of the shown picture, and how much smaller it is.
type Shown = (u64, usize, Rc<Bitmap>);

/// State of one element.
pub struct Playing {
    player: Option<Arc<Player>>,
    /// Marks messages from the network and the player.
    id: u32,
    url: String,
    /// Sources that are left to try, with their elements.
    rest: VecDeque<(Id, String)>,
    source: Id,
    pub paused: bool,
    pub ended: bool,
    seeking: bool,
    waiting: bool,
    ready: u8,
    network: u8,
    error: Option<(u8, String)>,
    volume: f64,
    muted: Option<bool>,
    rate: f64,
    default_rate: f64,
    autoplay: bool,
    /// Where to start once the file is open.
    start: f64,
    duration: f64,
    shown: u64,
    said: Instant,
    /// The page waits for this element before it counts as loaded.
    holds: bool,
    /// The rest of the file is only loaded when it is played.
    parked: bool,
    /// Bytes of an answer that are already there.
    skip: u64,
    pub w: u32,
    pub h: u32,
    map: RefCell<Option<Shown>>,
    /// Where Web Audio finds the sound of this element.
    tap: Option<Arc<crate::webaudio::Slot>>,
}
impl Drop for Playing {
    fn drop(&mut self) {
        if let Some(p) = &self.player {
            p.close();
        }
    }
}
impl Playing {
    fn new() -> Playing {
        Playing {
            player: None,
            id: 0,
            url: String::new(),
            rest: VecDeque::new(),
            source: 0,
            paused: true,
            ended: false,
            seeking: false,
            waiting: false,
            ready: 0,
            network: 0,
            error: None,
            volume: 1.0,
            muted: None,
            rate: 1.0,
            default_rate: 1.0,
            autoplay: true,
            start: 0.0,
            duration: f64::NAN,
            shown: 0,
            said: Instant::now(),
            holds: false,
            parked: false,
            skip: 0,
            w: 0,
            h: 0,
            map: RefCell::new(None),
            tap: None,
        }
    }
    fn time(&self) -> f64 {
        match &self.player {
            Some(p) if self.ready > 0 => p.time(),
            _ => self.start,
        }
    }
    /// The current picture, `k` times smaller than it is.
    pub fn bitmap(&self, k: usize) -> Option<Rc<Bitmap>> {
        let s = self.player.as_ref()?.state();
        let (n, pic) = (s.shown, s.pic.clone()?);
        drop(s);
        let mut m = self.map.borrow_mut();
        if let Some((a, b, i)) = &*m {
            if *a == n && *b == k {
                return Some(i.clone());
            }
        }
        // The memory of the last picture is used again.
        let mut px = m.take().and_then(|x| Rc::try_unwrap(x.2).ok()).map_or(vec![], |b| b.px);
        let (w, h) = pic.pixels(k, &mut px);
        let b = Rc::new(Bitmap { w: w as u32, h: h as u32, px });
        *m = Some((n, k, b.clone()));
        Some(b)
    }
}
fn plug(m: &Playing) {
    if let Some(t) = &m.tap {
        let v = m.player.as_ref().map(|p| p.voice.clone());
        if let Some(v) = &v {
            v.taken.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        *t.0.lock().unwrap() = v;
    }
}
/// Leads the sound of an element into Web Audio from now on.
pub fn tap(i: Id) -> Arc<crate::webaudio::Slot> {
    let m = el(i);
    let t = m.tap.get_or_insert_with(Default::default).clone();
    plug(m);
    t
}
fn el(i: Id) -> &'static mut Playing {
    pg().d.extra(i).media.get_or_insert_with(|| Box::new(Playing::new()))
}
pub fn is(p: &Page, i: Id) -> bool {
    matches!(p.d.tag(i), "audio" | "video") && p.d.is_html(i, p.d.tag(i))
}
fn muted(p: &Page, i: Id, m: &Playing) -> bool {
    m.muted.unwrap_or(p.d.attr(i, "muted").is_some())
}
fn volume(i: Id) {
    let (p, m) = (pg(), el(i));
    if let Some(q) = &m.player {
        q.set_volume(if muted(p, i, m) { 0.0 } else { m.volume as f32 });
    }
}
fn later(i: Id, ty: &'static str) {
    pg().tasks.push_back(Box::new(move |vm| {
        fire(vm, Tgt::Node(i), ty, 0);
    }));
}

/// Starts over with the sources that the element names now.
pub fn load(vm: &mut Vm, i: Id) {
    let p = pg();
    let m = el(i);
    stop(p, m);
    if m.network != 0 {
        fire(vm, Tgt::Node(i), "abort", 0);
        fire(vm, Tgt::Node(i), "emptied", 0);
        if !el(i).paused {
            el(i).paused = true;
            settle(vm, i, "AbortError", "The play() request was interrupted by a new load request.");
        }
    }
    let m = el(i);
    m.player = None;
    m.rest.clear();
    m.error = None;
    m.ended = false;
    m.seeking = false;
    m.waiting = false;
    m.ready = 0;
    m.start = 0.0;
    m.duration = f64::NAN;
    m.autoplay = true;
    m.rate = m.default_rate;
    m.source = 0;
    m.shown = 0;
    m.map.take();
    if let Some(s) = p.d.attr(i, "src") {
        m.rest.push_back((0, s.to_string()));
    } else {
        for k in p.d.kid_elems(i) {
            if let (true, Some(s)) = (p.d.is_html(k, "source"), p.d.attr(k, "src")) {
                if p.d.attr(k, "type").is_none_or(|t| !media::can_play(t).is_empty()) {
                    m.rest.push_back((k, s.to_string()));
                }
            }
        }
    }
    if m.rest.is_empty() {
        m.network = 0;
        return;
    }
    m.network = 3;
    p.relayout = true;
    next(i);
}
fn hold(p: &mut Page, m: &mut Playing, on: bool) {
    if m.holds != on {
        m.holds = on;
        p.hold(on);
    }
}
fn stop(p: &mut Page, m: &mut Playing) {
    if m.id != 0 {
        p.net.cancel(m.id);
        p.media.remove(&m.id);
        m.id = 0;
    }
    if let Some(q) = m.player.take() {
        q.close();
    }
    hold(p, m, false);
}
/// Tries the next source.
fn next(i: Id) {
    let (p, m) = (pg(), el(i));
    stop(p, m);
    let Some((k, s)) = m.rest.pop_front() else {
        m.network = 3;
        if m.source == 0 {
            m.error = Some((4, "The element has no supported sources.".into()));
            later(i, "error");
        }
        p.tasks.push_back(Box::new(move |vm| {
            settle(vm, i, "NotSupportedError", "The element has no supported sources.");
        }));
        return;
    };
    m.source = k;
    let Some(u) = Url::parse(s.trim(), Some(&p.base)).filter(|_| !s.trim().is_empty()) else {
        return failed(i);
    };
    m.url = u.href();
    m.network = 2;
    let preload = p.d.attr(i, "preload").unwrap_or("");
    let auto = p.d.attr(i, "autoplay").is_some() && m.autoplay;
    later(i, "loadstart");
    if preload.eq_ignore_ascii_case("none") && !auto && m.paused {
        m.network = 1;
        later(i, "suspend");
        return;
    }
    open(i);
}
fn failed(i: Id) {
    let k = el(i).source;
    if k != 0 {
        later(k, "error");
    }
    next(i);
}
/// Starts the player and the download.
fn open(i: Id) {
    let (p, m) = (pg(), el(i));
    if m.player.is_some() || m.url.is_empty() {
        return;
    }
    if m.url.starts_with("file:") && p.url.scheme.starts_with("http") {
        (p.env.log)("network", "pages from the web cannot read files");
        return failed(i);
    }
    let id = next_id();
    let path = m.url.split(['?', '#']).next().unwrap_or("");
    let ext = path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map_or("", |x| x.1);
    let ext = if ext.len() < 6 { ext.to_ascii_lowercase() } else { String::new() };
    let Ok(q) = Player::new(id, p.net.port(), p.room.clone(), ext) else { return failed(i) };
    if let Some(t) = m.url.split_once("#t=").and_then(|x| x.1.split(',').next()?.parse::<f64>().ok()) {
        m.start = t;
    }
    if m.start > 0.0 {
        q.seek(m.start);
    }
    m.network = 2;
    m.skip = 0;
    m.parked = false;
    m.id = id;
    p.media.insert(id, i);
    m.player = Some(q.clone());
    plug(m);
    volume(i);
    hold(p, m, true);
    if let Some(r) = crate::net::local_media(&m.url) {
        match r {
            Ok(f) => q.feed.set_file(f),
            Err(e) => {
                (p.env.log)("network", &e);
                failed(i);
            }
        }
        return;
    }
    ask(p, i, m, 0);
}
fn ask(p: &mut Page, i: Id, m: &mut Playing, from: u64) {
    let mut h = vec![("Accept".to_string(), "*/*".to_string()), ("Accept-Encoding".into(), "identity".into())];
    if from > 0 {
        h.push(("Range".into(), format!("bytes={from}-")));
    }
    let to = Url::parse(&m.url, None);
    if p.url.scheme.starts_with("http") {
        h.push(("Referer".into(), crate::page::referer(&p.url, &to)));
    }
    let cors = p.d.attr(i, "crossorigin").is_some();
    let origin = if cors { p.url.origin() } else { String::new() };
    let r = Request {
        method: "GET".into(),
        url: m.url.clone(),
        headers: h,
        cookies: true,
        stream: true,
        cors,
        origin,
        ..Default::default()
    };
    p.net.send(m.id, r);
}
/// Loads the part that was left out.
fn resume(p: &mut Page, i: Id, m: &mut Playing) {
    if !m.parked {
        return;
    }
    m.parked = false;
    m.network = 2;
    let Some(q) = m.player.clone() else { return };
    p.media.remove(&m.id);
    m.id = next_id();
    q.set_id(m.id);
    p.media.insert(m.id, i);
    ask(p, i, m, q.feed.len());
}

/// News from the network or the player.
pub fn message(vm: &mut Vm, i: Id, ev: Event) {
    let (p, m) = (pg(), el(i));
    let Some(q) = m.player.clone() else { return };
    match ev {
        Event::Head(r) => {
            let have = q.feed.len();
            if r.status / 100 != 2 {
                (p.env.log)("network", &format!("{} answered {}", r.url, r.status));
                if have == 0 {
                    failed(i);
                }
                return;
            }
            let n: Option<u64> = r.header("content-length").and_then(|v| v.parse().ok());
            m.skip = if r.status == 206 { 0 } else { have };
            if let Some(n) = n {
                q.feed.set_total(if r.status == 206 { have + n } else { n });
            }
        }
        Event::Chunk(b) => {
            let k = (m.skip.min(b.len() as u64)) as usize;
            m.skip -= k as u64;
            if b.len() > k {
                q.feed.push(&b[k..]);
            }
            if m.said.elapsed().as_millis() > 350 && m.ready > 0 && m.paused {
                m.said = Instant::now();
                fire(vm, Tgt::Node(i), "progress", 0);
            }
        }
        Event::Done(r) => {
            match r {
                Ok(r) => {
                    if !r.body.is_empty() && q.feed.len() == 0 {
                        q.feed.push(&r.body);
                    }
                    if r.status / 100 != 2 {
                        return;
                    }
                }
                Err(e) => {
                    (p.env.log)("network", &format!("{}: {e}", m.url));
                    if q.feed.len() == 0 {
                        return failed(i);
                    }
                }
            }
            q.feed.end();
            m.network = 1;
            fire(vm, Tgt::Node(i), "progress", 0);
            fire(vm, Tgt::Node(i), "suspend", 0);
        }
        Event::Tick => tick(vm, i, q),
        _ => {}
    }
}
fn tick(vm: &mut Vm, i: Id, q: Arc<Player>) {
    let t = Tgt::Node(i);
    let (p, m) = (pg(), el(i));
    let (info, err, shown, over, starved) = {
        let mut s = q.state();
        (s.info, s.error.take(), s.shown, s.ended, s.starved)
    };
    if let Some(e) = err {
        (p.env.log)("media", &format!("{}: {e}", m.url));
        if m.ready == 0 {
            return failed(i);
        }
        m.error = Some((3, e));
        fire(vm, t, "error", 0);
        return;
    }
    if shown != m.shown {
        m.shown = shown;
        p.repaint = true;
    }
    // Events run scripts, which may load something else.
    let same = |i: Id| pg().d.ex(i).and_then(|x| x.media.as_ref()?.player.as_ref()).is_some_and(|x| Arc::ptr_eq(x, &q));
    if let (0, Some(info)) = (m.ready, info) {
        m.ready = 4;
        m.duration = if info.duration > 0.0 { info.duration } else { f64::INFINITY };
        (m.w, m.h) = (info.w, info.h);
        p.relayout = true;
        q.state().looping = p.d.attr(i, "loop").is_some();
        for e in ["durationchange", "loadedmetadata"] {
            fire(vm, t, e, 0);
        }
        if info.video {
            fire(vm, t, "resize", 0);
        }
        for e in ["loadeddata", "canplay", "canplaythrough"] {
            if !same(i) {
                return;
            }
            fire(vm, t, e, 0);
        }
        if !same(i) {
            return;
        }
        let m = el(i);
        hold(p, m, false);
        let auto = p.d.attr(i, "autoplay").is_some() && m.autoplay && m.paused;
        if auto && allowed(p, i) {
            m.paused = false;
            fire(vm, t, "play", 0);
        }
        let m = el(i);
        if !m.paused && same(i) {
            start(p, i, m);
            q.play(true);
            fire(vm, t, "playing", 0);
            settle(vm, i, "", "");
        } else if same(i) {
            let left = q.feed.total().map_or(0, |t| t - q.feed.len().min(t));
            let all = p.d.attr(i, "preload").is_some_and(|v| v.is_empty() || v.eq_ignore_ascii_case("auto"));
            if !all && !q.feed.ended() && left > 1 << 20 {
                p.net.cancel(m.id);
                m.parked = true;
                m.network = 1;
                fire(vm, t, "suspend", 0);
            }
        }
        return;
    }
    if m.seeking && !q.seeking() {
        m.seeking = false;
        p.repaint = true;
        fire(vm, t, "timeupdate", 0);
        fire(vm, t, "seeked", 0);
        if !el(i).paused && same(i) {
            fire(vm, t, "playing", 0);
        }
    }
    let m = el(i);
    if starved != m.waiting && !m.paused && !over && same(i) {
        m.waiting = starved;
        fire(vm, t, if starved { "waiting" } else { "playing" }, 0);
    }
    let m = el(i);
    if over && !m.ended && same(i) {
        m.ended = true;
        m.duration = info.map_or(m.duration, |x| x.duration);
        p.repaint = true;
        fire(vm, t, "timeupdate", 0);
        if !el(i).paused {
            el(i).paused = true;
            fire(vm, t, "pause", 0);
        }
        fire(vm, t, "ended", 0);
        return;
    }
    let m = el(i);
    if !m.paused && m.ready > 0 && m.said.elapsed().as_millis() >= 240 && same(i) {
        m.said = Instant::now();
        if p.d.attr(i, "controls").is_some() {
            p.repaint = true;
        }
        fire(vm, t, "timeupdate", 0);
    }
}
/// Sound may only start by itself after the user did something on the page.
fn allowed(p: &Page, i: Id) -> bool {
    let m = el(i);
    p.env.headless
        || p.gesture
        || muted(p, i, m)
        || m.volume == 0.0
        || m.player.as_ref().is_some_and(|q| q.state().info.is_some_and(|x| !x.audio))
}
fn start(p: &mut Page, i: Id, m: &mut Playing) {
    resume(p, i, m);
    volume(i);
    m.waiting = false;
    m.said = Instant::now();
    if let Some(q) = &m.player {
        q.state().looping = p.d.attr(i, "loop").is_some();
        if m.rate != 1.0 {
            q.set_rate(m.rate);
        }
    }
}
/// Answers waiting calls of play().
fn settle(vm: &mut Vm, i: Id, err: &str, msg: &str) {
    if !pg().protos.contains_key("#4") {
        return;
    }
    let a = [wrap(vm, i), vm.str(err), vm.str(msg)];
    let _ = lib(vm, 4, "played", &a);
}
pub fn play(vm: &mut Vm, i: Id) {
    let (p, m) = (pg(), el(i));
    if m.network == 0 || m.network == 3 && m.error.is_none() {
        load(vm, i);
    }
    let m = el(i);
    if m.player.is_none() && m.error.is_none() {
        m.paused = false;
        open(i);
        m.paused = true;
    }
    if m.error.is_some() {
        p.tasks.push_back(Box::new(move |vm| {
            settle(vm, i, "NotSupportedError", "The element has no supported sources.");
        }));
        return;
    }
    if !allowed(p, i) {
        p.tasks.push_back(Box::new(move |vm| {
            let e = "play() failed because the user didn't interact with the document first.";
            settle(vm, i, "NotAllowedError", e);
        }));
        return;
    }
    m.autoplay = false;
    let again = m.ended;
    if m.paused {
        m.paused = false;
        later(i, "play");
        if m.ready >= 3 {
            later(i, "playing");
        } else {
            later(i, "waiting");
        }
    }
    if again {
        seek(i, 0.0);
    }
    let m = el(i);
    if m.ready > 0 {
        start(p, i, m);
        if let Some(q) = &m.player {
            q.play(true);
        }
        p.tasks.push_back(Box::new(move |vm| settle(vm, i, "", "")));
    }
    p.repaint = true;
}
pub fn pause(vm: &mut Vm, i: Id) {
    let (p, m) = (pg(), el(i));
    m.autoplay = false;
    if m.paused {
        return;
    }
    m.paused = true;
    if let Some(q) = &m.player {
        q.play(false);
    }
    p.repaint = true;
    later(i, "timeupdate");
    later(i, "pause");
    settle(vm, i, "AbortError", "The play() request was interrupted by a call to pause().");
}
fn seek(i: Id, t: f64) {
    let (p, m) = (pg(), el(i));
    if m.ready == 0 {
        m.start = t.max(0.0);
        if let Some(q) = &m.player {
            q.seek(m.start);
        }
        return;
    }
    let t = t.clamp(0.0, if m.duration.is_finite() { m.duration } else { f64::MAX });
    m.ended = false;
    m.seeking = true;
    resume(p, i, m);
    if let Some(q) = &m.player {
        q.seek(t);
        // The player stops by itself at the end.
        q.play(!m.paused);
    }
    p.repaint = true;
    later(i, "seeking");
}
/// The element or its sources changed.
pub fn changed(vm: &mut Vm, i: Id, attr: &str) {
    match attr {
        "src" => load(vm, i),
        "loop" => {
            if let Some(q) = &el(i).player {
                q.state().looping = pg().d.attr(i, "loop").is_some();
            }
        }
        "autoplay" => {
            let m = el(i);
            if pg().d.attr(i, "autoplay").is_some() && m.autoplay && m.paused && m.ready >= 3 && allowed(pg(), i) {
                play(vm, i);
            } else if m.player.is_none() && m.network == 1 {
                open(i);
            }
        }
        "preload" => {
            let m = el(i);
            if m.network == 1 && m.player.is_none() && pg().d.attr(i, "preload") != Some("none") {
                open(i);
            }
        }
        "controls" => pg().repaint = true,
        _ => {}
    }
}
pub fn inserted(vm: &mut Vm, i: Id) {
    let m = el(i);
    if m.network == 0 || m.network == 3 && m.error.is_none() && m.rest.is_empty() && m.player.is_none() {
        load(vm, i);
    }
}
pub fn removed(vm: &mut Vm, i: Id) {
    if pg().d.ex(i).is_some_and(|x| x.media.is_some()) && !pg().d.connected(i) {
        pause(vm, i);
    }
}

// ---- controls ----
struct Parts {
    /// Height of the bar.
    top: f32,
    play: Rect,
    line: Rect,
    mute: Rect,
}
fn parts(r: Rect) -> Parts {
    let h = r.h.min(44.0);
    let top = r.y + r.h - h;
    let small = r.w < 180.0;
    let left = if small { 44.0 } else { 132.0 };
    let right = if small { 10.0 } else { 44.0 };
    Parts {
        top,
        play: Rect::new(r.x + 4.0, top, 36.0, h),
        line: Rect::new(r.x + left, top, (r.w - left - right).max(1.0), h),
        mute: Rect::new(r.x + r.w - right, top, if small { 0.0 } else { 36.0 }, h),
    }
}
fn clock(t: f64) -> String {
    if !t.is_finite() {
        return "0:00".into();
    }
    let t = t as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}
pub fn controls(p: &crate::dom::Dom, i: Id, r: Rect, tx: &Tx, sf: &mut Surf, mt: &Mat, clip: &Clip) {
    let audio = p.tag(i) == "audio";
    let none = Playing::new();
    let m = p.ex(i).and_then(|x| x.media.as_deref()).unwrap_or(&none);
    if p.attr(i, "controls").is_none() || !audio && !m.paused && p.hover != i {
        return;
    }
    let q = parts(r);
    let k = crate::css::K::Normal;
    let fill = |sf: &mut Surf, a: &Path, c: Color| sf.fill(&a.map(mt), false, &Src::Solid(c), clip, k);
    let round = |r: Rect, d: f32| Path::round(r, &[(d, d); 4]);
    let bar = Rect::new(r.x, q.top, r.w, r.y + r.h - q.top);
    let ink = if audio { Color::new(32, 33, 36, 255) } else { Color::WHITE };
    if audio {
        fill(sf, &round(r, r.h / 2.0), Color::new(241, 243, 244, 255));
    } else {
        // Darker towards the bottom, so that the controls can be read on any picture.
        for n in 0..32 {
            let y = (q.top - 20.0 + n as f32 * 2.0).max(r.y);
            fill(sf, &Path::rect(Rect::new(r.x, y, r.w, (r.y + r.h - y).max(0.0))), Color::new(0, 0, 0, 6));
        }
    }
    let (cx, cy) = (q.play.x + 18.0, bar.y + bar.h / 2.0);
    if m.paused {
        let mut a = Path::default();
        a.move_to(cx - 5.0, cy - 7.0);
        a.line_to(cx + 7.0, cy);
        a.line_to(cx - 5.0, cy + 7.0);
        a.close();
        fill(sf, &a, ink);
    } else {
        for x in [cx - 5.5, cx + 1.5] {
            fill(sf, &Path::rect(Rect::new(x, cy - 6.5, 4.0, 13.0)), ink);
        }
    }
    let (now, all) = (m.time(), m.duration);
    let mt2 = tx.set.metrics(tx.em);
    if q.mute.w > 0.0 {
        let s = format!("{} / {}", clock(now), clock(all));
        let y = bar.y + (bar.h - mt2.0 - mt2.1) / 2.0 + mt2.0;
        crate::paint::draw_text(sf, tx, &s, r.x + 42.0, y, 0.0, &Src::Solid(ink), mt, clip);
        let (x, on) = (q.mute.x + 10.0, !m.muted.unwrap_or(p.attr(i, "muted").is_some()) && m.volume > 0.0);
        let mut a = Path::default();
        for (n, c) in
            [(0.0, -3.0), (4.0, -3.0), (9.0, -7.0), (9.0, 7.0), (4.0, 3.0), (0.0, 3.0)].into_iter().enumerate()
        {
            if n == 0 {
                a.move_to(x + c.0, cy + c.1);
            } else {
                a.line_to(x + c.0, cy + c.1);
            }
        }
        a.close();
        fill(sf, &a, ink);
        if on {
            fill(sf, &round(Rect::new(x + 11.5, cy - 3.0, 1.8, 6.0), 0.9), ink);
            fill(sf, &round(Rect::new(x + 15.0, cy - 5.5, 1.8, 11.0), 0.9), ink);
        } else {
            let mut a = Path::default();
            a.move_to(x - 1.0, cy - 8.0);
            a.line_to(x + 1.0, cy - 8.5);
            a.line_to(x + 16.0, cy + 7.5);
            a.line_to(x + 14.0, cy + 8.5);
            a.close();
            fill(sf, &a, ink);
        }
    }
    let l = Rect::new(q.line.x, cy - 2.0, q.line.w, 4.0);
    let a = ink.a() as f32;
    let dim = |f: f32| {
        let [r, g, b, _] = ink.rgba();
        Color::new(r, g, b, (a * f) as u8)
    };
    fill(sf, &round(l, 2.0), dim(0.25));
    if all.is_finite() && all > 0.0 {
        if let Some(q) = &m.player {
            let f = q.feed.total().map_or(0.0, |t| q.feed.len() as f64 / t.max(1) as f64).min(1.0) as f32;
            fill(sf, &round(Rect::new(l.x, l.y, l.w * f, l.h), 2.0), dim(0.25));
        }
        let w = l.w * (now / all).clamp(0.0, 1.0) as f32;
        fill(sf, &round(Rect::new(l.x, l.y, w, l.h), 2.0), ink);
        fill(sf, &round(Rect::new(l.x + w - 6.0, cy - 6.0, 12.0, 12.0), 6.0), ink);
    }
}
/// A press or a drag on the controls. Tells whether it was one.
pub fn press(vm: &mut Vm, i: Id, x: f32, y: f32, drag: bool) -> bool {
    let p = pg();
    if p.d.attr(i, "controls").is_none() {
        return false;
    }
    let r = p.rect(i);
    let q = parts(r);
    let m = el(i);
    let on = |a: Rect| x >= a.x - 6.0 && x < a.x + a.w + 6.0 && y >= a.y;
    if drag || on(q.line) {
        if m.duration.is_finite() && m.duration > 0.0 {
            let f = ((x - q.line.x) / q.line.w).clamp(0.0, 1.0) as f64;
            seek(i, f * m.duration);
        }
        return !drag && y >= q.top;
    }
    if q.mute.w > 0.0 && on(q.mute) {
        let v = !muted(p, i, m);
        m.muted = Some(v);
        volume(i);
        p.repaint = true;
        later(i, "volumechange");
    } else if y < q.top || on(q.play) {
        if m.paused {
            play(vm, i);
        } else {
            pause(vm, i);
        }
        return false;
    }
    false
}

// ---- scripts ----
pub fn setup(vm: &mut Vm, o: Obj) {
    use crate::elem::{get, gs, m};
    macro_rules! read {
        ($n:expr, |$vm:ident, $i:ident, $m:ident| $e:expr) => {
            get(vm, o, $n, |$vm, t, _| {
                let $i = node($vm, t)?;
                let $m = el($i);
                Ok($e)
            })
        };
    }
    fn bad(vm: &mut Vm) -> Res {
        dom_err(vm, "IndexSizeError", "The volume provided is outside the range [0, 1].")
    }
    read!("paused", |_vm, _i, m| Value::bool(m.paused));
    read!("ended", |_vm, _i, m| Value::bool(m.ended));
    read!("seeking", |_vm, _i, m| Value::bool(m.seeking));
    read!("readyState", |_vm, _i, m| Value::int(if m.waiting { 2 } else { m.ready as i32 }));
    read!("networkState", |_vm, _i, m| Value::int(m.network as i32));
    read!("duration", |_vm, _i, m| Value::num(m.duration));
    read!("currentSrc", |vm, _i, m| vm.str(&m.url.clone()));
    read!("error", |vm, _i, m| match m.error.clone() {
        None => Value::NULL,
        Some((c, s)) => {
            let a = [Value::int(c as i32), vm.str(&s)];
            lib(vm, 4, "mediaError", &a)?
        }
    });
    for (n, k) in [("NETWORK_EMPTY", 0), ("NETWORK_IDLE", 1), ("NETWORK_LOADING", 2), ("NETWORK_NO_SOURCE", 3)] {
        put(vm, o, n, Value::int(k));
    }
    let l = ["HAVE_NOTHING", "HAVE_METADATA", "HAVE_CURRENT_DATA", "HAVE_FUTURE_DATA", "HAVE_ENOUGH_DATA"];
    for (k, n) in l.into_iter().enumerate() {
        put(vm, o, n, Value::int(k as i32));
    }
    fn number(vm: &mut Vm, x: &[Value]) -> Res<f64> {
        let v = vm.to_num(arg(x, 0))?;
        if !v.is_finite() {
            return Err(vm.type_err::<Value>("The provided double value is non-finite.").unwrap_err());
        }
        Ok(v)
    }
    gs(
        vm,
        o,
        "currentTime",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::num(el(i).time()))
        },
        |vm, t, x| {
            let (i, v) = (node(vm, t)?, number(vm, x)?);
            seek(i, v);
            OK
        },
    );
    gs(
        vm,
        o,
        "volume",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::num(el(i).volume))
        },
        |vm, t, x| {
            let (i, v) = (node(vm, t)?, number(vm, x)?);
            if !(0.0..=1.0).contains(&v) {
                return bad(vm);
            }
            if el(i).volume != v {
                el(i).volume = v;
                volume(i);
                later(i, "volumechange");
            }
            OK
        },
    );
    gs(
        vm,
        o,
        "muted",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::bool(muted(pg(), i, el(i))))
        },
        |vm, t, x| {
            let (i, v) = (node(vm, t)?, arg(x, 0).truthy());
            if muted(pg(), i, el(i)) != v {
                later(i, "volumechange");
            }
            el(i).muted = Some(v);
            volume(i);
            pg().repaint = true;
            OK
        },
    );
    gs(
        vm,
        o,
        "playbackRate",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::num(el(i).rate))
        },
        |vm, t, x| {
            let (i, v) = (node(vm, t)?, number(vm, x)?);
            if !(0.0625..=16.0).contains(&v) && v != 0.0 {
                return dom_err(vm, "NotSupportedError", "The provided playback rate is not in the supported range.");
            }
            let m = el(i);
            if m.rate != v {
                m.rate = v;
                if let Some(q) = m.player.as_ref().filter(|_| m.ready > 0) {
                    q.set_rate(v.max(0.0625));
                }
                later(i, "ratechange");
            }
            OK
        },
    );
    gs(
        vm,
        o,
        "defaultPlaybackRate",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::num(el(i).default_rate))
        },
        |vm, t, x| {
            let (i, v) = (node(vm, t)?, number(vm, x)?);
            el(i).default_rate = v;
            OK
        },
    );
    put(vm, o, "preservesPitch", Value::FALSE);
    fn ranges(vm: &mut Vm, a: f64, b: f64) -> Res {
        let v = if b > a { vec![Value::num(a), Value::num(b)] } else { vec![] };
        lib(vm, 4, "ranges", &v)
    }
    get(vm, o, "buffered", |vm, t, _| {
        let i = node(vm, t)?;
        let m = el(i);
        let f = m.player.as_ref().map_or(0.0, |q| {
            let f = &q.feed;
            f.total().map_or(0.0, |t| f.len() as f64 / t.max(1) as f64)
        });
        ranges(vm, 0.0, if m.duration.is_finite() { f.min(1.0) * m.duration } else { 0.0 })
    });
    get(vm, o, "played", |vm, t, _| {
        let i = node(vm, t)?;
        ranges(vm, 0.0, el(i).time())
    });
    get(vm, o, "seekable", |vm, t, _| {
        let i = node(vm, t)?;
        let d = el(i).duration;
        ranges(vm, 0.0, if d.is_finite() { d } else { 0.0 })
    });
    m(vm, o, "play", 0, |vm, t, _| {
        let i = node(vm, t)?;
        // The promise comes first, because the answer may be known at once.
        let r = lib(vm, 4, "play", &[t])?;
        play(vm, i);
        Ok(r)
    });
    m(vm, o, "pause", 0, |vm, t, _| {
        let i = node(vm, t)?;
        pause(vm, i);
        OK
    });
    m(vm, o, "load", 0, |vm, t, _| {
        let i = node(vm, t)?;
        load(vm, i);
        OK
    });
    m(vm, o, "fastSeek", 1, |vm, t, x| {
        let (i, v) = (node(vm, t)?, number(vm, x)?);
        seek(i, v);
        OK
    });
    m(vm, o, "canPlayType", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        Ok(vm.str(media::can_play(&s)))
    });
    m(vm, o, "addTextTrack", 1, |_, _, _| Ok(Value::NULL));
}
/// Width or height of a video.
pub fn size(i: Id, height: bool) -> i32 {
    pg().d.ex(i).and_then(|x| x.media.as_ref()).map_or(0, |m| if height { m.h } else { m.w } as i32)
}
/// Elements that play without being part of the document.
pub fn alive(p: &Page) -> Vec<Id> {
    p.media
        .values()
        .copied()
        .filter(|i| *i != DOC && p.d.ex(*i).and_then(|x| x.media.as_ref()).is_some_and(|m| !m.paused || m.holds))
        .collect()
}
/// How far the sound output is behind, for scripts.
pub fn latency() -> f64 {
    audio::delay()
}
