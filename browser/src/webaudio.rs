//! Web Audio: a graph of nodes that is computed in blocks on the sound thread.
//! Scripts only see numbers of nodes; `js/audio.js` wraps them.
use crate::audio::{self, Resampler, Room, Sound, Voice};
use crate::bind::*;
use crate::net::{Event, Msg};
use crate::page::{next_id, pg};
use js::value::*;
use js::{Res, Vm};
use std::collections::{HashMap, VecDeque};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{mpsc, Arc, Mutex};

/// Frames that are computed together.
const N: usize = 128;
type Block = [[f32; N]; 2];
type Wave = Arc<(u32, Vec<Vec<f32>>)>;

#[derive(Clone)]
enum Ev {
    Set(f64, f64),
    Line(f64, f64),
    Exp(f64, f64),
    Target(f64, f64, f64),
    Curve(f64, f64, Vec<f32>),
}
impl Ev {
    fn time(&self) -> f64 {
        match self {
            Ev::Set(t, _) | Ev::Line(t, _) | Ev::Exp(t, _) | Ev::Target(t, ..) | Ev::Curve(t, ..) => *t,
        }
    }
}
#[derive(Default)]
struct Param {
    value: f64,
    /// When `value` was reached.
    since: f64,
    evs: VecDeque<Ev>,
    inputs: Vec<(usize, usize)>,
}
impl Param {
    fn at(&self, t: f64) -> f64 {
        let (mut v, mut t0) = (self.value, self.since);
        for (k, e) in self.evs.iter().enumerate() {
            let next = self.evs.get(k + 1).map_or(f64::MAX, |e| e.time());
            match e {
                Ev::Set(a, x) => {
                    if *a > t {
                        return v;
                    }
                    (v, t0) = (*x, *a);
                }
                Ev::Line(a, x) => {
                    if *a > t {
                        return v + (x - v) * ((t - t0) / (a - t0)).clamp(0.0, 1.0);
                    }
                    (v, t0) = (*x, *a);
                }
                Ev::Exp(a, x) => {
                    if *a > t {
                        return if v * x > 0.0 { v * (x / v).powf(((t - t0) / (a - t0)).clamp(0.0, 1.0)) } else { v };
                    }
                    (v, t0) = (*x, *a);
                }
                Ev::Target(a, x, tau) => {
                    if *a > t {
                        return v;
                    }
                    let end = t.min(next);
                    v = if *tau > 0.0 { x + (v - x) * (-(end - a) / tau).exp() } else { *x };
                    t0 = end;
                }
                Ev::Curve(a, d, c) => {
                    if *a > t {
                        return v;
                    }
                    let f = ((t - a) / d).clamp(0.0, 1.0) * (c.len() - 1) as f64;
                    let i = (f as usize).min(c.len() - 2);
                    v = c[i] as f64 + (c[i + 1] - c[i]) as f64 * (f - i as f64);
                    t0 = a + d;
                    if t < t0 {
                        return v;
                    }
                }
            }
        }
        v
    }
    /// Drops what lies before `t` and can no longer matter.
    fn tidy(&mut self, t: f64) {
        while let Some(e) = self.evs.front() {
            let end = match e {
                Ev::Curve(a, d, _) => a + d,
                // Goes on until the next one starts.
                Ev::Target(..) => self.evs.get(1).map_or(f64::MAX, |e| e.time()),
                e => e.time(),
            };
            if end > t {
                return;
            }
            let v = Param { value: self.value, since: self.since, evs: [e.clone()].into(), inputs: vec![] }.at(end);
            (self.value, self.since) = (v, end);
            self.evs.pop_front();
        }
    }
    fn add(&mut self, e: Ev) {
        let i = self.evs.iter().position(|x| x.time() > e.time()).unwrap_or(self.evs.len());
        self.evs.insert(i, e);
    }
}
#[derive(Default, Clone, Copy)]
struct Two {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}
struct Source {
    start: f64,
    stop: f64,
    done: bool,
}
struct Clip {
    data: Option<Wave>,
    pos: f64,
    offset: f64,
    left: f64,
    looping: bool,
    from: f64,
    to: f64,
    begun: bool,
}
/// Convolution in the frequency domain, block by block.
struct Conv {
    parts: Vec<[Vec<(f32, f32)>; 2]>,
    past: VecDeque<[Vec<(f32, f32)>; 2]>,
    last: Block,
}
enum Kind {
    Out,
    Gain,
    Osc(u8, f64, Arc<Vec<f32>>, Source),
    Clip(Box<Clip>, Source),
    Const(Source),
    Biquad(u8, [Two; 2]),
    Iir(Vec<f64>, Vec<f64>, [VecDeque<f64>; 2]),
    Pan,
    Space(Box<[f64; 12]>),
    Delay(Vec<[f32; 2]>, usize),
    /// Change in decibels, and sound that waits so that the change comes first.
    Comp(f64, VecDeque<[f32; 2]>),
    Analyser(Vec<f32>, usize),
    Shape(Vec<f32>),
    Split(Vec<Block>),
    Merge,
    Conv(Option<Box<Conv>>),
    Media(Arc<Slot>),
}
struct Node {
    kind: Kind,
    params: Vec<Param>,
    /// Node, its output, and the input here.
    inputs: Vec<(usize, usize, usize)>,
    out: Box<Block>,
    /// Block for which `out` was computed.
    seen: u64,
    loud: bool,
    /// Scripts can still reach it.
    held: bool,
}
/// The sound of a media element on its way into a graph.
#[derive(Default)]
pub struct Slot(pub Mutex<Option<Arc<Voice>>>);

