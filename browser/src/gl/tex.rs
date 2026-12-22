//! Pixel storage of textures and buffers, and reading textures in shaders.
use super::code::Ctx;
use super::glsl::Dim;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

/// Four numbers that are worked on together.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct F4(#[cfg(target_arch = "x86_64")] __m128, #[cfg(not(target_arch = "x86_64"))] [f32; 4]);
#[cfg(target_arch = "x86_64")]
#[allow(unused_unsafe)]
impl F4 {
    #[inline(always)]
    pub fn new(v: [f32; 4]) -> F4 {
        F4(unsafe { _mm_loadu_ps(v.as_ptr()) })
    }
    #[inline(always)]
    pub fn all(v: f32) -> F4 {
        F4(unsafe { _mm_set1_ps(v) })
    }
    #[inline(always)]
    pub fn get(self) -> [f32; 4] {
        let mut o = [0.0; 4];
        unsafe { _mm_storeu_ps(o.as_mut_ptr(), self.0) };
        o
    }
    /// The bytes of a pixel as numbers up to 255.
    #[inline(always)]
    pub fn bytes(v: u32) -> F4 {
        unsafe {
            let z = _mm_setzero_si128();
            let v = _mm_unpacklo_epi8(_mm_cvtsi32_si128(v as i32), z);
            F4(_mm_cvtepi32_ps(_mm_unpacklo_epi16(v, z)))
        }
    }
    /// The nearest bytes of numbers up to 255.
    #[inline(always)]
    pub fn pack(self) -> u32 {
        unsafe {
            // NaN becomes 0.
            let v = _mm_min_ps(_mm_max_ps(self.0, _mm_setzero_ps()), _mm_set1_ps(255.0));
            let v = _mm_cvtps_epi32(v);
            let v = _mm_packs_epi32(v, v);
            _mm_cvtsi128_si32(_mm_packus_epi16(v, v)) as u32
        }
    }
    #[inline(always)]
    pub fn turn(v: [F4; 4]) -> [F4; 4] {
        unsafe {
            let (a, b, c, d) = (v[0].0, v[1].0, v[2].0, v[3].0);
            let (p, q) = (_mm_unpacklo_ps(a, b), _mm_unpacklo_ps(c, d));
            let (r, s) = (_mm_unpackhi_ps(a, b), _mm_unpackhi_ps(c, d));
            [F4(_mm_movelh_ps(p, q)), F4(_mm_movehl_ps(q, p)), F4(_mm_movelh_ps(r, s)), F4(_mm_movehl_ps(s, r))]
        }
    }
    #[inline(always)]
    pub fn min(self, o: F4) -> F4 {
        F4(unsafe { _mm_min_ps(self.0, o.0) })
    }
    #[inline(always)]
    pub fn max(self, o: F4) -> F4 {
        F4(unsafe { _mm_max_ps(self.0, o.0) })
    }
    #[inline(always)]
    pub fn alpha(self) -> F4 {
        F4(unsafe { _mm_shuffle_ps::<0xff>(self.0, self.0) })
    }
}
#[cfg(not(target_arch = "x86_64"))]
impl F4 {
    pub fn new(v: [f32; 4]) -> F4 {
        F4(v)
    }
    pub fn all(v: f32) -> F4 {
        F4([v; 4])
    }
    pub fn get(self) -> [f32; 4] {
        self.0
    }
    pub fn bytes(v: u32) -> F4 {
        F4(v.to_le_bytes().map(|b| b as f32))
    }
    pub fn pack(self) -> u32 {
        u32::from_le_bytes(self.0.map(|v| v.round_ties_even() as u8))
    }
    pub fn turn(v: [F4; 4]) -> [F4; 4] {
        std::array::from_fn(|i| F4(std::array::from_fn(|j| v[j].0[i])))
    }
    pub fn min(self, o: F4) -> F4 {
        F4(std::array::from_fn(|i| self.0[i].min(o.0[i])))
    }
    pub fn max(self, o: F4) -> F4 {
        F4(std::array::from_fn(|i| self.0[i].max(o.0[i])))
    }
    pub fn alpha(self) -> F4 {
        F4([self.0[3]; 4])
    }
}
macro_rules! op {
    ($t:ident, $f:ident, $i:ident, $o:tt) => {
        impl std::ops::$t for F4 {
            type Output = F4;
            #[inline(always)]
            fn $f(self, o: F4) -> F4 {
                #[cfg(target_arch = "x86_64")]
                return F4(unsafe { $i(self.0, o.0) });
                #[cfg(not(target_arch = "x86_64"))]
                return F4(std::array::from_fn(|i| self.0[i] $o o.0[i]));
            }
        }
    };
}
op!(Add, add, _mm_add_ps, +);
op!(Sub, sub, _mm_sub_ps, -);
op!(Mul, mul, _mm_mul_ps, *);

