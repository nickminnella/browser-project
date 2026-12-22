//! Unicode character data for regular expressions: properties and case
//! folding. `data/unicode.mjs` writes the file and says where it is from.
use std::sync::OnceLock;

static DATA: &[u8] = include_bytes!("../data/unicode.bin");

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Binary,
    Category,
    Script,
    /// Only for the scripts for which it is not the same as `Script`.
    ScriptExtensions,
    Strings,
    Fold,
}
struct Reader(&'static [u8]);
impl Reader {
    fn byte(&mut self) -> usize {
        let b = self.0[0];
        self.0 = &self.0[1..];
        b as usize
    }
    fn int(&mut self) -> u32 {
        let (mut n, mut shift) = (0, 0);
        loop {
            let b = self.byte() as u32;
            n |= (b & 127) << shift;
            if b < 128 {
                return n;
            }
            shift += 7;
        }
    }
    fn take(&mut self, n: usize) -> &'static [u8] {
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }
    fn ranges(mut self) -> Vec<(u32, u32)> {
        let (mut v, mut c) = (vec![], 0);
        while !self.0.is_empty() {
            let a = c + self.int();
            let b = a + self.int();
            v.push((a, b));
            c = b + 1;
        }
        v
    }
}
/// Integers that may be negative are stored with the sign in the lowest bit.
fn signed(n: u32) -> i32 {
    (n >> 1) as i32 ^ -((n & 1) as i32)
}
fn table(kind: Kind, name: &str) -> Option<Reader> {
    let mut r = Reader(DATA);
    while !r.0.is_empty() {
        let mut found = r.byte() == kind as usize;
        let mut named = false;
        for _ in 0..r.byte() {
            let n = r.byte();
            named |= r.take(n) == name.as_bytes();
        }
        found &= named;
        let n = r.int() as usize;
        let d = r.take(n);
        if found {
            return Some(Reader(d));
        }
    }
    None
}
/// Characters with a property, in order.
pub fn ranges(kind: Kind, name: &str) -> Option<Vec<(u32, u32)>> {
    Some(table(kind, name)?.ranges())
}
/// Members of a property of strings: single characters, then the longer ones.
pub fn strings(name: &str) -> Option<(Vec<(u32, u32)>, Vec<Vec<u32>>)> {
    let mut r = table(Kind::Strings, name)?;
    let n = r.int() as usize;
    let one = Reader(r.take(n)).ranges();
    let mut v: Vec<Vec<u32>> = vec![];
    while !r.0.is_empty() {
        let shared = r.byte();
        let mut s = v.last().map_or(vec![], |l| l[..shared].to_vec());
        for _ in 0..r.byte() {
            s.push(match r.int() {
                0 => 0xFE0F,
                1 => 0x200D,
                n => (0x1F500 + signed(n - 2)) as u32,
            });
        }
        v.push(s);
    }
    Some((one, v))
}
/// Characters that `canon` changes, with what it makes of them, in order.
pub fn folds(uni: bool) -> &'static [(u32, u32)] {
    static FOLD: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    static UPPER: OnceLock<Vec<(u32, u32)>> = OnceLock::new();
    if uni {
        return FOLD.get_or_init(|| {
            let mut r = table(Kind::Fold, "fold").unwrap();
            let (mut v, mut c) = (vec![], 0);
            while !r.0.is_empty() {
                c += r.int();
                let n = r.int();
                let d = signed(r.int());
                for i in 0..n / 2 {
                    c += if i > 0 { n % 2 + 1 } else { 0 };
                    v.push((c, (c as i32 + d) as u32));
                }
            }
            v.shrink_to_fit();
            v
        });
    }
    UPPER.get_or_init(|| {
        let mut v: Vec<_> = (0..0xFFFF)
            .filter_map(|c| {
                let mut u = char::from_u32(c)?.to_uppercase();
                let k = u.next()? as u32;
                (u.next().is_none() && k != c && (k >= 128 || c < 128)).then_some((c, k))
            })
            .collect();
        v.shrink_to_fit();
        v
    })
}
/// The character that stands for `c` when case is ignored.
#[inline]
pub fn canon(c: u32, uni: bool) -> u32 {
    if c < 128 {
        return match c {
            65..=90 if uni => c + 32,
            97..=122 if !uni => c - 32,
            _ => c,
        };
    }
    let l = folds(uni);
    l.binary_search_by_key(&c, |x| x.0).map_or(c, |i| l[i].1)
}
