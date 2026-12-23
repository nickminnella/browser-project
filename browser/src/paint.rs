//! Painting and hit testing. The box tree is walked in stacking order for
//! every band of pixels; there is no retained display list.
use crate::css::*;
use crate::dom::*;
use crate::layout::*;
use crate::raster::*;
use crate::style::Styler;
use crate::text::{self, Tx};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Parses a transform list; percentages refer to the box.
pub fn transform_of(t: &[Tk], w: f32, h: f32) -> Mat {
    let mut m = Mat::ID;
    let len = |k: Option<&Tk>, b: f32| -> f32 { k.map_or(0.0, |k| plain(k, b)) };
    for k in t {
        let Some((n, a)) = k.func() else { continue };
        let v: Vec<&Tk> = commas(a).filter_map(|x| x.first()).collect();
        let f = |i: usize, d: f32| {
            v.get(i).map_or(d, |k| match k {
                Tk::Num(n) | Tk::Dim(n, _) => *n,
                Tk::Pct(p) => p / 100.0,
                _ => d,
            })
        };
        let x = match n {
            "translate" | "translate3d" => Mat::shift(len(v.first().copied(), w), len(v.get(1).copied(), h)),
            "translatex" => Mat::shift(len(v.first().copied(), w), 0.0),
            "translatey" => Mat::shift(0.0, len(v.first().copied(), h)),
            "scale" | "scale3d" => Mat::scale(f(0, 1.0), if n == "scale3d" { f(1, 1.0) } else { f(1, f(0, 1.0)) }),
            "scalex" => Mat::scale(f(0, 1.0), 1.0),
            "scaley" => Mat::scale(1.0, f(0, 1.0)),
            "rotate" | "rotatez" => Mat::rotate(f(0, 0.0)),
            "rotate3d" => {
                if f(2, 0.0) != 0.0 {
                    Mat::rotate(f(3, 0.0))
                } else if f(0, 0.0) != 0.0 {
                    Mat::scale(1.0, f(3, 0.0).to_radians().cos())
                } else {
                    Mat::scale(f(3, 0.0).to_radians().cos(), 1.0)
                }
            }
            "rotatex" => Mat::scale(1.0, f(0, 0.0).to_radians().cos()),
            "rotatey" => Mat::scale(f(0, 0.0).to_radians().cos(), 1.0),
            "skew" => Mat([1.0, f(1, 0.0).to_radians().tan(), f(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0]),
            "skewx" => Mat([1.0, 0.0, f(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0]),
            "skewy" => Mat([1.0, f(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            "matrix" => Mat([f(0, 1.0), f(1, 0.0), f(2, 0.0), f(3, 1.0), f(4, 0.0), f(5, 0.0)]),
            "matrix3d" => Mat([f(0, 1.0), f(1, 0.0), f(4, 0.0), f(5, 1.0), f(12, 0.0), f(13, 0.0)]),
            _ => Mat::ID,
        };
        m = m.mul(&x);
    }
    m
}
/// A token as pixels against a percentage base.
pub fn plain(k: &Tk, b: f32) -> f32 {
    match k {
        Tk::Num(n) | Tk::Dim(n, _) => *n,
        Tk::Pct(p) => p * b / 100.0,
        k => (Ctx { em: 16.0, rem: 16.0, vw: 0.0, vh: 0.0, lh: 0.0 }).len(k).map_or(0.0, |l| l.or0(b)),
    }
}
pub fn matrix_css(t: &Toks, _s: &Style) -> String {
    if t.first().is_some_and(|k| k.id() == "none") {
        return "none".into();
    }
    let m = transform_of(t, 0.0, 0.0).0;
    format!(
        "matrix({})",
        m.iter()
            .map(|v| {
                let r = (*v as f64 * 1e6).round() / 1e6;
                format!("{}", if r == 0.0 { 0.0 } else { r })
            })
            .collect::<Vec<_>>()
            .join(", ")
    )
}
/// The complete transform of a box about its origin.
pub fn box_matrix(s: &Style, w: f32, h: f32) -> Mat {
    let o = s.m(P::TransformOrigin).map_or((w / 2.0, h / 2.0), |t| position(t, w, h, 0.0, 0.0));
    let mut m = Mat::shift(o.0, o.1);
    if let Some(t) = s.some(P::Translate) {
        m = m.mul(&Mat::shift(plain(&t[0], w), t.get(1).map_or(0.0, |k| plain(k, h))));
    }
    if let Some(t) = s.some(P::Rotate) {
        if let Some(Tk::Dim(a, _)) = t.last() {
            m = m.mul(&Mat::rotate(*a));
        }
    }
    if let Some(t) = s.some(P::Scale) {
        let f = |k: &Tk| if let Tk::Pct(p) = k { p / 100.0 } else { plain(k, 0.0) };
        let a = f(&t[0]);
        m = m.mul(&Mat::scale(a, t.get(1).map_or(a, f)));
    }
    if let Some(t) = s.some(P::Transform) {
        m = m.mul(&transform_of(t, w, h));
    }
    m.mul(&Mat::shift(-o.0, -o.1))
}
/// Resolves a `background-position`-like value for an object of size (iw, ih).
pub fn position(t: &[Tk], w: f32, h: f32, iw: f32, ih: f32) -> (f32, f32) {
    let (mut x, mut y) = (None, None);
    let mut i = 0;
    let n = t.len();
    while i < n {
        let id = t[i].id();
        let next = t.get(i + 1).filter(|k| k.id().is_empty() && n > 2);
        match id {
            "left" => {
                x = Some(next.map_or(0.0, |k| plain(k, w - iw)));
                if next.is_some() {
                    i += 1;
                }
            }
            "right" => {
                x = Some(w - iw - next.map_or(0.0, |k| plain(k, w - iw)));
                if next.is_some() {
                    i += 1;
                }
            }
            "top" => {
                y = Some(next.map_or(0.0, |k| plain(k, h - ih)));
                if next.is_some() {
                    i += 1;
                }
            }
            "bottom" => {
                y = Some(h - ih - next.map_or(0.0, |k| plain(k, h - ih)));
                if next.is_some() {
                    i += 1;
                }
            }
            "center" => {
                if x.is_none() && !(i == 0 && t.get(1).is_some_and(|k| matches!(k.id(), "left" | "right"))) {
                    x = Some((w - iw) / 2.0)
                } else {
                    y = Some((h - ih) / 2.0)
                }
            }
            _ => {
                if x.is_none() && i == 0 || x.is_none() && y.is_none() {
                    x = Some(plain(&t[i], w - iw))
                } else {
                    y = Some(plain(&t[i], h - ih))
                }
            }
        }
        i += 1;
    }
    (x.unwrap_or((w - iw) / 2.0), y.unwrap_or((h - ih) / 2.0))
}
/// Builds a gradient for a box; the matrix maps box space to itself.
pub fn gradient(k: &Tk, r: Rect, cur: Color) -> Option<Grad> {
    let (n, a) = k.func()?;
    let rep = n.contains("repeating");
    let mut parts: Vec<&[Tk]> = commas(a).collect();
    let col = |t: &[Tk]| t.iter().find_map(color).map(|c| if c == Color::CURRENT { cur } else { c });
    let mut head: &[Tk] = &[];
    if parts.first().is_some_and(|p| col(p).is_none()) {
        head = parts.remove(0);
    }
    let (w, h) = (r.w, r.h);
    let pos = |h0: &[Tk]| -> (f32, f32) {
        match h0.iter().position(|k| k.id() == "at") {
            Some(i) => {
                let p = position(&h0[i + 1..], w, h, 0.0, 0.0);
                (r.x + p.0, r.y + p.1)
            }
            None => (r.x + w / 2.0, r.y + h / 2.0),
        }
    };
    let webkit = n.starts_with("-webkit-") || n.starts_with("-moz-");
    let (shape, len) = if n.ends_with("linear-gradient") {
        let mut ang = 180.0f32;
        if let Some(Tk::Dim(d, Unit::Deg)) = head.first() {
            ang = if webkit { 90.0 - d } else { *d };
        } else if !head.is_empty() {
            let has = |s: &str| head.iter().any(|k| k.id() == s) != (webkit && false);
            let (mut x, mut y) = (has("right") as i32 - has("left") as i32, has("bottom") as i32 - has("top") as i32);
            if webkit {
                x = -x;
                y = -y;
            }
            ang = match (x, y) {
                (0, -1) => 0.0,
                (1, 0) => 90.0,
                (0, 1) => 180.0,
                (-1, 0) => 270.0,
                (x, y) => {
                    let b = (h as f64).atan2(w as f64).to_degrees() as f32;
                    match (x, y) {
                        (1, -1) => b.mul_add(-1.0, 90.0).mul_add(-1.0, 90.0).max(0.0),
                        (1, 1) => 180.0 - b,
                        (-1, 1) => 180.0 + b,
                        _ => 360.0 - b,
                    }
                }
            };
        }
        let (s, c) = ang.to_radians().sin_cos();
        let l = (w * s).abs() + (h * c).abs();
        let (dx, dy) = (s * l, -c * l);
        (Shape::Linear { x0: r.x + w / 2.0 - dx / 2.0, y0: r.y + h / 2.0 - dy / 2.0, dx, dy, l2: (l * l).max(1e-6) }, l)
    } else if n.ends_with("radial-gradient") {
        let (cx, cy) = pos(head);
        let at = head.iter().position(|k| k.id() == "at").unwrap_or(head.len());
        let hd = &head[..at];
        let lens: Vec<f32> = hd
            .iter()
            .enumerate()
            .filter(|x| x.1.id().is_empty())
            .map(|(i, k)| plain(k, if i == 0 { w } else { h }))
            .collect();
        let (dx0, dx1, dy0, dy1) = ((cx - r.x).abs(), (r.x + w - cx).abs(), (cy - r.y).abs(), (r.y + h - cy).abs());
        let circle = hd.iter().any(|k| k.id() == "circle") || lens.len() == 1;
        let (rx, ry) = if !lens.is_empty() {
            (lens[0], *lens.get(1).unwrap_or(&lens[0]))
        } else {
            let kw = hd.iter().map(|k| k.id()).find(|s| s.contains('-')).unwrap_or("farthest-corner");
            let (fx, fy, nx, ny) = (dx0.max(dx1), dy0.max(dy1), dx0.min(dx1), dy0.min(dy1));
            match (kw, circle) {
                ("closest-side", true) => (nx.min(ny), nx.min(ny)),
                ("closest-side", _) => (nx, ny),
                ("farthest-side", true) => (fx.max(fy), fx.max(fy)),
                ("farthest-side", _) => (fx, fy),
                ("closest-corner", true) => (nx.hypot(ny), nx.hypot(ny)),
                ("closest-corner", _) => (nx * 1.41421, ny * 1.41421),
                (_, true) => (fx.hypot(fy), fx.hypot(fy)),
                _ => (fx * 1.41421, fy * 1.41421),
            }
        };
        (Shape::Radial { cx, cy, rx: rx.max(0.01), ry: ry.max(0.01) }, rx)
    } else if n.ends_with("conic-gradient") {
        let (cx, cy) = pos(head);
        let a = head.iter().position(|k| k.id() == "from").and_then(|i| head.get(i + 1)).map_or(0.0, |k| plain(k, 0.0));
        (Shape::Conic { cx, cy, a }, 360.0)
    } else {
        return None;
    };
    let mut st: Vec<(Option<f32>, Option<Color>)> = vec![];
    for p in parts {
        let c = col(p);
        let ps: Vec<f32> = p
            .iter()
            .filter(|k| color(k).is_none())
            .map(|k| match k {
                Tk::Pct(p) => p / 100.0,
                k => plain(k, len) / len.max(1e-6),
            })
            .collect();
        if ps.is_empty() {
            st.push((None, c));
        }
        for q in ps {
            st.push((Some(q), c));
        }
    }
    // A lone position is a midpoint hint; treat it as an averaged stop.
    for i in 0..st.len() {
        if st[i].1.is_none() {
            if let (Some(Some(a)), Some(Some(b))) = (i.checked_sub(1).map(|j| st[j].1), st.get(i + 1).map(|x| x.1)) {
                st[i].1 = Some(a.mix(b, 0.5));
            }
        }
    }
    let k = st.len();
    if k == 0 {
        return None;
    }
    if st[0].0.is_none() {
        st[0].0 = Some(0.0);
    }
    if st[k - 1].0.is_none() {
        st[k - 1].0 = Some(1.0);
    }
    let mut hi = f32::NEG_INFINITY;
    for s in st.iter_mut() {
        if let Some(p) = &mut s.0 {
            *p = p.max(hi);
            hi = *p;
        }
    }
    let mut i = 1;
    while i < k {
        if st[i].0.is_none() {
            let j = (i..k).find(|j| st[*j].0.is_some()).unwrap();
            let (a, b) = (st[i - 1].0.unwrap(), st[j].0.unwrap());
            for q in i..j {
                st[q].0 = Some(a + (b - a) * (q - i + 1) as f32 / (j - i + 1) as f32);
            }
            i = j;
        }
        i += 1;
    }
    Some(Grad::new(shape, st.into_iter().filter_map(|s| Some((s.0?, s.1?))).collect(), rep, false))
}

/// A picture in the size it is shown in, unless it has that size already or is
/// too large to keep.
fn shrunk(b: &Rc<Bitmap>, m: &Mat, d: Rect) -> Option<Rc<Bitmap>> {
    let n = d.w as f64 * d.h as f64;
    if m.is_shift() || d.empty() || n > (SHRUNK_MAX / 2) as f64 {
        return None;
    }
    let m = Mat::shift(-d.x, -d.y).mul(m);
    let key = (Rc::as_ptr(b) as usize, m.0[0].to_bits(), m.0[3].to_bits(), m.0[4].to_bits(), m.0[5].to_bits());
    SHRUNK.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(k) = s.0.get(&key).filter(|k| (k.1.w, k.1.h) == (d.w as u32, d.h as u32)) {
            return Some(k.1.clone());
        }
        let mut sf = Surf::new(0, 0, d.w as i32, d.h as i32);
        let a = sf.area();
        sf.rect(a, &Src::Img(b, m.inv()?, false, false, true), &Clip { r: a, masks: vec![] }, K::Normal);
        if s.1 + sf.px.len() > SHRUNK_MAX {
            *s = Default::default();
        }
        s.1 += sf.px.len();
        let k = Rc::new(Bitmap { w: sf.w as u32, h: sf.h as u32, px: sf.px });
        // The original is kept as well, so that its address stays its own.
        s.0.insert(key, (b.clone(), k.clone()));
        Some(k)
    })
}

type GlyphKey = (u32, u16, u32, u8, bool);
thread_local! { static GLYPHS: RefCell<HashMap<GlyphKey, Option<Rc<Mask>>>> = RefCell::new(HashMap::new()); static EMOJI: RefCell<HashMap<(u32, u16), Option<(Rc<Bitmap>, f32, f32, f32)>>> = RefCell::new(HashMap::new()); }
/// Pictures in the size they are shown in, by address, width, height and how
/// far they are off the pixel grid. The last number is how many pixels all have.
type Shrunk = (QuickMap<(usize, u32, u32, u32, u32), (Rc<Bitmap>, Rc<Bitmap>)>, usize);
thread_local! { static SHRUNK: RefCell<Shrunk> = RefCell::default(); }
const SHRUNK_MAX: usize = 4 << 20;
/// Blurred shadows, which boxes of one style share, and how many bytes all have.
type Shadows = (HashMap<ShadowKey, Rc<ShadowTile>>, usize);
thread_local! { static SHADOWS: RefCell<Shadows> = RefCell::default(); }
const SHADOWS_MAX: usize = 2 << 20;

pub fn trim() {
    SHRUNK.with(|s| *s.borrow_mut() = Default::default());
    SHADOWS.with(|s| *s.borrow_mut() = Default::default());
    GLYPHS.with(|g| *g.borrow_mut() = HashMap::new());
    EMOJI.with(|g| *g.borrow_mut() = HashMap::new());
}
/// The picture of a shadow, unless it is too large to keep.
fn shadow_tile(k: &ShadowKey) -> Option<Rc<ShadowTile>> {
    if k.size() > SHADOWS_MAX / 4 {
        return None;
    }
    SHADOWS.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(t) = s.0.get(k) {
            return Some(t.clone());
        }
        let t = Rc::new(ShadowTile::new(k)?);
        if s.1 + t.size() > SHADOWS_MAX {
            *s = Default::default();
        }
        s.1 += t.size();
        s.0.insert(k.clone(), t.clone());
        Some(t)
    })
}
/// Draws text with its baseline at (x, y) under a transform.
pub fn draw_text(sf: &mut Surf, tx: &Tx, t: &str, x: f32, y: f32, extra: f32, src: &Src, m: &Mat, clip: &Clip) -> f32 {
    let mut x = x;
    match text::order(t, tx.rtl) {
        None => x = draw_run(sf, tx, t, false, x, y, extra, src, m, clip),
        Some(l) => {
            for (r, rtl) in l {
                x = draw_run(sf, tx, &t[r], rtl, x, y, extra, src, m, clip);
            }
        }
    }
    x
}
/// The font of the controls on audio and video.
fn control_font(s: &Style) -> Tx {
    let mut t = Tx::new(s);
    t.em = 13.0;
    t
}
/// Draws text of one direction.
#[allow(clippy::too_many_arguments)]
pub fn draw_run(
    sf: &mut Surf,
    tx: &Tx,
    t: &str,
    rtl: bool,
    x: f32,
    y: f32,
    extra: f32,
    src: &Src,
    m: &Mat,
    clip: &Clip,
) -> f32 {
    let em = tx.em;
    let mut x = x;
    let mut l = text::pieces(t);
    let mut rev = if rtl { text::pieces(t).collect() } else { vec![] };
    while let Some(p) = if rtl { rev.pop() } else { l.next() } {
        if p == " " {
            x += tx.space() + extra;
            continue;
        }
        let w = text::shape(&tx.set, p, rtl);
        let mut n = 0.0;
        for g in &w.glyphs {
            let gx = x + g.x * em + n * tx.ls;
            n += 1.0;
            let gy = y + g.y * em;
            let Some(f) = tx.set.font(g.font) else { continue };
            glyph(sf, &f, g.id, em, gx, gy, src, m, clip, tx.set.bold && g.font == 0, tx.set.slant && g.font == 0);
        }
        x += w.w * em + tx.ls * w.n as f32;
    }
    x
}
fn glyph(
    sf: &mut Surf,
    f: &Rc<text::Font>,
    id: u16,
    em: f32,
    x: f32,
    y: f32,
    src: &Src,
    m: &Mat,
    clip: &Clip,
    bold: bool,
    slant: bool,
) {
    let sc = m.0[0];
    let (dx, dy) = m.at(x, y);
    let px = em * sc.abs().max(m.0[1].abs());
    // Reject glyphs outside the clip early.
    let r = Rect::new(dx - px * 2.0, dy - px * 2.0, px * 5.0, px * 4.0).cut(clip.r);
    if r.empty() {
        return;
    }
    if f.color {
        let b = EMOJI.with(|c| {
            c.borrow_mut()
                .entry((f.id, id))
                .or_insert_with(|| {
                    let (d, ppem, ox, oy) = f.bitmap(id, 128)?;
                    let b = crate::image::decode_png(d)?;
                    Some((Rc::new(b), ppem, ox, oy))
                })
                .clone()
        });
        if let Some((b, ppem, ox, oy)) = b {
            let k = em / ppem;
            let mm = m.mul(&Mat::shift(x + ox * k, y - (oy + b.h as f32) * k)).mul(&Mat::scale(k, k));
            if let Some(inv) = mm.inv() {
                let p = Path::rect(Rect::new(0.0, 0.0, b.w as f32, b.h as f32)).map(&mm);
                sf.fill(&p, false, &Src::Img(&b, inv, false, false, true), clip, K::Normal);
            }
            return;
        }
        let text = if let Src::Solid(c) = src { *c } else { Color::BLACK };
        if let Some(l) = f.layers(id, text) {
            let k = em / f.upem;
            let mm = m.mul(&Mat::shift(x, y)).mul(&Mat::scale(k, k));
            for (p, c) in l {
                sf.fill(&p.map(&mm), false, &Src::Solid(c), clip, K::Normal);
            }
            return;
        }
    }
    let k = em / f.upem;
    let path = |mm: Mat| -> Option<Path> {
        let mut p = Path::default();
        if !f.outline(id, &mut p) {
            return None;
        }
        let sl = if slant { Mat([1.0, 0.0, -0.21, 1.0, 0.0, 0.0]) } else { Mat::ID };
        let mut p2 = p.map(&mm.mul(&Mat::scale(k, k)).mul(&sl));
        if bold {
            let s = p2.clone().stroke(px / 24.0, K::Butt, K::Miter, 4.0, &[], 0.0, 1.0);
            p2.append(&s);
        }
        Some(p2)
    };
    if m.axis() && m.0[0] == m.0[3] && px < 100.0 && px > 0.5 {
        let fx = ((dx - dx.floor()) * 4.0).round() as i32;
        let (ix, sub) = if fx == 4 { (dx.floor() as i32 + 1, 0) } else { (dx.floor() as i32, fx) };
        let iy = dy.round() as i32;
        let key = (f.id, id, px.to_bits(), sub as u8 | (slant as u8) << 4, bold);
        let mk = GLYPHS.with(|g| {
            let mut g = g.borrow_mut();
            if let Some(v) = g.get(&key) {
                return v.clone();
            }
            if g.len() > 3000 {
                g.clear();
            }
            let v = path(Mat([sc, 0.0, 0.0, sc, sub as f32 / 4.0, 0.0])).and_then(|p| {
                let b = p.bounds().grow(1.0);
                let mut s = Surf { x: b.x.floor() as i32, y: b.y.floor() as i32, ..Surf::new(0, 0, 0, 0) };
                s.w = b.w.ceil() as i32 + 2;
                s.h = b.h.ceil() as i32 + 2;
                let a = s.area();
                s.cover(&p, false, a).map(Rc::new)
            });
            g.insert(key, v.clone());
            v
        });
        if let Some(mk) = mk {
            sf.glyph(&mk, ix, iy, src, clip);
        }
        return;
    }
    if let Some(p) = path(m.mul(&Mat::shift(x, y))) {
        sf.fill(&p, false, src, clip, K::Normal);
    }
}
impl Surf {
    fn glyph(&mut self, m: &Mask, dx: i32, dy: i32, s: &Src, clip: &Clip) {
        let r = Rect::new((m.x + dx) as f32, (m.y + dy) as f32, m.w as f32, m.h as f32);
        if r.cut(clip.r).cut(self.area()).empty() {
            return;
        }
        // Fast path: solid colour, no masks.
        if let (Src::Solid(c), true) = (s, clip.masks.is_empty()) {
            let c = pre(*c);
            let a = clip.r.cut(self.area());
            let (cx0, cy0, cx1, cy1) =
                (a.x.round() as i32, a.y.round() as i32, (a.x + a.w).round() as i32, (a.y + a.h).round() as i32);
            for y in (m.y + dy).max(cy0)..(m.y + dy + m.h).min(cy1) {
                let src = &m.a[((y - m.y - dy) * m.w) as usize..][..m.w as usize];
                for x in (m.x + dx).max(cx0)..(m.x + dx + m.w).min(cx1) {
                    let v = src[(x - m.x - dx) as usize] as u32;
                    if v == 0 {
                        continue;
                    }
                    let a = v + (v >> 7);
                    let q = (((c & 0xff00ff) * a >> 8) & 0xff00ff) | (((c >> 8 & 0xff00ff) * a) & 0xff00ff00);
                    let d = &mut self.px[((y - self.y) * self.w + x - self.x) as usize];
                    *d = over(q, *d);
                }
            }
            return;
        }
        let k = Mask { x: m.x + dx, y: m.y + dy, w: m.w, h: m.h, a: m.a.clone() };
        self.mask(&k, s, clip, K::Normal);
    }
}
pub fn radii(s: &Style, w: f32, h: f32) -> [(f32, f32); 4] {
    let mut r = [P::RadiusTL, P::RadiusTR, P::RadiusBR, P::RadiusBL].map(|p| {
        let l = s.l(p);
        (l.or0(w).max(0.0), l.or0(h).max(0.0))
    });
    let f = [w / (r[0].0 + r[1].0), w / (r[3].0 + r[2].0), h / (r[0].1 + r[3].1), h / (r[1].1 + r[2].1)]
        .into_iter()
        .filter(|v| v.is_finite())
        .fold(1.0, f32::min);
    if f < 1.0 {
        for c in &mut r {
            c.0 *= f;
            c.1 *= f;
        }
    }
    r
}
fn shrink(r: &[(f32, f32); 4], t: f32, rt: f32, b: f32, l: f32) -> [(f32, f32); 4] {
    let g = |c: (f32, f32), x: f32, y: f32| {
        let v = ((c.0 - x).max(0.0), (c.1 - y).max(0.0));
        if v.0 == 0.0 || v.1 == 0.0 {
            (0.0, 0.0)
        } else {
            v
        }
    };
    [g(r[0], l, t), g(r[1], rt, t), g(r[2], rt, b), g(r[3], l, b)]
}

/// Clips and scroll offsets that apply to children by position type.
#[derive(Clone)]
struct Cx {
    m: Mat,
    clip: Clip,
    abs: Clip,
    aoff: (f32, f32),
    fix: Clip,
    foff: (f32, f32),
}
struct Sc {
    z: i32,
    b: Bid,
    cx: Cx,
    own: bool,
}
pub struct Hit {
    pub x: f32,
    pub y: f32,
    pub node: Id,
    pub text: Option<(Id, usize)>,
    pub local: (f32, f32),
}
pub struct Painter<'a> {
    pub d: &'a Dom,
    pub st: &'a Styler,
    pub t: &'a Tree,
    pub sf: Surf,
    pub scale: f32,
    pub scroll: (f32, f32),
    pub hit: Option<Hit>,
    pub caret: bool,
    pub images: &'a dyn Fn(&str) -> Option<Rc<crate::image::Image>>,
}

