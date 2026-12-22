//! Drawing state for 2D canvases.
use crate::css::*;
use crate::raster::Shape;
use crate::raster::*;
use std::rc::Rc;
#[derive(Clone)]
pub enum Paint {
    Color(Color),
    Grad(Rc<(Shape, std::cell::RefCell<Vec<(f32, Color)>>)>),
    Pattern(Rc<Bitmap>, bool, bool),
}
#[derive(Clone)]
pub struct State {
    pub m: Mat,
    pub clip: Clip,
    pub fill: Paint,
    pub stroke: Paint,
    pub lw: f32,
    pub cap: K,
    pub join: K,
    pub miter: f32,
    pub dash: Vec<f32>,
    pub off: f32,
    pub alpha: f32,
    pub op: K,
    pub style: Rc<Style>,
    pub align: u8,
    pub base: u8,
    pub shadow: (f32, f32, f32, Color),
    pub smooth: bool,
}
pub struct Canvas {
    pub sf: Surf,
    pub st: State,
    pub stack: Vec<State>,
    pub path: Path,
}
impl Canvas {
    pub fn new(w: i32, h: i32) -> Canvas {
        let sf = Surf::new(0, 0, w.clamp(0, 16384), h.clamp(0, 16384));
        let mut s = Style::initial();
        s.set_l(P::FontSize, Len::Px(10.0));
        s.set_m(P::FontFamily, tokens("sans-serif").into());
        Canvas {
            st: State {
                m: Mat::ID,
                clip: Clip { r: sf.area(), masks: vec![] },
                fill: Paint::Color(Color::BLACK),
                stroke: Paint::Color(Color::BLACK),
                lw: 1.0,
                cap: K::Butt,
                join: K::Miter,
                miter: 10.0,
                dash: vec![],
                off: 0.0,
                alpha: 1.0,
                op: K::Normal,
                style: Rc::new(s),
                align: 0,
                base: 0,
                shadow: (0.0, 0.0, 0.0, Color::NONE),
                smooth: true,
            },
            sf,
            stack: vec![],
            path: Path::default(),
        }
    }
    /// Fills a device-space path with a paint, including any shadow.
    pub fn draw(&mut self, p: &Path, eo: bool, paint: &Paint) {
        let st = self.st.clone();
        let (sx, sy, sb, sc) = st.shadow;
        if sc.a() > 0 && (sx != 0.0 || sy != 0.0 || sb > 0.0) {
            let q = p.map(&Mat::shift(sx, sy));
            let mut l = Surf::new(self.sf.x, self.sf.y, self.sf.w, self.sf.h);
            let c = Clip { r: l.area(), masks: vec![] };
            l.fill(&q, eo, &Src::Solid(sc.alpha(st.alpha)), &c, K::Normal);
            let (w, h) = (l.w as usize, l.h as usize);
            blur_px(&mut l.px, w, h, sb / 2.0);
            self.sf.draw(&l, 1.0, &st.clip, K::Normal);
        }
        let bm;
        let src = match paint {
            Paint::Color(c) => Src::Solid(c.alpha(st.alpha)),
            Paint::Grad(g) => {
                let mut v = g.1.borrow().clone();
                if v.is_empty() {
                    return;
                }
                v.sort_by(|a, b| a.0.total_cmp(&b.0));
                for s in &mut v {
                    s.1 = s.1.alpha(st.alpha);
                }
                let sh = match &g.0 {
                    Shape::Linear { x0, y0, dx, dy, l2 } => {
                        Shape::Linear { x0: *x0, y0: *y0, dx: *dx, dy: *dy, l2: *l2 }
                    }
                    Shape::Two { x0, y0, r0, x1, y1, r1 } => {
                        Shape::Two { x0: *x0, y0: *y0, r0: *r0, x1: *x1, y1: *y1, r1: *r1 }
                    }
                    Shape::Conic { cx, cy, a } => Shape::Conic { cx: *cx, cy: *cy, a: *a },
                    Shape::Radial { cx, cy, rx, ry } => Shape::Radial { cx: *cx, cy: *cy, rx: *rx, ry: *ry },
                };
                let Some(i) = st.m.inv() else { return };
                Src::Grad(Rc::new(Grad::new(sh, v, false, false)), i)
            }
            Paint::Pattern(b, rx, ry) => {
                bm = b.clone();
                let Some(i) = st.m.inv() else { return };
                Src::Img(&bm, i, *rx, *ry, st.smooth)
            }
        };
        // Operators that also affect uncovered pixels need a layer.
        if matches!(st.op, K::Copy | K::Inside | K::Outside | K::Contain | K::Avoid) {
            let mut l = Surf::new(self.sf.x, self.sf.y, self.sf.w, self.sf.h);
            let c = Clip { r: l.area(), masks: vec![] };
            l.fill(p, eo, &src, &c, K::Normal);
            self.sf.draw(&l, 1.0, &st.clip, st.op);
            return;
        }
        self.sf.fill(p, eo, &src, &st.clip, st.op);
    }
    pub fn stroke_path(&self, p: &Path) -> Path {
        let s = &self.st;
        p.stroke(s.lw, s.cap, s.join, s.miter, &s.dash, s.off, s.m.zoom()).map(&s.m)
    }
    pub fn image(&mut self, b: &Bitmap, s: Rect, d: Rect) {
        if s.w == 0.0 || s.h == 0.0 {
            return;
        }
        let mm =
            self.st.m.mul(&Mat::shift(d.x, d.y)).mul(&Mat::scale(d.w / s.w, d.h / s.h)).mul(&Mat::shift(-s.x, -s.y));
        let Some(inv) = mm.inv() else { return };
        let p = Path::rect(d).map(&self.st.m);
        let src = Src::Img(b, inv, false, false, self.st.smooth);
        if self.st.alpha < 1.0 {
            let mut l = Surf::new(self.sf.x, self.sf.y, self.sf.w, self.sf.h);
            let c = Clip { r: l.area(), masks: vec![] };
            l.fill(&p, false, &src, &c, K::Normal);
            self.sf.draw(&l, self.st.alpha, &self.st.clip, self.st.op);
        } else {
            self.sf.fill(&p, false, &src, &self.st.clip, self.st.op);
        }
    }
}

// ---------------------------------------------------------------- script interface
use crate::bind::*;
use crate::dom::{Dom, Id};
use crate::page::pg;
use crate::text::Tx;
use js::builtins::typed::bytes_of;
use js::object::*;
use js::value::*;
use js::{Res, Vm};
type G = (Shape, std::cell::RefCell<Vec<(f32, Color)>>);
const OK: Res = Ok(Value::UNDEF);

