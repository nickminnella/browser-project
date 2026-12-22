//! The browser window: tabs, address bar, page area and input. Everything is
//! drawn with the page rasteriser into a software surface.
use crate::cli::{self, address, Opts};
use crate::css::{Color, Len, Style, K, P};
use crate::page::*;
use crate::paint::draw_text;
use crate::raster::*;
use crate::text::Tx;
use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::event::*;
use winit::event_loop::*;
use winit::keyboard::{Key, NamedKey, PhysicalKey};
use winit::window::{CursorIcon, Window, WindowId};

const STRIP: f32 = 34.0;
const BAR: f32 = 40.0;
const TOP: f32 = STRIP + BAR;
const ROW: f32 = 24.0;
/// Rows painted at a time, so that no second full-size picture is needed.
const BAND: i32 = 192;

type Events = Rc<RefCell<Vec<(String, String)>>>;
struct Shown {
    win: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
}
/// A one-line text field.
#[derive(Default)]
struct Field {
    text: String,
    a: usize,
    b: usize,
}
impl Field {
    fn set(&mut self, s: &str) {
        self.text = s.into();
        self.a = 0;
        self.b = s.len();
    }
    fn sel(&self) -> (usize, usize) {
        (self.a.min(self.b), self.a.max(self.b))
    }
    fn put(&mut self, s: &str) {
        let (a, b) = self.sel();
        self.text.replace_range(a..b, s);
        self.a = a + s.len();
        self.b = self.a;
    }
    fn left(&self) -> usize {
        self.text[..self.b].char_indices().next_back().map_or(0, |c| c.0)
    }
    fn right(&self) -> usize {
        self.text[self.b..].chars().next().map_or(self.b, |c| self.b + c.len_utf8())
    }
    /// Handles an editing key; false when the key means something else.
    fn key(&mut self, k: &str, shift: bool, ctrl: bool) -> bool {
        let to = match k {
            "ArrowLeft" if self.a != self.b && !shift => self.sel().0,
            "ArrowRight" if self.a != self.b && !shift => self.sel().1,
            "ArrowLeft" => self.left(),
            "ArrowRight" => self.right(),
            "Home" => 0,
            "End" => self.text.len(),
            "Backspace" => {
                if self.a == self.b {
                    self.a = self.left();
                }
                self.put("");
                return true;
            }
            "Delete" => {
                if self.a == self.b {
                    self.a = self.right();
                }
                self.put("");
                return true;
            }
            "a" if ctrl => {
                self.a = 0;
                self.b = self.text.len();
                return true;
            }
            _ if !ctrl && k.chars().count() == 1 => {
                self.put(k);
                return true;
            }
            _ => return false,
        };
        self.b = to;
        if !shift {
            self.a = to;
        }
        true
    }
}
/// What a point in the window belongs to.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    Tab(usize),
    Close(usize),
    New,
    Back,
    Forward,
    Reload,
    Address,
    Page,
    Scroll,
    Item(usize),
    Note,
    None,
}

struct App {
    o: Opts,
    env: Rc<Env>,
    ev: Events,
    shown: Option<Shown>,
    tabs: Vec<Tab>,
    cur: usize,
    field: Field,
    typing: bool,
    mods: u8,
    mouse: (f32, f32),
    hot: Spot,
    drag: Option<f32>,
    held: bool,
    note: String,
    dirty: bool,
    clip: Option<arboard::Clipboard>,
    zoom: f32,
    dpr: f32,
    size: (f32, f32),
    done: std::sync::mpsc::Receiver<String>,
    tell: std::sync::mpsc::Sender<String>,
    last: Instant,
    /// How long to leave between pictures: longer when a page is slow to lay out.
    gap: Duration,
    fonts: Option<(Tx, Tx)>,
}

fn font(px: f32) -> Tx {
    let mut s = Style::initial();
    s.set_l(P::FontSize, Len::Px(px));
    s.set_m(P::FontFamily, crate::css::tokens("system-ui, sans-serif").into());
    Tx::new(&s)
}
fn fill(s: &mut Surf, m: &Mat, r: Rect, rad: f32, c: u32) {
    let a = s.area();
    let p = Path::round(r, &[(rad, rad); 4]).map(m);
    s.fill(&p, false, &Src::Solid(Color(c)), &Clip { r: a, masks: vec![] }, K::Normal);
}
fn line(s: &mut Surf, m: &Mat, pts: &[(f32, f32)], w: f32, c: u32) {
    let mut p = Path::default();
    for (i, q) in pts.iter().enumerate() {
        if i == 0 {
            p.move_to(q.0, q.1);
        } else {
            p.line_to(q.0, q.1);
        }
    }
    let a = s.area();
    let p = p.stroke(w, K::Round, K::Round, 4.0, &[], 0.0, m.zoom()).map(m);
    s.fill(&p, false, &Src::Solid(Color(c)), &Clip { r: a, masks: vec![] }, K::Normal);
}
/// Draws text whose vertical middle is at `y`, cut off at `w`.
fn words(s: &mut Surf, m: &Mat, tx: &Tx, t: &str, x: f32, y: f32, w: f32, c: u32) {
    let (a, d, _) = tx.set.metrics(tx.em);
    let r = m.rect(Rect::new(x, y - 40.0, w, 80.0)).cut(s.area());
    draw_text(s, tx, t, x, (y + (a - d) / 2.0).round(), 0.0, &Src::Solid(Color(c)), m, &Clip { r, masks: vec![] });
}

