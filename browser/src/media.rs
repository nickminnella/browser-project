//! Plays audio and video files. Each player has a thread that takes a file
//! apart, decodes it a little ahead of time and shows pictures when they are due.
//! The file itself is kept on disk while it arrives.
use crate::audio::{self, Resampler, Room, Sound, Voice};
use crate::net::{Event, Msg};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::{mpsc, Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};
use symphonia::core::codecs::audio::{well_known::CODEC_ID_OPUS, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::video::well_known as vid;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Time, TimeBase, Timestamp};

/// A file that is still being downloaded.
pub struct Feed {
    file: RwLock<File>,
    st: Mutex<FeedState>,
    cv: Condvar,
}
#[derive(Default, Clone, Copy)]
struct FeedState {
    len: u64,
    total: Option<u64>,
    end: bool,
    closed: bool,
}
impl Feed {
    pub fn new() -> io::Result<Arc<Feed>> {
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("browser-media-{}-{}", std::process::id(), N.fetch_add(1, Relaxed));
        // The usual place for temporary files is often in memory.
        for dir in [std::path::PathBuf::from("/var/tmp"), std::env::temp_dir()] {
            if cfg!(windows) && dir.starts_with("/var/tmp") {
                continue;
            }
            let p = dir.join(&name);
            if let Ok(file) = crate::sys::scratch(&p) {
                return Ok(Arc::new(Feed { file: RwLock::new(file), st: Mutex::default(), cv: Condvar::new() }));
            }
        }
        Err(io::Error::other("no place for temporary files"))
    }
    pub fn len(&self) -> u64 {
        self.st.lock().unwrap().len
    }
    pub fn total(&self) -> Option<u64> {
        self.st.lock().unwrap().total
    }
    pub fn ended(&self) -> bool {
        self.st.lock().unwrap().end
    }
    pub fn set_total(&self, n: u64) {
        self.st.lock().unwrap().total = Some(n);
        self.cv.notify_all();
    }
    pub fn push(&self, b: &[u8]) {
        let at = self.len();
        let ok = crate::sys::write_at(&self.file.read().unwrap(), b, at).is_ok();
        let mut s = self.st.lock().unwrap();
        s.len += b.len() as u64;
        s.end |= !ok;
        drop(s);
        self.cv.notify_all();
    }
    pub fn end(&self) {
        let mut s = self.st.lock().unwrap();
        s.end = true;
        s.total = Some(s.len);
        drop(s);
        self.cv.notify_all();
    }
    /// Uses a file that is already there.
    pub fn set_file(&self, f: File) {
        let n = f.metadata().map_or(0, |m| m.len());
        *self.file.write().unwrap() = f;
        self.st.lock().unwrap().len = n;
        self.end();
    }
    fn close(&self) {
        self.st.lock().unwrap().closed = true;
        self.cv.notify_all();
    }
}
struct Reader {
    f: Arc<Feed>,
    at: u64,
}
impl Read for Reader {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let mut s = self.f.st.lock().unwrap();
        while !s.closed && s.len <= self.at && !s.end {
            s = self.f.cv.wait(s).unwrap();
        }
        if s.closed {
            return Err(io::Error::other("closed"));
        }
        let n = (s.len.saturating_sub(self.at)).min(b.len() as u64) as usize;
        drop(s);
        let n = crate::sys::read_at(&self.f.file.read().unwrap(), &mut b[..n], self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}
impl Seek for Reader {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.at = match p {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(n) => self.at.saturating_add_signed(n),
            SeekFrom::End(n) => {
                self.f.total().ok_or_else(|| io::Error::other("unknown length"))?.saturating_add_signed(n)
            }
        };
        Ok(self.at)
    }
}
impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.f.total()
    }
}

