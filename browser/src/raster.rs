//! Anti-aliased path filling, stroking, gradients, image sampling and
//! compositing into 32-bit premultiplied surfaces.
use crate::css::{Color, K};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn cut(self, o: Rect) -> Rect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Rect::new(
            x,
            y,
            ((self.x + self.w).min(o.x + o.w) - x).max(0.0),
            ((self.y + self.h).min(o.y + o.h) - y).max(0.0),
        )
    }
    pub fn join(self, o: Rect) -> Rect {
        if self.w <= 0.0 && self.h <= 0.0 {
            return o;
        }
        if o.w <= 0.0 && o.h <= 0.0 {
            return self;
        }
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect::new(x, y, (self.x + self.w).max(o.x + o.w) - x, (self.y + self.h).max(o.y + o.h) - y)
    }
    pub fn empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
    pub fn grow(self, d: f32) -> Rect {
        Rect::new(self.x - d, self.y - d, self.w + 2.0 * d, self.h + 2.0 * d)
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}
/// An affine transform [a b c d e f].
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mat(pub [f32; 6]);
impl Mat {
    pub const ID: Mat = Mat([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    pub fn shift(x: f32, y: f32) -> Mat {
        Mat([1.0, 0.0, 0.0, 1.0, x, y])
    }
    pub fn scale(x: f32, y: f32) -> Mat {
        Mat([x, 0.0, 0.0, y, 0.0, 0.0])
    }
    pub fn rotate(deg: f32) -> Mat {
        let (s, c) = deg.to_radians().sin_cos();
        Mat([c, s, -s, c, 0.0, 0.0])
    }
    /// self after o: points go through `o` first.
    pub fn mul(&self, o: &Mat) -> Mat {
        let (m, n) = (&self.0, &o.0);
        Mat([
            m[0] * n[0] + m[2] * n[1],
            m[1] * n[0] + m[3] * n[1],
            m[0] * n[2] + m[2] * n[3],
            m[1] * n[2] + m[3] * n[3],
            m[0] * n[4] + m[2] * n[5] + m[4],
            m[1] * n[4] + m[3] * n[5] + m[5],
        ])
    }
    pub fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let m = &self.0;
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }
    pub fn inv(&self) -> Option<Mat> {
        let m = &self.0;
        let d = m[0] * m[3] - m[1] * m[2];
        if d.abs() < 1e-9 || !d.is_finite() {
            return None;
        }
        let i = 1.0 / d;
        Some(Mat([
            m[3] * i,
            -m[1] * i,
            -m[2] * i,
            m[0] * i,
            (m[2] * m[5] - m[3] * m[4]) * i,
            (m[1] * m[4] - m[0] * m[5]) * i,
        ]))
    }
    pub fn is_shift(&self) -> bool {
        self.0[..4] == [1.0, 0.0, 0.0, 1.0]
    }
    pub fn axis(&self) -> bool {
        self.0[1] == 0.0 && self.0[2] == 0.0
    }
    pub fn zoom(&self) -> f32 {
        let m = &self.0;
        (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
    }
    pub fn rect(&self, r: Rect) -> Rect {
        let p = [self.at(r.x, r.y), self.at(r.x + r.w, r.y), self.at(r.x, r.y + r.h), self.at(r.x + r.w, r.y + r.h)];
        let (a, b) =
            (p.iter().map(|p| p.0).fold(f32::INFINITY, f32::min), p.iter().map(|p| p.1).fold(f32::INFINITY, f32::min));
        Rect::new(
            a,
            b,
            p.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max) - a,
            p.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max) - b,
        )
    }
}
/// Path segments: control points with a verb each.
#[derive(Clone, Default, Debug)]
pub struct Path {
    pub v: Vec<u8>,
    pub p: Vec<(f32, f32)>,
}
impl Path {
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.v.push(0);
        self.p.push((x, y));
    }
    pub fn line_to(&mut self, x: f32, y: f32) {
        if self.v.is_empty() {
            return self.move_to(x, y);
        }
        self.v.push(1);
        self.p.push((x, y));
    }
    pub fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        if self.v.is_empty() {
            self.move_to(a, b);
        }
        self.v.push(2);
        self.p.push((a, b));
        self.p.push((x, y));
    }
    pub fn cubic_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        if self.v.is_empty() {
            self.move_to(a, b);
        }
        self.v.push(3);
        self.p.push((a, b));
        self.p.push((c, d));
        self.p.push((x, y));
    }
    pub fn close(&mut self) {
        if !self.v.is_empty() {
            self.v.push(4);
        }
    }
    pub fn last(&self) -> Option<(f32, f32)> {
        self.p.last().copied()
    }
    pub fn rect(r: Rect) -> Path {
        let mut p = Path::default();
        p.add_rect(r);
        p
    }
    pub fn add_rect(&mut self, r: Rect) {
        self.move_to(r.x, r.y);
        self.line_to(r.x + r.w, r.y);
        self.line_to(r.x + r.w, r.y + r.h);
        self.line_to(r.x, r.y + r.h);
        self.close();
    }
    /// Rounded rectangle; radii are (x, y) for each corner clockwise.
    pub fn round(r: Rect, c: &[(f32, f32); 4]) -> Path {
        let mut p = Path::default();
        p.add_round(r, c);
        p
    }
    pub fn add_round(&mut self, r: Rect, c: &[(f32, f32); 4]) {
        const Q: f32 = 0.5522848;
        let (x, y, x1, y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
        self.move_to(x + c[0].0, y);
        self.line_to(x1 - c[1].0, y);
        if c[1].0 > 0.0 {
            self.cubic_to(x1 - c[1].0 * (1.0 - Q), y, x1, y + c[1].1 * (1.0 - Q), x1, y + c[1].1);
        }
        self.line_to(x1, y1 - c[2].1);
        if c[2].0 > 0.0 {
            self.cubic_to(x1, y1 - c[2].1 * (1.0 - Q), x1 - c[2].0 * (1.0 - Q), y1, x1 - c[2].0, y1);
        }
        self.line_to(x + c[3].0, y1);
        if c[3].0 > 0.0 {
            self.cubic_to(x + c[3].0 * (1.0 - Q), y1, x, y1 - c[3].1 * (1.0 - Q), x, y1 - c[3].1);
        }
        self.line_to(x, y + c[0].1);
        if c[0].0 > 0.0 {
            self.cubic_to(x, y + c[0].1 * (1.0 - Q), x + c[0].0 * (1.0 - Q), y, x + c[0].0, y);
        }
        self.close();
    }
    /// Elliptic arc in centre form, joined to the current point.
    pub fn arc(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, rot: f32, a0: f32, a1: f32) {
        let n = (((a1 - a0).abs() / (std::f32::consts::FRAC_PI_2 + 1e-3)).ceil() as i32).clamp(1, 64);
        let d = (a1 - a0) / n as f32;
        let k = 4.0 / 3.0 * (d / 4.0).tan();
        let (sr, cr) = rot.sin_cos();
        let m = |x: f32, y: f32| (cx + x * rx * cr - y * ry * sr, cy + x * rx * sr + y * ry * cr);
        let (s, c) = a0.sin_cos();
        let p = m(c, s);
        if self.v.is_empty() || self.v.last() == Some(&4) {
            self.move_to(p.0, p.1);
        } else {
            self.line_to(p.0, p.1);
        }
        for i in 0..n {
            let (t0, t1) = (a0 + d * i as f32, a0 + d * (i + 1) as f32);
            let ((s0, c0), (s1, c1)) = (t0.sin_cos(), t1.sin_cos());
            let (a, b, e) = (m(c0 - k * s0, s0 + k * c0), m(c1 + k * s1, s1 - k * c1), m(c1, s1));
            self.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
        }
    }
    pub fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> Path {
        Path::round(Rect::new(cx - rx, cy - ry, rx * 2.0, ry * 2.0), &[(rx, ry); 4])
    }
    pub fn map(&self, m: &Mat) -> Path {
        Path { v: self.v.clone(), p: self.p.iter().map(|p| m.at(p.0, p.1)).collect() }
    }
    pub fn append(&mut self, o: &Path) {
        self.v.extend(&o.v);
        self.p.extend(&o.p);
    }
    pub fn bounds(&self) -> Rect {
        if self.p.is_empty() {
            return Rect::new(0.0, 0.0, 0.0, 0.0);
        }
        let (mut a, mut b, mut c, mut d) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for p in &self.p {
            a = a.min(p.0);
            b = b.min(p.1);
            c = c.max(p.0);
            d = d.max(p.1);
        }
        Rect::new(a, b, c - a, d - b)
    }
    /// Straight-line contours, with a flag for closed ones.
    pub fn flatten(&self, scale: f32) -> Vec<(Vec<(f32, f32)>, bool)> {
        let mut o: Vec<(Vec<(f32, f32)>, bool)> = vec![];
        let mut i = 0;
        let mut start = (0.0, 0.0);
        for v in &self.v {
            match v {
                0 => {
                    start = self.p[i];
                    o.push((vec![start], false));
                    i += 1;
                }
                4 => {
                    if let Some(l) = o.last_mut() {
                        l.1 = true;
                    }
                }
                _ => {
                    if o.last().is_none_or(|l| l.1) {
                        o.push((vec![start], false));
                    }
                    let c = &mut o.last_mut().unwrap().0;
                    let a = *c.last().unwrap();
                    match v {
                        1 => {
                            c.push(self.p[i]);
                            i += 1;
                        }
                        2 => {
                            let (b, e) = (self.p[i], self.p[i + 1]);
                            i += 2;
                            let dd = (a.0 - 2.0 * b.0 + e.0).hypot(a.1 - 2.0 * b.1 + e.1) * scale;
                            let n = ((dd.sqrt() * 0.9).ceil() as i32).clamp(1, 64);
                            for k in 1..=n {
                                let t = k as f32 / n as f32;
                                let u = 1.0 - t;
                                c.push((
                                    u * u * a.0 + 2.0 * u * t * b.0 + t * t * e.0,
                                    u * u * a.1 + 2.0 * u * t * b.1 + t * t * e.1,
                                ));
                            }
                        }
                        _ => {
                            let (b, d, e) = (self.p[i], self.p[i + 1], self.p[i + 2]);
                            i += 3;
                            let dd = ((a.0 - 2.0 * b.0 + d.0).hypot(a.1 - 2.0 * b.1 + d.1))
                                .max((b.0 - 2.0 * d.0 + e.0).hypot(b.1 - 2.0 * d.1 + e.1))
                                * scale;
                            let n = ((dd.sqrt() * 1.6).ceil() as i32).clamp(1, 96);
                            for k in 1..=n {
                                let t = k as f32 / n as f32;
                                let u = 1.0 - t;
                                let (p, q, r, s) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                                c.push((p * a.0 + q * b.0 + r * d.0 + s * e.0, p * a.1 + q * b.1 + r * d.1 + s * e.1));
                            }
                        }
                    }
                }
            }
        }
        o
    }
    /// Outline of a stroke, filled with the non-zero rule.
    pub fn stroke(&self, w: f32, cap: K, join: K, miter: f32, dash: &[f32], off: f32, scale: f32) -> Path {
        let mut o = Path::default();
        let h = w / 2.0;
        let mut cs = self.flatten(scale);
        if !dash.is_empty() && dash.iter().all(|d| *d >= 0.0) && dash.iter().sum::<f32>() > 0.0 {
            cs = dashes(cs, dash, off);
        }
        let poly = |o: &mut Path, v: &[(f32, f32)]| {
            let a: f32 = (0..v.len())
                .map(|i| {
                    let (p, q) = (v[i], v[(i + 1) % v.len()]);
                    p.0 * q.1 - q.0 * p.1
                })
                .sum();
            if a >= 0.0 {
                for (i, p) in v.iter().enumerate() {
                    if i == 0 {
                        o.move_to(p.0, p.1)
                    } else {
                        o.line_to(p.0, p.1)
                    }
                }
            } else {
                for (i, p) in v.iter().rev().enumerate() {
                    if i == 0 {
                        o.move_to(p.0, p.1)
                    } else {
                        o.line_to(p.0, p.1)
                    }
                }
            }
            o.close();
        };
        for (mut c, closed) in cs {
            c.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4);
            if closed && c.len() > 1 && {
                let (a, b) = (c[0], c[c.len() - 1]);
                (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
            } {
                c.pop();
            }
            if c.len() == 1 {
                let p = c[0];
                match cap {
                    K::Round => o.append(&Path::ellipse(p.0, p.1, h, h)),
                    K::Square => o.add_rect(Rect::new(p.0 - h, p.1 - h, w, w)),
                    _ => {}
                }
                continue;
            }
            let n = c.len();
            let segs = if closed { n } else { n - 1 };
            let dir = |i: usize| {
                let (a, b) = (c[i % n], c[(i + 1) % n]);
                let l = (b.0 - a.0).hypot(b.1 - a.1).max(1e-9);
                ((b.0 - a.0) / l, (b.1 - a.1) / l)
            };
            for i in 0..segs {
                let (mut a, mut b) = (c[i], c[(i + 1) % n]);
                let d = dir(i);
                if !closed && cap == K::Square {
                    if i == 0 {
                        a = (a.0 - d.0 * h, a.1 - d.1 * h);
                    }
                    if i == segs - 1 {
                        b = (b.0 + d.0 * h, b.1 + d.1 * h);
                    }
                }
                let (nx, ny) = (-d.1 * h, d.0 * h);
                poly(&mut o, &[(a.0 + nx, a.1 + ny), (b.0 + nx, b.1 + ny), (b.0 - nx, b.1 - ny), (a.0 - nx, a.1 - ny)]);
                if i + 1 < segs || closed {
                    let e = dir(i + 1);
                    let p = c[(i + 1) % n];
                    let cr = d.0 * e.1 - d.1 * e.0;
                    if cr.abs() < 1e-4 && d.0 * e.0 + d.1 * e.1 > 0.0 {
                        continue;
                    }
                    if join == K::Round {
                        o.append(&Path::ellipse(p.0, p.1, h, h));
                        continue;
                    }
                    let s = if cr > 0.0 { -1.0 } else { 1.0 };
                    let (p1, p2) = ((p.0 - d.1 * h * s, p.1 + d.0 * h * s), (p.0 - e.1 * h * s, p.1 + e.0 * h * s));
                    let cos = d.0 * e.0 + d.1 * e.1;
                    let half = ((1.0 + cos) / 2.0).max(0.0).sqrt();
                    if join == K::Miter && half > 1e-3 && 1.0 / half <= miter {
                        let m = ((p1.0 + p2.0) / 2.0 - p.0, (p1.1 + p2.1) / 2.0 - p.1);
                        let l = m.0.hypot(m.1).max(1e-9);
                        let t = h / half / l;
                        poly(&mut o, &[p, p1, (p.0 + m.0 * t, p.1 + m.1 * t), p2]);
                    } else {
                        poly(&mut o, &[p, p1, p2]);
                    }
                }
            }
            if !closed && cap == K::Round {
                for p in [c[0], c[n - 1]] {
                    o.append(&Path::ellipse(p.0, p.1, h, h));
                }
            }
        }
        o
    }
}
fn dashes(cs: Vec<(Vec<(f32, f32)>, bool)>, dash: &[f32], off: f32) -> Vec<(Vec<(f32, f32)>, bool)> {
    let mut d = dash.to_vec();
    if d.len() % 2 == 1 {
        d.extend_from_slice(dash);
    }
    let tot: f32 = d.iter().sum();
    let mut o = vec![];
    for (mut c, closed) in cs {
        if closed {
            let p = c[0];
            c.push(p);
        }
        let mut k = 0;
        let mut left = off.rem_euclid(tot);
        while left >= d[k] {
            left -= d[k];
            k = (k + 1) % d.len();
        }
        let mut rem = d[k] - left;
        let mut cur = if k % 2 == 0 { vec![c[0]] } else { vec![] };
        for w in c.windows(2) {
            let (a, b) = (w[0], w[1]);
            let l = (b.0 - a.0).hypot(b.1 - a.1);
            let mut at = 0.0;
            while l - at > rem {
                at += rem;
                let p = (a.0 + (b.0 - a.0) * at / l, a.1 + (b.1 - a.1) * at / l);
                if k % 2 == 0 {
                    cur.push(p);
                    o.push((std::mem::take(&mut cur), false));
                } else {
                    cur = vec![p];
                }
                k = (k + 1) % d.len();
                rem = d[k];
                if o.len() > 20000 {
                    return o;
                }
            }
            rem -= l - at;
            if k % 2 == 0 {
                cur.push(b);
            }
        }
        if cur.len() > 1 {
            o.push((cur, false));
        }
    }
    o
}
/// An RGBA image, premultiplied, stored as bytes R G B A in memory order.
pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}
#[derive(Clone)]
pub enum Src<'a> {
    Solid(Color),
    /// Gradient over inverse-transformed points; stops are premultiplied.
    Grad(Rc<Grad>, Mat),
    /// Bitmap, device-to-image matrix, repeat x/y, smooth.
    Img(&'a Bitmap, Mat, bool, bool, bool),
}
pub enum Shape {
    Linear { x0: f32, y0: f32, dx: f32, dy: f32, l2: f32 },
    Radial { cx: f32, cy: f32, rx: f32, ry: f32 },
    Two { x0: f32, y0: f32, r0: f32, x1: f32, y1: f32, r1: f32 },
    Conic { cx: f32, cy: f32, a: f32 },
}
pub struct Grad {
    pub shape: Shape,
    pub stops: Vec<(f32, Color)>,
    pub repeat: bool,
    pub reflect: bool,
    lut: Vec<u32>,
}
pub fn pre(c: Color) -> u32 {
    let [r, g, b, a] = c.rgba();
    let m = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
    u32::from_le_bytes([m(r), m(g), m(b), a])
}
impl Grad {
    pub fn new(shape: Shape, stops: Vec<(f32, Color)>, repeat: bool, reflect: bool) -> Grad {
        let mut lut = Vec::with_capacity(257);
        let (lo, hi) = (stops.first().map_or(0.0, |s| s.0), stops.last().map_or(1.0, |s| s.0));
        for i in 0..=256 {
            let t = if repeat || reflect { lo + (hi - lo) * i as f32 / 256.0 } else { i as f32 / 256.0 };
            let c = match stops.iter().position(|s| s.0 > t) {
                Some(0) => stops[0].1,
                None => stops.last().map_or(Color::NONE, |s| s.1),
                Some(k) => {
                    let (a, b) = (stops[k - 1], stops[k]);
                    a.1.mix(b.1, (t - a.0) / (b.0 - a.0).max(1e-9))
                }
            };
            lut.push(pre(c));
        }
        Grad { shape, stops, repeat, reflect, lut }
    }
    fn at(&self, x: f32, y: f32) -> u32 {
        let t = match &self.shape {
            Shape::Linear { x0, y0, dx, dy, l2 } => ((x - x0) * dx + (y - y0) * dy) / l2,
            Shape::Radial { cx, cy, rx, ry } => ((x - cx) / rx).hypot((y - cy) / ry),
            Shape::Conic { cx, cy, a } => (((y - cy).atan2(x - cx).to_degrees() + 90.0 - a) / 360.0).rem_euclid(1.0),
            Shape::Two { x0, y0, r0, x1, y1, r1 } => {
                let (dx, dy, dr) = (x1 - x0, y1 - y0, r1 - r0);
                let (px, py) = (x - x0, y - y0);
                let a = dx * dx + dy * dy - dr * dr;
                let b = px * dx + py * dy + r0 * dr;
                let c = px * px + py * py - r0 * r0;
                if a.abs() < 1e-6 {
                    if b == 0.0 {
                        return 0;
                    }
                    c / (2.0 * b)
                } else {
                    let q = b * b - a * c;
                    if q < 0.0 {
                        return 0;
                    }
                    let s = q.sqrt();
                    let (t1, t2) = ((b + s) / a, (b - s) / a);
                    let (hi, lo) = if t1 > t2 { (t1, t2) } else { (t2, t1) };
                    if r0 + hi * dr >= 0.0 {
                        hi
                    } else if r0 + lo * dr >= 0.0 {
                        lo
                    } else {
                        return 0;
                    }
                }
            }
        };
        let t = if self.repeat || self.reflect {
            let (lo, hi) = (self.stops[0].0, self.stops[self.stops.len() - 1].0);
            let mut u = (t - lo) / (hi - lo).max(1e-6);
            if self.reflect {
                u = u.rem_euclid(2.0);
                if u > 1.0 {
                    u = 2.0 - u;
                }
            } else {
                u = u.rem_euclid(1.0);
            }
            u
        } else {
            t.clamp(0.0, 1.0)
        };
        self.lut[(t * 256.0) as usize & 511].min(!0)
    }
}
#[inline]
fn mul(c: u32, a: u32) -> u32 {
    scale(c, a + (a >> 7))
}
/// Multiplies all channels by `a` / 256.
#[inline]
fn scale(c: u32, a: u32) -> u32 {
    (((c & 0xff00ff) * a >> 8) & 0xff00ff) | (((c >> 8 & 0xff00ff) * a) & 0xff00ff00)
}
#[inline]
pub fn over(s: u32, d: u32) -> u32 {
    let a = s >> 24;
    if a == 255 {
        s
    } else if s == 0 {
        d
    } else {
        // With 256 instead of 255, what is opaque stays exactly opaque.
        s.wrapping_add(scale(d, 256 - a))
    }
}
/// Coverage mask over a pixel rectangle.
#[derive(Clone)]
pub struct Mask {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub a: Vec<u8>,
}
/// Clip state: a device rectangle and any number of masks.
#[derive(Clone)]
pub struct Clip {
    pub r: Rect,
    pub masks: Vec<Rc<Mask>>,
}
/// A drawing surface showing the device area that starts at (x, y).
pub struct Surf {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
    pub acc: Acc,
}
/// Where the outlines of a shape are added up: for each pixel, by how much the
/// coverage changes there. All zero between two shapes.
#[derive(Default)]
pub struct Acc {
    a: Vec<f32>,
    /// The part of each row that was written to.
    rows: Vec<(u32, u32)>,
}
/// Coverage from the sum of the changes up to a pixel.
#[inline]
fn covered(s: f32, evenodd: bool) -> u8 {
    let s = s.abs();
    let v = if evenodd {
        let m = s - (s as i32 & !1) as f32;
        if m > 1.0 {
            2.0 - m
        } else {
            m
        }
    } else {
        s.min(1.0)
    };
    (v * 255.0 + 0.5) as u8
}
impl Surf {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Surf {
        Surf { x, y, w: w.max(0), h: h.max(0), px: vec![0; (w.max(0) * h.max(0)) as usize], acc: Default::default() }
    }
    pub fn area(&self) -> Rect {
        Rect::new(self.x as f32, self.y as f32, self.w as f32, self.h as f32)
    }
    /// Coverage of a device-space path within a clip rectangle.
    /// Adds up the outlines of a path. Returns the area it covers.
    fn trace(&mut self, p: &Path, clip: Rect) -> Option<(i32, i32, i32, i32)> {
        let b = p.bounds();
        if !(b.w.is_finite() && b.h.is_finite()) {
            return None;
        }
        let r = b.cut(clip).cut(self.area());
        if r.w <= 0.0 && b.w > 0.0 || r.h <= 0.0 {
            return None;
        }
        let (x0, y0, x1, y1) =
            (r.x.floor() as i32, r.y.floor() as i32, (r.x + r.w).ceil() as i32, (r.y + r.h).ceil() as i32);
        let (w, h) = (x1 - x0, y1 - y0);
        if w <= 0 || h <= 0 {
            return None;
        }
        let n = (w as usize + 2) * h as usize;
        if self.acc.a.len() < n {
            self.acc.a.resize(n, 0.0);
        }
        self.acc.rows.clear();
        self.acc.rows.resize(h as usize, (u32::MAX, 0));
        let (ox, oy) = (x0 as f32, y0 as f32);
        for (c, _) in p.flatten(1.0) {
            let k = c.len();
            for i in 0..k {
                let (a, b) = (c[i], c[(i + 1) % k]);
                edge(&mut self.acc, w as f32, h as f32, a.0 - ox, a.1 - oy, b.0 - ox, b.1 - oy);
            }
        }
        Some((x0, y0, w, h))
    }
    /// Gives back what a large shape needed.
    fn traced(&mut self) {
        if self.acc.a.capacity() > 1 << 20 {
            self.acc = Acc::default();
        }
    }
    pub fn cover(&mut self, p: &Path, evenodd: bool, clip: Rect) -> Option<Mask> {
        let (x0, y0, w, h) = self.trace(p, clip)?;
        let mut a = vec![0u8; w as usize * h as usize];
        let st = w as usize + 2;
        for (y, to) in a.chunks_exact_mut(w as usize).enumerate() {
            let (i, j) = self.acc.rows[y];
            if i > j {
                continue;
            }
            let (i, j) = (i as usize, j as usize);
            let row = &mut self.acc.a[y * st..(y + 1) * st];
            let mut s = 0.0;
            let mut v = 0;
            for (d, o) in row[i..=j].iter().zip(to[i.min(w as usize)..].iter_mut()) {
                if *d != 0.0 {
                    s += d;
                    v = covered(s, evenodd);
                }
                *o = v;
            }
            if j + 1 < w as usize {
                to[j + 1..].fill(v);
            }
            row[i..=j].fill(0.0);
        }
        self.traced();
        Some(Mask { x: x0, y: y0, w, h, a })
    }
    pub fn fill(&mut self, p: &Path, evenodd: bool, s: &Src, clip: &Clip, mode: K) {
        let Some((x0, y0, w, h)) = self.trace(p, clip.r) else { return };
        let c = clip.r.cut(self.area());
        let (cx0, cx1) = (c.x.round() as i32, (c.x + c.w).round() as i32);
        let (cy0, cy1) = (c.y.round() as i32, (c.y + c.h).round() as i32);
        let st = w as usize + 2;
        let mut acc = std::mem::take(&mut self.acc);
        let mut cov: Vec<u8> = vec![];
        for y in 0..h {
            let (i, j) = acc.rows[y as usize];
            if i > j {
                continue;
            }
            let (i, j) = (i as usize, j as usize);
            let row = &mut acc.a[y as usize * st..(y as usize + 1) * st];
            if (cy0..cy1).contains(&(y + y0)) {
                // Draws pixels from `a` on, with what was collected or alike.
                let mut put = |a: usize, n: usize, cov: Option<&[u8]>| {
                    let (a, b) = (x0 + a as i32, x0 + (a + n) as i32);
                    let (p, q) = (a.max(cx0), b.min(cx1));
                    if p < q {
                        let cov = cov.map(|c| &c[(p - a) as usize..(q - a) as usize]);
                        self.span(p, q, y + y0, cov, s, clip, mode);
                    }
                };
                let w = w as usize;
                let mut sum = 0.0;
                let mut x = i;
                cov.clear();
                while x < w {
                    if x <= j {
                        sum += row[x];
                    }
                    let v = covered(sum, evenodd);
                    // Inside of a shape and outside of it nothing changes.
                    let n = match row[(x + 1).min(j + 1)..=j].iter().position(|d| *d != 0.0) {
                        Some(n) => n + 1,
                        None => w - x,
                    }
                    .min(w - x);
                    if n >= 8 && (v == 0 || v == 255) {
                        if !cov.is_empty() {
                            put(x - cov.len(), cov.len(), Some(&cov));
                            cov.clear();
                        }
                        if v == 255 {
                            put(x, n, None);
                        }
                    } else {
                        cov.resize(cov.len() + n, v);
                    }
                    x += n;
                }
                if !cov.is_empty() {
                    put(w - cov.len(), cov.len(), Some(&cov));
                }
            }
            row[i..=j].fill(0.0);
        }
        self.acc = acc;
        self.traced();
    }
    /// Fills an axis-aligned device rectangle.
    pub fn rect(&mut self, r: Rect, s: &Src, clip: &Clip, mode: K) {
        let c = r.cut(clip.r).cut(self.area());
        if c.empty() {
            return;
        }
        let whole = |v: f32| (v - v.round()).abs() < 0.01;
        if !(whole(c.x) && whole(c.y) && whole(c.x + c.w) && whole(c.y + c.h)) {
            return self.fill(&Path::rect(r), false, s, clip, mode);
        }
        let (x0, y0, x1, y1) =
            (c.x.round() as i32, c.y.round() as i32, (c.x + c.w).round() as i32, (c.y + c.h).round() as i32);
        for y in y0..y1 {
            self.span(x0, x1, y, None, s, clip, mode);
        }
    }
    pub fn mask(&mut self, m: &Mask, s: &Src, clip: &Clip, mode: K) {
        let c = clip.r.cut(self.area());
        let (x0, y0) = (m.x.max(c.x.round() as i32), m.y.max(c.y.round() as i32));
        let (x1, y1) = ((m.x + m.w).min((c.x + c.w).round() as i32), (m.y + m.h).min((c.y + c.h).round() as i32));
        if x1 <= x0 {
            return;
        }
        for y in y0..y1 {
            let o = ((y - m.y) * m.w) as usize;
            self.span(x0, x1, y, Some(&m.a[o + (x0 - m.x) as usize..o + (x1 - m.x) as usize]), s, clip, mode);
        }
    }
    fn span(&mut self, x0: i32, x1: i32, y: i32, cov: Option<&[u8]>, s: &Src, clip: &Clip, mode: K) {
        let i0 = ((y - self.y) * self.w + x0 - self.x) as usize;
        let n = (x1 - x0) as usize;
        let row = &mut self.px[i0..i0 + n];
        let mut tmp;
        let mut cov = cov;
        if !clip.masks.is_empty() {
            tmp = cov.map_or_else(|| vec![255u8; n], |c| c.to_vec());
            for m in &clip.masks {
                for (i, t) in tmp.iter_mut().enumerate() {
                    let x = x0 + i as i32 - m.x;
                    let yy = y - m.y;
                    *t = if x < 0 || yy < 0 || x >= m.w || yy >= m.h {
                        0
                    } else {
                        ((*t as u32 * m.a[(yy * m.w + x) as usize] as u32 + 127) / 255) as u8
                    };
                }
            }
            cov = Some(&tmp);
        }
        let mut put = |i: usize, c: u32| {
            let a = cov.map_or(255, |c| c[i] as u32);
            if a == 0 {
                return;
            }
            let c = if a == 255 { c } else { mul(c, a) };
            let d = &mut row[i];
            *d = if mode == K::Normal { over(c, *d) } else { blend(c, *d, mode) };
        };
        match s {
            Src::Solid(c) => {
                let c = pre(*c);
                if c == 0 && mode == K::Normal {
                    return;
                }
                if cov.is_none() && c >> 24 == 255 && mode == K::Normal {
                    row.fill(c);
                    return;
                }
                for i in 0..n {
                    put(i, c);
                }
            }
            Src::Grad(g, m) => {
                let fy = y as f32 + 0.5;
                for i in 0..n {
                    if cov.is_some_and(|c| c[i] == 0) {
                        continue;
                    }
                    let (x, y) = m.at(x0 as f32 + i as f32 + 0.5, fy);
                    put(i, g.at(x, y));
                }
            }
            Src::Img(b, m, rx, ry, smooth) => {
                let fy = y as f32 + 0.5;
                let (w, h) = (b.w as i32, b.h as i32);
                if w == 0 || h == 0 {
                    return;
                }
                let wrap = |v: i32, n: i32, r: bool| if r { v.rem_euclid(n) } else { v.clamp(0, n - 1) };
                let get = |x: i32, y: i32| b.px[(wrap(y, h, *ry) * w + wrap(x, w, *rx)) as usize];
                // Average several samples when shrinking.
                let step = m.0[0].hypot(m.0[1]).max(m.0[2].hypot(m.0[3]));
                let k = if *smooth && step > 1.5 { (step.round() as i32).min(8) } else { 1 };
                for i in 0..n {
                    if cov.is_some_and(|c| c[i] == 0) {
                        continue;
                    }
                    let fx = x0 as f32 + i as f32 + 0.5;
                    if k > 1 {
                        let mut s = [0u32; 4];
                        for a in 0..k {
                            for b in 0..k {
                                let (u, v) = m
                                    .at(fx - 0.5 + (b as f32 + 0.5) / k as f32, fy - 0.5 + (a as f32 + 0.5) / k as f32);
                                let c = get(u.floor() as i32, v.floor() as i32).to_le_bytes();
                                for q in 0..4 {
                                    s[q] += c[q] as u32;
                                }
                            }
                        }
                        let t = (k * k) as u32;
                        put(i, u32::from_le_bytes(s.map(|v| ((v + t / 2) / t) as u8)));
                        continue;
                    }
                    let (u, v) = m.at(fx, fy);
                    if !rx && (u < -0.5 || u > w as f32 + 0.5) || !ry && (v < -0.5 || v > h as f32 + 0.5) {
                        continue;
                    }
                    if !smooth
                        || step == 1.0
                            && m.0[1] == 0.0
                            && (u.fract() - 0.5).abs() < 0.02
                            && (v.fract() - 0.5).abs() < 0.02
                    {
                        put(i, get(u.floor() as i32, v.floor() as i32));
                        continue;
                    }
                    let (u, v) = (u - 0.5, v - 0.5);
                    let (iu, iv) = (u.floor(), v.floor());
                    let (a, b) = (((u - iu) * 256.0) as u32, ((v - iv) * 256.0) as u32);
                    let (iu, iv) = (iu as i32, iv as i32);
                    let l = |p: u32, q: u32, t: u32| -> u32 {
                        let (r, s) = (256 - t, t);
                        ((((p & 0xff00ff) * r + (q & 0xff00ff) * s) >> 8) & 0xff00ff)
                            | (((p >> 8 & 0xff00ff) * r + (q >> 8 & 0xff00ff) * s) & 0xff00ff00)
                    };
                    put(i, l(l(get(iu, iv), get(iu + 1, iv), a), l(get(iu, iv + 1), get(iu + 1, iv + 1), a), b));
                }
            }
        }
    }
    /// Composites a layer with the same pixel grid.
    pub fn draw(&mut self, o: &Surf, opacity: f32, clip: &Clip, mode: K) {
        let c = o.area().cut(clip.r).cut(self.area());
        if c.empty() {
            return;
        }
        let a = (opacity * 255.0).round() as u32;
        let (x0, x1) = (c.x.floor() as i32, (c.x + c.w).ceil() as i32);
        for y in c.y.floor() as i32..(c.y + c.h).ceil() as i32 {
            for x in x0..x1 {
                let mut s = o.px[((y - o.y) * o.w + x - o.x) as usize];
                if s == 0 && mode == K::Normal {
                    continue;
                }
                if a < 255 {
                    s = mul(s, a);
                }
                for m in &clip.masks {
                    let (mx, my) = (x - m.x, y - m.y);
                    s = if mx < 0 || my < 0 || mx >= m.w || my >= m.h {
                        0
                    } else {
                        mul(s, m.a[(my * m.w + mx) as usize] as u32)
                    };
                }
                let d = &mut self.px[((y - self.y) * self.w + x - self.x) as usize];
                *d = if mode == K::Normal { over(s, *d) } else { blend(s, *d, mode) };
            }
        }
    }
}
/// Adds the signed area to the left of an edge to the accumulation buffer.
#[allow(clippy::too_many_arguments)]
fn edge(acc: &mut Acc, w: f32, h: f32, x0: f32, y0: f32, x1: f32, y1: f32) {
    if y0 == y1 {
        return;
    }
    let (dir, x0, y0, x1, y1) = if y0 < y1 { (1.0, x0, y0, x1, y1) } else { (-1.0, x1, y1, x0, y0) };
    if y1 <= 0.0 || y0 >= h {
        return;
    }
    let dxdy = (x1 - x0) / (y1 - y0);
    let mut x = x0;
    if y0 < 0.0 {
        x -= y0 * dxdy;
    }
    let st = w as usize + 2;
    let (ys, ye) = (y0.max(0.0), y1.min(h));
    for y in ys as usize..(ye.ceil() as usize).min(h as usize) {
        let row = &mut acc.a[y * st..(y + 1) * st];
        let used = &mut acc.rows[y];
        let dy = ((y + 1) as f32).min(ye) - (y as f32).max(ys);
        if dy <= 0.0 {
            continue;
        }
        let xn = x + dxdy * dy;
        let d = dy * dir;
        let (a, b) = if x < xn { (x, xn) } else { (xn, x) };
        x = xn;
        if a >= w {
            continue;
        }
        if b <= 0.0 {
            row[0] += d;
            *used = (0, used.1);
            continue;
        }
        let (a, b) = (a.max(0.0), b.min(w));
        let a0 = a.floor();
        let i = a0 as usize;
        let b1 = b.ceil();
        *used = (used.0.min(i as u32), used.1.max((i as u32 + 1).max(b1 as u32)));
        if b1 as usize <= i + 1 {
            let xm = 0.5 * (a + b) - a0;
            row[i] += d - d * xm;
            row[i + 1] += d * xm;
        } else {
            let s = 1.0 / (b - a);
            let f = a - a0;
            let p = 0.5 * s * (1.0 - f) * (1.0 - f);
            let q = 0.5 * s * (b - b1 + 1.0) * (b - b1 + 1.0);
            row[i] += d * p;
            let j = b1 as usize;
            if j == i + 2 {
                row[i + 1] += d * (1.0 - p - q);
            } else {
                let a1 = s * (1.5 - f);
                row[i + 1] += d * (a1 - p);
                for k in i + 2..j - 1 {
                    row[k] += d * s;
                }
                let a2 = a1 + (j - i - 3) as f32 * s;
                row[j - 1] += d * (1.0 - a2 - q);
            }
            row[j] += d * q;
        }
    }
}
fn blend(s: u32, d: u32, m: K) -> u32 {
    let (sa, da) = ((s >> 24) as f32 / 255.0, (d >> 24) as f32 / 255.0);
    let (sc, dc) = (s.to_le_bytes(), d.to_le_bytes());
    // Canvas composite operators are passed through spare keywords.
    let pd = match m {
        K::Copy => Some((1.0, 0.0)),
        K::Inside => Some((da, 1.0 - sa)),
        K::Outside => Some((1.0 - da, sa)),
        K::Clip => Some((da, 0.0)),
        K::Hide => Some((1.0 - da, 0.0)),
        K::Bottom => Some((1.0 - da, 1.0)),
        K::Contain => Some((0.0, sa)),
        K::Cut => Some((0.0, 1.0 - sa)),
        K::Avoid => Some((1.0 - da, 1.0 - sa)),
        K::PlusLighter => Some((1.0, 1.0)),
        _ => None,
    };
    if let Some((fs, fd)) = pd {
        let mut o = [0u8; 4];
        for i in 0..4 {
            o[i] = (sc[i] as f32 * fs + dc[i] as f32 * fd).round().min(255.0) as u8;
        }
        return u32::from_le_bytes(o);
    }
    if sa == 0.0 {
        return d;
    }
    let un = |c: [u8; 4], a: f32| {
        if a > 0.0 {
            [c[0] as f32 / 255.0 / a, c[1] as f32 / 255.0 / a, c[2] as f32 / 255.0 / a]
        } else {
            [0.0; 3]
        }
    };
    let (cs, cb) = (un(sc, sa), un(dc, da));
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let sat = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    let set_lum = |c: [f32; 3], l: f32| {
        let d = l - lum(c);
        let mut c = c.map(|v| v + d);
        let (l, n, x) = (lum(c), c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        if n < 0.0 {
            c = c.map(|v| l + (v - l) * l / (l - n));
        }
        if x > 1.0 {
            c = c.map(|v| l + (v - l) * (1.0 - l) / (x - l));
        }
        c
    };
    let set_sat = |c: [f32; 3], s: f32| {
        let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        if x > n {
            c.map(|v| (v - n) * s / (x - n))
        } else {
            [0.0; 3]
        }
    };
    let hard = |s: f32, b: f32| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            let t = 2.0 * s - 1.0;
            b + t - b * t
        }
    };
    let f = |s: f32, b: f32| match m {
        K::Multiply => s * b,
        K::Screen => s + b - s * b,
        K::Overlay => hard(b, s),
        K::Darken => s.min(b),
        K::Lighten => s.max(b),
        K::ColorDodge => {
            if b == 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        K::ColorBurn => {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        K::HardLight => hard(s, b),
        K::SoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        K::Difference => (s - b).abs(),
        K::Exclusion => s + b - 2.0 * s * b,
        _ => s,
    };
    let c = match m {
        K::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        K::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        K::Color => set_lum(cs, lum(cb)),
        K::Luminosity => set_lum(cb, lum(cs)),
        _ => [f(cs[0], cb[0]), f(cs[1], cb[1]), f(cs[2], cb[2])],
    };
    let a = sa + da - sa * da;
    let mut o = [0u8; 4];
    for i in 0..3 {
        let v = sa * (1.0 - da) * cs[i] + sa * da * c[i] + (1.0 - sa) * da * cb[i];
        o[i] = (v * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    o[3] = (a * 255.0).round() as u8;
    u32::from_le_bytes(o)
}
/// Three box passes per axis over a single channel, approximating a Gaussian.
pub fn blur_mask(m: &mut Mask, sigma: f32) {
    let (w, h) = (m.w as usize, m.h as usize);
    let mut v: Vec<u32> = m.a.iter().map(|a| *a as u32).collect();
    blur(&mut v, w, h, sigma, 1);
    for (a, x) in m.a.iter_mut().zip(v) {
        *a = x as u8;
    }
}
pub fn blur_px(px: &mut [u32], w: usize, h: usize, sigma: f32) {
    blur(px, w, h, sigma, 4)
}
/// How far each of the three box blurs reaches to either side.
fn passes(sigma: f32) -> [usize; 3] {
    if sigma <= 0.0 {
        return [0; 3];
    }
    let ideal = (12.0 * sigma * sigma / 3.0 + 1.0).sqrt();
    let mut lo = ideal.floor() as i32;
    if lo % 2 == 0 {
        lo -= 1;
    }
    let m = ((12.0 * sigma * sigma - (3 * lo * lo + 12 * lo + 9) as f32) / (-4 * lo - 4) as f32).round() as i32;
    [0, 1, 2].map(|pass| (((if pass < m { lo } else { lo + 2 }) - 1) / 2).max(0) as usize)
}
fn blur(px: &mut [u32], w: usize, h: usize, sigma: f32, ch: usize) {
    if sigma <= 0.0 || w == 0 || h == 0 {
        return;
    }
    let mut line = vec![0u32; w.max(h)];
    for r in passes(sigma) {
        let r = r as i32;
        if r == 0 {
            continue;
        }
        for axis in 0..2 {
            let (n, k, st, sk) = if axis == 0 { (w, h, 1, w) } else { (h, w, w, 1) };
            for j in 0..k {
                for i in 0..n {
                    line[i] = px[j * sk + i * st];
                }
                let mut s = [0u32; 4];
                let get = |i: i32| if i < 0 || i >= n as i32 { 0 } else { line[i as usize] };
                let d = (2 * r + 1) as u32;
                for i in -r..=r {
                    let c = get(i);
                    for q in 0..ch {
                        s[q] += c >> (8 * q) & 255;
                    }
                }
                for i in 0..n {
                    let mut c = 0;
                    for q in 0..ch {
                        c |= ((s[q] + d / 2) / d) << (8 * q);
                    }
                    px[j * sk + i * st] = c;
                    let (a, b) = (get(i as i32 + r + 1), get(i as i32 - r));
                    for q in 0..ch {
                        s[q] = s[q] + (a >> (8 * q) & 255) - (b >> (8 * q) & 255);
                    }
                }
            }
        }
    }
}

pub fn cover_free(p: &Path, eo: bool, area: Rect) -> Option<Mask> {
    if area.empty() {
        return None;
    }
    let (x, y) = (area.x.floor() as i32, area.y.floor() as i32);
    let (w, h) = (area.w.ceil() as i32 + 1, area.h.ceil() as i32 + 1);
    if w as i64 * h as i64 > 64_000_000 {
        return None;
    }
    let mut s = Surf::new(0, 0, 0, 0);
    s.x = x;
    s.y = y;
    s.w = w;
    s.h = h;
    let m = s.cover(p, eo, s.area())?;
    if m.x == x && m.y == y && m.w == w && m.h == h {
        return Some(m);
    }
    let mut o = Mask { x, y, w, h, a: vec![0; (w * h) as usize] };
    for r in 0..m.h {
        let d = ((m.y + r - y) * w + m.x - x) as usize;
        o.a[d..d + m.w as usize].copy_from_slice(&m.a[(r * m.w) as usize..((r + 1) * m.w) as usize]);
    }
    Some(o)
}
/// What a blurred shadow looks like, apart from where it is and how long its
/// sides are. Edges are in parts of a pixel, left, top, right and bottom, from
/// a whole pixel near the shadow.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ShadowKey {
    cast: [i32; 4],
    edge: [i32; 4],
    cast_r: [(u32, u32); 4],
    edge_r: [(u32, u32); 4],
    sigma: u32,
    inset: bool,
    /// The column and the row that are repeated.
    mid: (i32, i32),
}
/// Where a shadow goes: its whole pixel, and how often the middle column and
/// row come again.
pub struct ShadowAt {
    x: i32,
    y: i32,
    more: (i32, i32),
}
/// Positions are told apart to this part of a pixel.
const PART: f32 = 256.0;

impl ShadowKey {
    /// `cast` is the box that is blurred. An inset shadow is what lies outside
    /// of it and inside of `edge`; any other is what lies outside of `edge`.
    pub fn new(
        cast: (Rect, [(f32, f32); 4]),
        edge: (Rect, [(f32, f32); 4]),
        sigma: f32,
        inset: bool,
    ) -> Option<(ShadowKey, ShadowAt)> {
        let base = if inset { edge.0 } else { cast.0 };
        let far = |r: Rect| [r.x, r.y, r.w, r.h].iter().any(|v| !(v.abs() < 1e6));
        if far(cast.0) || far(edge.0) || !sigma.is_finite() {
            return None;
        }
        let (x, y) = (base.x.floor(), base.y.floor());
        let part = |r: Rect| [r.x - x, r.y - y, r.x + r.w - x, r.y + r.h - y].map(|v| (v * PART).round() as i32);
        let (mut a, mut b) = (part(cast.0), part(edge.0));
        let px = |v: i32| v as f64 / PART as f64;
        let reach = passes(sigma).iter().sum::<usize>() as f32;
        // Between the corners, and out of reach of the blur from them, all
        // columns are the same, and so are all rows. One of them is enough.
        let mut one = |i: usize, ca: (f32, f32), cb: (f32, f32)| {
            let lo = (px(a[i]) + (ca.0 + reach) as f64).max(px(b[i]) + cb.0 as f64).ceil() as i32;
            let hi = (px(a[i + 2]) - (ca.1 + reach) as f64).min(px(b[i + 2]) - cb.1 as f64).floor() as i32;
            let more = (hi - lo - 1).max(0);
            a[i + 2] -= more * PART as i32;
            b[i + 2] -= more * PART as i32;
            (if more > 0 { lo } else { 0 }, more)
        };
        let wide = |c: &[(f32, f32); 4]| (c[0].0.max(c[3].0), c[1].0.max(c[2].0));
        let high = |c: &[(f32, f32); 4]| (c[0].1.max(c[1].1), c[2].1.max(c[3].1));
        let (mx, nx) = one(0, wide(&cast.1), wide(&edge.1));
        let (my, ny) = one(1, high(&cast.1), high(&edge.1));
        let bits = |c: [(f32, f32); 4]| c.map(|c| (c.0.to_bits(), c.1.to_bits()));
        let k = ShadowKey {
            cast: a,
            edge: b,
            cast_r: bits(cast.1),
            edge_r: bits(edge.1),
            sigma: sigma.to_bits(),
            inset,
            mid: (mx, my),
        };
        Some((k, ShadowAt { x: x as i32, y: y as i32, more: (nx, ny) }))
    }
    fn reach(&self) -> i32 {
        passes(f32::from_bits(self.sigma)).iter().sum::<usize>() as i32
    }
    /// The pixels that are kept: left, top, width and height.
    fn area(&self) -> (i32, i32, i32, i32) {
        let (e, g) = if self.inset { (&self.edge, 0) } else { (&self.cast, self.reach()) };
        let end = |v: i32| (v as f32 / PART).ceil() as i32 + g;
        (-g, -g, (end(e[2]) + g).max(0), (end(e[3]) + g).max(0))
    }
    /// How many bytes the picture needs.
    pub fn size(&self) -> usize {
        let (_, _, w, h) = self.area();
        w as usize * h as usize
    }
}
impl ShadowAt {
    /// The part of the device that the shadow may touch.
    pub fn bounds(&self, k: &ShadowKey) -> Rect {
        let (x, y, w, h) = k.area();
        Rect::new((self.x + x) as f32, (self.y + y) as f32, (w + self.more.0) as f32, (h + self.more.1) as f32)
    }
}
/// A blurred shadow without the columns and rows that only repeat.
pub struct ShadowTile {
    m: Mask,
    mid: (i32, i32),
}
impl ShadowTile {
    pub fn new(k: &ShadowKey) -> Option<ShadowTile> {
        let (x, y, w, h) = k.area();
        if w <= 0 || h <= 0 {
            return None;
        }
        let area = Rect::new(x as f32, y as f32, w as f32, h as f32);
        let shape = |e: &[i32; 4], c: &[(u32, u32); 4]| {
            let e = e.map(|v| v as f32 / PART);
            let c = c.map(|c| (f32::from_bits(c.0), f32::from_bits(c.1)));
            Path::round(Rect::new(e[0], e[1], e[2] - e[0], e[3] - e[1]), &c)
        };
        let (cast, edge) = (shape(&k.cast, &k.cast_r), shape(&k.edge, &k.edge_r));
        let around = |p: &Path, a: Rect| {
            let mut o = Path::rect(a.join(p.bounds()).grow(4.0));
            o.append(p);
            o
        };
        // Curves that cross the border of what is drawn are not exact there.
        let r = k.cast_r.iter().chain(&k.edge_r).map(|c| f32::from_bits(c.0)).fold(0.0, f32::max);
        let wide = area.grow(r.ceil());
        // Around an inset shadow all is dark, as far as the blur can see.
        let (mut m, cut) = if k.inset {
            let a = wide.grow(k.reach() as f32);
            (cover_free(&around(&cast, a), true, a)?, cover_free(&edge, false, area)?)
        } else {
            (cover_free(&cast, false, area)?, cover_free(&around(&edge, wide), true, wide)?)
        };
        blur_mask(&mut m, f32::from_bits(k.sigma));
        let mut a = Vec::with_capacity(w as usize * h as usize);
        for r in y..y + h {
            let row = |m: &Mask| ((r - m.y) * m.w + x - m.x) as usize;
            let (p, q) = (&m.a[row(&m)..][..w as usize], &cut.a[row(&cut)..][..w as usize]);
            a.extend(p.iter().zip(q).map(|(p, q)| ((*p as u32 * *q as u32 + 127) / 255) as u8));
        }
        Some(ShadowTile { m: Mask { x, y, w, h, a }, mid: (k.mid.0 - x, k.mid.1 - y) })
    }
    pub fn size(&self) -> usize {
        self.m.a.len()
    }
}
impl Surf {
    /// Draws a kept shadow, with its middle column and row as often as needed.
    pub fn shadow(&mut self, t: &ShadowTile, at: &ShadowAt, s: &Src, clip: &Clip, mode: K) {
        let c = clip.r.cut(self.area());
        let (cx0, cx1) = (c.x.round() as i32, (c.x + c.w).round() as i32);
        let (cy0, cy1) = (c.y.round() as i32, (c.y + c.h).round() as i32);
        let m = &t.m;
        let (x, y) = (at.x + m.x, at.y + m.y);
        let (nx, ny) = at.more;
        // The middle column with its copies.
        let (a, b) = (x + t.mid.0, x + t.mid.0 + 1 + nx);
        let (ma, mb) = (a.max(cx0), b.min(cx1));
        let mut same = vec![0u8; (mb - ma).max(0) as usize];
        for yy in y.max(cy0)..(y + m.h + ny).min(cy1) {
            let r = yy - y;
            let r = if r <= t.mid.1 { r } else { (r - ny).max(t.mid.1) };
            let row = &m.a[(r * m.w) as usize..][..m.w as usize];
            // Columns `p` to `q`; column `o` of the device is the first of the row.
            let mut put = |p: i32, q: i32, o: i32| {
                let (p, q) = (p.max(cx0), q.min(cx1));
                if p < q {
                    self.span(p, q, yy, Some(&row[(p - o) as usize..(q - o) as usize]), s, clip, mode);
                }
            };
            put(x, a, x);
            put(b, x + m.w + nx, x + nx);
            let v = row[t.mid.0 as usize];
            if ma < mb && v > 0 {
                same.fill(v);
                self.span(ma, mb, yy, Some(&same), s, clip, mode);
            }
        }
    }
}

/// The coverage, within `area`, of a rounded rectangle blurred by a Gaussian.
/// `radii` go clockwise from the top left. It is exact across each row and
/// sampled down the columns, which is far cheaper than blurring a large mask.
pub fn shadow_mask(r: Rect, radii: &[(f32, f32); 4], sigma: f32, area: Rect) -> Option<Mask> {
    let reach = 3.0 * sigma;
    let a = area.cut(r.grow(reach));
    let (x0, y0) = (a.x.floor() as i32, a.y.floor() as i32);
    let (w, h) = ((a.x + a.w).ceil() as i32 - x0, (a.y + a.h).ceil() as i32 - y0);
    if a.empty() || w <= 0 || h <= 0 {
        return None;
    }
    // The normal distribution up to t standard deviations, for t in -3..3.
    let table: Vec<f32> = {
        let mut sum = 0.0;
        let mut v: Vec<f32> = (0..=600)
            .map(|i| {
                let t = i as f32 / 100.0 - 3.0;
                sum += (-t * t / 2.0).exp();
                sum
            })
            .collect();
        v.iter_mut().for_each(|v| *v /= sum);
        v[0] = 0.0;
        v
    };
    let phi = |d: f32| table[((d / sigma).clamp(-3.0, 3.0) * 100.0 + 300.0) as usize];
    let (top, bottom, left, right) = (r.y, r.y + r.h, r.x, r.x + r.w);
    // How far a corner pulls the side in at height y.
    let inset = |y: f32, (rx, ry): (f32, f32), depth: f32| {
        if rx <= 0.0 || ry <= 0.0 || depth >= ry {
            return 0.0;
        }
        let t = ((ry - depth) / ry).min(1.0);
        let _ = y;
        rx * (1.0 - (1.0 - t * t).max(0.0).sqrt())
    };
    let n = if radii.iter().any(|c| c.0 > 0.0) { 12 } else { 1 };
    let mut out = vec![0u8; (w * h) as usize];
    let mut slices = Vec::with_capacity(n);
    for (j, row) in out.chunks_mut(w as usize).enumerate() {
        let y = (y0 + j as i32) as f32 + 0.5;
        let (lo, hi) = (top.max(y - reach), bottom.min(y + reach));
        if hi <= lo {
            continue;
        }
        slices.clear();
        for i in 0..n {
            let step = (hi - lo) / n as f32;
            let (p, q) = (lo + step * i as f32, lo + step * (i + 1) as f32);
            let t = (p + q) / 2.0;
            let l = left + inset(t, radii[0], t - top).max(inset(t, radii[3], bottom - t));
            let rt = right - inset(t, radii[1], t - top).max(inset(t, radii[2], bottom - t));
            slices.push((phi(q - y) - phi(p - y), l, rt.max(l)));
        }
        let at = |x: f32| {
            let v: f32 = slices.iter().map(|&(k, l, rt)| k * (phi(x - l) - phi(x - rt))).sum();
            (v * 255.0).round().clamp(0.0, 255.0) as u8
        };
        // Between these the row is one value.
        let flat_from = slices.iter().fold(left, |m, s| m.max(s.1)) + reach;
        let flat_to = slices.iter().fold(right, |m, s| m.min(s.2)) - reach;
        let col = |x: f32| ((x - x0 as f32).ceil() as i64).clamp(0, w as i64) as usize;
        let (mut i0, i1) = (col(flat_from), col(flat_to));
        if i1 > i0 {
            row[i0..i1].fill(at((x0 + i0 as i32) as f32 + 0.5));
        } else {
            i0 = w as usize;
        }
        for (i, px) in row.iter_mut().enumerate() {
            if i < i0 || i >= i1 {
                *px = at((x0 + i as i32) as f32 + 0.5);
            }
        }
    }
    Some(Mask { x: x0, y: y0, w, h, a: out })
}

#[cfg(test)]
mod shadow_tests {
    use super::*;

    #[test]
    fn matches_a_blurred_rounded_rectangle() {
        let r = Rect::new(40.0, 40.0, 120.0, 60.0);
        for radius in [0.0, 16.0] {
            let m = shadow_mask(r, &[(radius, radius); 4], 8.0, Rect::new(0.0, 0.0, 200.0, 140.0)).unwrap();
            let get = |x: i32, y: i32| {
                let (i, j) = (x - m.x, y - m.y);
                if i < 0 || j < 0 || i >= m.w || j >= m.h {
                    0
                } else {
                    m.a[(j * m.w + i) as usize] as i32
                }
            };
            assert!(get(100, 70) >= 250, "middle");
            assert!((get(100, 40) - 128).abs() <= 16, "top edge {}", get(100, 40));
            assert!((get(40, 70) - 128).abs() <= 16, "left edge {}", get(40, 70));
            assert!(get(5, 5) <= 2, "far away");
            assert_eq!(get(70, 55), get(129, 84), "symmetry");
        }
    }
}