struct Graph {
    nodes: Vec<Option<Node>>,
    rate: f64,
    block: u64,
    ear: [f64; 9],
    ended: Vec<u32>,
    comp: f64,
}
fn fft(a: &mut [(f32, f32)], back: bool) {
    let n = a.len();
    let mut j = 0;
    for i in 1..n {
        let mut b = n >> 1;
        while j & b != 0 {
            j ^= b;
            b >>= 1;
        }
        j ^= b;
        if i < j {
            a.swap(i, j);
        }
    }
    let mut l = 2;
    while l <= n {
        let g = 2.0 * PI / l as f64 * if back { 1.0 } else { -1.0 };
        let w: Vec<(f32, f32)> =
            (0..l / 2).map(|k| ((g * k as f64).cos() as f32, (g * k as f64).sin() as f32)).collect();
        for c in a.chunks_exact_mut(l) {
            let (x, y) = c.split_at_mut(l / 2);
            for ((x, y), w) in x.iter_mut().zip(y).zip(&w) {
                let t = (y.0 * w.0 - y.1 * w.1, y.0 * w.1 + y.1 * w.0);
                *y = (x.0 - t.0, x.1 - t.1);
                *x = (x.0 + t.0, x.1 + t.1);
            }
        }
        l *= 2;
    }
}
impl Conv {
    fn new(w: &Wave, normal: bool) -> Conv {
        let n = w.1.first().map_or(0, |c| c.len());
        let mut k = 1.0;
        if normal {
            let p: f64 = w.1.iter().flatten().map(|v| *v as f64 * *v as f64).sum();
            let p = (p / (w.1.len().max(1) * n.max(1)) as f64).sqrt().max(0.000125);
            k = 1.0 / p * 0.00125 * (44100.0 / w.0 as f64);
        }
        let parts = (0..n.div_ceil(N))
            .map(|i| {
                [0, 1].map(|c| {
                    let s = w.1.get(c).unwrap_or(&w.1[0]);
                    let mut a: Vec<(f32, f32)> = vec![(0.0, 0.0); 2 * N];
                    for (o, v) in a.iter_mut().zip(&s[i * N..n.min(i * N + N)]) {
                        o.0 = (*v as f64 * k) as f32;
                    }
                    fft(&mut a, false);
                    a
                })
            })
            .collect();
        Conv { parts, past: VecDeque::new(), last: [[0.0; N]; 2] }
    }
    fn run(&mut self, x: &Block, out: &mut Block) {
        let f = [0, 1].map(|c| {
            let mut a: Vec<(f32, f32)> = self.last[c].iter().chain(&x[c]).map(|v| (*v, 0.0)).collect();
            fft(&mut a, false);
            a
        });
        self.last = *x;
        self.past.push_front(f);
        self.past.truncate(self.parts.len());
        for c in 0..2 {
            let mut s = vec![(0f32, 0f32); 2 * N];
            for (h, x) in self.parts.iter().zip(&self.past) {
                for ((s, h), x) in s.iter_mut().zip(&h[c]).zip(&x[c]) {
                    s.0 += h.0 * x.0 - h.1 * x.1;
                    s.1 += h.0 * x.1 + h.1 * x.0;
                }
            }
            fft(&mut s, true);
            for (o, s) in out[c].iter_mut().zip(&s[N..]) {
                *o = s.0 / (2 * N) as f32;
            }
        }
    }
}
/// Factors of the filters in the Web Audio standard.
fn biquad(ty: u8, f: f64, q: f64, gain: f64, rate: f64) -> [f64; 5] {
    let f = (f / (rate / 2.0)).clamp(0.0, 1.0);
    let w = PI * f;
    let (s, c) = w.sin_cos();
    let a = 10f64.powf(gain / 40.0);
    let aq = s / (2.0 * q.max(1e-4));
    let adb = s / (2.0 * 10f64.powf(q / 20.0));
    let sh = s / 2.0 * 2f64.sqrt();
    let r = 2.0 * a.sqrt() * sh;
    let (b0, b1, b2, a0, a1, a2) = match ty {
        0 if f >= 1.0 => (1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
        1 if f <= 0.0 => (1.0, 0.0, 0.0, 1.0, 0.0, 0.0),
        0 => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + adb, -2.0 * c, 1.0 - adb),
        1 => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + adb, -2.0 * c, 1.0 - adb),
        2 => (aq, 0.0, -aq, 1.0 + aq, -2.0 * c, 1.0 - aq),
        3 => (
            a * ((a + 1.0) - (a - 1.0) * c + r),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - r),
            (a + 1.0) + (a - 1.0) * c + r,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - r,
        ),
        4 => (
            a * ((a + 1.0) + (a - 1.0) * c + r),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - r),
            (a + 1.0) - (a - 1.0) * c + r,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - r,
        ),
        5 => (1.0 + aq * a, -2.0 * c, 1.0 - aq * a, 1.0 + aq / a, -2.0 * c, 1.0 - aq / a),
        6 => (1.0, -2.0 * c, 1.0, 1.0 + aq, -2.0 * c, 1.0 - aq),
        _ => (1.0 - aq, -2.0 * c, 1.0 + aq, 1.0 + aq, -2.0 * c, 1.0 - aq),
    };
    [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0]
}
/// Smooths the jump of a wave, against tones that are not in it.
fn blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}
fn pan(p: f64, x: &Block, i: usize, stereo: bool) -> [f32; 2] {
    let p = p.clamp(-1.0, 1.0);
    let (l, r) = (x[0][i] as f64, x[1][i] as f64);
    if !stereo {
        let (s, c) = ((p + 1.0) * PI / 4.0).sin_cos();
        [(l * c) as f32, (l * s) as f32]
    } else if p <= 0.0 {
        let (s, c) = ((p + 1.0) * PI / 2.0).sin_cos();
        [(l + r * c) as f32, (r * s) as f32]
    } else {
        let (s, c) = (p * PI / 2.0).sin_cos();
        [(l * c) as f32, (r + l * s) as f32]
    }
}
impl Graph {
    fn time(&self) -> f64 {
        self.block as f64 * N as f64 / self.rate
    }
    /// The output of a node for the current block.
    fn pull(&mut self, i: usize, k: usize) -> Option<Block> {
        self.run(i);
        let n = self.nodes.get(i)?.as_ref()?;
        if !n.loud {
            return None;
        }
        Some(match &n.kind {
            Kind::Split(v) => *v.get(k)?,
            _ => *n.out,
        })
    }
    fn run(&mut self, i: usize) {
        let (now, dt) = (self.time(), 1.0 / self.rate);
        let Some(n) = self.nodes.get_mut(i).and_then(|n| n.as_mut()) else { return };
        // In a loop of nodes the last block is used.
        if n.seen == self.block + 1 {
            return;
        }
        n.seen = self.block + 1;
        let inputs = n.inputs.clone();
        let mut x: Block = [[0.0; N]; 2];
        let mut loud = false;
        let merge = matches!(n.kind, Kind::Merge);
        for (a, k, to) in inputs {
            if let Some(b) = self.pull(a, k) {
                loud = true;
                if merge {
                    // Only the first two channels can be heard.
                    if to < 2 {
                        x[to].iter_mut().zip(&b[0]).for_each(|(x, b)| *x += b);
                    }
                } else {
                    for c in 0..2 {
                        x[c].iter_mut().zip(&b[c]).for_each(|(x, b)| *x += b);
                    }
                }
            }
        }
        // Values of the parameters for every frame.
        let mut ps: Vec<[f64; N]> = vec![];
        let count = self.nodes[i].as_ref().unwrap().params.len();
        for k in 0..count {
            let q = &self.nodes[i].as_ref().unwrap().params[k];
            let from = q.inputs.clone();
            let mut v =
                if q.evs.is_empty() { [q.value; N] } else { std::array::from_fn(|f| q.at(now + f as f64 * dt)) };
            for (a, k) in from {
                if let Some(b) = self.pull(a, k) {
                    v.iter_mut().zip(&b[0]).zip(&b[1]).for_each(|((v, l), r)| *v += (*l + *r) as f64 / 2.0);
                }
            }
            ps.push(v);
        }
        let (rate, ear) = (self.rate, self.ear);
        let n = self.nodes[i].as_mut().unwrap();
        for q in &mut n.params {
            if !q.evs.is_empty() {
                q.tidy(now + N as f64 * dt);
            }
        }
        let out = &mut *n.out;
        let mut over = false;
        let mut comp = None;
        let frame = |f: usize| now + f as f64 * dt;
        let active = |s: &Source, f: usize| frame(f) >= s.start - dt / 2.0 && frame(f) < s.stop - dt / 2.0;
        n.loud = match &mut n.kind {
            Kind::Out | Kind::Merge => {
                *out = x;
                loud
            }
            Kind::Gain => {
                for c in 0..2 {
                    for f in 0..N {
                        out[c][f] = x[c][f] * ps[0][f] as f32;
                    }
                }
                loud
            }
            Kind::Const(s) => {
                for f in 0..N {
                    let v = if active(s, f) { ps[0][f] as f32 } else { 0.0 };
                    (out[0][f], out[1][f]) = (v, v);
                }
                over = !s.done && now + N as f64 * dt >= s.stop;
                s.done |= over;
                !s.done || over
            }
            Kind::Osc(ty, ph, table, s) => {
                let on = !s.done && now + N as f64 * dt > s.start;
                if on {
                    for f in 0..N {
                        let hz = ps[0][f] * 2f64.powf(ps[1][f] / 1200.0);
                        let mut v = 0.0;
                        if active(s, f) {
                            let d = (hz / rate).abs().min(0.5);
                            v = match ty {
                                0 => (2.0 * PI * *ph).sin(),
                                1 => (if *ph < 0.5 { 1.0 } else { -1.0 }) + blep(*ph, d) - blep((*ph + 0.5).fract(), d),
                                2 => {
                                    let p = (*ph + 0.5).fract();
                                    2.0 * p - 1.0 - blep(p, d)
                                }
                                3 => 4.0 * ((*ph + 0.75).fract() - 0.5).abs() - 1.0,
                                _ => {
                                    let p = *ph * (table.len() - 1) as f64;
                                    let i = p as usize;
                                    table[i] as f64 + (table[i + 1] - table[i]) as f64 * (p - i as f64)
                                }
                            };
                            *ph = (*ph + hz / rate).rem_euclid(1.0);
                        }
                        (out[0][f], out[1][f]) = (v as f32, v as f32);
                    }
                }
                over = !s.done && now + N as f64 * dt >= s.stop;
                s.done |= over;
                on
            }
            Kind::Clip(c, s) => {
                let on = !s.done && now + N as f64 * dt > s.start;
                if on {
                    *out = [[0.0; N]; 2];
                    if let Some(w) = c.data.clone().filter(|w| !w.1.is_empty() && !w.1[0].is_empty()) {
                        let (r, len) = (w.0 as f64, w.1[0].len());
                        let (l, rr) = (&w.1[0], w.1.get(1).unwrap_or(&w.1[0]));
                        let end = len as f64 / r;
                        let (a, b) = if c.from < c.to { (c.from.max(0.0), c.to.min(end)) } else { (0.0, end) };
                        for f in 0..N {
                            if !active(s, f) {
                                continue;
                            }
                            if !c.begun {
                                c.begun = true;
                                c.pos = c.offset.clamp(0.0, end);
                                if s.start > 0.0 {
                                    c.pos += (frame(f) - s.start).max(0.0) * ps[0][f];
                                }
                            }
                            if c.looping && (c.pos >= b || c.pos < a && ps[0][f] < 0.0) && b > a {
                                c.pos = a + (c.pos - a).rem_euclid(b - a);
                            }
                            if c.left <= 0.0 || !c.looping && (c.pos >= end || c.pos < 0.0) {
                                s.stop = frame(f);
                                break;
                            }
                            let p = c.pos * r;
                            // Exact steps need no blending.
                            let i = (p + 1e-4) as usize;
                            let t = ((p - i as f64) as f32).max(0.0);
                            let i = i.min(len - 1);
                            let j = if i + 1 < len {
                                i + 1
                            } else if c.looping {
                                (a * r) as usize
                            } else {
                                i
                            };
                            out[0][f] = l[i] + (l[j] - l[i]) * t;
                            out[1][f] = rr[i] + (rr[j] - rr[i]) * t;
                            let k = ps[0][f] * 2f64.powf(ps[1][f] / 1200.0);
                            c.pos += k * dt;
                            c.left -= k.abs() * dt;
                        }
                    }
                }
                over = !s.done && now + N as f64 * dt >= s.stop;
                s.done |= over;
                on
            }
            Kind::Biquad(ty, st) => {
                let tail = st.iter().any(|s| s.y1.abs() + s.y2.abs() > 1e-6);
                if loud || tail {
                    let still = ps.iter().all(|p| p[0] == p[N - 1]);
                    let coef =
                        |f: usize| biquad(*ty, ps[0][f] * 2f64.powf(ps[1][f] / 1200.0), ps[2][f], ps[3][f], rate);
                    let mut k = coef(0);
                    for f in 0..N {
                        if !still && f % 4 == 0 {
                            k = coef(f);
                        }
                        for c in 0..2 {
                            let (s, v) = (&mut st[c], x[c][f] as f64);
                            let y = k[0] * v + k[1] * s.x1 + k[2] * s.x2 - k[3] * s.y1 - k[4] * s.y2;
                            *s = Two { x1: v, x2: s.x1, y1: y, y2: s.y1 };
                            out[c][f] = y as f32;
                        }
                    }
                }
                loud || tail
            }
            Kind::Iir(b, a, st) => {
                for c in 0..2 {
                    for f in 0..N {
                        let v = x[c][f] as f64;
                        let s = &mut st[c];
                        let y = b[0] * v + s.front().copied().unwrap_or(0.0);
                        let m = a.len().max(b.len());
                        s.resize(m, 0.0);
                        for k in 1..m {
                            let n = s.get(k).copied().unwrap_or(0.0);
                            s[k - 1] = n + b.get(k).unwrap_or(&0.0) * v - a.get(k).unwrap_or(&0.0) * y;
                        }
                        s[m - 1] = 0.0;
                        out[c][f] = y as f32;
                    }
                }
                true
            }
            Kind::Pan => {
                let st = x[0] != x[1];
                for f in 0..N {
                    let v = pan(ps[0][f], &x, f, st);
                    (out[0][f], out[1][f]) = (v[0], v[1]);
                }
                loud
            }
            Kind::Space(k) => {
                // Position, direction, then distances and cones.
                let p = [ps[0][0] - ear[0], ps[1][0] - ear[1], ps[2][0] - ear[2]];
                let dot = |a: &[f64], b: &[f64]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                let d = dot(&p, &p).sqrt();
                let (fw, up) = (&ear[3..6], &ear[6..9]);
                let side =
                    [fw[1] * up[2] - fw[2] * up[1], fw[2] * up[0] - fw[0] * up[2], fw[0] * up[1] - fw[1] * up[0]];
                let sl = dot(&side, &side).sqrt().max(1e-9);
                let az = if d > 0.0 { (dot(&p, &side) / sl / d).clamp(-1.0, 1.0) } else { 0.0 };
                let (rf, mx, ro) = (k[1], k[2], k[3]);
                let mut g = match k[0] as u8 {
                    0 => 1.0 - ro.min(1.0) * (d.clamp(rf.min(mx), rf.max(mx)) - rf) / (mx - rf).max(1e-9),
                    1 => rf / (rf + ro * (d.max(rf) - rf)),
                    _ => (d.max(rf) / rf.max(1e-9)).powf(-ro),
                };
                let o = [ps[3][0], ps[4][0], ps[5][0]];
                let ol = dot(&o, &o).sqrt();
                if ol > 0.0 && d > 0.0 && (k[4] < 360.0 || k[5] < 360.0) {
                    let an = (-dot(&p, &o) / d / ol).clamp(-1.0, 1.0).acos().to_degrees();
                    let (a, b) = (k[4] / 2.0, k[5] / 2.0);
                    g *= if an <= a {
                        1.0
                    } else if an >= b {
                        k[6]
                    } else {
                        1.0 + (k[6] - 1.0) * (an - a) / (b - a)
                    };
                }
                let st = x[0] != x[1];
                for f in 0..N {
                    let v = pan(az.asin() / (PI / 2.0), &x, f, st);
                    (out[0][f], out[1][f]) = (v[0] * g as f32, v[1] * g as f32);
                }
                loud
            }
            Kind::Delay(b, at) => {
                for f in 0..N {
                    b[*at] = [x[0][f], x[1][f]];
                    let d = (ps[0][f] * rate).clamp(0.0, (b.len() - 2) as f64);
                    let i = d as usize;
                    let t = (d - i as f64) as f32;
                    let (p, q) = (b[(*at + b.len() - i) % b.len()], b[(*at + b.len() - i - 1) % b.len()]);
                    for c in 0..2 {
                        out[c][f] = p[c] + (q[c] - p[c]) * t;
                    }
                    *at = (*at + 1) % b.len();
                }
                true
            }
            Kind::Comp(env, wait) => {
                let (th, knee, ratio, at, rel) = (ps[0][0], ps[1][0], ps[2][0].max(1.0), ps[3][0], ps[4][0]);
                let curve = |db: f64| {
                    if db <= th {
                        db
                    } else if knee > 0.0 && db < th + knee {
                        let x = db - th;
                        db + (1.0 / ratio - 1.0) * x * x / (2.0 * knee)
                    } else {
                        th + knee / 2.0 + (db - th - knee / 2.0) / ratio
                    }
                };
                let makeup = 10f64.powf(-curve(0.0) / 20.0).powf(0.6);
                let (ka, kr) = ((-dt / at.max(1e-4)).exp(), (-dt / rel.max(1e-4)).exp());
                for f in 0..N {
                    let v = x[0][f].abs().max(x[1][f].abs()) as f64;
                    let db = 20.0 * v.max(1e-6).log10();
                    let want = curve(db) - db;
                    let k = if want < *env { ka } else { kr };
                    *env = want + (*env - want) * k;
                    let g = (10f64.powf(*env / 20.0) * makeup) as f32;
                    wait.push_back([x[0][f], x[1][f]]);
                    let y = wait.pop_front().unwrap_or_default();
                    (out[0][f], out[1][f]) = (y[0] * g, y[1] * g);
                }
                comp = Some(*env);
                loud || wait.iter().any(|v| *v != [0.0; 2])
            }
            Kind::Analyser(b, at) => {
                for f in 0..N {
                    b[*at] = (x[0][f] + x[1][f]) / 2.0;
                    *at = (*at + 1) % b.len();
                }
                *out = x;
                loud
            }
            Kind::Shape(c) => {
                if c.len() < 2 {
                    *out = x;
                } else {
                    for ch in 0..2 {
                        for f in 0..N {
                            let p = (x[ch][f].clamp(-1.0, 1.0) + 1.0) / 2.0 * (c.len() - 1) as f32;
                            let i = (p as usize).min(c.len() - 2);
                            out[ch][f] = c[i] + (c[i + 1] - c[i]) * (p - i as f32);
                        }
                    }
                }
                loud || c.len() >= 2
            }
            Kind::Split(v) => {
                for (k, b) in v.iter_mut().enumerate() {
                    *b = if k < 2 { [x[k], x[k]] } else { [[0.0; N]; 2] };
                }
                loud
            }
            Kind::Conv(c) => match c {
                Some(c) => {
                    c.run(&x, out);
                    true
                }
                None => false,
            },
            Kind::Media(s) => match &*s.0.lock().unwrap() {
                Some(v) => {
                    let mut b = [0f32; 2 * N];
                    v.mix(&mut b);
                    for f in 0..N {
                        (out[0][f], out[1][f]) = (b[2 * f], b[2 * f + 1]);
                    }
                    true
                }
                None => false,
            },
        };
        if let Some(c) = comp {
            self.comp = c;
        }
        if over {
            self.ended.push(i as u32);
        }
    }
    fn step(&mut self) -> Block {
        self.run(0);
        // Meters work even if nobody listens.
        for i in 1..self.nodes.len() {
            if matches!(&self.nodes[i], Some(n) if matches!(n.kind, Kind::Analyser(..)) && n.seen <= self.block) {
                self.run(i);
            }
        }
        let n = self.nodes[0].as_ref().unwrap();
        let r = if n.loud { *n.out } else { [[0.0; N]; 2] };
        self.block += 1;
        if self.block % 64 == 0 {
            self.sweep();
        }
        r
    }
    fn unlink(&mut self, i: usize) {
        for n in self.nodes.iter_mut().flatten() {
            n.inputs.retain(|x| x.0 != i);
            n.params.iter_mut().for_each(|p| p.inputs.retain(|x| x.0 != i));
        }
    }
    /// Removes nodes that scripts forgot and that can make no more sound.
    fn sweep(&mut self) {
        for i in 1..self.nodes.len() {
            let Some(n) = &self.nodes[i] else { continue };
            let quiet = match &n.kind {
                Kind::Osc(.., s) | Kind::Clip(_, s) | Kind::Const(s) => s.done || s.start == f64::INFINITY,
                Kind::Media(_) => false,
                _ => n.inputs.is_empty(),
            };
            if quiet && !n.held {
                self.unlink(i);
                self.nodes[i] = None;
            }
        }
    }
}
/// The state behind an AudioContext.
struct Ctx {
    g: Mutex<Graph>,
    tx: Mutex<mpsc::Sender<Msg>>,
    id: u32,
    rest: Mutex<(VecDeque<f32>, Option<Resampler>)>,
    running: AtomicBool,
}
impl Sound for Ctx {
    fn mix(&self, out: &mut [f32]) -> bool {
        if !self.running.load(Relaxed) {
            return false;
        }
        let mut g = self.g.lock().unwrap();
        let mut r = self.rest.lock().unwrap();
        let (q, rs) = &mut *r;
        let mut tmp = vec![];
        while q.len() < out.len() {
            let b = g.step();
            match rs {
                Some(s) => {
                    tmp.clear();
                    s.run((0..N).map(|i| [b[0][i], b[1][i]]), &mut tmp);
                    q.extend(&tmp);
                }
                None => q.extend((0..N).flat_map(|i| [b[0][i], b[1][i]])),
            }
        }
        let n = out.len();
        out.iter_mut().zip(q.drain(..n)).for_each(|(o, v)| *o = v);
        if !g.ended.is_empty() {
            let _ = self.tx.lock().unwrap().send(Msg { id: self.id, ev: Event::Tick });
        }
        true
    }
}
/// Everything that belongs to one page.
#[derive(Default)]
pub struct Sounds {
    all: HashMap<u32, Arc<Ctx>>,
    waves: HashMap<u32, Wave>,
    /// Functions to call when a message with this number arrives.
    pub calls: HashMap<u32, Value>,
    decoded: HashMap<u32, Arc<Mutex<Option<Wave>>>>,
    /// Numbers of finished work of `done`.
    room: Option<Arc<Room>>,
}
impl Drop for Sounds {
    fn drop(&mut self) {
        for c in self.all.values() {
            c.running.store(false, Relaxed);
            let s: Arc<dyn Sound> = c.clone();
            audio::remove(&s);
        }
    }
}
impl Sounds {
    pub fn knows(&self, id: u32) -> bool {
        self.calls.contains_key(&id)
    }
}
pub fn message(vm: &mut Vm, id: u32) {
    let Some(f) = pg().sounds.calls.get(&id).copied() else { return };
    run_cb(vm, f, Value::UNDEF, &[]);
}
static SERIAL: AtomicU64 = AtomicU64::new(1);
fn floats(v: Value) -> Vec<f32> {
    let b = js::builtins::typed::bytes_of(v).unwrap_or_default();
    b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}