/// A picture as decoders make it: brightness and two smaller planes for colour.
pub struct Pic {
    pub w: usize,
    pub h: usize,
    /// How much smaller the colour planes are, as shifts.
    pub sx: usize,
    pub sy: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
}
impl Pic {
    /// Pixels for the screen, made smaller by a whole number.
    pub fn pixels(&self, k: usize, px: &mut Vec<u32>) -> (usize, usize) {
        let (w, h) = ((self.w / k).max(1), (self.h / k).max(1));
        px.clear();
        px.resize(w * h, 0);
        let cw = self.w.div_ceil(1 << self.sx);
        // Fixed point factors of BT.601 and BT.709.
        let (rv, gu, gv, bu) = if self.h >= 720 { (459, 55, 136, 541) } else { (409, 100, 208, 516) };
        for (y, row) in px.chunks_exact_mut(w).enumerate() {
            let sy = y * k;
            let ly = &self.y[sy * self.w..][..self.w];
            let c = (sy >> self.sy) * cw;
            let (lu, lv) = (&self.u[c..][..cw], &self.v[c..][..cw]);
            let one = |l: u8, u: u8, v: u8| -> u32 {
                let (l, u, v) = ((l as i32 - 16) * 298 + 128, u as i32 - 128, v as i32 - 128);
                let r = ((l + rv * v) >> 8).clamp(0, 255) as u32;
                let g = ((l - gu * u - gv * v) >> 8).clamp(0, 255) as u32;
                let b = ((l + bu * u) >> 8).clamp(0, 255) as u32;
                0xff00_0000 | b << 16 | g << 8 | r
            };
            if k == 1 && self.sx == 1 {
                // The common case; two pixels share a colour.
                let n = w / 2;
                for ((o, l), (u, v)) in
                    row.chunks_exact_mut(2).zip(ly.chunks_exact(2)).zip(lu[..n].iter().zip(&lv[..n]))
                {
                    o[0] = one(l[0], *u, *v);
                    o[1] = one(l[1], *u, *v);
                }
                if w % 2 == 1 {
                    row[w - 1] = one(ly[w - 1], lu[cw - 1], lv[cw - 1]);
                }
            } else {
                for (x, o) in row.iter_mut().enumerate() {
                    let x = x * k;
                    *o = one(ly[x], lu[x >> self.sx], lv[x >> self.sx]);
                }
            }
        }
        (w, h)
    }
}
/// Copies planes without their padding and with 8 bits for each sample.
fn plane(b: &[u8], stride: usize, w: usize, h: usize, bits: u32) -> Vec<u8> {
    let mut o = Vec::with_capacity(w * h);
    for y in 0..h {
        let r = &b[(y * stride).min(b.len())..];
        if bits > 8 {
            o.extend(r.chunks_exact(2).take(w).map(|p| (u16::from_le_bytes([p[0], p[1]]) >> (bits - 8)) as u8));
        } else {
            o.extend_from_slice(&r[..w.min(r.len())]);
        }
        o.resize(w * (y + 1), 128);
    }
    o
}

