//! One loaded document: resources, scripts, the event loop, layout on demand,
//! painting and user input.
use crate::bind::{self, Tgt};
use crate::css::{self, Media, Rule, Tk, K};
use crate::dom::*;
use crate::html::{Parser, Step};
use crate::image::Image;
use crate::layout::{self, Tree};
use crate::net::{self, Event, Msg, Net, Request, Response, Url};
use crate::paint::{Hit, Painter};
use crate::props::P;
use crate::raster::{Rect, Surf};
use crate::style::{Sheet, Styler};
use crate::text;
use js::value::*;
use js::Vm;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub type Store = Vec<(String, String)>;
/// What all pages of a tab share.
pub struct Env {
    pub net: Net,
    pub local: RefCell<HashMap<String, Store>>,
    pub session: RefCell<HashMap<String, Store>>,
    pub log: Box<dyn Fn(&str, &str)>,
    pub images: bool,
    pub scripts: bool,
    pub dark: Cell<bool>,
    pub headless: bool,
    pub screen: (i32, i32),
    /// localStorage and cookies are kept here between runs.
    pub profile: Option<std::path::PathBuf>,
    pub dirty: Cell<bool>,
    /// Open tabs; they share downloaded fonts.
    pub tabs: Cell<u32>,
    /// Makes the browser's own `pebble:` pages. Only these pages and the
    /// address bar can reach them.
    pub own: std::cell::OnceCell<Box<dyn Fn(&str) -> Own>>,
    /// Shows a question and waits for the answer: kind, message, default.
    pub ask: std::cell::OnceCell<Box<dyn Fn(&str, &str, &str) -> Option<String>>>,
    /// Called from another thread when something arrived.
    pub wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

/// What an address of the browser's own leads to.
pub enum Own {
    Page(String),
    Go(String),
    Stay,
}
pub const OWN: &str = "pebble:";

pub struct Timer {
    pub id: u32,
    pub at: Instant,
    pub every: Option<Duration>,
    pub f: Value,
    pub args: Vec<Value>,
    pub level: u32,
}
pub struct Script {
    pub id: Id,
    pub url: String,
    pub src: Option<String>,
    pub module: bool,
    pub failed: bool,
    pub external: bool,
}
#[derive(Clone)]
pub enum Want {
    Script(u32),
    Sheet(Id, String, bool),
    Import(Id, String),
    Img(Id, u32),
    Css(String),
    Font(usize),
    Js(Value),
    Preload,
    Icon,
}
struct Load {
    id: u32,
    start: f64,
    waiters: Vec<Want>,
    done: Option<Result<Rc<Response>, String>>,
}
pub struct CssSrc {
    pub rules: Rc<Vec<Rule>>,
    pub url: String,
    /// Unresolved @import rules left.
    pub imports: usize,
}
#[derive(Clone, Default)]
pub struct Entry {
    pub url: String,
    pub state: Option<String>,
    pub doc: u32,
    pub scroll: (f32, f32),
    pub title: String,
}
/// A navigation asked for by the page.
#[derive(Clone)]
pub enum Nav {
    Go { url: String, method: String, body: Vec<u8>, ctype: String, replace: bool },
    Html(String),
    Travel(i32),
    Reload,
}
pub struct Popup {
    pub node: Id,
    pub rect: Rect,
    pub items: Vec<(String, bool)>,
    pub at: usize,
}

pub struct Page {
    #[cfg(feature = "v8")]
    pub v8: Option<Rc<crate::v8run::Realm>>,
    pub d: Dom,
    pub st: Styler,
    pub tree: Tree,
    tree_v: u64,
    pub relayout: bool,
    pub repaint: bool,
    /// The page was scrolled and nothing else about its picture changed.
    pub moved: bool,
    pub url: Url,
    pub base: Url,
    pub env: Rc<Env>,
    pub net: Net,
    pub top: bool,
    pub referrer: String,
    pub parser: Option<Box<Parser>>,
    pub parsing: bool,
    /// 0 loading, 1 interactive, 2 complete.
    pub ready: u8,
    pub started: Instant,
    pub epoch: f64,
    pub loaded: bool,
    pub marks: Vec<(&'static str, f64)>,
    /// Finished downloads for the performance API: address, start, end.
    pub timings: Vec<(String, f64, f64)>,
    pub protos: HashMap<&'static str, Obj>,
    pub win: Vec<Value>,
    pub keep: Vec<Value>,
    pub event: Value,
    pub timers: Vec<Timer>,
    pub level: u32,
    pub raf: Vec<(u32, Value)>,
    pub idle: Vec<(u32, Value)>,
    pub next: u32,
    last_frame: Instant,
    pub hooks: Vec<Value>,
    pub hook_dirty: bool,
    pub observer: Value,
    pub tasks: VecDeque<Box<dyn FnOnce(&mut Vm)>>,
    loads: HashMap<String, Load>,
    by_id: HashMap<u32, String>,
    pub reqs: HashMap<u32, Want>,
    pub sockets: HashMap<u32, (mpsc::Sender<(u8, Vec<u8>)>, Value)>,
    pending: usize,
    pub scripts: HashMap<u32, Script>,
    blocked: Option<u32>,
    deferred: VecDeque<u32>,
    ordered: VecDeque<u32>,
    pub current: Id,
    pub import_map: Vec<(String, String)>,
    pub sheets: HashMap<Id, CssSrc>,
    sheets_wait: HashSet<Id>,
    pub images: HashMap<String, Option<Rc<Image>>>,
    img_urls: HashMap<Id, (String, u32, bool)>,
    missing: RefCell<Vec<String>>,
    faces: Vec<(usize, bool)>,
    pub vw: f32,
    pub vh: f32,
    pub dpr: f32,
    pub scroll: (f32, f32),
    pub scrolled: Vec<Id>,
    pub resized: bool,
    pub depth: u32,
    pub nav: Option<Nav>,
    pub hist: Vec<Entry>,
    pub at: usize,
    pub frames: Vec<(Id, Tab)>,
    pub parent: Option<*mut Page>,
    pub frame_id: Id,
    pub custom: HashMap<Name, bind::Custom>,
    pub upgrading: Vec<Id>,
    pub tracked: HashMap<Id, u32>,
    waits: Vec<Id>,
    pub popup: Option<Popup>,
    /// Where the page let a right click open the browser's own menu.
    pub menu: Option<(f32, f32)>,
    /// The site's small picture for its tab.
    pub icon: Option<Rc<Image>>,
    pub mouse: (f32, f32),
    pub down: Id,
    pub clicks: (Instant, u32, f32, f32),
    pub key_mods: u8,
    pub alive: HashSet<Id>,
    pub title: String,
    pub cursor: K,
    pub sel: Option<((Id, usize), (Id, usize))>,
    pub closed: bool,
    /// Constructed sheets by number, and which tree uses which of them.
    pub made: HashMap<u32, Rc<Vec<Rule>>>,
    pub adopted: Vec<(Id, Vec<u32>)>,
    pub selectors: HashMap<String, Rc<Vec<crate::css::Sel>>>,
    pub stream: Option<Box<Parser>>,
    pub indent: u32,
    pub counts: HashMap<String, f64>,
    /// Set for the page behind a worker, which has no window or document.
    pub worker: bool,
    /// Audio and video elements by the number of their messages.
    pub media: HashMap<u32, Id>,
    pub room: std::sync::Arc<crate::audio::Room>,
    pub sounds: crate::webaudio::Sounds,
    /// The user clicked or typed on this page.
    pub gesture: bool,
    /// The position of a media element is being dragged.
    dragging: bool,
}

thread_local! { static CUR: Cell<*mut Page> = const { Cell::new(std::ptr::null_mut()) }; static IDS: Cell<u32> = const { Cell::new(1) }; }
/// The page whose script or task is running on this thread.
pub fn pg() -> &'static mut Page {
    let p = CUR.with(|c| c.get());
    assert!(!p.is_null());
    unsafe { &mut *p }
}
pub fn next_id() -> u32 {
    IDS.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    })
}

/// A page together with its script engine, and the history around it.
pub struct Tab {
    pub vm: Box<Vm>,
    pub page: Box<Page>,
    pub rx: Option<mpsc::Receiver<Msg>>,
    coming: Option<Coming>,
    failed: bool,
    /// When something last happened that may have left garbage.
    pub fresh: Option<Instant>,
}
/// A document that has been asked for but has not arrived.
struct Coming {
    id: u32,
    url: String,
    replace: bool,
    travel: Option<usize>,
    from: String,
    frag: Option<String>,
}

/// How long a page is quiet before its memory is tidied.
pub const CALM: Duration = Duration::from_millis(200);
struct Enter(*mut Page);
impl Drop for Enter {
    fn drop(&mut self) {
        CUR.with(|c| c.set(self.0));
    }
}