impl App {
    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.cur]
    }
    fn view(&self) -> (f32, f32) {
        (self.size.0 / self.zoom, (self.size.1 - TOP).max(1.0) / self.zoom)
    }
    fn open_tab(&mut self, url: Option<&str>, front: bool) {
        let (w, h) = self.view();
        let mut t = Tab::new(self.env.clone(), w, h, self.dpr * self.zoom);
        let at = if self.tabs.is_empty() { 0 } else { self.cur + 1 };
        if let Some(u) = url {
            let _ = t.open(u);
        } else {
            let _ = t.open("about:blank");
        }
        self.tabs.insert(at, t);
        self.env.tabs.set(self.tabs.len() as u32);
        if front || self.tabs.len() == 1 {
            self.show(at);
            if url.is_none() {
                self.typing = true;
                self.field.set("");
            }
        }
        self.dirty = true;
    }
    fn show(&mut self, i: usize) {
        if i != self.cur && self.cur < self.tabs.len() {
            let t = self.tab();
            t.enter(|_| pg().trim());
        }
        self.cur = i;
        self.typing = false;
        let (w, h) = self.view();
        let d = self.dpr * self.zoom;
        let t = self.tab();
        t.page.dpr = d;
        t.enter(|_| pg().resize(w, h));
        self.dirty = true;
    }
    fn close_tab(&mut self, i: usize, el: &ActiveEventLoop) {
        if self.tabs.len() == 1 {
            self.quit(el);
            return;
        }
        let mut t = self.tabs.remove(i);
        t.close();
        drop(t);
        self.env.tabs.set(self.tabs.len() as u32);
        let c = self.cur;
        let c = if c > i || c == self.tabs.len() { c - 1 } else { c };
        self.cur = c;
        self.show(c);
    }
    fn quit(&mut self, el: &ActiveEventLoop) {
        for t in &mut self.tabs {
            t.close();
        }
        cli::save_profile(&self.env);
        el.exit();
    }
    fn go(&mut self, s: &str) {
        let u = address(s);
        self.typing = false;
        let _ = self.tab().open(&u);
        self.dirty = true;
    }
    fn travel(&mut self, n: i32) {
        let _ = self.tab().go(Nav::Travel(n));
        self.dirty = true;
    }
    fn reload(&mut self) {
        if self.tab().loading().is_some() {
            self.tab().stop();
        } else {
            let _ = self.tab().go(Nav::Reload);
        }
        self.dirty = true;
    }
    fn rezoom(&mut self, z: f32) {
        self.zoom = z.clamp(0.3, 4.0);
        self.resize();
    }
    fn resize(&mut self) {
        let (w, h) = self.view();
        let d = self.dpr * self.zoom;
        let t = self.tab();
        t.page.dpr = d;
        t.enter(|_| pg().resize(w, h));
        self.dirty = true;
    }
    fn copy(&mut self, s: String) {
        if s.is_empty() {
            return;
        }
        if self.clip.is_none() {
            self.clip = arboard::Clipboard::new().ok();
        }
        if let Some(c) = &mut self.clip {
            let _ = c.set_text(s);
        }
    }
    fn pasted(&mut self) -> String {
        if self.clip.is_none() {
            self.clip = arboard::Clipboard::new().ok();
        }
        self.clip.as_mut().and_then(|c| c.get_text().ok()).unwrap_or_default()
    }

    // ---- where things are ----
    fn tab_w(&self) -> f32 {
        ((self.size.0 - 44.0) / self.tabs.len().max(1) as f32).clamp(36.0, 220.0)
    }
    fn popup(&self) -> Option<(Rect, f32)> {
        let p = self.tabs[self.cur].page.popup.as_ref()?;
        let z = self.zoom;
        let r = p.rect;
        let h = (p.items.len() as f32 * ROW + 8.0).min(self.size.1 - TOP).min(12.0 * ROW + 8.0);
        let (x, y) = (r.x * z, r.y * z + TOP);
        let y = if y + r.h * z + h > self.size.1 && y - h >= TOP { y - h } else { (y + r.h * z).min(self.size.1 - h) };
        let first = ((p.at as f32 + 1.0) * ROW - (h - 8.0)).max(0.0);
        Some((Rect::new(x, y, (r.w * z).max(120.0), h), (first / ROW).ceil()))
    }
    /// Track of the page's scroll bar and the part of it that is the thumb.
    fn bar(&self) -> Option<(Rect, Rect)> {
        let p = &self.tabs[self.cur].page;
        let h = p.tree.h;
        if h <= p.vh + 1.0 {
            return None;
        }
        let track = Rect::new(self.size.0 - 12.0, TOP, 12.0, self.size.1 - TOP);
        let t = (track.h * p.vh / h).max(30.0);
        let y = (track.h - t) * p.scroll.1 / (h - p.vh);
        Some((track, Rect::new(track.x + 2.0, track.y + y + 1.0, 8.0, t - 2.0)))
    }
    fn spot(&self, x: f32, y: f32) -> Spot {
        if !self.note.is_empty() && y > self.size.1 - 40.0 {
            return Spot::Note;
        }
        if let Some((r, first)) = self.popup() {
            if r.has(x, y) {
                return Spot::Item(((y - r.y - 4.0) / ROW + first).max(0.0) as usize);
            }
        }
        if y < STRIP {
            let w = self.tab_w();
            let i = ((x - 6.0) / w).floor();
            if i >= 0.0 && (i as usize) < self.tabs.len() {
                return if x > 6.0 + (i + 1.0) * w - 26.0 && w > 60.0 {
                    Spot::Close(i as usize)
                } else {
                    Spot::Tab(i as usize)
                };
            }
            return if x < 6.0 + self.tabs.len() as f32 * w + 32.0 { Spot::New } else { Spot::None };
        }
        if y < TOP {
            return match x {
                x if x < 40.0 => Spot::Back,
                x if x < 74.0 => Spot::Forward,
                x if x < 108.0 => Spot::Reload,
                x if x < self.size.0 - 8.0 => Spot::Address,
                _ => Spot::None,
            };
        }
        if self.bar().is_some_and(|b| b.0.has(x, y)) {
            return Spot::Scroll;
        }
        Spot::Page
    }
    fn local(&self) -> (f32, f32) {
        (self.mouse.0 / self.zoom, (self.mouse.1 - TOP) / self.zoom)
    }

    // ---- drawing ----
    fn draw(&mut self) {
        let Some(sh) = self.shown.as_mut() else { return };
        let px = sh.win.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(px.width), NonZeroU32::new(px.height)) else { return };
        if sh.surface.resize(w, h).is_err() {
            return;
        }
        let win = sh.win.clone();
        let (w, h) = (w.get() as i32, h.get() as i32);
        let top = (TOP * self.dpr).round() as i32;
        let url = {
            let t = &self.tabs[self.cur];
            t.loading().map(String::from).unwrap_or_else(|| t.page.url.href())
        };
        if !self.typing {
            let u = if url == "about:blank" { "" } else { &url };
            if self.field.text != u {
                self.field.text = u.into();
            }
            self.field.a = 0;
            self.field.b = 0;
        }
        let mut bar = Surf::new(0, 0, w, top.min(h));
        self.draw_bar(&mut bar);
        let scale = self.dpr * self.zoom;
        let caret = !self.typing;
        let mut sf = Some(Surf::new(0, 0, w, BAND.min((h - top).max(0))));
        let (pop, over) = (self.popup(), self.bar());
        let mut shown = self.shown.take().unwrap();
        let start = std::time::Instant::now();
        if let Ok(mut b) = shown.surface.buffer_mut() {
            let put = |to: &mut [u32], from: &[u32]| {
                for (a, p) in to.iter_mut().zip(from) {
                    *a = (p & 0xff) << 16 | p & 0xff00 | p >> 16 & 0xff;
                }
            };
            let n = bar.px.len();
            put(&mut b[..n], &bar.px);
            drop(bar);
            let mut y = 0;
            let sc = self.tabs[self.cur].page.scroll;
            while y < h - top {
                let mut s = sf.take().unwrap();
                s.y = y;
                s.h = BAND.min(h - top - y);
                s.px.truncate((s.w * s.h) as usize);
                s.px.fill(!0);
                let mut s = self.tabs[self.cur].enter(|_| pg().paint(s, scale, sc, caret));
                s.y = y + top;
                self.draw_over(&mut s, pop, over);
                let a = ((top + y) * w) as usize;
                put(&mut b[a..a + s.px.len()], &s.px);
                y += s.h;
                sf = Some(s);
            }
            win.pre_present_notify();
            let _ = b.present();
        }
        self.shown = Some(shown);
        self.dirty = false;
        let spent = start.elapsed();
        self.tabs[self.cur].enter(|_| pg().painted(spent));
        let title = &self.tabs[self.cur].page.title;
        win.set_title(&if title.is_empty() { "Pebble".to_string() } else { format!("{title} - Pebble") });
    }
    fn draw_bar(&mut self, s: &mut Surf) {
        let m = Mat::scale(self.dpr, self.dpr);
        if self.fonts.is_none() {
            self.fonts = Some((font(13.0), font(14.0)));
        }
        let (f, g) = self.fonts.take().unwrap();
        let w = self.size.0;
        let dark = self.o.dark;
        let c = |l: u32, d: u32| if dark { d } else { l };
        let (back, front, ink, dim, soft) = (
            c(0xdfe3e8ff, 0x1f2125ff),
            c(0xffffffff, 0x33363cff),
            c(0x202124ff, 0xe8eaedff),
            c(0x5f6368ff, 0x9aa0a6ff),
            c(0xeff1f4ff, 0x26282cff),
        );
        fill(s, &m, Rect::new(0.0, 0.0, w, TOP), 0.0, back);
        fill(s, &m, Rect::new(0.0, STRIP, w, BAR), 0.0, front);
        let tw = self.tab_w();
        for (i, t) in self.tabs.iter().enumerate() {
            let x = 6.0 + i as f32 * tw;
            let r = Rect::new(x, 5.0, tw - 2.0, STRIP - 5.0);
            if i == self.cur {
                fill(s, &m, Rect::new(r.x, r.y, r.w, r.h + 8.0), 8.0, front);
                fill(s, &m, Rect::new(0.0, STRIP, w, 9.0), 0.0, front);
            } else if matches!(self.hot, Spot::Tab(k) | Spot::Close(k) if k == i) {
                fill(s, &m, Rect::new(r.x, r.y, r.w, r.h - 3.0), 8.0, soft);
            }
            let n = if t.page.title.is_empty() {
                let u = t.page.url.href();
                if u == "about:blank" {
                    "New tab".into()
                } else {
                    u
                }
            } else {
                t.page.title.clone()
            };
            let busy = t.loading().is_some() || !t.page.loaded;
            if busy {
                fill(s, &m, Rect::new(x + 10.0, 16.0, 7.0, 7.0), 3.5, 0x1a73e8ff);
            }
            let o = if busy { 22.0 } else { 10.0 };
            words(
                s,
                &m,
                &f,
                &n,
                x + o,
                19.5,
                (tw - o - if tw > 60.0 { 30.0 } else { 8.0 }).max(0.0),
                if i == self.cur { ink } else { dim },
            );
            if tw > 60.0 {
                let (q, y) = (x + tw - 17.0, 19.5);
                if self.hot == Spot::Close(i) {
                    fill(s, &m, Rect::new(q - 8.0, y - 8.0, 16.0, 16.0), 8.0, c(0xd0d4daff, 0x4a4d53ff));
                }
                line(s, &m, &[(q - 3.5, y - 3.5), (q + 3.5, y + 3.5)], 1.4, dim);
                line(s, &m, &[(q + 3.5, y - 3.5), (q - 3.5, y + 3.5)], 1.4, dim);
            }
        }
        let q = 6.0 + self.tabs.len() as f32 * tw + 15.0;
        if self.hot == Spot::New {
            fill(s, &m, Rect::new(q - 11.0, 8.0, 22.0, 22.0), 11.0, soft);
        }
        line(s, &m, &[(q - 5.0, 19.0), (q + 5.0, 19.0)], 1.6, dim);
        line(s, &m, &[(q, 14.0), (q, 24.0)], 1.6, dim);
        let t = &self.tabs[self.cur];
        let y = STRIP + BAR / 2.0;
        let pale = c(0xbdc1c6ff, 0x5f6368ff);
        let (b, n, wait) = (t.page.at > 0, t.page.at + 1 < t.page.hist.len(), t.loading().is_some());
        for (k, x) in [(Spot::Back, 23.0), (Spot::Forward, 57.0), (Spot::Reload, 91.0)] {
            if self.hot == k {
                fill(s, &m, Rect::new(x - 14.0, y - 14.0, 28.0, 28.0), 14.0, soft);
            }
        }
        let i = if b { dim } else { pale };
        line(s, &m, &[(29.0, y), (17.0, y)], 1.8, i);
        line(s, &m, &[(22.5, y - 5.5), (17.0, y), (22.5, y + 5.5)], 1.8, i);
        let i = if n { dim } else { pale };
        line(s, &m, &[(51.0, y), (63.0, y)], 1.8, i);
        line(s, &m, &[(57.5, y - 5.5), (63.0, y), (57.5, y + 5.5)], 1.8, i);
        if wait {
            line(s, &m, &[(86.0, y - 5.0), (96.0, y + 5.0)], 1.8, dim);
            line(s, &m, &[(96.0, y - 5.0), (86.0, y + 5.0)], 1.8, dim);
        } else {
            let a: Vec<(f32, f32)> = (0..=22)
                .map(|k| {
                    let t = (40.0 + k as f32 * 13.0_f32).to_radians();
                    (91.0 + 6.0 * t.cos(), y + 6.0 * t.sin())
                })
                .collect();
            line(s, &m, &a, 1.8, dim);
            let e = a[22];
            line(s, &m, &[(e.0 + 1.5, e.1 - 5.0), (e.0 + 1.0, e.1 + 0.5), (e.0 - 4.5, e.1 + 0.5)], 1.8, dim);
        }
        let r = Rect::new(112.0, STRIP + 5.0, w - 122.0, BAR - 10.0);
        if self.typing {
            fill(s, &m, r.grow(1.5), 16.5, 0x1a73e8ff);
            fill(s, &m, r, 15.0, front);
        } else {
            fill(s, &m, r, 15.0, c(0xeff1f4ff, 0x202226ff));
        }
        let (tx, tw) = (r.x + 14.0, r.w - 28.0);
        let full = g.width(&self.field.text[..self.field.b]);
        let off = if self.typing { (full - tw + 2.0).max(0.0) } else { 0.0 };
        if self.field.text.is_empty() {
            words(s, &m, &g, "Search or type a web address", tx, y, tw, pale);
        }
        if self.typing {
            let (a, b) = self.field.sel();
            if a < b {
                let (p, q) = (g.width(&self.field.text[..a]), g.width(&self.field.text[..b]));
                let k = Rect::new(tx + p - off, y - 9.0, q - p, 18.0).cut(Rect::new(tx, 0.0, tw, 999.0));
                fill(s, &m, k, 0.0, c(0xb4d5feff, 0x2b5797ff));
            }
        }
        let clip = m.rect(Rect::new(tx, y - 20.0, tw, 40.0));
        let (a, d, _) = g.set.metrics(g.em);
        let clip = Clip { r: clip.cut(s.area()), masks: vec![] };
        draw_text(
            s,
            &g,
            &self.field.text,
            tx - off,
            (y + (a - d) / 2.0).round(),
            0.0,
            &Src::Solid(Color(ink)),
            &m,
            &clip,
        );
        if self.typing {
            fill(s, &m, Rect::new((tx + full - off).round(), y - 9.0, 1.0, 18.0), 0.0, ink);
        }
        fill(s, &m, Rect::new(0.0, TOP - 1.0, w, 1.0), 0.0, c(0xdadce0ff, 0x46494fff));
        self.fonts = Some((f, g));
    }
    /// Draws the scroll bar, an open list and the message line over the page.
    fn draw_over(&mut self, s: &mut Surf, pop: Option<(Rect, f32)>, bar: Option<(Rect, Rect)>) {
        let m = Mat::scale(self.dpr, self.dpr);
        if let Some((_, t)) = bar {
            fill(s, &m, t, 4.0, if self.drag.is_some() || self.hot == Spot::Scroll { 0x000000a0 } else { 0x00000050 });
        }
        let Some((f, _)) = &self.fonts else { return };
        if let (Some((r, first)), Some(p)) = (pop, &self.tabs[self.cur].page.popup) {
            fill(s, &m, r.grow(1.0), 5.0, 0x9aa0a6ff);
            fill(s, &m, r, 4.0, 0xffffffff);
            for (k, (t, off)) in p.items.iter().enumerate().skip(first as usize) {
                let y = r.y + 4.0 + (k as f32 - first) * ROW;
                if y + ROW > r.y + r.h {
                    break;
                }
                let on = self.hot == Spot::Item(k) || !matches!(self.hot, Spot::Item(_)) && k == p.at;
                if on {
                    fill(s, &m, Rect::new(r.x + 2.0, y, r.w - 4.0, ROW), 3.0, 0x1a73e8ff);
                }
                words(
                    s,
                    &m,
                    f,
                    t,
                    r.x + 8.0,
                    y + ROW / 2.0,
                    r.w - 16.0,
                    if *off {
                        0x9aa0a6ff
                    } else if on {
                        0xffffffff
                    } else {
                        0x202124ff
                    },
                );
            }
        }
        if !self.note.is_empty() {
            let y = self.size.1 - 40.0;
            fill(s, &m, Rect::new(0.0, y, self.size.0, 40.0), 0.0, 0x202124f0);
            words(s, &m, f, &self.note, 16.0, y + 20.0, self.size.0 - 60.0, 0xffffffff);
            let x = self.size.0 - 24.0;
            line(s, &m, &[(x - 5.0, y + 15.0), (x + 5.0, y + 25.0)], 1.6, 0xffffffff);
            line(s, &m, &[(x + 5.0, y + 15.0), (x - 5.0, y + 25.0)], 1.6, 0xffffffff);
        }
    }

    // ---- input ----
    fn press(&mut self, b: u8, el: &ActiveEventLoop) {
        let (x, y) = self.mouse;
        let s = self.spot(x, y);
        if self.tabs[self.cur].page.popup.is_some() && s != Spot::Page {
            let p = self.tab().page.popup.take().unwrap();
            self.dirty = true;
            if let Spot::Item(i) = s {
                if p.items.get(i).is_some_and(|i| !i.1) {
                    self.tab().input(Input::Pick(p.node, i));
                }
                return;
            }
        }
        match (s, b) {
            (Spot::Close(i), 0) | (Spot::Tab(i) | Spot::Close(i), 1) => self.close_tab(i, el),
            (Spot::Tab(i), 0) => self.show(i),
            (Spot::New, 0) => self.open_tab(None, true),
            (Spot::Back, 0) => self.travel(-1),
            (Spot::Forward, 0) => self.travel(1),
            (Spot::Reload, 0) => self.reload(),
            (Spot::Address, 0) => {
                self.dirty = true;
                if !self.typing {
                    self.typing = true;
                    let t = self.field.text.clone();
                    self.field.set(&t);
                } else if let Some((_, g)) = &self.fonts {
                    let i = g.hit(&self.field.text, x - 126.0);
                    self.field.a = i;
                    self.field.b = i;
                }
            }
            (Spot::Note, _) => {
                self.note.clear();
                self.dirty = true;
            }
            (Spot::Scroll, 0) => {
                if let Some((_, t)) = self.bar() {
                    self.drag = Some(if t.has(x.min(t.x + 1.0).max(t.x), y) { y - t.y } else { t.h / 2.0 });
                    self.pull(y);
                }
            }
            (Spot::Page, _) => {
                if self.typing {
                    self.typing = false;
                    self.dirty = true;
                }
                let had = self.tab().page.popup.take().is_some();
                self.dirty |= had;
                let (x, y) = self.local();
                self.held = true;
                self.tab().input(Input::Down(x, y, b));
                if had {
                    self.tab().page.popup = None;
                }
            }
            _ => {}
        }
    }
    /// Moves the page so that the scroll bar follows the pointer.
    fn pull(&mut self, y: f32) {
        let (Some(d), Some((r, t))) = (self.drag, self.bar()) else { return };
        let k = (y - d - r.y) / (r.h - t.h - 2.0).max(1.0);
        let t = self.tab();
        let to = k * (t.page.tree.h - t.page.vh);
        t.enter(|_| {
            let x = pg().scroll.0;
            pg().scroll_to(x, to)
        });
        self.dirty = true;
    }
    fn key(&mut self, e: KeyEvent, el: &ActiveEventLoop) {
        let down = e.state == ElementState::Pressed;
        let (shift, ctrl, alt) = (self.mods & SHIFT != 0, self.mods & (CTRL | META) != 0, self.mods & ALT != 0);
        let key = match &e.logical_key {
            Key::Character(c) => c.to_string(),
            Key::Named(NamedKey::Space) => " ".into(),
            Key::Named(n) => format!("{n:?}"),
            Key::Dead(_) => "Dead".into(),
            _ => "Unidentified".into(),
        };
        let code = match e.physical_key {
            PhysicalKey::Code(c) => format!("{c:?}").replace("Super", "Meta"),
            _ => String::new(),
        };
        let low = if ctrl { key.to_lowercase() } else { key.clone() };
        if down {
            let n = self.tabs.len();
            let hit = match &low[..] {
                "t" if ctrl => {
                    self.open_tab(None, true);
                    true
                }
                "w" if ctrl => {
                    let c = self.cur;
                    self.close_tab(c, el);
                    true
                }
                "l" if ctrl => {
                    self.typing = true;
                    let t = self.field.text.clone();
                    self.field.set(&t);
                    true
                }
                "F6" => {
                    self.typing = true;
                    let t = self.field.text.clone();
                    self.field.set(&t);
                    true
                }
                "r" if ctrl => {
                    self.reload();
                    true
                }
                "F5" => {
                    self.reload();
                    true
                }
                "q" if ctrl => {
                    self.quit(el);
                    true
                }
                "Tab" if ctrl => {
                    let c = self.cur;
                    self.show(if shift { (c + n - 1) % n } else { (c + 1) % n });
                    true
                }
                "PageDown" if ctrl => {
                    let c = self.cur;
                    self.show((c + 1) % n);
                    true
                }
                "PageUp" if ctrl => {
                    let c = self.cur;
                    self.show((c + n - 1) % n);
                    true
                }
                "=" | "+" if ctrl => {
                    let z = self.zoom;
                    self.rezoom(z * 1.1);
                    true
                }
                "-" if ctrl => {
                    let z = self.zoom;
                    self.rezoom(z / 1.1);
                    true
                }
                "0" if ctrl => {
                    self.rezoom(1.0);
                    true
                }
                d @ ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") if ctrl => {
                    let i: usize = d.parse().unwrap();
                    self.show(if i == 9 { n - 1 } else { (i - 1).min(n - 1) });
                    true
                }
                // Option with an arrow moves by words in text on macOS.
                "[" if self.mods & META != 0 && cfg!(target_os = "macos") => {
                    self.travel(-1);
                    true
                }
                "]" if self.mods & META != 0 && cfg!(target_os = "macos") => {
                    self.travel(1);
                    true
                }
                "ArrowLeft" if alt && !cfg!(target_os = "macos") => {
                    self.travel(-1);
                    true
                }
                "ArrowRight" if alt && !cfg!(target_os = "macos") => {
                    self.travel(1);
                    true
                }
                "c" | "x" if ctrl && self.typing => {
                    let (a, b) = self.field.sel();
                    self.copy(self.field.text[a..b].to_string());
                    if low == "x" {
                        self.field.put("");
                    }
                    true
                }
                "c" | "x" if ctrl => {
                    let s = self.tab().page.selection();
                    let some = !s.is_empty();
                    self.copy(s);
                    if low == "x" && some {
                        self.tab().input(Input::Key { key: "Delete".into(), code: "Delete".into(), down: true });
                    }
                    some
                }
                "v" if ctrl => {
                    let s = self.pasted();
                    if self.typing {
                        self.field.put(&s.replace(['\n', '\r'], ""));
                    } else {
                        self.tab().input(Input::Paste(s));
                    }
                    true
                }
                "Escape" if !self.note.is_empty() => {
                    self.note.clear();
                    true
                }
                "Escape" if self.tabs[self.cur].page.popup.is_some() => {
                    self.tab().page.popup = None;
                    true
                }
                "Escape" if self.tabs[self.cur].loading().is_some() => {
                    self.tab().stop();
                    true
                }
                "Escape" if self.typing => {
                    self.typing = false;
                    true
                }
                "Enter" if self.typing => {
                    let t = self.field.text.clone();
                    if !t.trim().is_empty() {
                        self.go(&t);
                    }
                    true
                }
                k if self.typing => {
                    let (k, ctrl) = crate::sys::edit_key(k, self.mods & CTRL != 0, alt, self.mods & META != 0);
                    self.field.key(k, shift, ctrl);
                    true
                }
                _ => false,
            };
            if hit {
                self.dirty = true;
                return;
            }
        } else if self.typing {
            return;
        }
        if key != "Unidentified" {
            self.tab().input(Input::Key { key, code, down });
        }
    }
    /// Does what pages asked of the window.
    fn requests(&mut self) {
        let v = std::mem::take(&mut *self.ev.borrow_mut());
        for (k, s) in v {
            match &k[..] {
                "open" => self.open_tab(Some(&s), true),
                "copy" => self.copy(s),
                "alert" | "confirm" | "prompt" => {
                    self.note = s.replace('\n', " ");
                    self.dirty = true;
                }
                "download" => {
                    let (n, tell) = (self.env.net.clone(), self.tell.clone());
                    self.note = format!("Downloading {s}");
                    self.dirty = true;
                    let wake = self.env.wake.clone();
                    std::thread::spawn(move || {
                        let m = match cli::save(&n, &s) {
                            Ok(p) => format!("Saved {p}"),
                            Err(e) => format!("Download failed: {e}"),
                        };
                        let _ = tell.send(m);
                        if let Some(w) = wake {
                            w();
                        }
                    });
                }
                _ => {
                    if !self.o.quiet {
                        eprintln!("[{k}] {s}");
                    }
                }
            }
        }
        while let Ok(m) = self.done.try_recv() {
            self.note = m;
            self.dirty = true;
        }
    }
}
impl ApplicationHandler<()> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.shown.is_some() {
            return;
        }
        let (w, h) = self.o.size;
        let win = match el.create_window(
            Window::default_attributes()
                .with_title("Pebble")
                .with_inner_size(winit::dpi::LogicalSize::new(w, h + TOP))
                .with_min_inner_size(winit::dpi::LogicalSize::new(300.0, 200.0)),
        ) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("The window could not be opened: {e}");
                el.exit();
                return;
            }
        };
        let surface = softbuffer::Context::new(win.clone()).and_then(|c| softbuffer::Surface::new(&c, win.clone()));
        let surface = match surface {
            Ok(s) => s,
            Err(e) => {
                eprintln!("The window cannot be drawn to: {e}");
                el.exit();
                return;
            }
        };
        win.set_ime_allowed(true);
        self.dpr = win.scale_factor() as f32 * self.o.scale;
        let s = win.inner_size();
        self.size = (s.width as f32 / self.dpr, s.height as f32 / self.dpr);
        self.shown = Some(Shown { win, surface });
        let u = self.o.url.take().map(|u| address(&u));
        self.open_tab(u.as_deref(), true);
    }
    fn user_event(&mut self, _: &ActiveEventLoop, _: ()) {}
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        if self.tabs.is_empty() {
            return;
        }
        match e {
            WindowEvent::CloseRequested => self.quit(el),
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(s) => {
                self.size = (s.width as f32 / self.dpr, s.height as f32 / self.dpr);
                self.resize();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.dpr = scale_factor as f32 * self.o.scale;
                self.fonts = None;
                if let Some(s) = &self.shown {
                    let s = s.win.inner_size();
                    self.size = (s.width as f32 / self.dpr, s.height as f32 / self.dpr);
                }
                self.resize();
            }
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                self.mods = m.shift_key() as u8 * SHIFT
                    | m.control_key() as u8 * CTRL
                    | m.alt_key() as u8 * ALT
                    | m.super_key() as u8 * META;
                let k = self.mods;
                self.tab().input(Input::Mods(k));
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => self.key(event, el),
            WindowEvent::Ime(Ime::Commit(s)) => {
                if self.typing {
                    self.field.put(&s);
                    self.dirty = true;
                } else {
                    self.tab().input(Input::Text(s));
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x as f32 / self.dpr, position.y as f32 / self.dpr);
                if self.drag.is_some() {
                    let y = self.mouse.1;
                    self.pull(y);
                    return;
                }
                let s = self.spot(self.mouse.0, self.mouse.1);
                let was = std::mem::replace(&mut self.hot, s);
                if was != s {
                    self.dirty = true;
                    if was == Spot::Page && !self.held {
                        self.tab().input(Input::Leave);
                    }
                }
                if s == Spot::Page || self.held {
                    let (x, y) = self.local();
                    self.tab().input(Input::Move(x, y));
                }
                let c = match s {
                    Spot::Page => match self.tab().page.cursor {
                        K::Contain => CursorIcon::Pointer,
                        K::Inline => CursorIcon::Text,
                        _ => CursorIcon::Default,
                    },
                    Spot::Address => CursorIcon::Text,
                    _ => CursorIcon::Default,
                };
                if let Some(w) = &self.shown {
                    w.win.set_cursor(c);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.hot == Spot::Page {
                    self.tab().input(Input::Leave);
                }
                self.hot = Spot::None;
                self.dirty = true;
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => 0,
                    MouseButton::Middle => 1,
                    MouseButton::Right => 2,
                    MouseButton::Back if state == ElementState::Pressed => return self.travel(-1),
                    MouseButton::Forward if state == ElementState::Pressed => return self.travel(1),
                    _ => return,
                };
                if state == ElementState::Pressed {
                    self.press(b, el);
                } else if self.drag.take().is_some() {
                    self.dirty = true;
                } else if self.held {
                    self.held = false;
                    let (x, y) = self.local();
                    self.tab().input(Input::Up(x, y, b));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.hot == Spot::Page || self.hot == Spot::Scroll {
                    let (dx, dy) = match delta {
                        MouseScrollDelta::LineDelta(x, y) => (-x * 53.0, -y * 53.0),
                        MouseScrollDelta::PixelDelta(p) => (-p.x as f32 / self.dpr, -p.y as f32 / self.dpr),
                    };
                    let (dx, dy) = if self.mods & SHIFT != 0 { (dy, dx) } else { (dx, dy) };
                    if self.mods & CTRL != 0 {
                        let z = self.zoom;
                        self.rezoom(if dy < 0.0 { z * 1.1 } else { z / 1.1 });
                        return;
                    }
                    let (x, y) = self.local();
                    let z = self.zoom;
                    self.tab().input(Input::Wheel(x, y, dx / z, dy / z));
                }
            }
            _ => {}
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.tabs.is_empty() {
            return;
        }
        let start = Instant::now();
        let mut next: Option<Duration> = None;
        for i in 0..self.tabs.len() {
            let (l, t) = (self.tabs[i].loading().is_some(), self.tabs[i].page.title.clone());
            let mut did = false;
            while self.tabs[i].tick(Duration::ZERO) {
                did = true;
                if start.elapsed() > Duration::from_millis(12) {
                    break;
                }
            }
            if did {
                let p = &mut self.tabs[i].page;
                p.title = crate::node::page_title(&p.d);
            }
            let q = &mut self.tabs[i];
            if l != q.loading().is_some() || t != q.page.title {
                self.dirty = true;
            }
            if q.fresh.is_some() {
                let d = CALM + Duration::from_millis(20);
                next = Some(next.map_or(d, |n| n.min(d)));
            }
            if let Some(d) = q.page.until() {
                let d = if i == self.cur { d } else { d.max(Duration::from_millis(200)) };
                next = Some(next.map_or(d, |n| n.min(d)));
            }
        }
        self.requests();
        let mut i = 0;
        while i < self.tabs.len() {
            if self.tabs[i].page.closed {
                self.close_tab(i, el);
                if el.exiting() {
                    return;
                }
            } else {
                i += 1;
            }
        }
        // Pictures are made at most sixty times a second. Asking whether the page
        // changed restyles it, so only ask when the next picture is due.
        let c = self.cur;
        let wait = self.gap.saturating_sub(self.last.elapsed());
        if !wait.is_zero() {
            next = Some(next.map_or(wait, |n| n.min(wait)));
        } else {
            let start = Instant::now();
            if self.tabs[c].enter(|_| pg().stale()) {
                self.dirty = true;
            }
            self.gap = (start.elapsed() * 2).clamp(Duration::from_millis(16), Duration::from_millis(500));
            if self.dirty {
                self.last = Instant::now();
                if let Some(s) = &self.shown {
                    s.win.request_redraw();
                }
            }
        }
        if self.env.dirty.get() {
            cli::save_profile(&self.env);
        }
        el.set_control_flow(match next {
            Some(d) => ControlFlow::WaitUntil(Instant::now() + d),
            None => ControlFlow::Wait,
        });
    }
}