// ---- decoders ----
enum Video {
    H264(Box<H264>),
    Vp8(Box<vp8_decoder::Decoder>),
    Vp9(Box<rusty_vp9::Vp9Decoder>),
    Av1(Av1),
    /// The file does not say what it is; the first packet tells.
    Unknown,
}
struct H264 {
    d: rust_h264::decoder::OrderedDecoder<()>,
    /// Bytes of the length in front of every part.
    len: usize,
    extra: Vec<u8>,
    /// Times of pictures that are inside the decoder. Pictures come out in the
    /// order they are shown, so each gets the earliest time.
    times: Vec<f64>,
}
impl H264 {
    fn new(extra: Vec<u8>) -> Option<H264> {
        let c = rust_h264::nal::parse_avcc_config(&extra).ok()?;
        let mut d = rust_h264::decoder::OrderedDecoder::with_max_depth(4);
        for n in c.sps_nals.iter().chain(&c.pps_nals) {
            let _ = d.decode_nal_with_meta(n, ());
        }
        Some(H264 { d, len: c.length_size, extra, times: vec![] })
    }
    fn out(&mut self, l: Vec<(rust_h264::decoder::Frame, ())>, out: &mut Pics) {
        for (f, _) in l {
            let i = (0..self.times.len()).min_by(|a, b| self.times[*a].total_cmp(&self.times[*b]));
            let Some(i) = i else { continue };
            let t = self.times.swap_remove(i);
            let (w, h) = (f.width as usize, f.height as usize);
            let (cw, ch) = (f.chroma_width() as usize, f.chroma_height() as usize);
            let b = f.bytes_per_sample();
            let bits = f.bit_depth as u32;
            let sy = (ch < h) as usize;
            let p = if b == 1 {
                Pic { w, h, sx: 1, sy, y: f.y, u: f.u, v: f.v }
            } else {
                let (y, u, v) = (
                    plane(&f.y, w * b, w, h, bits),
                    plane(&f.u, cw * b, cw, ch, bits),
                    plane(&f.v, cw * b, cw, ch, bits),
                );
                Pic { w, h, sx: 1, sy, y, u, v }
            };
            out.push((t, Arc::new(p)));
        }
    }
}
type Pics = Vec<(f64, Arc<Pic>)>;
impl Video {
    fn new(p: &CodecParameters) -> Option<Video> {
        let CodecParameters::Video(v) = p else { return None };
        let extra = v.extra_data.first().map(|d| d.data.to_vec()).unwrap_or_default();
        Some(match v.codec {
            vid::CODEC_ID_H264 => Video::H264(Box::new(H264::new(extra)?)),
            vid::CODEC_ID_VP8 => Video::Vp8(Box::new(vp8_decoder::Decoder::new())),
            vid::CODEC_ID_VP9 => Video::Vp9(Box::new(rusty_vp9::Vp9Decoder::new())),
            vid::CODEC_ID_AV1 => Video::Av1(Av1::new()?),
            vid::CODEC_ID_HEVC | vid::CODEC_ID_MPEG4 | vid::CODEC_ID_MPEG2 | vid::CODEC_ID_THEORA => return None,
            _ => Video::Unknown,
        })
    }
    fn guess(b: &[u8]) -> Option<Video> {
        Some(match b {
            // A temporal delimiter or a sequence header.
            [0x12, 0, ..] | [0x0a, ..] => Video::Av1(Av1::new()?),
            [_, _, _, 0x9d, 1, 0x2a, ..] => Video::Vp8(Box::new(vp8_decoder::Decoder::new())),
            [a, ..] if a >> 6 == 2 => Video::Vp9(Box::new(rusty_vp9::Vp9Decoder::new())),
            _ => return None,
        })
    }
    /// Forgets everything before a jump to another place.
    fn reset(&mut self) {
        match self {
            Video::H264(d) => {
                if let Some(n) = H264::new(std::mem::take(&mut d.extra)) {
                    **d = n;
                }
            }
            Video::Vp8(d) => **d = vp8_decoder::Decoder::new(),
            Video::Vp9(d) => **d = rusty_vp9::Vp9Decoder::new(),
            Video::Av1(d) => d.flush(),
            Video::Unknown => {}
        }
    }
    /// Whether decoding can start with this packet.
    fn key(&self, b: &[u8]) -> bool {
        match self {
            Video::H264(d) => rust_h264::nal::parse_avcc(b, d.len)
                .iter()
                .any(|n| n.nal_unit_type == rust_h264::nal::NalUnitType::SliceIdr),
            Video::Vp8(_) => b.first().is_some_and(|x| x & 1 == 0),
            Video::Vp9(_) => b.first().is_some_and(|x| {
                // After the profile come "show an old picture" and "not a key picture".
                let k = if x >> 4 & 3 == 3 { 1 } else { 0 };
                x >> 6 == 2 && x >> (2 - k) & 3 == 0
            }),
            Video::Av1(_) | Video::Unknown => {
                // Key pictures bring the header of the sequence.
                let mut i = 0;
                while i < b.len() {
                    if b[i] >> 3 & 15 == 1 {
                        return true;
                    }
                    if b[i] & 2 == 0 {
                        return false;
                    }
                    i += 1 + (b[i] >> 2 & 1) as usize;
                    let (mut n, mut k) = (0usize, 0);
                    while let Some(x) = b.get(i) {
                        n |= ((x & 127) as usize) << k;
                        i += 1;
                        k += 7;
                        if x & 128 == 0 || k > 28 {
                            break;
                        }
                    }
                    i += n;
                }
                false
            }
        }
    }
    fn decode(&mut self, b: &[u8], t: f64, out: &mut Pics) {
        if let Video::Unknown = self {
            if let Some(v) = Self::guess(b) {
                *self = v;
            }
        }
        match self {
            Video::Unknown => {}
            Video::H264(d) => {
                d.times.push(t);
                for x in &rust_h264::nal::parse_avcc(b, d.len) {
                    if let Ok(l) = d.d.decode_nal_with_meta(x, ()) {
                        d.out(l, out);
                    }
                }
            }
            Video::Vp8(d) => {
                if let Ok(Some(p)) = d.decode(b) {
                    let (w, h) = (p.width as usize, p.height as usize);
                    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
                    let (y, u, v) = (
                        plane(p.y, p.y_stride, w, h, 8),
                        plane(p.u, p.uv_stride, cw, ch, 8),
                        plane(p.v, p.uv_stride, cw, ch, 8),
                    );
                    out.push((t, Arc::new(Pic { w, h, sx: 1, sy: 1, y, u, v })));
                }
            }
            Video::Vp9(d) => {
                if d.push(b, None).is_err() {
                    return;
                }
                while let Ok(mut f) = d.next_frame() {
                    let (w, h) = (f.width as usize, f.height as usize);
                    let (sx, sy) = (f.subsampling_x as usize, f.subsampling_y as usize);
                    let (cw, ch) = (w.div_ceil(1 << sx), h.div_ceil(1 << sy));
                    let mut take = |i: usize, w: usize, h: usize| {
                        let p = std::mem::take(&mut f.planes[i]);
                        if f.bit_depth == 8 && f.strides[i] == w && p.len() >= w * h {
                            return p;
                        }
                        plane(&p, f.strides[i], w, h, f.bit_depth)
                    };
                    let (y, u, v) = (take(0, w, h), take(1, cw, ch), take(2, cw, ch));
                    out.push((t, Arc::new(Pic { w, h, sx, sy, y, u, v })));
                }
            }
            Video::Av1(d) => d.decode(b, t, out),
        }
    }
    /// Pictures that were held back to be put in order.
    fn finish(&mut self, out: &mut Pics) {
        if let Video::H264(d) = self {
            let l = d.d.flush_with_meta();
            d.out(l, out);
        }
    }
}
/// The AV1 decoder has the interface of the C library it was translated from.
struct Av1(Option<rav1d::include::dav1d::dav1d::Dav1dContext>);
// The decoder allows calls from any thread, as long as they are one at a time.
unsafe impl Send for Av1 {}
impl Av1 {
    fn new() -> Option<Av1> {
        use rav1d::src::lib as l;
        use std::ptr::NonNull;
        let mut s = std::mem::MaybeUninit::uninit();
        let mut c = None;
        unsafe {
            l::dav1d_default_settings(NonNull::new(s.as_mut_ptr())?);
            let mut s = s.assume_init();
            s.n_threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) as i32;
            s.max_frame_delay = 1;
            if l::dav1d_open(Some(NonNull::from(&mut c)), Some(NonNull::from(&mut s))).0 != 0 {
                return None;
            }
        }
        Some(Av1(c))
    }
    fn flush(&mut self) {
        if let Some(c) = self.0 {
            unsafe { rav1d::src::lib::dav1d_flush(c) }
        }
    }
    fn decode(&mut self, b: &[u8], t: f64, out: &mut Pics) {
        use rav1d::include::dav1d::{data::Dav1dData, picture::Dav1dPicture};
        use rav1d::src::lib as l;
        use std::ptr::NonNull;
        if b.is_empty() {
            return;
        }
        unsafe {
            let mut d = Dav1dData::default();
            let p = l::dav1d_data_create(Some(NonNull::from(&mut d)), b.len());
            if p.is_null() {
                return;
            }
            std::ptr::copy_nonoverlapping(b.as_ptr(), p, b.len());
            d.m.timestamp = (t * 1e6) as i64;
            loop {
                let sent = d.sz == 0 || {
                    let r = l::dav1d_send_data(self.0, Some(NonNull::from(&mut d))).0;
                    if r != 0 && r != -libc_again() {
                        l::dav1d_data_unref(Some(NonNull::from(&mut d)));
                        return;
                    }
                    r == 0
                };
                let mut f = Dav1dPicture::default();
                let r = l::dav1d_get_picture(self.0, Some(NonNull::from(&mut f))).0;
                if r == 0 {
                    let (w, h) = (f.p.w as usize, f.p.h as usize);
                    let bits = f.p.bpc as u32;
                    let (sx, sy) = match f.p.layout {
                        1 => (1, 1),
                        2 => (1, 0),
                        3 => (0, 0),
                        _ => (1, 1),
                    };
                    let (cw, ch) = (w.div_ceil(1 << sx), h.div_ceil(1 << sy));
                    let get = |i: usize, w: usize, h: usize| match f.data[i] {
                        Some(p) if f.stride[(i > 0) as usize] > 0 => {
                            let st = f.stride[(i > 0) as usize] as usize;
                            let b = std::slice::from_raw_parts(p.as_ptr() as *const u8, st * h);
                            plane(b, st, w, h, bits)
                        }
                        _ => vec![128; w * h],
                    };
                    let (y, u, v) = (get(0, w, h), get(1, cw, ch), get(2, cw, ch));
                    out.push((f.m.timestamp as f64 / 1e6, Arc::new(Pic { w, h, sx, sy, y, u, v })));
                    l::dav1d_picture_unref(Some(NonNull::from(&mut f)));
                } else if sent {
                    return;
                }
            }
        }
    }
}
fn libc_again() -> i32 {
    11
}
impl Drop for Av1 {
    fn drop(&mut self) {
        unsafe { rav1d::src::lib::dav1d_close(Some(std::ptr::NonNull::from(&mut self.0))) }
    }
}
enum Audio {
    Sym(Box<dyn AudioDecoder>),
    Opus(Box<opus_decoder::OpusDecoder>, usize),
    Many(Box<opus_decoder::OpusMultistreamDecoder>, usize),
}
impl Audio {
    fn new(p: &CodecParameters) -> Option<(Audio, u32)> {
        let CodecParameters::Audio(a) = p else { return None };
        if a.codec == CODEC_ID_OPUS {
            let n = a.channels.as_ref().map_or(2, |c| c.count());
            let x = a.extra_data.as_deref().unwrap_or(&[]);
            // Surround sound carries a table that assigns the streams.
            if n > 2 && x.len() >= 21 + n && x[18] != 0 {
                let d = opus_decoder::OpusMultistreamDecoder::new(
                    48_000,
                    n,
                    x[19] as usize,
                    x[20] as usize,
                    &x[21..21 + n],
                );
                return Some((Audio::Many(Box::new(d.ok()?), n), 48_000));
            }
            let n = n.clamp(1, 2);
            return Some((Audio::Opus(Box::new(opus_decoder::OpusDecoder::new(48_000, n).ok()?), n), 48_000));
        }
        let d = symphonia::default::get_codecs().make_audio_decoder(a, &AudioDecoderOptions::default()).ok()?;
        Some((Audio::Sym(d), a.sample_rate.unwrap_or(44_100)))
    }
    fn reset(&mut self) {
        match self {
            Audio::Sym(d) => d.reset(),
            Audio::Opus(d, _) => d.reset(),
            Audio::Many(d, _) => d.reset(),
        }
    }
    /// Decodes to frames of `n` samples; returns n and the rate.
    fn decode(&mut self, p: &Packet, out: &mut Vec<f32>) -> Option<(usize, u32)> {
        out.clear();
        match self {
            Audio::Sym(d) => {
                let b = d.decode(p).ok()?;
                b.copy_to_vec_interleaved(out);
                Some((b.spec().channels().count(), b.spec().rate()))
            }
            Audio::Opus(d, n) => {
                out.resize(5760 * *n, 0.0);
                let k = d.decode_float(&p.data, out, false).ok()?;
                out.truncate(k * *n);
                Some((*n, 48_000))
            }
            Audio::Many(d, n) => {
                out.resize(5760 * *n, 0.0);
                let k = d.decode_float(&p.data, out, false).ok()?;
                out.truncate(k * *n);
                Some((*n, 48_000))
            }
        }
    }
}
/// Mixes any number of channels down to two.
fn stereo(s: &[f32], n: usize) -> impl Iterator<Item = [f32; 2]> + '_ {
    s.chunks_exact(n.max(1)).map(move |c| match n {
        1 => [c[0]; 2],
        2 => [c[0], c[1]],
        _ => {
            // Front left and right, centre, low, then the ones behind.
            let m = c[2] * 0.7;
            let (mut l, mut r) = (c[0] + m, c[1] + m);
            for (i, v) in c.iter().enumerate().skip(4) {
                *if i % 2 == 0 { &mut l } else { &mut r } += v * 0.7;
            }
            [l * 0.6, r * 0.6]
        }
    })
}
/// Reads and decodes a whole file of sound into one list per channel.
pub fn decode_all(b: &[u8]) -> Option<(u32, Vec<Vec<f32>>)> {
    let f = Feed::new().ok()?;
    f.push(b);
    f.end();
    let mut r = open(&f, "", "").ok()?;
    let t = r.first_track_known_codec(TrackType::Audio)?;
    let (id, (mut d, mut rate)) = (t.id, Audio::new(t.codec_params.as_ref()?)?);
    let mut skip = t.delay.unwrap_or(0) as usize;
    let trims = !matches!(d, Audio::Sym(_));
    let (mut o, mut tmp): (Vec<Vec<f32>>, Vec<f32>) = (vec![], vec![]);
    while let Ok(Some(p)) = r.next_packet() {
        if p.track_id != id {
            continue;
        }
        let Some((n, k)) = d.decode(&p, &mut tmp) else { continue };
        rate = k;
        o.resize(n.max(o.len()), vec![]);
        for c in tmp.chunks_exact(n) {
            if trims && skip > 0 {
                skip -= 1;
                continue;
            }
            c.iter().zip(&mut o).for_each(|(v, o)| o.push(*v));
        }
    }
    (!o.is_empty()).then_some((rate, o))
}
fn open(f: &Arc<Feed>, mime: &str, ext: &str) -> Result<Box<dyn FormatReader>, String> {
    let s = MediaSourceStream::new(Box::new(Reader { f: f.clone(), at: 0 }), Default::default());
    let mut h = Hint::new();
    if !mime.is_empty() {
        h.mime_type(mime);
    }
    if !ext.is_empty() {
        h.with_extension(ext);
    }
    symphonia::default::get_probe()
        .probe(&h, s, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| e.to_string())
}

