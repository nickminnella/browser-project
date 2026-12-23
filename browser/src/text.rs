//! Fonts: discovery, matching, fallback and shaping. Font files are memory
//! mapped, so only the pages that are touched cost memory.
use crate::css::*;
use crate::dom::QuickMap;
use crate::raster::{Mat, Path};
use rustybuzz::ttf_parser as tp;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

enum Bytes {
    Map(#[allow(dead_code)] memmap2::Mmap),
    Own(#[allow(dead_code)] Vec<u8>),
}
pub struct Font {
    face: rustybuzz::Face<'static>,
    _data: Bytes,
    pub upem: f32,
    pub ascent: f32,
    pub descent: f32,
    pub gap: f32,
    pub xh: f32,
    pub id: u32,
    pub color: bool,
    under: (f32, f32),
    /// Average and largest character width.
    pub avg: (f32, f32),
    plans: RefCell<Vec<(rustybuzz::Direction, rustybuzz::Script, Rc<rustybuzz::ShapePlan>)>>,
}
struct Info {
    family: String,
    weight: u16,
    italic: bool,
    path: Rc<std::path::Path>,
    ix: u32,
    var: bool,
}
/// A resolved font request: the chosen font first, then other listed ones.
pub struct Set {
    pub fonts: Vec<Rc<Font>>,
    pub bold: bool,
    pub slant: bool,
    id: u32,
    weight: f32,
    italic: bool,
    more: RefCell<Vec<Rc<Font>>>,
}
pub struct Glyph {
    pub font: u8,
    pub id: u16,
    pub x: f32,
    pub y: f32,
}
/// A shaped word in em units.
pub struct Word {
    pub w: f32,
    pub n: u16,
    pub glyphs: Vec<Glyph>,
}
struct Web {
    family: String,
    weight: (f32, f32),
    italic: bool,
    font: Rc<Font>,
    range: Vec<(u32, u32)>,
}
/// Shaped words by set of fonts and direction. When there are many, those not
/// asked for lately go first.
#[derive(Default)]
struct Words {
    new: QuickMap<(u32, bool), HashMap<Box<str>, Rc<Word>>>,
    old: QuickMap<(u32, bool), HashMap<Box<str>, Rc<Word>>>,
    /// How many are in `new`.
    n: usize,
}
impl Words {
    fn get(&mut self, k: (u32, bool), t: &str) -> Option<Rc<Word>> {
        if let Some(w) = self.new.get(&k).and_then(|m| m.get(t)) {
            return Some(w.clone());
        }
        let (t, w) = self.old.get_mut(&k)?.remove_entry(t)?;
        self.put(k, t, w.clone());
        Some(w)
    }
    fn put(&mut self, k: (u32, bool), t: Box<str>, w: Rc<Word>) {
        if self.n >= 16384 {
            self.old = std::mem::take(&mut self.new);
            self.n = 0;
        }
        self.n += 1;
        self.new.entry(k).or_default().insert(t, w);
    }
}
#[derive(Default)]
struct Db {
    infos: Option<Vec<Info>>,
    open: HashMap<(Rc<std::path::Path>, u32, u16), Rc<Font>>,
    sets: HashMap<(String, u32, bool), Rc<Set>>,
    words: Words,
    web: Vec<Web>,
    next: u32,
    last: Option<(usize, u32, bool, Rc<Set>)>,
    nofb: std::collections::HashSet<char>,
    buf: Option<rustybuzz::UnicodeBuffer>,
}
thread_local! { static DB: RefCell<Db> = RefCell::new(Db::default()); static ID: Cell<u32> = const { Cell::new(0) }; }

fn load(b: Bytes, ix: u32, weight: f32) -> Option<Font> {
    let s: &[u8] = match &b {
        Bytes::Map(m) => m,
        Bytes::Own(v) => v,
    };
    // The slice lives as long as the Font that owns the bytes; both the map
    // and the vector keep a stable address when moved.
    let s: &'static [u8] = unsafe { std::slice::from_raw_parts(s.as_ptr(), s.len()) };
    let mut face = rustybuzz::Face::from_slice(s, ix)?;
    if face.is_variable() {
        face.set_variation(tp::Tag::from_bytes(b"wght"), weight);
    }
    let u = face.units_per_em() as f32;
    let id = ID.with(|i| {
        i.set(i.get() + 1);
        i.get()
    });
    let xh = face.x_height().map_or(0.5, |x| x as f32 / u);
    let um = face.underline_metrics().map_or((-0.1, 0.05), |m| (m.position as f32 / u, m.thickness as f32 / u));
    let bb = face.global_bounding_box();
    let avg = (
        face.raw_face()
            .table(tp::Tag::from_bytes(b"OS/2"))
            .and_then(|t| Some(i16::from_be_bytes([*t.get(2)?, *t.get(3)?])))
            .map_or(0.5, |v| v as f32 / u),
        (bb.x_max as f32 - bb.x_min as f32) / u,
    );
    let color = face.tables().cbdt.is_some() || face.tables().sbix.is_some() || face.tables().colr.is_some();
    Some(Font {
        upem: u,
        ascent: face.ascender() as f32 / u,
        descent: -(face.descender() as f32) / u,
        gap: face.line_gap() as f32 / u,
        xh,
        id,
        color,
        under: um,
        avg,
        plans: Default::default(),
        face,
        _data: b,
    })
}
fn scan() -> Vec<Info> {
    let mut dirs = crate::sys::font_dirs();
    let mut o = vec![];
    while let Some(d) = dirs.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
                continue;
            }
            if !p
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc"))
            {
                continue;
            }
            let Ok(f) = std::fs::File::open(&p) else { continue };
            let Ok(m) = (unsafe { memmap2::Mmap::map(&f) }) else { continue };
            let rp: Rc<std::path::Path> = p.into();
            for ix in 0..tp::fonts_in_collection(&m).unwrap_or(1) {
                let Ok(raw) = tp::RawFace::parse(&m, ix) else { continue };
                let t = |n: &[u8; 4]| raw.table(tp::Tag::from_bytes(n));
                let Some(nt) = t(b"name").and_then(tp::name::Table::parse) else { continue };
                let get = |id: u16| {
                    let all = || nt.names.into_iter().filter(|n| n.name_id == id);
                    all().filter(|n| n.is_unicode()).find_map(|n| n.to_string()).or_else(|| {
                        // Some fonts of macOS have names in Mac Roman only.
                        all()
                            .find(|n| n.platform_id == tp::PlatformId::Macintosh && n.encoding_id == 0)
                            .and_then(|n| std::str::from_utf8(n.name).ok().map(String::from))
                    })
                };
                let Some(fam) = get(16).or_else(|| get(1)) else { continue };
                // The placeholder font of macOS claims to have every character.
                if fam.trim_start_matches('.') == "LastResort" {
                    continue;
                }
                let os = t(b"OS/2");
                let weight = os.filter(|o| o.len() > 6).map_or(400, |o| u16::from_be_bytes([o[4], o[5]]));
                let width = os.filter(|o| o.len() > 8).map_or(5, |o| u16::from_be_bytes([o[6], o[7]]));
                let sel = os.filter(|o| o.len() > 64).map_or(0, |o| u16::from_be_bytes([o[62], o[63]]));
                if width != 5 {
                    continue;
                }
                o.push(Info {
                    family: fam.to_ascii_lowercase(),
                    weight,
                    italic: sel & 1 != 0,
                    path: rp.clone(),
                    ix,
                    var: t(b"fvar").is_some(),
                });
            }
        }
    }
    o
}
fn aliases(f: &str) -> &'static [&'static str] {
    match f {
        "arial" | "helvetica" | "helvetica neue" | "sans-serif" | "nimbus sans" | "arimo" => {
            &["liberation sans", "arimo", "arial", "helvetica", "dejavu sans", "noto sans"]
        }
        "times new roman" | "times" | "serif" | "tinos" => {
            &["liberation serif", "tinos", "times new roman", "times", "dejavu serif", "noto serif"]
        }
        "georgia" => &["gelasio", "dejavu serif", "liberation serif"],
        "courier new" | "courier" | "cousine" => &["liberation mono", "cousine", "courier new"],
        "monospace" | "ui-monospace" => &["dejavu sans mono", "liberation mono", "menlo", "consolas", "courier new"],
        "calibri" => &["carlito"],
        "cambria" => &["caladea"],
        "verdana" | "tahoma" => &["dejavu sans"],
        "system-ui" | "ui-sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
            &["segoe ui", "system font", ".sf ns", "helvetica neue", "inter", "dejavu sans", "liberation sans"]
        }
        "cursive" | "fantasy" => &["comic sans ms", "dejavu sans", "liberation sans"],
        "emoji" => &["noto color emoji", "apple color emoji", "segoe ui emoji"],
        _ => &[],
    }
}
impl Db {
    fn infos(&mut self) -> &Vec<Info> {
        self.infos.get_or_insert_with(scan)
    }
    fn open(&mut self, i: usize, w: f32) -> Option<Rc<Font>> {
        let n = &self.infos.as_ref()?[i];
        let k = (n.path.clone(), n.ix, if n.var { w as u16 } else { 0 });
        if let Some(f) = self.open.get(&k) {
            return Some(f.clone());
        }
        let f = std::fs::File::open(&n.path).ok()?;
        let m = unsafe { memmap2::Mmap::map(&f) }.ok()?;
        #[cfg(unix)]
        let _ = m.advise(memmap2::Advice::Random);
        let r = Rc::new(load(Bytes::Map(m), n.ix, w)?);
        self.open.insert(k, r.clone());
        Some(r)
    }
    /// Closest face of a family, with synthetic bold and slant flags.
    fn family(&mut self, f: &str, w: f32, it: bool) -> Option<(Rc<Font>, bool, bool)> {
        let web: Option<(Rc<Font>, bool, bool)> = self
            .web
            .iter()
            .filter(|x| x.family == f)
            .min_by_key(|x| {
                let d = if w < x.weight.0 {
                    x.weight.0 - w
                } else if w > x.weight.1 {
                    w - x.weight.1
                } else {
                    0.0
                };
                (d as i32, (x.italic != it) as i32)
            })
            .map(|x| (x.font.clone(), w >= 600.0 && x.weight.1 < 600.0, it && !x.italic));
        if web.is_some() {
            return web;
        }
        let v = self.infos();
        let i = (0..v.len()).filter(|i| v[*i].family == f).min_by_key(|i| {
            let n = &v[*i];
            let d = if n.var {
                0
            } else {
                (n.weight as i32 - w as i32).abs() * 2
                    + if w > 500.0 { (w as i32 > n.weight as i32) as i32 } else { (n.weight as i32 > w as i32) as i32 }
            };
            d + (n.italic != it) as i32 * 10000
        })?;
        let (b, s) = (w >= 600.0 && v[i].weight < 600 && !v[i].var, it && !v[i].italic);
        Some((self.open(i, w)?, b, s))
    }
}
/// Registers a downloaded font for a family.
pub fn add_web(family: &str, weight: (f32, f32), italic: bool, data: Vec<u8>, range: Vec<(u32, u32)>) -> bool {
    let Some(data) = crate::woff::unpack(data) else { return false };
    let Some(f) = load(Bytes::Own(data), 0, weight.0.max(400.0).min(weight.1)) else { return false };
    DB.with(|d| {
        let mut d = d.borrow_mut();
        d.web.push(Web { family: family.to_ascii_lowercase(), weight, italic, font: Rc::new(f), range });
        d.sets.clear();
        d.words = Words::default();
        d.last = None;
    });
    true
}
pub fn clear_web() {
    DB.with(|d| {
        let mut d = d.borrow_mut();
        if !d.web.is_empty() {
            d.web.clear();
            d.sets.clear();
            d.words = Words::default();
            d.last = None;
        }
    });
}
/// Every family some style asked for.
pub fn wanted() -> std::collections::HashSet<String> {
    DB.with(|d| d.borrow().sets.keys().flat_map(|k| k.0.split(',').map(String::from)).collect())
}
/// Frees the shaped-word cache.
pub fn trim() {
    DB.with(|d| {
        let mut d = d.borrow_mut();
        d.words = Words::default();
    });
}
/// The fonts a style asks for.
pub fn set(s: &Style) -> Rc<Set> {
    let fam = s.m(P::FontFamily);
    let (w, it) = (s.n(P::FontWeight), s.k(P::FontStyle) != K::Normal);
    let ptr = fam.map_or(0, |t| t.as_ptr() as usize);
    DB.with(|d| {
        let mut d = d.borrow_mut();
        if let Some(l) = &d.last {
            if l.0 == ptr && l.1 == w as u32 && l.2 == it && ptr != 0 {
                return l.3.clone();
            }
        }
        let names: Vec<String> = fam
            .map(|t| {
                commas(t)
                    .map(|n| {
                        n.iter()
                            .map(|k| match k {
                                Tk::Str(s) => s.to_string(),
                                Tk::Id(n) => n.s().into(),
                                _ => String::new(),
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                            .to_ascii_lowercase()
                    })
                    .collect()
            })
            .unwrap_or_else(|| vec!["serif".into()]);
        let key = (names.join(","), w as u32, it);
        let r = if let Some(s) = d.sets.get(&key) {
            s.clone()
        } else {
            let mut v: Vec<Rc<Font>> = vec![];
            let mut syn = (false, false);
            let mut push = |x: (Rc<Font>, bool, bool)| {
                if v.is_empty() {
                    syn = (x.1, x.2);
                }
                if !v.iter().any(|f| f.id == x.0.id) {
                    v.push(x.0);
                }
            };
            for n in names.iter().map(|s| s.as_str()).chain(["serif"]) {
                let subs: Vec<(Rc<Font>, bool, bool)> = d
                    .web
                    .iter()
                    .filter(|x| {
                        x.family == n && !x.range.is_empty() && x.italic == it && w >= x.weight.0 && w <= x.weight.1
                    })
                    .map(|x| (x.font.clone(), false, false))
                    .collect();
                for x in subs {
                    push(x);
                }
                if let Some(x) = d.family(n, w, it) {
                    push(x);
                } else {
                    for a in aliases(n) {
                        if let Some(x) = d.family(a, w, it) {
                            push(x);
                            break;
                        }
                    }
                }
            }
            // No usual font is installed: take any, so that text still shows.
            if v.is_empty() {
                let plain = d.infos().iter().find(|i| !i.family.contains("emoji")).map(|i| i.family.clone());
                if let Some((f, b, s)) = plain.and_then(|n| d.family(&n, w, it)) {
                    v.push(f);
                    syn = (b, s);
                }
            }
            d.next += 1;
            let s = Rc::new(Set {
                fonts: v,
                bold: syn.0,
                slant: syn.1,
                id: d.next,
                weight: w,
                italic: it,
                more: Default::default(),
            });
            d.sets.insert(key, s.clone());
            s
        };
        d.last = Some((ptr, w as u32, it, r.clone()));
        r
    })
}
impl Set {
    pub fn font(&self, i: u8) -> Option<Rc<Font>> {
        let n = self.fonts.len();
        if (i as usize) < n {
            Some(self.fonts[i as usize].clone())
        } else {
            self.more.borrow().get(i as usize - n).cloned()
        }
    }
    pub fn main(&self) -> Option<&Rc<Font>> {
        self.fonts.first()
    }
    pub fn metrics(&self, em: f32) -> (f32, f32, f32) {
        match self.fonts.first() {
            Some(f) => ((f.ascent * em).round(), (f.descent * em).round(), (f.gap * em).round()),
            None => (em.round(), 0.0, 0.0),
        }
    }
    /// Underline offset below the baseline and thickness.
    pub fn underline(&self, em: f32) -> (f32, f32) {
        self.fonts.first().map_or((em * 0.1, 1.0), |f| (-f.under.0 * em, (f.under.1 * em).max(1.0)))
    }
    fn pick(&self, c: char, d: &mut Db) -> u8 {
        for (i, f) in self.fonts.iter().enumerate() {
            if f.has(c) {
                return i as u8;
            }
        }
        for (i, f) in self.more.borrow().iter().enumerate() {
            if f.has(c) {
                return (self.fonts.len() + i) as u8;
            }
        }
        if d.nofb.contains(&c) || c.is_control() {
            return 0;
        }
        // System fallback: emoji first for pictographs, then anything that
        // covers the character.
        d.infos();
        let emoji = c as u32 >= 0x1f000
            || matches!(c as u32, 0x2600..=0x27bf | 0x2b00..=0x2bff | 0x231a..=0x231b | 0x23e9..=0x23fa);
        let n = d.infos.as_ref().unwrap().len();
        let rank = |f: &str| {
            if emoji && f.contains("emoji") {
                0
            } else if f.contains("emoji") {
                9
            } else if f.starts_with("noto sans") {
                1
            } else if f.contains("ipa") || f.contains("wenquanyi") {
                2
            } else if f.starts_with("dejavu sans") {
                1
            } else {
                5
            }
        };
        let mut o: Vec<(i32, i32, usize)> = (0..n)
            .map(|i| {
                let f = &d.infos.as_ref().unwrap()[i];
                (
                    rank(&f.family),
                    (f.weight as i32 - self.weight as i32).abs() + (f.italic != self.italic) as i32 * 500,
                    i,
                )
            })
            .collect();
        o.sort();
        let mut seen = String::new();
        for (_, _, i) in o {
            let f = d.infos.as_ref().unwrap()[i].family.clone();
            if f == seen {
                continue;
            }
            if let Some(x) = d.open(i, self.weight) {
                if x.has(c) {
                    let mut m = self.more.borrow_mut();
                    m.push(x);
                    return (self.fonts.len() + m.len() - 1) as u8;
                }
            }
            seen = f;
        }
        d.nofb.insert(c);
        0
    }
}
impl Font {
    /// How to shape text of a script. Working that out takes longer than most
    /// words do.
    fn plan(&self, dir: rustybuzz::Direction, script: rustybuzz::Script) -> Rc<rustybuzz::ShapePlan> {
        let mut l = self.plans.borrow_mut();
        if let Some(p) = l.iter().find(|p| p.0 == dir && p.1 == script) {
            return p.2.clone();
        }
        let p = Rc::new(rustybuzz::ShapePlan::new(&self.face, dir, Some(script), None, &[]));
        l.push((dir, script, p.clone()));
        p
    }
    pub fn has(&self, c: char) -> bool {
        self.face.glyph_index(c).is_some_and(|g| g.0 != 0)
    }
    pub fn outline(&self, g: u16, p: &mut Path) -> bool {
        struct B<'a>(&'a mut Path);
        impl tp::OutlineBuilder for B<'_> {
            fn move_to(&mut self, x: f32, y: f32) {
                self.0.move_to(x, -y)
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.0.line_to(x, -y)
            }
            fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
                self.0.quad_to(a, -b, x, -y)
            }
            fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
                self.0.cubic_to(a, -b, c, -d, x, -y)
            }
            fn close(&mut self) {
                self.0.close()
            }
        }
        self.face.outline_glyph(tp::GlyphId(g), &mut B(p)).is_some()
    }
    /// The coloured shapes of a glyph, bottom first, in font units. Gradients
    /// are reduced to their average colour.
    pub fn layers(&self, g: u16, text: Color) -> Option<Vec<(Path, Color)>> {
        struct L<'a> {
            f: &'a Font,
            cur: Path,
            at: Vec<Mat>,
            out: Vec<(Path, Color)>,
        }
        impl L<'_> {
            fn mean(&mut self, i: impl Iterator<Item = tp::colr::ColorStop>) {
                let (mut s, mut n) = ([0.0; 4], 0.0);
                for c in i {
                    let c = c.color;
                    for (s, v) in s.iter_mut().zip([c.red, c.green, c.blue, c.alpha]) {
                        *s += v as f32 / 255.0;
                    }
                    n += 1.0;
                }
                if n > 0.0 {
                    self.out.push((self.cur.clone(), Color::f(s[0] / n, s[1] / n, s[2] / n, s[3] / n)));
                }
            }
        }
        impl<'a> tp::colr::Painter<'a> for L<'a> {
            fn outline_glyph(&mut self, g: tp::GlyphId) {
                let mut p = Path::default();
                self.f.outline(g.0, &mut p);
                self.cur = p.map(self.at.last().unwrap());
            }
            fn paint(&mut self, p: tp::colr::Paint<'a>) {
                let v = self.f.face.variation_coordinates();
                match p {
                    tp::colr::Paint::Solid(c) => {
                        self.out.push((self.cur.clone(), Color::new(c.red, c.green, c.blue, c.alpha)))
                    }
                    tp::colr::Paint::LinearGradient(g) => self.mean(g.stops(0, v)),
                    tp::colr::Paint::RadialGradient(g) => self.mean(g.stops(0, v)),
                    tp::colr::Paint::SweepGradient(g) => self.mean(g.stops(0, v)),
                }
            }
            fn push_transform(&mut self, t: tp::Transform) {
                // Font units go up, paths go down.
                let m = self.at.last().unwrap().mul(&Mat([t.a, -t.b, -t.c, t.d, t.e, -t.f]));
                self.at.push(m);
            }
            fn pop_transform(&mut self) {
                self.at.pop();
            }
            fn push_clip(&mut self) {}
            fn push_clip_box(&mut self, _: tp::colr::ClipBox) {}
            fn pop_clip(&mut self) {}
            fn push_layer(&mut self, _: tp::colr::CompositeMode) {}
            fn pop_layer(&mut self) {}
        }
        let [red, green, blue, alpha] = text.rgba();
        let mut l = L { f: self, cur: Path::default(), at: vec![Mat::ID], out: vec![] };
        self.face.paint_color_glyph(tp::GlyphId(g), 0, tp::RgbaColor { red, green, blue, alpha }, &mut l)?;
        Some(l.out)
    }
    /// Bitmap glyph as PNG bytes with its size in pixels per em and offsets.
    pub fn bitmap(&self, g: u16, px: u16) -> Option<(&[u8], f32, f32, f32)> {
        let r = self.face.glyph_raster_image(tp::GlyphId(g), px)?;
        Some((r.data, r.pixels_per_em as f32, r.x as f32, r.y as f32))
    }
}
/// Shapes a word (or any run without line breaks).
pub fn shape(set: &Rc<Set>, t: &str, rtl: bool) -> Rc<Word> {
    DB.with(|d| {
        let mut d = d.borrow_mut();
        let key = (set.id, rtl);
        if let Some(w) = d.words.get(key, t) {
            return w;
        }
        let mut w = Word { w: 0.0, n: 0, glyphs: vec![] };
        let cs: Vec<(usize, char)> = t.char_indices().collect();
        w.n = cs.len().min(65535) as u16;
        // Pieces that one font can show, in reading order.
        let mut ps: Vec<(usize, usize, u8)> = vec![];
        if !set.fonts.is_empty() {
            let mut i = 0;
            while i < cs.len() {
                let f = set.pick(cs[i].1, &mut d);
                let mut j = i + 1;
                while j < cs.len() {
                    let c = cs[j].1;
                    if !matches!(c as u32, 0x200d | 0xfe00..=0xfe0f | 0x300..=0x36f | 0x1f3fb..=0x1f3ff)
                        && !(j > 0 && cs[j - 1].1 == '\u{200d}')
                        && (if f == 0 {
                            !set.fonts[0].has(c) && set.pick(c, &mut d) != 0
                        } else {
                            set.pick(c, &mut d) != f
                        })
                    {
                        break;
                    }
                    j += 1;
                }
                ps.push((cs[i].0, cs.get(j).map_or(t.len(), |x| x.0), f));
                i = j;
            }
            if rtl {
                ps.reverse();
            }
            for (a, b, f) in ps {
                let font = set.font(f).unwrap();
                let mut buf = d.buf.take().unwrap_or_default();
                buf.push_str(&t[a..b]);
                buf.guess_segment_properties();
                if rtl {
                    buf.set_direction(rustybuzz::Direction::RightToLeft);
                }
                let out = rustybuzz::shape_with_plan(&font.face, &font.plan(buf.direction(), buf.script()), buf);
                let mut x = w.w;
                for (g, p) in out.glyph_infos().iter().zip(out.glyph_positions()) {
                    let c = t[a + g.cluster as usize..].chars().next().unwrap_or(' ');
                    let zero = matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\n' | '\r')
                        || c < ' ';
                    let adv = if zero { 0.0 } else { p.x_advance as f32 / font.upem };
                    if !zero && !matches!(c, ' ' | '\u{a0}') || adv > 0.0 {
                        w.glyphs.push(Glyph {
                            font: f,
                            id: g.glyph_id as u16,
                            x: x + p.x_offset as f32 / font.upem,
                            y: -(p.y_offset as f32) / font.upem,
                        });
                    }
                    x += adv;
                }
                w.w = x;
                d.buf = Some(out.clear());
            }
        }
        w.glyphs.shrink_to_fit();
        let w = Rc::new(w);
        d.words.put(key, t.into(), w.clone());
        w
    })
}
/// Text measurement for one style.
#[derive(Clone)]
pub struct Tx {
    pub set: Rc<Set>,
    pub em: f32,
    pub ls: f32,
    pub ws: f32,
    pub rtl: bool,
}
impl Tx {
    pub fn new(s: &Style) -> Tx {
        let em = s.em();
        Tx {
            set: set(s),
            em,
            ls: s.l(P::LetterSpacing).or0(em),
            ws: s.l(P::WordSpacing).or0(em),
            rtl: s.k(P::Direction) == K::Rtl,
        }
    }
    pub fn width(&self, t: &str) -> f32 {
        let mut w = 0.0;
        for p in pieces(t) {
            if p == " " {
                w += self.space();
            } else {
                let r = shape(&self.set, p, false);
                w += r.w * self.em + self.ls * r.n as f32;
            }
        }
        w
    }
    pub fn space(&self) -> f32 {
        shape(&self.set, " ", false).w * self.em + self.ls + self.ws
    }
    /// Where a caret before byte `i` of a line of text stands.
    pub fn caret(&self, t: &str, i: usize) -> f32 {
        let Some(r) = order(t, self.rtl) else { return self.width(&t[..i]) };
        let mut x = 0.0;
        for (r, rtl) in r {
            let w = self.width(&t[r.clone()]);
            if r.contains(&i) || i == r.end && i == t.len() {
                let q = self.width(&t[r.start..i]);
                return x + if rtl { w - q } else { q };
            }
            x += w;
        }
        x
    }
    /// Horizontal ranges that show the bytes from `a` to `b`.
    pub fn ranges(&self, t: &str, a: usize, b: usize) -> Vec<(f32, f32)> {
        let Some(l) = order(t, self.rtl) else { return vec![(self.width(&t[..a]), self.width(&t[..b]))] };
        let (mut x, mut o) = (0.0, vec![]);
        for (r, rtl) in l {
            let w = self.width(&t[r.clone()]);
            let (p, q) = (a.max(r.start), b.min(r.end));
            if p < q {
                let (p, q) = (self.width(&t[r.start..p]), self.width(&t[r.start..q]));
                o.push(if rtl { (x + w - q, x + w - p) } else { (x + p, x + q) });
            }
            x += w;
        }
        o
    }
    /// Byte offset closest to `x` within the text.
    pub fn hit(&self, t: &str, x: f32) -> usize {
        let Some(l) = order(t, self.rtl) else { return self.hit_run(t, x) };
        let mut x0 = 0.0;
        let n = l.len();
        for (i, (r, rtl)) in l.into_iter().enumerate() {
            let s = &t[r.clone()];
            let w = self.width(s);
            if x < x0 + w || i + 1 == n {
                let x = x - x0;
                return r.start + self.hit_run(s, if rtl { w - x } else { x });
            }
            x0 += w;
        }
        0
    }
    /// The same for text of one direction, from left to right.
    pub fn hit_run(&self, t: &str, x: f32) -> usize {
        let mut last = (0, 0.0);
        for (i, _) in t.char_indices().skip(1).map(|c| (c.0, ())).chain([(t.len(), ())]) {
            let w = self.width(&t[..i]);
            if w >= x {
                return if x - last.1 < w - x { last.0 } else { i };
            }
            last = (i, w);
        }
        t.len()
    }
}
/// Whether the character is written from right to left, or starts a part that
/// is. Most text is decided by the first comparison.
#[inline]
pub fn is_rtl(c: char) -> bool {
    c >= '\u{590}'
        && matches!(c as u32, 0x590..=0x8ff | 0x200f | 0x202b | 0x202e | 0x2067 | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff)
}
pub fn has_rtl(t: &str) -> bool {
    // These all start with one of a few bytes in UTF-8.
    t.bytes().any(|b| b >= 0xd6) && t.chars().any(is_rtl)
}
/// Direction of the first letter that has one; true for right-to-left.
pub fn first_strong(t: &str) -> Option<bool> {
    use unicode_bidi::BidiClass::*;
    t.chars().find_map(|c| match unicode_bidi::bidi_class(c) {
        L => Some(false),
        R | AL => Some(true),
        _ => None,
    })
}
/// The parts of a line in the order they are shown, each with its direction.
/// None if everything runs from left to right.
pub fn order(t: &str, rtl: bool) -> Option<Vec<(std::ops::Range<usize>, bool)>> {
    if !rtl && !has_rtl(t) {
        return None;
    }
    let base = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
    let b = unicode_bidi::BidiInfo::new(t, Some(base));
    let mut o = vec![];
    for p in &b.paragraphs {
        let (l, r) = b.visual_runs(p, p.range.clone());
        o.extend(r.into_iter().map(|r| (r.clone(), l[r.start].is_rtl())));
    }
    Some(o)
}
/// Words and spaces in the order they are shown.
pub fn shown(t: &str, rtl: bool) -> Vec<(&str, bool)> {
    let Some(l) = order(t, rtl) else { return pieces(t).map(|p| (p, false)).collect() };
    let mut o = vec![];
    for (r, rtl) in l {
        let n = o.len();
        o.extend(pieces(&t[r]).map(|p| (p, rtl)));
        if rtl {
            o[n..].reverse();
        }
    }
    o
}
/// Splits text so that each space stands alone; keeps the word cache small.
pub fn pieces(t: &str) -> impl Iterator<Item = &str> {
    let mut r = t;
    std::iter::from_fn(move || {
        if r.is_empty() {
            return None;
        }
        let e = if r.starts_with(' ') { 1 } else { r.find(' ').unwrap_or(r.len()) };
        let (a, b) = r.split_at(e);
        r = b;
        Some(a)
    })
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::tp;

    struct Skip;
    impl tp::OutlineBuilder for Skip {
        fn move_to(&mut self, _: f32, _: f32) {}
        fn line_to(&mut self, _: f32, _: f32) {}
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
        fn close(&mut self) {}
    }

    /// Its letters have more variation tuples than fit on the stack.
    #[test]
    fn system_font_letters_have_outlines() {
        let data = std::fs::read("/System/Library/Fonts/SFNS.ttf").unwrap();
        let mut face = tp::Face::parse(&data, 0).unwrap();
        face.set_variation(tp::Tag::from_bytes(b"wght"), 500.0);
        for c in "aG7".chars() {
            let g = face.glyph_index(c).unwrap();
            assert!(face.outline_glyph(g, &mut Skip).is_some(), "no outline for {c}");
        }
    }
}
