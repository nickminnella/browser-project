//! URLs, cookies and the HTTP/1.1, WebSocket, file: and data: loaders.
//! Requests run on a small pool of worker threads and answer over a channel.
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Url {
    pub scheme: String,
    pub user: String,
    pub pass: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub frag: Option<String>,
}

fn default_port(s: &str) -> Option<u16> {
    Some(match s {
        "http" | "ws" => 80,
        "https" | "wss" => 443,
        "ftp" => 21,
        _ => return None,
    })
}
fn special(s: &str) -> bool {
    matches!(s, "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

/// Percent-encodes everything outside printable ASCII plus the bytes in `set`.
pub fn encode(s: &str, set: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b <= 0x20 && (b != b' ' || set.contains(' ')) || b >= 0x7f || set.as_bytes().contains(&b) {
            o += &format!("%{b:02X}");
        } else {
            o.push(b as char);
        }
    }
    o
}
pub fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16)) {
                o.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    o
}
const PATH: &str = " \"#<>?`{}^";
const QUERY: &str = " \"#<>'";
const USER: &str = " \"#<>?`{}/:;=@[\\]^|";

fn puny(label: &str) -> String {
    let c: Vec<u32> = label.chars().map(|c| c as u32).collect();
    let mut o: String = label.chars().filter(|c| c.is_ascii()).collect();
    let b = o.len();
    let mut h = b;
    if b > 0 {
        o.push('-');
    }
    let (mut n, mut delta, mut bias) = (128u32, 0u32, 72u32);
    while h < c.len() {
        let m = *c.iter().filter(|x| **x >= n).min().unwrap();
        delta = delta.wrapping_add((m - n).wrapping_mul(h as u32 + 1));
        n = m;
        for &x in &c {
            if x < n {
                delta += 1;
            }
            if x == n {
                let mut q = delta;
                let mut k = 36;
                loop {
                    let t = if k <= bias {
                        1
                    } else if k >= bias + 26 {
                        26
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    let d = t + (q - t) % (36 - t);
                    o.push(if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 } as char);
                    q = (q - t) / (36 - t);
                    k += 36;
                }
                o.push(if q < 26 { b'a' + q as u8 } else { b'0' + (q - 26) as u8 } as char);
                let mut d = if h == b { delta / 700 } else { delta / 2 };
                d += d / (h as u32 + 1);
                let mut k = 0;
                while d > 455 {
                    d /= 35;
                    k += 36;
                }
                bias = k + 36 * d / (d + 38);
                delta = 0;
                h += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    o
}
fn ipv4(h: &str) -> Option<Result<String, ()>> {
    let mut p: Vec<&str> = h.split('.').collect();
    if p.last() == Some(&"") && p.len() > 1 {
        p.pop();
    }
    let num = |s: &str| -> Option<u64> {
        if s.is_empty() {
            None
        } else if let Some(x) = s.strip_prefix("0x").or(s.strip_prefix("0X")) {
            if x.is_empty() {
                Some(0)
            } else {
                u64::from_str_radix(x, 16).ok()
            }
        } else if s.len() > 1 && s.starts_with('0') {
            u64::from_str_radix(s, 8).ok()
        } else {
            s.parse().ok()
        }
    };
    let last = p.last()?;
    if num(last).is_none() && !last.bytes().all(|b| b.is_ascii_digit()) || last.is_empty() {
        return None;
    }
    let v: Option<Vec<u64>> = p.iter().map(|s| num(s)).collect();
    let Some(v) = v else { return Some(Err(())) };
    let n = v.len();
    if n > 4 || v[..n - 1].iter().any(|x| *x > 255) || v[n - 1] >= 1u64 << (8 * (5 - n)) {
        return Some(Err(()));
    }
    let mut a = v[n - 1];
    for (i, x) in v[..n - 1].iter().enumerate() {
        a += x << (8 * (3 - i));
    }
    Some(Ok(format!("{}.{}.{}.{}", a >> 24, a >> 16 & 255, a >> 8 & 255, a & 255)))
}
fn host(h: &str, sp: bool) -> Option<String> {
    if let Some(v6) = h.strip_prefix('[') {
        let a: std::net::Ipv6Addr = v6.strip_suffix(']')?.parse().ok()?;
        return Some(format!("[{a}]"));
    }
    if !sp {
        return if h.contains([' ', '#', '<', '>', '?', '@', '[', '\\', ']', '^', '|', '/']) {
            None
        } else {
            Some(encode(h, ""))
        };
    }
    let h = String::from_utf8(unescape(h)).ok()?.to_lowercase();
    if h.is_empty() || h.contains(|c: char| c <= ' ' || "#%/:<>?@[\\]^|\x7f".contains(c)) {
        return None;
    }
    if h.is_ascii() {
        if let Some(r) = ipv4(&h) {
            return r.ok();
        }
        return Some(h);
    }
    Some(
        h.split(['.', '。'])
            .map(|l| if l.is_ascii() { l.to_string() } else { format!("xn--{}", puny(l)) })
            .collect::<Vec<_>>()
            .join("."),
    )
}

impl Url {
    pub fn parse(s: &str, base: Option<&Url>) -> Option<Url> {
        let s: String =
            s.trim_matches(|c: char| c <= ' ').chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        let (body, frag) = match s.split_once('#') {
            Some((a, f)) => (a, Some(encode(f, " \"<>`"))),
            None => (&s[..], None),
        };
        let colon = body.find(':').filter(|i| {
            *i > 0
                && body.as_bytes()[0].is_ascii_alphabetic()
                && body[..*i].bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        });
        let mut u = Url { frag, ..Default::default() };
        let mut rest = body;
        if let Some(i) = colon {
            u.scheme = body[..i].to_ascii_lowercase();
            rest = &body[i + 1..];
            // "https:foo" with an https base is relative.
            if !(special(&u.scheme) && base.is_some_and(|b| b.scheme == u.scheme) && !rest.starts_with(['/', '\\'])) {
                return u.absolute(rest, None);
            }
        }
        let b = base?;
        u.scheme = b.scheme.clone();
        let sp = special(&u.scheme);
        if !sp && !b.path.starts_with('/') && b.host.is_none() {
            if rest.is_empty() && u.frag.is_some() {
                let f = u.frag.take();
                return Some(Url { frag: f, ..b.clone() });
            }
            return None;
        }
        let slash = |i: usize| rest.as_bytes().get(i).is_some_and(|c| *c == b'/' || sp && *c == b'\\');
        if slash(0) && slash(1) {
            return u.absolute(rest, base);
        }
        u.user = b.user.clone();
        u.pass = b.pass.clone();
        u.host = b.host.clone();
        u.port = b.port;
        let (p, q) = match rest.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (rest, None),
        };
        u.query = q.map(|q| encode(q, if sp { QUERY } else { " \"#<>" }));
        if p.is_empty() {
            u.path = b.path.clone();
            if q.is_none() {
                u.query = b.query.clone();
            }
            return Some(u);
        }
        let full =
            if slash(0) { p.to_string() } else { format!("{}/{}", b.path.rsplit_once('/').map_or("", |x| x.0), p) };
        u.set_path(&full);
        Some(u)
    }
    fn absolute(mut self, rest: &str, _base: Option<&Url>) -> Option<Url> {
        let sp = special(&self.scheme);
        let (p, q) = match rest.split_once('?') {
            Some((p, q)) => (p, Some(q)),
            None => (rest, None),
        };
        self.query = q.map(|q| encode(q, if sp { QUERY } else { " \"#<>" }));
        let p = if sp { p.replace('\\', "/") } else { p.to_string() };
        if !sp && !p.starts_with("//") {
            if p.starts_with('/') {
                self.set_path(&p);
            } else {
                self.path = encode(&p, "");
            }
            return Some(self);
        }
        let r = if self.scheme == "file" {
            match p.strip_prefix("//") {
                Some(r) => r,
                None => {
                    self.host = Some(String::new());
                    self.set_path(&if p.starts_with('/') { p } else { format!("/{p}") });
                    return Some(self);
                }
            }
        } else {
            p.trim_start_matches('/')
        };
        let r = if !sp { &p[2..] } else { r };
        let (auth, path) = match r.find('/') {
            Some(i) => (&r[..i], &r[i..]),
            None => (r, ""),
        };
        let hp = match auth.rsplit_once('@') {
            Some((c, h)) => {
                let (a, b) = c.split_once(':').unwrap_or((c, ""));
                self.user = encode(a, USER);
                self.pass = encode(b, USER);
                h
            }
            None => auth,
        };
        let (h, port) = match hp.rfind(':').filter(|i| !hp[*i..].contains(']')) {
            Some(i) => (&hp[..i], &hp[i + 1..]),
            None => (hp, ""),
        };
        if !port.is_empty() {
            // Reading a number would let a sign through.
            if !port.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            self.port = Some(port.parse().ok()?);
        }
        if self.port == default_port(&self.scheme) {
            self.port = None;
        }
        self.host = Some(if h.is_empty() && (self.scheme == "file" || !sp) { String::new() } else { host(h, sp)? });
        if self.scheme == "file" && self.host.as_deref() == Some("localhost") {
            self.host = Some(String::new());
        }
        self.set_path(path);
        Some(self)
    }
    pub fn set_path(&mut self, p: &str) {
        let sp = special(&self.scheme);
        let p = if sp { p.replace('\\', "/") } else { p.to_string() };
        if p.is_empty() && !sp {
            self.path = String::new();
            return;
        }
        let mut o: Vec<String> = vec![];
        let segs: Vec<&str> = p.strip_prefix('/').unwrap_or(&p).split('/').collect();
        let n = segs.len();
        for (i, s) in segs.into_iter().enumerate() {
            let l = s.to_ascii_lowercase().replace("%2e", ".");
            match &l[..] {
                ".." => {
                    o.pop();
                    if i + 1 == n {
                        o.push(String::new());
                    }
                }
                "." => {
                    if i + 1 == n {
                        o.push(String::new());
                    }
                }
                _ => o.push(encode(s, PATH)),
            }
        }
        self.path = format!("/{}", o.join("/"));
    }
    pub fn set_query(&mut self, q: &str) {
        self.query = if q.is_empty() {
            None
        } else {
            Some(encode(q.strip_prefix('?').unwrap_or(q), if special(&self.scheme) { QUERY } else { " \"#<>" }))
        };
    }
    /// The setter behind URL.host, hostname, port, username and so on.
    pub fn set(&mut self, part: &str, v: &str) {
        let sp = special(&self.scheme);
        match part {
            "protocol" => {
                let s = v.split(':').next().unwrap_or("").to_ascii_lowercase();
                if !s.is_empty()
                    && special(&s) == sp
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
                {
                    self.scheme = s;
                    if self.port == default_port(&self.scheme) {
                        self.port = None;
                    }
                }
            }
            "username" if self.host.as_deref().is_some_and(|h| !h.is_empty()) => self.user = encode(v, USER),
            "password" if self.host.as_deref().is_some_and(|h| !h.is_empty()) => self.pass = encode(v, USER),
            "host" | "hostname" => {
                let v = v.split(['/', '?', '#']).next().unwrap_or("");
                let (h, p) = match v.rfind(':').filter(|i| !v[*i..].contains(']')) {
                    Some(i) => (&v[..i], Some(&v[i + 1..])),
                    None => (v, None),
                };
                if let Some(h) = host(h, sp) {
                    self.host = Some(h);
                    if part == "host" {
                        if let Some(p) = p {
                            self.set("port", p);
                        }
                    }
                }
            }
            "port" => {
                if v.is_empty() {
                    self.port = None;
                } else {
                    let d: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(p) = d.parse() {
                        self.port = Some(p);
                        if self.port == default_port(&self.scheme) {
                            self.port = None;
                        }
                    }
                }
            }
            "pathname" => {
                if self.host.is_some() || self.path.starts_with('/') {
                    self.set_path(if v.is_empty() && sp { "/" } else { v })
                }
            }
            "search" => self.set_query(v),
            "hash" => {
                self.frag = if v.is_empty() || v == "#" {
                    None
                } else {
                    Some(encode(v.strip_prefix('#').unwrap_or(v), " \"<>`"))
                }
            }
            _ => {}
        }
    }
    pub fn host_port(&self) -> String {
        let h = self.host.as_deref().unwrap_or("");
        match self.port {
            Some(p) => format!("{h}:{p}"),
            None => h.into(),
        }
    }
    pub fn origin(&self) -> String {
        if matches!(&self.scheme[..], "http" | "https" | "ws" | "wss" | "ftp") {
            format!("{}://{}", self.scheme, self.host_port())
        } else {
            "null".into()
        }
    }
    pub fn no_frag(&self) -> String {
        let mut s = format!("{}:", self.scheme);
        if self.host.is_some() {
            s += "//";
            if !self.user.is_empty() || !self.pass.is_empty() {
                s += &self.user;
                if !self.pass.is_empty() {
                    s += ":";
                    s += &self.pass;
                }
                s += "@";
            }
            s += &self.host_port();
        }
        s += &self.path;
        if let Some(q) = &self.query {
            s += "?";
            s += q;
        }
        s
    }
    pub fn href(&self) -> String {
        let mut s = self.no_frag();
        if let Some(f) = &self.frag {
            s += "#";
            s += f;
        }
        s
    }
    pub fn part(&self, p: &str) -> String {
        let pre = |c: &str, o: &Option<String>| {
            o.as_deref().filter(|s| !s.is_empty()).map_or(String::new(), |s| format!("{c}{s}"))
        };
        match p {
            "href" => self.href(),
            "protocol" => format!("{}:", self.scheme),
            "username" => self.user.clone(),
            "password" => self.pass.clone(),
            "host" => self.host_port(),
            "hostname" => self.host.clone().unwrap_or_default(),
            "port" => self.port.map_or(String::new(), |p| p.to_string()),
            "pathname" => self.path.clone(),
            "search" => pre("?", &self.query),
            "hash" => pre("#", &self.frag),
            "origin" => self.origin(),
            _ => String::new(),
        }
    }
}

pub type Headers = Vec<(String, String)>;
#[derive(Clone, Default)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Headers,
    pub body: Vec<u8>,
    /// Send and store cookies.
    pub cookies: bool,
    /// 0 follow redirects, 1 report them as errors, 2 return them.
    pub redirect: u8,
    /// Deliver the body piece by piece (EventSource).
    pub stream: bool,
    /// Origin of the page, for CORS; empty for plain loads.
    pub origin: String,
    pub cors: bool,
}
#[derive(Clone, Default)]
pub struct Response {
    pub url: String,
    pub status: u16,
    pub text: String,
    pub headers: Headers,
    pub body: Vec<u8>,
    pub redirected: bool,
}
impl Response {
    pub fn header(&self, n: &str) -> Option<&str> {
        self.headers.iter().find(|h| h.0.eq_ignore_ascii_case(n)).map(|h| &h.1[..])
    }
    pub fn mime(&self) -> String {
        self.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase()
    }
    pub fn charset(&self) -> Option<String> {
        let h = self.header("content-type")?.to_ascii_lowercase();
        Some(h.split("charset=").nth(1)?.split(';').next()?.trim().trim_matches('"').to_string())
    }
}
pub enum Event {
    /// A media player has news.
    Tick,
    Done(Result<Response, String>),
    Head(Response),
    Chunk(Vec<u8>),
    Open(String),
    Text(String),
    Binary(Vec<u8>),
    Closed(u16, String, bool),
}
pub struct Msg {
    pub id: u32,
    pub ev: Event,
}

#[derive(Clone)]
struct Cookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    expires: Option<f64>,
    secure: bool,
    http: bool,
}
fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}
/// Parses the HTTP date forms cookies use, to seconds since 1970.
fn http_date(s: &str) -> Option<f64> {
    let (mut day, mut mon, mut year, mut time) = (None, None, None, None);
    for t in s.split([' ', ',', '-']).filter(|t| !t.is_empty()) {
        if t.contains(':') {
            let v: Vec<i64> = t.split(':').filter_map(|x| x.parse().ok()).collect();
            if v.len() == 3 {
                time = Some(v[0] * 3600 + v[1] * 60 + v[2]);
            }
        } else if let Ok(n) = t.parse::<i64>() {
            if day.is_none() && n <= 31 {
                day = Some(n)
            } else if year.is_none() {
                year = Some(if n < 70 {
                    n + 2000
                } else if n < 100 {
                    n + 1900
                } else {
                    n
                })
            }
        } else if mon.is_none() && t.len() >= 3 && t.is_ascii() {
            mon = "janfebmaraprmayjunjulaugsepoctnovdec"
                .find(&t[..3].to_ascii_lowercase())
                .filter(|i| i % 3 == 0)
                .map(|i| i as i64 / 3 + 1);
        }
    }
    let (y, m, d) = (year?, mon?, day?);
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(((era * 146097 + doe - 719468) * 86400 + time?) as f64)
}