impl Tab {
    pub fn new(env: Rc<Env>, vw: f32, vh: f32, dpr: f32) -> Tab {
        let (tx, rx) = mpsc::channel();
        let net = env.net.with(tx);
        let rx = match env.wake.clone() {
            None => rx,
            Some(w) => {
                let (tx, out) = mpsc::channel();
                let _ = std::thread::Builder::new().name("wake".into()).stack_size(64 << 10).spawn(move || {
                    for m in rx {
                        if tx.send(m).is_err() {
                            return;
                        }
                        w();
                    }
                });
                out
            }
        };
        let page = Page::new(env, net, Url::parse("about:blank", None).unwrap(), vw, vh, dpr);
        let mut t = Tab {
            vm: Vm::new(),
            page: Box::new(page),
            rx: Some(rx),
            coming: None,
            failed: false,
            fresh: Some(Instant::now()),
        };
        t.enter(|vm| bind::init(vm));
        t
    }
    pub fn enter<R>(&mut self, f: impl FnOnce(&mut Vm) -> R) -> R {
        let p: *mut Page = &mut *self.page;
        let _g = Enter(CUR.with(|c| c.replace(p)));
        let here = 0usize;
        let base = &here as *const usize as usize;
        let old = self.vm.heap.stack_base;
        if base > old || old == 0 || self.page.depth == 0 {
            self.vm.set_stack_base(base + 8192);
        }
        f(&mut self.vm)
    }
    /// Replaces the document. The old page and its script heap are freed.
    pub fn load(&mut self, res: Response, referrer: String) {
        let old = &mut *self.page;
        let url = Url::parse(&res.url, None).unwrap_or_else(|| Url::parse("about:blank", None).unwrap());
        for id in old.by_id.keys().chain(old.reqs.keys()) {
            old.net.cancel(*id);
        }
        let mut p = Page::new(old.env.clone(), old.net.clone(), url, old.vw, old.vh, old.dpr);
        p.referrer = referrer;
        p.top = old.top;
        p.parent = old.parent;
        p.frame_id = old.frame_id;
        p.hist = std::mem::take(&mut old.hist);
        p.at = old.at;
        p.mouse = old.mouse;
        p.room = old.room.clone();
        for id in old.media.keys() {
            old.net.cancel(*id);
        }
        if old.top && old.env.tabs.get() <= 1 {
            text::clear_web();
        }
        crate::paint::trim();
        self.vm = Vm::new();
        self.page = Box::new(p);
        self.enter(|vm| {
            bind::init(vm);
            pg().start(res);
            after_dom(vm);
        });
    }
    /// Starts loading an address.
    pub fn open(&mut self, url: &str) -> Result<(), String> {
        self.go(Nav::Go {
            url: url.into(),
            method: "GET".into(),
            body: vec![],
            ctype: String::new(),
            replace: self.page.hist.is_empty(),
        })
    }
    pub fn go(&mut self, nav: Nav) -> Result<(), String> {
        let p = &mut *self.page;
        let from = if p.url.scheme.starts_with("http") { p.url.no_frag() } else { String::new() };
        if let Some(e) = p.hist.get_mut(p.at) {
            e.scroll = p.scroll;
            e.title = p.title.clone();
        }
        let (req, replace, travel) = match nav {
            Nav::Html(h) => {
                let u = p.url.href();
                self.load(html_page(u, h), from);
                return Ok(());
            }
            Nav::Go { url, replace, .. } if url.starts_with(OWN) => {
                let (top, env) = (p.top, p.env.clone());
                let r = match (top, env.own.get()) {
                    (true, Some(f)) => f(&url),
                    _ => Own::Stay,
                };
                let same = url.split('?').next() == p.url.href().split('?').next();
                match r {
                    Own::Stay => {}
                    Own::Go(u) => return self.open(&u),
                    Own::Page(h) => {
                        self.stop();
                        self.commit(&url, replace || same, None);
                        self.load(html_page(url, h), String::new());
                    }
                }
                return Ok(());
            }
            Nav::Go { url, method, body, ctype, replace } => {
                let mut h = vec![(
                    "Accept".into(),
                    "text/html,application/xhtml+xml,application/xml;q=0.9,image/webp,*/*;q=0.8".into(),
                )];
                if !ctype.is_empty() {
                    h.push(("Content-Type".into(), ctype));
                }
                if !from.is_empty() {
                    h.push(("Referer".into(), referer(&p.url, &Url::parse(&url, None))));
                }
                (
                    Request {
                        method,
                        url,
                        headers: h,
                        body,
                        cookies: true,
                        origin: p.url.origin(),
                        ..Default::default()
                    },
                    replace,
                    None,
                )
            }
            Nav::Reload if p.url.scheme == "pebble" => {
                let u = p.url.href();
                return self.go(Nav::Go {
                    url: u,
                    method: String::new(),
                    body: vec![],
                    ctype: String::new(),
                    replace: true,
                });
            }
            Nav::Reload => {
                (Request { method: "GET".into(), url: p.url.href(), cookies: true, ..Default::default() }, true, None)
            }
            Nav::Travel(n) => {
                let to = p.at as i64 + n as i64;
                if to < 0 || to >= p.hist.len() as i64 || n == 0 {
                    return Ok(());
                }
                let to = to as usize;
                let e = p.hist[to].clone();
                if e.doc == p.hist[p.at].doc {
                    let old = p.url.clone();
                    p.at = to;
                    if let Some(u) = Url::parse(&e.url, None) {
                        p.url = u;
                    }
                    self.enter(|vm| {
                        bind::popstate(vm, &old);
                        pg().scroll = e.scroll;
                    });
                    return Ok(());
                }
                if e.url.starts_with(OWN) {
                    self.stop();
                    if let Some(Own::Page(h)) = self.page.env.own.get().map(|f| f(&e.url)) {
                        self.commit(&e.url, true, Some(to));
                        self.load(html_page(e.url, h), String::new());
                    }
                    return Ok(());
                }
                (Request { method: "GET".into(), url: e.url, cookies: true, ..Default::default() }, true, Some(to))
            }
        };
        let frag = Url::parse(&req.url, None).and_then(|u| u.frag);
        self.stop();
        let id = next_id();
        self.coming = Some(Coming { id, url: req.url.clone(), replace, travel, from, frag });
        self.page.net.send(id, req);
        Ok(())
    }
    /// The address being loaded, if any.
    pub fn loading(&self) -> Option<&str> {
        self.coming.as_ref().map(|c| &c.url[..])
    }
    /// Whether the last navigation got no answer.
    pub fn failed(&self) -> bool {
        self.failed
    }
    /// Gives up on a navigation that has not produced a document yet.
    pub fn stop(&mut self) {
        if let Some(c) = self.coming.take() {
            self.page.net.cancel(c.id);
        }
    }
    fn arrive(&mut self, r: Result<Response, String>) {
        let Some(Coming { url, replace, travel, from, frag, .. }) = self.coming.take() else { return };
        let log = |k: &str, m: &str| (self.page.env.log)(k, m);
        self.failed = r.is_err();
        let mut res = match r {
            Ok(r) => r,
            Err(e) => {
                log("network", &format!("{url}: {e}"));
                let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
                let b = format!("<!DOCTYPE html><title>Page not available</title><body style='font:16px sans-serif;margin:15vh auto;max-width:560px;color:#444'><h1 style='font-size:24px;color:#222'>This page can't be opened</h1><p>{}</p><p style='color:#888'>{}</p>", esc(&url), esc(&e));
                Response {
                    url: url.clone(),
                    status: 0,
                    headers: vec![("content-type".into(), "text/html;charset=utf-8".into())],
                    body: b.into_bytes(),
                    ..Default::default()
                }
            }
        };
        if matches!(res.status, 204 | 205) {
            return;
        }
        if res.header("content-disposition").is_some_and(|d| d.trim_start().starts_with("attachment")) {
            log("download", &res.url);
            return;
        }
        if let (Some(f), false) = (frag, res.url.contains('#')) {
            res.url += &format!("#{f}");
        }
        self.commit(&res.url.clone(), replace, travel);
        let sc = travel.map(|t| self.page.hist[t].scroll);
        self.load(res, from);
        if let Some(s) = sc {
            self.page.scroll = s;
        }
    }
    fn commit(&mut self, url: &str, replace: bool, travel: Option<usize>) {
        let p = &mut *self.page;
        let doc = next_id();
        if let Some(t) = travel {
            p.at = t;
            p.hist[t].doc = doc;
            p.hist[t].url = url.into();
            return;
        }
        let e = Entry { url: url.into(), doc, ..Default::default() };
        if replace && !p.hist.is_empty() {
            let a = p.at;
            p.hist[a] = e;
        } else {
            p.hist.truncate(p.at + 1);
            p.hist.push(e);
            p.at = p.hist.len() - 1;
        }
    }
    /// Runs one turn of the event loop, waiting at most `wait` for something
    /// to happen. Returns false when nothing was done.
    pub fn tick(&mut self, wait: Duration) -> bool {
        let w = self.enter(|_| pg().until());
        let w = w.map_or(wait, |x| x.min(wait));
        let rx = self.rx.take().unwrap();
        let mut did = false;
        let first = if w.is_zero() { rx.try_recv().ok() } else { rx.recv_timeout(w).ok() };
        for m in first.into_iter().chain(std::iter::from_fn(|| rx.try_recv().ok()).take(64)) {
            did = true;
            self.deliver(m);
        }
        self.rx = Some(rx);
        did |= self.turn();
        if let Some(n) = self.page.nav.take() {
            did = true;
            let own = matches!(&n, Nav::Go { url, .. } if url.starts_with(OWN));
            if !own || self.page.url.scheme == "pebble" {
                let _ = self.go(n);
            }
        }
        if did {
            self.fresh = Some(Instant::now());
        } else if self.fresh.is_some_and(|f| f.elapsed() > CALM) && !self.busy() {
            self.tidy();
        }
        did
    }
    /// Collects garbage and gives unused memory back while nothing happens.
    fn tidy(&mut self) {
        self.fresh = None;
        self.enter(|vm| vm.gc());
        for f in &mut self.page.frames {
            f.1.tidy();
        }
        js::alloc::release();
    }
    fn deliver(&mut self, m: Msg) -> Option<Msg> {
        if self.coming.as_ref().is_some_and(|c| c.id == m.id) {
            if let Event::Done(r) = m.ev {
                self.arrive(r);
            }
            return None;
        }
        if self.page.knows(m.id) {
            self.enter(|vm| message(vm, m));
            return None;
        }
        let mut m = Some(m);
        for (_, t) in self.page.frames.iter_mut() {
            if let Some(x) = m.take() {
                m = t.deliver(x);
            }
        }
        m
    }
    fn turn(&mut self) -> bool {
        let mut did = self.enter(turn);
        let n = self.page.frames.len();
        for i in 0..n {
            if i >= self.page.frames.len() {
                break;
            }
            let mut f = std::mem::take(&mut self.page.frames);
            did |= f[i].1.turn();
            if let Some(nav) = f[i].1.page.nav.take() {
                let _ = f[i].1.go(nav);
                did = true;
            }
            f.append(&mut self.page.frames);
            self.page.frames = f;
        }
        did
    }
    /// True while the page still has loading work of its own.
    pub fn busy(&self) -> bool {
        self.coming.is_some()
            || !self.page.loaded
            || !self.page.reqs.is_empty()
            || self.page.pending > 0
            || self.page.nav.is_some()
            || self.page.frames.iter().any(|f| f.1.busy())
    }
    /// Runs until the page is quiet or `max` has passed.
    pub fn settle(&mut self, max: Duration, quiet: Duration) {
        let t0 = Instant::now();
        let mut calm = Instant::now();
        loop {
            let e = t0.elapsed();
            if e >= max || self.page.closed {
                return;
            }
            let did = self.tick((max - e).min(Duration::from_millis(20)));
            let soon = self
                .page
                .timers
                .iter()
                .any(|t| t.every.is_none() && t.at < Instant::now() + Duration::from_millis(500) && t.level < 20);
            // An animation alone does not keep a page from having settled.
            if self.busy() || soon || did && self.page.raf.is_empty() && !self.page.st.animating {
                calm = Instant::now();
            } else if calm.elapsed() >= quiet {
                return;
            }
        }
    }
    pub fn close(&mut self) {
        self.enter(|vm| {
            bind::fire(vm, Tgt::Win, "pagehide", 0);
        });
    }
}
/// Passes messages from one side of a worker to the other.
fn relay(rx: mpsc::Receiver<(u8, Vec<u8>)>, tx: mpsc::Sender<Msg>, id: u32) {
    for (op, b) in rx {
        let end = op == 8;
        let ev = if end {
            Event::Closed(1000, String::new(), true)
        } else {
            Event::Text(String::from_utf8_lossy(&b).into_owned())
        };
        if tx.send(Msg { id, ev }).is_err() || end {
            return;
        }
    }
}
#[allow(clippy::too_many_arguments)]
fn work(
    net: Net,
    up: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<(u8, Vec<u8>)>,
    base: Url,
    url: String,
    name: String,
    module: bool,
    id: u32,
) {
    // Request numbers must not clash with those of the page.
    IDS.with(|c| c.set(id.wrapping_mul(1 << 20) | 1 << 30));
    let (out, back) = mpsc::channel();
    let log = out.clone();
    let u2 = up.clone();
    std::thread::spawn(move || relay(back, u2, id));
    let say = move |l: &str, s: &str| {
        let _ = log.send((1, format!("l{l}\0{s}").into_bytes()));
    };
    let env = Rc::new(Env {
        net,
        local: Default::default(),
        session: Default::default(),
        log: Box::new(say),
        images: false,
        scripts: true,
        dark: Cell::new(false),
        headless: true,
        screen: (0, 0),
        profile: None,
        dirty: Cell::new(false),
        tabs: Cell::new(2),
        wake: None,
        own: Default::default(),
        ask: Default::default(),
    });
    let mut t = Tab::new(env, 0.0, 0.0, 1.0);
    {
        let p = &mut t.page;
        p.worker = true;
        p.url = base.clone();
        p.base = base;
        p.loaded = true;
    }
    let port = t.page.net.port();
    let me = next_id();
    std::thread::spawn(move || relay(rx, port, me));
    let src = t
        .page
        .net
        .fetch(&Request { method: "GET".into(), url: url.clone(), cookies: true, ..Default::default() })
        .and_then(|r| {
            if r.status / 100 == 2 {
                Ok(net::to_text(&r.body, r.charset().as_deref()))
            } else {
                Err(format!("{url} answered {}", r.status))
            }
        });
    let src = match src {
        Ok(s) => s,
        Err(e) => {
            let _ = out.send((1, format!("e{e}").into_bytes()));
            let _ = out.send((8, vec![]));
            return;
        }
    };
    if let Some(u) = Url::parse(&url, None).filter(|u| u.scheme.starts_with("http")) {
        t.page.url = u.clone();
        t.page.base = u;
    }
    t.page.sockets.insert(me, (out.clone(), Value::UNDEF));
    t.enter(|vm| {
        bind::start_worker(vm, me, &name);
        if module {
            let r = crate::v8run::eval_module(vm, &src, &url).map(|v| v.to_obj());
            match r {
                Ok(m) => {
                    if let Some(m) = m {
                        pg().keep_module(vm, m)
                    }
                }
                Err(e) => bind::report(vm, e),
            }
            bind::checkpoint(vm);
        } else {
            bind::run_source(vm, &src, &url);
        }
    });
    while t.page.sockets.contains_key(&me) && !t.page.closed {
        t.tick(Duration::from_secs(5));
    }
    let _ = out.send((8, vec![]));
}
/// The Referer header under strict-origin-when-cross-origin.
pub fn referer(from: &Url, to: &Option<Url>) -> String {
    match to {
        Some(t) if t.origin() == from.origin() => {
            let mut f = from.clone();
            f.user.clear();
            f.pass.clear();
            f.no_frag()
        }
        _ => from.origin() + "/",
    }
}

