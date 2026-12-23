//! Command line, headless output and saved profile data.
use crate::net::{Net, Url};
use crate::page::*;
use crate::raster::Surf;
use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;
use std::time::Duration;

pub const HELP: &str = "Usage: browser [options] [URL or file]

Without an output option a window opens. With one, the page is loaded
without a window and the result goes to standard output or a file.

Output (headless):
  --dump-dom             print the page's HTML after its scripts have run
  --dump-text            print the page's visible text
  --screenshot[=FILE]    save a PNG picture (default screenshot.png)
  --full-page            make the picture as tall as the page
  --eval=CODE            run JavaScript in the page and print its value
  --title                print the page title
  --headless             load the page and exit

Page:
  --window-size=W,H      viewport size (default 1280,720; 800,600 headless)
  --scale=N              device pixel ratio (default 1)
  --timeout=MS           longest time to wait for the page (default 15000)
  --wait=MS              keep the page running this long before output
  --dark                 prefer dark colours
  --no-scripts           do not run JavaScript
  --v8                   run page scripts on V8 (builds with --features v8)
  --no-images            do not load images
  --profile=DIR          keep cookies and storage in this folder
  --quiet                hide console messages
  --stats                print timings and memory use
  --help, --version";

pub struct Opts {
    pub url: Option<String>,
    pub size: (f32, f32),
    pub scale: f32,
    pub timeout: u64,
    pub wait: u64,
    pub dark: bool,
    pub scripts: bool,
    pub images: bool,
    pub quiet: bool,
    pub profile: Option<std::path::PathBuf>,
}