enum Io {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}
impl Io {
    fn sock(&self) -> &TcpStream {
        match self {
            Io::Plain(s) => s,
            Io::Tls(s) => &s.sock,
        }
    }
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Io::Plain(s) => s.read(b),
            Io::Tls(s) => match s.read(b) {
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(0),
                r => r,
            },
        }
    }
    fn write(&mut self, b: &[u8]) -> std::io::Result<()> {
        match self {
            Io::Plain(s) => s.write_all(b),
            Io::Tls(s) => {
                s.write_all(b)?;
                s.flush()
            }
        }
    }
}
struct Conn {
    io: Io,
    buf: Vec<u8>,
    pos: usize,
    used: bool,
}
impl Conn {
    fn fill(&mut self) -> std::io::Result<usize> {
        if self.pos > 0 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        let n = self.buf.len();
        self.buf.resize(n + 16384, 0);
        let r = self.io.read(&mut self.buf[n..]);
        self.buf.truncate(n + *r.as_ref().unwrap_or(&0));
        r
    }
    fn line(&mut self) -> Result<String, String> {
        loop {
            if let Some(i) = self.buf[self.pos..].iter().position(|b| *b == b'\n') {
                let l = &self.buf[self.pos..self.pos + i];
                let l = l.strip_suffix(b"\r").unwrap_or(l);
                let s = String::from_utf8(l.to_vec()).unwrap_or_else(|_| l.iter().map(|b| *b as char).collect());
                self.pos += i + 1;
                return Ok(s);
            }
            if self.buf.len() - self.pos > 1 << 18 {
                return Err("header line too long".into());
            }
            if self.fill().map_err(|e| e.to_string())? == 0 {
                return Err("connection closed".into());
            }
        }
    }
    /// Takes up to `n` buffered or fresh bytes; empty at the end of the stream.
    fn some(&mut self, n: usize) -> Result<Vec<u8>, String> {
        if self.pos == self.buf.len() && self.fill().map_err(|e| e.to_string())? == 0 {
            return Ok(vec![]);
        }
        let e = (self.pos + n).min(self.buf.len());
        let v = self.buf[self.pos..e].to_vec();
        self.pos = e;
        Ok(v)
    }
}