/// Walks a path: total length and the point at a distance.
pub fn along(p: &Path, at: f32) -> (f32, (f32, f32)) {
    let mut n = 0.0;
    let mut r = p.p.first().copied().unwrap_or((0.0, 0.0));
    let mut done = false;
    for (mut l, c) in p.flatten(1.0) {
        if c && !l.is_empty() {
            l.push(l[0]);
        }
        for w in l.windows(2) {
            let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
            if !done {
                if n + d >= at && d > 0.0 {
                    let t = ((at - n) / d).max(0.0);
                    r = (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t);
                    done = true;
                } else {
                    r = w[1];
                }
            }
            n += d;
        }
    }
    (n, r)
}
fn inside(p: &Path, eo: bool, x: f32, y: f32) -> bool {
    let mut w = 0;
    for (l, _) in p.flatten(1.0) {
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            if (a.1 <= y) != (b.1 <= y) && a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0) > x {
                w += if b.1 > a.1 { 1 } else { -1 };
            }
        }
    }
    if eo {
        w & 1 != 0
    } else {
        w != 0
    }
}
pub fn png(d: &Dom, i: Id) -> Vec<u8> {
    if let Some(g) = d.ex(i).and_then(|x| x.gl.as_ref()) {
        let b = g.borrow_mut().picture();
        let w = b.w as usize;
        return crate::image::encode_png(b.w, b.h, &mut |y, o| crate::image::straight(&b.px[y as usize * w..][..w], o));
    }
    match d.ex(i).and_then(|x| x.canvas.as_ref()) {
        Some(c) if c.sf.w > 0 && c.sf.h > 0 => {
            let w = c.sf.w as usize;
            crate::image::encode_png(c.sf.w as u32, c.sf.h as u32, &mut |y, o| {
                crate::image::straight(&c.sf.px[y as usize * w..][..w], o)
            })
        }
        _ => {
            let (w, h) = crate::elem::canvas_size(d, i);
            crate::image::encode_png(w.max(1) as u32, h.max(1) as u32, &mut |_, o| o.resize(w.max(1) as usize * 4, 0))
        }
    }
}
fn canvas<'a>(vm: &mut Vm, t: Value) -> Res<&'a mut Canvas> {
    let i = this(vm, t, T_CTX)?.id as Id;
    let p = pg();
    match p.d.extra(i).canvas.as_deref_mut() {
        Some(c) => Ok(c),
        None => vm.type_err("Illegal invocation"),
    }
}
fn dirty() {
    pg().repaint = true;
}
fn nums(vm: &mut Vm, x: &[Value]) -> Res<Vec<f32>> {
    let mut o = Vec::with_capacity(x.len().max(8));
    for v in x {
        o.push(vm.to_num(*v)? as f32);
    }
    Ok(o)
}