fn array(vm: &mut Vm, v: &[f32]) -> Value {
    let b = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    Value::obj(js::builtins::typed::new_typed(vm, js::object::Ty::F32, b))
}
fn resample(w: Wave, rate: u32) -> Wave {
    if w.0 == rate {
        return w;
    }
    let n = w.1[0].len();
    let want = (n as f64 * rate as f64 / w.0 as f64).ceil() as usize;
    let mut o = vec![];
    for c in w.1.chunks(2) {
        let mut r = Resampler::to(w.0 as f64, rate as f64);
        let mut t = Vec::with_capacity(want * 2 + 64);
        let (a, b) = (&c[0], c.last().unwrap());
        // Silence at the end pushes the last samples out.
        r.run((0..n + 16).map(|i| [a.get(i).copied().unwrap_or(0.0), b.get(i).copied().unwrap_or(0.0)]), &mut t);
        for k in 0..c.len() {
            let mut v: Vec<f32> = t.iter().skip(k).step_by(2).copied().collect();
            v.resize(want, 0.0);
            o.push(v);
        }
    }
    Arc::new((rate, o))
}
fn new_node(kind: Kind, defaults: &[f64]) -> Node {
    Node {
        kind,
        params: defaults.iter().map(|v| Param { value: *v, ..Default::default() }).collect(),
        inputs: vec![],
        out: Box::new([[0.0; N]; 2]),
        seen: 0,
        loud: false,
        held: true,
    }
}
/// The one function behind `js/audio.js`: what to do, then its arguments.
pub fn call(vm: &mut Vm, _: Value, x: &[Value]) -> Res {
    let op = sarg(vm, x, 0)?;
    let mut n = [0f64; 8];
    for (o, v) in n.iter_mut().zip(x.iter().skip(1)) {
        if v.is_num() {
            *o = v.as_num();
        } else if v.is_bool() {
            *o = v.truthy() as i32 as f64;
        }
    }
    let p = pg();
    let u = Ok(Value::UNDEF);
    let id = n[0] as u32;
    let clip = |x: &[Value]| -> Vec<Vec<f32>> { x.iter().map(|v| floats(*v)).collect() };
    match &op[..] {
        // rate, callback, offline
        "new" => {
            let id = next_id();
            let rs = (n[0] != audio::RATE as f64 && n[2] == 0.0).then(|| Resampler::new(n[0]));
            let g = Graph {
                nodes: vec![Some(new_node(Kind::Out, &[]))],
                rate: n[0],
                block: 0,
                ear: [0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0],
                ended: vec![],
                comp: 0.0,
            };
            let c = Arc::new(Ctx {
                g: Mutex::new(g),
                tx: Mutex::new(p.net.port()),
                id,
                rest: Mutex::new((VecDeque::new(), rs)),
                running: AtomicBool::new(false),
            });
            p.sounds.room.get_or_insert_with(|| p.room.clone());
            p.sounds.all.insert(id, c);
            p.sounds.calls.insert(id, arg(x, 2));
            return Ok(Value::int(id as i32));
        }
        "allowed" => return Ok(Value::bool(p.env.headless || p.gesture)),
        // rate, channels...
        "wave" => {
            let k = SERIAL.fetch_add(1, Relaxed) as u32;
            p.sounds.waves.insert(k, Arc::new((n[0] as u32, clip(&x[2..]))));
            return Ok(Value::int(k as i32));
        }
        "unwave" => {
            p.sounds.waves.remove(&id);
            return u;
        }
        // rate, bytes, callback
        "decode" => {
            let id = next_id();
            let b = js::builtins::typed::bytes_of(arg(x, 2)).unwrap_or_default();
            let slot = Arc::new(Mutex::new(None));
            let (to, tx, rate) = (slot.clone(), p.net.port(), n[0] as u32);
            p.sounds.decoded.insert(id, slot);
            p.sounds.calls.insert(id, arg(x, 3));
            let _ = std::thread::Builder::new().name("decode".into()).spawn(move || {
                let r = std::panic::catch_unwind(|| crate::media::decode_all(&b)).ok().flatten();
                *to.lock().unwrap() = r.map(|(k, v)| resample(Arc::new((k, v)), rate));
                let _ = tx.send(Msg { id, ev: Event::Tick });
            });
            return Ok(Value::int(id as i32));
        }
        "decoded" => {
            p.sounds.calls.remove(&id);
            let w = p.sounds.decoded.remove(&id).and_then(|s| s.lock().unwrap().take());
            let Some(w) = w else { return Ok(Value::NULL) };
            let mut v = js::gc::RVec::from(vec![]);
            for c in &w.1 {
                v.push(array(vm, c));
            }
            let v = v.iter().copied().collect();
            return Ok(Value::obj(vm.new_array(v)));
        }
        _ => {}
    }
    let Some(c) = p.sounds.all.get(&id).cloned() else { return u };
    let s: Arc<dyn Sound> = c.clone();
    let mut g = c.g.lock().unwrap();
    let i = n[1] as usize;
    match &op[..] {
        "run" => {
            c.running.store(n[1] != 0.0, Relaxed);
            drop(g);
            if n[1] != 0.0 {
                audio::add(p.sounds.room.as_ref().unwrap(), s);
            } else {
                audio::remove(&s);
            }
            return u;
        }
        "close" => {
            c.running.store(false, Relaxed);
            p.sounds.all.remove(&id);
            p.sounds.calls.remove(&id);
            drop(g);
            audio::remove(&s);
            return u;
        }
        "time" => return Ok(Value::num(g.time())),
        "ended" => {
            let v = std::mem::take(&mut g.ended).into_iter().map(|i| Value::int(i as i32)).collect();
            drop(g);
            return Ok(Value::obj(vm.new_array(v)));
        }
        // ctx, frames: computes everything at once
        "render" => {
            let k = n[1] as usize;
            let mut o = [Vec::with_capacity(k), Vec::with_capacity(k)];
            while o[0].len() < k {
                let b = g.step();
                let m = (k - o[0].len()).min(N);
                o[0].extend_from_slice(&b[0][..m]);
                o[1].extend_from_slice(&b[1][..m]);
            }
            drop(g);
            let a = array(vm, &o[0]);
            let b = array(vm, &o[1]);
            return Ok(Value::obj(vm.new_array(vec![a, b])));
        }
        // ctx, kind, value
        "node" => {
            let k = sarg(vm, x, 2)?;
            let v = n[2];
            let src = || Source { start: f64::INFINITY, stop: f64::INFINITY, done: false };
            let nyq = g.rate / 2.0;
            let (kind, d): (Kind, Vec<f64>) = match &k[..] {
                "gain" => (Kind::Gain, vec![1.0]),
                "osc" => (Kind::Osc(0, 0.0, Arc::new(vec![]), src()), vec![440.0, 0.0]),
                "clip" => (
                    Kind::Clip(
                        Box::new(Clip {
                            data: None,
                            pos: 0.0,
                            offset: 0.0,
                            left: f64::INFINITY,
                            looping: false,
                            from: 0.0,
                            to: 0.0,
                            begun: false,
                        }),
                        src(),
                    ),
                    vec![1.0, 0.0],
                ),
                "const" => (Kind::Const(src()), vec![1.0]),
                "biquad" => (Kind::Biquad(0, Default::default()), vec![350f64.min(nyq), 0.0, 1.0, 0.0]),
                "iir" => {
                    let to = |v: Value| floats(v).iter().map(|x| *x as f64).collect::<Vec<_>>();
                    let (mut b, mut a) = (to(arg(x, 3)), to(arg(x, 4)));
                    let a0 = a[0];
                    b.iter_mut().chain(&mut a).for_each(|v| *v /= a0);
                    (Kind::Iir(b, a, Default::default()), vec![])
                }
                "pan" => (Kind::Pan, vec![0.0]),
                "space" => (
                    Kind::Space(Box::new([1.0, 1.0, 10000.0, 1.0, 360.0, 360.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])),
                    vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                ),
                "delay" => (Kind::Delay(vec![[0.0; 2]; (v * g.rate) as usize + N + 2], 0), vec![0.0]),
                "comp" => (
                    Kind::Comp(0.0, vec![[0.0; 2]; (0.006 * g.rate) as usize].into()),
                    vec![-24.0, 30.0, 12.0, 0.003, 0.25],
                ),
                "analyser" => (Kind::Analyser(vec![0.0; 32768], 0), vec![]),
                "shape" => (Kind::Shape(vec![]), vec![]),
                "split" => (Kind::Split(vec![[[0.0; N]; 2]; v as usize]), vec![]),
                "merge" => (Kind::Merge, vec![]),
                "conv" => (Kind::Conv(None), vec![]),
                _ => {
                    let e = node(vm, arg(x, 3))?;
                    (Kind::Media(crate::player::tap(e)), vec![])
                }
            };
            let k = (1..g.nodes.len()).find(|i| g.nodes[*i].is_none()).unwrap_or(g.nodes.len());
            if k == g.nodes.len() {
                g.nodes.push(None);
            }
            g.nodes[k] = Some(new_node(kind, &d));
            return Ok(Value::int(k as i32));
        }
        "free" => {
            if let Some(Some(n)) = g.nodes.get_mut(i) {
                n.held = false;
            }
            return u;
        }
        // ctx, from, output, to, input or parameter, is a parameter
        "link" | "unlink" => {
            let (o, to, k, param) = (n[2] as usize, n[3] as usize, n[4] as usize, n[5] != 0.0);
            let on = op == "link";
            if let Some(Some(t)) = g.nodes.get_mut(to) {
                if param {
                    let q = &mut t.params[k].inputs;
                    q.retain(|e| *e != (i, o));
                    if on {
                        q.push((i, o));
                    }
                } else {
                    t.inputs.retain(|e| *e != (i, o, k));
                    if on {
                        t.inputs.push((i, o, k));
                    }
                }
            }
            return u;
        }
        "unlinkall" => {
            g.unlink(i);
            return u;
        }
        "ear" => {
            for (k, o) in g.ear.iter_mut().enumerate() {
                *o = arg(x, 2 + k).as_num();
            }
            return u;
        }
        "comp" => {
            let _ = i;
            return Ok(Value::num(g.comp));
        }
        _ => {}
    }
    let (now, rate) = (g.time(), g.rate);
    let Some(Some(q)) = g.nodes.get_mut(i) else { return u };
    match &op[..] {
        // ctx, node, param, kind, value, time, extra
        "param" => {
            let q = &mut q.params[n[2] as usize];
            let (v, t, e) = (n[4], n[5], n[6]);
            match n[3] as u8 {
                0 => return Ok(Value::num(q.at(now))),
                1 => {
                    if q.evs.is_empty() {
                        (q.value, q.since) = (v, now);
                    } else {
                        q.add(Ev::Set(now, v));
                    }
                }
                2 => q.add(Ev::Set(t, v)),
                k @ (3 | 4) => {
                    if q.evs.is_empty() {
                        // The ramp starts now.
                        q.since = q.since.max(now);
                    }
                    q.add(if k == 3 { Ev::Line(t, v) } else { Ev::Exp(t, v) });
                }
                5 => q.add(Ev::Target(t, v, e)),
                6 => q.add(Ev::Curve(t, e, floats(arg(x, 5)))),
                7 => q.evs.retain(|e| e.time() < t),
                _ => {
                    let v = q.at(t);
                    let ramp = q.evs.iter().find(|e| e.time() > t).cloned();
                    q.evs.retain(|e| e.time() <= t);
                    match ramp {
                        Some(Ev::Line(..)) => q.add(Ev::Line(t, v)),
                        Some(Ev::Exp(..)) => q.add(Ev::Exp(t, v)),
                        _ => q.add(Ev::Set(t, v)),
                    }
                }
            }
        }
        // ctx, node, time, offset, duration
        "start" => {
            let t = n[2].max(now);
            match &mut q.kind {
                Kind::Osc(.., s) | Kind::Const(s) => s.start = t,
                Kind::Clip(c, s) => {
                    s.start = t;
                    c.offset = n[3];
                    if n[4] >= 0.0 {
                        c.left = n[4];
                    }
                }
                _ => {}
            }
        }
        "stop" => {
            if let Kind::Osc(.., s) | Kind::Const(s) | Kind::Clip(_, s) = &mut q.kind {
                s.stop = n[2].max(now);
            }
        }
        // ctx, node, what, values
        "set" => match (&mut q.kind, n[2] as u8) {
            (Kind::Osc(t, ..), 0) => *t = n[3] as u8,
            (Kind::Osc(t, _, w, _), 1) => {
                *t = 4;
                *w = Arc::new(table(&floats(arg(x, 4)), &floats(arg(x, 5)), n[5] != 0.0));
            }
            (Kind::Clip(c, _), 0) => c.data = p.sounds.waves.get(&(n[3] as u32)).cloned(),
            (Kind::Clip(c, _), 1) => (c.looping, c.from, c.to) = (n[3] != 0.0, n[4], n[5]),
            (Kind::Biquad(t, _), _) => *t = n[3] as u8,
            (Kind::Space(k), j) => k[j as usize] = n[3],
            (Kind::Shape(c), _) => *c = floats(arg(x, 4)),
            (Kind::Conv(c), _) => {
                *c = p.sounds.waves.get(&(n[3] as u32)).filter(|w| !w.1.is_empty()).map(|w| {
                    let w = resample(w.clone(), rate as u32);
                    Box::new(Conv::new(&w, n[4] != 0.0))
                })
            }
            _ => {}
        },
        // ctx, node, size: the newest samples
        "samples" => {
            if let Kind::Analyser(b, at) = &q.kind {
                let k = n[2] as usize;
                let v: Vec<f32> = (0..k).map(|i| b[(*at + b.len() - k + i) % b.len()]).collect();
                drop(g);
                return Ok(array(vm, &v));
            }
        }
        // ctx, node, size, smoothing, last result: decibels
        "spectrum" => {
            if let Kind::Analyser(b, at) = &q.kind {
                let k = n[2] as usize;
                let mut a: Vec<(f32, f32)> = (0..k)
                    .map(|i| {
                        let w = 0.42 - 0.5 * (2.0 * PI * i as f64 / k as f64).cos()
                            + 0.08 * (4.0 * PI * i as f64 / k as f64).cos();
                        (b[(*at + b.len() - k + i) % b.len()] * w as f32, 0.0)
                    })
                    .collect();
                drop(g);
                fft(&mut a, false);
                let old = floats(arg(x, 5));
                let s = n[3] as f32;
                let v: Vec<f32> = (0..k / 2)
                    .map(|i| {
                        let m = a[i].0.hypot(a[i].1) / k as f32;
                        old.get(i).unwrap_or(&0.0) * s + m * (1.0 - s)
                    })
                    .collect();
                return Ok(array(vm, &v));
            }
        }
        // ctx, node, frequencies: pairs of size and phase
        "response" => {
            let f = floats(arg(x, 3));
            let k = match &q.kind {
                Kind::Biquad(t, _) => {
                    let v = |i: usize| q.params[i].at(now);
                    let k = biquad(*t, v(0) * 2f64.powf(v(1) / 1200.0), v(2), v(3), rate);
                    (vec![k[0], k[1], k[2]], vec![1.0, k[3], k[4]])
                }
                Kind::Iir(b, a, _) => (b.clone(), a.clone()),
                _ => return u,
            };
            drop(g);
            let mut o = vec![];
            for f in f {
                let w = 2.0 * PI * f as f64 / rate;
                let sum = |c: &[f64]| {
                    c.iter()
                        .enumerate()
                        .fold((0.0, 0.0), |s, (i, c)| (s.0 + c * (w * i as f64).cos(), s.1 - c * (w * i as f64).sin()))
                };
                let (a, b) = (sum(&k.0), sum(&k.1));
                let d = b.0 * b.0 + b.1 * b.1;
                let r = ((a.0 * b.0 + a.1 * b.1) / d, (a.1 * b.0 - a.0 * b.1) / d);
                o.push(r.0.hypot(r.1) as f32);
                o.push(r.1.atan2(r.0) as f32);
            }
            return Ok(array(vm, &o));
        }
        _ => {}
    }
    u
}
/// One period of a wave made of harmonics.
fn table(re: &[f32], im: &[f32], normal: bool) -> Vec<f32> {
    let n = 4096;
    let mut a = vec![(0f32, 0f32); n];
    for k in 1..re.len().min(im.len()).min(n / 2) {
        // Real part of the sum of (re - i im) e^(ikx).
        a[k] = (re[k], -im[k]);
    }
    fft(&mut a, true);
    let mut v: Vec<f32> = a.iter().map(|x| x.0).collect();
    let m = v.iter().fold(0f32, |m, x| m.max(x.abs()));
    if normal && m > 0.0 {
        v.iter_mut().for_each(|x| *x /= m);
    }
    v.push(v[0]);
    v
}