#[derive(Default)]
struct Shared {
    cookies: Mutex<Vec<Cookie>>,
    pool: Mutex<HashMap<String, Vec<Conn>>>,
    jobs: Mutex<(VecDeque<(u32, Request, mpsc::Sender<Msg>)>, usize)>,
    wake: Condvar,
    idle: Mutex<usize>,
    dead: Mutex<std::collections::HashSet<u32>>,
}
#[derive(Clone)]
pub struct Net {
    sh: Arc<Shared>,
    pub agent: String,
    pub tx: mpsc::Sender<Msg>,
}

#[cfg(windows)]
macro_rules! system {
    () => {
        "Windows NT 10.0; Win64; x64"
    };
}
#[cfg(target_os = "macos")]
macro_rules! system {
    () => {
        "Macintosh; Intel Mac OS X 10_15_7"
    };
}
#[cfg(not(any(windows, target_os = "macos")))]
macro_rules! system {
    () => {
        "X11; Linux x86_64"
    };
}
pub const AGENT: &str =
    concat!("Mozilla/5.0 (", system!(), ") AppleWebKit/537.36 (KHTML, like Gecko) Pebble/", env!("CARGO_PKG_VERSION"));
/// What `navigator.platform` says. Like other browsers, it names the same
/// processor for every machine with the same system.
pub const PLATFORM: &str = if cfg!(windows) {
    "Win32"
} else if cfg!(target_os = "macos") {
    "MacIntel"
} else {
    "Linux x86_64"
};