/// Path building shared by contexts and Path2D objects. `m` maps new points.
fn build(p: &mut Path, m: &Mat, op: &str, a: &[f32]) -> Result<(), &'static str> {
    if a.iter().any(|v| !v.is_finite()) {
        return Ok(());
    }
    let g = |i: usize| a.get(i).copied().unwrap_or(0.0);
    let mut q = Path::default();
    match op {
        "moveTo" => {
            let z = m.at(g(0), g(1));
            p.move_to(z.0, z.1);
        }
        "lineTo" => {
            let z = m.at(g(0), g(1));
            p.line_to(z.0, z.1);
        }
        "quadraticCurveTo" => {
            let (y, z) = (m.at(g(0), g(1)), m.at(g(2), g(3)));
            p.quad_to(y.0, y.1, z.0, z.1);
        }
        "bezierCurveTo" => {
            let (w, y, z) = (m.at(g(0), g(1)), m.at(g(2), g(3)), m.at(g(4), g(5)));
            p.cubic_to(w.0, w.1, y.0, y.1, z.0, z.1);
        }
        "closePath" => p.close(),
        "rect" => {
            q.add_rect(Rect::new(g(0), g(1), g(2), g(3)));
            p.append(&q.map(m));
            let z = m.at(g(0), g(1));
            p.move_to(z.0, z.1);
        }
        "roundRect" => {
            let (mut x, mut y, mut w, mut h) = (g(0), g(1), g(2), g(3));
            if w < 0.0 {
                x += w;
                w = -w;
            }
            if h < 0.0 {
                y += h;
                h = -h;
            }
            let r = &a[4..];
            let r: [f32; 4] = match r.len() {
                0 => [0.0; 4],
                1 => [r[0]; 4],
                2 => [r[0], r[1], r[0], r[1]],
                3 => [r[0], r[1], r[2], r[1]],
                _ => [r[0], r[1], r[2], r[3]],
            };
            if r.iter().any(|v| *v < 0.0) {
                return Err("The radius provided is negative.");
            }
            let k = [(w, r[0] + r[1]), (h, r[1] + r[2]), (w, r[2] + r[3]), (h, r[3] + r[0])]
                .iter()
                .map(|z| if z.1 > 0.0 { z.0 / z.1 } else { 1.0 })
                .fold(1.0, f32::min);
            q.add_round(Rect::new(x, y, w, h), &r.map(|v| (v * k, v * k)));
            p.append(&q.map(m));
            let z = m.at(x, y);
            p.move_to(z.0, z.1);
        }
        "arc" | "ellipse" => {
            let (cx, cy, rx, ry, rot, a0, mut a1, ccw) = if op == "arc" {
                (g(0), g(1), g(2), g(2), 0.0, g(3), g(4), g(5) != 0.0)
            } else {
                (g(0), g(1), g(2), g(3), g(4), g(5), g(6), g(7) != 0.0)
            };
            if rx < 0.0 || ry < 0.0 {
                return Err("The radius provided is negative.");
            }
            let t = std::f32::consts::TAU;
            if !ccw {
                if a1 - a0 >= t {
                    a1 = a0 + t;
                } else {
                    a1 = a0 + (a1 - a0).rem_euclid(t);
                }
            } else if a0 - a1 >= t {
                a1 = a0 - t;
            } else {
                a1 = a0 - (a0 - a1).rem_euclid(t);
            }
            q.arc(cx, cy, rx, ry, rot, a0, a1);
            let q = q.map(m);
            let skip = if p.v.is_empty() || p.v.last() == Some(&4) { 0 } else { 1 };
            if skip == 1 {
                p.line_to(q.p[0].0, q.p[0].1);
                p.v.extend(&q.v[1..]);
                p.p.extend(&q.p[1..]);
            } else {
                p.append(&q);
            }
        }
        "arcTo" => {
            let (x1, y1, x2, y2, r) = (g(0), g(1), g(2), g(3), g(4));
            if r < 0.0 {
                return Err("The radius provided is negative.");
            }
            let Some(l) = p.last().and_then(|l| m.inv().map(|i| i.at(l.0, l.1))) else {
                let z = m.at(x1, y1);
                p.move_to(z.0, z.1);
                return Ok(());
            };
            let (ax, ay, bx, by) = (l.0 - x1, l.1 - y1, x2 - x1, y2 - y1);
            let (la, lb) = (ax.hypot(ay), bx.hypot(by));
            let cr = ax * by - ay * bx;
            if la == 0.0 || lb == 0.0 || cr.abs() < 1e-6 || r == 0.0 {
                let z = m.at(x1, y1);
                p.line_to(z.0, z.1);
                return Ok(());
            }
            let cos = (ax * bx + ay * by) / (la * lb);
            let half = (cos.clamp(-1.0, 1.0).acos()) / 2.0;
            let d = r / half.tan();
            let (px, py) = (x1 + ax / la * d, y1 + ay / la * d);
            let (qx, qy) = (x1 + bx / lb * d, y1 + by / lb * d);
            let s = cr.signum();
            let (cx, cy) = (px + s * -ay / la * r, py + s * ax / la * r);
            let a0 = (py - cy).atan2(px - cx);
            let pi = std::f32::consts::PI;
            let a1 = a0 + ((qy - cy).atan2(qx - cx) - a0 + pi).rem_euclid(2.0 * pi) - pi;
            return build(p, m, "ellipse", &[cx, cy, r, r, 0.0, a0, a1, (a1 < a0) as i32 as f32]);
        }
        _ => {}
    }
    Ok(())
}
const PATH_OPS: &[&str] = &[
    "moveTo",
    "lineTo",
    "quadraticCurveTo",
    "bezierCurveTo",
    "closePath",
    "rect",
    "roundRect",
    "arc",
    "ellipse",
    "arcTo",
];
fn path_args(vm: &mut Vm, op: &str, x: &[Value]) -> Res<Vec<f32>> {
    if op != "roundRect" {
        return nums(vm, x);
    }
    let mut a = nums(vm, &x[..x.len().min(4)])?;
    if let Some(r) = x.get(4) {
        let one = |vm: &mut Vm, v: Value| -> Res<f32> {
            let v = if v.is_obj() { opt(vm, v, "x")? } else { v };
            Ok(vm.to_num(v)? as f32)
        };
        match r.to_obj() {
            Some(o) if o.class == Class::Array => {
                for v in o.elements.clone() {
                    let v = one(vm, v)?;
                    a.push(v);
                }
            }
            _ => {
                let v = one(vm, *r)?;
                a.push(v);
            }
        }
    }
    Ok(a)
}
fn path_of<'a>(v: Value) -> Option<&'a mut Path> {
    v.to_obj().and_then(|o| o.host()).and_then(|h| h.any.as_mut()).and_then(|a| a.downcast_mut::<Path>())
}
/// Path2D support: path("new", prototype, source) and path(command, path, …).
pub fn path_op(vm: &mut Vm, x: &[Value]) -> Res {
    let op = sarg(vm, x, 0)?;
    if op == "new" {
        let p = match arg(x, 2) {
            v if v.is_undef() => Path::default(),
            v => match path_of(v) {
                Some(p) => p.clone(),
                None => crate::svg::path(&sarg(vm, x, 2)?),
            },
        };
        return Ok(Value::obj(host(vm, arg(x, 1).as_obj(), T_PATH, 0, None, Some(Box::new(p)))));
    }
    let Some(p) = path_of(arg(x, 1)) else { return vm.type_err("Illegal invocation") };
    if op == "addPath" {
        let Some(q) = path_of(arg(x, 2)) else { return vm.type_err("parameter 1 is not of type 'Path2D'.") };
        let m = matrix(vm, arg(x, 3))?;
        let q = q.map(&m);
        p.append(&q);
        return OK;
    }
    let a = path_args(vm, &op, x.get(2..).unwrap_or(&[]))?;
    if let Err(e) = build(p, &Mat::ID, &op, &a) {
        return dom_err(vm, "IndexSizeError", e);
    }
    OK
}
fn matrix(vm: &mut Vm, v: Value) -> Res<Mat> {
    let mut m = Mat::ID;
    if v.is_obj() {
        for (i, n) in ["a", "b", "c", "d", "e", "f"].iter().enumerate() {
            let z = opt(vm, v, n)?;
            if !z.is_undef() {
                m.0[i] = vm.to_num(z)? as f32;
            }
        }
    }
    Ok(m)
}
/// image("decode", bytes): a detached canvas holding the picture, or null.
pub fn image_op(vm: &mut Vm, x: &[Value]) -> Res {
    let b = bytes_of(arg(x, 1)).unwrap_or_default();
    let Some(i) = crate::image::Image::load(&b) else { return Ok(Value::NULL) };
    let (w, h) = i.size();
    let (w, h) = (w.round() as i32, h.round() as i32);
    let mut c = Canvas::new(w, h);
    let area = Rect::new(0.0, 0.0, w as f32, h as f32);
    match i.bitmap() {
        Some(b) => c.image(&b, area, area),
        None => {
            let cl = Clip { r: area, masks: vec![] };
            i.draw_svg(&mut c.sf, area, &Mat::ID, &cl);
        }
    }
    let d = &mut pg().d;
    let n = d.create("canvas");
    d.set_attr(n, "width", &w.to_string());
    d.set_attr(n, "height", &h.to_string());
    d.extra(n).canvas = Some(Box::new(c));
    Ok(wrap(vm, n))
}
/// The pixels of an image or canvas element.
pub fn source(vm: &mut Vm, v: Value) -> Res<Option<std::rc::Rc<Bitmap>>> {
    let Ok(i) = node(vm, v) else { return vm.type_err("The provided value is not of type '(CanvasImageSource)'.") };
    let p = pg();
    let e = p.d.ex(i);
    if let Some(c) = e.and_then(|x| x.canvas.as_ref()) {
        if c.sf.w == 0 || c.sf.h == 0 {
            return dom_err(
                vm,
                "InvalidStateError",
                "The image argument is a canvas element with a width or height of 0.",
            );
        }
        return Ok(Some(Rc::new(Bitmap { w: c.sf.w as u32, h: c.sf.h as u32, px: c.sf.px.clone() })));
    }
    if let Some(g) = e.and_then(|x| x.gl.as_ref()) {
        return Ok(Some(g.borrow_mut().picture()));
    }
    if let Some(m) = e.and_then(|x| x.media.as_ref()) {
        return Ok(m.bitmap(1));
    }
    if p.d.tag(i) == "canvas" {
        let (w, h) = crate::elem::canvas_size(&p.d, i);
        return Ok(Some(Rc::new(Bitmap { w: w as u32, h: h as u32, px: vec![0; (w * h) as usize] })));
    }
    Ok(match e.and_then(|x| x.image.clone()) {
        Some(m) => match m.bitmap() {
            Some(b) => Some(b),
            None => {
                let (w, h) = m.size();
                let mut s = Surf::new(0, 0, w.ceil() as i32, h.ceil() as i32);
                let r = Rect::new(0.0, 0.0, w, h);
                let c = Clip { r: s.area(), masks: vec![] };
                m.draw_svg(&mut s, r, &Mat::ID, &c);
                Some(Rc::new(Bitmap { w: s.w as u32, h: s.h as u32, px: s.px }))
            }
        },
        None => None,
    })
}
fn paint_text(p: &Paint) -> Option<String> {
    if let Paint::Color(c) = p {
        let [r, g, b, a] = c.rgba();
        return Some(if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { c.css() });
    }
    None
}
fn paint_arg(vm: &mut Vm, v: Value) -> Res<Option<Paint>> {
    if let Some(h) = v.to_obj().and_then(|o| o.host()) {
        if let Some(p) = h.any.as_ref().and_then(|a| a.downcast_ref::<Paint>()) {
            return Ok(Some(p.clone()));
        }
    }
    let s = vm.to_rust(v)?;
    let t = tokens(&s);
    Ok(if t.len() == 1 {
        color(&t[0]).map(|c| Paint::Color(if c == Color::CURRENT { Color::BLACK } else { c }))
    } else {
        None
    })
}
fn rule(vm: &mut Vm, v: Value) -> Res<bool> {
    Ok(v.is_str() && vm.to_rust(v)? == "evenodd")
}
/// The path a call refers to in device space, and its fill rule.
fn target(vm: &mut Vm, c: &Canvas, x: &[Value]) -> Res<(Path, bool)> {
    Ok(match path_of(arg(x, 0)) {
        Some(p) => (p.map(&c.st.m), rule(vm, arg(x, 1))?),
        None => (c.path.clone(), rule(vm, arg(x, 0))?),
    })
}
fn stroke_target(c: &Canvas, x: &[Value]) -> Option<Path> {
    match path_of(arg(x, 0)) {
        Some(p) => Some(c.stroke_path(p)),
        None => c.st.m.inv().map(|i| c.stroke_path(&c.path.map(&i))),
    }
}
const OPS: &[(&str, K)] = &[
    ("source-over", K::Normal),
    ("source-in", K::Inside),
    ("source-out", K::Outside),
    ("source-atop", K::Clip),
    ("destination-over", K::Bottom),
    ("destination-in", K::Contain),
    ("destination-out", K::Cut),
    ("destination-atop", K::Avoid),
    ("lighter", K::PlusLighter),
    ("copy", K::Copy),
    ("xor", K::Hide),
    ("multiply", K::Multiply),
    ("screen", K::Screen),
    ("overlay", K::Overlay),
    ("darken", K::Darken),
    ("lighten", K::Lighten),
    ("color-dodge", K::ColorDodge),
    ("color-burn", K::ColorBurn),
    ("hard-light", K::HardLight),
    ("soft-light", K::SoftLight),
    ("difference", K::Difference),
    ("exclusion", K::Exclusion),
    ("hue", K::Hue),
    ("saturation", K::Saturation),
    ("color", K::Color),
    ("luminosity", K::Luminosity),
];
const ALIGNS: [&str; 5] = ["start", "end", "left", "right", "center"];
const BASES: [&str; 6] = ["alphabetic", "top", "hanging", "middle", "ideographic", "bottom"];
fn offsets(s: &State, tx: &Tx, w: f32) -> (f32, f32) {
    let (a, d, _) = tx.set.metrics(tx.em);
    (
        match s.align {
            0 if tx.rtl => -w,
            1 if tx.rtl => 0.0,
            1 | 3 => -w,
            4 => -w / 2.0,
            _ => 0.0,
        },
        match s.base {
            1 => a,
            2 => a * 0.8,
            3 => (a - d) / 2.0,
            4 | 5 => -d,
            _ => 0.0,
        },
    )
}
fn text(vm: &mut Vm, t: Value, x: &[Value], fill: bool) -> Res {
    let s = sarg(vm, x, 0)?.replace(['\t', '\n', '\r'], " ");
    let (a, b) = (farg(vm, x, 1)?, farg(vm, x, 2)?);
    let c = canvas(vm, t)?;
    if !a.is_finite() || !b.is_finite() {
        return OK;
    }
    let tx = Tx::new(&c.st.style);
    let w = tx.width(&s);
    let o = offsets(&c.st, &tx, w);
    let mut m = c.st.m.mul(&Mat::shift(a, b));
    if x.get(3).is_some_and(|v| !v.is_undef()) {
        let mw = farg(vm, x, 3)?;
        if !(mw > 0.0) {
            return OK;
        }
        if w > mw {
            m = m.mul(&Mat::scale(mw / w, 1.0));
        }
    }
    let simple = matches!(&c.st.fill, Paint::Color(_))
        && fill
        && c.st.op == K::Normal
        && (c.st.shadow.3.a() == 0 || c.st.shadow.0 == 0.0 && c.st.shadow.1 == 0.0 && c.st.shadow.2 == 0.0);
    if let (true, Paint::Color(col)) = (simple, &c.st.fill) {
        let src = Src::Solid(col.alpha(c.st.alpha));
        crate::paint::draw_text(&mut c.sf, &tx, &s, o.0, o.1, 0.0, &src, &m, &c.st.clip);
    } else {
        let mut p = Path::default();
        let mut px = o.0;
        for (w, rtl) in crate::text::shown(&s, tx.rtl) {
            if w == " " {
                px += tx.space();
                continue;
            }
            let r = crate::text::shape(&tx.set, w, rtl);
            for g in &r.glyphs {
                if let Some(f) = tx.set.font(g.font) {
                    let mut q = Path::default();
                    let k = tx.em / f.upem;
                    if f.outline(g.id, &mut q) {
                        p.append(&q.map(&Mat::shift(px + g.x * tx.em, o.1 + g.y * tx.em).mul(&Mat::scale(k, k))));
                    }
                }
            }
            px += r.w * tx.em + tx.ls * r.n as f32;
        }
        let p = if fill {
            p.map(&m)
        } else {
            let old = std::mem::replace(&mut c.st.m, m);
            let q = c.stroke_path(&p);
            c.st.m = old;
            q
        };
        let paint = if fill { c.st.fill.clone() } else { c.st.stroke.clone() };
        c.draw(&p, false, &paint);
    }
    dirty();
    OK
}
fn image_data(vm: &mut Vm, w: i32, h: i32, b: Vec<u8>) -> Res {
    let a = js::builtins::typed::new_buffer(vm, b);
    crate::bind::lib(vm, 4, "imageData", &[Value::obj(a), Value::int(w), Value::int(h)])
}