// ---- storage ----
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Store {
    /// Red in the lowest byte.
    U8,
    F32,
    I32,
    Depth,
}
pub enum Data {
    U8(Vec<u32>),
    F32(Vec<[f32; 4]>),
    I32(Vec<[u32; 4]>),
    Depth(Vec<f32>),
}
impl Data {
    pub fn new(s: Store, n: usize) -> Data {
        match s {
            Store::U8 => Data::U8(vec![0; n]),
            Store::F32 => Data::F32(vec![[0.0; 4]; n]),
            Store::I32 => Data::I32(vec![[0; 4]; n]),
            Store::Depth => Data::Depth(vec![0.0; n]),
        }
    }
    pub fn ptr(&self) -> *const u8 {
        match self {
            Data::U8(v) => v.as_ptr() as _,
            Data::F32(v) => v.as_ptr() as _,
            Data::I32(v) => v.as_ptr() as _,
            Data::Depth(v) => v.as_ptr() as _,
        }
    }
    /// A pixel as numbers.
    pub fn get(&self, i: usize) -> [f32; 4] {
        match self {
            Data::U8(v) => v[i].to_le_bytes().map(|b| b as f32 / 255.0),
            Data::F32(v) => v[i],
            Data::I32(v) => v[i].map(|v| v as i32 as f32),
            Data::Depth(v) => [v[i], 0.0, 0.0, 1.0],
        }
    }
    pub fn set(&mut self, i: usize, c: [f32; 4]) {
        match self {
            Data::U8(v) => v[i] = (F4::new(c) * F4::all(255.0)).pack(),
            Data::F32(v) => v[i] = c,
            Data::I32(v) => v[i] = c.map(|v| v as i32 as u32),
            Data::Depth(v) => v[i] = c[0].clamp(0.0, 1.0),
        }
    }
}
/// What an internal format stores: channels (as bits, red lowest), whether
/// colours are sRGB, and whether it also has a stencil.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Format {
    pub id: u32,
    pub store: Store,
    pub mask: u8,
    pub srgb: bool,
    pub stencil: bool,
    pub signed: bool,
}
pub fn format(id: u32, ty: u32) -> Option<Format> {
    use Store::*;
    let float = matches!(ty, 0x1406 | 0x140B | 0x8D61);
    let (store, mask) = match id {
        // Unsized: ALPHA, RGB, RGBA, LUMINANCE, LUMINANCE_ALPHA, RED, RG.
        0x1906..=0x190A | 0x1903 | 0x8227 => {
            let m = [0b1000, 0b111, 0b1111, 0b111, 0b1111].get((id as usize).wrapping_sub(0x1906)).copied();
            (if float { F32 } else { U8 }, m.unwrap_or(if id == 0x1903 { 1 } else { 3 }))
        }
        0x8229 => (U8, 1),
        0x822B => (U8, 3),
        0x8051 | 0x8C41 | 0x8D62 => (U8, 7),
        0x8058 | 0x8C43 | 0x8056 | 0x8057 | 0x8C42 | 0x8C40 => (U8, 15),
        // Signed bytes, half and whole floats.
        0x8F94 | 0x822D | 0x822E => (F32, 1),
        0x8F95 | 0x822F | 0x8230 => (F32, 3),
        0x8F96 | 0x881B | 0x8815 | 0x8C3A | 0x8C3D => (F32, 7),
        0x8F97 | 0x881A | 0x8814 | 0x8059 => (F32, 15),
        0x8231..=0x8236 => (I32, 1),
        0x8237..=0x823C => (I32, 3),
        0x8D71 | 0x8D77 | 0x8D7D | 0x8D83 | 0x8D89 | 0x8D8F => (I32, 7),
        0x8D70 | 0x8D76 | 0x8D7C | 0x8D82 | 0x8D88 | 0x8D8E | 0x906F => (I32, 15),
        0x1902 | 0x81A5 | 0x81A6 | 0x8CAC | 0x84F9 | 0x88F0 | 0x8CAD => (Depth, 1),
        0x8D48 => (Depth, 0),
        _ => return None,
    };
    let signed = matches!(id, 0x8231 | 0x8233 | 0x8235 | 0x8237 | 0x8239 | 0x823B | 0x8D82..=0x8D8F);
    Some(Format {
        id,
        store,
        mask,
        srgb: matches!(id, 0x8C40..=0x8C43),
        stencil: matches!(id, 0x84F9 | 0x88F0 | 0x8CAD | 0x8D48),
        signed,
    })
}
/// One size of a texture, or a render buffer. Layers and cube faces follow
/// one another.
pub struct Level {
    pub w: usize,
    pub h: usize,
    pub d: usize,
    pub f: Format,
    pub data: Data,
    pub stencil: Vec<u8>,
}
impl Level {
    pub fn new(w: usize, h: usize, d: usize, f: Format) -> Level {
        let n = w * h * d;
        Level { w, h, d, f, data: Data::new(f.store, n), stencil: vec![0; if f.stencil { n } else { 0 }] }
    }
}
/// The bytes of a pixel in memory of the page.
pub fn pixel_size(fmt: u32, ty: u32) -> Option<usize> {
    let n = match fmt {
        0x1906 | 0x1909 | 0x1903 | 0x8D94 | 0x1902 => 1,
        0x190A | 0x8227 | 0x8228 => 2,
        0x1907 | 0x8D98 => 3,
        0x1908 | 0x8D99 => 4,
        0x84F9 => 1,
        _ => return None,
    };
    Some(match ty {
        0x1400 | 0x1401 => n,
        0x1402 | 0x1403 | 0x140B | 0x8D61 => n * 2,
        0x1404..=0x1406 => n * 4,
        // Packed kinds hold a whole pixel.
        0x8033 | 0x8034 | 0x8363 => 2,
        0x8368 | 0x8C3B | 0x8C3E | 0x84FA => 4,
        0x8DAD => 8,
        _ => return None,
    })
}
pub fn half(h: u16) -> f32 {
    let (s, e, m) = ((h as u32 & 0x8000) << 16, h as u32 >> 10 & 31, h as u32 & 1023);
    match e {
        0 => (m as f32 * 5.960_464_5e-8) * if s != 0 { -1.0 } else { 1.0 },
        31 => f32::from_bits(s | 0x7f80_0000 | m << 13),
        _ => f32::from_bits(s | (e + 112) << 23 | m << 13),
    }
}
pub fn to_half(f: f32) -> u16 {
    let b = f.to_bits();
    let (s, a) = ((b >> 16 & 0x8000) as u16, b & 0x7fff_ffff);
    s | if a >= 0x7f80_0000 {
        if a > 0x7f80_0000 {
            0x7e00
        } else {
            0x7c00
        }
    } else if a >= 0x477f_f000 {
        0x7c00
    } else if a < 0x3880_0000 {
        (f.abs() * 16_777_216.0).round_ties_even() as u16
    } else {
        let r = a - 0x3800_0000;
        ((r + 0xfff + (r >> 13 & 1)) >> 13) as u16
    }
}
/// A pixel of the page as four numbers; integers stay bits.
fn decode(fmt: u32, ty: u32, b: &[u8]) -> ([f32; 4], [u32; 4], u8) {
    let u2 = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u4 = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let mut f = [0.0, 0.0, 0.0, 1.0];
    let mut n = [0, 0, 0, 1];
    let bits = |v: u32, at: u32, len: u32| ((v >> at) & ((1 << len) - 1)) as f32 / ((1 << len) - 1) as f32;
    let small = |v: u32, m: u32| {
        // A float of 5 exponent bits without sign.
        let (e, x) = (v >> m, v & ((1 << m) - 1));
        half((e << 10 | x << (10 - m)) as u16)
    };
    match ty {
        0x8033 => {
            let v = u2(0) as u32;
            return ([bits(v, 12, 4), bits(v, 8, 4), bits(v, 4, 4), bits(v, 0, 4)], n, 0);
        }
        0x8034 => {
            let v = u2(0) as u32;
            return ([bits(v, 11, 5), bits(v, 6, 5), bits(v, 1, 5), bits(v, 0, 1)], n, 0);
        }
        0x8363 => {
            let v = u2(0) as u32;
            return ([bits(v, 11, 5), bits(v, 5, 6), bits(v, 0, 5), 1.0], n, 0);
        }
        0x8368 => {
            let v = u4(0);
            let i = [v & 1023, v >> 10 & 1023, v >> 20 & 1023, v >> 30];
            return ([bits(v, 0, 10), bits(v, 10, 10), bits(v, 20, 10), bits(v, 30, 2)], i, 0);
        }
        0x8C3B => {
            let v = u4(0);
            return ([small(v & 2047, 6), small(v >> 11 & 2047, 6), small(v >> 22, 5), 1.0], n, 0);
        }
        0x8C3E => {
            let v = u4(0);
            let k = 2f32.powi((v >> 27) as i32 - 24);
            return ([(v & 511) as f32 * k, (v >> 9 & 511) as f32 * k, (v >> 18 & 511) as f32 * k, 1.0], n, 0);
        }
        0x84FA => return ([(u4(0) >> 8) as f32 / 16_777_215.0, 0.0, 0.0, 1.0], n, b[0]),
        0x8DAD => return ([f32::from_bits(u4(0)), 0.0, 0.0, 1.0], n, b[4]),
        _ => {}
    }
    let count = match fmt {
        0x1906 | 0x1909 | 0x1903 | 0x8D94 | 0x1902 => 1,
        0x190A | 0x8227 | 0x8228 => 2,
        0x1907 | 0x8D98 => 3,
        _ => 4,
    };
    let depth = fmt == 0x1902;
    for i in 0..count {
        (f[i], n[i]) = match ty {
            0x1400 => ((b[i] as i8 as f32 / 127.0).max(-1.0), b[i] as i8 as u32),
            0x1401 => (b[i] as f32 / 255.0, b[i] as u32),
            0x1402 => ((u2(i * 2) as i16 as f32 / 32767.0).max(-1.0), u2(i * 2) as i16 as u32),
            0x1403 => (u2(i * 2) as f32 / 65535.0, u2(i * 2) as u32),
            0x1404 => (u4(i * 4) as i32 as f32, u4(i * 4)),
            0x1405 => (if depth { (u4(i * 4) as f64 / 4_294_967_295.0) as f32 } else { u4(i * 4) as f32 }, u4(i * 4)),
            0x1406 => (f32::from_bits(u4(i * 4)), 0),
            _ => (half(u2(i * 2)), 0),
        };
    }
    match fmt {
        0x1906 => f = [0.0, 0.0, 0.0, f[0]],
        0x1909 => f = [f[0], f[0], f[0], 1.0],
        0x190A => f = [f[0], f[0], f[0], f[1]],
        _ => {}
    }
    (f, n, 0)
}
/// How the page's memory is laid out.
#[derive(Clone, Copy)]
pub struct Unpack {
    pub flip: bool,
    pub premul: bool,
    pub align: usize,
    pub row: usize,
    pub height: usize,
    pub skip: (usize, usize, usize),
}
impl Unpack {
    /// Bytes from one row to the next.
    pub fn stride(&self, w: usize, px: usize) -> usize {
        ((if self.row > 0 { self.row } else { w }) * px).next_multiple_of(self.align)
    }
    pub fn rows(&self, h: usize) -> usize {
        if self.height > 0 {
            self.height
        } else {
            h
        }
    }
    /// The bytes needed for a picture.
    pub fn need(&self, s: (usize, usize, usize), px: usize) -> usize {
        if s.0 * s.1 * s.2 == 0 {
            return 0;
        }
        let st = self.stride(s.0, px);
        let (x, y, z) = self.skip;
        ((z + s.2 - 1) * self.rows(s.1) + y + s.1 - 1) * st + (x + s.0) * px
    }
}
pub type Box3 = ((usize, usize, usize), (usize, usize, usize));
/// Copies pixels of the page into part of a level.
pub fn upload(l: &mut Level, at: Box3, fmt: u32, ty: u32, b: &[u8], u: &Unpack) {
    let Some(px) = pixel_size(fmt, ty) else { return };
    let ((x0, y0, z0), (w, h, d)) = at;
    let (st, rows) = (u.stride(w, px), u.rows(h));
    let keep = l.f.mask;
    for z in 0..d {
        for y in 0..h {
            let sy = if u.flip { h - 1 - y } else { y };
            let s = ((z + u.skip.2) * rows + sy + u.skip.1) * st + u.skip.0 * px;
            let s = &b[s..s + w * px];
            let o = ((z0 + z) * l.h + y0 + y) * l.w + x0;
            if let (Data::U8(v), 0x1401, false) = (&mut l.data, ty, u.premul) {
                let v = &mut v[o..o + w];
                match (fmt, keep) {
                    (0x1908, 15) => {
                        for (d, s) in v.iter_mut().zip(s.chunks_exact(4)) {
                            *d = u32::from_le_bytes(s.try_into().unwrap());
                        }
                        continue;
                    }
                    (0x1907, _) => {
                        for (d, s) in v.iter_mut().zip(s.chunks_exact(3)) {
                            *d = u32::from_le_bytes([s[0], s[1], s[2], 255]);
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            for (i, s) in s.chunks_exact(px).enumerate() {
                let (mut c, n, st) = decode(fmt, ty, s);
                if u.premul {
                    (0..3).for_each(|k| c[k] *= c[3]);
                }
                for k in 0..4 {
                    // Channels that aren't stored read as 0 or 1.
                    if keep >> k & 1 == 0 && !matches!(l.f.id, 0x1906 | 0x1909) {
                        c[k] = (k == 3) as u8 as f32;
                    }
                }
                match &mut l.data {
                    Data::I32(v) => {
                        v[o + i] = std::array::from_fn(|k| if keep >> k & 1 == 1 { n[k] } else { (k == 3) as u32 })
                    }
                    d => d.set(o + i, c),
                }
                if !l.stencil.is_empty() {
                    l.stencil[o + i] = st;
                }
            }
        }
    }
}
/// Writes a pixel in the form `readPixels` asks for.
pub fn encode(c: [f32; 4], n: [u32; 4], fmt: u32, ty: u32, o: &mut Vec<u8>) {
    let k: &[usize] = match fmt {
        0x1906 => &[3],
        0x1903 | 0x8D94 | 0x1902 => &[0],
        0x8227 | 0x8228 => &[0, 1],
        0x1907 | 0x8D98 => &[0, 1, 2],
        _ => &[0, 1, 2, 3],
    };
    let q = |v: f32, m: f32| (v.clamp(0.0, 1.0) * m).round_ties_even() as u32;
    match ty {
        0x8033 => {
            let v = q(c[0], 15.0) << 12 | q(c[1], 15.0) << 8 | q(c[2], 15.0) << 4 | q(c[3], 15.0);
            o.extend((v as u16).to_le_bytes());
        }
        0x8034 => {
            let v = q(c[0], 31.0) << 11 | q(c[1], 31.0) << 6 | q(c[2], 31.0) << 1 | q(c[3], 1.0);
            o.extend((v as u16).to_le_bytes());
        }
        0x8363 => o.extend(((q(c[0], 31.0) << 11 | q(c[1], 63.0) << 5 | q(c[2], 31.0)) as u16).to_le_bytes()),
        0x8368 => {
            let v = q(c[0], 1023.0) | q(c[1], 1023.0) << 10 | q(c[2], 1023.0) << 20 | q(c[3], 3.0) << 30;
            o.extend(v.to_le_bytes());
        }
        _ => {
            for k in k {
                match ty {
                    0x1401 if fmt >= 0x8D94 => o.push(n[*k] as u8),
                    0x1401 => o.push(q(c[*k], 255.0) as u8),
                    0x1400 if fmt < 0x8D94 => o.push((c[*k].clamp(-1.0, 1.0) * 127.0).round() as i8 as u8),
                    0x1400 => o.push(n[*k] as u8),
                    0x1402 | 0x1403 => o.extend((n[*k] as u16).to_le_bytes()),
                    0x1404 | 0x1405 => o.extend(n[*k].to_le_bytes()),
                    0x1406 => o.extend(c[*k].to_le_bytes()),
                    _ => o.extend(to_half(c[*k]).to_le_bytes()),
                }
            }
        }
    }
}
pub fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
pub fn srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}
/// The next smaller size.
pub fn shrink(a: &Level, flat: bool) -> Level {
    let (w, h) = ((a.w / 2).max(1), (a.h / 2).max(1));
    let d = if flat { a.d } else { (a.d / 2).max(1) };
    let mut o = Level::new(w, h, d, a.f);
    let zs = if flat || a.d == 1 { 1 } else { 2 };
    for z in 0..d {
        for y in 0..h {
            for x in 0..w {
                let mut s = F4::all(0.0);
                let mut n = 0.0;
                for k in 0..zs {
                    let z = if flat { z } else { (z * 2 + k).min(a.d - 1) };
                    for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (x, y) = ((x * 2 + i).min(a.w - 1), (y * 2 + j).min(a.h - 1));
                        let i = (z * a.h + y) * a.w + x;
                        s = s + match &a.data {
                            Data::U8(v) if !a.f.srgb => F4::bytes(v[i]),
                            d => {
                                let mut c = d.get(i);
                                if a.f.srgb {
                                    (0..3).for_each(|k| c[k] = linear(c[k]));
                                }
                                F4::new(c)
                            }
                        };
                        n += 1.0;
                    }
                }
                let s = s * F4::all(1.0 / n);
                let i = (z * h + y) * w + x;
                match &mut o.data {
                    Data::U8(v) if !a.f.srgb => v[i] = s.pack(),
                    d => {
                        let mut c = s.get();
                        if a.f.srgb {
                            (0..3).for_each(|k| c[k] = srgb(c[k]));
                        }
                        d.set(i, c);
                    }
                }
            }
        }
    }
    o
}

// ---- reading in shaders ----
#[derive(Clone, Copy, PartialEq)]
pub enum Wrap {
    Repeat,
    Clamp,
    Mirror,
}
#[derive(Clone, Copy)]
pub struct Mip {
    pub at: *const u8,
    pub w: i32,
    pub h: i32,
    pub d: i32,
}
/// A texture with all its settings, ready for reading.
pub struct View {
    pub mips: Vec<Mip>,
    pub dim: Dim,
    pub store: Store,
    pub srgb: bool,
    /// Linear between pixels: when larger, when smaller; and between sizes:
    /// 0 none, 1 nearest, 2 linear.
    pub mag: bool,
    pub min: bool,
    pub mip: u8,
    pub wrap: [Wrap; 3],
    pub lod: (f32, f32),
    /// The comparison of a shadow sampler.
    pub cmp: Option<u32>,
}
unsafe impl Sync for View {}
fn curve() -> &'static [f32; 256] {
    static T: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| linear(i as f32 / 255.0) * 255.0))
}
#[inline(always)]
fn wrap(w: Wrap, i: i32, n: i32) -> i32 {
    if (i as u32) < n as u32 {
        return i;
    }
    match w {
        Wrap::Clamp => i.clamp(0, n - 1),
        Wrap::Repeat => i.rem_euclid(n),
        Wrap::Mirror => {
            let k = i.rem_euclid(2 * n);
            if k < n {
                k
            } else {
                2 * n - 1 - k
            }
        }
    }
}
/// Whether `a` (the reference) passes against `b`.
#[inline(always)]
pub fn compare(f: u32, a: f32, b: f32) -> bool {
    match f & 7 {
        0 => false,
        1 => a < b,
        2 => a == b,
        3 => a <= b,
        4 => a > b,
        5 => a != b,
        6 => a >= b,
        _ => true,
    }
}
impl View {
    /// Colours in U8 pictures are up to 255.
    #[inline(always)]
    unsafe fn texel(&self, m: &Mip, x: i32, y: i32, z: i32) -> F4 {
        let i = ((z * m.h + y) * m.w + x) as usize;
        match self.store {
            Store::U8 => {
                let v = *(m.at as *const u32).add(i);
                if self.srgb {
                    let [r, g, b, a] = v.to_le_bytes();
                    let c = curve();
                    return F4::new([c[r as usize], c[g as usize], c[b as usize], a as f32]);
                }
                F4::bytes(v)
            }
            Store::F32 | Store::I32 => F4::new(*(m.at as *const [f32; 4]).add(i)),
            Store::Depth => F4::new([*(m.at as *const f32).add(i), 0.0, 0.0, 1.0]),
        }
    }
    unsafe fn at(&self, m: &Mip, smooth: bool, c: [f32; 3], z: i32, off: [i32; 3], r: f32) -> F4 {
        let [mut wx, mut wy, wz] = self.wrap;
        if self.dim == Dim::Cube {
            (wx, wy) = (Wrap::Clamp, Wrap::Clamp);
        }
        let (u, v) = (c[0] * m.w as f32, c[1] * m.h as f32);
        let deep = self.dim == Dim::D3;
        let get = |mut x: i32, mut y: i32, mut z: i32| {
            if self.dim == Dim::Cube && (x < 0 || y < 0 || x >= m.w || y >= m.h) {
                // Filters look over the edges of a cube's faces.
                let n = m.w as f32;
                let (s, t) = ((x as f32 * 2.0 + 1.0) / n - 1.0, (y as f32 * 2.0 + 1.0) / n - 1.0);
                let (f, a, b) = cube(corner(z, s, t), None);
                (x, y, z) = ((a * n) as i32, (b * n) as i32, f);
            }
            let t = self.texel(m, wrap(wx, x, m.w), wrap(wy, y, m.h), z);
            match self.cmp {
                Some(f) => {
                    let d = t.get()[0];
                    F4::all(compare(f, r, d) as u8 as f32)
                }
                None => t,
            }
        };
        if !smooth {
            let z = if deep { wrap(wz, (c[2] * m.d as f32).floor() as i32 + off[2], m.d) } else { z };
            return get(u.floor() as i32 + off[0], v.floor() as i32 + off[1], z);
        }
        let (u, v) = (u - 0.5, v - 0.5);
        let (fu, fv) = (u.floor(), v.floor());
        let (x, y) = (fu as i32 + off[0], fv as i32 + off[1]);
        let (a, b) = (u - fu, v - fv);
        let flat = |z: i32| {
            get(x, y, z) * F4::all((1.0 - a) * (1.0 - b))
                + get(x.wrapping_add(1), y, z) * F4::all(a * (1.0 - b))
                + get(x, y.wrapping_add(1), z) * F4::all((1.0 - a) * b)
                + get(x.wrapping_add(1), y.wrapping_add(1), z) * F4::all(a * b)
        };
        if !deep {
            return flat(z);
        }
        let w = c[2] * m.d as f32 - 0.5;
        let k = w.floor();
        let t = w - k;
        let k = k as i32 + off[2];
        flat(wrap(wz, k, m.d)) * F4::all(1.0 - t) + flat(wrap(wz, k.wrapping_add(1), m.d)) * F4::all(t)
    }
}
/// The face of a cube a direction hits, and where. `face` keeps to one face.
#[inline(always)]
fn cube(d: [f32; 3], face: Option<i32>) -> (i32, f32, f32) {
    let a = d.map(f32::abs);
    let f = face.unwrap_or_else(|| {
        let k = if a[0] >= a[1] && a[0] >= a[2] {
            0
        } else if a[1] >= a[2] {
            1
        } else {
            2
        };
        k as i32 * 2 + (d[k] < 0.0) as i32
    });
    let (s, t) = match f {
        0 => (-d[2], -d[1]),
        1 => (d[2], -d[1]),
        2 => (d[0], d[2]),
        3 => (d[0], -d[2]),
        4 => (d[0], -d[1]),
        _ => (-d[0], -d[1]),
    };
    let m = 0.5 / a[f as usize / 2].max(1e-30);
    (f, s * m + 0.5, t * m + 0.5)
}
/// The direction of a point on a face, from -1 to 1.
fn corner(f: i32, s: f32, t: f32) -> [f32; 3] {
    match f {
        0 => [1.0, -t, -s],
        1 => [-1.0, -t, s],
        2 => [s, 1.0, t],
        3 => [s, -1.0, -t],
        4 => [s, -t, 1.0],
        _ => [-s, -t, -1.0],
    }
}
/// Called by shaders. `mode`: 0 usual, 1 bias, 2 level, 3 derivatives,
/// 4 a single texel, 5 the size; 8 adds an offset.
pub unsafe extern "C" fn sample(ctx: *const Ctx, unit: u32, mode: u32, a: *const [f32; 4], o: *mut [f32; 4]) {
    let t = *(*ctx).tex.add(unit as usize & 31);
    let out = |v: [F4; 4]| {
        let v = F4::turn(v);
        for (i, v) in v.iter().enumerate() {
            *o.add(i) = v.get();
        }
    };
    let arg = |i: usize| *a.add(i);
    let ints = |i: usize| (*a.add(i)).map(|v| v.to_bits() as i32);
    if t.is_null() {
        let b = if mode == 5 { 0.0 } else { 1.0 };
        return out([F4::new([0.0, 0.0, 0.0, b]); 4]);
    }
    let t = &*t;
    let levels = t.mips.len() as i32;
    let scale = F4::all(if t.store == Store::U8 { 1.0 / 255.0 } else { 1.0 });
    if mode == 5 {
        let l = ints(4);
        for i in 0..4 {
            let m = &t.mips[l[i].clamp(0, levels - 1) as usize];
            for (k, v) in [m.w, m.h, m.d].into_iter().enumerate() {
                (*o.add(k))[i] = f32::from_bits(v as u32);
            }
        }
        return;
    }
    let layers = matches!(t.dim, Dim::D3 | Dim::Array);
    let off = if mode & 8 != 0 { [ints(11)[0], ints(12)[0], if layers { ints(13)[0] } else { 0 }] } else { [0; 3] };
    let mode = mode & 7;
    if mode == 4 {
        let (x, y, z, l) = (ints(0), ints(1), if layers { ints(2) } else { [0; 4] }, ints(4));
        return out(std::array::from_fn(|i| {
            let (x, y, z) = (x[i] + off[0], y[i] + off[1], z[i] + off[2]);
            let Some(m) = t.mips.get(l[i] as usize) else { return F4::all(0.0) };
            if x < 0 || y < 0 || z < 0 || x >= m.w || y >= m.h || z >= m.d {
                return F4::all(0.0);
            }
            t.texel(m, x, y, z) * scale
        }));
    }
    let (s, v) = (arg(0), arg(1));
    let q = if t.dim == Dim::D2 { [0.0; 4] } else { arg(2) };
    let r = if t.cmp.is_some() { arg(3).map(|v| v.clamp(0.0, 1.0)) } else { [0.0; 4] };
    let m0 = &t.mips[0];
    let size = [m0.w as f32, m0.h as f32, if t.dim == Dim::D3 { m0.d as f32 } else { 0.0 }];
    // How many pixels of the texture lie between two of the screen.
    let mut lod = [0.0f32; 4];
    if mode == 2 {
        lod = arg(4);
    } else if t.mip != 0 || t.mag != t.min {
        let rho = |dx: [f32; 3], dy: [f32; 3]| {
            let l = |d: [f32; 3]| (0..3).map(|k| (d[k] * size[k]) * (d[k] * size[k])).sum::<f32>();
            0.5 * l(dx).max(l(dy)).max(1e-30).log2()
        };
        if mode == 3 {
            for i in 0..4 {
                let d = |k: usize| [arg(k)[i], arg(k + 1)[i], if t.dim == Dim::D2 { 0.0 } else { arg(k + 2)[i] }];
                lod[i] = if t.dim == Dim::Cube {
                    let p = [s[i], v[i], q[i]];
                    let (f, a, b) = cube(p, None);
                    let g = |d: [f32; 3]| {
                        let (_, x, y) = cube([p[0] + d[0], p[1] + d[1], p[2] + d[2]], Some(f));
                        [x - a, y - b, 0.0]
                    };
                    rho(g(d(5)), g(d(8)))
                } else {
                    rho(d(5), d(8))
                };
            }
        } else {
            let p: [[f32; 3]; 3] = std::array::from_fn(|i| [s[i], v[i], q[i]]);
            let l = if t.dim == Dim::Cube {
                let (f, x, y) = cube(p[0], None);
                let g = |p| {
                    let (_, a, b) = cube(p, Some(f));
                    [a - x, b - y, 0.0]
                };
                rho(g(p[1]), g(p[2]))
            } else {
                let g = |b: [f32; 3]| std::array::from_fn(|k| b[k] - p[0][k]);
                rho(g(p[1]), g(p[2]))
            };
            lod = [l; 4];
            if mode == 1 {
                let b = arg(4);
                (0..4).for_each(|i| lod[i] += b[i]);
            }
        }
    }
    out(std::array::from_fn(|i| {
        let mut c = [s[i], v[i], q[i]];
        let mut z = 0;
        match t.dim {
            Dim::Cube => {
                let (f, x, y) = cube(c, None);
                (c, z) = ([x, y, 0.0], f);
            }
            Dim::Array => z = ((q[i] + 0.5).floor() as i32 + off[2]).clamp(0, m0.d - 1),
            _ => {}
        }
        let l = lod[i].clamp(t.lod.0, t.lod.1);
        // NaN counts as the largest size.
        let v = if !(l > 0.0) {
            t.at(m0, t.mag, c, z, off, r[i])
        } else if t.mip == 0 {
            t.at(m0, t.min, c, z, off, r[i])
        } else {
            let last = levels - 1;
            if t.mip == 1 {
                t.at(&t.mips[((l + 0.5).ceil() as i32 - 1).clamp(0, last) as usize], t.min, c, z, off, r[i])
            } else {
                let k = (l as i32).min(last);
                let a = t.at(&t.mips[k as usize], t.min, c, z, off, r[i]);
                let f = l - k as f32;
                if k == last || f < 0.004 {
                    a
                } else {
                    let b = t.at(&t.mips[k as usize + 1], t.min, c, z, off, r[i]);
                    a + (b - a) * F4::all(f)
                }
            }
        };
        if t.cmp.is_some() {
            return v;
        }
        v * scale
    }));
}