fn tls() -> Arc<rustls::ClientConfig> {
    static C: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    C.get_or_init(|| {
        let mut r = rustls::RootCertStore::empty();
        for p in std::env::var("SSL_CERT_FILE").into_iter().chain(
            ["/etc/ssl/certs/ca-certificates.crt", "/etc/pki/tls/certs/ca-bundle.crt", "/etc/ssl/cert.pem"]
                .map(String::from),
        ) {
            if let Ok(b) = std::fs::read(&p) {
                for c in rustls_pemfile::certs(&mut &b[..]).flatten() {
                    let _ = r.add(c);
                }
                if !r.is_empty() {
                    break;
                }
            }
        }
        if r.is_empty() {
            r.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        r.roots.shrink_to_fit();
        #[allow(deprecated)] // The provider without post-quantum key exchange is much smaller.
        let mut c = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(r)
            .with_no_client_auth();
        c.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(c)
    })
    .clone()
}
fn proxy(u: &Url) -> Option<Url> {
    let h = u.host.as_deref()?;
    let var =
        |n: &str| std::env::var(n).or_else(|_| std::env::var(n.to_ascii_uppercase())).ok().filter(|s| !s.is_empty());
    if var("no_proxy").is_some_and(|l| {
        l.split(',').map(str::trim).any(|p| {
            let p = p.trim_start_matches('*');
            p.is_empty() && l.contains('*')
                || !p.is_empty()
                    && (h == p.trim_start_matches('.')
                        || h.ends_with(&if p.starts_with('.') { p.to_string() } else { format!(".{p}") }))
        })
    }) {
        return None;
    }
    if h == "localhost" || h.starts_with("127.") || h == "[::1]" {
        return None;
    }
    let p = var(if matches!(&u.scheme[..], "https" | "wss") { "https_proxy" } else { "http_proxy" })
        .or_else(|| var("all_proxy"))?;
    Url::parse(&if p.contains("://") { p } else { format!("http://{p}") }, None)
}
fn dial(h: &str, port: u16) -> Result<TcpStream, String> {
    let mut err = "no address".to_string();
    for a in (h.trim_matches(['[', ']']), port).to_socket_addrs().map_err(|e| format!("cannot resolve {h}: {e}"))? {
        match TcpStream::connect_timeout(&a, Duration::from_secs(20)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                let _ = s.set_read_timeout(Some(Duration::from_secs(60)));
                return Ok(s);
            }
            Err(e) => err = e.to_string(),
        }
    }
    Err(format!("cannot connect to {h}: {err}"))
}
fn connect(u: &Url) -> Result<Conn, String> {
    let secure = matches!(&u.scheme[..], "https" | "wss");
    let h = u.host.clone().ok_or("no host")?;
    let port = u.port.or(default_port(&u.scheme)).ok_or("no port")?;
    let s = match proxy(u) {
        Some(p) => {
            let mut s = dial(p.host.as_deref().unwrap_or(""), p.port.unwrap_or(80))?;
            if secure || u.scheme == "ws" {
                let auth = if p.user.is_empty() {
                    String::new()
                } else {
                    format!(
                        "Proxy-Authorization: Basic {}\r\n",
                        js::builtins::typed::base64(&unescape(&format!("{}:{}", p.user, p.pass)), false, true)
                    )
                };
                s.write_all(format!("CONNECT {h}:{port} HTTP/1.1\r\nHost: {h}:{port}\r\n{auth}\r\n").as_bytes())
                    .map_err(|e| e.to_string())?;
                let mut r = vec![];
                let mut b = [0];
                while !r.ends_with(b"\r\n\r\n") {
                    if r.len() > 16384 || s.read(&mut b).map_err(|e| e.to_string())? == 0 {
                        return Err("proxy closed the connection".into());
                    }
                    r.push(b[0]);
                }
                let l = String::from_utf8_lossy(&r);
                if l.split(' ').nth(1) != Some("200") {
                    return Err(format!("proxy refused {h}: {}", l.lines().next().unwrap_or("")));
                }
            }
            s
        }
        None => dial(&h, port)?,
    };
    let io = if secure {
        let n = rustls::pki_types::ServerName::try_from(h.trim_matches(['[', ']']).to_string())
            .map_err(|e| e.to_string())?;
        let c = rustls::ClientConnection::new(tls(), n).map_err(|e| e.to_string())?;
        Io::Tls(Box::new(rustls::StreamOwned::new(c, s)))
    } else {
        Io::Plain(s)
    };
    Ok(Conn { io, buf: vec![], pos: 0, used: false })
}
fn inflate(enc: &str, b: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut o = vec![];
    let e = |e: std::io::Error| format!("bad {enc} data: {e}");
    match enc {
        "gzip" | "x-gzip" => {
            flate2::read::MultiGzDecoder::new(&b[..]).read_to_end(&mut o).map_err(e)?;
        }
        "deflate" => {
            if flate2::read::ZlibDecoder::new(&b[..]).read_to_end(&mut o).is_err() {
                o.clear();
                flate2::read::DeflateDecoder::new(&b[..]).read_to_end(&mut o).map_err(e)?;
            }
        }
        "br" => {
            brotli_decompressor::Decompressor::new(&b[..], 8192).read_to_end(&mut o).map_err(e)?;
        }
        _ => return Ok(b),
    }
    o.shrink_to_fit();
    Ok(o)
}
fn guess(p: &str) -> &'static str {
    match p.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "xml" => "text/xml",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        "txt" | "md" | "rs" | "py" | "c" | "h" | "log" | "toml" | "" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// Data behind blob: URLs, shared with worker threads.