pub fn setup(vm: &mut Vm, name: &str, o: Obj) {
    match name {
        "CanvasGradient" => {
            vm.method(o, "addColorStop", 2, |vm, t, x| {
                let f = farg(vm, x, 0)?;
                if !(0.0..=1.0).contains(&f) {
                    return dom_err(vm, "IndexSizeError", "The provided value is outside the range (0.0, 1.0).");
                }
                let s = sarg(vm, x, 1)?;
                let k = tokens(&s);
                let Some(c) = k.first().and_then(color) else {
                    return dom_err(vm, "SyntaxError", "The value provided could not be parsed as a color.");
                };
                if let Some(Paint::Grad(g)) = this(vm, t, T_PAINT)?.any.as_ref().and_then(|a| a.downcast_ref::<Paint>())
                {
                    g.1.borrow_mut().push((f, c));
                }
                OK
            });
        }
        "CanvasPattern" => {
            vm.method(o, "setTransform", 0, |_, _, _| OK);
        }
        "CanvasRenderingContext2D" => {
            context(vm, o);
        }
        _ => {}
    }
}
fn context(vm: &mut Vm, o: Obj) {
    for n in PATH_OPS {
        let k = vm.intern(n);
        let s = vm.str(n);
        let f = vm.native_fn(
            k,
            2,
            |vm, t, x| {
                let op = vm.callee.as_obj().native().data[0].as_str().to_rust();
                let a = path_args(vm, &op, x)?;
                let c = canvas(vm, t)?;
                let m = c.st.m;
                if let Err(e) = build(&mut c.path, &m, &op, &a) {
                    return dom_err(vm, "IndexSizeError", e);
                }
                OK
            },
            vec![s],
        );
        put(vm, o, n, Value::obj(f));
    }
    vm.method(o, "beginPath", 0, |vm, t, _| {
        canvas(vm, t)?.path = Path::default();
        OK
    });
    vm.method(o, "save", 0, |vm, t, _| {
        let c = canvas(vm, t)?;
        c.stack.push(c.st.clone());
        OK
    });
    vm.method(o, "restore", 0, |vm, t, _| {
        let c = canvas(vm, t)?;
        if let Some(s) = c.stack.pop() {
            c.st = s;
        }
        OK
    });
    vm.method(o, "reset", 0, |vm, t, _| {
        let c = canvas(vm, t)?;
        *c = Canvas::new(c.sf.w, c.sf.h);
        dirty();
        OK
    });
    vm.method(o, "isContextLost", 0, |_, _, _| Ok(Value::FALSE));
    vm.method(o, "getContextAttributes", 0, |vm, _, _| {
        let o = vm.new_object();
        put(vm, o, "alpha", Value::TRUE);
        Ok(Value::obj(o))
    });
    vm.method(o, "drawFocusIfNeeded", 1, |_, _, _| OK);
    fn tr(vm: &mut Vm, t: Value, f: impl FnOnce(&Mat) -> Mat) -> Res {
        let c = canvas(vm, t)?;
        let m = f(&c.st.m);
        if m.0.iter().all(|v| v.is_finite()) {
            c.st.m = m;
        }
        OK
    }
    vm.method(o, "translate", 2, |vm, t, x| {
        let (a, b) = (farg(vm, x, 0)?, farg(vm, x, 1)?);
        tr(vm, t, |m| m.mul(&Mat::shift(a, b)))
    });
    vm.method(o, "scale", 2, |vm, t, x| {
        let (a, b) = (farg(vm, x, 0)?, farg(vm, x, 1)?);
        tr(vm, t, |m| m.mul(&Mat::scale(a, b)))
    });
    vm.method(o, "rotate", 1, |vm, t, x| {
        let a = farg(vm, x, 0)?;
        tr(vm, t, |m| m.mul(&Mat::rotate(a.to_degrees())))
    });
    fn six(vm: &mut Vm, x: &[Value]) -> Res<Mat> {
        if arg(x, 0).is_obj() {
            return matrix(vm, x[0]);
        }
        let a = nums(vm, x)?;
        Ok(if a.len() >= 6 { Mat([a[0], a[1], a[2], a[3], a[4], a[5]]) } else { Mat::ID })
    }
    vm.method(o, "transform", 6, |vm, t, x| {
        let n = six(vm, x)?;
        tr(vm, t, |m| m.mul(&n))
    });
    vm.method(o, "setTransform", 0, |vm, t, x| {
        let n = six(vm, x)?;
        tr(vm, t, |_| n)
    });
    vm.method(o, "resetTransform", 0, |vm, t, _| tr(vm, t, |_| Mat::ID));
    vm.method(o, "getTransform", 0, |vm, t, _| {
        let m = canvas(vm, t)?.st.m;
        let a = m.0.map(|v| Value::num(v as f64));
        lib(vm, 4, "makeMatrix", &a)
    });
    vm.method(o, "fill", 0, |vm, t, x| {
        let c = canvas(vm, t)?;
        let (p, e) = target(vm, c, x)?;
        let f = c.st.fill.clone();
        c.draw(&p, e, &f);
        dirty();
        OK
    });
    vm.method(o, "stroke", 0, |vm, t, x| {
        let c = canvas(vm, t)?;
        if let Some(p) = stroke_target(c, x) {
            let f = c.st.stroke.clone();
            c.draw(&p, false, &f);
            dirty();
        }
        OK
    });
    vm.method(o, "clip", 0, |vm, t, x| {
        let c = canvas(vm, t)?;
        let (p, e) = target(vm, c, x)?;
        let r = c.st.clip.r;
        let area = c.sf.area();
        match c.sf.cover(&p, e, area) {
            Some(m) => {
                c.st.clip.r = r.cut(Rect::new(m.x as f32, m.y as f32, m.w as f32, m.h as f32));
                c.st.clip.masks.push(Rc::new(m));
            }
            None => c.st.clip.r = Rect::new(0.0, 0.0, 0.0, 0.0),
        }
        OK
    });
    vm.method(o, "isPointInPath", 2, |vm, t, x| {
        let c = canvas(vm, t)?;
        let k = path_of(arg(x, 0)).is_some() as usize;
        let (a, b) = (farg(vm, x, k)?, farg(vm, x, k + 1)?);
        let e = rule(vm, arg(x, k + 2))?;
        let p = if k == 1 { path_of(x[0]).unwrap().map(&c.st.m) } else { c.path.clone() };
        Ok(Value::bool(inside(&p, e, a, b)))
    });
    vm.method(o, "isPointInStroke", 2, |vm, t, x| {
        let c = canvas(vm, t)?;
        let k = path_of(arg(x, 0)).is_some() as usize;
        let (a, b) = (farg(vm, x, k)?, farg(vm, x, k + 1)?);
        Ok(Value::bool(stroke_target(c, if k == 1 { x } else { &[] }).is_some_and(|p| inside(&p, false, a, b))))
    });
    vm.method(o, "fillRect", 4, |vm, t, x| {
        let a = nums(vm, x)?;
        let c = canvas(vm, t)?;
        if a.len() < 4 || a.iter().any(|v| !v.is_finite()) {
            return OK;
        }
        let f = c.st.fill.clone();
        let p = Path::rect(Rect::new(a[0], a[1], a[2], a[3])).map(&c.st.m);
        c.draw(&p, false, &f);
        dirty();
        OK
    });
    vm.method(o, "strokeRect", 4, |vm, t, x| {
        let a = nums(vm, x)?;
        let c = canvas(vm, t)?;
        if a.len() < 4 || a.iter().any(|v| !v.is_finite()) {
            return OK;
        }
        let f = c.st.stroke.clone();
        let p = c.stroke_path(&Path::rect(Rect::new(a[0], a[1], a[2], a[3])));
        c.draw(&p, false, &f);
        dirty();
        OK
    });
    vm.method(o, "clearRect", 4, |vm, t, x| {
        let a = nums(vm, x)?;
        let c = canvas(vm, t)?;
        if a.len() < 4 || a.iter().any(|v| !v.is_finite()) {
            return OK;
        }
        let p = Path::rect(Rect::new(a[0], a[1], a[2], a[3])).map(&c.st.m);
        c.sf.fill(&p, false, &Src::Solid(Color::BLACK), &c.st.clip, K::Cut);
        dirty();
        OK
    });
    vm.method(o, "fillText", 3, |vm, t, x| text(vm, t, x, true));
    vm.method(o, "strokeText", 3, |vm, t, x| text(vm, t, x, false));
    vm.method(o, "measureText", 1, |vm, t, x| {
        let s = sarg(vm, x, 0)?;
        let c = canvas(vm, t)?;
        let tx = Tx::new(&c.st.style);
        let w = tx.width(&s);
        let of = offsets(&c.st, &tx, w);
        let (a, d, _) = tx.set.metrics(tx.em);
        let mut b: Option<Rect> = None;
        let mut px = 0.0;
        for (p, rtl) in crate::text::shown(&s, tx.rtl) {
            if p == " " {
                px += tx.space();
                continue;
            }
            let r = crate::text::shape(&tx.set, p, rtl);
            for g in &r.glyphs {
                if let Some(f) = tx.set.font(g.font) {
                    let mut q = Path::default();
                    let k = tx.em / f.upem;
                    if f.outline(g.id, &mut q) {
                        let q = q.map(&Mat::shift(px + g.x * tx.em, g.y * tx.em).mul(&Mat::scale(k, k))).bounds();
                        b = Some(b.map_or(q, |b| b.join(q)));
                    }
                }
            }
            px += r.w * tx.em;
        }
        let b = b.unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
        let pr = proto(vm, "TextMetrics");
        let o = vm.new_obj_with(Some(pr), Class::Object, Internal::None);
        for (n, v) in [
            ("width", w),
            ("actualBoundingBoxLeft", -b.x - of.0),
            ("actualBoundingBoxRight", b.x + b.w + of.0),
            ("fontBoundingBoxAscent", a - of.1),
            ("fontBoundingBoxDescent", d + of.1),
            ("actualBoundingBoxAscent", -b.y - of.1),
            ("actualBoundingBoxDescent", b.y + b.h + of.1),
            ("emHeightAscent", a - of.1),
            ("emHeightDescent", d + of.1),
            ("alphabeticBaseline", -of.1),
        ] {
            put(vm, o, n, Value::num(v as f64));
        }
        Ok(Value::obj(o))
    });
    vm.method(o, "drawImage", 3, |vm, t, x| {
        let Some(b) = source(vm, arg(x, 0))? else { return OK };
        let a = nums(vm, x.get(1..).unwrap_or(&[]))?;
        let c = canvas(vm, t)?;
        if a.iter().any(|v| !v.is_finite()) {
            return OK;
        }
        let (w, h) = (b.w as f32, b.h as f32);
        let img =
            node(vm, x[0]).ok().and_then(|i| pg().d.ex(i)).and_then(|e| e.image.as_ref()).map_or((w, h), |i| i.size());
        let (kx, ky) = (w / img.0.max(1e-3), h / img.1.max(1e-3));
        let (s, d) = match a.len() {
            0..=3 => (Rect::new(0.0, 0.0, w, h), Rect::new(a[0], *a.get(1).unwrap_or(&0.0), img.0, img.1)),
            4..=7 => (Rect::new(0.0, 0.0, w, h), Rect::new(a[0], a[1], a[2], a[3])),
            _ => (Rect::new(a[0] * kx, a[1] * ky, a[2] * kx, a[3] * ky), Rect::new(a[4], a[5], a[6], a[7])),
        };
        c.image(&b, s, d);
        dirty();
        OK
    });
    vm.method(o, "createImageData", 1, |vm, _, x| {
        let (w, h) = if arg(x, 0).is_obj() {
            let (a, b) = (opt(vm, x[0], "width")?, opt(vm, x[0], "height")?);
            (vm.to_i32(a)?, vm.to_i32(b)?)
        } else {
            (vm.to_i32(arg(x, 0))?, vm.to_i32(arg(x, 1))?)
        };
        if w == 0 || h == 0 {
            return dom_err(vm, "IndexSizeError", "The source width or height is 0.");
        }
        let (w, h) = (w.abs(), h.abs());
        image_data(vm, w, h, vec![0; w as usize * h as usize * 4])
    });
    vm.method(o, "getImageData", 4, |vm, t, x| {
        let (mut sx, mut sy, mut w, mut h) =
            (vm.to_i32(arg(x, 0))?, vm.to_i32(arg(x, 1))?, vm.to_i32(arg(x, 2))?, vm.to_i32(arg(x, 3))?);
        if w == 0 || h == 0 {
            return dom_err(vm, "IndexSizeError", "The source width or height is 0.");
        }
        if w < 0 {
            sx += w;
            w = -w;
        }
        if h < 0 {
            sy += h;
            h = -h;
        }
        if w as i64 * h as i64 > 1 << 28 {
            return vm.range_err("Out of memory at ImageData creation");
        }
        let c = canvas(vm, t)?;
        let mut b = Vec::with_capacity(w as usize * h as usize * 4);
        let mut row = vec![0u32; w as usize];
        for y in sy..sy + h {
            row.fill(0);
            if y >= 0 && y < c.sf.h {
                for i in 0..w {
                    let q = sx + i;
                    if q >= 0 && q < c.sf.w {
                        row[i as usize] = c.sf.px[y as usize * c.sf.w as usize + q as usize];
                    }
                }
            }
            crate::image::straight(&row, &mut b);
        }
        image_data(vm, w, h, b)
    });
    vm.method(o, "putImageData", 3, |vm, t, x| {
        let d = arg(x, 0);
        let (w, h, b) = (opt(vm, d, "width")?, opt(vm, d, "height")?, opt(vm, d, "data")?);
        let (w, h) = (vm.to_i32(w)?, vm.to_i32(h)?);
        let Some(b) = bytes_of(b) else { return vm.type_err("parameter 1 is not of type 'ImageData'.") };
        let (dx, dy) = (farg(vm, x, 1)? as i32, farg(vm, x, 2)? as i32);
        let (mut a0, mut b0, mut a1, mut b1) = (0, 0, w, h);
        if x.len() > 6 {
            let q = nums(vm, &x[3..7])?;
            let (l, r) = (q[0].min(q[0] + q[2]), q[0].max(q[0] + q[2]));
            let (u, v) = (q[1].min(q[1] + q[3]), q[1].max(q[1] + q[3]));
            a0 = (l as i32).max(0);
            a1 = (r as i32).min(w);
            b0 = (u as i32).max(0);
            b1 = (v as i32).min(h);
        }
        let c = canvas(vm, t)?;
        for y in b0..b1 {
            let ty = y + dy;
            if ty < 0 || ty >= c.sf.h {
                continue;
            }
            for q in a0..a1 {
                let tx = q + dx;
                if tx < 0 || tx >= c.sf.w {
                    continue;
                }
                let k = (y as usize * w as usize + q as usize) * 4;
                if let Some(z) = b.get(k..k + 4) {
                    c.sf.px[ty as usize * c.sf.w as usize + tx as usize] = pre(Color::new(z[0], z[1], z[2], z[3]));
                }
            }
        }
        dirty();
        OK
    });
    fn paint(vm: &mut Vm, n: &'static str, p: Paint) -> Res {
        let pr = proto(vm, n);
        Ok(Value::obj(host(vm, pr, T_PAINT, 0, None, Some(Box::new(p)))))
    }
    fn grad(vm: &mut Vm, s: Shape) -> Res {
        let g: G = (s, Default::default());
        paint(vm, "CanvasGradient", Paint::Grad(Rc::new(g)))
    }
    vm.method(o, "createLinearGradient", 4, |vm, _, x| {
        let a = nums(vm, x)?;
        if a.len() < 4 || a.iter().any(|v| !v.is_finite()) {
            return vm.type_err("The provided double value is non-finite.");
        }
        let (dx, dy) = (a[2] - a[0], a[3] - a[1]);
        grad(vm, Shape::Linear { x0: a[0], y0: a[1], dx, dy, l2: (dx * dx + dy * dy).max(1e-9) })
    });
    vm.method(o, "createRadialGradient", 6, |vm, _, x| {
        let a = nums(vm, x)?;
        if a.len() < 6 || a.iter().any(|v| !v.is_finite()) {
            return vm.type_err("The provided double value is non-finite.");
        }
        if a[2] < 0.0 || a[5] < 0.0 {
            return dom_err(vm, "IndexSizeError", "The radius provided is negative.");
        }
        grad(vm, Shape::Two { x0: a[0], y0: a[1], r0: a[2], x1: a[3], y1: a[4], r1: a[5] })
    });
    vm.method(o, "createConicGradient", 3, |vm, _, x| {
        let a = nums(vm, x)?;
        if a.len() < 3 {
            return vm.type_err("3 arguments required");
        }
        grad(vm, Shape::Conic { cx: a[1], cy: a[2], a: a[0].to_degrees() + 90.0 })
    });
    vm.method(o, "createPattern", 2, |vm, _, x| {
        let r = if arg(x, 1).is_null() { String::new() } else { sarg(vm, x, 1)? };
        let (a, b) = match &r[..] {
            "" | "repeat" => (true, true),
            "repeat-x" => (true, false),
            "repeat-y" => (false, true),
            "no-repeat" => (false, false),
            _ => {
                return dom_err(
                    vm,
                    "SyntaxError",
                    "The provided type is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'.",
                )
            }
        };
        match source(vm, arg(x, 0))? {
            Some(m) => paint(vm, "CanvasPattern", Paint::Pattern(m, a, b)),
            None => Ok(Value::NULL),
        }
    });
    macro_rules! prop {
        ($n:expr, $g:expr, $s:expr) => {
            let k = vm.intern($n);
            vm.accessor(
                o,
                k,
                Some(|vm, t, _| {
                    let c = canvas(vm, t)?;
                    let f: fn(&mut Vm, &Canvas) -> Value = $g;
                    Ok(f(vm, c))
                }),
                Some(|vm, t, x| {
                    let c = canvas(vm, t)?;
                    let f: fn(&mut Vm, &mut Canvas, Value) -> Res<()> = $s;
                    f(vm, c, arg(x, 0))?;
                    OK
                }),
            );
        };
    }
    macro_rules! nump { ($n:expr, $($f:tt).+, $ok:expr) => { prop!($n, |_, c| Value::num(c.st.$($f).+ as f64), |vm, c, v| { let v = vm.to_num(v)? as f32; let ok: fn(f32) -> bool = $ok; if v.is_finite() && ok(v) { c.st.$($f).+ = v; } Ok(()) }) }; }
    macro_rules! strp {
        ($n:expr, $g:expr, $s:expr) => {
            prop!(
                $n,
                |vm, c| {
                    let f: fn(&Canvas) -> String = $g;
                    vm.str(&f(c))
                },
                |vm, c, v| {
                    let v = vm.to_rust(v)?;
                    let f: fn(&mut Canvas, &str) = $s;
                    f(c, &v);
                    Ok(())
                }
            )
        };
    }
    fn style_prop(vm: &mut Vm, o: Obj, n: &str, g: NativeFn, s: NativeFn) {
        let k = vm.intern(n);
        vm.accessor(o, k, Some(g), Some(s));
    }
    macro_rules! ink {
        ($n:expr, $f:ident, $key:expr) => {
            style_prop(
                vm,
                o,
                $n,
                |vm, t, _| {
                    let c = canvas(vm, t)?;
                    match paint_text(&c.st.$f) {
                        Some(s) => Ok(vm.str(&s)),
                        None => vm.get_str(t.as_obj(), $key),
                    }
                },
                |vm, t, x| {
                    if let Some(p) = paint_arg(vm, arg(x, 0))? {
                        if !matches!(p, Paint::Color(_)) {
                            let k = vm.key($key);
                            vm.define(t.as_obj(), k, arg(x, 0), W);
                        }
                        canvas(vm, t)?.st.$f = p;
                    }
                    OK
                },
            )
        };
    }
    ink!("fillStyle", fill, "\u{1}fill");
    ink!("strokeStyle", stroke, "\u{1}stroke");
    nump!("lineWidth", lw, |v| v > 0.0);
    nump!("miterLimit", miter, |v| v > 0.0);
    nump!("lineDashOffset", off, |_| true);
    nump!("globalAlpha", alpha, |v| (0.0..=1.0).contains(&v));
    nump!("shadowOffsetX", shadow.0, |_| true);
    nump!("shadowOffsetY", shadow.1, |_| true);
    nump!("shadowBlur", shadow.2, |v| v >= 0.0);
    strp!("lineCap", |c| c.st.cap.s().into(), |c, v| if let Some(k) =
        K::parse(v).filter(|k| matches!(k, K::Butt | K::Round | K::Square))
    {
        c.st.cap = k;
    });
    strp!("lineJoin", |c| c.st.join.s().into(), |c, v| if let Some(k) =
        K::parse(v).filter(|k| matches!(k, K::Miter | K::Round | K::Bevel))
    {
        c.st.join = k;
    });
    strp!("shadowColor", |c| paint_text(&Paint::Color(c.st.shadow.3)).unwrap(), |c, v| if let Some(k) =
        tokens(v).first().and_then(color)
    {
        c.st.shadow.3 = k;
    });
    strp!(
        "globalCompositeOperation",
        |c| OPS.iter().find(|o| o.1 == c.st.op).map_or("source-over", |o| o.0).into(),
        |c, v| if let Some(o) = OPS.iter().find(|o| o.0 == v) {
            c.st.op = o.1;
        }
    );
    strp!("textAlign", |c| ALIGNS[c.st.align as usize].into(), |c, v| if let Some(i) =
        ALIGNS.iter().position(|a| *a == v)
    {
        c.st.align = i as u8;
    });
    strp!("textBaseline", |c| BASES[c.st.base as usize].into(), |c, v| if let Some(i) =
        BASES.iter().position(|a| *a == v)
    {
        c.st.base = i as u8;
    });
    strp!("direction", |c| if c.st.style.k(P::Direction) == K::Rtl { "rtl" } else { "ltr" }.into(), |c, v| {
        if matches!(&v[..], "ltr" | "rtl" | "inherit") {
            Rc::make_mut(&mut c.st.style).set_k(P::Direction, if &v[..] == "rtl" { K::Rtl } else { K::Ltr });
        }
    });
    strp!("filter", |_| "none".into(), |_, _| {});
    strp!("fontKerning", |_| "auto".into(), |_, _| {});
    strp!("imageSmoothingQuality", |_| "low".into(), |_, _| {});
    strp!("letterSpacing", |c| c.st.style.css(P::LetterSpacing), |c, v| set_style(c, "letter-spacing", v));
    strp!("wordSpacing", |c| c.st.style.css(P::WordSpacing), |c, v| set_style(c, "word-spacing", v));
    strp!(
        "font",
        |c| {
            let s = &c.st.style;
            let mut o = String::new();
            if s.k(P::FontStyle) != K::Normal {
                o += "italic ";
            }
            let w = s.n(P::FontWeight);
            if w != 400.0 {
                o += &if w == 700.0 { "bold ".to_string() } else { format!("{w} ") };
            }
            format!("{o}{} {}", crate::css::px(s.em()), s.css(P::FontFamily))
        },
        |c, v| {
            let s = Style::initial();
            let keep = (c.st.style.l(P::LetterSpacing), c.st.style.l(P::WordSpacing));
            let mut d = vec![];
            if !declare("font", tokens(v), false, &mut d) {
                return;
            }
            let mut n = Style::initial();
            let mut par = Style::initial();
            par.set_l(P::FontSize, Len::Px(10.0));
            let p = pg();
            let mut cx = Ctx { em: 10.0, rem: 16.0, vw: p.vw, vh: p.vh, lh: 12.0 };
            let _ = s;
            for q in &d {
                if q.p == P::FontSize {
                    n.apply(q, &par, &cx);
                }
            }
            cx.em = n.em();
            for q in &d {
                if q.p != P::FontSize {
                    n.apply(q, &par, &cx);
                }
            }
            n.set_l(P::LetterSpacing, keep.0);
            n.set_l(P::WordSpacing, keep.1);
            c.st.style = Rc::new(n);
        }
    );
    prop!("imageSmoothingEnabled", |_, c| Value::bool(c.st.smooth), |_, c, v| {
        c.st.smooth = v.truthy();
        Ok(())
    });
    vm.method(o, "setLineDash", 1, |vm, t, x| {
        let mut v = vec![];
        if let Some(a) = arg(x, 0).to_obj() {
            let n = vm.get_str(a, "length")?;
            let n = vm.to_num(n)? as usize;
            for i in 0..n {
                let q = vm.get(a, js::string::PropKey::index(i as u32))?;
                v.push(vm.to_num(q)? as f32);
            }
        }
        if v.iter().any(|d| !d.is_finite() || *d < 0.0) {
            return OK;
        }
        if v.len() % 2 == 1 {
            v.extend(v.clone());
        }
        canvas(vm, t)?.st.dash = v;
        OK
    });
    vm.method(o, "getLineDash", 0, |vm, t, _| {
        let v = canvas(vm, t)?.st.dash.iter().map(|v| Value::num(*v as f64)).collect();
        Ok(Value::obj(vm.new_array(v)))
    });
}
fn set_style(c: &mut Canvas, p: &str, v: &str) {
    let mut d = vec![];
    if declare(p, tokens(v), false, &mut d) {
        let mut s = (*c.st.style).clone();
        let par = Style::initial();
        let g = pg();
        let cx = Ctx { em: s.em(), rem: 16.0, vw: g.vw, vh: g.vh, lh: 12.0 };
        for q in &d {
            s.apply(q, &par, &cx);
        }
        c.st.style = Rc::new(s);
    }
}