/// What was typed as an address: a URL, a file, or words to search for.
pub fn address(s: &str) -> String {
    let s = s.trim();
    if let Some(u) = Url::parse(s, None) {
        if s.contains("://") || matches!(&u.scheme[..], "about" | "data" | "blob" | "file") {
            return u.href();
        }
    }
    if let Ok(p) = std::fs::canonicalize(s) {
        return format!(
            "file://{}",
            crate::sys::path_to_url(&p).replace('%', "%25").replace('#', "%23").replace('?', "%3F").replace(' ', "%20")
        );
    }
    if s.starts_with('/') || cfg!(windows) && crate::sys::is_windows_path(s) {
        return format!("file://{}", crate::sys::path_to_url(std::path::Path::new(s)));
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or("");
    let local =
        host == "localhost" || host.starts_with("localhost:") || host.starts_with("127.") || host.starts_with('[');
    if !s.contains(' ') && (local || host.contains('.')) {
        return format!("{}://{s}", if local { "http" } else { "https" });
    }
    let q: String = s
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("https://duckduckgo.com/html/?q={q}")
}

pub fn env(
    o: &Opts,
    headless: bool,
    log: Box<dyn Fn(&str, &str)>,
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
) -> Rc<Env> {
    let (tx, _) = std::sync::mpsc::channel();
    let e = Env {
        net: Net::new(tx),
        local: Default::default(),
        session: Default::default(),
        log,
        images: o.images,
        scripts: o.scripts,
        dark: Cell::new(o.dark),
        headless,
        screen: (1920, 1080),
        profile: o.profile.clone(),
        dirty: Cell::new(false),
        tabs: Cell::new(1),
        wake,
        own: Default::default(),
        ask: Default::default(),
    };
    if let Some(p) = &e.profile {
        load_profile(&e, p);
    }
    Rc::new(e)
}
pub fn quote(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}
pub fn unquote(s: &str) -> String {
    let mut o = String::new();
    let mut c = s.chars();
    while let Some(x) = c.next() {
        if x != '\\' {
            o.push(x);
            continue;
        }
        o.push(match c.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some(x) => x,
            None => '\\',
        });
    }
    o
}
fn load_profile(e: &Env, p: &std::path::Path) {
    if let Ok(s) = std::fs::read_to_string(p.join("storage")) {
        let mut m = e.local.borrow_mut();
        for l in s.lines() {
            let f: Vec<String> = l.split('\t').map(unquote).collect();
            if let [o, k, v] = &f[..] {
                m.entry(o.clone()).or_default().push((k.clone(), v.clone()));
            }
        }
    }
    if let Ok(s) = std::fs::read_to_string(p.join("cookies")) {
        e.net.load_cookies(&s);
    }
}
/// Writes changed cookies and storage. Private to the user.
pub fn save_profile(e: &Env) {
    let Some(p) = &e.profile else { return };
    if !e.dirty.replace(false) && p.join("cookies").exists() {
        return;
    }
    let _ = std::fs::create_dir_all(p);
    let mut s = String::new();
    for (o, v) in e.local.borrow().iter() {
        for (k, x) in v {
            s += &format!("{}\t{}\t{}\n", quote(o), quote(k), quote(x));
        }
    }
    for (n, t) in [("storage", s), ("cookies", e.net.save_cookies())] {
        let tmp = p.join(format!("{n}.new"));
        let mut f = std::fs::OpenOptions::new();
        f.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            f.mode(0o600);
        }
        if f.open(&tmp).and_then(|mut f| f.write_all(t.as_bytes())).is_ok() {
            let _ = std::fs::rename(&tmp, p.join(n));
        }
    }
}
/// Fetches a file into the user's download folder without replacing others.
pub fn save(n: &crate::net::Net, u: &str) -> Result<String, String> {
    let r =
        n.fetch(&crate::net::Request { method: "GET".into(), url: u.into(), cookies: true, ..Default::default() })?;
    if r.status / 100 != 2 {
        return Err(format!("the server answered {}", r.status));
    }
    let given = r.header("content-disposition").and_then(|d| {
        d.split(';').find_map(|p| p.trim().strip_prefix("filename=").map(|f| f.trim_matches('"').to_string()))
    });
    let name =
        given.unwrap_or_else(|| r.url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").into());
    let name: String = String::from_utf8_lossy(&crate::net::unescape(&name))
        .chars()
        .filter(|c| !c.is_control() && !"/\\:*?\"<>|".contains(*c))
        .take(150)
        .collect();
    let name = name.trim_start_matches('.').trim();
    let name = if name.is_empty() { "download" } else { name };
    let name = &crate::sys::file_name(name)[..];
    let dir = crate::sys::home().ok_or("no home folder")?.join("Downloads");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(a, b)| (a, format!(".{b}")));
    for i in 0..1000 {
        let p = dir.join(if i == 0 { name.to_string() } else { format!("{stem} ({i}){ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(mut f) => {
                std::io::Write::write_all(&mut f, &r.body).map_err(|e| e.to_string())?;
                return Ok(p.display().to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many files with that name".into())
}
pub use crate::sys::memory;
/// Paints the page in bands so that tall pictures need little memory.
pub fn screenshot(t: &mut Tab, scale: f32, full: bool) -> Vec<u8> {
    let (w, h) = t.enter(|_| {
        let p = pg().layout();
        (p.vw, if full { p.tree.h.max(p.vh) } else { p.vh })
    });
    let (w, h) = ((w * scale).round() as i32, (h * scale).round().min(60000.0) as i32);
    let sc = if full { (0.0, 0.0) } else { t.page.scroll };
    let mut next = Some(Surf::new(0, 0, w, 256.min(h)));
    crate::image::encode_png(w as u32, h as u32, &mut |y, o| {
        let mut s = next.take().unwrap();
        s.y = y as i32;
        let bh = 256.min(h - y as i32);
        s.px.truncate((w * bh) as usize);
        s.h = bh;
        s.px.fill(!0);
        let s = t.enter(|_| pg().paint(s, scale, sc, false));
        crate::image::straight(&s.px, o);
        next = Some(s);
    })
}

pub fn main() -> i32 {
    let mut o = Opts {
        url: None,
        size: (0.0, 0.0),
        scale: 1.0,
        timeout: 15000,
        wait: 0,
        dark: false,
        scripts: true,
        images: true,
        quiet: false,
        profile: None,
    };
    let (mut dump, mut text, mut title, mut full, mut headless, mut stats) = (false, false, false, false, false, false);
    let (mut shot, mut code): (Option<String>, Option<String>) = (None, None);
    for a in std::env::args().skip(1) {
        let (k, v) = a.split_once('=').map_or((&a[..], None), |x| (x.0, Some(x.1)));
        let num = || v.and_then(|v| v.parse::<f64>().ok());
        match k {
            "--help" | "-h" => {
                println!("{HELP}");
                return 0;
            }
            "--version" => {
                println!("browser {}", env!("CARGO_PKG_VERSION"));
                return 0;
            }
            "--dump-dom" => dump = true,
            "--dump-text" => text = true,
            "--title" => title = true,
            "--full-page" => full = true,
            "--headless" => headless = true,
            "--stats" => stats = true,
            "--screenshot" => shot = Some(v.unwrap_or("screenshot.png").into()),
            "--eval" => code = v.map(String::from),
            "--window-size" => match v
                .and_then(|v| v.split_once([',', 'x']))
                .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
            {
                Some(s) => o.size = s,
                None => {
                    eprintln!("--window-size needs W,H");
                    return 2;
                }
            },
            "--scale" => o.scale = num().unwrap_or(1.0).clamp(0.25, 8.0) as f32,
            "--timeout" => o.timeout = num().unwrap_or(15000.0) as u64,
            "--wait" => o.wait = num().unwrap_or(0.0) as u64,
            "--dark" => o.dark = true,
            "--no-scripts" => o.scripts = false,
            #[cfg(feature = "v8")]
            "--v8" => crate::v8run::enable(),
            #[cfg(not(feature = "v8"))]
            "--v8" => {
                eprintln!("This build has no V8. Build it with `cargo build --release --features v8`.");
                return 2;
            }
            "--no-images" => o.images = false,
            "--quiet" => o.quiet = true,
            "--profile" => o.profile = v.map(Into::into),
            _ if a.starts_with("--") => {
                eprintln!("Unknown option {a}. See --help.");
                return 2;
            }
            _ => o.url = Some(a),
        }
    }
    headless |= dump || text || title || shot.is_some() || code.is_some();
    if !headless {
        #[cfg(feature = "window")]
        {
            if o.size.0 == 0.0 {
                o.size = (1280.0, 720.0);
            }
            crate::sys::hide_console();
            return crate::window::run(o);
        }
        #[cfg(not(feature = "window"))]
        {
            eprintln!("This build has no window support. Use an output option; see --help.");
            return 2;
        }
    }
    if o.size.0 == 0.0 {
        o.size = (800.0, 600.0);
    }
    let Some(url) = o.url.clone() else {
        eprintln!("An address is needed. See --help.");
        return 2;
    };
    let quiet = o.quiet;
    let env = env(
        &o,
        true,
        Box::new(move |l, s| {
            if !quiet {
                eprintln!("[{l}] {s}");
            }
        }),
        None,
    );
    let start = std::time::Instant::now();
    let mut t = Tab::new(env.clone(), o.size.0, o.size.1, o.scale);
    let ready = start.elapsed();
    let _ = t.open(&address(&url));
    t.settle(Duration::from_millis(o.timeout), Duration::from_millis(if o.wait > 0 { o.wait } else { 60 }));
    let mut st = if t.failed() { 1 } else { 0 };
    let mut out = std::io::stdout().lock();
    let loaded = start.elapsed();
    if let Some(c) = code {
        let r = t.enter(|vm| {
            pg().depth += 1;
            let r = crate::v8run::eval(vm, &c, "--eval");
            pg().depth -= 1;
            let r = r.map(|v| js::gc::RVec::from(vec![v]));
            crate::bind::checkpoint(vm);
            r
        });
        match r {
            Ok(v) => {
                t.settle(Duration::from_millis(o.timeout), Duration::from_millis(30));
                let (s, bad) = t.enter(|vm| crate::bind::show(vm, v[0]));
                if bad {
                    st = 1;
                    eprintln!("{s}");
                } else {
                    let _ = writeln!(out, "{s}");
                }
            }
            Err(e) => {
                st = 1;
                let s = t.enter(|vm| vm.describe_error(e));
                eprintln!("{s}");
            }
        }
    }
    if title {
        let _ = writeln!(out, "{}", crate::node::page_title(&t.page.d));
    }
    if dump {
        let _ = writeln!(out, "{}", t.page.d.outer_html(crate::dom::DOC));
    }
    if text {
        let s = t.enter(|_| {
            let p = pg().layout();
            let b = p.d.body();
            crate::node::inner_text(p, b)
        });
        let _ = writeln!(out, "{s}");
    }
    if let Some(f) = shot {
        let b = screenshot(&mut t, o.scale, full);
        let r = if f == "-" { out.write_all(&b) } else { std::fs::write(&f, b) };
        if let Err(e) = r {
            eprintln!("{f}: {e}");
            st = 1;
        }
    }
    if stats {
        let m = memory();
        eprintln!(
            "ready {:.1} ms, loaded {:.1} ms, done {:.1} ms, peak memory {:.1} MB, now {:.1} MB, {} nodes",
            ready.as_secs_f64() * 1e3,
            loaded.as_secs_f64() * 1e3,
            start.elapsed().as_secs_f64() * 1e3,
            m.0 as f64 / 1024.0,
            m.1 as f64 / 1024.0,
            t.page.d.nodes.len()
        );
    }
    t.close();
    save_profile(&env);
    let _ = out.flush();
    st
}