type Blobs = std::collections::HashMap<String, (Vec<u8>, String)>;
static BLOBS: std::sync::LazyLock<Mutex<Blobs>> = std::sync::LazyLock::new(Default::default);
pub fn blob(url: String, data: Option<(Vec<u8>, String)>) {
    let mut m = BLOBS.lock().unwrap();
    match data {
        Some(d) => {
            m.insert(url, d);
        }
        None => {
            m.remove(&url);
        }
    }
}
/// Loads that need no network.
pub fn local(u: &str) -> Option<Result<Response, String>> {
    let ok = |mime: &str, body: Vec<u8>| {
        Ok(Response {
            url: u.into(),
            status: 200,
            text: "OK".into(),
            headers: vec![("content-type".into(), mime.into())],
            body,
            ..Default::default()
        })
    };
    if let Some(d) = u.strip_prefix("data:") {
        let d = d.split('#').next().unwrap();
        let Some((m, b)) = d.split_once(',') else { return Some(Err("bad data: URL".into())) };
        let (m, b64) = match m.trim_end().strip_suffix(";base64") {
            Some(m) => (m, true),
            None => (m, false),
        };
        let mut body = unescape(b);
        if b64 {
            match unbase64(&body) {
                Some(v) => body = v,
                None => return Some(Err("bad data: URL".into())),
            }
        }
        let m = String::from_utf8_lossy(&unescape(m)).to_string();
        return Some(ok(
            if m.is_empty() {
                "text/plain;charset=US-ASCII"
            } else if m.starts_with(';') {
                return Some(ok(&format!("text/plain{m}"), body));
            } else {
                &m
            },
            body,
        ));
    }
    if u.starts_with("blob:") {
        return Some(match BLOBS.lock().unwrap().get(u.split('#').next().unwrap()) {
            Some((b, m)) => ok(m, b.clone()),
            None => Err("blob: URL no longer exists".into()),
        });
    }
    if u.starts_with("about:") {
        return Some(ok("text/html;charset=utf-8", vec![]));
    }
    if u.starts_with("file:") {
        let p = Url::parse(u, None)?;
        let path = String::from_utf8_lossy(&unescape(&p.path)).to_string();
        let file = crate::sys::url_to_path(p.host.as_deref().unwrap_or(""), &path);
        if file.is_dir() {
            let mut n: Vec<String> = std::fs::read_dir(&file)
                .ok()?
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string() + if e.path().is_dir() { "/" } else { "" })
                .collect();
            n.sort();
            let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
            let b = format!("<!DOCTYPE html><meta charset=utf-8><base href=\"{}/\"><title>{t}</title><h1>{t}</h1><ul><li><a href=\"../\">..</a>{}</ul>", esc(p.no_frag().trim_end_matches('/')), n.iter().map(|x| format!("<li><a href=\"./{}\">{}</a>", encode(&esc(x), " %?#"), esc(x))).collect::<String>(), t = esc(&path));
            return Some(ok("text/html;charset=utf-8", b.into_bytes()));
        }
        return Some(std::fs::read(&file).map_err(|e| format!("{path}: {e}")).and_then(|b| ok(guess(&path), b)));
    }
    None
}
/// Media that needs no download: files are read where they are.
pub fn local_media(u: &str) -> Option<Result<std::fs::File, String>> {
    let p = Url::parse(u, None).filter(|p| p.scheme == "file")?;
    let path = String::from_utf8_lossy(&unescape(&p.path)).to_string();
    Some(std::fs::File::open(&path).map_err(|e| format!("{path}: {e}")))
}
pub fn unbase64(s: &[u8]) -> Option<Vec<u8>> {
    let mut o = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut n) = (0u32, 0);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' | 12 => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            o.push((acc >> n) as u8);
        }
    }
    Some(o)
}

