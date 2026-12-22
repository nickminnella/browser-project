//! SVG rendering straight from the DOM and its computed styles.
use crate::css::*;
use crate::dom::*;
use crate::paint::{draw_text, plain, transform_of};
use crate::raster::*;
use crate::text::Tx;
use std::rc::Rc;

fn nums(s: &str) -> Vec<f32> {
    let mut p = Num { b: s.as_bytes(), i: 0 };
    let mut v = vec![];
    while let Some(n) = p.num() {
        v.push(n);
    }
    v
}
struct Num<'a> {
    b: &'a [u8],
    i: usize,
}
impl Num<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b',' | b'\n' | b'\t' | b'\r') {
            self.i += 1;
        }
    }
    fn num(&mut self) -> Option<f32> {
        self.ws();
        let st = self.i;
        let b = self.b;
        let at = |i: usize| b.get(i).copied().unwrap_or(0);
        if matches!(at(self.i), b'+' | b'-') {
            self.i += 1;
        }
        let d0 = self.i;
        while at(self.i).is_ascii_digit() {
            self.i += 1;
        }
        if at(self.i) == b'.' {
            self.i += 1;
            while at(self.i).is_ascii_digit() {
                self.i += 1;
            }
        }
        if self.i == d0 {
            self.i = st;
            return None;
        }
        if matches!(at(self.i), b'e' | b'E')
            && (at(self.i + 1).is_ascii_digit()
                || matches!(at(self.i + 1), b'+' | b'-') && at(self.i + 2).is_ascii_digit())
        {
            self.i += 2;
            while at(self.i).is_ascii_digit() {
                self.i += 1;
            }
        }
        std::str::from_utf8(&b[st..self.i]).ok()?.parse().ok()
    }
    fn flag(&mut self) -> Option<bool> {
        self.ws();
        let c = *self.b.get(self.i)?;
        self.i += 1;
        Some(c == b'1')
    }
}
/// Parses path data.
pub fn path(s: &str) -> Path {
    let mut p = Path::default();
    let mut n = Num { b: s.as_bytes(), i: 0 };
    let (mut x, mut y, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut c = 0u8;
    let mut last = (0.0, 0.0, 0u8);
    loop {
        n.ws();
        let Some(k) = n.b.get(n.i) else { break };
        if k.is_ascii_alphabetic() {
            c = *k;
            n.i += 1;
        } else if c == b'M' {
            c = b'L';
        } else if c == b'm' {
            c = b'l';
        } else if matches!(c, 0 | b'z' | b'Z') {
            break;
        }
        let rel = c.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        macro_rules! g {
            () => {
                match n.num() {
                    Some(v) => v,
                    None => return p,
                }
            };
        }
        let mut ctl = (0.0, 0.0, 0u8);
        match c.to_ascii_uppercase() {
            b'M' => {
                x = g!() + ox;
                y = g!() + oy;
                sx = x;
                sy = y;
                p.move_to(x, y);
            }
            b'L' => {
                x = g!() + ox;
                y = g!() + oy;
                p.line_to(x, y);
            }
            b'H' => {
                x = g!() + ox;
                p.line_to(x, y);
            }
            b'V' => {
                y = g!() + oy;
                p.line_to(x, y);
            }
            b'C' => {
                let (a, b, d, e) = (g!() + ox, g!() + oy, g!() + ox, g!() + oy);
                x = g!() + ox;
                y = g!() + oy;
                p.cubic_to(a, b, d, e, x, y);
                ctl = (d, e, b'C');
            }
            b'S' => {
                let (a, b) = if last.2 == b'C' { (2.0 * x - last.0, 2.0 * y - last.1) } else { (x, y) };
                let (d, e) = (g!() + ox, g!() + oy);
                x = g!() + ox;
                y = g!() + oy;
                p.cubic_to(a, b, d, e, x, y);
                ctl = (d, e, b'C');
            }
            b'Q' => {
                let (a, b) = (g!() + ox, g!() + oy);
                x = g!() + ox;
                y = g!() + oy;
                p.quad_to(a, b, x, y);
                ctl = (a, b, b'Q');
            }
            b'T' => {
                let (a, b) = if last.2 == b'Q' { (2.0 * x - last.0, 2.0 * y - last.1) } else { (x, y) };
                x = g!() + ox;
                y = g!() + oy;
                p.quad_to(a, b, x, y);
                ctl = (a, b, b'Q');
            }
            b'A' => {
                let (mut rx, mut ry, rot) = (g!().abs(), g!().abs(), g!().to_radians());
                let (Some(la), Some(sw)) = (n.flag(), n.flag()) else { return p };
                let (ex, ey) = (g!() + ox, g!() + oy);
                if rx == 0.0 || ry == 0.0 {
                    p.line_to(ex, ey);
                } else if ex != x || ey != y {
                    let (s, c) = rot.sin_cos();
                    let (dx, dy) = ((x - ex) / 2.0, (y - ey) / 2.0);
                    let (x1, y1) = (c * dx + s * dy, -s * dx + c * dy);
                    let l = (x1 / rx).powi(2) + (y1 / ry).powi(2);
                    if l > 1.0 {
                        rx *= l.sqrt();
                        ry *= l.sqrt();
                    }
                    let q = ((rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1)
                        / (rx * rx * y1 * y1 + ry * ry * x1 * x1))
                        .max(0.0)
                        .sqrt()
                        * if la == sw { -1.0 } else { 1.0 };
                    let (cx1, cy1) = (q * rx * y1 / ry, -q * ry * x1 / rx);
                    let (cx, cy) = (c * cx1 - s * cy1 + (x + ex) / 2.0, s * cx1 + c * cy1 + (y + ey) / 2.0);
                    let a0 = ((y1 - cy1) / ry).atan2((x1 - cx1) / rx);
                    let mut da = ((-y1 - cy1) / ry).atan2((-x1 - cx1) / rx) - a0;
                    let tau = std::f32::consts::TAU;
                    if sw && da < 0.0 {
                        da += tau;
                    } else if !sw && da > 0.0 {
                        da -= tau;
                    }
                    p.arc(cx, cy, rx, ry, rot, a0, a0 + da);
                }
                x = ex;
                y = ey;
            }
            b'Z' => {
                p.close();
                x = sx;
                y = sy;
            }
            _ => break,
        }
        last = ctl;
    }
    p
}
fn len(d: &Dom, n: Id, k: &str, base: f32, df: f32) -> f32 {
    let Some(v) = d.attr(n, k) else { return df };
    let em = d.elem(n).and_then(|e| e.style.as_ref()).map_or(16.0, |s| s.em());
    let c = Ctx { em, rem: 16.0, vw: 0.0, vh: 0.0, lh: 0.0 };
    tokens(v).first().and_then(|t| c.len(t)).map_or(df, |l| l.or0(base))
}
/// Geometry of a basic shape element.
pub fn shape(d: &Dom, n: Id, w: f32, h: f32) -> Option<Path> {
    let f = |k: &str, b: f32| len(d, n, k, b, 0.0);
    Some(match d.tag(n) {
        "path" => path(d.attr(n, "d")?),
        "rect" => {
            let (rx, ry) = (d.attr(n, "rx").map(|_| f("rx", w)), d.attr(n, "ry").map(|_| f("ry", h)));
            let (rw, rh) = (f("width", w), f("height", h));
            if rw <= 0.0 || rh <= 0.0 {
                return None;
            }
            let rx0 = rx.or(ry).unwrap_or(0.0).min(rw / 2.0);
            let ry0 = ry.or(rx).unwrap_or(0.0).min(rh / 2.0);
            Path::round(Rect::new(f("x", w), f("y", h), rw, rh), &[(rx0, ry0); 4])
        }
        "circle" => {
            let r = f("r", (w * w + h * h).sqrt() / 1.41421);
            Path::ellipse(f("cx", w), f("cy", h), r, r)
        }
        "ellipse" => Path::ellipse(f("cx", w), f("cy", h), f("rx", w), f("ry", h)),
        "line" => {
            let mut p = Path::default();
            p.move_to(f("x1", w), f("y1", h));
            p.line_to(f("x2", w), f("y2", h));
            p
        }
        "polyline" | "polygon" => {
            let v = nums(d.attr(n, "points")?);
            let mut p = Path::default();
            for c in v.chunks_exact(2) {
                p.line_to(c[0], c[1]);
            }
            if d.tag(n) == "polygon" {
                p.close();
            }
            p
        }
        _ => return None,
    })
}
/// Matrix that maps a viewBox into a viewport.
fn view(d: &Dom, n: Id, w: f32, h: f32) -> (Mat, f32, f32) {
    let v = d.attr(n, "viewBox").map(nums).unwrap_or_default();
    if v.len() != 4 || v[2] <= 0.0 || v[3] <= 0.0 {
        return (Mat::ID, w, h);
    }
    let pa = d.attr(n, "preserveAspectRatio").unwrap_or("xMidYMid");
    let (sx, sy) = (w / v[2], h / v[3]);
    if pa.starts_with("none") {
        return (Mat::scale(sx, sy).mul(&Mat::shift(-v[0], -v[1])), v[2], v[3]);
    }
    let s = if pa.contains("slice") { sx.max(sy) } else { sx.min(sy) };
    let al = |a: &str, b: &str, free: f32| {
        if pa.contains(a) {
            0.0
        } else if pa.contains(b) {
            free
        } else {
            free / 2.0
        }
    };
    (
        Mat::shift(al("xMin", "xMax", w - v[2] * s), al("YMin", "YMax", h - v[3] * s))
            .mul(&Mat::scale(s, s))
            .mul(&Mat::shift(-v[0], -v[1])),
        v[2],
        v[3],
    )
}
struct Sv<'a> {
    d: &'a Dom,
    w: f32,
    h: f32,
    depth: u32,
}
pub fn draw(sf: &mut Surf, d: &Dom, n: Id, r: Rect, m: &Mat, clip: &Clip) {
    let (v, w, h) = view(d, n, r.w, r.h);
    let m2 = m.mul(&Mat::shift(r.x, r.y)).mul(&v);
    let mut c = clip.clone();
    if m.axis() && d.elem(n).and_then(|e| e.style.as_ref()).is_none_or(|s| s.clips()) {
        let q = m.rect(r);
        c.r = c.r.cut(Rect::new(q.x.floor(), q.y.floor(), q.w.ceil() + 1.0, q.h.ceil() + 1.0));
    }
    let s = Sv { d, w, h, depth: 0 };
    s.kids(sf, n, &m2, &c);
}
impl Sv<'_> {
    fn kids(&self, sf: &mut Surf, n: Id, m: &Mat, c: &Clip) {
        for k in self.d.kid_elems(n) {
            self.node(sf, k, m, c);
        }
    }
    fn find(&self, h: &str) -> Id {
        let Some(i) = h.trim().strip_prefix('#') else { return 0 };
        self.d.descend(self.d.root(DOC)).find(|k| self.d.attr(*k, "id") == Some(i)).unwrap_or(0)
    }
    fn node(&self, sf: &mut Surf, n: Id, m: &Mat, c: &Clip) {
        let d = self.d;
        let Some(s) = d.elem(n).and_then(|e| e.style.clone()) else { return };
        if s.display() == K::None && d.tag(n) != "symbol" || self.depth > 60 {
            return;
        }
        let mut m = *m;
        if let Some(t) = s.some(P::Transform) {
            m = m.mul(&crate::paint::box_matrix(
                &{
                    let mut q = (*s).clone();
                    if q.m(P::TransformOrigin).is_none() {
                        q.set_m(P::TransformOrigin, Rc::from([Tk::Num(0.0), Tk::Num(0.0)]));
                    }
                    let _ = t;
                    q
                },
                self.w,
                self.h,
            ));
        } else if let Some(t) = d.attr(n, "transform") {
            m = m.mul(&attr_transform(t));
        }
        let mut c = c.clone();
        if let Some(Tk::Url(u)) = s.some(P::ClipPath).and_then(|t| t.first()) {
            let k = self.find(u);
            if k != 0 {
                let mut p = Path::default();
                for q in d.kid_elems(k) {
                    let src = if d.tag(q) == "use" {
                        self.find(d.attr(q, "href").or(d.attr(q, "xlink:href")).unwrap_or(""))
                    } else {
                        q
                    };
                    if let Some(x) = shape(d, src, self.w, self.h) {
                        p.append(&if let Some(t) = d.attr(q, "transform") { x.map(&attr_transform(t)) } else { x });
                    }
                }
                match sf.cover(&p.map(&m), s.k(P::ClipRule) == K::Evenodd, c.r) {
                    Some(k) => c.masks.push(Rc::new(k)),
                    None => return,
                }
            }
        }
        let op = s.n(P::Opacity);
        if op < 1.0 {
            if op <= 0.0 {
                return;
            }
            let a = c.r.cut(sf.area());
            if a.empty() {
                return;
            }
            let mut l = Surf::new(a.x.floor() as i32, a.y.floor() as i32, a.w.ceil() as i32 + 1, a.h.ceil() as i32 + 1);
            let k = Clip { r: l.area(), masks: vec![] };
            self.paint(&mut l, n, &s, &m, &k);
            sf.draw(&l, op, &c, K::Normal);
            return;
        }
        self.paint(sf, n, &s, &m, &c);
    }
    fn paint(&self, sf: &mut Surf, n: Id, s: &Rc<Style>, m: &Mat, c: &Clip) {
        let d = self.d;
        let next = Sv { d, w: self.w, h: self.h, depth: self.depth + 1 };
        match d.tag(n) {
            "g" | "a" | "switch" => next.kids(sf, n, m, c),
            "svg" => {
                let r = Rect::new(
                    len(d, n, "x", self.w, 0.0),
                    len(d, n, "y", self.h, 0.0),
                    len(d, n, "width", self.w, self.w),
                    len(d, n, "height", self.h, self.h),
                );
                draw(sf, d, n, r, m, c);
            }
            "use" => {
                let t = self.find(d.attr(n, "href").or(d.attr(n, "xlink:href")).unwrap_or(""));
                if t == 0 {
                    return;
                }
                let m = m.mul(&Mat::shift(len(d, n, "x", self.w, 0.0), len(d, n, "y", self.h, 0.0)));
                if d.tag(t) == "symbol" || d.tag(t) == "svg" {
                    let r =
                        Rect::new(0.0, 0.0, len(d, n, "width", self.w, self.w), len(d, n, "height", self.h, self.h));
                    let (v, w, h) = view(d, t, r.w, r.h);
                    Sv { d, w, h, depth: self.depth + 1 }.inherit(sf, t, s, &m.mul(&v), c);
                } else {
                    let own = d.elem(t).and_then(|e| e.style.clone());
                    if own.is_some() {
                        next.with_paint(sf, t, s, &m, c);
                    }
                }
            }
            "text" => self.text(sf, n, s, m, c),
            "image" => {}
            "foreignObject" => {}
            _ => {
                if let Some(p) = shape(d, n, self.w, self.h) {
                    self.fill_stroke(sf, &p, s, m, c);
                }
            }
        }
    }
    /// Draws a referenced shape; its unset paint comes from the `use`.
    fn with_paint(&self, sf: &mut Surf, t: Id, u: &Rc<Style>, m: &Mat, c: &Clip) {
        let d = self.d;
        let s = self.blend_style(t, u);
        let m = if let Some(t) = d.attr(t, "transform") { m.mul(&attr_transform(t)) } else { *m };
        if matches!(d.tag(t), "g") {
            for k in d.kid_elems(t) {
                self.with_paint(sf, k, &s, &m, c);
            }
            return;
        }
        if let Some(p) = shape(d, t, self.w, self.h) {
            self.fill_stroke(sf, &p, &s, &m, c);
        } else {
            self.paint(sf, t, &s, &m, c);
        }
    }
    fn blend_style(&self, t: Id, u: &Rc<Style>) -> Rc<Style> {
        let d = self.d;
        let own = d.elem(t).and_then(|e| e.style.clone());
        let mut s = own.map_or_else(|| u.inherit(), |s| (*s).clone());
        let has = |a: &str| {
            let mut k = t;
            while k != 0 && !matches!(d.tag(k), "symbol" | "defs" | "svg") {
                if d.attr(k, a).is_some()
                    || d.attr(k, "style").is_some_and(|s| s.contains(a))
                    || d.attr(k, "class").is_some()
                {
                    return true;
                }
                k = d.n(k).parent;
            }
            false
        };
        for (a, p) in
            [("fill", P::SvgFill), ("stroke", P::SvgStroke), ("stroke-width", P::StrokeWidth), ("color", P::Color)]
        {
            if !has(a) {
                s.copy(p, u);
            }
        }
        s.set_k(P::Display, K::Inline);
        Rc::new(s)
    }
    fn inherit(&self, sf: &mut Surf, t: Id, u: &Rc<Style>, m: &Mat, c: &Clip) {
        for k in self.d.kid_elems(t) {
            if !matches!(
                self.d.tag(k),
                "defs" | "title" | "desc" | "style" | "linearGradient" | "radialGradient" | "clipPath" | "mask"
            ) {
                self.with_paint(sf, k, u, m, c);
            }
        }
    }
    fn fill_stroke(&self, sf: &mut Surf, p: &Path, s: &Style, m: &Mat, c: &Clip) {
        if s.k(P::Visibility) != K::Visible {
            return;
        }
        let df = [Tk::Color(Color::BLACK)];
        let b = p.bounds();
        if let Some(q) = self.source(s.m(P::SvgFill).map_or(&df[..], |t| t), s, b, m, s.n(P::FillOpacity)) {
            sf.fill(&p.map(m), s.k(P::FillRule) == K::Evenodd, &q, c, K::Normal);
        }
        let w = s.l(P::StrokeWidth).or0((self.w * self.w + self.h * self.h).sqrt() / 1.41421);
        if w <= 0.0 {
            return;
        }
        if let Some(q) = s.m(P::SvgStroke).and_then(|t| self.source(t, s, b, m, s.n(P::StrokeOpacity))) {
            let dash: Vec<f32> = s
                .some(P::StrokeDasharray)
                .map(|t| t.iter().filter(|k| **k != Tk::Comma).map(|k| plain(k, self.w)).collect())
                .unwrap_or_default();
            let st = p.stroke(
                w,
                s.k(P::StrokeLinecap),
                s.k(P::StrokeLinejoin),
                s.n(P::StrokeMiterlimit),
                &dash,
                s.l(P::StrokeDashoffset).or0(self.w),
                m.zoom(),
            );
            sf.fill(&st.map(m), false, &q, c, K::Normal);
        }
    }
    fn source(&self, t: &[Tk], s: &Style, b: Rect, m: &Mat, op: f32) -> Option<Src<'static>> {
        match t.first()? {
            Tk::Url(u) => {
                let g = self.find(u);
                if g == 0 {
                    return t.get(1).and_then(color).map(|c| Src::Solid(c.alpha(op)));
                }
                self.gradient(g, s, b, m, op)
            }
            k => {
                if matches!(k.id(), "none") {
                    return None;
                }
                let c = if matches!(k.id(), "context-fill" | "context-stroke") { Color::CURRENT } else { color(k)? };
                let c = if c == Color::CURRENT { s.c(P::Color) } else { c };
                if c.a() == 0 {
                    None
                } else {
                    Some(Src::Solid(c.alpha(op)))
                }
            }
        }
    }
    fn gradient(&self, g: Id, _s: &Style, b: Rect, m: &Mat, op: f32) -> Option<Src<'static>> {
        let d = self.d;
        // Attributes and stops may come from a referenced gradient.
        let mut chain = vec![g];
        while let Some(h) =
            d.attr(*chain.last().unwrap(), "href").or_else(|| d.attr(*chain.last().unwrap(), "xlink:href"))
        {
            let k = self.find(h);
            if k == 0 || chain.contains(&k) {
                break;
            }
            chain.push(k);
        }
        let at = |k: &str| chain.iter().find_map(|n| d.attr(*n, k));
        let stops: Vec<(f32, Color)> = chain
            .iter()
            .map(|n| {
                d.kid_elems(*n)
                    .filter(|k| d.tag(*k) == "stop")
                    .map(|k| {
                        let o = d.attr(k, "offset").unwrap_or("0").trim();
                        let o = if let Some(p) = o.strip_suffix('%') {
                            p.parse::<f32>().unwrap_or(0.0) / 100.0
                        } else {
                            o.parse().unwrap_or(0.0)
                        };
                        let mut st = crate::css::attr_hints(d, k);
                        if let Some(v) = d.attr(k, "style") {
                            st.extend(decls(v));
                        }
                        let c = st
                            .iter()
                            .rfind(|x| x.p == P::StopColor)
                            .and_then(|x| color(&x.v[0]))
                            .map(|c| if c == Color::CURRENT { _s.c(P::Color) } else { c })
                            .unwrap_or(Color::BLACK);
                        let a = st.iter().rfind(|x| x.p == P::StopOpacity).map_or(1.0, |x| match x.v[0] {
                            Tk::Num(n) => n,
                            Tk::Pct(p) => p / 100.0,
                            _ => 1.0,
                        });
                        (o, c.alpha(a * op))
                    })
                    .collect::<Vec<_>>()
            })
            .find(|v| !v.is_empty())?;
        if stops.len() == 1 {
            return Some(Src::Solid(stops[0].1));
        }
        let user = at("gradientUnits") == Some("userSpaceOnUse");
        let (w, h) = if user { (self.w, self.h) } else { (1.0, 1.0) };
        let f = |k: &str, base: f32, df: f32| {
            at(k).map_or(df * base, |v| {
                let v = v.trim();
                if let Some(p) = v.strip_suffix('%') {
                    p.parse::<f32>().unwrap_or(0.0) / 100.0 * base
                } else {
                    v.trim_end_matches("px").parse().unwrap_or(df * base)
                }
            })
        };
        let sh = if d.tag(g) == "linearGradient" {
            let (x0, y0, x1, y1) = (f("x1", w, 0.0), f("y1", h, 0.0), f("x2", w, 1.0), f("y2", h, 0.0));
            let (dx, dy) = (x1 - x0, y1 - y0);
            Shape::Linear { x0, y0, dx, dy, l2: (dx * dx + dy * dy).max(1e-9) }
        } else {
            let (cx, cy, r) = (
                f("cx", w, 0.5),
                f("cy", h, 0.5),
                f("r", if user { (w * w + h * h).sqrt() / 1.41421 } else { 1.0 }, 0.5),
            );
            Shape::Two {
                x0: at("fx").map_or(cx, |_| f("fx", w, 0.5)),
                y0: at("fy").map_or(cy, |_| f("fy", h, 0.5)),
                r0: 0.0,
                x1: cx,
                y1: cy,
                r1: r,
            }
        };
        let mut mm = *m;
        if !user {
            if b.w <= 0.0 || b.h <= 0.0 {
                return Some(Src::Solid(stops[0].1));
            }
            mm = mm.mul(&Mat::shift(b.x, b.y)).mul(&Mat::scale(b.w, b.h));
        }
        if let Some(t) = at("gradientTransform") {
            mm = mm.mul(&attr_transform(t));
        }
        let sp = at("spreadMethod").unwrap_or("pad");
        Some(Src::Grad(Rc::new(Grad::new(sh, stops, sp == "repeat", sp == "reflect")), mm.inv()?))
    }
    fn text(&self, sf: &mut Surf, n: Id, s: &Rc<Style>, m: &Mat, c: &Clip) {
        let d = self.d;
        let (mut x, mut y) = (0.0, 0.0);
        fn runs(d: &Dom, n: Id, s: &Rc<Style>, o: &mut Vec<(String, Rc<Style>, Id)>) {
            for k in d.kids(n) {
                match &d.n(k).data {
                    Data::Text(t) => o.push((
                        t.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
                            + if t.ends_with([' ', '\n']) { " " } else { "" },
                        s.clone(),
                        n,
                    )),
                    Data::Element(e) => {
                        if let Some(s) = &e.style {
                            if s.display() != K::None {
                                runs(d, k, s, o);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut v = vec![];
        runs(d, n, s, &mut v);
        let mut i = 0;
        while i < v.len() {
            // A chunk ends where a tspan sets a new position.
            let mut j = i + 1;
            while j < v.len() && (v[j].2 == n || d.attr(v[j].2, "x").is_none() && d.attr(v[j].2, "y").is_none()) {
                j += 1;
            }
            let o = v[i].2;
            let first = |id: Id, k: &str, b: f32| d.attr(id, k).map(|_| len(d, id, k, b, 0.0));
            if i == 0 {
                x = first(n, "x", self.w).unwrap_or(0.0);
                y = first(n, "y", self.h).unwrap_or(0.0);
                x += first(n, "dx", self.w).unwrap_or(0.0);
                y += first(n, "dy", self.h).unwrap_or(0.0);
            }
            if o != n {
                if let Some(v) = first(o, "x", self.w) {
                    x = v;
                }
                if let Some(v) = first(o, "y", self.h) {
                    y = v;
                }
            }
            let tot: f32 = v[i..j].iter().map(|r| Tx::new(&r.1).width(r.0.trim_end())).sum();
            let mut q = x - match v[i].1.k(P::TextAnchor) {
                K::Middle => tot / 2.0,
                K::End => tot,
                _ => 0.0,
            };
            for r in &v[i..j] {
                let tx = Tx::new(&r.1);
                if r.2 != n {
                    y += first(r.2, "dy", self.h).unwrap_or(0.0);
                    q += first(r.2, "dx", self.w).unwrap_or(0.0);
                }
                let base = match d
                    .attr(r.2, "dominant-baseline")
                    .or(d.attr(n, "dominant-baseline"))
                    .or(d.attr(r.2, "alignment-baseline"))
                {
                    Some("middle" | "central") => tx.em * 0.35,
                    Some("hanging" | "text-before-edge") => tx.em * 0.8,
                    _ => 0.0,
                };
                let df = [Tk::Color(Color::BLACK)];
                let bb = Rect::new(q, y - tx.em, tot, tx.em);
                if let Some(src) =
                    self.source(r.1.m(P::SvgFill).map_or(&df[..], |t| t), &r.1, bb, m, r.1.n(P::FillOpacity))
                {
                    q = draw_text(sf, &tx, &r.0, q, y + base, 0.0, &src, m, c);
                } else {
                    q += tx.width(&r.0);
                }
            }
            x = q;
            i = j;
        }
    }
}
/// The transform attribute, whose angles and lengths have no units.
pub fn attr_transform(t: &str) -> Mat {
    let mut m = Mat::ID;
    for part in t.split(')') {
        let Some((n, a)) = part.split_once('(') else { continue };
        let v = nums(a);
        let g = |i: usize, d: f32| v.get(i).copied().unwrap_or(d);
        let x = match n.trim().trim_start_matches(',').trim() {
            "translate" => Mat::shift(g(0, 0.0), g(1, 0.0)),
            "scale" => Mat::scale(g(0, 1.0), g(1, g(0, 1.0))),
            "rotate" => {
                Mat::shift(g(1, 0.0), g(2, 0.0)).mul(&Mat::rotate(g(0, 0.0))).mul(&Mat::shift(-g(1, 0.0), -g(2, 0.0)))
            }
            "matrix" if v.len() == 6 => Mat([v[0], v[1], v[2], v[3], v[4], v[5]]),
            "skewX" => Mat([1.0, 0.0, g(0, 0.0).to_radians().tan(), 1.0, 0.0, 0.0]),
            "skewY" => Mat([1.0, g(0, 0.0).to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => transform_of(&tokens(&format!("{part})")), 0.0, 0.0),
        };
        m = m.mul(&x);
    }
    m
}