pub fn run(o: Opts) -> i32 {
    #[allow(unused_mut)]
    let mut b = EventLoop::<()>::with_user_event();
    // The browser runs on a thread of its own for the sake of a larger stack.
    #[cfg(all(unix, not(target_vendor = "apple")))]
    {
        winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(&mut b, true);
        winit::platform::wayland::EventLoopBuilderExtWayland::with_any_thread(&mut b, true);
    }
    #[cfg(windows)]
    winit::platform::windows::EventLoopBuilderExtWindows::with_any_thread(&mut b, true);
    let el = match b.build() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("No display is available ({e}). Use an output option to run without a window; see --help.");
            return 1;
        }
    };
    let p = std::sync::Mutex::new(el.create_proxy());
    let ev: Events = Default::default();
    let (e2, (tell, done)) = (ev.clone(), std::sync::mpsc::channel());
    let env = cli::env(
        &o,
        false,
        Box::new(move |k, s| e2.borrow_mut().push((k.into(), s.into()))),
        Some(std::sync::Arc::new(move || {
            let _ = p.lock().unwrap().send_event(());
        })),
    );
    let mut a = App {
        zoom: 1.0,
        dpr: 1.0,
        size: o.size,
        o,
        env,
        ev,
        shown: None,
        tabs: vec![],
        cur: 0,
        field: Field::default(),
        typing: false,
        mods: 0,
        mouse: (0.0, 0.0),
        hot: Spot::None,
        drag: None,
        held: false,
        note: String::new(),
        dirty: true,
        gap: Duration::from_millis(16),
        clip: None,
        done,
        tell,
        last: Instant::now() - Duration::from_secs(1),
        fonts: None,
    };
    match el.run_app(&mut a) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