// ---- player ----
#[derive(Clone, Copy, Default)]
pub struct Info {
    pub duration: f64,
    pub w: u32,
    pub h: u32,
    pub audio: bool,
    pub video: bool,
}
/// What the page wants and what it can see.
pub struct State {
    pub play: bool,
    pub rate: f64,
    pub looping: bool,
    /// Where to go, and how many jumps were asked for and finished.
    seek: f64,
    asked: u32,
    pub arrived: u32,
    pub info: Option<Info>,
    pub error: Option<String>,
    pub pic: Option<Arc<Pic>>,
    /// Counts the pictures that were shown.
    pub shown: u64,
    /// Media time at an instant, while the clock runs.
    at: f64,
    since: Option<Instant>,
    voice0: f64,
    pub ended: bool,
    /// Playing, but nothing has been decoded in time.
    pub starved: bool,
    closed: bool,
}
/// Leaves the mixer at the end, however that comes.
struct Mixed(Arc<dyn Sound>);
impl Drop for Mixed {
    fn drop(&mut self) {
        audio::remove(&self.0);
    }
}
pub struct Player {
    pub feed: Arc<Feed>,
    st: Mutex<State>,
    cv: Condvar,
    pub voice: Arc<Voice>,
    room: Arc<Room>,
    tx: Mutex<mpsc::Sender<Msg>>,
    id: AtomicU32,
}
impl Player {
    /// Starts to read a file. Messages with `id` tell when something changed.
    pub fn new(id: u32, tx: mpsc::Sender<Msg>, room: Arc<Room>, ext: String) -> io::Result<Arc<Player>> {
        let p = Arc::new(Player {
            feed: Feed::new()?,
            st: Mutex::new(State {
                play: false,
                rate: 1.0,
                looping: false,
                seek: 0.0,
                asked: 0,
                arrived: 0,
                info: None,
                error: None,
                pic: None,
                shown: 0,
                at: 0.0,
                since: None,
                voice0: 0.0,
                ended: false,
                starved: false,
                closed: false,
            }),
            cv: Condvar::new(),
            voice: Voice::new(),
            room,
            tx: Mutex::new(tx),
            id: AtomicU32::new(id),
        });
        let q = p.clone();
        std::thread::Builder::new().name("media".into()).stack_size(2 << 20).spawn(move || {
            // A broken file must not take the browser down.
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| q.run("", &ext)));
            if let Ok(Err(e)) = r {
                q.set(|s| s.error = Some(e));
            }
        })?;
        Ok(p)
    }
    fn set(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.st.lock().unwrap());
        let _ = self.tx.lock().unwrap().send(Msg { id: self.id.load(Relaxed), ev: Event::Tick });
    }
    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap()
    }
    pub fn set_id(&self, id: u32) {
        self.id.store(id, Relaxed);
    }
    pub fn play(&self, on: bool) {
        let mut s = self.st.lock().unwrap();
        s.play = on;
        self.cv.notify_all();
    }
    pub fn seek(&self, t: f64) {
        let mut s = self.st.lock().unwrap();
        s.seek = t;
        s.asked += 1;
        s.ended = false;
        self.cv.notify_all();
    }
    pub fn seeking(&self) -> bool {
        let s = self.st.lock().unwrap();
        s.asked != s.arrived
    }
    pub fn set_rate(&self, r: f64) {
        let t = self.time();
        let mut s = self.st.lock().unwrap();
        if s.rate != r {
            s.rate = r;
            drop(s);
            // Sound that was prepared at the old speed is made again.
            self.seek(t);
        }
    }
    pub fn set_volume(&self, v: f32) {
        self.voice.set_volume(v);
    }
    pub fn close(&self) {
        self.st.lock().unwrap().closed = true;
        self.feed.close();
        self.cv.notify_all();
    }
    /// The current position in seconds.
    pub fn time(&self) -> f64 {
        let s = self.st.lock().unwrap();
        self.clock(&s)
    }
    fn clock(&self, s: &State) -> f64 {
        if s.asked != s.arrived {
            return s.seek;
        }
        let end = s.info.map_or(f64::MAX, |i| if i.duration > 0.0 { i.duration } else { f64::MAX });
        let Some(t0) = s.since else { return s.at.min(end) };
        let t = if s.info.is_some_and(|i| i.audio) {
            (self.voice.played() - s.voice0 - audio::delay()).max(0.0)
        } else {
            t0.elapsed().as_secs_f64()
        };
        (s.at + t * s.rate).min(end)
    }
    /// Stops or starts the clock.
    fn tick(&self, s: &mut State, on: bool) {
        if on == s.since.is_some() {
            return;
        }
        s.at = self.clock(s);
        s.since = on.then(Instant::now);
        s.voice0 = self.voice.played();
        self.voice.on.store(on, Relaxed);
    }
    fn run(&self, mime: &str, ext: &str) -> Result<(), String> {
        let mut r = open(&self.feed, mime, ext)?;
        let secs = |tb: Option<TimeBase>, t: i64| -> f64 {
            let n = tb.map_or(1e-3, |b| b.numer.get() as f64 / b.denom.get() as f64);
            t as f64 * n
        };
        let mut info = Info::default();
        let (mut vd, mut ad) = (None, None);
        let (mut vt, mut at) = ((u32::MAX, None), (u32::MAX, None));
        let mut delay = 0usize;
        for t in r.tracks() {
            let Some(p) = &t.codec_params else { continue };
            let d = t.duration.map_or(0.0, |d| secs(t.time_base, d.get() as i64));
            match p {
                CodecParameters::Video(v) if vd.is_none() => {
                    vd = Video::new(p);
                    if vd.is_some() {
                        vt = (t.id, t.time_base);
                        info.video = true;
                        (info.w, info.h) = (v.width.unwrap_or(0) as u32, v.height.unwrap_or(0) as u32);
                        info.duration = info.duration.max(d);
                    }
                }
                CodecParameters::Audio(_) if ad.is_none() => {
                    ad = Audio::new(p);
                    if let Some(a) = &ad {
                        at = (t.id, t.time_base);
                        info.audio = true;
                        info.duration = info.duration.max(d);
                        if !matches!(a.0, Audio::Sym(_)) {
                            delay = t.delay.unwrap_or(0) as usize;
                        }
                    }
                }
                _ => {}
            }
        }
        if vd.is_none() && ad.is_none() {
            return Err("no track of this file can be decoded".into());
        }
        if info.duration == 0.0 {
            let m = r.media_info();
            if let (Some(tb), Some(d)) = (m.time_base, m.duration) {
                info.duration = tb.calc_duration_saturating(d).as_secs_f64();
            }
        }
        let voice = Mixed(Arc::new(audio::Direct(self.voice.clone())));
        let mut packets: VecDeque<Packet> = VecDeque::new();
        let mut pics: VecDeque<(f64, Arc<Pic>)> = VecDeque::new();
        let mut made: Pics = vec![];
        let (mut raw, mut ready) = (vec![], vec![]);
        let mut res: Option<(u32, f64, Resampler)> = None;
        // Everything before this time is decoded but not shown.
        let mut from = 0.0f64;
        let (mut eof, mut first) = (false, true);
        let mut done = 0u32;
        let mut announced = false;
        let mut in_mix = false;
        let mut told = Instant::now();
        let mut skip = delay;
        loop {
            // What does the page want?
            let (asked, target, rate) = {
                let mut s = self.st.lock().unwrap();
                if s.closed {
                    return Ok(());
                }
                if s.asked != done && self.voice.on.load(Relaxed) {
                    self.voice.on.store(false, Relaxed);
                }
                if s.asked != done {
                    s.since = None;
                }
                (s.asked, s.seek, s.rate)
            };
            if asked != done {
                done = asked;
                let again = || open(&self.feed, mime, ext).ok();
                let ok = match &vd {
                    Some(d) => jump(&mut r, again, d, vt.0, |t| secs(vt.1, t), target),
                    None => go(&mut *r, at.0, target) || again().map(|n| r = n).is_some(),
                };
                self.voice.clear();
                packets.clear();
                pics.clear();
                if let Some(d) = &mut vd {
                    d.reset();
                }
                if let Some(d) = &mut ad {
                    d.0.reset();
                }
                res = None;
                from = target;
                skip = if target <= 0.0 { delay } else { 0 };
                eof = !ok;
                first = true;
            }
            // Keep a few pictures and a moment of sound ready.
            let mut busy = false;
            let sound = !info.audio || eof || self.voice.ahead() >= 0.35;
            let sight = !info.video || pics.len() >= 3 || eof && packets.is_empty();
            if (!sound || !sight && packets.is_empty()) && !eof {
                busy = true;
                match r.next_packet() {
                    Ok(Some(p)) if p.track_id == vt.0 => packets.push_back(p),
                    Ok(Some(p)) if p.track_id == at.0 => {
                        if let Some((n, k)) = ad.as_mut().and_then(|d| d.0.decode(&p, &mut raw)) {
                            let t = secs(at.1, p.pts.get());
                            if res.as_ref().is_none_or(|r| r.0 != k || r.1 != rate) {
                                res = Some((k, rate, Resampler::new(k as f64 * rate)));
                            }
                            // Cut off what comes before the wanted start.
                            let mut cut = ((from - t) * k as f64).max(0.0) as usize;
                            if skip > 0 {
                                let c = skip.min(raw.len() / n.max(1));
                                skip -= c;
                                cut = cut.max(c);
                            }
                            ready.clear();
                            res.as_mut().unwrap().2.run(stereo(&raw, n).skip(cut), &mut ready);
                            self.voice.push(&ready);
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => eof = true,
                    Err(e) => {
                        // Files end in many ways.
                        if !matches!(&e, symphonia::core::errors::Error::DecodeError(_)) {
                            eof = true;
                        }
                    }
                }
                if eof {
                    if let Some(d) = vd.as_mut().filter(|_| packets.is_empty()) {
                        d.finish(&mut made);
                    }
                }
            }
            if info.video && pics.len() < 3 {
                if let Some(p) = packets.pop_front() {
                    busy = true;
                    vd.as_mut().unwrap().decode(&p.data, secs(vt.1, p.pts.get()), &mut made);
                    if eof && packets.is_empty() {
                        vd.as_mut().unwrap().finish(&mut made);
                    }
                }
            }
            for (t, p) in made.drain(..) {
                // The picture to start with is the last one that begins in time.
                if t < from + 0.001 {
                    pics.clear();
                }
                if info.w == 0 {
                    (info.w, info.h) = (p.w as u32, p.h as u32);
                }
                pics.push_back((t, p));
            }
            let settled = |pics: &VecDeque<(f64, Arc<Pic>)>| {
                pics.front().is_some_and(|p| (p.0 - from).abs() < 0.001 || p.0 > from)
                    || pics.len() > 1
                    || eof && packets.is_empty()
            };
            // The first picture after a jump is shown at once.
            if first && (!info.video || settled(&pics)) && (!info.audio || eof || self.voice.ahead() > 0.05) {
                first = false;
                let p = pics.pop_front();
                if !announced {
                    announced = true;
                }
                self.set(|s| {
                    s.info = Some(info);
                    if let Some((_, p)) = p {
                        s.pic = Some(p);
                        s.shown += 1;
                    }
                    s.at = from;
                    s.since = None;
                    s.arrived = done;
                });
                continue;
            }
            // Show what is due.
            let mut s = self.st.lock().unwrap();
            if s.asked != done || s.closed {
                continue;
            }
            let empty = pics.is_empty() && packets.is_empty() && self.voice.ahead() == 0.0;
            let starved = !eof && (info.audio && self.voice.ahead() == 0.0 || !info.audio && pics.is_empty());
            let run = s.play && !first && !s.ended && !(starved && s.since.is_none());
            if run && info.audio && !in_mix {
                in_mix = true;
                audio::add(&self.room, voice.0.clone());
            }
            if starved != s.starved && s.play {
                s.starved = starved;
                drop(s);
                self.set(|_| {});
                continue;
            }
            self.tick(&mut s, run && !starved);
            let now = self.clock(&s);
            let mut due = None;
            while pics.front().is_some_and(|p| p.0 <= now + 0.002) && s.since.is_some() {
                due = pics.pop_front();
            }
            if let Some((_, p)) = due {
                s.pic = Some(p);
                s.shown += 1;
                drop(s);
                self.set(|_| {});
                continue;
            }
            if s.play && eof && empty && !first && !s.ended {
                let over = info.duration <= 0.0 || info.audio || now >= info.duration - 0.02;
                if over {
                    if s.looping {
                        s.seek = 0.0;
                        s.asked += 1;
                        continue;
                    }
                    self.tick(&mut s, false);
                    s.at = if info.duration > 0.0 { info.duration } else { now };
                    s.ended = true;
                    s.play = false;
                    let end = s.at;
                    if let Some(i) = &mut s.info {
                        i.duration = end;
                    }
                    drop(s);
                    self.set(|_| {});
                    continue;
                }
            }
            if !run && in_mix {
                in_mix = false;
                audio::remove(&voice.0);
            }
            if busy {
                continue;
            }
            if s.since.is_some() && told.elapsed() >= Duration::from_millis(250) {
                told = Instant::now();
                drop(s);
                self.set(|_| {});
                continue;
            }
            // Nothing to do before the next picture or refill.
            let mut wait = Duration::from_secs(3600);
            if s.since.is_some() {
                wait = Duration::from_millis(100);
                if let Some(p) = pics.front() {
                    wait = wait.min(Duration::from_secs_f64(((p.0 - now) / s.rate.max(0.01)).clamp(0.0005, 1.0)));
                }
                if eof {
                    wait = wait.min(Duration::from_millis(20));
                }
            } else if starved {
                wait = Duration::from_millis(20);
            }
            drop(self.cv.wait_timeout(s, wait));
        }
    }
}
fn go(r: &mut dyn FormatReader, id: u32, t: f64) -> bool {
    let time = Time::try_from_secs_f64(t.max(0.0)).unwrap_or_default();
    r.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(id) }).is_ok()
        || t <= 0.0 && r.seek(SeekMode::Accurate, SeekTo::Timestamp { ts: Timestamp::new(0), track_id: id }).is_ok()
}
/// Goes to the last key picture at or before `t`. Readers only find packets, and
/// some can't go back once they reached the end, so `again` opens the file anew.
fn jump(
    r: &mut Box<dyn FormatReader>,
    again: impl Fn() -> Option<Box<dyn FormatReader>>,
    d: &Video,
    id: u32,
    secs: impl Fn(i64) -> f64,
    t: f64,
) -> bool {
    let find = |r: &mut Box<dyn FormatReader>, to: f64| {
        go(&mut **r, id, to)
            || again().is_some_and(|n| {
                *r = n;
                go(&mut **r, id, to)
            })
    };
    let mut back = 0.0;
    while t - back > 0.0 {
        if !find(r, t - back) {
            // Past the end of the pictures, or before the first.
            back += 1.0;
            continue;
        }
        let mut last = None;
        while let Ok(Some(p)) = r.next_packet() {
            if p.track_id != id {
                continue;
            }
            let at = secs(p.pts.get());
            if at > t && last.is_some() || at > t + 1.0 {
                break;
            }
            if at <= t + 1e-6 && d.key(&p.data) {
                last = Some(at);
            }
        }
        // A little later than its start, against rounding.
        if last.is_some_and(|at| find(r, at + 0.0005)) {
            return true;
        }
        back += 2.0;
    }
    // A new reader stands at the start.
    again().map(|n| *r = n).is_some()
}
/// What `canPlayType` answers.
pub fn can_play(t: &str) -> &'static str {
    let t = t.to_ascii_lowercase();
    let (m, rest) = t.split_once(';').unwrap_or((&t, ""));
    let m = m.trim();
    let ok = matches!(
        m,
        "audio/mpeg"
            | "audio/mp3"
            | "audio/mp4"
            | "audio/x-m4a"
            | "audio/aac"
            | "audio/ogg"
            | "audio/opus"
            | "audio/flac"
            | "audio/x-flac"
            | "audio/wav"
            | "audio/wave"
            | "audio/x-wav"
            | "audio/webm"
            | "video/mp4"
            | "video/webm"
            | "application/ogg"
    );
    if !ok {
        return "";
    }
    let Some(c) = rest.split_once("codecs=") else { return "maybe" };
    let known = |c: &str| {
        ["avc1.", "avc3.", "mp4a.", "vp8", "vp08", "vp9", "vp09", "av01", "opus", "vorbis", "flac", "mp3", "1"]
            .iter()
            .any(|k| c.starts_with(k))
    };
    if c.1.trim_matches(['"', '\'', ' ']).split(',').all(|c| known(c.trim())) {
        "probably"
    } else {
        ""
    }
}