impl<'a> Painter<'a> {
    pub fn run(&mut self) {
        let k = self.scale;
        let m = Mat([k, 0.0, 0.0, k, -self.scroll.0 * k, -self.scroll.1 * k]);
        let clip = Clip {
            r: if self.hit.is_some() { Rect::new(-1e6, -1e6, 2e6, 2e6) } else { self.sf.area() },
            masks: vec![],
        };
        if self.t.b.len() < 3 {
            return;
        }
        // The root's (or body's) background covers the whole canvas.
        let h = self.t.b[1].kids.first().copied().unwrap_or(0);
        if h == 0 {
            return;
        }
        if self.hit.is_none() {
            let mut src = h;
            let hs = &self.t.b[h as usize].style;
            if hs.c(P::BackgroundColor).a() == 0 && hs.some(P::BackgroundImage).is_none() {
                if let Some(b) =
                    self.t.b[h as usize].kids.iter().find(|k| self.d.tag(self.t.b[**k as usize].node) == "body")
                {
                    src = *b;
                }
            }
            let s = self.t.b[src as usize].style.clone();
            let (w, hh) = (self.t.w.max(self.st.media.w), self.t.h.max(self.t.b[h as usize].h));
            let c = s.c(P::BackgroundColor);
            if c.a() > 0 {
                let a = self.sf.area();
                self.sf.rect(a, &Src::Solid(c), &clip, K::Normal);
            }
            if s.some(P::BackgroundImage).is_some() {
                let r = &self.t.b[h as usize];
                self.images_of(
                    &s,
                    Rect::new(0.0, 0.0, w, hh),
                    Rect::new(r.x, r.y, r.w, r.h),
                    &[(0.0, 0.0); 4],
                    &m,
                    &clip,
                );
            }
        } else if let Some(x) = &mut self.hit {
            x.node = self.d.html();
        }
        let cx = Cx { m, clip: clip.clone(), abs: clip.clone(), aoff: self.scroll, fix: clip, foff: self.scroll };
        let c0 = Cx { aoff: (0.0, 0.0), ..cx };
        self.context(1, &c0, true);
    }
    fn b(&self, b: Bid) -> &'a LBox {
        &self.t.b[b as usize]
    }
    fn visible(&self, r: Rect, m: &Mat, clip: &Clip) -> bool {
        if let Some(h) = &self.hit {
            let p = m.rect(r);
            return p.grow(1.0).has(h.x, h.y) && clip.r.has(h.x, h.y);
        }
        let p = m.rect(r);
        p.x < clip.r.x + clip.r.w
            && p.x + p.w > clip.r.x
            && p.y < clip.r.y + clip.r.h
            && p.y + p.h > clip.r.y
            && clip.r.w > 0.0
            && clip.r.h > 0.0
    }
    /// Paints one stacking context (or a positioned box with z-index auto).
    fn context(&mut self, b: Bid, cx: &Cx, own: bool) {
        let x = self.b(b);
        let s = x.style.clone();
        let mut cx = cx.clone();
        let root = b == 1;
        cx.m = cx.m.mul(&Mat::shift(x.x, x.y));
        if s.k(P::Position) == K::Sticky {
            let o = sticky(self.d, self.t, b, self.scroll, (self.st.media.w, self.vh()));
            cx.m = cx.m.mul(&Mat::shift(o.0, o.1));
        }
        if s.transformed() {
            cx.m = cx.m.mul(&box_matrix(&s, x.w, x.h));
            if cx.m.inv().is_none() {
                return;
            }
        }
        if !root && !self.visible(x.ink, &cx.m, &cx.clip) && self.st.sheets.len() > 0 && !self.has_fixed(b) {
            return;
        }
        if let Some(t) = s.some(P::ClipPath) {
            if let Some((p, eo)) = self.clip_path(t, x) {
                let c = self.path_clip(&p.map(&cx.m), eo, &cx.clip);
                match c {
                    Some(c) => cx.clip = c,
                    None => return,
                }
            }
        }
        let op = s.n(P::Opacity);
        let filt = s.some(P::Filter).cloned();
        let mode = s.k(P::BlendMode);
        let mask = s.some(P::MaskImage).cloned();
        let group = self.hit.is_none() && (op < 1.0 || filt.is_some() || mode != K::Normal || mask.is_some());
        if op <= 0.0 && self.hit.is_none() {
            return;
        }
        if let Some(t) = s.some(P::BackdropFilter) {
            if self.hit.is_none() {
                let r = Rect::new(0.0, 0.0, x.w, x.h);
                let dr = cx.m.rect(r).cut(cx.clip.r).cut(self.sf.area());
                if !dr.empty() {
                    let mut l = self.copy_area(dr);
                    filter(&mut l, t, cx.m.zoom(), s.c(P::Color));
                    let p = Path::round(r, &radii(&s, x.w, x.h)).map(&cx.m);
                    if let Some(c) = self.path_clip(&p, false, &cx.clip) {
                        let sf = &mut self.sf;
                        sf.draw(&l, 1.0, &c, K::Normal);
                    }
                }
            }
        }
        if !group {
            return self.content(b, &cx, own);
        }
        // Draw into a layer, then composite.
        let pad = filt.as_ref().map_or(0.0, |t| blur_extent(t) * cx.m.zoom());
        let area = cx.m.rect(x.ink).grow(pad).cut(cx.clip.r.grow(pad));
        if area.empty() {
            return;
        }
        let l =
            Surf::new(area.x.floor() as i32, area.y.floor() as i32, area.w.ceil() as i32 + 1, area.h.ceil() as i32 + 1);
        let old = std::mem::replace(&mut self.sf, l);
        let clip = std::mem::replace(&mut cx.clip, Clip { r: self.sf.area(), masks: vec![] });
        cx.abs = cx.clip.clone();
        cx.fix = cx.clip.clone();
        self.content(b, &cx, own);
        let mut l = std::mem::replace(&mut self.sf, old);
        if let Some(t) = &filt {
            filter(&mut l, t, cx.m.zoom(), s.c(P::Color));
        }
        if let Some(t) = &mask {
            let mut k = Surf::new(l.x, l.y, l.w, l.h);
            std::mem::swap(&mut k, &mut self.sf);
            let st = {
                let mut q = (*s).clone();
                q.set_m(P::BackgroundImage, t.clone());
                q
            };
            let c = Clip { r: self.sf.area(), masks: vec![] };
            let r = Rect::new(0.0, 0.0, x.w, x.h);
            self.images_of(&st, r, r, &[(0.0, 0.0); 4], &cx.m, &c);
            std::mem::swap(&mut k, &mut self.sf);
            for (p, q) in l.px.iter_mut().zip(&k.px) {
                let a = q >> 24;
                let v = p.to_le_bytes().map(|c| (c as u32 * a / 255) as u8);
                *p = u32::from_le_bytes(v);
            }
        }
        self.sf.draw(&l, op, &clip, mode);
    }
    fn vh(&self) -> f32 {
        self.st.media.h
    }
    fn has_fixed(&self, b: Bid) -> bool {
        let x = self.b(b);
        x.kids.iter().any(|k| {
            let q = self.b(*k);
            q.style.k(P::Position) == K::Fixed || self.has_fixed(*k)
        })
    }
    fn copy_area(&self, r: Rect) -> Surf {
        let (x0, y0) = (r.x.floor() as i32, r.y.floor() as i32);
        let mut l = Surf::new(x0, y0, r.w.ceil() as i32 + 1, r.h.ceil() as i32 + 1);
        for y in 0..l.h {
            for x in 0..l.w {
                let (sx, sy) = (x + x0 - self.sf.x, y + y0 - self.sf.y);
                if sx >= 0 && sy >= 0 && sx < self.sf.w && sy < self.sf.h {
                    l.px[(y * l.w + x) as usize] = self.sf.px[(sy * self.sf.w + sx) as usize];
                }
            }
        }
        l
    }
    fn path_clip(&mut self, p: &Path, eo: bool, c: &Clip) -> Option<Clip> {
        if let Some(h) = &self.hit {
            return if point_in(p, h.x, h.y, eo) { Some(c.clone()) } else { None };
        }
        let m = self.sf.cover(p, eo, c.r)?;
        let mut masks = c.masks.clone();
        let r = Rect::new(m.x as f32, m.y as f32, m.w as f32, m.h as f32).cut(c.r);
        masks.push(Rc::new(m));
        Some(Clip { r, masks })
    }
    /// `own` is false for boxes whose positioned descendants were handed to the
    /// context around them.
    fn content(&mut self, b: Bid, cx: &Cx, own: bool) {
        let x = self.b(b);
        if b != 1 && x.kind != Kind::Inline {
            self.decorate(b, cx);
        }
        let inner = self.inner(b, cx);
        let mut list: Vec<Sc> = vec![];
        if own {
            self.collect(b, &inner, &mut list);
        }
        list.sort_by_key(|s| s.z);
        let n = list.partition_point(|s| s.z < 0);
        for s in &list[..n] {
            self.context(s.b, &s.cx, s.own);
        }
        if x.kind == Kind::Inline {
            // A positioned inline box paints only its own pieces.
            let u = up(&self.t.b, b);
            let mut c = cx.clone();
            c.m = c.m.mul(&Mat::shift(-x.x, -x.y));
            self.frags(u, &c, Some(b));
        } else {
            self.blocks(b, &inner);
            self.floats(b, &inner);
            self.inlines(b, &inner);
        }
        for s in &list[n..] {
            self.context(s.b, &s.cx, s.own);
        }
        self.outline(b, cx);
        self.scrollbars(b, cx);
    }
    /// Context for the children of a box: overflow clip and scrolling.
    fn inner(&mut self, b: Bid, cx: &Cx) -> Cx {
        let x = self.b(b);
        let s = &x.style;
        let mut c = cx.clone();
        if b == 1 {
            return c;
        }
        let clips =
            s.clips() && x.kind != Kind::Inline && !(self.is_root_scroller(b)) || matches!(x.kind, Kind::Replaced);
        if s.positioned() || s.transformed() {
            c.abs = c.clip.clone();
            c.aoff = (0.0, 0.0);
        }
        if clips {
            let q = [s.border(0), s.border(1), s.border(2), s.border(3)];
            let r = Rect::new(q[3], q[0], x.w - q[1] - q[3], x.h - q[0] - q[2]);
            let rd = shrink(&radii(s, x.w, x.h), q[0], q[1], q[2], q[3]);
            let round = rd.iter().any(|r| r.0 > 0.0);
            if !round && c.m.axis() {
                let d = c.m.rect(r);
                c.clip.r = c.clip.r.cut(snap(d));
                if let Some(h) = &self.hit {
                    if !c.clip.r.has(h.x, h.y) {
                        c.clip.r.w = 0.0;
                    }
                }
            } else {
                let p = Path::round(r, &rd).map(&c.m);
                match self.path_clip(&p, false, &c.clip) {
                    Some(k) => c.clip = k,
                    None => c.clip.r = Rect::new(0.0, 0.0, 0.0, 0.0),
                }
            }
            let o = self.d.ex(x.node).map_or((0.0, 0.0), |e| e.scroll);
            if x.pseudo == 0 && !x.anon {
                c.m = c.m.mul(&Mat::shift(-o.0, -o.1));
            }
            if s.positioned() || s.transformed() {
                c.abs = c.clip.clone();
            } else {
                c.aoff.0 += o.0;
                c.aoff.1 += o.1;
            }
            c.foff.0 += o.0;
            c.foff.1 += o.1;
        }
        if s.transformed() {
            c.fix = c.clip.clone();
            c.foff = (0.0, 0.0);
        }
        c
    }
    fn is_root_scroller(&self, b: Bid) -> bool {
        let n = self.b(b).node;
        n == self.d.html()
            || self.d.tag(n) == "body"
                && self.b(b).parent != 0
                && self.t.b[self.b(b).parent as usize].node == self.d.html()
                && !self.t.b[self.b(b).parent as usize].style.clips()
    }
    /// Finds stacking contexts and positioned boxes below `b`.
    fn collect(&mut self, b: Bid, cx: &Cx, o: &mut Vec<Sc>) {
        for k in &self.b(b).kids {
            let x = self.b(*k);
            if matches!(x.kind, Kind::Text | Kind::Br | Kind::Col) {
                continue;
            }
            let s = &x.style;
            if s.positioned() || s.stacking() {
                let mut c = cx.clone();
                match s.k(P::Position) {
                    K::Absolute => {
                        c.clip = cx.abs.clone();
                        c.m = c.m.mul(&Mat::shift(cx.aoff.0, cx.aoff.1));
                    }
                    K::Fixed => {
                        c.clip = cx.fix.clone();
                        c.m = c.m.mul(&Mat::shift(cx.foff.0, cx.foff.1));
                    }
                    _ => {}
                }
                let z = s.n(P::ZIndex);
                let auto = z.is_nan() || !s.positioned() && !matches!(self.b(x.parent).kind, Kind::Flex | Kind::Grid);
                let own = s.stacking();
                o.push(Sc { z: if auto { 0 } else { z as i32 }, b: *k, cx: c, own });
                // Without a context of its own, descendants join this list.
                if !own {
                    let mut c = o.last().unwrap().cx.clone();
                    c.m = if x.kind == Kind::Inline { c.m } else { c.m.mul(&Mat::shift(x.x, x.y)) };
                    let i = self.inner(*k, &c);
                    let at = o.len();
                    self.collect(*k, &i, o);
                    let _ = at;
                }
                continue;
            }
            if !self.visible_deep(x, cx) {
                continue;
            }
            if x.kind == Kind::Inline {
                self.collect(*k, cx, o);
                continue;
            }
            let mut c = cx.clone();
            c.m = c.m.mul(&Mat::shift(x.x, x.y));
            let i = self.inner(*k, &c);
            self.collect(*k, &i, o);
        }
    }
    fn visible_deep(&self, x: &LBox, cx: &Cx) -> bool {
        x.kind == Kind::Inline
            || self.visible(Rect::new(x.ink.x + x.x, x.ink.y + x.y, x.ink.w, x.ink.h), &cx.m, &cx.clip)
            || self.fixed_below(x)
            || x.kids.iter().any(|k| self.b(*k).style.out_of_flow())
    }
    fn fixed_below(&self, x: &LBox) -> bool {
        x.kids.len() < 200
            && self.st.media.h > 0.0
            && x.kids.iter().any(|k| {
                let q = self.b(*k);
                q.style.k(P::Position) == K::Fixed || self.fixed_below(q)
            })
    }
    fn skip(&self, x: &LBox) -> bool {
        matches!(x.kind, Kind::Text | Kind::Br | Kind::Col | Kind::Inline) || x.style.positioned() || x.style.stacking()
    }
    fn blocks(&mut self, b: Bid, cx: &Cx) {
        for k in &self.b(b).kids {
            let x = self.b(*k);
            if x.kind == Kind::Inline {
                continue;
            }
            if self.skip(x) || x.style.k(P::Float) != K::None || x.inline {
                continue;
            }
            if !self.visible(Rect::new(x.ink.x + x.x, x.ink.y + x.y, x.ink.w, x.ink.h), &cx.m, &cx.clip) {
                continue;
            }
            let mut c = cx.clone();
            c.m = c.m.mul(&Mat::shift(x.x, x.y));
            self.decorate(*k, &c);
            if matches!(x.kind, Kind::Flex | Kind::Grid) || x.kind == Kind::Replaced {
                continue;
            }
            let i = self.inner(*k, &c);
            self.blocks(*k, &i);
        }
        if self.b(b).kind == Kind::Table && self.b(b).col.is_some() && self.hit.is_none() {
            self.grid_lines(b, cx);
        }
    }
    /// Draws the shared borders of a table with collapsed borders.
    fn grid_lines(&mut self, b: Bid, cx: &Cx) {
        for k in &self.b(b).kids {
            let x = self.b(*k);
            let mut c = cx.clone();
            c.m = c.m.mul(&Mat::shift(x.x, x.y));
            if matches!(x.kind, Kind::Group | Kind::Row) {
                self.grid_lines(*k, &c);
                continue;
            }
            let (Kind::Cell, Some(e)) = (x.kind, &x.col) else { continue };
            if x.style.k(P::Visibility) != K::Visible {
                continue;
            }
            // A cell draws its right and bottom lines, and the others only at
            // the table's edge, so that nothing is drawn twice.
            for (i, q) in e.iter().enumerate() {
                if q.w <= 0.0 || q.k == K::None || q.k == K::Hidden || q.c.a() == 0 || !q.draw {
                    continue;
                }
                let (l, r) = (e[3].w / 2.0, e[1].w / 2.0);
                let h = q.w / 2.0;
                let a = match i {
                    0 => Rect::new(-l, -h, x.w + l + r, q.w),
                    1 => Rect::new(x.w - h, 0.0, q.w, x.h),
                    2 => Rect::new(-l, x.h - h, x.w + l + r, q.w),
                    _ => Rect::new(-h, 0.0, q.w, x.h),
                };
                let d = c.m.rect(a);
                let d =
                    Rect::new((d.x + 0.01).round(), (d.y + 0.01).round(), d.w.round().max(1.0), d.h.round().max(1.0));
                let flat = i % 2 == 0;
                let t = if flat { d.h } else { d.w };
                let src = Src::Solid(q.c);
                match q.k {
                    K::Double if t >= 3.0 => {
                        let n = (t / 3.0).round();
                        for o in [0.0, t - n] {
                            let p =
                                if flat { Rect::new(d.x, d.y + o, d.w, n) } else { Rect::new(d.x + o, d.y, n, d.h) };
                            self.sf.rect(p, &src, &c.clip, K::Normal);
                        }
                    }
                    K::Dashed | K::Dotted => {
                        let n = if q.k == K::Dotted { t } else { t * 2.0 };
                        let len = if flat { d.w } else { d.h };
                        let m = ((len + n) / (2.0 * n)).round().max(1.0);
                        let step = if m > 1.0 { (len - n) / (m - 1.0) } else { 0.0 };
                        for j in 0..m as i32 {
                            let o = (j as f32 * step).round();
                            let p = if flat { Rect::new(d.x + o, d.y, n, t) } else { Rect::new(d.x, d.y + o, t, n) };
                            self.sf.rect(p, &src, &c.clip, K::Normal);
                        }
                    }
                    _ => self.sf.rect(d, &src, &c.clip, K::Normal),
                }
            }
        }
    }
    fn floats(&mut self, b: Bid, cx: &Cx) {
        for k in &self.b(b).kids {
            let x = self.b(*k);
            if x.kind == Kind::Inline && !x.style.positioned() && !x.style.stacking() {
                self.floats(*k, cx);
                continue;
            }
            if self.skip(x) || x.inline && x.style.k(P::Float) == K::None {
                continue;
            }
            if !self.visible(Rect::new(x.ink.x + x.x, x.ink.y + x.y, x.ink.w, x.ink.h), &cx.m, &cx.clip) {
                continue;
            }
            let mut c = cx.clone();
            c.m = c.m.mul(&Mat::shift(x.x, x.y));
            if x.style.k(P::Float) != K::None && !matches!(self.b(b).kind, Kind::Flex | Kind::Grid) {
                self.atomic(*k, &c);
                continue;
            }
            if matches!(x.kind, Kind::Flex | Kind::Grid | Kind::Replaced) {
                continue;
            }
            let i = self.inner(*k, &c);
            self.floats(*k, &i);
        }
    }
    /// Paints a box as if it formed a stacking context, without collecting
    /// positioned descendants (they belong to the real context).
    fn atomic(&mut self, k: Bid, c: &Cx) {
        self.decorate(k, c);
        let i = self.inner(k, c);
        self.blocks(k, &i);
        self.floats(k, &i);
        self.inlines(k, &i);
        self.outline(k, c);
        self.scrollbars(k, c);
    }
    fn inlines(&mut self, b: Bid, cx: &Cx) {
        let x = self.b(b);
        if x.kind == Kind::Replaced {
            return self.replaced(b, cx);
        }
        if let (Some(m), None) = (&x.marker, &self.hit) {
            let y = first_base(&self.t.b, b);
            self.marker(x, m, y, cx);
        }
        if x.ifc.is_some() {
            self.frags(b, cx, None);
            for k in &x.kids {
                let q = self.b(*k);
                if !self.skip(q) && !q.inline && q.style.k(P::Float) == K::None {
                    self.child_inline(*k, cx, false);
                }
            }
            return;
        }
        let fg = matches!(x.kind, Kind::Flex | Kind::Grid);
        if fg {
            let mut v: Vec<Bid> = x.kids.clone();
            if v.iter().any(|k| self.b(*k).style.n(P::Order) != 0.0) {
                v.sort_by_key(|k| self.b(*k).style.n(P::Order) as i32);
            }
            for k in v {
                let q = self.b(k);
                if !self.skip(q) {
                    self.child_inline(k, cx, true);
                }
            }
            return;
        }
        for k in &x.kids {
            let q = self.b(*k);
            if self.skip(q) || q.style.k(P::Float) != K::None {
                continue;
            }
            self.child_inline(*k, cx, q.inline);
        }
    }
    fn child_inline(&mut self, k: Bid, cx: &Cx, atomic: bool) {
        let x = self.b(k);
        if !self.visible(Rect::new(x.ink.x + x.x, x.ink.y + x.y, x.ink.w, x.ink.h), &cx.m, &cx.clip) {
            return;
        }
        let mut c = cx.clone();
        c.m = c.m.mul(&Mat::shift(x.x, x.y));
        if atomic {
            return self.atomic(k, &c);
        }
        if matches!(x.kind, Kind::Flex | Kind::Grid) {
            let i = self.inner(k, &c);
            self.inlines(k, &i);
            self.outline(k, &c);
            return;
        }
        let i = self.inner(k, &c);
        self.inlines(k, &i);
        self.outline(k, &c);
        self.scrollbars(k, &c);
    }
    /// Paints line content of a block; `only` limits it to one inline box.
    fn frags(&mut self, b: Bid, cx: &Cx, only: Option<Bid>) {
        let x = self.b(b);
        let Some(i) = &x.ifc else { return };
        let within = |mut k: Bid, a: Bid| {
            while k != 0 {
                if k == a {
                    return true;
                }
                k = self.t.b[k as usize].parent;
                if k == b {
                    return false;
                }
            }
            false
        };
        // Lines are in order, so those outside the clip can be skipped.
        let mut st = 0usize;
        for l in &i.lines {
            let r = st..l.end as usize;
            st = l.end as usize;
            if !x.kids.is_empty() && !self.visible(Rect::new(-1e5, l.y - l.h, 2e5, l.h * 3.0), &cx.m, &cx.clip) {
                continue;
            }
            for f in &i.frags[r] {
                let q = self.b(f.b);
                let owner = if q.kind == Kind::Text { q.parent } else { f.b };
                match only {
                    Some(o) => {
                        if !within(f.b, o) {
                            continue;
                        }
                    }
                    None => {}
                }
                // Positioned inline ancestors paint their own content later.
                let mut p = owner;
                let mut sk = false;
                while p != b && p != 0 && Some(p) != only {
                    let s = &self.t.b[p as usize].style;
                    if s.positioned() || s.stacking() {
                        sk = true;
                        break;
                    }
                    p = self.t.b[p as usize].parent;
                }
                if sk {
                    continue;
                }
                match f.k {
                    Fk::Atom => {
                        let mut c = cx.clone();
                        c.m = c.m.mul(&Mat::shift(q.x, q.y));
                        if self.visible(q.ink, &c.m, &c.clip) {
                            self.atomic(f.b, &c);
                        }
                    }
                    Fk::Edge(bits) => {
                        let mut c = cx.clone();
                        c.m = c.m.mul(&Mat::shift(f.x, f.y));
                        self.piece(f.b, &c, f.w, f.h, bits);
                    }
                    Fk::Ellipsis => {
                        let s = x.style.clone();
                        let tx = Tx::new(&s);
                        self.run_text(&s, &tx, "…", f, cx);
                    }
                    Fk::Text => {
                        let s = q.style.clone();
                        let tx = Tx::new(&s);
                        let t = &i.text[f.s as usize..f.e as usize];
                        if self.hit.is_some() {
                            self.hit_text(b, f, t, &tx, cx);
                        } else {
                            self.run_text(&s, &tx, t, f, cx);
                        }
                    }
                }
            }
        }
    }
    fn marker(&mut self, x: &LBox, m: &str, base: Option<f32>, cx: &Cx) {
        let s = self.st.pseudo.get(&(x.node, 4)).cloned().unwrap_or_else(|| x.style.clone());
        let tx = Tx::new(&s);
        let mt = tx.set.metrics(s.em());
        let y = base.unwrap_or(mt.0);
        let c = Src::Solid(s.c(P::Color));
        let em = s.em();
        let k = x.style.k(P::ListStyleType);
        let rtl = x.style.k(P::Direction) == K::Rtl;
        if matches!(k, K::Disc | K::Circle | K::SquareL) {
            let asc = mt.0;
            let third = (asc * 2.0 / 3.0).floor();
            let bw = ((third + 1.0) / 2.0).floor();
            let r = Rect::new(
                if rtl { x.w + third + 7.0 - bw } else { -third - 7.0 },
                y - asc + (3.0 * (asc - third) / 2.0).floor(),
                bw,
                bw,
            );
            let p = if k == K::SquareL {
                Path::rect(r)
            } else {
                Path::ellipse(r.x + bw / 2.0, r.y + bw / 2.0, bw / 2.0, bw / 2.0)
            };
            let p = if k == K::Circle { p.stroke(1.0, K::Butt, K::Round, 4.0, &[], 0.0, 1.0) } else { p };
            self.sf.fill(&p.map(&cx.m), false, &c, &cx.clip, K::Normal);
            return;
        }
        let w = tx.width(m);
        draw_text(
            &mut self.sf,
            &tx,
            m,
            if rtl {
                x.w + if m.ends_with(' ') { 0.0 } else { em * 0.4 }
            } else {
                -w - if m.ends_with(' ') { 0.0 } else { em * 0.4 }
            },
            y,
            0.0,
            &c,
            &cx.m,
            &cx.clip,
        );
    }
    fn run_text(&mut self, s: &Style, tx: &Tx, t: &str, f: &Frag, cx: &Cx) {
        if self.hit.is_some() || s.k(P::Visibility) != K::Visible {
            return;
        }
        if !self.visible(Rect::new(f.x - f.h, f.y - f.h * 0.5, f.w + f.h * 2.0, f.h * 2.0), &cx.m, &cx.clip) {
            return;
        }
        let y = f.y + f.base;
        let col = s.c(P::Color);
        if let Some(sh) = s.some(P::TextShadow) {
            for l in commas(sh) {
                let n: Vec<f32> = l.iter().filter(|k| color(k).is_none()).map(|k| plain(k, 0.0)).collect();
                let c = l.iter().find_map(color).filter(|c| *c != Color::CURRENT).unwrap_or(col);
                let (dx, dy, bl) = (
                    n.first().copied().unwrap_or(0.0),
                    n.get(1).copied().unwrap_or(0.0),
                    n.get(2).copied().unwrap_or(0.0),
                );
                if bl <= 0.0 {
                    draw_run(&mut self.sf, tx, t, f.rtl, f.x + dx, y + dy, f.extra, &Src::Solid(c), &cx.m, &cx.clip);
                    continue;
                }
                let k = cx.m.zoom();
                let a =
                    cx.m.rect(Rect::new(f.x + dx, f.y + dy, f.w, f.h))
                        .grow(bl * 2.0 * k)
                        .cut(cx.clip.r.grow(bl * 2.0 * k));
                if a.empty() {
                    continue;
                }
                let mut l = Surf::new(a.x as i32, a.y as i32, a.w as i32 + 1, a.h as i32 + 1);
                let cl = Clip { r: l.area(), masks: vec![] };
                draw_run(&mut l, tx, t, f.rtl, f.x + dx, y + dy, f.extra, &Src::Solid(c), &cx.m, &cl);
                let (w, h) = (l.w as usize, l.h as usize);
                blur_px(&mut l.px, w, h, bl / 2.0 * k);
                self.sf.draw(&l, 1.0, &cx.clip, K::Normal);
            }
        }
        let (deco, dc) = s.deco;
        let (uo, ut) = tx.set.underline(tx.em);
        let line = |p: &mut Self, yy: f32, th: f32| {
            let r = Rect::new(f.x, yy, f.w, th);
            let src = Src::Solid(dc);
            match s.k(P::TextDecorationStyle) {
                K::Wavy => {
                    let mut p2 = Path::default();
                    let mut x = f.x;
                    let a = th * 1.5;
                    p2.move_to(x, yy + a);
                    let mut u = true;
                    while x < f.x + f.w {
                        p2.quad_to(x + a, yy + if u { -a } else { a * 3.0 }, x + 2.0 * a, yy + a);
                        x += 2.0 * a;
                        u = !u;
                    }
                    let q = p2.stroke(th, K::Butt, K::Round, 4.0, &[], 0.0, 1.0).map(&cx.m);
                    p.sf.fill(&q, false, &src, &cx.clip, K::Normal);
                }
                K::Dotted | K::Dashed => {
                    let mut p2 = Path::default();
                    p2.move_to(f.x, yy + th / 2.0);
                    p2.line_to(f.x + f.w, yy + th / 2.0);
                    let d = if s.k(P::TextDecorationStyle) == K::Dotted { th } else { th * 3.0 };
                    let q = p2.stroke(th, K::Butt, K::Miter, 4.0, &[d, d], 0.0, 1.0).map(&cx.m);
                    p.sf.fill(&q, false, &src, &cx.clip, K::Normal);
                }
                K::Double => {
                    p.fill_rect(r, &src, cx);
                    p.fill_rect(Rect { y: yy + th * 2.0, ..r }, &src, cx);
                }
                _ => p.fill_rect(r, &src, cx),
            }
        };
        let th = s.l(P::DecorationThickness).px(tx.em).unwrap_or(ut).max(1.0).round();
        if deco & 1 != 0 {
            let o = s.l(P::UnderlineOffset).px(tx.em).unwrap_or((uo - th / 2.0).max(1.0));
            line(self, (y + o).round(), th);
        }
        if deco & 2 != 0 {
            line(self, f.y.round(), th);
        }
        let clip_text = s.m(P::BackgroundClip).is_some_and(|t| t.iter().any(|k| k.id() == "text"));
        let _ = clip_text;
        if col.a() > 0 {
            draw_run(&mut self.sf, tx, t, f.rtl, f.x, y, f.extra, &Src::Solid(col), &cx.m, &cx.clip);
        }
        if deco & 4 != 0 {
            line(self, (y - tx.em * 0.28).round(), th);
        }
    }
    fn hit_text(&mut self, _b: Bid, f: &Frag, t: &str, tx: &Tx, cx: &Cx) {
        let q = self.b(f.b);
        let h = self.hit.as_mut().unwrap();
        if !cx.clip.r.has(h.x, h.y) || q.style.k(P::PointerEvents) == K::None || q.style.k(P::Visibility) != K::Visible
        {
            return;
        }
        let Some(i) = cx.m.inv() else { return };
        let (x, y) = i.at(h.x, h.y);
        if Rect::new(f.x, f.y, f.w, f.h).has(x, y) {
            let mut p = q.parent;
            while self.t.b[p as usize].anon || self.t.b[p as usize].node == 0 {
                p = self.t.b[p as usize].parent;
            }
            h.node = self.t.b[p as usize].node;
            h.local = (x, y);
            h.text = if q.pseudo == 0 {
                Some((q.node, tx.hit_run(t, if f.rtl { f.x + f.w - x } else { x - f.x }) + f.s as usize))
            } else {
                None
            };
        }
    }
    fn fill_rect(&mut self, r: Rect, s: &Src, cx: &Cx) {
        if cx.m.axis() {
            let d = snap(cx.m.rect(r));
            self.sf.rect(d, s, &cx.clip, K::Normal);
        } else {
            self.sf.fill(&Path::rect(r).map(&cx.m), false, s, &cx.clip, K::Normal);
        }
    }
    // ------------------------------------------------------------ decorations
    fn decorate(&mut self, b: Bid, cx: &Cx) {
        let x = self.b(b);
        // The canvas already shows this background.
        self.deco_box(b, cx, x.w, x.h, 3);
    }
    fn piece(&mut self, b: Bid, cx: &Cx, w: f32, h: f32, bits: u8) {
        self.deco_box(b, cx, w, h, bits | 4);
    }
    fn deco_box(&mut self, b: Bid, cx: &Cx, w: f32, h: f32, bits: u8) {
        let x = self.b(b);
        let s = x.style.clone();
        if s.k(P::Visibility) != K::Visible {
            return;
        }
        let r = Rect::new(0.0, 0.0, w, h);
        if self.hit.is_some() {
            if s.k(P::PointerEvents) == K::None || x.node == 0 {
                return;
            }
            let hh = self.hit.as_mut().unwrap();
            if !cx.clip.r.has(hh.x, hh.y) {
                return;
            }
            let Some(i) = cx.m.inv() else { return };
            let p = i.at(hh.x, hh.y);
            if r.has(p.0, p.1) {
                let rd = radii(&s, w, h);
                if rd.iter().any(|c| c.0 > 0.0) && !point_in(&Path::round(r, &rd), p.0, p.1, false) {
                    return;
                }
                hh.node = x.node;
                hh.local = p;
                hh.text = None;
            }
            return;
        }
        if x.anon {
            return;
        }
        let q0 = [s.border(0), s.border(1), s.border(2), s.border(3)];
        let q = [q0[0], if bits & 2 != 0 { q0[1] } else { 0.0 }, q0[2], if bits & 1 != 0 { q0[3] } else { 0.0 }];
        let q = if x.col.is_some() { [0.0; 4] } else { q };
        let bg = s.c(P::BackgroundColor);
        // Untouched form controls get the platform look: a thin rounded frame.
        if matches!(self.d.tag(x.node), "input" | "button" | "textarea" | "select")
            && x.pseudo == 0
            && s.k(P::Appearance) != K::None
            && s.c(P::BorderTopColor) == Color::new(118, 118, 118, 255)
            && (matches!(s.k(P::BorderTopStyle), K::Inset | K::Outset) || self.d.tag(x.node) != "input" && q0[0] == 1.0)
            && !matches!(self.d.attr(x.node, "type"), Some("color"))
        {
            let k = if matches!(s.k(P::BorderTopStyle), K::Outset) {
                3.0
            } else if self.d.tag(x.node) == "select" {
                4.0
            } else {
                2.0
            };
            let c =
                if self.d.disabled(x.node) { Color::new(118, 118, 118, 77) } else { Color::new(118, 118, 118, 255) };
            for (g, rr, c) in [(0.0, k, c), (-1.0, k - 1.0, bg)] {
                self.sf.fill(
                    &Path::round(r.grow(g), &[(rr, rr); 4]).map(&cx.m),
                    false,
                    &Src::Solid(c),
                    &cx.clip,
                    K::Normal,
                );
            }
            return;
        }
        let img = s.some(P::BackgroundImage).is_some();
        let shadow = s.some(P::BoxShadow).cloned();
        if bg.a() == 0 && !img && shadow.is_none() && q == [0.0; 4] {
            return;
        }
        let rd = radii(&s, w, h);
        let round = rd.iter().any(|c| c.0 > 0.0);
        if let Some(t) = &shadow {
            for l in commas(t).collect::<Vec<_>>().into_iter().rev() {
                self.shadow(l, r, &rd, &s, cx, false, &q);
            }
        }
        let root_bg = self.t.b[1].kids.first() == Some(&b)
            || self.d.tag(x.node) == "body" && x.pseudo == 0 && {
                let h = &self.t.b[self.t.b[1].kids[0] as usize].style;
                h.c(P::BackgroundColor).a() == 0 && h.some(P::BackgroundImage).is_none()
            };
        let clipk = s
            .m(P::BackgroundClip)
            .and_then(|t| commas(t).last())
            .and_then(|t| t.first())
            .map_or("border-box", |k| k.id());
        if !root_bg && (bg.a() > 0 || img) {
            let p = x.pad;
            let (cr, crd) = match clipk {
                "padding-box" => {
                    (Rect::new(q[3], q[0], w - q[1] - q[3], h - q[0] - q[2]), shrink(&rd, q[0], q[1], q[2], q[3]))
                }
                "content-box" => (
                    Rect::new(q[3] + p[3], q[0] + p[0], w - q[1] - q[3] - p[1] - p[3], h - q[0] - q[2] - p[0] - p[2]),
                    shrink(&rd, q[0] + p[0], q[1] + p[1], q[2] + p[2], q[3] + p[3]),
                ),
                _ => (r, rd),
            };
            if clipk == "text" {
                if let Some(c) = self.text_mask(b, cx) {
                    self.fill_bg(&s, cr, &crd, false, bg, cx.m, &c);
                    self.images_of(&s, cr, Rect::new(q[3], q[0], w - q[1] - q[3], h - q[0] - q[2]), &crd, &cx.m, &c);
                }
            } else {
                self.fill_bg(&s, cr, &crd, round, bg, cx.m, &cx.clip);
                if img {
                    let o = s.m(P::BackgroundOrigin).and_then(|t| t.first()).map_or("padding-box", |k| k.id());
                    let or = match o {
                        "border-box" => r,
                        "content-box" => Rect::new(
                            q[3] + p[3],
                            q[0] + p[0],
                            w - q[1] - q[3] - p[1] - p[3],
                            h - q[0] - q[2] - p[0] - p[2],
                        ),
                        _ => Rect::new(q[3], q[0], w - q[1] - q[3], h - q[0] - q[2]),
                    };
                    self.images_of(&s, cr, or, &crd, &cx.m, &cx.clip);
                }
            }
        }
        if let Some(t) = &shadow {
            for l in commas(t).collect::<Vec<_>>().into_iter().rev() {
                self.shadow(l, r, &rd, &s, cx, true, &q);
            }
        }
        if q != [0.0; 4] && !s.some(P::BorderImage).is_some_and(|t| self.border_image(t, r, &q, &s, cx)) {
            self.border(r, &rd, &q, &s, cx);
        }
    }
    /// Draws a border from a picture cut into nine parts. Edges are stretched.
    fn border_image(&mut self, t: &[Tk], r: Rect, q: &[f32; 4], s: &Style, cx: &Cx) -> bool {
        if !cx.m.axis() || r.w < 1.0 || r.h < 1.0 {
            return false;
        }
        let z = cx.m.zoom();
        let (b, k) = match t.iter().find_map(|k| {
            if let Tk::Url(u) = k {
                Some(Ok(u))
            } else {
                gradient(k, Rect::new(0.0, 0.0, r.w, r.h), s.c(P::Color)).map(Err)
            }
        }) {
            Some(Ok(u)) => match (self.images)(u).and_then(|i| i.bitmap()) {
                Some(b) => (b, 1.0),
                None => return false,
            },
            Some(Err(g)) => {
                let (w, h) = ((r.w * z).round().max(1.0), (r.h * z).round().max(1.0));
                if w * h > 3e7 {
                    return false;
                }
                let mut l = Surf::new(0, 0, w as i32, h as i32);
                let a = l.area();
                l.rect(
                    a,
                    &Src::Grad(Rc::new(g), Mat::scale(r.w / w, r.h / h)),
                    &Clip { r: a, masks: vec![] },
                    K::Normal,
                );
                (Rc::new(Bitmap { w: w as u32, h: h as u32, px: l.px }), z)
            }
            None => return false,
        };
        let (bw, bh) = (b.w as f32, b.h as f32);
        let n: Vec<&Tk> =
            t.iter().take_while(|k| !matches!(k, Tk::Slash)).filter(|k| matches!(k, Tk::Num(_) | Tk::Pct(_))).collect();
        let cut = |i: usize| {
            let j = match (n.len(), i) {
                (0, _) => return if i % 2 == 0 { bh } else { bw },
                (1, _) => 0,
                (2, i) => i % 2,
                (3, 3) => 1,
                (_, i) => i,
            };
            let m = if i % 2 == 0 { bh } else { bw };
            match n[j] {
                Tk::Num(v) => (v * k).min(m),
                Tk::Pct(p) => m * p / 100.0,
                _ => m,
            }
        };
        let c = [cut(0), cut(1), cut(2), cut(3)];
        let full = t.iter().any(|k| k.id() == "fill");
        let xs = [
            (0.0, c[3], r.x, q[3]),
            (c[3], bw - c[3] - c[1], r.x + q[3], r.w - q[3] - q[1]),
            (bw - c[1], c[1], r.x + r.w - q[1], q[1]),
        ];
        let ys = [
            (0.0, c[0], r.y, q[0]),
            (c[0], bh - c[0] - c[2], r.y + q[0], r.h - q[0] - q[2]),
            (bh - c[2], c[2], r.y + r.h - q[2], q[2]),
        ];
        for (i, y) in ys.iter().enumerate() {
            for (j, x) in xs.iter().enumerate() {
                if i == 1 && j == 1 && !full || x.1 <= 0.0 || y.1 <= 0.0 || x.3 <= 0.0 || y.3 <= 0.0 {
                    continue;
                }
                let m =
                    cx.m.mul(&Mat::shift(x.2, y.2)).mul(&Mat::scale(x.3 / x.1, y.3 / y.1)).mul(&Mat::shift(-x.0, -y.0));
                let Some(inv) = m.inv() else { continue };
                let d = snap(cx.m.rect(Rect::new(x.2, y.2, x.3, y.3)));
                self.sf.rect(d, &Src::Img(&b, inv, false, false, true), &cx.clip, K::Normal);
            }
        }
        true
    }
    fn fill_bg(&mut self, _s: &Style, r: Rect, rd: &[(f32, f32); 4], round: bool, c: Color, m: Mat, clip: &Clip) {
        if c.a() == 0 {
            return;
        }
        if !round && m.axis() {
            let d = snap(m.rect(r));
            self.sf.rect(d, &Src::Solid(c), clip, K::Normal);
        } else {
            let r2 = if m.is_shift() {
                let d = snap(m.rect(r));
                Rect::new(d.x - m.0[4], d.y - m.0[5], d.w, d.h)
            } else {
                r
            };
            self.sf.fill(&Path::round(r2, rd).map(&m), false, &Src::Solid(c), clip, K::Normal);
        }
    }
    /// Text of a box as a clip mask, for `background-clip: text`.
    fn text_mask(&mut self, b: Bid, cx: &Cx) -> Option<Clip> {
        let x = self.b(b);
        let a = cx.m.rect(x.ink).cut(cx.clip.r).cut(self.sf.area());
        if a.empty() {
            return None;
        }
        let mut l = Surf::new(a.x.floor() as i32, a.y.floor() as i32, a.w.ceil() as i32 + 1, a.h.ceil() as i32 + 1);
        let c = Clip { r: l.area(), masks: vec![] };
        fn go(p: &Painter, l: &mut Surf, b: Bid, m: &Mat, c: &Clip) {
            let x = p.b(b);
            if let Some(i) = &x.ifc {
                for f in &i.frags {
                    if f.k == Fk::Text {
                        let tx = Tx::new(&p.b(f.b).style);
                        draw_run(
                            l,
                            &tx,
                            &i.text[f.s as usize..f.e as usize],
                            f.rtl,
                            f.x,
                            f.y + f.base,
                            f.extra,
                            &Src::Solid(Color::BLACK),
                            m,
                            c,
                        );
                    }
                }
            }
            for k in &x.kids {
                let q = p.b(*k);
                if q.kind != Kind::Text && q.kind != Kind::Inline {
                    go(p, l, *k, &m.mul(&Mat::shift(q.x, q.y)), c);
                }
            }
        }
        if x.kind == Kind::Inline {
            let u = up(&self.t.b, b);
            let ub = self.b(u);
            let m = cx.m.mul(&Mat::shift(-x.x, -x.y));
            if let Some(i) = &ub.ifc {
                for f in &i.frags {
                    if f.k == Fk::Text {
                        let mut k = f.b;
                        while k != 0 && k != b && k != u {
                            k = self.b(k).parent;
                        }
                        if k == b {
                            let tx = Tx::new(&self.b(f.b).style);
                            draw_run(
                                &mut l,
                                &tx,
                                &i.text[f.s as usize..f.e as usize],
                                f.rtl,
                                f.x,
                                f.y + f.base,
                                f.extra,
                                &Src::Solid(Color::BLACK),
                                &m,
                                &c,
                            );
                        }
                    }
                }
            }
        } else {
            go(self, &mut l, b, &cx.m, &c);
        }
        let mut k = cx.clip.clone();
        k.masks.push(Rc::new(Mask {
            x: l.x,
            y: l.y,
            w: l.w,
            h: l.h,
            a: l.px.iter().map(|p| (p >> 24) as u8).collect(),
        }));
        Some(k)
    }
    /// Background layers, last first.
    fn images_of(&mut self, s: &Style, clip_r: Rect, or: Rect, rd: &[(f32, f32); 4], m: &Mat, clip: &Clip) {
        let Some(t) = s.some(P::BackgroundImage).cloned() else { return };
        let layers: Vec<&[Tk]> = commas(&t).collect();
        let get = |p: P, i: usize| -> Vec<Tk> {
            s.m(p)
                .map(|t| {
                    let v: Vec<&[Tk]> = commas(t).collect();
                    v[i % v.len()].to_vec()
                })
                .unwrap_or_default()
        };
        let clip2;
        let clip = if rd.iter().any(|c| c.0 > 0.0) || !m.axis() {
            match self.path_clip(&Path::round(clip_r, rd).map(m), false, clip) {
                Some(c) => {
                    clip2 = c;
                    &clip2
                }
                None => return,
            }
        } else {
            let mut c = clip.clone();
            c.r = c.r.cut(snap(m.rect(clip_r)));
            clip2 = c;
            &clip2
        };
        if clip.r.empty() {
            return;
        }
        let or = if s.k(P::BackgroundAttachment) == K::Fixed {
            let i = m.inv().unwrap_or(Mat::ID);
            let k = self.scale;
            i.rect(Rect::new(0.0, 0.0, self.st.media.w * k, self.st.media.h * k))
        } else {
            or
        };
        for i in (0..layers.len()).rev() {
            let Some(k) = layers[i].first() else { continue };
            let k = &match k.func() {
                Some(("image-set" | "-webkit-image-set", a)) => {
                    a.first().cloned().map(|x| if let Tk::Str(s) = x { Tk::Url(s) } else { x }).unwrap_or(Tk::Comma)
                }
                _ => k.clone(),
            };
            let img = if let Tk::Url(u) = k {
                match (self.images)(u) {
                    Some(i) => Some(i),
                    None => continue,
                }
            } else {
                None
            };
            let (nw, nh) = img.as_ref().map_or((or.w, or.h), |i| {
                let z = i.size();
                if z.0 > 0.0 {
                    z
                } else {
                    (or.w, or.h)
                }
            });
            let sz = get(P::BackgroundSize, i);
            let (w, h) = match sz.first().map(|k| k.id()) {
                Some("cover") => {
                    let f = (or.w / nw).max(or.h / nh);
                    (nw * f, nh * f)
                }
                Some("contain") => {
                    let f = (or.w / nw).min(or.h / nh);
                    (nw * f, nh * f)
                }
                Some(_) => {
                    let a = sz.first().filter(|k| k.id() != "auto").map(|k| plain(k, or.w));
                    let b = sz.get(1).filter(|k| k.id() != "auto").map(|k| plain(k, or.h));
                    match (a, b) {
                        (Some(a), Some(b)) => (a, b),
                        (Some(a), None) => (a, if img.is_some() { a * nh / nw } else { or.h }),
                        (None, Some(b)) => (if img.is_some() { b * nw / nh } else { or.w }, b),
                        _ => (nw, nh),
                    }
                }
                None => (nw, nh),
            };
            if w < 0.01 || h < 0.01 {
                continue;
            }
            let ps = get(P::BackgroundPosition, i);
            let (px, py) = if ps.is_empty() {
                (0.0, 0.0)
            } else {
                position(
                    &if ps.len() == 1 && ps[0].id().is_empty() {
                        vec![ps[0].clone(), Tk::Id(Name::new("center"))]
                    } else {
                        ps
                    },
                    or.w,
                    or.h,
                    w,
                    h,
                )
            };
            let rp = get(P::BackgroundRepeat, i);
            let r0 = rp.first().map_or("repeat", |k| k.id());
            let r1 = rp.get(1).map_or(r0, |k| k.id());
            let (rx, ry) =
                (!matches!(r0, "no-repeat" | "repeat-y"), !matches!(r1, "no-repeat" | "repeat-x") && r0 != "repeat-x");
            let one = Rect::new(or.x + px, or.y + py, w, h);
            // Visible tile range.
            let vis = match m.inv() {
                Some(i) => i.rect(clip.r.cut(self.sf.area())).cut(clip_r),
                None => return,
            };
            let (x0, x1) = if rx {
                (((vis.x - one.x) / w).floor() as i32, ((vis.x + vis.w - one.x) / w).ceil() as i32)
            } else {
                (0, 1)
            };
            let (y0, y1) = if ry {
                (((vis.y - one.y) / h).floor() as i32, ((vis.y + vis.h - one.y) / h).ceil() as i32)
            } else {
                (0, 1)
            };
            if let Some(g) = &img {
                if (x1 - x0) as i64 * (y1 - y0) as i64 > 1 {
                    if let Some(b) = g.bitmap() {
                        let mm = m.mul(&Mat::shift(one.x, one.y)).mul(&Mat::scale(w / b.w as f32, h / b.h as f32));
                        if let Some(inv) = mm.inv() {
                            let a = Rect::new(
                                if rx { vis.x } else { one.x },
                                if ry { vis.y } else { one.y },
                                if rx { vis.w } else { w },
                                if ry { vis.h } else { h },
                            );
                            let sm = !(w == b.w as f32);
                            self.sf.fill(&Path::rect(a).map(m), false, &Src::Img(&b, inv, rx, ry, sm), clip, K::Normal);
                        }
                        continue;
                    }
                }
            }
            if (x1 - x0) as i64 * (y1 - y0) as i64 > 100_000 {
                continue;
            }
            // Repeated gradients are drawn once and tiled as a bitmap.
            if img.is_none() && (x1 - x0) * (y1 - y0) > 64 && m.axis() {
                let z = m.zoom();
                let (bw, bh) = ((w * z).round().max(1.0) as i32, (h * z).round().max(1.0) as i32);
                let mut l = Surf::new(0, 0, bw, bh);
                if let Some(g) = gradient(k, Rect::new(0.0, 0.0, w, h), s.c(P::Color)) {
                    let c = Clip { r: l.area(), masks: vec![] };
                    let a = l.area();
                    l.rect(a, &Src::Grad(Rc::new(g), Mat::scale(w / bw as f32, h / bh as f32)), &c, K::Normal);
                    let b = Bitmap { w: bw as u32, h: bh as u32, px: l.px };
                    let mm = m.mul(&Mat::shift(one.x, one.y)).mul(&Mat::scale(w / bw as f32, h / bh as f32));
                    if let Some(inv) = mm.inv() {
                        self.sf.fill(
                            &Path::rect(vis).map(m),
                            false,
                            &Src::Img(&b, inv, true, true, false),
                            clip,
                            K::Normal,
                        );
                    }
                }
                continue;
            }
            for ty in y0..y1 {
                for tx in x0..x1 {
                    let r = Rect::new(one.x + tx as f32 * w, one.y + ty as f32 * h, w, h);
                    match &img {
                        Some(g) => self.draw_image(g, r, m, clip),
                        None => {
                            if let (Some(g), Some(inv)) = (gradient(k, r, s.c(P::Color)), m.inv()) {
                                let d = if m.axis() { snap(m.rect(r)) } else { m.rect(r) };
                                if m.axis() {
                                    self.sf.rect(d, &Src::Grad(Rc::new(g), inv), clip, K::Normal);
                                } else {
                                    self.sf.fill(
                                        &Path::rect(r).map(m),
                                        false,
                                        &Src::Grad(Rc::new(g), inv),
                                        clip,
                                        K::Normal,
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    fn draw_image(&mut self, g: &crate::image::Image, r: Rect, m: &Mat, clip: &Clip) {
        if let Some(b) = g.bitmap() {
            let mm = m.mul(&Mat::shift(r.x, r.y)).mul(&Mat::scale(r.w / b.w as f32, r.h / b.h as f32));
            if let Some(inv) = mm.inv() {
                if m.axis() {
                    let d = snap(m.rect(r));
                    if let Some(k) = shrunk(&b, &mm, d) {
                        self.sf.rect(d, &Src::Img(&k, Mat::shift(-d.x, -d.y), false, false, false), clip, K::Normal);
                        return;
                    }
                    self.sf.rect(d, &Src::Img(&b, inv, false, false, true), clip, K::Normal);
                } else {
                    self.sf.fill(&Path::rect(r).map(m), false, &Src::Img(&b, inv, false, false, true), clip, K::Normal);
                }
            }
        } else {
            g.draw_svg(&mut self.sf, r, m, clip);
        }
    }
    /// Draws a blurred shadow from the kept ones, or returns false if it is of
    /// no kind that is kept. `cast` is the box that is blurred; `edge`, already
    /// on the device, is where an inset shadow ends and any other one starts.
    #[allow(clippy::too_many_arguments)]
    fn kept_shadow(
        &mut self,
        cast: (Rect, &[(f32, f32); 4]),
        edge: (Rect, &[(f32, f32); 4]),
        sigma: f32,
        inset: bool,
        c: Color,
        cx: &Cx,
    ) -> bool {
        let (kx, ky) = (cx.m.0[0], cx.m.0[3]);
        if self.hit.is_some() || !cx.m.axis() || kx <= 0.0 || ky <= 0.0 {
            return false;
        }
        let scaled = |c: &[(f32, f32); 4]| c.map(|c| (c.0 * kx, c.1 * ky));
        let cast = (cx.m.rect(cast.0), scaled(cast.1));
        let Some((k, at)) = ShadowKey::new(cast, (edge.0, scaled(edge.1)), sigma, inset) else { return false };
        if at.bounds(&k).cut(cx.clip.r).cut(self.sf.area()).empty() {
            return true;
        }
        let Some(t) = shadow_tile(&k) else { return false };
        self.sf.shadow(&t, &at, &Src::Solid(c), &cx.clip, K::Normal);
        true
    }
    fn shadow(&mut self, l: &[Tk], r: Rect, rd: &[(f32, f32); 4], s: &Style, cx: &Cx, inset: bool, q: &[f32; 4]) {
        if l.iter().any(|k| k.id() == "inset") != inset {
            return;
        }
        let n: Vec<f32> = l.iter().filter(|k| k.id() != "inset" && color(k).is_none()).map(|k| plain(k, 0.0)).collect();
        if n.len() < 2 {
            return;
        }
        let c = l.iter().find_map(color).unwrap_or(Color::CURRENT);
        let c = if c == Color::CURRENT { s.c(P::Color) } else { c };
        if c.a() == 0 {
            return;
        }
        let (dx, dy, bl, sp) =
            (n[0], n[1], n.get(2).copied().unwrap_or(0.0).max(0.0), n.get(3).copied().unwrap_or(0.0));
        let k = cx.m.zoom();
        let ext = bl * 1.6 * k + 2.0;
        if inset {
            let pr = Rect::new(q[3], q[0], r.w - q[1] - q[3], r.h - q[0] - q[2]);
            let pd = shrink(rd, q[0], q[1], q[2], q[3]);
            let sharp = cx.m.axis() && pd.iter().all(|c| c.0 <= 0.0);
            let hole = Rect::new(pr.x + dx + sp, pr.y + dy + sp, pr.w - 2.0 * sp, pr.h - 2.0 * sp);
            let hd = shrink(&pd, sp, sp, sp, sp);
            if bl > 0.0 && hole.w > 0.0 && hole.h > 0.0 {
                let edge = if sharp { snap(cx.m.rect(pr)) } else { cx.m.rect(pr) };
                if self.kept_shadow((hole, &hd), (edge, &pd), bl / 2.0 * k, true, c, cx) {
                    return;
                }
            }
            let c2 = if sharp {
                let mut c = cx.clip.clone();
                c.r = c.r.cut(snap(cx.m.rect(pr)));
                c
            } else {
                let Some(c) = self.path_clip(&Path::round(pr, &pd).map(&cx.m), false, &cx.clip) else { return };
                c
            };
            let mut p = Path::rect(pr.grow(bl * 2.0 + dx.abs() + dy.abs() + sp.abs() + 2.0));
            if hole.w > 0.0 && hole.h > 0.0 {
                p.add_round(hole, &hd);
            }
            let area = c2.r.grow(ext).cut(self.sf.area().grow(ext));
            if let Some(mut m) = cover_free(&p.map(&cx.m), true, area) {
                if bl > 0.0 {
                    blur_mask(&mut m, bl / 2.0 * k);
                }
                self.sf.mask(&m, &Src::Solid(c), &c2, K::Normal);
            }
            return;
        }
        let o = Rect::new(r.x + dx - sp, r.y + dy - sp, r.w + 2.0 * sp, r.h + 2.0 * sp);
        if o.w <= 0.0 || o.h <= 0.0 {
            return;
        }
        let od = if sp >= 0.0 {
            rd.map(|c| if c.0 > 0.0 { (c.0 + sp, c.1 + sp) } else { c })
        } else {
            shrink(rd, -sp, -sp, -sp, -sp)
        };
        if bl > 0.0 && self.kept_shadow((o, &od), (cx.m.rect(r), rd), bl / 2.0 * k, false, c, cx) {
            return;
        }
        let p = Path::round(o, &od).map(&cx.m);
        // Without rotation or skew the blurred shape can be computed directly.
        let direct = cx.m.axis() && cx.m.0[0] > 0.0 && cx.m.0[3] > 0.0;
        // Nothing is drawn under the box itself.
        let mut cut = Path::rect(cx.m.rect(o).join(cx.m.rect(r)).grow(ext * 2.0 + 4.0));
        cut.append(&Path::round(r, rd).map(&cx.m));
        let dev = cx.m.rect(o).grow(ext);
        if dev.cut(cx.clip.r).cut(self.sf.area()).empty() {
            return;
        }
        let Some(mut c2) = self.path_clip(&cut, true, &Clip { r: cx.clip.r.cut(dev), masks: cx.clip.masks.clone() })
        else {
            return;
        };
        c2.r = c2.r.cut(cx.clip.r);
        if bl <= 0.0 {
            self.sf.fill(&p, false, &Src::Solid(c), &c2, K::Normal);
            return;
        }
        if direct {
            let rad = od.map(|c| (c.0 * cx.m.0[0], c.1 * cx.m.0[3]));
            if let Some(m) = shadow_mask(cx.m.rect(o), &rad, bl / 2.0 * k, c2.r.cut(self.sf.area())) {
                self.sf.mask(&m, &Src::Solid(c), &c2, K::Normal);
            }
            return;
        }
        let area = dev.cut(cx.clip.r.grow(ext)).cut(self.sf.area().grow(ext));
        if let Some(mut m) = cover_free(&p, false, area) {
            blur_mask(&mut m, bl / 2.0 * k);
            self.sf.mask(&m, &Src::Solid(c), &c2, K::Normal);
        }
    }
    fn border(&mut self, r: Rect, rd: &[(f32, f32); 4], q: &[f32; 4], s: &Style, cx: &Cx) {
        let cols = [P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor].map(|p| s.c(p));
        let sty = [P::BorderTopStyle, P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle].map(|p| s.k(p));
        let r = if cx.m.is_shift() {
            let d = snap(cx.m.rect(r));
            Rect::new(d.x - cx.m.0[4], d.y - cx.m.0[5], d.w, d.h)
        } else {
            r
        };
        let round = rd.iter().any(|c| c.0 > 0.0);
        let inner = Rect::new(r.x + q[3], r.y + q[0], (r.w - q[1] - q[3]).max(0.0), (r.h - q[0] - q[2]).max(0.0));
        let live: Vec<usize> = (0..4).filter(|i| q[*i] > 0.0).collect();
        let shade = |c: Color, dark: bool| if dark { c.mix(Color::BLACK, 0.33).alpha(1.0) } else { c };
        // What each side is painted with: outset/inset darken opposite sides.
        let side = |i: usize| {
            let tl = i == 0 || i == 3;
            let c = cols[i];
            match sty[i] {
                K::Inset => shade(c, tl),
                K::Outset => shade(c, !tl),
                _ => c,
            }
        };
        let same = live.windows(2).all(|w| {
            side(w[0]) == side(w[1])
                && (sty[w[0]] == sty[w[1]]
                    || matches!(
                        (sty[w[0]], sty[w[1]]),
                        (K::Solid | K::Inset | K::Outset, K::Solid | K::Inset | K::Outset)
                    ))
        });
        let solid = |k: K| matches!(k, K::Solid | K::Inset | K::Outset);
        if live.iter().all(|i| solid(sty[*i])) && same {
            let src = Src::Solid(side(live[0]));
            if !round && cx.m.axis() {
                for (i, e) in [
                    (0, Rect::new(r.x, r.y, r.w, q[0])),
                    (2, Rect::new(r.x, r.y + r.h - q[2], r.w, q[2])),
                    (3, Rect::new(r.x, inner.y, q[3], inner.h)),
                    (1, Rect::new(r.x + r.w - q[1], inner.y, q[1], inner.h)),
                ] {
                    if q[i] > 0.0 {
                        self.fill_rect(e, &src, cx);
                    }
                }
                return;
            }
            let mut p = Path::round(r, rd);
            if inner.w > 0.0 && inner.h > 0.0 {
                p.add_round(inner, &shrink(rd, q[0], q[1], q[2], q[3]));
            }
            self.sf.fill(&p.map(&cx.m), true, &src, &cx.clip, K::Normal);
            return;
        }
        let (a, b, c, d) = ((r.x, r.y), (r.x + r.w, r.y), (r.x + r.w, r.y + r.h), (r.x, r.y + r.h));
        let (e, f, g, h) = (
            (inner.x, inner.y),
            (inner.x + inner.w, inner.y),
            (inner.x + inner.w, inner.y + inner.h),
            (inner.x, inner.y + inner.h),
        );
        for i in live {
            // Sides meet along the lines through outer and inner corners,
            // carried on far enough to cover rounded inner corners.
            let far = 1.0 + rd.iter().map(|c| c.0.max(c.1)).fold(0.0, f32::max) / q[i].max(1.0);
            let on = |o: (f32, f32), i: (f32, f32)| (o.0 + (i.0 - o.0) * far, o.1 + (i.1 - o.1) * far);
            let v = match i {
                0 => [a, b, on(b, f), on(a, e)],
                1 => [b, c, on(c, g), on(b, f)],
                2 => [c, d, on(d, h), on(c, g)],
                _ => [d, a, on(a, e), on(d, h)],
            };
            let mut p = Path::default();
            p.move_to(v[0].0, v[0].1);
            for t in &v[1..] {
                p.line_to(t.0, t.1);
            }
            p.close();
            let w = q[i];
            let src = Src::Solid(side(i));
            let mid = match i {
                0 => ((r.x, r.y + w / 2.0), (r.x + r.w, r.y + w / 2.0)),
                1 => ((r.x + r.w - w / 2.0, r.y), (r.x + r.w - w / 2.0, r.y + r.h)),
                2 => ((r.x, r.y + r.h - w / 2.0), (r.x + r.w, r.y + r.h - w / 2.0)),
                _ => ((r.x + w / 2.0, r.y), (r.x + w / 2.0, r.y + r.h)),
            };
            match sty[i] {
                K::Dashed | K::Dotted => {
                    let len = (mid.1 .0 - mid.0 .0).abs() + (mid.1 .1 - mid.0 .1).abs();
                    let dot = sty[i] == K::Dotted;
                    let (on, gap) = if dot {
                        (if w > 2.0 { 0.01 } else { w }, if w > 2.0 { w * 2.0 } else { w })
                    } else {
                        (w * if w > 2.0 { 2.0 } else { 3.0 }, w * if w > 2.0 { 1.0 } else { 3.0 })
                    };
                    let n = ((len - on) / (on + gap)).round().max(1.0);
                    let gap = ((len - on) / n - on).max(0.5);
                    if round && same {
                        let k = [w / 2.0; 4];
                        let rr = Rect::new(r.x + k[0], r.y + k[0], r.w - w, r.h - w);
                        let p = Path::round(rr, &shrink(rd, k[0], k[0], k[0], k[0])).stroke(
                            w,
                            if dot { K::Round } else { K::Butt },
                            K::Miter,
                            4.0,
                            &[on, gap],
                            0.0,
                            1.0,
                        );
                        self.sf.fill(&p.map(&cx.m), false, &src, &cx.clip, K::Normal);
                        return;
                    }
                    let mut l = Path::default();
                    let inset = if dot && w > 2.0 { w / 2.0 } else { 0.0 };
                    let (ux, uy) = ((mid.1 .0 - mid.0 .0) / len.max(0.1), (mid.1 .1 - mid.0 .1) / len.max(0.1));
                    l.move_to(mid.0 .0 + ux * inset, mid.0 .1 + uy * inset);
                    l.line_to(mid.1 .0 - ux * inset, mid.1 .1 - uy * inset);
                    let p = l.stroke(
                        w,
                        if dot && w > 2.0 { K::Round } else { K::Butt },
                        K::Miter,
                        4.0,
                        &[on, gap],
                        0.0,
                        1.0,
                    );
                    self.sf.fill(&p.map(&cx.m), false, &src, &cx.clip, K::Normal);
                }
                k => {
                    let Some(cl) = self.path_clip(&p.map(&cx.m), false, &cx.clip) else { continue };
                    let band = |s0: f32, s1: f32| {
                        let g = |t: f32| {
                            (
                                Rect::new(
                                    r.x + q[3] * t,
                                    r.y + q[0] * t,
                                    r.w - (q[1] + q[3]) * t,
                                    r.h - (q[0] + q[2]) * t,
                                ),
                                shrink(rd, q[0] * t, q[1] * t, q[2] * t, q[3] * t),
                            )
                        };
                        let (o, i) = (g(s0), g(s1));
                        let mut p = Path::round(o.0, &o.1);
                        if i.0.w > 0.0 && i.0.h > 0.0 {
                            p.add_round(i.0, &i.1);
                        }
                        p
                    };
                    match k {
                        K::Double if w >= 3.0 => {
                            for t in [(0.0, 1.0 / 3.0), (2.0 / 3.0, 1.0)] {
                                self.sf.fill(&band(t.0, t.1).map(&cx.m), true, &src, &cl, K::Normal);
                            }
                        }
                        K::Groove | K::Ridge => {
                            let tl = i == 0 || i == 3;
                            let dark = tl == (k == K::Groove);
                            for (t, dk) in [((0.0, 0.5), dark), ((0.5, 1.0), !dark)] {
                                self.sf.fill(
                                    &band(t.0, t.1).map(&cx.m),
                                    true,
                                    &Src::Solid(shade(cols[i], dk)),
                                    &cl,
                                    K::Normal,
                                );
                            }
                        }
                        _ => self.sf.fill(&band(0.0, 1.0).map(&cx.m), true, &src, &cl, K::Normal),
                    }
                }
            }
        }
    }
    fn outline(&mut self, b: Bid, cx: &Cx) {
        let x = self.b(b);
        let s = &x.style;
        let w = s.l(P::OutlineWidth).or0(0.0);
        let k = s.k(P::OutlineStyle);
        if k == K::None || w <= 0.0 || self.hit.is_some() || x.anon || s.k(P::Visibility) != K::Visible {
            return;
        }
        let o = s.l(P::OutlineOffset).or0(0.0);
        let r = Rect::new(0.0, 0.0, x.w, x.h).grow(o + w);
        let rd = radii(s, x.w, x.h).map(|c| if c.0 > 0.0 { (c.0 + o + w, c.1 + o + w) } else { (0.0, 0.0) });
        let mut st = (**s).clone();
        for (p, c, y) in [
            (P::BorderTopWidth, P::BorderTopColor, P::BorderTopStyle),
            (P::BorderRightWidth, P::BorderRightColor, P::BorderRightStyle),
            (P::BorderBottomWidth, P::BorderBottomColor, P::BorderBottomStyle),
            (P::BorderLeftWidth, P::BorderLeftColor, P::BorderLeftStyle),
        ] {
            st.set_l(p, Len::Px(w));
            st.set_c(c, s.c(P::OutlineColor));
            st.set_k(y, if k == K::Auto { K::Solid } else { k });
        }
        self.border(r, &rd, &[w; 4], &st, cx);
    }
    /// Thin overlay scrollbars on scrollable boxes.
    fn scrollbars(&mut self, b: Bid, cx: &Cx) {
        let x = self.b(b);
        let s = &x.style;
        if self.hit.is_some()
            || !self.caret
            || x.kind == Kind::Replaced
            || self.is_root_scroller(b)
            || s.m(P::ScrollbarWidth).is_some_and(|t| t[0].id() == "none")
        {
            return;
        }
        let (cw, ch) = (x.w - s.border(1) - s.border(3), x.h - s.border(0) - s.border(2));
        let o = self.d.ex(x.node).map_or((0.0, 0.0), |e| e.scroll);
        let c = Src::Solid(Color::new(0, 0, 0, 90));
        if matches!(s.k(P::OverflowY), K::Auto | K::Scroll) && x.sh > ch + 1.0 {
            let h = (ch * ch / x.sh).max(20.0);
            self.fill_rect(
                Rect::new(x.w - s.border(1) - 7.0, s.border(0) + o.1 / (x.sh - ch) * (ch - h), 5.0, h),
                &c,
                cx,
            );
        }
        if matches!(s.k(P::OverflowX), K::Auto | K::Scroll) && x.sw > cw + 1.0 {
            let w = (cw * cw / x.sw).max(20.0);
            self.fill_rect(
                Rect::new(s.border(3) + o.0 / (x.sw - cw) * (cw - w), x.h - s.border(2) - 7.0, w, 5.0),
                &c,
                cx,
            );
        }
    }
    fn clip_path(&self, t: &[Tk], x: &LBox) -> Option<(Path, bool)> {
        if let Tk::Url(u) = &t[0] {
            let id = u.strip_prefix('#')?;
            let n = self.d.descend(DOC).find(|k| self.d.attr(*k, "id") == Some(id))?;
            let mut p = Path::default();
            for k in self.d.kid_elems(n) {
                if let Some(q) = crate::svg::shape(self.d, k, x.w, x.h) {
                    p.append(&q);
                }
            }
            return Some((p, false));
        }
        let (n, a) = t[0].func()?;
        let (w, h) = (x.w, x.h);
        let (mut p, mut eo) = (Path::default(), false);
        let at = a.iter().position(|k| k.id() == "at");
        let c = at.map_or((w / 2.0, h / 2.0), |i| position(&a[i + 1..], w, h, 0.0, 0.0));
        match n {
            "inset" => {
                let r = a.iter().position(|k| k.id() == "round").unwrap_or(a.len());
                let v: Vec<&Tk> = a[..r].iter().collect();
                if v.is_empty() {
                    return None;
                }
                let g = |i: usize, b: f32| {
                    plain(
                        v[match (v.len(), i) {
                            (1, _) => 0,
                            (2, i) => i % 2,
                            (3, 3) => 1,
                            (_, i) => i.min(v.len() - 1),
                        }],
                        b,
                    )
                };
                let (tt, rr, bb, ll) = (g(0, h), g(1, w), g(2, h), g(3, w));
                let rad = a.get(r + 1).map_or(0.0, |k| plain(k, w));
                p.add_round(Rect::new(ll, tt, (w - ll - rr).max(0.0), (h - tt - bb).max(0.0)), &[(rad, rad); 4]);
            }
            "circle" => {
                let r = a.first().filter(|k| k.id() != "at").map_or(w.min(h) / 2.0, |k| match k.id() {
                    "farthest-side" => w.max(h) / 2.0,
                    "closest-side" => w.min(h) / 2.0,
                    _ => plain(k, w.hypot(h) / 1.41421),
                });
                p = Path::ellipse(c.0, c.1, r, r);
            }
            "ellipse" => {
                let v: Vec<&Tk> = a[..at.unwrap_or(a.len())].iter().collect();
                p = Path::ellipse(
                    c.0,
                    c.1,
                    v.first().map_or(w / 2.0, |k| plain(k, w)),
                    v.get(1).map_or(h / 2.0, |k| plain(k, h)),
                );
            }
            "polygon" => {
                for q in commas(a) {
                    if q[0].id() == "evenodd" {
                        eo = true;
                        continue;
                    }
                    if q.len() >= 2 {
                        p.line_to(plain(&q[0], w), plain(&q[1], h));
                    }
                }
                p.close();
            }
            "path" => {
                if let Some(Tk::Str(s)) = a.last() {
                    p = crate::svg::path(s);
                }
            }
            _ => return None,
        }
        Some((p, eo))
    }
    // ------------------------------------------------------------ replaced content
    fn replaced(&mut self, b: Bid, cx: &Cx) {
        let x = self.b(b);
        let s = x.style.clone();
        if self.hit.is_some() || s.k(P::Visibility) != K::Visible {
            return;
        }
        let p = x.pad;
        let r = Rect::new(
            s.border(3) + p[3],
            s.border(0) + p[0],
            x.w - s.border(1) - s.border(3) - p[1] - p[3],
            x.h - s.border(0) - s.border(2) - p[0] - p[2],
        );
        if r.empty() {
            return;
        }
        let (n, d) = (x.node, self.d);
        let fit = |iw: f32, ih: f32| -> Rect {
            let k = s.k(P::ObjectFit);
            let (w, h) = match k {
                K::Fill => (r.w, r.h),
                K::None => (iw, ih),
                _ => {
                    let f = if k == K::Cover { (r.w / iw).max(r.h / ih) } else { (r.w / iw).min(r.h / ih) };
                    let f = if k == K::ScaleDown { f.min(1.0) } else { f };
                    (iw * f, ih * f)
                }
            };
            let o = s.m(P::ObjectPosition).map_or(((r.w - w) / 2.0, (r.h - h) / 2.0), |t| position(t, r.w, r.h, w, h));
            Rect::new(r.x + o.0, r.y + o.1, w, h)
        };
        match d.tag(n) {
            "img" | "iframe" => {
                if let Some(i) = d.ex(n).and_then(|e| e.image.clone()) {
                    let z = i.size();
                    if z.0 > 0.0 {
                        let q = fit(z.0, z.1);
                        self.draw_image(&i, q, &cx.m, &cx.clip);
                    }
                }
            }
            "canvas" => {
                if let Some(g) = d.ex(n).and_then(|e| e.gl.as_ref()) {
                    let mut g = g.borrow_mut();
                    let b = g.picture();
                    let q = fit(b.w as f32, b.h as f32);
                    let mm = cx.m.mul(&Mat::shift(q.x, q.y)).mul(&Mat::scale(q.w / b.w as f32, q.h / b.h as f32));
                    if let Some(inv) = mm.inv() {
                        let s = Src::Img(&b, inv, false, false, true);
                        self.sf.fill(&Path::rect(q).map(&cx.m), false, &s, &cx.clip, K::Normal);
                    }
                    g.painted();
                } else if let Some(c) = d.ex(n).and_then(|e| e.canvas.as_ref()) {
                    let sf = &c.sf;
                    let q = fit(sf.w as f32, sf.h as f32);
                    let mm = cx.m.mul(&Mat::shift(q.x, q.y)).mul(&Mat::scale(q.w / sf.w as f32, q.h / sf.h as f32));
                    if let Some(inv) = mm.inv() {
                        let b = Bitmap { w: sf.w as u32, h: sf.h as u32, px: sf.px.clone() };
                        self.sf.fill(
                            &Path::rect(q).map(&cx.m),
                            false,
                            &Src::Img(&b, inv, false, false, true),
                            &cx.clip,
                            K::Normal,
                        );
                    }
                }
            }
            "svg" => crate::svg::draw(&mut self.sf, d, n, r, &cx.m, &cx.clip),
            "video" => {
                let m = d.ex(n).and_then(|e| e.media.as_ref());
                let old = m.and_then(|m| (m.w > 0).then(|| fit(m.w as f32, m.h as f32)));
                let pic = m.zip(old).and_then(|(m, q)| {
                    // Large pictures are made smaller while they are converted.
                    let k = (m.w as f32 / (q.w * cx.m.zoom() * self.scale).max(1.0)) as usize;
                    m.bitmap(k.clamp(1, 8))
                });
                let q = old.unwrap_or(r);
                if let Some(b) = pic {
                    let mm = cx.m.mul(&Mat::shift(q.x, q.y)).mul(&Mat::scale(q.w / b.w as f32, q.h / b.h as f32));
                    if let Some(inv) = mm.inv() {
                        let mut clip = cx.clip.clone();
                        if cx.m.axis() {
                            clip.r = clip.r.cut(snap(cx.m.rect(r)));
                        }
                        let sharp = b.w as f32 == q.w * cx.m.zoom();
                        let src = Src::Img(&b, inv, false, false, !sharp);
                        if cx.m.axis() {
                            self.sf.rect(snap(cx.m.rect(q)), &src, &clip, K::Normal);
                        } else {
                            self.sf.fill(&Path::rect(q).map(&cx.m), false, &src, &clip, K::Normal);
                        }
                    }
                } else if let Some(i) = d.ex(n).and_then(|e| e.image.clone()).filter(|i| i.size().0 > 0.0) {
                    let z = i.size();
                    self.draw_image(&i, fit(z.0, z.1), &cx.m, &cx.clip);
                }
                crate::player::controls(d, n, r, &control_font(&s), &mut self.sf, &cx.m, &cx.clip);
            }
            "audio" => crate::player::controls(d, n, r, &control_font(&s), &mut self.sf, &cx.m, &cx.clip),
            "input" | "textarea" | "select" => self.control(x, &s, r, cx),
            "progress" | "meter" => {
                let f = |k: &str, df: f32| d.attr(n, k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(df);
                let v = ((f("value", 0.0) - f("min", 0.0)) / (f("max", 1.0) - f("min", 0.0)).max(1e-6)).clamp(0.0, 1.0);
                let q = Rect::new(r.x, r.y + (r.h - 8.0).max(0.0) / 2.0, r.w, r.h.min(8.0));
                let rd = [(q.h / 2.0, q.h / 2.0); 4];
                self.sf.fill(
                    &Path::round(q, &rd).map(&cx.m),
                    false,
                    &Src::Solid(Color::new(239, 239, 239, 255)),
                    &cx.clip,
                    K::Normal,
                );
                let c = if d.tag(n) == "meter" { Color::new(16, 124, 16, 255) } else { Color::new(0, 117, 255, 255) };
                if v > 0.0 {
                    self.sf.fill(
                        &Path::round(Rect { w: (q.w * v).max(q.h.min(q.w)), ..q }, &rd).map(&cx.m),
                        false,
                        &Src::Solid(c),
                        &cx.clip,
                        K::Normal,
                    );
                }
            }
            _ => {}
        }
    }
    fn control(&mut self, x: &LBox, s: &Rc<Style>, r: Rect, cx: &Cx) {
        let (n, d) = (x.node, self.d);
        let ty = if d.tag(n) == "input" {
            d.attr(n, "type").unwrap_or("text").to_ascii_lowercase()
        } else {
            d.tag(n).into()
        };
        let on = d.checked(n);
        let dis = d.disabled(n);
        let accent = {
            let c = s.c_raw(P::AccentColor);
            if c == Color::CURRENT {
                Color::new(0, 117, 255, 255)
            } else {
                c
            }
        };
        let accent = if dis { Color::new(203, 203, 203, 255) } else { accent };
        let gray = Color::new(118, 118, 118, 255);
        let fill =
            |p: &mut Self, q: &Path, c: Color| p.sf.fill(&q.map(&cx.m), false, &Src::Solid(c), &cx.clip, K::Normal);
        let tx = Tx::new(s);
        let mt = tx.set.metrics(s.em());
        let auto = s.k(P::Appearance) != K::None;
        match ty.as_str() {
            "checkbox" if auto => {
                let rd = [(2.0, 2.0); 4];
                if on {
                    fill(self, &Path::round(r, &rd), accent);
                    let mut p = Path::default();
                    let f = |u: f32, v: f32| (r.x + r.w * u, r.y + r.h * v);
                    let (a, b, c) = (f(0.22, 0.52), f(0.42, 0.72), f(0.79, 0.28));
                    p.move_to(a.0, a.1);
                    p.line_to(b.0, b.1);
                    p.line_to(c.0, c.1);
                    let q = p.stroke(r.w * 0.14, K::Butt, K::Miter, 4.0, &[], 0.0, 1.0);
                    fill(self, &q, Color::WHITE);
                } else {
                    fill(self, &Path::round(r, &rd), gray);
                    fill(self, &Path::round(r.grow(-1.0), &[(1.0, 1.0); 4]), Color::WHITE);
                }
            }
            "radio" if auto => {
                let (cx0, cy, q) = (r.x + r.w / 2.0, r.y + r.h / 2.0, r.w.min(r.h) / 2.0);
                fill(self, &Path::ellipse(cx0, cy, q, q), if on { accent } else { gray });
                fill(self, &Path::ellipse(cx0, cy, q - 1.0, q - 1.0), Color::WHITE);
                if on {
                    fill(self, &Path::ellipse(cx0, cy, q * 0.6, q * 0.6), accent);
                }
            }
            "checkbox" | "radio" | "hidden" | "image" => {}
            "range" => {
                let f = |k: &str, df: f32| d.attr(n, k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(df);
                let (lo, hi) = (f("min", 0.0), f("max", 100.0));
                let v = d.value(n).parse::<f32>().unwrap_or((lo + hi) / 2.0);
                let t = ((v - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0);
                let q = Rect::new(r.x, r.y + r.h / 2.0 - 4.0, r.w, 8.0);
                fill(self, &Path::round(q, &[(4.0, 4.0); 4]), Color::new(205, 205, 205, 255));
                fill(self, &Path::round(q.grow(-1.0), &[(3.0, 3.0); 4]), Color::new(239, 239, 239, 255));
                let kx = r.x + 8.0 + (r.w - 16.0) * t;
                if auto {
                    fill(self, &Path::round(Rect { w: (kx - r.x).max(8.0), ..q }, &[(4.0, 4.0); 4]), accent);
                    fill(self, &Path::ellipse(kx, r.y + r.h / 2.0, 8.0, 8.0), accent);
                }
            }
            "color" => {
                let c = hex_color(&d.value(n));
                self.fill_rect(r.grow(-2.0), &Src::Solid(c), cx);
            }
            "submit" | "button" | "reset" => {
                let t = button_text(d, n);
                let w = tx.width(&t);
                draw_text(
                    &mut self.sf,
                    &tx,
                    &t,
                    r.x + (r.w - w) / 2.0,
                    r.y + (r.h - mt.0 - mt.1) / 2.0 + mt.0,
                    0.0,
                    &Src::Solid(s.c(P::Color)),
                    &cx.m,
                    &cx.clip,
                );
            }
            "file" => {
                let w = tx.width("Choose File");
                let b = Rect::new(r.x, r.y, w + 12.0, r.h);
                fill(self, &Path::round(b, &[(3.0, 3.0); 4]), gray);
                fill(self, &Path::round(b.grow(-1.0), &[(2.0, 2.0); 4]), Color::new(239, 239, 239, 255));
                let y = r.y + (r.h - mt.0 - mt.1) / 2.0 + mt.0;
                draw_text(
                    &mut self.sf,
                    &tx,
                    "Choose File",
                    r.x + 6.0,
                    y,
                    0.0,
                    &Src::Solid(Color::BLACK),
                    &cx.m,
                    &cx.clip,
                );
                let v = d.value(n);
                draw_text(
                    &mut self.sf,
                    &tx,
                    if v.is_empty() { "No file chosen" } else { &v },
                    r.x + w + 18.0,
                    y,
                    0.0,
                    &Src::Solid(s.c(P::Color)),
                    &cx.m,
                    &cx.clip,
                );
            }
            "select" => {
                let multi = d.attr(n, "multiple").is_some() || d.attr(n, "size").is_some_and(|v| v != "1");
                let lh = line_height(s, &tx);
                if multi {
                    for (i, o) in d.options(n).iter().enumerate() {
                        let y = r.y + i as f32 * (lh + 2.0);
                        if y > r.y + r.h {
                            break;
                        }
                        if d.checked(*o) {
                            self.fill_rect(
                                Rect::new(r.x, y, r.w, lh + 2.0),
                                &Src::Solid(Color::new(206, 206, 206, 255)),
                                cx,
                            );
                        }
                        draw_text(
                            &mut self.sf,
                            &tx,
                            &option_text(d, *o),
                            r.x + 2.0,
                            y + mt.0,
                            0.0,
                            &Src::Solid(s.c(P::Color)),
                            &cx.m,
                            &cx.clip,
                        );
                    }
                    return;
                }
                let o = d.selected(n);
                let rtl = s.k(P::Direction) == K::Rtl;
                if o != 0 {
                    let t = option_text(d, o);
                    draw_text(
                        &mut self.sf,
                        &tx,
                        &t,
                        if rtl { r.x + r.w - 4.0 - tx.width(&t) } else { r.x + 4.0 },
                        r.y + (r.h - mt.0 - mt.1) / 2.0 + mt.0,
                        0.0,
                        &Src::Solid(s.c(P::Color)),
                        &cx.m,
                        &cx.clip,
                    );
                }
                if auto {
                    let (ax, ay) = (if rtl { r.x + 6.0 } else { r.x + r.w - 14.0 }, r.y + r.h / 2.0 - 2.0);
                    let mut p = Path::default();
                    p.move_to(ax, ay);
                    p.line_to(ax + 4.0, ay + 4.0);
                    p.line_to(ax + 8.0, ay);
                    let q = p.stroke(2.0, K::Butt, K::Miter, 4.0, &[], 0.0, 1.0);
                    fill(self, &q, s.c(P::Color));
                }
            }
            _ => {
                let area = ty == "textarea";
                let v = d.value(n);
                let show = if ty == "password" { "•".repeat(v.chars().count()) } else { v.clone() };
                let ph = v.is_empty();
                let (t, st) = if ph {
                    (
                        d.attr(n, "placeholder").unwrap_or("").to_string(),
                        self.st.pseudo.get(&(n, 3)).cloned().unwrap_or_else(|| s.clone()),
                    )
                } else {
                    (show.clone(), s.clone())
                };
                let tx2 = if ph { Tx::new(&st) } else { tx.clone() };
                let lh = line_height(s, &tx);
                let caret = d.ex(n).map_or((v.len(), v.len()), |e| {
                    if e.value.is_some() || e.caret.1 > 0 {
                        e.caret
                    } else {
                        (v.len(), v.len())
                    }
                });
                let col = Src::Solid(st.c(P::Color));
                let mut c = cx.clone();
                c.clip.r = c.clip.r.cut(cx.m.rect(r));
                let focus = d.focus == n && self.caret;
                let pre = |s: &str| if ty == "password" { "•".repeat(s.chars().count()) } else { s.to_string() };
                let sel = (caret.0.min(caret.1).min(v.len()), caret.0.max(caret.1).min(v.len()));
                if area {
                    let o = d.ex(n).map_or(0.0, |e| e.scroll.1);
                    let mut y = r.y - o;
                    let right = lead_of(s);
                    let lead = |l: &str| if right { (r.w - tx2.width(l)).max(0.0) } else { 0.0 };
                    for (ls, line) in wrap_lines(&t, r.w, &tx2) {
                        if y + lh > r.y && y < r.y + r.h {
                            draw_text(
                                &mut self.sf,
                                &tx2,
                                line,
                                r.x + lead(line),
                                y + (lh - mt.0 - mt.1) / 2.0 + mt.0,
                                0.0,
                                &col,
                                &c.m,
                                &c.clip,
                            );
                        }
                        if focus && !ph && caret.1 >= ls && caret.1 <= ls + line.len() || focus && ph && ls == 0 {
                            let q = tx.caret(line, (caret.1 - ls).min(line.len()) * (!ph) as usize);
                            let q = q + lead(line);
                            self.fill_rect(
                                Rect::new(r.x + q, y + 1.0, 1.0, lh - 2.0),
                                &Src::Solid(s.c(P::CaretColor)),
                                &c,
                            );
                        }
                        y += lh;
                    }
                } else {
                    let w = tx2.width(&t);
                    let all = pre(&v);
                    let cxp = tx.caret(&all, pre(&v[..caret.1.min(v.len())]).len());
                    let shift = if focus && cxp > r.w - 2.0 { cxp - r.w + 2.0 } else { 0.0 };
                    let x0 = r.x - shift
                        + match s.k(P::TextAlign) {
                            K::Center => ((r.w - w) / 2.0).max(0.0),
                            _ if lead_of(s) => (r.w - w).max(0.0),
                            _ => 0.0,
                        };
                    let y = r.y + (r.h - mt.0 - mt.1) / 2.0;
                    if focus && sel.1 > sel.0 {
                        for (a, b) in tx.ranges(&all, pre(&v[..sel.0]).len(), pre(&v[..sel.1]).len()) {
                            self.fill_rect(
                                Rect::new(x0 + a, y, b - a, mt.0 + mt.1),
                                &Src::Solid(Color::new(173, 214, 255, 255)),
                                &c,
                            );
                        }
                    }
                    draw_text(&mut self.sf, &tx2, &t, x0, y + mt.0, 0.0, &col, &c.m, &c.clip);
                    if focus && sel.0 == sel.1 {
                        self.fill_rect(Rect::new(x0 + cxp, y, 1.0, mt.0 + mt.1), &Src::Solid(s.c(P::CaretColor)), &c);
                    }
                }
            }
        }
    }
}
/// Whether the text of a control ends at the right side.
pub fn lead_of(s: &Style) -> bool {
    let rtl = s.k(P::Direction) == K::Rtl;
    match s.k(P::TextAlign) {
        K::Right => true,
        K::Start => rtl,
        K::End => !rtl,
        _ => false,
    }
}
/// Greedy wrapping for textareas: (byte offset, line).
pub fn wrap_lines<'t>(t: &'t str, w: f32, tx: &Tx) -> Vec<(usize, &'t str)> {
    let mut o = vec![];
    let mut at = 0;
    for l in t.split('\n') {
        let mut st = 0;
        let (mut x, mut brk) = (0.0, 0);
        let mut i = 0;
        for p in text::pieces(l) {
            let pw = tx.width(p);
            if p != " " && x + pw > w && brk > st {
                o.push((at + st, &l[st..brk]));
                st = brk;
                x = tx.width(&l[st..i]);
            }
            x += pw;
            i += p.len();
            if p == " " {
                brk = i;
            }
        }
        o.push((at + st, &l[st..]));
        at += l.len() + 1;
    }
    o
}
fn hex_color(s: &str) -> Color {
    color(&Tk::Hash(s.trim_start_matches('#').into())).unwrap_or(Color::BLACK)
}
fn snap(r: Rect) -> Rect {
    let (x, y) = (r.x.round(), r.y.round());
    Rect::new(x, y, (r.x + r.w).round() - x, (r.y + r.h).round() - y)
}
pub fn point_in(p: &Path, x: f32, y: f32, eo: bool) -> bool {
    let mut w = 0;
    for (c, _) in p.flatten(1.0) {
        for i in 0..c.len() {
            let (a, b) = (c[i], c[(i + 1) % c.len()]);
            if (a.1 <= y) != (b.1 <= y) {
                let t = (y - a.1) / (b.1 - a.1);
                if a.0 + t * (b.0 - a.0) > x {
                    w += if b.1 > a.1 { 1 } else { -1 };
                }
            }
        }
    }
    if eo {
        w % 2 != 0
    } else {
        w != 0
    }
}
fn blur_extent(t: &[Tk]) -> f32 {
    t.iter()
        .filter_map(|k| k.func())
        .map(|(n, a)| match n {
            "blur" => a.first().map_or(0.0, |k| plain(k, 0.0)) * 3.0,
            "drop-shadow" => a.iter().filter(|k| color(k).is_none()).map(|k| plain(k, 0.0).abs() * 2.0).sum(),
            _ => 0.0,
        })
        .sum()
}
/// Applies a filter list to a layer.
pub fn filter(l: &mut Surf, t: &[Tk], zoom: f32, cur: Color) {
    for (n, a) in t.iter().filter_map(|k| k.func()) {
        let v = a.first().map_or(1.0, |k| match k {
            Tk::Pct(p) => p / 100.0,
            k => plain(k, 1.0),
        });
        let (w, h) = (l.w as usize, l.h as usize);
        let mat = |l: &mut Surf, m: [f32; 9]| {
            for p in &mut l.px {
                let [r, g, b, a] = p.to_le_bytes();
                let (r, g, b) = (r as f32, g as f32, b as f32);
                let q = |i: usize| (m[i] * r + m[i + 1] * g + m[i + 2] * b).round().clamp(0.0, a as f32) as u8;
                *p = u32::from_le_bytes([q(0), q(3), q(6), a]);
            }
        };
        let lin = |l: &mut Surf, k: f32, o: f32| {
            for p in &mut l.px {
                let [r, g, b, a] = p.to_le_bytes();
                let q = |c: u8| (c as f32 * k + o * a as f32).round().clamp(0.0, a as f32) as u8;
                *p = u32::from_le_bytes([q(r), q(g), q(b), a]);
            }
        };
        match n {
            "blur" => blur_px(&mut l.px, w, h, v * zoom * (!a.is_empty()) as i32 as f32),
            "brightness" => lin(l, v, 0.0),
            "contrast" => lin(l, v, 0.5 - 0.5 * v),
            "invert" => lin(l, 1.0 - 2.0 * v, v),
            "opacity" => {
                for p in &mut l.px {
                    *p = u32::from_le_bytes(p.to_le_bytes().map(|c| (c as f32 * v.clamp(0.0, 1.0)).round() as u8));
                }
            }
            "grayscale" | "saturate" => {
                let s = if n == "grayscale" { 1.0 - v.min(1.0) } else { v };
                mat(
                    l,
                    [
                        0.213 + 0.787 * s,
                        0.715 - 0.715 * s,
                        0.072 - 0.072 * s,
                        0.213 - 0.213 * s,
                        0.715 + 0.285 * s,
                        0.072 - 0.072 * s,
                        0.213 - 0.213 * s,
                        0.715 - 0.715 * s,
                        0.072 + 0.928 * s,
                    ],
                );
            }
            "sepia" => {
                let s = 1.0 - v.min(1.0);
                mat(
                    l,
                    [
                        0.393 + 0.607 * s,
                        0.769 - 0.769 * s,
                        0.189 - 0.189 * s,
                        0.349 - 0.349 * s,
                        0.686 + 0.314 * s,
                        0.168 - 0.168 * s,
                        0.272 - 0.272 * s,
                        0.534 - 0.534 * s,
                        0.131 + 0.869 * s,
                    ],
                );
            }
            "hue-rotate" => {
                let (s, c) = v.to_radians().sin_cos();
                mat(
                    l,
                    [
                        0.213 + c * 0.787 - s * 0.213,
                        0.715 - c * 0.715 - s * 0.715,
                        0.072 - c * 0.072 + s * 0.928,
                        0.213 - c * 0.213 + s * 0.143,
                        0.715 + c * 0.285 + s * 0.140,
                        0.072 - c * 0.072 - s * 0.283,
                        0.213 - c * 0.213 - s * 0.787,
                        0.715 - c * 0.715 + s * 0.715,
                        0.072 + c * 0.928 + s * 0.072,
                    ],
                );
            }
            "drop-shadow" => {
                let k: Vec<f32> = a.iter().filter(|k| color(k).is_none()).map(|k| plain(k, 0.0) * zoom).collect();
                let c = a.iter().find_map(color).filter(|c| *c != Color::CURRENT).unwrap_or(cur);
                let (dx, dy, b) = (
                    k.first().map_or(0.0, |v| v.round()) as i32,
                    k.get(1).map_or(0.0, |v| v.round()) as i32,
                    k.get(2).copied().unwrap_or(0.0),
                );
                let mut s = Surf::new(l.x, l.y, l.w, l.h);
                let c = pre(c).to_le_bytes();
                for y in 0..l.h {
                    for x in 0..l.w {
                        let (sx, sy) = (x - dx, y - dy);
                        if sx >= 0 && sy >= 0 && sx < l.w && sy < l.h {
                            let al = l.px[(sy * l.w + sx) as usize] >> 24;
                            s.px[(y * l.w + x) as usize] = u32::from_le_bytes(c.map(|v| (v as u32 * al / 255) as u8));
                        }
                    }
                }
                blur_px(&mut s.px, w, h, b / 2.0);
                for (p, q) in l.px.iter_mut().zip(&s.px) {
                    *p = over(*p, *q);
                }
            }
            _ => {}
        }
    }
}
/// Offset of a sticky box from its static place.
pub fn sticky(d: &Dom, t: &Tree, b: Bid, scroll: (f32, f32), view: (f32, f32)) -> (f32, f32) {
    let x = &t.b[b as usize];
    let s = &x.style;
    // Nearest scroll container.
    let mut p = up(&t.b, b);
    while p > 1
        && !(t.b[p as usize].style.clips() && t.b[p as usize].node != d.html() && d.tag(t.b[p as usize].node) != "body")
    {
        p = up(&t.b, p);
    }
    let (bx, by) = origin(&t.b, b);
    let (vx, vy, vw, vh) = if p <= 1 {
        (scroll.0, scroll.1, view.0, view.1)
    } else {
        let q = &t.b[p as usize];
        let o = origin(&t.b, p);
        let sc = d.ex(q.node).map_or((0.0, 0.0), |e| e.scroll);
        (
            o.0 + q.style.border(3) + sc.0,
            o.1 + q.style.border(0) + sc.1,
            q.w - q.style.border(1) - q.style.border(3),
            q.h - q.style.border(0) - q.style.border(2),
        )
    };
    let c = up(&t.b, b);
    let cb = &t.b[c as usize];
    let (cx, cy) = origin(&t.b, c);
    let (mut dx, mut dy) = (0.0f32, 0.0f32);
    if let Some(v) = s.l(P::Top).px(vh) {
        dy = (vy + v - by).max(0.0).min((cy + cb.h - cb.style.border(2) - cb.pad[2] - by - x.h).max(0.0));
    }
    if dy == 0.0 {
        if let Some(v) = s.l(P::Bottom).px(vh) {
            dy = (vy + vh - v - x.h - by).min(0.0).max((cy + cb.style.border(0) + cb.pad[0] - by).min(0.0));
        }
    }
    if let Some(v) = s.l(P::Left).px(vw) {
        dx = (vx + v - bx).max(0.0).min((cx + cb.w - cb.style.border(1) - cb.pad[1] - bx - x.w).max(0.0));
    }
    (dx, dy)
}
/// Maps a rectangle in a box's coordinates to the viewport, applying
/// transforms, scrolling and sticky offsets of all ancestors.
pub fn to_client(d: &Dom, t: &Tree, b: Bid, r: Rect, scroll: (f32, f32), view: (f32, f32)) -> Rect {
    let mut r = r;
    let mut i = b;
    let mut fixed = false;
    // Scroll offsets of ancestors that do not contain an absolute box are
    // skipped.
    let mut skip_abs = false;
    while i > 1 {
        let x = &t.b[i as usize];
        let s = &x.style;
        if s.transformed() {
            r = box_matrix(s, x.w, x.h).rect(r);
            fixed = false;
        }
        r.x += x.x;
        r.y += x.y;
        match s.k(P::Position) {
            K::Sticky => {
                let o = sticky(d, t, i, scroll, view);
                r.x += o.0;
                r.y += o.1;
            }
            K::Fixed => fixed = true,
            K::Absolute => skip_abs = true,
            _ => {}
        }
        let p = up(&t.b, i);
        if p > 1 {
            let q = &t.b[p as usize];
            if q.style.positioned() || q.style.transformed() {
                skip_abs = false;
            }
            let root = q.node == d.html() || d.tag(q.node) == "body";
            if q.style.clips() && !root && !fixed && !skip_abs {
                let o = d.ex(q.node).map_or((0.0, 0.0), |e| e.scroll);
                r.x -= o.0;
                r.y -= o.1;
            }
        }
        i = p;
    }
    if !fixed {
        r.x -= scroll.0;
        r.y -= scroll.1;
    }
    r
}
/// First baseline below a box's top edge, looking into its children.
fn first_base(b: &[LBox], i: Bid) -> Option<f32> {
    let x = &b[i as usize];
    if let Some(l) = x.ifc.as_ref().and_then(|i| i.lines.first()) {
        return Some(l.y + l.base);
    }
    x.kids
        .iter()
        .filter(|k| !b[**k as usize].style.out_of_flow() && !b[**k as usize].style.floating())
        .find_map(|k| first_base(b, *k).map(|v| v + b[*k as usize].y))
}
