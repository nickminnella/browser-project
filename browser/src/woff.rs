//! WOFF and WOFF2 containers, unpacked to plain sfnt data.
use std::io::Read;
fn u16_(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]))
}
fn u32_(b: &[u8], i: usize) -> Option<u32> {
    Some((u16_(b, i)? as u32) << 16 | u16_(b, i + 2)? as u32)
}
struct Rd<'a> {
    b: &'a [u8],
    i: usize,
}
impl<'a> Rd<'a> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.i)?;
        self.i += 1;
        Some(v)
    }
    fn u16(&mut self) -> Option<u16> {
        let v = u16_(self.b, self.i)?;
        self.i += 2;
        Some(v)
    }
    fn u32(&mut self) -> Option<u32> {
        let v = u32_(self.b, self.i)?;
        self.i += 4;
        Some(v)
    }
    fn base128(&mut self) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..5 {
            let c = self.u8()?;
            v = v << 7 | (c & 127) as u32;
            if c & 128 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn n255(&mut self) -> Option<u16> {
        Some(match self.u8()? {
            253 => self.u16()?,
            255 => self.u8()? as u16 + 253,
            254 => self.u8()? as u16 + 506,
            c => c as u16,
        })
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i.checked_add(n)?)?;
        self.i += n;
        Some(s)
    }
}
fn build(flavor: u32, t: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    let mut o = vec![];
    o.extend(flavor.to_be_bytes());
    o.extend((t.len() as u16).to_be_bytes());
    o.extend([0; 6]);
    let mut at = 12 + 16 * t.len();
    let mut t = t;
    t.sort_by_key(|x| x.0);
    for (n, d) in &t {
        o.extend(n);
        o.extend([0; 4]);
        o.extend((at as u32).to_be_bytes());
        o.extend((d.len() as u32).to_be_bytes());
        at += (d.len() + 3) & !3;
    }
    for (_, d) in &t {
        o.extend(d);
        while o.len() % 4 != 0 {
            o.push(0);
        }
    }
    o
}
pub fn unpack(b: Vec<u8>) -> Option<Vec<u8>> {
    match b.get(..4)? {
        b"wOFF" => woff1(&b),
        b"wOF2" => woff2(&b),
        _ => Some(b),
    }
}
fn woff1(b: &[u8]) -> Option<Vec<u8>> {
    let n = u16_(b, 12)? as usize;
    let mut t = vec![];
    for i in 0..n {
        let e = 44 + i * 20;
        let (off, cl, ol) = (u32_(b, e + 4)? as usize, u32_(b, e + 8)? as usize, u32_(b, e + 12)? as usize);
        let d = b.get(off..off + cl)?;
        let v = if cl < ol {
            let mut o = vec![];
            flate2::read::ZlibDecoder::new(d).take(ol as u64).read_to_end(&mut o).ok()?;
            o
        } else {
            d.to_vec()
        };
        t.push((b[e..e + 4].try_into().ok()?, v));
    }
    Some(build(u32_(b, 4)?, t))
}
const TAGS: &str = "cmapheadhheahmtxmaxpnameOS/2postcvt fpgmglyflocaprepCFF VORGEBDTEBLCgasphdmxkernLTSHPCLTVDMXvheavmtxBASEGDEFGPOSGSUBEBSCJSTFMATHCBDTCBLCCOLRCPALSVG sbixacntavarbdatblocbslncvarfdscfeatfmtxfvargvarhstyjustlcarmortmorxopbdproptrakZapfSilfGlatGlocFeatSill";
fn woff2(b: &[u8]) -> Option<Vec<u8>> {
    let mut r = Rd { b, i: 4 };
    let flavor = r.u32()?;
    r.u32()?;
    let n = r.u16()? as usize;
    r.i = 48;
    if flavor == 0x74746366 {
        return None;
    }
    let mut dir = vec![];
    for _ in 0..n {
        let f = r.u8()?;
        let tag: [u8; 4] = if f & 63 == 63 {
            r.take(4)?.try_into().ok()?
        } else {
            TAGS.as_bytes().get((f & 63) as usize * 4..(f & 63) as usize * 4 + 4)?.try_into().ok()?
        };
        let ol = r.base128()? as usize;
        let v = f >> 6;
        let xf = if &tag == b"glyf" || &tag == b"loca" { v == 0 } else { v != 0 };
        let len = if xf { r.base128()? as usize } else { ol };
        dir.push((tag, len, xf));
    }
    let mut data = vec![];
    brotli_decompressor::Decompressor::new(&b[r.i..], 8192).take(64 << 20).read_to_end(&mut data).ok()?;
    let mut at = 0;
    let mut t: Vec<([u8; 4], Vec<u8>)> = vec![];
    let mut xmin = vec![];
    let mut hm = None;
    for (tag, len, xf) in dir {
        let d = data.get(at..at + len)?;
        at += len;
        if xf && &tag == b"glyf" {
            let (g, l, x) = glyf(d)?;
            t.push((*b"glyf", g));
            t.push((*b"loca", l));
            xmin = x;
        } else if xf && &tag == b"loca" {
        } else if xf && &tag == b"hmtx" {
            hm = Some(d.to_vec());
        } else {
            t.push((tag, d.to_vec()));
        }
    }
    if let Some(d) = hm {
        // Left side bearings equal xMin and were dropped.
        let nh = u16_(&t.iter().find(|x| &x.0 == b"hhea")?.1, 34)? as usize;
        let mut r = Rd { b: &d, i: 1 };
        let f = d[0];
        let ng = xmin.len();
        let mut o = vec![];
        let adv: Vec<u16> = (0..nh).map(|_| r.u16()).collect::<Option<_>>()?;
        let l1: Vec<i16> = if f & 1 == 0 {
            (0..nh).map(|_| r.u16().map(|v| v as i16)).collect::<Option<_>>()?
        } else {
            xmin[..nh.min(ng)].to_vec()
        };
        let l2: Vec<i16> = if f & 2 == 0 {
            (nh..ng).map(|_| r.u16().map(|v| v as i16)).collect::<Option<_>>()?
        } else {
            xmin[nh.min(ng)..].to_vec()
        };
        for i in 0..nh {
            o.extend(adv[i].to_be_bytes());
            o.extend(l1.get(i)?.to_be_bytes());
        }
        for v in l2 {
            o.extend(v.to_be_bytes());
        }
        t.push((*b"hmtx", o));
    }
    if let Some(h) = t.iter_mut().find(|x| &x.0 == b"head") {
        if !xmin.is_empty() {
            h.1[50] = 0;
            h.1[51] = 1;
        }
    }
    Some(build(flavor, t))
}
/// Reverses the glyf transform. Returns glyf, long loca and each xMin.
fn glyf(d: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<i16>)> {
    let mut h = Rd { b: d, i: 2 };
    let opt = h.u16()?;
    let n = h.u16()? as usize;
    h.u16()?;
    let sz: Vec<usize> = (0..7).map(|_| h.u32().map(|v| v as usize)).collect::<Option<_>>()?;
    let mut s: Vec<Rd> = vec![];
    for z in &sz {
        s.push(Rd { b: h.take(*z)?, i: 0 });
    }
    let overlap = if opt & 1 != 0 { h.take((n + 7) / 8)? } else { &[] };
    let (mut nc, mut np, mut fl, mut gl, mut cs, mut bb, mut ins) = {
        let mut i = s.into_iter();
        (i.next()?, i.next()?, i.next()?, i.next()?, i.next()?, i.next()?, i.next()?)
    };
    let bm = bb.take((n + 31) / 32 * 4)?;
    let (mut o, mut loca, mut xm): (Vec<u8>, Vec<u8>, Vec<i16>) = (vec![], vec![], vec![]);
    for g in 0..n {
        loca.extend((o.len() as u32).to_be_bytes());
        let c = nc.u16()? as i16;
        let has = bm[g / 8] & (0x80 >> (g % 8)) != 0;
        if c == 0 {
            xm.push(0);
            continue;
        }
        let st = o.len();
        o.extend(c.to_be_bytes());
        if c < 0 {
            let bx = bb.take(8)?;
            xm.push(u16_(bx, 0)? as i16);
            o.extend(bx);
            let mut instr = false;
            loop {
                let f = cs.u16()?;
                o.extend(f.to_be_bytes());
                let k = 2
                    + if f & 1 != 0 { 4 } else { 2 }
                    + if f & 8 != 0 {
                        2
                    } else if f & 0x40 != 0 {
                        4
                    } else if f & 0x80 != 0 {
                        8
                    } else {
                        0
                    };
                o.extend(cs.take(k)?);
                instr |= f & 0x100 != 0;
                if f & 0x20 == 0 {
                    break;
                }
            }
            if instr {
                let k = gl.n255()?;
                o.extend(k.to_be_bytes());
                o.extend(ins.take(k as usize)?);
            }
        } else {
            let mut ends = vec![];
            let mut tot = 0usize;
            for _ in 0..c {
                tot += np.n255()? as usize;
                ends.push((tot.checked_sub(1)?) as u16);
            }
            let (mut x, mut y) = (0i32, 0i32);
            let mut pts = Vec::with_capacity(tot);
            for _ in 0..tot {
                let f = fl.u8()?;
                let on = f & 128 == 0;
                let f = (f & 127) as i32;
                let sg = |f: i32, v: i32| if f & 1 != 0 { v } else { -v };
                let mut b = || gl.u8().map(|v| v as i32);
                let (dx, dy) = if f < 10 {
                    (0, sg(f, ((f & 14) << 7) + b()?))
                } else if f < 20 {
                    (sg(f, (((f - 10) & 14) << 7) + b()?), 0)
                } else if f < 84 {
                    let k = f - 20;
                    let v = b()?;
                    (sg(f, 1 + (k & 0x30) + (v >> 4)), sg(f >> 1, 1 + ((k & 12) << 2) + (v & 15)))
                } else if f < 120 {
                    let k = f - 84;
                    let (p, q) = (b()?, b()?);
                    (sg(f, 1 + ((k / 12) << 8) + p), sg(f >> 1, 1 + (((k % 12) >> 2) << 8) + q))
                } else if f < 124 {
                    let (p, q, r) = (b()?, b()?, b()?);
                    (sg(f, (p << 4) + (q >> 4)), sg(f >> 1, ((q & 15) << 8) + r))
                } else {
                    let (p, q, r, s) = (b()?, b()?, b()?, b()?);
                    (sg(f, (p << 8) + q), sg(f >> 1, (r << 8) + s))
                };
                x += dx;
                y += dy;
                pts.push((x, y, on));
            }
            let il = gl.n255()?;
            if has {
                let bx = bb.take(8)?;
                xm.push(u16_(bx, 0)? as i16);
                o.extend(bx);
            } else {
                let f = |i: fn(&(i32, i32, bool)) -> i32, mx: bool| -> i16 {
                    let it = pts.iter().map(i);
                    (if mx { it.max() } else { it.min() }).unwrap_or(0) as i16
                };
                let v = [f(|p| p.0, false), f(|p| p.1, false), f(|p| p.0, true), f(|p| p.1, true)];
                xm.push(v[0]);
                for k in v {
                    o.extend(k.to_be_bytes());
                }
            }
            for e in ends {
                o.extend(e.to_be_bytes());
            }
            o.extend(il.to_be_bytes());
            o.extend(ins.take(il as usize)?);
            let ov = overlap.get(g / 8).is_some_and(|b| b & (0x80 >> (g % 8)) != 0);
            let (mut fx, mut xs, mut ys) = (vec![], vec![], vec![]);
            let (mut px, mut py) = (0, 0);
            for (i, (x, y, on)) in pts.iter().enumerate() {
                let mut f = *on as u8 | if i == 0 && ov { 0x40 } else { 0 };
                let mut enc = |d: i32, short: u8, same: u8, v: &mut Vec<u8>| {
                    if d == 0 {
                        f |= same;
                    } else if d.abs() < 256 {
                        f |= short | if d > 0 { same } else { 0 };
                        v.push(d.unsigned_abs() as u8);
                    } else {
                        v.extend((d as i16).to_be_bytes());
                    }
                };
                enc(x - px, 2, 16, &mut xs);
                enc(y - py, 4, 32, &mut ys);
                fx.push(f);
                px = *x;
                py = *y;
            }
            o.extend(fx);
            o.extend(xs);
            o.extend(ys);
        }
        while (o.len() - st) % 4 != 0 {
            o.push(0);
        }
    }
    loca.extend((o.len() as u32).to_be_bytes());
    Some((o, loca, xm))
}