impl Net {
    pub fn new(tx: mpsc::Sender<Msg>) -> Net {
        Net { sh: Default::default(), agent: AGENT.into(), tx }
    }
    /// Same cookies and connections, another receiver.
    /// Cookies as lines of tab-separated fields, for the profile folder.
    pub fn save_cookies(&self) -> String {
        let now = now();
        self.sh
            .cookies
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| {
                let e = c.expires.filter(|e| *e > now)?;
                Some(format!(
                    "{}\t{}\t{}\t{}\t{}\t{e}\t{}\t{}\n",
                    c.name, c.value, c.domain, c.host_only as u8, c.path, c.secure as u8, c.http as u8
                ))
            })
            .collect()
    }
    pub fn load_cookies(&self, s: &str) {
        let mut v = self.sh.cookies.lock().unwrap();
        for l in s.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            if let [n, x, d, h, p, e, s, t] = f[..] {
                v.push(Cookie {
                    name: n.into(),
                    value: x.into(),
                    domain: d.into(),
                    host_only: h == "1",
                    path: p.into(),
                    expires: e.parse().ok(),
                    secure: s == "1",
                    http: t == "1",
                });
            }
        }
    }
    /// A sender into this page's message queue.
    pub fn port(&self) -> mpsc::Sender<Msg> {
        self.tx.clone()
    }
    pub fn with(&self, tx: mpsc::Sender<Msg>) -> Net {
        Net { tx, ..self.clone() }
    }
    pub fn cookies(&self, u: &Url, script: bool) -> String {
        let h = u.host.as_deref().unwrap_or("");
        let t = now();
        let mut c = self.sh.cookies.lock().unwrap();
        c.retain(|c| c.expires.is_none_or(|e| e > t));
        let mut v: Vec<&Cookie> = c
            .iter()
            .filter(|c| {
                (h == c.domain || !c.host_only && h.ends_with(&format!(".{}", c.domain)))
                    && (u.path == c.path
                        || u.path.starts_with(&c.path)
                            && (c.path.ends_with('/') || u.path[c.path.len()..].starts_with('/')))
                    && (!c.secure || matches!(&u.scheme[..], "https" | "wss") || h == "localhost")
                    && !(script && c.http)
            })
            .collect();
        v.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
        v.iter()
            .map(|c| if c.name.is_empty() { c.value.clone() } else { format!("{}={}", c.name, c.value) })
            .collect::<Vec<_>>()
            .join("; ")
    }
    pub fn set_cookie(&self, u: &Url, s: &str, script: bool) {
        let mut p = s.split(';');
        let nv = p.next().unwrap_or("").trim();
        let (n, v) = nv.split_once('=').map_or(("", nv), |(a, b)| (a.trim(), b.trim()));
        if n.is_empty() && v.is_empty() || nv.contains(|c: char| c.is_control()) {
            return;
        }
        let h = u.host.clone().unwrap_or_default();
        let mut c = Cookie {
            name: n.into(),
            value: v.into(),
            domain: h.clone(),
            host_only: true,
            path: u.path.rsplit_once('/').map_or("/", |x| if x.0.is_empty() { "/" } else { x.0 }).into(),
            expires: None,
            secure: false,
            http: false,
        };
        let mut age = false;
        for a in p {
            let (k, v) = a.split_once('=').map_or((a.trim(), ""), |(a, b)| (a.trim(), b.trim()));
            match &k.to_ascii_lowercase()[..] {
                "domain" => {
                    let d = v.trim_start_matches('.').to_ascii_lowercase();
                    if d.is_empty() {
                        continue;
                    }
                    if d != h && (!h.ends_with(&format!(".{d}")) || !d.contains('.')) {
                        return;
                    }
                    c.host_only = false;
                    c.domain = d;
                }
                "path" if v.starts_with('/') => c.path = v.into(),
                "secure" => c.secure = true,
                "httponly" => {
                    if script {
                        return;
                    }
                    c.http = true
                }
                "max-age" => {
                    if let Ok(s) = v.parse::<f64>() {
                        c.expires = Some(if s <= 0.0 { 0.0 } else { now() + s });
                        age = true;
                    }
                }
                "expires" if !age => c.expires = http_date(v),
                _ => {}
            }
        }
        if n.starts_with("__Secure-") && !c.secure
            || n.starts_with("__Host-") && (!c.secure || !c.host_only || c.path != "/")
        {
            return;
        }
        let mut l = self.sh.cookies.lock().unwrap();
        if script && l.iter().any(|x| x.http && x.name == c.name && x.domain == c.domain && x.path == c.path) {
            return;
        }
        match l.iter_mut().find(|x| x.name == c.name && x.domain == c.domain && x.path == c.path) {
            Some(x) => *x = c,
            None => l.push(c),
        }
    }
    /// Queues a request; the answer arrives on `tx` tagged with `id`.
    pub fn send(&self, id: u32, r: Request) {
        let mut j = self.sh.jobs.lock().unwrap();
        j.0.push_back((id, r, self.tx.clone()));
        let idle = *self.sh.idle.lock().unwrap();
        if idle < j.0.len() && j.1 < 8 {
            j.1 += 1;
            let n = self.clone();
            let _ = std::thread::Builder::new().name("net".into()).stack_size(512 << 10).spawn(move || n.work());
        }
        drop(j);
        self.sh.wake.notify_one();
    }
    pub fn cancel(&self, id: u32) {
        let mut j = self.sh.jobs.lock().unwrap();
        let n = j.0.len();
        j.0.retain(|x| x.0 != id);
        if n == j.0.len() {
            drop(j);
            self.sh.dead.lock().unwrap().insert(id);
        }
    }
    fn work(self) {
        loop {
            let mut j = self.sh.jobs.lock().unwrap();
            let (id, r, tx) = loop {
                if let Some(x) = j.0.pop_front() {
                    break x;
                }
                *self.sh.idle.lock().unwrap() += 1;
                let (g, t) = self.sh.wake.wait_timeout(j, Duration::from_secs(10)).unwrap();
                j = g;
                *self.sh.idle.lock().unwrap() -= 1;
                if t.timed_out() && j.0.is_empty() {
                    j.1 -= 1;
                    return;
                }
            };
            drop(j);
            let res = self.fetch_to(&r, Some((id, &tx)));
            self.sh.dead.lock().unwrap().remove(&id);
            let _ = tx.send(Msg { id, ev: Event::Done(res) });
        }
    }
    pub fn fetch(&self, r: &Request) -> Result<Response, String> {
        self.fetch_to(r, None)
    }
    fn fetch_to(&self, r: &Request, out: Option<(u32, &mpsc::Sender<Msg>)>) -> Result<Response, String> {
        if let Some(x) = local(&r.url) {
            if r.cors && r.url.starts_with("file:") {
                return Err("file: URLs cannot be fetched by pages".into());
            }
            return x;
        }
        let mut u = Url::parse(&r.url, None).ok_or("bad URL")?;
        let mut req = r.clone();
        let mut hops = 0;
        loop {
            if !matches!(&u.scheme[..], "http" | "https") {
                return Err(format!("unsupported scheme {}:", u.scheme));
            }
            if req.method.is_empty() {
                req.method = "GET".into();
            }
            let cross = r.cors && !r.origin.is_empty() && u.origin() != r.origin;
            if cross && self.preflight_needed(&req) {
                self.preflight(&u, &req)?;
            }
            let mut res = self.exchange(&u, &req, cross, out, hops)?;
            res.url = u.href();
            res.redirected = hops > 0;
            for h in &res.headers {
                if req.cookies && h.0 == "set-cookie" {
                    self.set_cookie(&u, &h.1, false);
                }
            }
            if let (301 | 302 | 303 | 307 | 308, Some(l)) = (res.status, res.header("location")) {
                if r.redirect == 1 {
                    return Err("unexpected redirect".into());
                }
                if r.redirect == 0 {
                    hops += 1;
                    if hops > 20 {
                        return Err("too many redirects".into());
                    }
                    let mut n = Url::parse(l, Some(&u)).ok_or("bad redirect target")?;
                    if n.frag.is_none() {
                        n.frag = u.frag.clone();
                    }
                    if res.status == 303 && req.method != "HEAD"
                        || matches!(res.status, 301 | 302) && req.method == "POST"
                    {
                        req.method = "GET".into();
                        req.body.clear();
                        req.headers.retain(|h| !h.0.eq_ignore_ascii_case("content-type"));
                    }
                    if n.origin() != u.origin() {
                        req.headers.retain(|h| !h.0.eq_ignore_ascii_case("authorization"));
                    }
                    u = n;
                    continue;
                }
            }
            return Ok(res);
        }
    }
    fn preflight_needed(&self, r: &Request) -> bool {
        !matches!(&r.method[..], "GET" | "HEAD" | "POST")
            || r.headers.iter().any(|h| match &h.0.to_ascii_lowercase()[..] {
                "accept" | "accept-language" | "content-language" | "referer" | "origin" | "user-agent"
                | "x-credentials" => false,
                "content-type" => !["text/plain", "multipart/form-data", "application/x-www-form-urlencoded"]
                    .iter()
                    .any(|t| h.1.starts_with(t)),
                _ => true,
            })
    }
    fn preflight(&self, u: &Url, r: &Request) -> Result<(), String> {
        let names: Vec<String> = r
            .headers
            .iter()
            .map(|h| h.0.to_ascii_lowercase())
            .filter(|h| !matches!(&h[..], "accept" | "referer" | "origin" | "user-agent" | "x-credentials"))
            .collect();
        let q = Request {
            method: "OPTIONS".into(),
            headers: vec![
                ("Access-Control-Request-Method".into(), r.method.clone()),
                ("Access-Control-Request-Headers".into(), names.join(",")),
            ],
            origin: r.origin.clone(),
            ..Default::default()
        };
        let a = self.exchange(u, &q, false, None, 0)?;
        let list = |n: &str| a.header(n).unwrap_or("").to_ascii_lowercase();
        let has = |l: &str, x: &str| l.split(',').any(|y| y.trim() == x || y.trim() == "*");
        let o = a.header("access-control-allow-origin").unwrap_or("");
        if a.status / 100 != 2 || o != "*" && o != r.origin {
            return Err("blocked by CORS policy: preflight was refused".into());
        }
        if !matches!(&r.method[..], "GET" | "HEAD" | "POST")
            && !has(&list("access-control-allow-methods"), &r.method.to_ascii_lowercase())
        {
            return Err(format!("blocked by CORS policy: method {} is not allowed", r.method));
        }
        let l = list("access-control-allow-headers");
        for n in names {
            if n != "content-type" && !has(&l, &n)
                || n == "content-type"
                    && !has(&l, &n)
                    && r.headers.iter().any(|h| h.0.eq_ignore_ascii_case("content-type") && h.1.contains("json"))
            {
                return Err(format!("blocked by CORS policy: header {n} is not allowed"));
            }
        }
        Ok(())
    }
    /// One request and its answer on a pooled or fresh connection.
    fn exchange(
        &self,
        u: &Url,
        r: &Request,
        cross: bool,
        out: Option<(u32, &mpsc::Sender<Msg>)>,
        hops: u32,
    ) -> Result<Response, String> {
        let key = u.origin();
        let full = u.scheme == "http" && proxy(u).is_some();
        let mut h = format!(
            "{} {}{} HTTP/1.1\r\nHost: {}\r\n",
            r.method,
            if full { u.origin() } else { String::new() },
            {
                let mut p = if u.path.is_empty() { "/".to_string() } else { u.path.clone() };
                if let Some(q) = &u.query {
                    p += "?";
                    p += q;
                }
                p
            },
            u.host_port()
        );
        let has = |n: &str| r.headers.iter().any(|x| x.0.eq_ignore_ascii_case(n));
        for (k, v) in &r.headers {
            if k != "x-credentials" && !k.contains(['\r', '\n']) && !v.contains(['\r', '\n']) {
                h += &format!("{k}: {v}\r\n");
            }
        }
        if !has("user-agent") {
            h += &format!("User-Agent: {}\r\n", self.agent);
        }
        if !has("accept") {
            h += "Accept: */*\r\n";
        }
        if !has("accept-language") {
            h += "Accept-Language: en-US,en;q=0.9\r\n";
        }
        h += "Accept-Encoding: gzip, deflate, br\r\n";
        if cross || r.method == "OPTIONS" || !r.origin.is_empty() && !matches!(&r.method[..], "GET" | "HEAD") {
            h += &format!("Origin: {}\r\n", r.origin);
        }
        if r.cookies {
            let c = self.cookies(u, false);
            if !c.is_empty() {
                h += &format!("Cookie: {c}\r\n");
            }
        }
        if !u.user.is_empty() && !has("authorization") {
            h += &format!(
                "Authorization: Basic {}\r\n",
                js::builtins::typed::base64(&unescape(&format!("{}:{}", u.user, u.pass)), false, true)
            );
        }
        if !r.body.is_empty() || matches!(&r.method[..], "POST" | "PUT" | "PATCH") {
            h += &format!("Content-Length: {}\r\n", r.body.len());
        }
        h += "Connection: keep-alive\r\n\r\n";
        let mut msg = h.into_bytes();
        msg.extend(&r.body);
        let mut c;
        let status;
        loop {
            c = match self.sh.pool.lock().unwrap().get_mut(&key).and_then(Vec::pop) {
                Some(c) => c,
                None => connect(u)?,
            };
            match c.io.write(&msg).map_err(|e| e.to_string()).and_then(|_| c.line()) {
                Ok(l) => {
                    status = l;
                    break;
                }
                Err(_) if c.used => continue,
                Err(e) => return Err(e),
            }
        }
        let mut status = status;
        let mut res = Response::default();
        loop {
            let mut p = status.splitn(3, ' ');
            if !p.next().unwrap_or("").starts_with("HTTP/") {
                return Err("not an HTTP answer".into());
            }
            res.status = p.next().and_then(|s| s.parse().ok()).ok_or("bad status line")?;
            res.text = p.next().unwrap_or("").into();
            res.headers.clear();
            loop {
                let l = c.line()?;
                if l.is_empty() {
                    break;
                }
                if let Some((k, v)) = l.split_once(':') {
                    res.headers.push((k.trim().to_ascii_lowercase(), v.trim().into()));
                }
            }
            if res.status / 100 != 1 {
                break;
            }
            status = c.line()?;
        }
        if cross {
            let a = res.header("access-control-allow-origin").unwrap_or("");
            if !(a == r.origin || a == "*" && !(r.cookies && r.headers.iter().any(|h| h.0 == "x-credentials"))) {
                return Err(format!("blocked by CORS policy: {} does not allow {}", u.origin(), r.origin));
            }
        }
        // Redirects are not shown to the page, and compressed bodies are
        // handed over in one piece at the end.
        let live = r.stream
            && !(r.redirect == 0
                && matches!(res.status, 301 | 302 | 303 | 307 | 308)
                && res.header("location").is_some());
        let pieces = live && res.header("content-encoding").is_none();
        if let (true, Some((id, tx))) = (live, out) {
            let mut x = res.clone();
            x.url = u.href();
            x.redirected = hops > 0;
            let _ = tx.send(Msg { id, ev: Event::Head(x) });
            c.io.sock().set_read_timeout(Some(Duration::from_secs(1))).ok();
        }
        let mut put = |b: Vec<u8>, body: &mut Vec<u8>| -> Result<(), String> {
            if let Some((id, tx)) = out {
                if self.sh.dead.lock().unwrap().contains(&id) {
                    return Err("aborted".into());
                }
                if pieces {
                    let _ = tx.send(Msg { id, ev: Event::Chunk(b) });
                    return Ok(());
                }
            }
            if body.len() + b.len() > 1 << 29 {
                return Err("answer too large".into());
            }
            body.extend(b);
            Ok(())
        };
        let mut keep = !res.header("connection").is_some_and(|v| v.eq_ignore_ascii_case("close"));
        let mut body = vec![];
        let more = |c: &mut Conn,
                    n: usize,
                    put: &mut dyn FnMut(Vec<u8>, &mut Vec<u8>) -> Result<(), String>|
         -> Result<Vec<u8>, String> {
            loop {
                match c.some(n) {
                    Err(e)
                        if r.stream
                            && c.pos == c.buf.len()
                            && (e.contains("temporarily") || e.contains("timed out")) =>
                    {
                        put(vec![], &mut vec![])?
                    }
                    x => return x,
                }
            }
        };
        if r.method == "HEAD" || matches!(res.status, 204 | 304) {
        } else if res.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            loop {
                if c.pos == c.buf.len() {
                    let b = more(&mut c, 1, &mut put)?;
                    if b.is_empty() {
                        return Err("connection closed early".into());
                    }
                    c.pos -= 1;
                }
                let l = c.line()?;
                let mut n =
                    usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).map_err(|_| "bad chunk")?;
                if n == 0 {
                    while !c.line()?.is_empty() {}
                    break;
                }
                while n > 0 {
                    let b = more(&mut c, n, &mut put)?;
                    if b.is_empty() {
                        return Err("connection closed early".into());
                    }
                    n -= b.len();
                    put(b, &mut body)?;
                }
                c.line()?;
            }
        } else if let Some(n) = res.header("content-length").and_then(|v| v.parse::<usize>().ok()) {
            body.reserve_exact(n.min(1 << 24));
            let mut n = n;
            while n > 0 {
                let b = more(&mut c, n, &mut put)?;
                if b.is_empty() {
                    return Err("connection closed early".into());
                }
                n -= b.len();
                put(b, &mut body)?;
            }
        } else {
            keep = false;
            loop {
                let b = more(&mut c, usize::MAX >> 1, &mut put)?;
                if b.is_empty() {
                    break;
                }
                put(b, &mut body)?;
            }
        }
        if keep {
            c.used = true;
            c.buf = vec![];
            c.pos = 0;
            let mut p = self.sh.pool.lock().unwrap();
            if p.values().map(Vec::len).sum::<usize>() >= 24 {
                p.clear();
            }
            p.entry(key).or_default().push(c);
        }
        if let Some(e) = res.header("content-encoding").map(|e| e.to_ascii_lowercase()) {
            for e in e.split(',').rev() {
                body = inflate(e.trim(), body)?;
            }
        }
        res.body = body;
        Ok(res)
    }
    /// Closes idle connections; used when a page is left.

    /// Opens a WebSocket. Outgoing frames go through the returned sender: (opcode, payload).
    pub fn websocket(&self, id: u32, url: &Url, protocols: &str, origin: &str) -> mpsc::Sender<(u8, Vec<u8>)> {
        let (tx, rx) = mpsc::channel();
        let (n, u, p, o) = (self.clone(), url.clone(), protocols.to_string(), origin.to_string());
        let _ = std::thread::Builder::new().name("ws".into()).stack_size(512 << 10).spawn(move || {
            let ev = match n.ws(id, &u, &p, &o, rx) {
                Ok((c, r)) => Event::Closed(c, r, true),
                Err(_) => Event::Closed(1006, String::new(), false),
            };
            let _ = n.tx.send(Msg { id, ev });
        });
        tx
    }
    fn ws(
        &self,
        id: u32,
        u: &Url,
        protocols: &str,
        origin: &str,
        rx: mpsc::Receiver<(u8, Vec<u8>)>,
    ) -> Result<(u16, String), String> {
        let mut c = connect(u)?;
        let mut seed = now().to_bits() ^ (id as u64) << 32 | 1;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed.wrapping_mul(0x2545F4914F6CDD1D) >> 32) as u32
        };
        let key =
            js::builtins::typed::base64(&(0..4).flat_map(|_| rnd().to_le_bytes()).collect::<Vec<u8>>(), false, true);
        let hu = Url { scheme: if u.scheme == "wss" { "https" } else { "http" }.into(), ..u.clone() };
        let ck = self.cookies(&hu, false);
        let q = format!("GET {}{} HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nOrigin: {origin}\r\nUser-Agent: {}\r\n{}{}\r\n", u.path, u.query.as_ref().map_or(String::new(), |q| format!("?{q}")), u.host_port(), self.agent, if protocols.is_empty() { String::new() } else { format!("Sec-WebSocket-Protocol: {protocols}\r\n") }, if ck.is_empty() { String::new() } else { format!("Cookie: {ck}\r\n") });
        c.io.write(q.as_bytes()).map_err(|e| e.to_string())?;
        if c.line()?.split(' ').nth(1) != Some("101") {
            return Err("refused".into());
        }
        let mut proto = String::new();
        loop {
            let l = c.line()?;
            if l.is_empty() {
                break;
            }
            if let Some((k, v)) = l.split_once(':') {
                if k.eq_ignore_ascii_case("sec-websocket-protocol") {
                    proto = v.trim().into();
                }
            }
        }
        let _ = self.tx.send(Msg { id, ev: Event::Open(proto) });
        c.io.sock().set_read_timeout(Some(Duration::from_millis(15))).ok();
        let mut frame = |c: &mut Conn, op: u8, b: &[u8]| -> Result<(), String> {
            let mut f = vec![0x80 | op];
            let n = b.len();
            if n < 126 {
                f.push(0x80 | n as u8);
            } else if n < 65536 {
                f.push(0xfe);
                f.extend((n as u16).to_be_bytes());
            } else {
                f.push(0xff);
                f.extend((n as u64).to_be_bytes());
            }
            let m = rnd().to_le_bytes();
            f.extend(m);
            f.extend(b.iter().enumerate().map(|(i, x)| x ^ m[i & 3]));
            c.io.write(&f).map_err(|e| e.to_string())
        };
        let (mut part, mut kind, mut closing) = (vec![], 0u8, false);
        loop {
            loop {
                match rx.try_recv() {
                    Ok((op, b)) => {
                        frame(&mut c, op, &b)?;
                        closing |= op == 8;
                    }
                    Err(mpsc::TryRecvError::Disconnected) if !closing => {
                        frame(&mut c, 8, &[3, 233])?;
                        return Ok((1001, String::new()));
                    }
                    _ => break,
                }
            }
            loop {
                let b = &c.buf[c.pos..];
                if b.len() < 2 {
                    break;
                }
                let (fin, op, l) = (b[0] & 0x80 != 0, b[0] & 15, (b[1] & 127) as usize);
                let (hd, n) = match l {
                    126 if b.len() >= 4 => (4, u16::from_be_bytes([b[2], b[3]]) as usize),
                    127 if b.len() >= 10 => (10, u64::from_be_bytes(b[2..10].try_into().unwrap()) as usize),
                    126 | 127 => break,
                    n => (2, n),
                };
                if n > 1 << 28 {
                    return Err("frame too large".into());
                }
                if b.len() < hd + n {
                    break;
                }
                let d = b[hd..hd + n].to_vec();
                c.pos += hd + n;
                match op {
                    0..=2 => {
                        if op != 0 {
                            kind = op;
                        }
                        part.extend(d);
                        if fin {
                            let v = std::mem::take(&mut part);
                            let _ = self.tx.send(Msg {
                                id,
                                ev: if kind == 1 {
                                    Event::Text(String::from_utf8_lossy(&v).into_owned())
                                } else {
                                    Event::Binary(v)
                                },
                            });
                        }
                    }
                    8 => {
                        if !closing {
                            frame(&mut c, 8, &d)?;
                        }
                        return Ok(if n >= 2 {
                            (u16::from_be_bytes([d[0], d[1]]), String::from_utf8_lossy(&d[2..]).into_owned())
                        } else {
                            (1005, String::new())
                        });
                    }
                    9 => frame(&mut c, 10, &d)?,
                    _ => {}
                }
            }
            match c.fill() {
                Ok(0) => return Err("closed".into()),
                Ok(_) => {}
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
}

/// Turns bytes into text using the BOM, the given label or UTF-8.
pub fn to_text(b: &[u8], label: Option<&str>) -> String {
    if let Some(r) = b.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(r).into_owned();
    }
    let wide = |b: &[u8], le: bool| {
        String::from_utf16_lossy(
            &b.chunks_exact(2)
                .map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
                .collect::<Vec<_>>(),
        )
    };
    if let Some(r) = b.strip_prefix(b"\xff\xfe") {
        return wide(r, true);
    }
    if let Some(r) = b.strip_prefix(b"\xfe\xff") {
        return wide(r, false);
    }
    match label.unwrap_or("").to_ascii_lowercase().as_str() {
        "utf-16" | "utf-16le" => wide(b, true),
        "utf-16be" => wide(b, false),
        "iso-8859-1" | "latin1" | "windows-1252" | "us-ascii" | "ascii" | "cp1252" | "iso-8859-15" => {
            const HI: &str = "€\u{81}‚ƒ„…†‡ˆ‰Š‹Œ\u{8d}Ž\u{8f}\u{90}‘’“”•–—˜™š›œ\u{9d}žŸ";
            let hi: Vec<char> = HI.chars().collect();
            b.iter().map(|c| if (0x80..0xa0).contains(c) { hi[*c as usize - 0x80] } else { *c as char }).collect()
        }
        _ => String::from_utf8_lossy(b).into_owned(),
    }
}