/// One round of due work for the current page.
fn turn(vm: &mut Vm) -> bool {
    let p = pg();
    let mut did = false;
    // A task may queue another, as script schedulers do for ever, so stop after
    // a while to let timers, the network, painting and input have their turn.
    let start = Instant::now();
    while let Some(t) = p.tasks.pop_front() {
        did = true;
        t(vm);
        bind::checkpoint(vm);
        if start.elapsed() >= Duration::from_millis(4) {
            break;
        }
    }
    did |= advance(vm);
    if !p.waits.is_empty() {
        for i in std::mem::take(&mut p.waits) {
            match p.frames.iter().find(|f| f.0 == i) {
                Some(f) if f.1.coming.is_some() || !f.1.page.loaded => p.waits.push(i),
                Some(_) => {
                    p.repaint = true;
                    did = true;
                    bind::fire(vm, Tgt::Node(i), "load", 0);
                }
                None => {}
            }
        }
    }
    let now = Instant::now();
    let mut due: Vec<(Instant, u32)> = p.timers.iter().filter(|t| t.at <= now).map(|t| (t.at, t.id)).collect();
    due.sort();
    for (_, id) in due {
        let Some(i) = p.timers.iter().position(|t| t.id == id) else { continue };
        did = true;
        let (f, args, lv);
        if let Some(e) = p.timers[i].every {
            let t = &mut p.timers[i];
            t.at = Instant::now() + e.max(Duration::from_millis(if t.level > 4 { 4 } else { 1 }));
            t.level += 1;
            f = t.f;
            args = t.args.clone();
            lv = t.level;
        } else {
            let t = p.timers.swap_remove(i);
            f = t.f;
            args = t.args;
            lv = t.level;
        }
        p.level = lv;
        if f.is_str() {
            let s = f.as_str().to_rust();
            bind::run_source(vm, &s, "timer");
        } else {
            let g = Value::obj(vm.global);
            bind::run_cb(vm, f, g, &args);
        }
        p.level = 0;
        if p.nav.is_some() {
            return true;
        }
    }
    if p.frame_due() && now.duration_since(p.last_frame) >= Duration::from_micros(16_000) {
        frame(vm);
        did = true;
    }
    if !did && !p.idle.is_empty() {
        did = true;
        let v = js::gc::RVec::from(std::mem::take(&mut p.idle).into_iter().map(|x| x.1).collect());
        for f in v.iter().copied() {
            let o = vm.new_object();
            vm.method(o, "timeRemaining", 0, |_, _, _| Ok(Value::num(10.0)));
            let k = vm.intern("didTimeout");
            vm.define(o, k, Value::FALSE, 7);
            bind::run_cb(vm, f, Value::UNDEF, &[Value::obj(o)]);
        }
    }
    did
}
/// Runs animation callbacks and observers, then sends queued scroll events.
pub fn frame(vm: &mut Vm) {
    let p = pg();
    let start = Instant::now();
    p.last_frame = start;
    let t = p.now();
    if std::mem::take(&mut p.resized) {
        bind::fire(vm, Tgt::Win, "resize", 0);
    }
    for n in std::mem::take(&mut p.scrolled) {
        bind::fire(vm, Tgt::Node(n), "scroll", if n == DOC { bind::BUBBLES } else { 0 });
    }
    let v = js::gc::RVec::from(std::mem::take(&mut p.raf).into_iter().map(|x| x.1).collect());
    for f in v.iter().copied() {
        bind::run_cb(vm, f, Value::UNDEF, &[Value::num(t)]);
    }
    if p.st.animating {
        p.st.advance = true;
        p.layout();
    }
    for (n, ty, name, el) in std::mem::take(&mut p.st.events) {
        bind::anim_event(vm, n, ty, &name, el);
    }
    if !p.hooks.is_empty() {
        p.layout();
        p.hook_dirty = false;
        for h in p.hooks.clone() {
            bind::run_cb(vm, h, Value::UNDEF, &[Value::num(t)]);
        }
    }
    // A slow frame puts off the next one, so that loading and input get a turn.
    p.last_frame = start + start.elapsed().saturating_sub(Duration::from_millis(16)) * 2;
}
/// Moves document loading forward as far as possible.
fn advance(vm: &mut Vm) -> bool {
    let p = pg();
    let mut did = false;
    loop {
        if p.nav.is_some() {
            return did;
        }
        if let Some(n) = p.blocked {
            let ok = p.scripts.get(&n).is_some_and(|s| s.src.is_some() || s.failed) && p.sheets_wait.is_empty();
            if !ok {
                return did;
            }
            p.blocked = None;
            did = true;
            exec(vm, n);
            continue;
        }
        if let Some(n) = p.ordered.front().copied() {
            if p.scripts.get(&n).is_none_or(|s| s.src.is_some() || s.failed) {
                p.ordered.pop_front();
                did = true;
                exec(vm, n);
                continue;
            }
        }
        if let Some(mut ps) = p.parser.take() {
            did = true;
            p.parsing = true;
            let s = ps.run(&mut p.d);
            p.parsing = false;
            // The parser says itself when its scripts are ready to run.
            let log = std::mem::take(&mut p.d.log);
            let d = &p.d;
            let log = log
                .into_iter()
                .filter(|l| !matches!(l, Log::In(i) | Log::Text(i) | Log::Attr(i, ..) if d.tag(*i) == "script"))
                .collect();
            p.d.log = log;
            if let Step::Script(id) = s {
                p.parser = Some(ps);
                after_dom(vm);
                prepare(vm, id, true);
            } else {
                after_dom(vm);
            }
            continue;
        }
        if p.ready == 0 {
            p.ready = 1;
            did = true;
            p.mark("domInteractive");
            bind::fire(vm, Tgt::Node(DOC), "readystatechange", 0);
            continue;
        }
        if p.ready == 1 {
            if let Some(n) = p.deferred.front().copied() {
                if p.scripts.get(&n).is_none_or(|s| s.src.is_some() || s.failed) && p.sheets_wait.is_empty() {
                    p.deferred.pop_front();
                    did = true;
                    exec(vm, n);
                    continue;
                }
                return did;
            }
            if !p.marks.iter().any(|m| m.0 == "domContentLoadedEventStart") {
                did = true;
                p.mark("domContentLoadedEventStart");
                bind::fire(vm, Tgt::Node(DOC), "DOMContentLoaded", bind::BUBBLES);
                p.mark("domContentLoadedEventEnd");
                p.anchor();
                continue;
            }
            // Style and fonts decide what else has to load.
            if p.pending == 0 && p.sheets_wait.is_empty() {
                p.layout();
            }
            if p.pending == 0
                && p.sheets_wait.is_empty()
                && p.ordered.is_empty()
                && !p.scripts.values().any(|s| s.external && s.src.is_none() && !s.failed)
                && p.frames.iter().all(|f| f.1.coming.is_none() && f.1.page.loaded)
                && p.waits.is_empty()
                && p.tasks.is_empty()
            {
                p.ready = 2;
                did = true;
                p.mark("domComplete");
                bind::fire(vm, Tgt::Node(DOC), "readystatechange", 0);
                p.mark("loadEventStart");
                bind::fire(vm, Tgt::Win, "load", 0);
                p.loaded = true;
                p.site_icon();
                bind::fire(vm, Tgt::Win, "pageshow", 0);
                p.mark("loadEventEnd");
                p.loads.retain(|_, l| l.done.is_none());
                p.repaint = true;
                continue;
            }
        }
        return did;
    }
}
/// Decides what to do with a script element.
pub fn prepare(vm: &mut Vm, id: Id, parser: bool) {
    let p = pg();
    if p.d.elem(id).is_none() || p.d.ex(id).is_some_and(|x| x.started) || !p.env.scripts {
        return;
    }
    let ty = p.d.attr(id, "type").map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
    let module = ty == "module";
    let src = p.d.attr(id, "src").map(String::from);
    let text = if src.is_none() { p.d.text_of(id) } else { String::new() };
    if src.is_none() && text.is_empty() {
        return;
    }
    if ty == "importmap" {
        p.d.extra(id).started = true;
        bind::import_map(vm, &text);
        return;
    }
    if !(module
        || ty.is_empty()
        || matches!(
            &ty[..],
            "text/javascript"
                | "application/javascript"
                | "text/ecmascript"
                | "application/ecmascript"
                | "application/x-javascript"
                | "text/jscript"
        ))
        || !module && p.d.attr(id, "nomodule").is_some()
    {
        return;
    }
    p.d.extra(id).started = true;
    let has = |a: &str| p.d.attr(id, a).is_some();
    let (asy, defer) = (has("async"), has("defer"));
    let n = next_id();
    if let Some(s) = src {
        let Some(u) = Url::parse(&s, Some(&p.base)).filter(|_| !s.is_empty()) else {
            p.tasks.push_back(Box::new(move |vm| {
                bind::fire(vm, Tgt::Node(id), "error", 0);
            }));
            return;
        };
        p.scripts.insert(n, Script { id, url: u.href(), src: None, module, failed: false, external: true });
        if parser && !asy {
            if defer || module {
                p.deferred.push_back(n);
            } else {
                p.blocked = Some(n);
            }
        } else if !parser && !asy && bind::ordered(vm, id) {
            p.ordered.push_back(n);
        } else { /* runs on arrival */
        }
        p.request(u.href(), Want::Script(n));
    } else {
        let url = p.url.href();
        p.scripts.insert(n, Script { id, url, src: Some(text), module, failed: false, external: false });
        if module {
            if p.ready == 0 && !asy {
                p.deferred.push_back(n);
            } else {
                p.tasks.push_back(Box::new(move |vm| exec(vm, n)));
            }
        } else if parser && !p.sheets_wait.is_empty() {
            p.blocked = Some(n);
        } else {
            exec(vm, n);
        }
    }
}
fn exec(vm: &mut Vm, n: u32) {
    let p = pg();
    let Some(s) = p.scripts.remove(&n) else { return };
    let id = s.id;
    let Some(src) = s.src else {
        bind::fire(vm, Tgt::Node(id), "error", 0);
        return;
    };
    let old = std::mem::replace(&mut p.current, if s.module { 0 } else { id });
    if s.module {
        p.depth += 1;
        let r = crate::v8run::eval_module(vm, &src, &s.url).map(|v| v.to_obj());
        p.depth -= 1;
        drop(src);
        match r {
            Ok(m) => {
                if let Some(m) = m {
                    p.keep_module(vm, m)
                }
            }
            Err(e) => bind::report(vm, e),
        }
        bind::checkpoint(vm);
    } else {
        bind::run_source(vm, &src, &s.url);
    }
    p.current = old;
    after_dom(vm);
    if s.external {
        bind::fire(vm, Tgt::Node(id), "load", 0);
    }
}
/// Handles everything the tree logged since the last call.
pub fn after_dom(vm: &mut Vm) {
    let p = pg();
    if p.d.log.is_empty() || p.parsing {
        return;
    }
    let mut n = 0;
    while !p.d.log.is_empty() && n < 1000 {
        n += 1;
        let log = std::mem::take(&mut p.d.log);
        let mut done = HashSet::new();
        let mut order = false;
        for l in log {
            let i = match &l {
                Log::In(i) | Log::Out(i) | Log::Attr(i, ..) | Log::Text(i) => *i,
            };
            if p.d.elem(i).is_none() {
                if let Log::Out(i) = l {
                    p.sheets.remove(&i);
                }
                continue;
            }
            let tag = p.d.tag(i);
            if tag.contains('-') || !p.custom.is_empty() && p.d.attr(i, "is").is_some() {
                bind::custom_reaction(vm, &l, i);
                continue;
            }
            match (&l, tag) {
                (Log::In(_), "script") => {
                    if p.parser.is_none() || p.current != 0 || p.depth > 0 {
                        if !p.in_parser(i) {
                            prepare(vm, i, false);
                        }
                    }
                }
                (Log::Text(_), "script") => {
                    if p.d.connected(i) && !p.in_parser(i) {
                        prepare(vm, i, false);
                    }
                }
                (Log::Attr(_, a, _), "script") if a.s() == "src" => {
                    if p.d.connected(i) && !p.in_parser(i) {
                        prepare(vm, i, false);
                    }
                }
                (_, "style") => {
                    order = true;
                    if done.insert(i) {
                        p.style_el(i);
                    }
                }
                (Log::Attr(_, a, _), "link") if !matches!(a.s(), "href" | "rel" | "media" | "disabled" | "type") => {}
                (_, "link") => {
                    order = true;
                    if done.insert(i) {
                        p.link_el(vm, i, matches!(&l, Log::Attr(_, a, _) if a.s() == "media"));
                    }
                }
                (Log::In(_), "img") => {
                    if !p.img_urls.contains_key(&i) {
                        p.img_el(i);
                    }
                }
                (Log::Attr(_, a, _), "img") if matches!(a.s(), "src" | "srcset" | "sizes") => p.img_el(i),
                (_, "source") => {
                    let q = p.d.n(i).parent;
                    if q != 0 && matches!(l, Log::In(_)) && crate::player::is(p, q) {
                        crate::player::inserted(vm, q);
                    }
                    if q != 0 && p.d.tag(q) == "picture" {
                        for k in p.d.kid_elems(q).collect::<Vec<_>>() {
                            if p.d.tag(k) == "img" && done.insert(k) {
                                p.img_el(k);
                            }
                        }
                    }
                }
                (Log::Attr(_, a, _), "input") if a.s() == "src" => p.img_el(i),
                (Log::In(_), "input") => {
                    if p.d.attr(i, "type") == Some("image") {
                        p.img_el(i);
                    }
                    if p.d.attr(i, "autofocus").is_some() && p.d.focus == 0 {
                        p.d.focus = i;
                    }
                }
                (_, "video") if !matches!(l, Log::Out(_)) => {
                    let poster = matches!(&l, Log::In(_)) || matches!(&l, Log::Attr(_, a, _) if a.s() == "poster");
                    if let Some(s) = p.d.attr(i, "poster").filter(|_| poster).map(String::from) {
                        p.img_url(i, &s, false);
                    }
                    media_el(vm, &l, i);
                }
                (_, "audio" | "video") => media_el(vm, &l, i),
                (Log::In(_), "iframe") => p.frame_el(i),
                (Log::Attr(_, a, _), "iframe") if matches!(a.s(), "src" | "srcdoc") => {
                    if p.d.connected(i) {
                        p.frame_el(i);
                    }
                }
                (Log::Out(_), "iframe") => p.frames.retain(|f| f.0 != i),
                (_, "base") => {
                    let h =
                        p.d.descend(DOC)
                            .find(|k| p.d.tag(*k) == "base" && p.d.attr(*k, "href").is_some())
                            .and_then(|k| Url::parse(p.d.attr(k, "href").unwrap(), Some(&p.url)));
                    p.base = h.unwrap_or_else(|| p.url.clone());
                }
                (Log::In(_), "meta") => p.meta_el(i),
                _ => {}
            }
        }
        if order {
            p.order_sheets();
        }
    }
}
fn media_el(vm: &mut Vm, l: &Log, i: Id) {
    match l {
        Log::In(_) => crate::player::inserted(vm, i),
        Log::Out(_) => crate::player::removed(vm, i),
        Log::Attr(_, a, _) => crate::player::changed(vm, i, a.s()),
        _ => {}
    }
}
/// Handles a network message for the current page.
fn message(vm: &mut Vm, m: Msg) {
    let p = pg();
    if let Some((_, f)) = p.sockets.get(&m.id) {
        let f = *f;
        let (k, v): (&str, Vec<Value>) = match m.ev {
            Event::Open(s) => ("open", vec![vm.str(&s)]),
            Event::Text(s) => ("message", vec![vm.str(&s)]),
            Event::Binary(b) => ("binary", vec![Value::obj(js::builtins::typed::new_buffer(vm, b))]),
            Event::Closed(c, r, ok) => {
                p.sockets.remove(&m.id);
                let r = vm.str(&r);
                ("close", vec![Value::int(c as i32), r, Value::bool(ok)])
            }
            _ => return,
        };
        let mut a = vec![vm.str(k)];
        a.extend(v);
        bind::run_cb(vm, f, Value::UNDEF, &a);
        return;
    }
    if p.sounds.knows(m.id) {
        crate::webaudio::message(vm, m.id);
        return;
    }
    if let Some(i) = p.media.get(&m.id) {
        crate::player::message(vm, *i, m.ev);
        return;
    }
    match m.ev {
        Event::Done(r) => {
            if let Some(w) = p.reqs.remove(&m.id) {
                if let Want::Js(f) = w {
                    bind::fetched(vm, f, r);
                }
                return;
            }
            let Some(u) = p.by_id.remove(&m.id) else { return };
            let r = r.map(Rc::new);
            let now = p.now();
            let Some(l) = p.loads.get_mut(&u) else { return };
            if p.timings.len() < 250 {
                p.timings.push((u.clone(), l.start, now));
            }
            let w = std::mem::take(&mut l.waiters);
            if w.is_empty() {
                l.done = Some(r);
                return;
            }
            p.loads.remove(&u);
            for w in w {
                arrived(vm, w, &r);
            }
        }
        Event::Head(r) => {
            if let Some(Want::Js(f)) = p.reqs.get(&m.id) {
                let f = *f;
                let o = bind::response(vm, &r);
                let k = vm.str("head");
                bind::run_cb(vm, f, Value::UNDEF, &[k, Value::obj(o)]);
            }
        }
        Event::Chunk(b) => {
            if let (Some(Want::Js(f)), false) = (p.reqs.get(&m.id), b.is_empty()) {
                let f = *f;
                let k = vm.str("chunk");
                let b = js::builtins::typed::new_buffer(vm, b);
                bind::run_cb(vm, f, Value::UNDEF, &[k, Value::obj(b)]);
            }
        }
        _ => {}
    }
}
fn arrived(vm: &mut Vm, w: Want, r: &Result<Rc<Response>, String>) {
    let p = pg();
    let good = r.as_ref().ok().filter(|r| r.status / 100 == 2);
    if let (None, false) = (good, matches!(w, Want::Js(_) | Want::Preload | Want::Icon)) {
        let m = match r {
            Ok(r) => format!("{} answered {}", r.url, r.status),
            Err(e) => e.clone(),
        };
        (p.env.log)("network", &m);
    }
    match w {
        Want::Script(n) => {
            if let Some(s) = p.scripts.get_mut(&n) {
                match good {
                    Some(r) => {
                        s.src = Some(net::to_text(&r.body, r.charset().as_deref()));
                    }
                    None => s.failed = true,
                }
            }
            if p.blocked != Some(n) && !p.deferred.contains(&n) && !p.ordered.contains(&n) {
                exec(vm, n);
            }
        }
        Want::Sheet(i, u, block) => {
            p.pending -= 1;
            if block {
                p.sheets_wait.remove(&i);
            }
            if p.d.elem(i).is_some() {
                if let Some(r) = good {
                    let t = net::to_text(&r.body, r.charset().as_deref());
                    p.set_sheet(i, &t, r.url.clone());
                    p.order_sheets();
                }
                let ok = good.is_some();
                let _ = u;
                bind::fire(vm, Tgt::Node(i), if ok { "load" } else { "error" }, 0);
            }
        }
        Want::Import(i, u) => {
            p.pending -= 1;
            let sub = good
                .map(|r| {
                    let mut v = css::sheet(&net::to_text(&r.body, r.charset().as_deref()));
                    absolutize(&mut v, &r.url);
                    v
                })
                .unwrap_or_default();
            if let Some(s) = p.sheets.get_mut(&i) {
                s.imports = s.imports.saturating_sub(1);
                replace_import(Rc::make_mut(&mut s.rules), &u, &sub);
                p.imports(i);
                p.order_sheets();
            }
            p.sheets_wait.remove(&i);
            if p.sheets.get(&i).is_some_and(|s| s.imports > 0) {
                p.sheets_wait.insert(i);
            }
        }
        Want::Img(i, gen) => {
            p.pending -= 1;
            let Some((u, g, _)) = p.img_urls.get(&i).cloned() else { return };
            if g != gen {
                return;
            }
            let im =
                p.images.get(&u).cloned().flatten().or_else(|| good.and_then(|r| Image::load(&r.body).map(Rc::new)));
            p.images.insert(u, im.clone());
            let ok = im.is_some();
            if p.d.elem(i).is_some() {
                p.d.extra(i).image = im;
                p.img_urls.get_mut(&i).unwrap().2 = true;
                p.relayout = true;
                bind::fire(vm, Tgt::Node(i), if ok { "load" } else { "error" }, 0);
            }
        }
        Want::Css(u) => {
            p.pending -= 1;
            p.images.insert(u, good.and_then(|r| Image::load(&r.body).map(Rc::new)));
            p.repaint = true;
            p.relayout = true;
        }
        Want::Font(i) => {
            p.pending -= 1;
            if let (Some(r), Some(f)) = (good, p.st.faces.get(i).cloned()) {
                if add_face(&f, r.body.clone()) {
                    p.relayout = true;
                    p.repaint = true;
                }
            }
            bind::font_event(vm);
        }
        Want::Icon => {
            p.icon = good.and_then(|r| Image::load(&r.body).or_else(|| crate::image::ico(&r.body))).map(Rc::new);
        }
        Want::Js(_) | Want::Preload => {}
    }
}
fn face_desc<'a>(f: &'a [css::Decl], n: &str) -> Option<&'a [Tk]> {
    f.iter().rev().find(|d| d.name.s() == n).map(|d| &d.v[..])
}
fn face_family(f: &[css::Decl]) -> String {
    face_desc(f, "font-family")
        .map(|v| {
            v.iter()
                .map(|k| match k {
                    Tk::Str(s) => s.to_string(),
                    k => css::css_text(std::slice::from_ref(k)),
                })
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}
fn face_range(f: &[css::Decl]) -> Vec<(u32, u32)> {
    let Some(v) = face_desc(f, "unicode-range") else { return vec![] };
    css::css_text(v)
        .replace(' ', "")
        .split(',')
        .filter_map(|r| {
            let r = r.strip_prefix("U+").or(r.strip_prefix("u+"))?;
            if r.contains('?') {
                return Some((
                    u32::from_str_radix(&r.replace('?', "0"), 16).ok()?,
                    u32::from_str_radix(&r.replace('?', "F"), 16).ok()?,
                ));
            }
            let (a, b) = r.split_once('-').unwrap_or((r, r));
            Some((u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(b, 16).ok()?))
        })
        .collect()
}
pub fn add_face(f: &[css::Decl], data: Vec<u8>) -> bool {
    let w = face_desc(f, "font-weight")
        .map(|v| {
            let n: Vec<f32> = v
                .iter()
                .filter_map(|k| match k {
                    Tk::Num(n) => Some(*n),
                    k => match k.id() {
                        "bold" => Some(700.0),
                        "normal" => Some(400.0),
                        _ => None,
                    },
                })
                .collect();
            (n.first().copied().unwrap_or(400.0), n.last().copied().unwrap_or(400.0))
        })
        .unwrap_or((400.0, 400.0));
    text::add_web(
        &face_family(f),
        w,
        face_desc(f, "font-style").is_some_and(|v| matches!(v[0].id(), "italic" | "oblique")),
        data,
        face_range(f),
    )
}
/// Rewrites relative url()s so that rules can move between sheets.
fn absolutize(v: &mut [Rule], base: &str) {
    let Some(b) = Url::parse(base, None) else { return };
    let b = &b;
    fn toks(t: &css::Toks, b: &Url) -> Option<css::Toks> {
        if !t.iter().any(|k| matches!(k, Tk::Url(_) | Tk::Func(..))) {
            return None;
        }
        let mut ch = false;
        let v: Vec<Tk> = t
            .iter()
            .map(|k| match k {
                Tk::Url(u) if !u.starts_with('#') && !u.starts_with("data:") => match Url::parse(u, Some(b)) {
                    Some(x) => {
                        ch = true;
                        Tk::Url(x.href().into())
                    }
                    None => k.clone(),
                },
                Tk::Func(n, a) => match toks(a, b) {
                    Some(x) => {
                        ch = true;
                        Tk::Func(*n, x)
                    }
                    None => k.clone(),
                },
                k => k.clone(),
            })
            .collect();
        if ch {
            Some(v.into())
        } else {
            None
        }
    }
    fn decls(d: &mut Rc<Vec<css::Decl>>, b: &Url) {
        if d.iter().any(|d| toks(&d.v, b).is_some()) {
            for x in Rc::make_mut(d) {
                if let Some(t) = toks(&x.v, b) {
                    x.v = t;
                }
            }
        }
    }
    for r in v {
        match r {
            Rule::Style(_, _, d, n) => {
                decls(d, b);
                absolutize(n, base);
            }
            Rule::Group(_, _, n) => absolutize(n, base),
            Rule::FontFace(d) => {
                if let Some(x) = Rc::make_mut(d).iter_mut().find(|x| x.name.s() == "src") {
                    if let Some(t) = toks(&x.v, b) {
                        x.v = t;
                    }
                }
            }
            Rule::Import(u, _) => {
                if let Some(x) = Url::parse(u, Some(b)) {
                    *u = x.href().into();
                }
            }
            Rule::Keyframes(_, k) => {
                for f in Rc::make_mut(k) {
                    for x in &mut f.1 {
                        if let Some(t) = toks(&x.v, b) {
                            x.v = t;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
fn replace_import(v: &mut Vec<Rule>, u: &str, sub: &[Rule]) {
    let mut i = 0;
    while i < v.len() {
        if let Rule::Import(x, m) = &v[i] {
            if &**x == u {
                let mut m: Vec<Tk> = m.to_vec();
                let mut r = sub.to_vec();
                if let Some(k) =
                    m.first().filter(|k| k.id() == "layer" || k.func().is_some_and(|f| f.0 == "layer")).cloned()
                {
                    r = vec![Rule::Group(2, k.func().map_or(Rc::from([]), |f| f.1.into()), r)];
                    m.remove(0);
                }
                if let Some(a) = m.first().and_then(|k| k.func()).filter(|f| f.0 == "supports").map(|f| f.1.to_vec()) {
                    r = vec![Rule::Group(1, vec![Tk::Block('(', a.into())].into(), r)];
                    m.remove(0);
                }
                let n = if m.is_empty() { r.len() } else { 1 };
                if m.is_empty() {
                    v.splice(i..i + 1, r);
                } else {
                    v[i] = Rule::Group(0, m.into(), r);
                }
                i += n;
                continue;
            }
        }
        i += 1;
    }
}
fn find_imports(v: &[Rule], o: &mut Vec<String>) {
    for r in v {
        match r {
            Rule::Import(u, _) => o.push(u.to_string()),
            Rule::Group(_, _, n) => find_imports(n, o),
            _ => {}
        }
    }
}

impl Page {
    fn new(env: Rc<Env>, net: Net, url: Url, vw: f32, vh: f32, dpr: f32) -> Page {
        let now = Instant::now();
        let dark = env.dark.get();
        Page {
            #[cfg(feature = "v8")]
            v8: None,
            d: Dom::new(),
            st: Styler::new(Media { w: vw, h: vh, dpr, dark, print: false }),
            tree: Tree::default(),
            tree_v: 0,
            timings: vec![],
            relayout: true,
            moved: false,
            menu: None,
            repaint: true,
            media: HashMap::new(),
            room: Default::default(),
            sounds: Default::default(),
            gesture: false,
            dragging: false,
            base: url.clone(),
            url,
            env,
            net,
            top: true,
            referrer: String::new(),
            parser: None,
            parsing: false,
            ready: 0,
            started: now,
            epoch: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0),
            loaded: false,
            marks: vec![],
            protos: HashMap::new(),
            win: vec![],
            keep: vec![],
            event: Value::UNDEF,
            timers: vec![],
            level: 0,
            raf: vec![],
            idle: vec![],
            next: 1,
            last_frame: now,
            hooks: vec![],
            hook_dirty: false,
            observer: Value::UNDEF,
            tasks: VecDeque::new(),
            loads: HashMap::new(),
            by_id: HashMap::new(),
            reqs: HashMap::new(),
            sockets: HashMap::new(),
            pending: 0,
            scripts: HashMap::new(),
            blocked: None,
            deferred: VecDeque::new(),
            ordered: VecDeque::new(),
            current: 0,
            import_map: vec![],
            sheets: HashMap::new(),
            sheets_wait: HashSet::new(),
            images: HashMap::new(),
            img_urls: HashMap::new(),
            missing: RefCell::new(vec![]),
            faces: vec![],
            vw,
            vh,
            dpr,
            scroll: (0.0, 0.0),
            scrolled: vec![],
            resized: false,
            depth: 0,
            nav: None,
            hist: vec![],
            at: 0,
            frames: vec![],
            parent: None,
            frame_id: 0,
            custom: HashMap::new(),
            upgrading: vec![],
            tracked: HashMap::new(),
            waits: vec![],
            popup: None,
            icon: None,
            mouse: (-1.0, -1.0),
            down: 0,
            clicks: (now, 0, 0.0, 0.0),
            key_mods: 0,
            alive: HashSet::new(),
            title: String::new(),
            cursor: K::Auto,
            sel: None,
            closed: false,
            made: HashMap::new(),
            adopted: vec![],
            selectors: HashMap::new(),
            stream: None,
            indent: 0,
            counts: HashMap::new(),
            worker: false,
        }
    }
    pub fn now(&self) -> f64 {
        (self.started.elapsed().as_secs_f64() * 1e4).round() / 10.0
    }
    pub fn mark(&mut self, n: &'static str) {
        let t = self.now();
        self.marks.push((n, t));
    }
    fn start(&mut self, r: Response) {
        let mime = r.mime();
        let mut label = r.charset();
        let b = &r.body;
        if label.is_none() {
            let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_ascii_lowercase();
            if let Some(i) = head.find("charset=") {
                label = Some(
                    head[i + 8..]
                        .trim_start_matches(['"', '\'', ' '])
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                        .next()
                        .unwrap_or("")
                        .into(),
                );
            }
        }
        let esc = |s: String| s.replace('&', "&amp;").replace('<', "&lt;");
        let u = esc(r.url.clone()).replace('"', "&quot;");
        let src = if mime.contains("html")
            || mime.is_empty() && b.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'<')
        {
            net::to_text(b, label.as_deref())
        } else if mime.starts_with("image/") {
            format!("<!DOCTYPE html><title>{u}</title><body style='margin:0;background:#0e0e0e;height:100vh;display:flex'><img style='margin:auto;max-width:100%' src=\"{u}\">")
        } else if mime.starts_with("video/") || mime.starts_with("audio/") {
            let t = if mime.starts_with('v') { "video" } else { "audio" };
            format!("<!DOCTYPE html><title>{u}</title><body style='margin:0;background:#0e0e0e;height:100vh;display:flex'><{t} controls autoplay style='margin:auto;max-width:100%;max-height:100%' src=\"{u}\"></{t}>")
        } else if mime.contains("xml") {
            net::to_text(b, label.as_deref())
        } else {
            format!("<!DOCTYPE html><title>{u}</title><body><pre style='white-space:pre-wrap;word-break:break-word'>{}</pre>", esc(net::to_text(b, label.as_deref())))
        };
        drop(r);
        self.preload(&src);
        self.parser = Some(Box::new(Parser::new(src, self.env.scripts)));
    }
    /// Starts loading scripts and stylesheets before the parser gets there.
    fn preload(&mut self, s: &str) {
        let b = s.as_bytes();
        let mut i = 0;
        let mut seen = 0;
        if s.contains("<base") {
            return;
        }
        while let Some(k) = s[i..].find('<') {
            i += k + 1;
            if s[i..].starts_with("!--") {
                match s[i..].find("-->") {
                    Some(e) => {
                        i += e;
                        continue;
                    }
                    None => return,
                }
            }
            let (sc, ln) = (
                b.len() > i + 6 && b[i..i + 6].eq_ignore_ascii_case(b"script"),
                b.len() > i + 4 && b[i..i + 4].eq_ignore_ascii_case(b"link"),
            );
            if !sc && !ln {
                continue;
            }
            let Some(e) = s[i..].find('>') else { return };
            let t = &s[i..i + e];
            i += e;
            let lt = t.to_ascii_lowercase();
            let at = |n: &str| -> Option<String> {
                let k = lt.find(&format!(" {n}="))?;
                let v = &t[k + n.len() + 2..];
                let q = v.chars().next()?;
                Some(crate::html::decode(
                    if q == '"' || q == '\'' { v[1..].split(q).next()? } else { v.split([' ', '\n', '\t']).next()? },
                    true,
                ))
            };
            let u = if sc {
                if !self.env.scripts || lt.contains("nomodule") {
                    None
                } else {
                    at("src")
                }
            } else if at("rel")
                .is_some_and(|r| r.eq_ignore_ascii_case("stylesheet") || r.eq_ignore_ascii_case("modulepreload"))
                && at("media").is_none()
            {
                at("href")
            } else {
                None
            };
            if let Some(u) = u.and_then(|u| Url::parse(&u, Some(&self.base))) {
                if matches!(&u.scheme[..], "http" | "https") {
                    self.request(u.href(), Want::Preload);
                    seen += 1;
                    if seen > 40 {
                        return;
                    }
                }
            }
        }
    }
    /// True for script elements the parser still owns.
    fn in_parser(&self, i: Id) -> bool {
        self.parser.as_ref().is_some_and(|p| p.is_open(i))
    }
    pub fn pins(&self) -> Vec<Id> {
        let mut v: Vec<Id> = self.parser.as_ref().map_or(vec![], |p| p.held());
        v.extend([self.d.focus, self.current, self.down]);
        v.extend(&self.upgrading);
        v.extend(self.scripts.values().map(|s| s.id));
        v.extend(self.img_urls.iter().filter(|x| !x.1 .2).map(|x| *x.0));
        v.extend(self.sheets_wait.iter());
        v.extend(crate::player::alive(self));
        for r in &self.d.records {
            v.push(r.target);
            v.extend(&r.added);
            v.extend(&r.removed);
            v.extend([r.prev, r.next]);
        }
        for l in &self.d.log {
            match l {
                Log::In(i) | Log::Out(i) | Log::Attr(i, ..) | Log::Text(i) => v.push(*i),
            }
        }
        v
    }
    /// Forgets everything stored for a freed node.
    pub fn freed(&mut self, i: Id) {
        self.img_urls.remove(&i);
        self.media.retain(|_, k| *k != i);
        self.sheets.remove(&i);
        self.tracked.remove(&i);
    }
    pub fn knows(&self, id: u32) -> bool {
        self.by_id.contains_key(&id)
            || self.media.contains_key(&id)
            || self.sounds.knows(id)
            || self.reqs.contains_key(&id)
            || self.sockets.contains_key(&id)
    }

    /// Something else that the load event waits for, or no longer.
    pub fn hold(&mut self, on: bool) {
        self.pending = if on { self.pending + 1 } else { self.pending.saturating_sub(1) };
    }

    // ---- loading ----
    pub fn request(&mut self, url: String, w: Want) {
        if matches!(w, Want::Sheet(..) | Want::Import(..) | Want::Img(..) | Want::Css(_) | Want::Font(_)) {
            self.pending += 1;
        }
        if let Some(l) = self.loads.get_mut(&url) {
            match &l.done {
                None => {
                    if !matches!(w, Want::Preload) {
                        l.waiters.push(w);
                    }
                }
                Some(r) => {
                    let r = r.clone();
                    if matches!(w, Want::Preload) {
                        return;
                    }
                    self.loads.remove(&url);
                    self.tasks.push_back(Box::new(move |vm| arrived(vm, w, &r)));
                }
            }
            return;
        }
        if let Some(r) = net::local(&url) {
            let r = if url.starts_with("file:") && self.url.scheme.starts_with("http") {
                Err("pages from the web cannot read files".into())
            } else {
                r.map(Rc::new)
            };
            if matches!(w, Want::Preload) {
                return;
            }
            self.tasks.push_back(Box::new(move |vm| arrived(vm, w, &r)));
            return;
        }
        let id = next_id();
        let u = Url::parse(&url, None);
        let mut h = vec![(
            "Accept".to_string(),
            match w {
                Want::Sheet(..) | Want::Import(..) => "text/css,*/*;q=0.1",
                Want::Img(..) | Want::Css(_) => "image/webp,image/svg+xml,image/*,*/*;q=0.8",
                _ => "*/*",
            }
            .to_string(),
        )];
        if self.url.scheme.starts_with("http") {
            h.push(("Referer".into(), referer(&self.url, &u)));
        }
        self.net.send(
            id,
            Request { method: "GET".into(), url: url.clone(), headers: h, cookies: true, ..Default::default() },
        );
        self.by_id.insert(id, url.clone());
        self.loads.insert(
            url,
            Load {
                id,
                start: self.now(),
                waiters: if matches!(w, Want::Preload) { vec![] } else { vec![w] },
                done: None,
            },
        );
    }
    /// Loads for a script; `f` receives the answer.
    pub fn send(&mut self, r: Request, f: Value) -> u32 {
        let id = next_id();
        self.net.send(id, r);
        self.reqs.insert(id, Want::Js(f));
        id
    }
    pub fn socket(&mut self, u: &Url, protocols: &str, f: Value) -> u32 {
        let id = next_id();
        let tx = self.net.websocket(id, u, protocols, &self.url.origin());
        self.sockets.insert(id, (tx, f));
        id
    }
    /// Visits the script values that loads hold on to.
    pub fn wants(&self, f: &mut dyn FnMut(Value)) {
        for w in self.reqs.values().chain(self.loads.values().flat_map(|l| &l.waiters)) {
            if let Want::Js(v) = w {
                f(*v);
            }
        }
    }
    /// Styles from scripted animations, which beat every other rule.
    pub fn overlay(&mut self, i: Id, s: &str) {
        if s.is_empty() {
            self.st.over.remove(&i);
        } else {
            self.st.over.insert(i, crate::css::decls(s));
        }
        self.d.style_version += 1;
        self.repaint = true;
    }
    /// Starts a worker thread; `f` receives its messages. The two sides talk
    /// like the ends of a socket.
    pub fn worker(&mut self, url: String, name: String, module: bool, f: Value) -> u32 {
        let id = next_id();
        let (net, up) = (self.net.clone(), self.net.port());
        let (tx, rx) = mpsc::channel();
        let base = self.url.clone();
        self.sockets.insert(id, (tx, f));
        let _ = std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || work(net, up, rx, base, url, name, module, id));
        id
    }
    /// Blocks until a module's source is there, using a preload if possible.
    pub fn fetch_now(&mut self, url: &str) -> Result<Rc<Response>, String> {
        if let Some(l) = self.loads.get(url) {
            if let Some(r) = &l.done {
                let r = r.clone();
                self.loads.remove(url);
                return r;
            }
            if l.waiters.is_empty() {
                let id = l.id;
                self.net.cancel(id);
                self.by_id.remove(&id);
                self.loads.remove(url);
            }
        }
        self.net
            .fetch(&Request { method: "GET".into(), url: url.into(), cookies: true, ..Default::default() })
            .map(Rc::new)
    }
    fn keep_module(&mut self, vm: &mut Vm, m: Obj) {
        if m.class == js::object::Class::Promise {
            crate::v8run::pump(vm);
            let q = m.promise();
            if q.state == 2 && !q.handled {
                q.handled = true;
                let v = q.value;
                vm.unhandled.retain(|u| *u != m);
                bind::report(vm, v);
            }
        }
    }

    // ---- stylesheets ----
    fn set_sheet(&mut self, i: Id, text: &str, url: String) {
        let mut v = css::sheet(text);
        absolutize(&mut v, &url);
        self.sheets.insert(i, CssSrc { rules: Rc::new(v), url, imports: 0 });
        self.imports(i);
        if self.sheets[&i].imports > 0 {
            self.sheets_wait.insert(i);
        }
    }
    fn imports(&mut self, i: Id) {
        let mut o = vec![];
        if let Some(s) = self.sheets.get_mut(&i) {
            find_imports(&s.rules, &mut o);
            o.sort();
            o.dedup();
            o.truncate(64);
            s.imports = o.len();
        }
        for u in o {
            self.request(u.clone(), Want::Import(i, u));
        }
    }
    fn style_el(&mut self, i: Id) {
        if self.d.connected(i)
            && self.d.attr(i, "type").is_none_or(|t| t.is_empty() || t.eq_ignore_ascii_case("text/css"))
        {
            let t: String = self.d.text_of(i);
            let b = self.base.href();
            self.set_sheet(i, &t, b);
        } else {
            self.sheets.remove(&i);
        }
    }
    fn link_el(&mut self, vm: &mut Vm, i: Id, media_only: bool) {
        let rel = self.d.attr(i, "rel").unwrap_or("").to_ascii_lowercase();
        let is = |r: &str| rel.split_ascii_whitespace().any(|x| x == r);
        if !self.d.connected(i) {
            self.sheets.remove(&i);
            self.sheets_wait.remove(&i);
            return;
        }
        let Some(u) = self.d.attr(i, "href").filter(|h| !h.is_empty()).and_then(|h| Url::parse(h, Some(&self.base)))
        else {
            return;
        };
        let u = u.href();
        if is("stylesheet") && !is("alternate") {
            if self.d.attr(i, "disabled").is_some() {
                self.sheets.remove(&i);
                return;
            }
            if self.sheets.get(&i).is_some_and(|s| s.url == u) || media_only && self.sheets.contains_key(&i) {
                return;
            }
            let m = css::tokens(self.d.attr(i, "media").unwrap_or(""));
            let block = css::media(&m, &self.st.media);
            if block {
                self.sheets_wait.insert(i);
            }
            self.request(u.clone(), Want::Sheet(i, u, block));
        } else if is("preload") || is("prefetch") || is("modulepreload") {
            let a = self.d.attr(i, "as").unwrap_or("").to_string();
            if is("modulepreload") || matches!(&a[..], "script" | "style") {
                self.request(u, Want::Preload);
            }
            self.tasks.push_back(Box::new(move |vm| {
                bind::fire(vm, Tgt::Node(i), "load", 0);
            }));
        }
        let _ = vm;
    }
    /// Lines the style engine's sheets up with document order.
    pub fn order_sheets(&mut self) {
        self.st.sheets.truncate(1);
        let mut v = vec![];
        self.collect_sheets(DOC, 0, &mut v);
        for (i, scope) in v {
            let s = &self.sheets[&i];
            let media = css::tokens(self.d.attr(i, "media").unwrap_or("")).into();
            self.st.sheets.push(Sheet {
                rules: s.rules.clone(),
                media,
                scope,
                disabled: self.d.attr(i, "-disabled").is_some(),
                origin: 1,
            });
        }
        for (h, r) in bind::adopted(self) {
            self.st.sheets.push(Sheet { rules: r, media: Rc::from([]), scope: h, disabled: false, origin: 1 });
        }
        self.st.touch();
        self.relayout = true;
    }
    fn collect_sheets(&self, root: Id, scope: Id, v: &mut Vec<(Id, Id)>) {
        for k in self.d.descend(root) {
            if self.sheets.contains_key(&k) {
                v.push((k, scope));
            }
            if let Some(x) = self.d.ex(k) {
                if x.shadow != 0 {
                    self.collect_sheets(x.shadow, k, v);
                }
            }
        }
    }
    fn meta_el(&mut self, i: Id) {
        if self.d.attr(i, "http-equiv").is_some_and(|h| h.eq_ignore_ascii_case("refresh")) {
            let c = self.d.attr(i, "content").unwrap_or("").to_string();
            let (t, u) = c.split_once([';', ',']).unwrap_or((&c, ""));
            let t: f64 = t.trim().parse().unwrap_or(-1.0);
            let u = u.trim();
            let u = if u.to_ascii_lowercase().starts_with("url") {
                u[3..].trim_start().trim_start_matches('=').trim().trim_matches(['"', '\''])
            } else {
                u
            };
            if !(0.0..=30.0).contains(&t) || u.is_empty() {
                return;
            }
            if let Some(u) = Url::parse(u, Some(&self.base)) {
                if t <= 1.0 {
                    self.tasks.push_back(Box::new(move |_| pg().navigate(u.href(), true)));
                } else {
                    let at = Instant::now() + Duration::from_secs_f64(t);
                    self.tasks.push_back(Box::new(move |vm| {
                        let f = vm.str(&format!("location.replace({:?})", u.href()));
                        let p = pg();
                        let id = p.next;
                        p.next += 1;
                        p.timers.push(Timer { id, at, every: None, f, args: vec![], level: 1 });
                    }));
                }
            }
        }
    }

    // ---- images and frames ----
    /// The URL an img element should show, from picture, srcset or src.
    pub fn pick(&self, i: Id) -> Option<String> {
        let w = self.vw;
        let set = |s: &str, sizes: Option<&str>| -> Option<String> {
            let mut c: Vec<(String, f32)> = vec![];
            let mut wide = false;
            let mut r = s.trim();
            while !r.is_empty() {
                let e = r.find(char::is_whitespace).unwrap_or(r.len());
                let mut u = r[..e].to_string();
                r = r[e..].trim_start();
                let mut d = "";
                if u.ends_with(',') {
                    u.pop();
                } else {
                    let e = r.find(',').unwrap_or(r.len());
                    d = r[..e].trim();
                    r = r.get(e + 1..).unwrap_or("").trim_start();
                }
                let x = if let Some(v) = d.strip_suffix('w') {
                    wide = true;
                    v.parse().unwrap_or(1.0)
                } else if let Some(v) = d.strip_suffix('x') {
                    v.parse().unwrap_or(1.0)
                } else {
                    1.0
                };
                if !u.is_empty() {
                    c.push((u, x));
                }
            }
            let need = if wide {
                let cx = css::Ctx { em: 16.0, rem: 16.0, vw: self.vw, vh: self.vh, lh: 16.0 };
                let t = css::tokens(sizes.unwrap_or("100vw"));
                let mut px = w;
                for p in css::commas(&t) {
                    let Some((l, m)) = p.split_last() else { continue };
                    if m.is_empty() || css::media(m, &self.st.media) {
                        if let Some(v) = cx.len(l) {
                            px = v.or0(w);
                        }
                        break;
                    }
                }
                px * self.dpr
            } else {
                self.dpr
            };
            c.sort_by(|a, b| a.1.total_cmp(&b.1));
            c.iter().find(|x| x.1 >= need).or(c.last()).map(|x| x.0.clone())
        };
        let p = self.d.n(i).parent;
        if p != 0 && self.d.tag(p) == "picture" {
            for k in self.d.kid_elems(p) {
                if k == i {
                    break;
                }
                if self.d.tag(k) != "source" {
                    continue;
                }
                if self.d.attr(k, "media").is_some_and(|m| !css::media(&css::tokens(m), &self.st.media))
                    || self.d.attr(k, "type").is_some_and(|t| {
                        !matches!(t, "image/webp" | "image/png" | "image/jpeg" | "image/gif" | "image/svg+xml" | "")
                    })
                {
                    continue;
                }
                if let Some(u) = self.d.attr(k, "srcset").and_then(|s| set(s, self.d.attr(k, "sizes"))) {
                    return Some(u);
                }
            }
        }
        self.d
            .attr(i, "srcset")
            .and_then(|s| set(s, self.d.attr(i, "sizes")))
            .or_else(|| self.d.attr(i, "src").map(String::from))
            .filter(|s| !s.is_empty())
    }
    pub fn img_el(&mut self, i: Id) {
        match self.pick(i) {
            Some(u) => self.img_url(i, &u, self.d.attr(i, "loading") == Some("lazy")),
            None => {
                self.img_urls.remove(&i);
                if self.d.ex(i).is_some_and(|x| x.image.is_some()) {
                    self.d.extra(i).image = None;
                    self.relayout = true;
                }
            }
        }
    }
    fn img_url(&mut self, i: Id, u: &str, _lazy: bool) {
        if !self.env.images {
            return;
        }
        let Some(u) = Url::parse(u, Some(&self.base)) else {
            self.tasks.push_back(Box::new(move |vm| {
                bind::fire(vm, Tgt::Node(i), "error", 0);
            }));
            return;
        };
        let u = u.href();
        let g = next_id();
        self.img_urls.insert(i, (u.clone(), g, false));
        if self.d.ex(i).is_some_and(|x| x.image.is_some()) {
            self.d.extra(i).image = None;
        }
        // A known image shows at once; events still arrive as a task.
        if let Some(Some(im)) = self.images.get(&u) {
            self.d.extra(i).image = Some(im.clone());
            self.relayout = true;
            self.pending += 1;
            let r = Err(String::new());
            self.tasks.push_back(Box::new(move |vm| arrived(vm, Want::Img(i, g), &r)));
            return;
        }
        self.request(u, Want::Img(i, g));
    }
    /// (current URL, finished loading)
    pub fn img_state(&self, i: Id) -> (String, bool) {
        self.img_urls.get(&i).map_or((String::new(), true), |x| (x.0.clone(), x.2))
    }
    fn frame_el(&mut self, i: Id) {
        let mut depth = 0;
        let mut q = self.parent;
        while let Some(p) = q {
            depth += 1;
            q = unsafe { (*p).parent };
        }
        if depth > 3 {
            return;
        }
        let doc = self.d.attr(i, "srcdoc").map(String::from);
        let src = self
            .d
            .attr(i, "src")
            .filter(|s| !s.is_empty())
            .and_then(|s| Url::parse(s, Some(&self.base)))
            .filter(|u| u.scheme != "javascript")
            .map_or("about:blank".into(), |u| u.href());
        self.frames.retain(|f| f.0 != i);
        let me: *mut Page = self;
        let env = self.env.clone();
        self.pending += 1;
        self.tasks.push_back(Box::new(move |vm| {
            let p = pg();
            p.pending -= 1;
            if p.d.elem(i).is_none() || !p.d.connected(i) {
                return;
            }
            let (w, h) = p.layout().frame_size(i);
            let mut t = Tab::new(env, w, h, p.dpr);
            t.page.net = p.net.clone();
            t.page.top = false;
            t.page.room = p.room.clone();
            t.page.gesture = p.gesture;
            t.page.parent = Some(me);
            t.page.frame_id = i;
            let ok = if let Some(h) = doc { t.go(Nav::Html(h)).is_ok() } else { t.open(&src).is_ok() };
            p.frames.retain(|f| f.0 != i);
            p.frames.push((i, t));
            if !ok {
                bind::fire(vm, Tgt::Node(i), "error", 0);
            }
            // The frame's load event follows once its page has loaded.
            p.waits.push(i);
        }));
    }
    fn frame_size(&self, i: Id) -> (f32, f32) {
        match self.tree.of.get(&i) {
            Some(b) => {
                let x = &self.tree.b[*b as usize];
                let s = &x.style;
                ((x.w - s.border(1) - s.border(3)).max(0.0), (x.h - s.border(0) - s.border(2)).max(0.0))
            }
            None => (300.0, 150.0),
        }
    }

    /// Asks for the picture shown on the page's tab.
    fn site_icon(&mut self) {
        if !self.top || self.env.headless || !self.env.images {
            return;
        }
        let mut best: Option<String> = None;
        for i in self.d.descend(DOC) {
            if self.d.tag(i) == "link"
                && self
                    .d
                    .attr(i, "rel")
                    .is_some_and(|r| r.split_ascii_whitespace().any(|w| w.eq_ignore_ascii_case("icon")))
            {
                best = self.d.attr(i, "href").map(String::from).or(best);
            }
        }
        let own = best.is_some();
        let u = best.unwrap_or_else(|| "/favicon.ico".into());
        if let Some(u) = Url::parse(&u, Some(&self.base)) {
            if own || u.scheme.starts_with("http") {
                self.request(u.href(), Want::Icon);
            }
        }
    }
    /// Every place in the visible text where `q` occurs, ignoring case.
    pub fn find(&mut self, q: &str) -> Vec<(Id, usize, usize)> {
        self.layout();
        let q: Vec<char> = q.chars().flat_map(char::to_lowercase).collect();
        let mut o = vec![];
        if q.is_empty() {
            return o;
        }
        for i in self.d.descend(DOC) {
            let Data::Text(t) = &self.d.n(i).data else { continue };
            if !self.tree.of.contains_key(&i) {
                continue;
            }
            let c: Vec<(usize, char)> =
                t.as_str().char_indices().flat_map(|(k, c)| c.to_lowercase().map(move |c| (k, c))).collect();
            let mut k = 0;
            while k + q.len() <= c.len() {
                if (0..q.len()).all(|j| c[k + j].1 == q[j]) {
                    let end = c.get(k + q.len()).map_or(t.as_str().len(), |c| c.0);
                    o.push((i, c[k].0, end));
                    k += q.len();
                    if o.len() >= 5000 {
                        return o;
                    }
                } else {
                    k += 1;
                }
            }
        }
        o
    }
    /// Where the selected page text is, in viewport coordinates.
    pub fn sel_rects(&self) -> Vec<Rect> {
        let Some((a, b)) = self.sel.filter(|s| s.0 != s.1) else { return vec![] };
        let len = |n: Id| if let Data::Text(t) = &self.d.n(n).data { t.as_str().len() } else { 0 };
        if a.0 == b.0 {
            return crate::node::text_rects(self, a.0, a.1.min(b.1), a.1.max(b.1));
        }
        let first = self.d.descend(DOC).find(|k| *k == a.0 || *k == b.0);
        let (a, b) = if first == Some(b.0) { (b, a) } else { (a, b) };
        let (mut o, mut k) = (vec![], a.0);
        while k != 0 {
            if self.tree.of.contains_key(&k) && matches!(self.d.n(k).data, Data::Text(_)) {
                let (s, e) = (if k == a.0 { a.1 } else { 0 }, if k == b.0 { b.1 } else { len(k) });
                o.extend(crate::node::text_rects(self, k, s, e));
            }
            if k == b.0 {
                break;
            }
            k = self.d.next_in(DOC, k);
        }
        o
    }
    /// The address of the link and of the picture around an element.
    pub fn about(&self, mut n: Id) -> (Option<String>, Option<String>) {
        let mut o = (None, None);
        while n != 0 && n != DOC {
            let k = match self.d.tag(n) {
                "a" | "area" => "href",
                "img" => "src",
                _ => "",
            };
            if let Some(u) = self.d.attr(n, k).filter(|_| !k.is_empty()).and_then(|u| Url::parse(u, Some(&self.base))) {
                if k == "href" {
                    o.0.get_or_insert(u.href());
                } else {
                    o.1.get_or_insert(u.href());
                }
            }
            n = self.d.n(n).parent;
        }
        o
    }

    // ---- navigation ----
    pub fn navigate(&mut self, url: String, replace: bool) {
        let Some(u) = Url::parse(&url, Some(&self.base)) else { return };
        if u.scheme == "javascript" {
            let s = String::from_utf8_lossy(&net::unescape(&u.path)).into_owned();
            self.tasks.push_back(Box::new(move |vm| bind::run_source(vm, &s, "javascript:")));
            return;
        }
        if !matches!(&u.scheme[..], "http" | "https" | "file" | "data" | "about" | "blob")
            && !(u.scheme == "pebble" && self.url.scheme == "pebble")
            || u.scheme == "file" && self.url.scheme.starts_with("http")
        {
            (self.env.log)("warn", &format!("Not allowed to navigate to {}", u.href()));
            return;
        }
        if u.frag.is_some() && u.no_frag() == self.url.no_frag() {
            self.tasks.push_back(Box::new(move |vm| pg().fragment(vm, u, replace)));
            return;
        }
        self.nav = Some(Nav::Go {
            url: u.href(),
            method: "GET".into(),
            body: vec![],
            ctype: String::new(),
            replace: replace || !self.loaded,
        });
    }
    fn fragment(&mut self, vm: &mut Vm, u: Url, replace: bool) {
        let old = self.url.clone();
        if u != old {
            self.push(u.href(), None, replace);
            self.url = u;
        }
        self.anchor();
        if self.url != old {
            bind::popstate(vm, &old);
        }
    }
    /// Records a same-document history entry.
    pub fn push(&mut self, url: String, state: Option<String>, replace: bool) {
        let doc = self.hist.get(self.at).map_or(0, |e| e.doc);
        let e = Entry { url, state, doc, ..Default::default() };
        if let Some(c) = self.hist.get_mut(self.at) {
            c.scroll = self.scroll;
            c.title = self.title.clone();
        }
        if self.hist.is_empty() {
            self.hist.push(e);
            self.at = 0;
        } else if replace {
            let a = self.at;
            self.hist[a] = e;
        } else {
            self.hist.truncate(self.at + 1);
            self.hist.push(e);
            self.at += 1;
        }
    }
    /// Scrolls to the element the URL's fragment names.
    fn anchor(&mut self) {
        let Some(f) = self.url.frag.clone().filter(|f| !f.is_empty()) else { return };
        let f = String::from_utf8_lossy(&net::unescape(&f)).into_owned();
        let i = self.d.by_id(&f);
        self.d.target = Some(f.clone());
        self.d.style_version += 1;
        self.d.version += 1;
        if i != 0 {
            self.layout();
            let r = self.rect(i);
            self.scroll_to(self.scroll.0, self.scroll.1 + r.y);
        } else if f.eq_ignore_ascii_case("top") {
            self.scroll_to(0.0, 0.0);
        }
    }

    // ---- layout ----
    pub fn styles(&mut self) -> bool {
        self.st.now = self.now() / 1000.0;
        let u = self.st.update(&mut self.d);
        if u {
            self.relayout = true;
        }
        u
    }
    /// Brings style and layout up to date.
    pub fn layout(&mut self) -> &mut Page {
        self.styles();
        if self.relayout || self.tree_v != self.d.version {
            self.relayout = false;
            self.tree_v = self.d.version;
            self.repaint = true;
            self.hook_dirty = true;
            self.tree = layout::run(&self.d, &self.st, self.vw, self.vh);
            self.fonts();
            for k in 0..self.frames.len() {
                let i = self.frames[k].0;
                let (w, h) = self.frame_size(i);
                let t = &mut self.frames[k].1;
                if (t.page.vw, t.page.vh) != (w, h) {
                    t.page.resize(w, h);
                }
            }
            let (x, y) = self.scroll;
            self.clamp(x, y);
        }
        self
    }
    /// Requests the web fonts that layout asked for.
    fn fonts(&mut self) {
        if self.st.faces.is_empty() {
            return;
        }
        let used = text::wanted();
        let mut chars: Option<HashSet<u32>> = None;
        let mut go = vec![];
        for (n, f) in self.st.faces.iter().enumerate() {
            let key = Rc::as_ptr(f) as usize;
            if self.faces.iter().any(|x| x.0 == key) || !used.contains(&face_family(f)) {
                continue;
            }
            let r = face_range(f);
            if !r.is_empty() {
                let c = chars.get_or_insert_with(|| {
                    let mut h = HashSet::new();
                    for n in &self.d.nodes {
                        if let Data::Text(t) = &n.data {
                            h.extend(t.chars().map(|c| c as u32));
                        }
                    }
                    h
                });
                if !c.iter().any(|c| r.iter().any(|r| r.0 <= *c && *c <= r.1)) {
                    continue;
                }
            }
            self.faces.push((key, true));
            let Some(src) = face_desc(f, "src") else { continue };
            for p in css::commas(src) {
                let Some(Tk::Url(u)) = p.first() else { continue };
                let fmt = p.get(1).and_then(|k| k.func()).map_or(String::new(), |f| css::css_text(f.1));
                if fmt.contains("embedded") || fmt.contains("svg") || u.contains(".eot") {
                    continue;
                }
                if let Some(u) = Url::parse(u, Some(&self.base)) {
                    go.push((u.href(), n));
                }
                break;
            }
        }
        for (u, n) in go {
            self.request(u, Want::Font(n));
        }
    }
    pub fn resize(&mut self, w: f32, h: f32) {
        if (self.vw, self.vh) == (w, h) {
            return;
        }
        self.vw = w;
        self.vh = h;
        let m = Media { w, h, ..self.st.media };
        self.st.set_media(m);
        self.relayout = true;
        self.repaint = true;
        self.resized = true;
    }
    fn view(&self) -> (f32, f32) {
        (self.vw, self.vh)
    }
    /// Border box of an element relative to the viewport.
    pub fn rect(&self, i: Id) -> Rect {
        match self.tree.of.get(&i) {
            Some(b) => {
                let x = &self.tree.b[*b as usize];
                crate::paint::to_client(
                    &self.d,
                    &self.tree,
                    *b,
                    Rect::new(0.0, 0.0, x.w, x.h),
                    self.scroll,
                    self.view(),
                )
            }
            None => Rect::new(0.0, 0.0, 0.0, 0.0),
        }
    }
    fn clamp(&mut self, x: f32, y: f32) -> bool {
        let n = (x.min(self.tree.w - self.vw).max(0.0).round(), y.min(self.tree.h - self.vh).max(0.0).round());
        if n != self.scroll {
            self.scroll = n;
            self.moved = true;
            true
        } else {
            false
        }
    }
    pub fn scroll_to(&mut self, x: f32, y: f32) {
        self.layout();
        if self.clamp(x, y) && !self.scrolled.contains(&DOC) {
            self.scrolled.push(DOC);
        }
    }
    /// Scrollable range of an element: (max x, max y).
    pub fn scroll_max(&self, i: Id) -> (f32, f32) {
        match self.tree.of.get(&i) {
            Some(b) => {
                let x = &self.tree.b[*b as usize];
                let s = &x.style;
                (
                    (x.sw - (x.w - s.border(1) - s.border(3))).max(0.0),
                    (x.sh - (x.h - s.border(0) - s.border(2))).max(0.0),
                )
            }
            None => (0.0, 0.0),
        }
    }
    pub fn scroll_el(&mut self, i: Id, x: f32, y: f32) -> bool {
        self.layout();
        let m = self.scroll_max(i);
        let n = (x.min(m.0).max(0.0), y.min(m.1).max(0.0));
        if self.d.elem(i).is_none() || self.d.ex(i).map_or((0.0, 0.0), |e| e.scroll) == n {
            return false;
        }
        self.d.extra(i).scroll = n;
        self.repaint = true;
        if !self.scrolled.contains(&i) {
            self.scrolled.push(i);
        }
        true
    }
    pub fn is_root(&self, i: Id) -> bool {
        i == self.d.html() || i == self.d.body() && self.d.quirks
    }
    /// Time until something is due, unless only the network can wake the page.
    pub fn until(&self) -> Option<Duration> {
        if !self.tasks.is_empty() || self.parser.is_some() && self.blocked.is_none() || self.nav.is_some() {
            return Some(Duration::ZERO);
        }
        let now = Instant::now();
        let mut t = self.timers.iter().map(|t| t.at.saturating_duration_since(now)).min();
        if self.frame_due() {
            let f = (self.last_frame + Duration::from_millis(16)).saturating_duration_since(now);
            t = Some(t.map_or(f, |x| x.min(f)));
        }
        if !self.idle.is_empty() {
            t = Some(t.unwrap_or(Duration::ZERO).min(Duration::from_millis(1)));
        }
        for f in &self.frames {
            if let Some(x) = f.1.page.until() {
                t = Some(t.map_or(x, |t| t.min(x)));
            }
        }
        t
    }
    /// Whether showing the page would flash its text without its styles.
    fn waiting(&self) -> bool {
        !self.env.headless && !self.sheets_wait.is_empty() && self.started.elapsed() < Duration::from_secs(3)
    }
    /// Brings layout up to date and tells whether the picture has changed.
    pub fn stale(&mut self) -> bool {
        if self.waiting() {
            return false;
        }
        self.layout();
        let mut r = self.repaint || self.moved;
        for f in &mut self.frames {
            r |= f.1.enter(|_| pg().stale());
        }
        r
    }
    /// Whether scrolling is all that happened to the picture.
    pub fn only_moved(&mut self) -> bool {
        self.moved && !self.repaint && !self.pinned() && !self.frames.iter_mut().any(|f| f.1.enter(|_| pg().stale()))
    }
    /// The address of the link under the pointer.
    pub fn hover_link(&self) -> String {
        self.about(self.d.hover).0.unwrap_or_default()
    }
    /// Whether something stays in place while the page scrolls.
    pub fn pinned(&self) -> bool {
        self.tree.b.iter().any(|b| {
            matches!(b.style.k(P::Position), K::Fixed | K::Sticky)
                || b.style.k(P::BackgroundAttachment) == K::Fixed && b.style.some(P::BackgroundImage).is_some()
        })
    }
    /// A window that paints slowly gets animation frames less often.
    pub fn painted(&mut self, spent: Duration) {
        if self.st.animating {
            let wait = spent.min(Duration::from_secs(1)).saturating_sub(Duration::from_millis(16)) * 2;
            self.last_frame = self.last_frame.max(Instant::now() + wait);
        }
    }
    fn frame_due(&self) -> bool {
        !self.raf.is_empty()
            || !self.scrolled.is_empty()
            || self.resized
            || self.st.animating
            || !self.st.events.is_empty()
            || !self.hooks.is_empty() && (self.hook_dirty || self.tree_v != self.d.version)
    }

    // ---- painting ----
    /// Paints the part of the document that starts at `scroll`.
    pub fn paint(&mut self, sf: Surf, scale: f32, scroll: (f32, f32), caret: bool) -> Surf {
        if self.waiting() {
            return sf;
        }
        self.layout();
        for k in 0..self.frames.len() {
            let i = self.frames[k].0;
            let (w, h) = ((self.frames[k].1.page.vw * scale).ceil(), (self.frames[k].1.page.vh * scale).ceil());
            if w < 1.0 || h < 1.0 || self.d.elem(i).is_none() {
                continue;
            }
            let mut s = Surf::new(0, 0, w as i32, h as i32);
            s.px.fill(!0);
            let sc = self.frames[k].1.page.scroll;
            let s = self.frames[k].1.enter(|_| pg().paint(s, scale, sc, caret));
            let bm = crate::raster::Bitmap { w: s.w as u32, h: s.h as u32, px: s.px };
            self.d.extra(i).image = Some(Rc::new(Image::Raster {
                w: (w / scale).round() as u32,
                h: (h / scale).round() as u32,
                data: Rc::from([]),
                px: RefCell::new(Some(Rc::new(bm))),
            }));
        }
        let imgs = |u: &str| -> Option<Rc<Image>> {
            let u = Url::parse(u, Some(&self.base))?.href();
            match self.images.get(&u) {
                Some(i) => i.clone(),
                None => {
                    self.missing.borrow_mut().push(u);
                    None
                }
            }
        };
        let mut pt =
            Painter { d: &self.d, st: &self.st, t: &self.tree, sf, scale, scroll, hit: None, caret, images: &imgs };
        pt.run();
        let sf = pt.sf;
        self.repaint = false;
        self.moved = false;
        let mut m = std::mem::take(&mut *self.missing.borrow_mut());
        m.sort();
        m.dedup();
        if self.env.images {
            for u in m {
                self.images.insert(u.clone(), None);
                self.request(u.clone(), Want::Css(u));
            }
        }
        sf
    }
    /// Frees decoded pictures and glyph caches; they are rebuilt when needed.
    pub fn trim(&mut self) {
        for i in self.images.values().flatten() {
            i.unload();
        }
        for n in &self.d.nodes {
            if let Data::Element(e) = &n.data {
                if let Some(i) = e.extra.as_ref().and_then(|x| x.image.as_ref()) {
                    if e.tag.s() != "iframe" {
                        i.unload();
                    }
                }
            }
        }
        crate::paint::trim();
        text::trim();
    }
    pub fn hit(&mut self, x: f32, y: f32) -> Hit {
        self.layout();
        let none = |_: &str| -> Option<Rc<Image>> { None };
        let mut pt = Painter {
            d: &self.d,
            st: &self.st,
            t: &self.tree,
            sf: Surf::new(0, 0, 0, 0),
            scale: 1.0,
            scroll: self.scroll,
            hit: Some(Hit { x, y, node: 0, text: None, local: (0.0, 0.0) }),
            caret: false,
            images: &none,
        };
        pt.run();
        pt.hit.unwrap()
    }
}

/// User input. Coordinates are CSS pixels relative to the viewport.
#[derive(Clone, Debug)]
pub enum Input {
    Move(f32, f32),
    Down(f32, f32, u8),
    Up(f32, f32, u8),
    Wheel(f32, f32, f32, f32),
    Key { key: String, code: String, down: bool },
    Text(String),
    Mods(u8),
    Leave,
    Pick(Id, usize),
    Paste(String),
}
pub const SHIFT: u8 = 1;
pub const CTRL: u8 = 2;
pub const ALT: u8 = 4;
pub const META: u8 = 8;

impl Tab {
    pub fn input(&mut self, i: Input) {
        // Events over a frame go to the page inside.
        let at = match &i {
            Input::Move(x, y) | Input::Down(x, y, _) | Input::Up(x, y, _) | Input::Wheel(x, y, ..) => Some((*x, *y)),
            _ => None,
        };
        if let Some((x, y)) = at {
            let n = self.enter(|_| pg().hit(x, y).node);
            if self.page.d.tag(n) == "iframe" {
                let r = self.page.rect(n);
                let b = self.page.tree.of.get(&n).map_or((0.0, 0.0), |b| {
                    let s = &self.page.tree.b[*b as usize].style;
                    (s.border(3), s.border(0))
                });
                let (dx, dy) = (x - r.x - b.0, y - r.y - b.1);
                if let Some(f) = self.page.frames.iter_mut().find(|f| f.0 == n) {
                    if matches!(i, Input::Down(..)) {
                        self.page.d.focus = n;
                    }
                    f.1.page.key_mods = self.page.key_mods;
                    f.1.input(match i {
                        Input::Move(..) => Input::Move(dx, dy),
                        Input::Down(_, _, b) => Input::Down(dx, dy, b),
                        Input::Up(_, _, b) => Input::Up(dx, dy, b),
                        Input::Wheel(_, _, a, b) => Input::Wheel(dx, dy, a, b),
                        i => i,
                    });
                    self.page.repaint = true;
                    return;
                }
            }
        } else if self.page.d.tag(self.page.d.focus) == "iframe" {
            let n = self.page.d.focus;
            if let Some(f) = self.page.frames.iter_mut().find(|f| f.0 == n) {
                f.1.input(i);
                self.page.repaint = true;
                return;
            }
        }
        self.enter(|vm| {
            input(vm, i);
            after_dom(vm);
        });
    }
}
fn input(vm: &mut Vm, i: Input) {
    let p = pg();
    if matches!(i, Input::Down(..) | Input::Key { .. } | Input::Text(_)) && !p.gesture {
        p.gesture = true;
        // Sound that was asked for before starts now.
        if p.protos.contains_key("#8") {
            let _ = bind::lib(vm, 8, "audioGesture", &[]);
        }
    }
    match i {
        Input::Mods(m) => p.key_mods = m,
        Input::Leave => {
            set_hover(vm, 0);
        }
        Input::Move(x, y) => {
            p.mouse = (x, y);
            let h = p.hit(x, y);
            set_hover(vm, h.node);
            let b = (p.down != 0) as i32;
            let t = p.elem_at(h.node);
            if let (true, Some(b), Some(s)) = (p.down != 0, h.text, p.sel.as_mut()) {
                s.1 = b;
                p.repaint = true;
            }
            if p.down != 0 && p.d.is_html(p.down, "input") && p.d.attr(p.down, "type") == Some("range") {
                slide(vm, p.down, x);
            }
            if p.dragging {
                crate::player::press(vm, p.down, x, y, true);
            }
            if crate::player::is(p, t) {
                p.repaint = true;
            }
            bind::mouse(vm, t, "pointermove", x, y, -1, b, 0);
            bind::mouse(vm, t, "mousemove", x, y, 0, b, 0);
        }
        Input::Down(x, y, b) => {
            p.mouse = (x, y);
            let h = p.hit(x, y);
            let t = p.elem_at(h.node);
            set_hover(vm, h.node);
            p.down = t;
            p.d.active = t;
            p.d.style_version += 1;
            let c = &mut p.clicks;
            if c.0.elapsed() < Duration::from_millis(500) && (c.2 - x).abs() + (c.3 - y).abs() < 6.0 {
                c.1 += 1;
            } else {
                c.1 = 1;
            }
            c.0 = Instant::now();
            c.2 = x;
            c.3 = y;
            let n = c.1 as i32;
            let bits = [1, 4, 2][b.min(2) as usize];
            bind::mouse(vm, t, "pointerdown", x, y, b as i32, bits, 0);
            let ok = bind::mouse(vm, t, "mousedown", x, y, b as i32, bits, n);
            if !ok || b != 0 {
                return;
            }
            if crate::player::is(p, t) {
                p.dragging = crate::player::press(vm, t, x, y, false);
            }
            p.sel = h.text.map(|c| (c, c));
            let mut f = t;
            while f != 0 && !p.focusable(f) {
                f = p.d.n(f).parent;
                if f == DOC {
                    f = 0;
                }
            }
            focus(vm, f, false);
            if f != 0 {
                let ty = p.d.attr(f, "type").unwrap_or("text").to_ascii_lowercase();
                match p.d.tag(f) {
                    "input" if ty == "range" => slide(vm, f, x),
                    "input" | "textarea" => {
                        let o = p.caret_at(f, x, y);
                        p.d.extra(f).caret = if n >= 3 { (0, p.d.value(f).len()) } else { (o, o) };
                    }
                    "select" if !p.d.disabled(f) => {
                        let r = p.rect(f);
                        let o = p.d.options(f);
                        let s = p.d.selected(f);
                        p.popup = Some(Popup {
                            node: f,
                            rect: r,
                            at: o.iter().position(|k| *k == s).unwrap_or(0),
                            items: o.iter().map(|k| (layout::option_text(&p.d, *k), p.d.disabled(*k))).collect(),
                        });
                    }
                    _ => {}
                }
            }
        }
        Input::Up(x, y, b) => {
            let h = p.hit(x, y);
            let t = p.elem_at(h.node);
            let d = std::mem::take(&mut p.down);
            p.dragging = false;
            p.d.active = 0;
            p.d.style_version += 1;
            bind::mouse(vm, t, "pointerup", x, y, b as i32, 0, 0);
            let n = p.clicks.1 as i32;
            bind::mouse(vm, t, "mouseup", x, y, b as i32, 0, n);
            // The click goes to the nearest common ancestor.
            let mut c = d;
            while c != 0 && !p.d.contains(c, t) {
                c = p.d.n(c).parent;
            }
            if c == 0 || p.d.elem(c).is_none() {
                return;
            }
            if b == 0 {
                bind::mouse(vm, c, "click", x, y, 0, 0, n);
                if n == 2 {
                    bind::mouse(vm, c, "dblclick", x, y, 0, 0, 2);
                }
            } else {
                let ok = bind::mouse(vm, c, if b == 2 { "contextmenu" } else { "auxclick" }, x, y, b as i32, 0, n);
                if ok && b == 2 {
                    pg().menu = Some((x, y));
                }
            }
        }
        Input::Wheel(x, y, dx, dy) => {
            let h = p.hit(x, y);
            let mut t = p.elem_at(h.node);
            if !bind::wheel(vm, t, x, y, dx, dy) {
                return;
            }
            while t != 0 && t != DOC {
                if let Some(b) = p.tree.of.get(&t) {
                    let s = p.tree.b[*b as usize].style.clone();
                    let m = p.scroll_max(t);
                    let can = |k: K| matches!(k, K::Auto | K::Scroll);
                    if !p.is_root(t)
                        && t != p.d.body()
                        && (dy != 0.0 && m.1 > 0.0 && (can(s.k(P::OverflowY)) || p.d.tag(t) == "textarea")
                            || dx != 0.0 && m.0 > 0.0 && can(s.k(P::OverflowX)))
                    {
                        let o = p.d.ex(t).map_or((0.0, 0.0), |e| e.scroll);
                        if p.scroll_el(t, o.0 + dx, o.1 + dy) {
                            return;
                        }
                    }
                }
                t = p.d.n(t).parent;
            }
            let s = p.scroll;
            p.scroll_to(s.0 + dx, s.1 + dy);
        }
        Input::Key { key, code, down } => key_event(vm, key, code, down),
        Input::Text(s) | Input::Paste(s) => {
            let f = p.d.focus;
            if editable(p, f) {
                insert(vm, f, &s, "insertText");
            }
        }
        Input::Pick(n, i) => {
            p.popup = None;
            let o = p.d.options(n);
            if let Some(k) = o.get(i) {
                if p.d.selected(n) != *k {
                    bind::select(p, n, *k);
                    bind::fire(vm, Tgt::Node(n), "input", bind::BUBBLES);
                    bind::fire(vm, Tgt::Node(n), "change", bind::BUBBLES);
                }
            }
        }
    }
}
fn slide(vm: &mut Vm, f: Id, x: f32) {
    let p = pg();
    let r = p.rect(f);
    let g = |n: &str, d: f64| p.d.attr(f, n).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (lo, hi, st) = (g("min", 0.0), g("max", 100.0), g("step", 1.0));
    let k = ((x - r.x - 8.0) / (r.w - 16.0).max(1.0)).clamp(0.0, 1.0) as f64;
    let v = (lo + ((hi - lo) * k / st).round() * st).min(hi);
    let s = js::value::num_to_string((v * 1e6).round() / 1e6);
    if p.d.value(f) != s {
        p.d.extra(f).value = Some(s);
        p.d.version += 1;
        bind::fire(vm, Tgt::Node(f), "input", bind::BUBBLES);
    }
}
fn editable(p: &Page, f: Id) -> bool {
    f != 0
        && !p.d.disabled(f)
        && p.d.attr(f, "readonly").is_none()
        && (p.d.tag(f) == "textarea"
            || p.d.tag(f) == "input"
                && !matches!(
                    p.d.attr(f, "type"),
                    Some(
                        "checkbox"
                            | "radio"
                            | "button"
                            | "submit"
                            | "reset"
                            | "range"
                            | "color"
                            | "file"
                            | "image"
                            | "hidden"
                    )
                ))
}
/// Replaces the selection of a text control.
fn insert(vm: &mut Vm, f: Id, s: &str, kind: &str) {
    let p = pg();
    let v = p.d.value(f);
    let c = p.d.ex(f).map_or((v.len(), v.len()), |e| {
        if e.value.is_some() || e.caret.1 > 0 {
            e.caret
        } else {
            (v.len(), v.len())
        }
    });
    let snap = |mut i: usize| {
        i = i.min(v.len());
        while !v.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let (a, b) = (snap(c.0.min(c.1)), snap(c.0.max(c.1)));
    let s = if p.d.tag(f) == "input" { s.replace(['\n', '\r'], "") } else { s.replace("\r\n", "\n") };
    if let Some(m) = p.d.attr(f, "maxlength").and_then(|m| m.parse::<usize>().ok()) {
        if v.chars().count() - v[a..b].chars().count() + s.chars().count() > m && !s.is_empty() {
            return;
        }
    }
    if !bind::input_event(vm, f, "beforeinput", &s, kind) {
        return;
    }
    let n = format!("{}{}{}", &v[..a], s, &v[b..]);
    let x = p.d.extra(f);
    x.value = Some(n);
    x.caret = (a + s.len(), a + s.len());
    p.d.version += 1;
    p.d.style_version += 1;
    bind::input_event(vm, f, "input", &s, kind);
}
fn key_event(vm: &mut Vm, key: String, code: String, down: bool) {
    let p = pg();
    let t = if p.d.focus != 0 {
        p.d.focus
    } else {
        let b = p.d.body();
        if b != 0 {
            b
        } else {
            DOC
        }
    };
    let ok = bind::key(vm, t, if down { "keydown" } else { "keyup" }, &key, &code);
    if !down {
        if key == " " && ok && matches!(p.d.tag(t), "button" | "input") && !editable(p, t) {
            bind::click(vm, t);
        }
        return;
    }
    if !ok {
        return;
    }
    let (shift, ctrl) = (p.key_mods & SHIFT != 0, p.key_mods & (CTRL | META) != 0);
    let one = key.chars().count() == 1;
    if (one && !ctrl || key == "Enter") && !bind::key(vm, t, "keypress", &key, &code) {
        return;
    }
    let f = p.d.focus;
    if editable(p, f) {
        let m = p.key_mods;
        let (key, ctrl) = crate::sys::edit_key(&key, m & CTRL != 0, m & ALT != 0, m & META != 0);
        let v = p.d.value(f);
        let c = p.d.ex(f).map_or((v.len(), v.len()), |e| {
            if e.value.is_some() || e.caret.1 > 0 {
                e.caret
            } else {
                (v.len(), v.len())
            }
        });
        let c = (c.0.min(v.len()), c.1.min(v.len()));
        let area = p.d.tag(f) == "textarea";
        let prev = |i: usize| v[..i].char_indices().next_back().map_or(0, |x| x.0);
        let next = |i: usize| v[i..].chars().next().map_or(i, |x| i + x.len_utf8());
        let word_l = |i: usize| {
            let t = v[..i].trim_end();
            t.rfind(|c: char| c.is_whitespace()).map_or(0, |x| x + 1)
        };
        let word_r = |i: usize| {
            let t = &v[i..];
            let a = t.len() - t.trim_start().len();
            i + a + t[a..].find(|c: char| c.is_whitespace()).unwrap_or(t.len() - a)
        };
        let line = |i: usize| v[..i].rfind('\n').map_or(0, |x| x + 1);
        let line_end = |i: usize| v[i..].find('\n').map_or(v.len(), |x| i + x);
        let to = match key {
            "ArrowLeft" => Some(if ctrl {
                word_l(c.1)
            } else if !shift && c.0 != c.1 {
                c.0.min(c.1)
            } else {
                prev(c.1)
            }),
            "ArrowRight" => Some(if ctrl {
                word_r(c.1)
            } else if !shift && c.0 != c.1 {
                c.0.max(c.1)
            } else {
                next(c.1)
            }),
            "Home" => Some(if area { line(c.1) } else { 0 }),
            "End" => Some(if area { line_end(c.1) } else { v.len() }),
            "ArrowUp" if area => {
                let l = line(c.1);
                Some(if l == 0 {
                    0
                } else {
                    let q = line(l - 1);
                    snap(&v, (q + (c.1 - l)).min(l - 1))
                })
            }
            "ArrowDown" if area => {
                let e = line_end(c.1);
                Some(if e == v.len() { e } else { snap(&v, (e + 1 + (c.1 - line(c.1))).min(line_end(e + 1))) })
            }
            _ => None,
        };
        if let Some(n) = to {
            p.d.extra(f).caret = if shift { (c.0, n) } else { (n, n) };
            if p.d.ex(f).unwrap().value.is_none() {
                p.d.extra(f).value = Some(v);
            }
            p.repaint = true;
            return;
        }
        match key {
            "Backspace" => {
                if c.0 == c.1 {
                    if c.1 == 0 {
                        return;
                    }
                    p.d.extra(f).value = Some(v.clone());
                    p.d.extra(f).caret = (if ctrl { word_l(c.1) } else { prev(c.1) }, c.1);
                }
                insert(vm, f, "", "deleteContentBackward");
                return;
            }
            "Delete" => {
                if c.0 == c.1 {
                    if c.1 == v.len() {
                        return;
                    }
                    p.d.extra(f).value = Some(v.clone());
                    p.d.extra(f).caret = (c.1, if ctrl { word_r(c.1) } else { next(c.1) });
                }
                insert(vm, f, "", "deleteContentForward");
                return;
            }
            "a" if ctrl => {
                p.d.extra(f).value = Some(v.clone());
                p.d.extra(f).caret = (0, v.len());
                p.repaint = true;
                return;
            }
            "Enter" if area => {
                insert(vm, f, "\n", "insertLineBreak");
                return;
            }
            "Enter" => {
                bind::implicit_submit(vm, f);
                return;
            }
            k if one && !ctrl => {
                let k = k.to_string();
                insert(vm, f, &k, "insertText");
                return;
            }
            _ => {}
        }
    }
    let page = p.vh * 0.9;
    let s = p.scroll;
    match &key[..] {
        "Tab" => {
            let mut v: Vec<(i32, Id)> =
                p.d.descend(DOC)
                    .filter(|k| p.focusable(*k) && p.tree.of.contains_key(k))
                    .map(|k| (p.d.attr(k, "tabindex").and_then(|t| t.parse().ok()).unwrap_or(0), k))
                    .filter(|x| x.0 >= 0)
                    .collect();
            v.sort_by_key(|x| if x.0 == 0 { i32::MAX } else { x.0 });
            if v.is_empty() {
                return;
            }
            let i = v.iter().position(|x| x.1 == f);
            let n = match i {
                Some(i) => (i + if shift { v.len() - 1 } else { 1 }) % v.len(),
                None => {
                    if shift {
                        v.len() - 1
                    } else {
                        0
                    }
                }
            };
            focus(vm, v[n].1, true);
        }
        "Enter" if f != 0 && matches!(p.d.tag(f), "a" | "button" | "summary") => {
            bind::click(vm, f);
        }
        "Enter" if p.d.tag(f) == "input" => bind::implicit_submit(vm, f),
        "ArrowUp" | "ArrowDown" if p.d.tag(f) == "select" => {
            let o = p.d.options(f);
            let c = p.d.selected(f);
            let i = o.iter().position(|k| *k == c).unwrap_or(0);
            let n = if key == "ArrowUp" { i.saturating_sub(1) } else { (i + 1).min(o.len().max(1) - 1) };
            input(vm, Input::Pick(f, n));
        }
        "ArrowDown" => p.scroll_to(s.0, s.1 + 40.0),
        "ArrowUp" => p.scroll_to(s.0, s.1 - 40.0),
        "ArrowLeft" => p.scroll_to(s.0 - 40.0, s.1),
        "ArrowRight" => p.scroll_to(s.0 + 40.0, s.1),
        "PageDown" => p.scroll_to(s.0, s.1 + page),
        "PageUp" => p.scroll_to(s.0, s.1 - page),
        "Home" => p.scroll_to(s.0, 0.0),
        "End" => p.scroll_to(s.0, f32::MAX),
        " " if f == 0 || !matches!(p.d.tag(f), "button" | "input" | "select") => {
            p.scroll_to(s.0, s.1 + if shift { -page } else { page })
        }
        _ => {}
    }
}
fn snap(v: &str, mut i: usize) -> usize {
    i = i.min(v.len());
    while !v.is_char_boundary(i) {
        i -= 1;
    }
    i
}
fn set_hover(vm: &mut Vm, n: Id) {
    let p = pg();
    let n = p.elem_at(n);
    let o = p.d.hover;
    if n == o {
        return;
    }
    let (x, y) = p.mouse;
    p.d.hover = n;
    p.d.style_version += 1;
    p.cursor = K::Auto;
    let chain = |mut i: Id| {
        let mut v = vec![];
        while i != 0 && i != DOC {
            v.push(i);
            i = crate::style::flat_parent(&p.d, i);
        }
        v
    };
    let (a, b) = (chain(o), chain(n));
    if crate::player::is(p, o) || crate::player::is(p, n) {
        p.repaint = true;
    }
    if o != 0 {
        bind::hover(vm, o, "mouseout", x, y, n);
        for i in a.iter().filter(|i| !b.contains(i)) {
            bind::hover(vm, *i, "mouseleave", x, y, n);
        }
    }
    if n != 0 {
        bind::hover(vm, n, "mouseover", x, y, o);
        for i in b.iter().rev().filter(|i| !a.contains(i)) {
            bind::hover(vm, *i, "mouseenter", x, y, o);
        }
        p.styles();
        if let Some(t) = p.d.elem(n).and_then(|e| e.style.as_ref()).and_then(|s| s.m(P::Cursor)) {
            p.cursor = match t.last().map_or("", |k| k.id()) {
                "pointer" => K::Contain,
                "text" => K::Inline,
                _ => K::Auto,
            };
        }
        if p.cursor == K::Auto {
            if editable(p, n) {
                p.cursor = K::Inline;
            }
        }
    }
}
/// Moves keyboard focus, sending the usual events.
pub fn focus(vm: &mut Vm, n: Id, keyboard: bool) {
    let p = pg();
    let o = p.d.focus;
    if o == n {
        return;
    }
    p.d.focus = 0;
    p.d.style_version += 1;
    p.repaint = true;
    if o != 0 {
        if editable(p, o) && p.tracked.remove(&o).is_some_and(|h| h != hash(&p.d.value(o))) {
            bind::fire(vm, Tgt::Node(o), "change", bind::BUBBLES);
        }
        bind::focus_event(vm, o, "blur", n);
        bind::focus_event(vm, o, "focusout", n);
    }
    if n == 0 || p.d.elem(n).is_none() || p.d.focus != 0 {
        return;
    }
    p.d.focus = n;
    p.d.focus_ring = keyboard || editable(p, n);
    p.d.style_version += 1;
    if editable(p, n) {
        let h = hash(&p.d.value(n));
        p.tracked.insert(n, h);
    }
    if keyboard {
        p.layout();
        let r = p.rect(n);
        if r.y < 0.0 || r.y + r.h > p.vh {
            let s = p.scroll;
            p.scroll_to(s.0, s.1 + r.y - p.vh / 2.0 + r.h / 2.0);
        }
    }
    bind::focus_event(vm, n, "focus", o);
    bind::focus_event(vm, n, "focusin", o);
}
fn html_page(url: String, h: String) -> Response {
    Response {
        url,
        status: 200,
        headers: vec![("content-type".into(), "text/html;charset=utf-8".into())],
        body: h.into_bytes(),
        ..Default::default()
    }
}
fn hash(s: &str) -> u32 {
    s.bytes().fold(0x811c9dc5, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}
impl Page {
    pub fn elem_at(&self, mut n: Id) -> Id {
        while n != 0 && self.d.elem(n).is_none() {
            n = self.d.n(n).parent;
            if n == DOC {
                return self.d.html();
            }
        }
        n
    }
    pub fn focusable(&self, i: Id) -> bool {
        let Some(e) = self.d.elem(i) else { return false };
        if self.d.disabled(i) {
            return false;
        }
        self.d.attr(i, "tabindex").is_some_and(|t| t.trim().parse::<i32>().is_ok())
            || match e.tag.s() {
                "a" | "area" => self.d.attr(i, "href").is_some(),
                "input" => self.d.attr(i, "type") != Some("hidden"),
                "button" | "select" | "textarea" | "iframe" | "summary" => true,
                _ => self.d.attr(i, "contenteditable").is_some_and(|v| v != "false"),
            }
    }
    /// Byte offset in a text control under a point.
    fn caret_at(&self, f: Id, x: f32, y: f32) -> usize {
        let Some(b) = self.tree.of.get(&f) else { return 0 };
        let bx = &self.tree.b[*b as usize];
        let s = &bx.style;
        let r = self.rect(f);
        let tx = text::Tx::new(s);
        let v = self.d.value(f);
        let lx = x - r.x - s.border(3) - bx.pad[3];
        if self.d.tag(f) == "textarea" {
            let ly = y - r.y - s.border(0) - bx.pad[0] + self.d.ex(f).map_or(0.0, |e| e.scroll.1);
            let lh = layout::line_height(s, &tx);
            let l = crate::paint::wrap_lines(&v, bx.w - s.border(1) - s.border(3) - bx.pad[1] - bx.pad[3], &tx);
            let k = ((ly / lh).max(0.0) as usize).min(l.len().max(1) - 1);
            let w = bx.w - s.border(1) - s.border(3) - bx.pad[1] - bx.pad[3];
            let lead = |t: &str| if crate::paint::lead_of(s) { (w - tx.width(t)).max(0.0) } else { 0.0 };
            return l.get(k).map_or(0, |(o, t)| o + tx.hit(t, lx - lead(t)));
        }
        if self.d.attr(f, "type") == Some("password") {
            let w = tx.width("•").max(1.0);
            return v.char_indices().nth((lx / w).round().max(0.0) as usize).map_or(v.len(), |c| c.0);
        }
        let full = tx.width(&v);
        let cw = bx.w - s.border(1) - s.border(3) - bx.pad[1] - bx.pad[3];
        let off = if full > cw && self.d.focus == f {
            let c = self.d.ex(f).map_or(0, |e| e.caret.1.min(v.len()));
            (tx.caret(&v, snap(&v, c)) - cw + 1.0).max(0.0)
        } else if crate::paint::lead_of(s) {
            (full - cw).min(0.0)
        } else {
            0.0
        };
        tx.hit(&v, lx + off)
    }
    /// The selected page text.
    pub fn selection(&self) -> String {
        if self.d.focus != 0 {
            if let Some(x) = self.d.ex(self.d.focus) {
                if let Some(v) = &x.value {
                    let (a, b) = (snap(v, x.caret.0.min(x.caret.1)), snap(v, x.caret.0.max(x.caret.1)));
                    if a < b {
                        return v[a..b].into();
                    }
                }
            }
        }
        let Some((a, b)) = self.sel else { return String::new() };
        if a == b {
            return String::new();
        }
        let t = |n: Id| if let Data::Text(t) = &self.d.n(n).data { t.as_str() } else { "" };
        if a.0 == b.0 {
            let v = t(a.0);
            return v[snap(v, a.1.min(b.1))..snap(v, a.1.max(b.1))].into();
        }
        let first = self.d.descend(DOC).find(|k| *k == a.0 || *k == b.0);
        let (a, b) = if first == Some(b.0) { (b, a) } else { (a, b) };
        let mut o = String::new();
        let mut k = a.0;
        while k != 0 {
            let v = t(k);
            if k == a.0 {
                o += &v[snap(v, a.1)..];
            } else if k == b.0 {
                o += &v[..snap(v, b.1)];
                break;
            } else if self.tree.of.contains_key(&k) {
                o += v;
            } else if self.d.elem(k).is_some() && self.tree.of.get(&k).is_some_and(|b| !self.tree.b[*b as usize].inline)
            {
                o.push('\n');
            }
            k = self.d.next_in(DOC, k);
        }
        o
    }
}
