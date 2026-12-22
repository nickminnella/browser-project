//! Raster and vector images. Raster files stay compressed until painted.
use crate::raster::*;
use std::cell::RefCell;
use std::rc::Rc;
pub enum Image {
    Raster { w: u32, h: u32, data: Rc<[u8]>, px: RefCell<Option<Rc<Bitmap>>> },
    Svg(Box<SvgDoc>),
}
pub struct SvgDoc {
    d: crate::dom::Dom,
    root: u32,
    w: f32,
    h: f32,
}
fn premul(v: &mut [u8]) -> Vec<u32> {
    v.chunks_exact(4)
        .map(|p| {
            let a = p[3] as u32;
            let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
            u32::from_le_bytes([m(p[0]), m(p[1]), m(p[2]), p[3]])
        })
        .collect()
}
pub fn decode_png(b: &[u8]) -> Option<Bitmap> {
    let mut d = png::Decoder::new(std::io::Cursor::new(b));
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let i = r.next_frame(&mut buf).ok()?;
    let mut v = match i.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        _ => buf.iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
    };
    Some(Bitmap { w: i.width, h: i.height, px: premul(&mut v) })
}
pub fn encode_png(w: u32, h: u32, rows: &mut dyn FnMut(u32, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = vec![];
    {
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(png::Compression::Fast);
        let mut wr = e.write_header().unwrap();
        let mut s = wr.stream_writer_with_size(16384).unwrap();
        let mut row = vec![];
        let mut y = 0;
        while y < h {
            row.clear();
            rows(y, &mut row);
            if row.is_empty() {
                break;
            }
            use std::io::Write;
            s.write_all(&row).unwrap();
            y += row.len() as u32 / (w * 4);
        }
        s.finish().unwrap();
    }
    out
}
/// Un-premultiplies pixels to RGBA bytes.
pub fn straight(px: &[u32], o: &mut Vec<u8>) {
    for p in px {
        let [r, g, b, a] = p.to_le_bytes();
        if a == 255 || a == 0 {
            o.extend([r, g, b, a]);
        } else {
            let u = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
            o.extend([u(r), u(g), u(b), a]);
        }
    }
}
fn decode(b: &[u8]) -> Option<Bitmap> {
    match b.get(..4)? {
        [0x89, b'P', b'N', b'G'] => decode_png(b),
        [0xff, 0xd8, ..] => {
            let o = zune_jpeg::zune_core::options::DecoderOptions::default()
                .jpeg_set_out_colorspace(zune_jpeg::zune_core::colorspace::ColorSpace::RGBA);
            let mut d = zune_jpeg::JpegDecoder::new_with_options(zune_jpeg::zune_core::bytestream::ZCursor::new(b), o);
            let mut v = d.decode().ok()?;
            let i = d.info()?;
            Some(Bitmap { w: i.width as u32, h: i.height as u32, px: premul(&mut v) })
        }
        b"RIFF" => {
            let mut d = image_webp::WebPDecoder::new(std::io::Cursor::new(b)).ok()?;
            let (w, h) = d.dimensions();
            let mut v = vec![0; d.output_buffer_size()?];
            d.read_image(&mut v).ok()?;
            if !d.has_alpha() {
                v = v.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
            }
            Some(Bitmap { w, h, px: premul(&mut v) })
        }
        b"GIF8" => {
            let mut o = gif::DecodeOptions::new();
            o.set_color_output(gif::ColorOutput::RGBA);
            let mut d = o.read_info(b).ok()?;
            let (w, h) = (d.width() as u32, d.height() as u32);
            let f = d.read_next_frame().ok()??;
            let mut px = vec![0u32; (w * h) as usize];
            let v = premul(&mut f.buffer.to_vec());
            for y in 0..f.height as usize {
                for x in 0..f.width as usize {
                    let (q, r) = (x + f.left as usize, y + f.top as usize);
                    if q < w as usize && r < h as usize {
                        px[r * w as usize + q] = v[y * f.width as usize + x];
                    }
                }
            }
            Some(Bitmap { w, h, px })
        }
        _ => None,
    }
}
/// Dimensions from the header alone.
fn probe(b: &[u8]) -> Option<(u32, u32)> {
    let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let l16 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    match b.get(..4)? {
        [0x89, b'P', b'N', b'G'] => Some((be(16)?, be(20)?)),
        b"GIF8" => Some((l16(6)?, l16(8)?)),
        [0xff, 0xd8, ..] => {
            let mut i = 2;
            while i + 9 < b.len() {
                if b[i] != 0xff {
                    i += 1;
                    continue;
                }
                let m = b[i + 1];
                if (0xc0..=0xcf).contains(&m) && !matches!(m, 0xc4 | 0xc8 | 0xcc) {
                    return Some(((b[i + 7] as u32) << 8 | b[i + 8] as u32, (b[i + 5] as u32) << 8 | b[i + 6] as u32));
                }
                if matches!(m, 0xff | 0x01 | 0xd0..=0xd9) {
                    i += 1 + (m != 0xff) as usize;
                    continue;
                }
                i += 2 + ((b[i + 2] as usize) << 8 | b[i + 3] as usize);
            }
            None
        }
        b"RIFF" => {
            let d = image_webp::WebPDecoder::new(std::io::Cursor::new(b)).ok()?;
            Some(d.dimensions())
        }
        _ => None,
    }
}
impl Image {
    pub fn load(b: &[u8]) -> Option<Image> {
        if let Some((w, h)) = probe(b) {
            if w == 0 || h == 0 || w as u64 * h as u64 > 1 << 28 {
                return None;
            }
            return Some(Image::Raster { w, h, data: b.into(), px: RefCell::new(None) });
        }
        let t = std::str::from_utf8(b).ok()?;
        if !t.contains("<svg") {
            return None;
        }
        let mut d = crate::dom::Dom::new();
        let mut p = crate::html::Parser::new(t[t.find("<svg")?..].into(), false);
        while let crate::html::Step::Script(_) = p.run(&mut d) {}
        let root = d.descend(crate::dom::DOC).find(|k| d.tag(*k) == "svg")?;
        let mut st =
            crate::style::Styler::new(crate::css::Media { w: 300.0, h: 150.0, dpr: 1.0, dark: false, print: false });
        for k in d.descend(root).collect::<Vec<_>>() {
            if d.tag(k) == "style" {
                let r = crate::css::sheet(&d.text_of(k));
                st.sheets.push(crate::style::Sheet {
                    rules: Rc::new(r),
                    media: Rc::from([]),
                    scope: 0,
                    disabled: false,
                    origin: 1,
                });
            }
        }
        st.touch();
        st.update(&mut d);
        let at = |k: &str| {
            d.attr(root, k)
                .filter(|v| !v.ends_with('%'))
                .and_then(|v| v.trim_end_matches("px").trim_end_matches("em").parse::<f32>().ok())
        };
        let vb: Vec<f32> = d
            .attr(root, "viewBox")
            .map(|v| v.split([' ', ',']).filter_map(|x| x.parse().ok()).collect())
            .unwrap_or_default();
        let r = if vb.len() == 4 && vb[3] > 0.0 { Some(vb[2] / vb[3]) } else { None };
        let (w, h) = match (at("width"), at("height"), r) {
            (Some(w), Some(h), _) => (w, h),
            (Some(w), None, Some(r)) => (w, w / r),
            (None, Some(h), Some(r)) => (h * r, h),
            (_, _, Some(_)) => (vb[2], vb[3]),
            (w, h, _) => (w.unwrap_or(300.0), h.unwrap_or(150.0)),
        };
        Some(Image::Svg(Box::new(SvgDoc { d, root, w, h })))
    }
    pub fn size(&self) -> (f32, f32) {
        match self {
            Image::Raster { w, h, .. } => (*w as f32, *h as f32),
            Image::Svg(s) => (s.w, s.h),
        }
    }
    pub fn bitmap(&self) -> Option<Rc<Bitmap>> {
        if let Image::Raster { data, px, .. } = self {
            let mut p = px.borrow_mut();
            if p.is_none() {
                *p = Some(Rc::new(decode(data).unwrap_or(Bitmap { w: 1, h: 1, px: vec![0] })));
            }
            p.clone()
        } else {
            None
        }
    }
    pub fn unload(&self) {
        if let Image::Raster { px, data, .. } = self {
            // Without the file there is nothing to decode again.
            if data.is_empty() {
                return;
            }
            *px.borrow_mut() = None;
        }
    }
    pub fn draw_svg(&self, sf: &mut Surf, r: Rect, m: &Mat, clip: &Clip) {
        if let Image::Svg(s) = self {
            let mm = m.mul(&Mat::shift(r.x, r.y)).mul(&Mat::scale(r.w / s.w.max(0.01), r.h / s.h.max(0.01)));
            crate::svg::draw(sf, &s.d, s.root, Rect::new(0.0, 0.0, s.w, s.h), &mm, clip);
        }
    }
}
/// The largest picture of an icon file.
pub fn ico(b: &[u8]) -> Option<Image> {
    let at = |i: usize, n: usize| b.get(i..i + n).map(|v| v.iter().rev().fold(0usize, |a, c| a << 8 | *c as usize));
    if at(0, 4)? != 0x10000 {
        return None;
    }
    let side = |v: usize| if v == 0 { 256 } else { v };
    let (_, len, off) = (0..at(4, 2)?.min(64))
        .filter_map(|i| Some((side(at(6 + i * 16, 1)?), at(14 + i * 16, 4)?, at(18 + i * 16, 4)?)))
        .max_by_key(|e| (e.0 <= 64, e.0))?;
    let d = b.get(off..off.checked_add(len)?)?;
    if d.starts_with(b"\x89PNG") {
        return Image::load(d);
    }
    let at = |i: usize, n: usize| d.get(i..i + n).map(|v| v.iter().rev().fold(0usize, |a, c| a << 8 | *c as usize));
    let (head, w, h, bits) = (at(0, 4)?, at(4, 4)?, at(8, 4)? / 2, at(14, 2)?);
    if w == 0 || h == 0 || w > 256 || h > 256 || !matches!(bits, 1 | 4 | 8 | 24 | 32) {
        return None;
    }
    let colors = if bits > 8 { 0 } else { Some(at(32, 4)?).filter(|c| *c > 0).unwrap_or(1 << bits) };
    let (pal, row, mrow) = (head, (w * bits).div_ceil(32) * 4, w.div_ceil(32) * 4);
    let (pix, mask) = (pal + colors * 4, pal + colors * 4 + row * h);
    let mut px = vec![0u32; w * h];
    let mut solid = false;
    for y in 0..h {
        let (r, m) = (pix + (h - 1 - y) * row, mask + (h - 1 - y) * mrow);
        for x in 0..w {
            let hole = at(m + x / 8, 1).is_some_and(|v| v >> (7 - x % 8) & 1 == 1);
            let (c, a) = match bits {
                32 => (r + x * 4, at(r + x * 4 + 3, 1)?),
                24 => (r + x * 3, if hole { 0 } else { 255 }),
                _ => {
                    let v = at(r + x * bits / 8, 1)? >> (8 - bits - x * bits % 8) & ((1 << bits) - 1);
                    (pal + v * 4, if hole { 0 } else { 255 })
                }
            };
            solid |= a > 0;
            let k = |i: usize| (d.get(c + i).copied().unwrap_or(0) as usize * a / 255) as u8;
            px[y * w + x] = u32::from_le_bytes([k(2), k(1), k(0), a as u8]);
        }
    }
    let bm = Bitmap { w: w as u32, h: h as u32, px };
    solid.then(|| Image::Raster { w: w as u32, h: h as u32, data: Rc::from([]), px: RefCell::new(Some(Rc::new(bm))) })
}
