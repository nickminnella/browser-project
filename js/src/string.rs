//! Strings (Latin-1 / UTF-16 / ropes), symbols, atoms and property keys.
use crate::gc::*;
use crate::value::*;

pub enum SData {
    L(Box<[u8]>),
    W(Box<[u16]>),
    Rope(Str, Str),
}
pub struct JsStr {
    data: SData,
    len: u32,
    /// Interned property key for this string, or 0.
    pub key: PropKey,
}

#[derive(Clone, Copy)]
pub enum View<'a> {
    L(&'a [u8]),
    W(&'a [u16]),
}
impl<'a> View<'a> {
    #[inline(always)]
    pub fn len(self) -> usize {
        match self {
            View::L(a) => a.len(),
            View::W(a) => a.len(),
        }
    }
    #[inline(always)]
    pub fn at(self, i: usize) -> u16 {
        match self {
            View::L(a) => a[i] as u16,
            View::W(a) => a[i],
        }
    }
    pub fn iter(self) -> impl DoubleEndedIterator<Item = u16> + ExactSizeIterator + 'a {
        (0..self.len()).map(move |i| self.at(i))
    }
    pub fn slice(self, a: usize, b: usize) -> View<'a> {
        match self {
            View::L(s) => View::L(&s[a..b]),
            View::W(s) => View::W(&s[a..b]),
        }
    }
    pub fn eq(self, o: View) -> bool {
        match (self, o) {
            (View::L(a), View::L(b)) => a == b,
            (View::W(a), View::W(b)) => a == b,
            _ => self.len() == o.len() && self.iter().eq(o.iter()),
        }
    }
    pub fn cmp(self, o: View) -> std::cmp::Ordering {
        match (self, o) {
            (View::L(a), View::L(b)) => a.cmp(b),
            _ => self.iter().cmp(o.iter()),
        }
    }
    pub fn hash(self) -> u32 {
        let mut h = 0x811C_9DC5u32;
        match self {
            View::L(a) => {
                for c in a {
                    h = (h ^ *c as u32).wrapping_mul(0x0100_0193);
                }
            }
            View::W(a) => {
                for c in a {
                    h = (h ^ *c as u32).wrapping_mul(0x0100_0193);
                }
            }
        }
        h ^ h >> 15
    }
    pub fn find(self, n: View, from: usize) -> Option<usize> {
        let (l, m) = (self.len(), n.len());
        if m == 0 {
            return if from <= l { Some(from) } else { None };
        }
        if m > l {
            return None;
        }
        let c0 = n.at(0);
        let mut i = from;
        while i + m <= l {
            if self.at(i) == c0 && (1..m).all(|j| self.at(i + j) == n.at(j)) {
                return Some(i);
            }
            i += 1;
        }
        None
    }
    pub fn rfind(self, n: View, from: usize) -> Option<usize> {
        let (l, m) = (self.len(), n.len());
        if m > l {
            return None;
        }
        let mut i = from.min(l - m) + 1;
        while i > 0 {
            i -= 1;
            if (0..m).all(|j| self.at(i + j) == n.at(j)) {
                return Some(i);
            }
        }
        None
    }
    pub fn to_rust(self) -> String {
        match self {
            View::L(a) => {
                if a.is_ascii() {
                    unsafe { String::from_utf8_unchecked(a.to_vec()) }
                } else {
                    a.iter().map(|c| *c as char).collect()
                }
            }
            View::W(a) => String::from_utf16_lossy(a),
        }
    }
    /// Source text, in which U+10F800 and after stand for lone surrogates. Also
    /// says whether there are any.
    pub fn to_source(self) -> (String, bool) {
        let View::W(a) = self else { return (self.to_rust(), false) };
        let mut lone = false;
        let t = char::decode_utf16(a.iter().copied())
            .map(|c| {
                c.unwrap_or_else(|e| {
                    lone = true;
                    char::from_u32(e.unpaired_surrogate() as u32 - 0xD800 + LONE).unwrap()
                })
            })
            .collect();
        (t, lone)
    }
    /// Code point at `i` and the number of units it spans.
    pub fn cp(self, i: usize) -> (u32, usize) {
        let c = self.at(i) as u32;
        if c & 0xFC00 == 0xD800 && i + 1 < self.len() {
            let d = self.at(i + 1) as u32;
            if d & 0xFC00 == 0xDC00 {
                return (0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00), 2);
            }
        }
        (c, 1)
    }
}

impl JsStr {
    pub fn latin1(b: Vec<u8>) -> JsStr {
        JsStr { len: b.len() as u32, data: SData::L(b.into()), key: PropKey::NONE }
    }
    pub fn wide(b: Vec<u16>) -> JsStr {
        if b.iter().all(|c| *c < 256) {
            return JsStr::latin1(b.iter().map(|c| *c as u8).collect());
        }
        JsStr { len: b.len() as u32, data: SData::W(b.into()), key: PropKey::NONE }
    }
    pub fn from_rust(s: &str) -> JsStr {
        if s.is_ascii() {
            return JsStr::latin1(s.as_bytes().to_vec());
        }
        JsStr::wide(s.encode_utf16().collect())
    }
    pub fn from_view(v: View) -> JsStr {
        match v {
            View::L(a) => JsStr::latin1(a.to_vec()),
            View::W(a) => JsStr::wide(a.to_vec()),
        }
    }
    pub fn rope(a: Str, b: Str) -> JsStr {
        JsStr { len: a.len + b.len, data: SData::Rope(a, b), key: PropKey::NONE }
    }
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len as usize
    }
}
impl Str {
    #[inline(always)]
    pub fn view<'a>(self) -> View<'a> {
        let me: &'a JsStr = unsafe { &*(&*self as *const JsStr) };
        match &me.data {
            SData::L(a) => View::L(a),
            SData::W(a) => View::W(a),
            SData::Rope(..) => {
                self.flatten();
                self.view()
            }
        }
    }
    #[cold]
    fn flatten(self) {
        let mut wide = false;
        let mut leaves: Vec<Str> = vec![];
        let mut st = vec![self];
        while let Some(s) = st.pop() {
            match &s.data {
                SData::Rope(a, b) => {
                    st.push(*b);
                    st.push(*a);
                }
                SData::W(_) => {
                    wide = true;
                    leaves.push(s);
                }
                SData::L(_) => leaves.push(s),
            }
        }
        let n = self.len as usize;
        self.m().data = if wide {
            let mut o: Vec<u16> = Vec::with_capacity(n);
            for l in leaves {
                match l.view() {
                    View::L(a) => o.extend(a.iter().map(|c| *c as u16)),
                    View::W(a) => o.extend_from_slice(a),
                }
            }
            SData::W(o.into())
        } else {
            let mut o: Vec<u8> = Vec::with_capacity(n);
            for l in leaves {
                if let View::L(a) = l.view() {
                    o.extend_from_slice(a)
                }
            }
            SData::L(o.into())
        };
    }
    pub fn to_rust(self) -> String {
        self.view().to_rust()
    }
    pub fn at(self, i: usize) -> u16 {
        self.view().at(i)
    }
    pub fn eq_str(self, o: Str) -> bool {
        self == o || self.len == o.len && self.view().eq(o.view())
    }
}
const LONE: u32 = 0x10F800;
/// Puts back the lone surrogates that `View::to_source` replaced.
pub fn restore_lone(a: &mut Vec<u16>) {
    let mut n = 0;
    let mut i = 0;
    while i < a.len() {
        let (c, k) = View::W(a).cp(i);
        a[n] = a[i];
        if c >= LONE {
            a[n] = (c - LONE + 0xD800) as u16;
        } else if k == 2 {
            n += 1;
            a[n] = a[i + 1];
        }
        n += 1;
        i += k;
    }
    a.truncate(n);
}
impl Cell for JsStr {
    const KIND: u8 = K_STR;
    fn trace(&self, m: &mut Marker) {
        if let SData::Rope(a, b) = &self.data {
            m.gc(*a);
            m.gc(*b);
        }
    }
    fn extra(&self) -> usize {
        match &self.data {
            SData::L(a) => a.len(),
            SData::W(a) => a.len() * 2,
            _ => 0,
        }
    }
}

pub struct Symbol {
    pub desc: Option<Str>,
    pub key: PropKey,
    pub private: bool,
    pub registered: bool,
}
impl Cell for Symbol {
    const KIND: u8 = K_SYM;
    fn trace(&self, m: &mut Marker) {
        m.opt(self.desc);
    }
}

/// A property key: an array index (high bit set) or an atom number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PropKey(pub u32);
pub type Atom = PropKey;
impl PropKey {
    pub const NONE: PropKey = PropKey(0);
    #[inline(always)]
    pub fn index(i: u32) -> PropKey {
        PropKey(i | 0x8000_0000)
    }
    #[inline(always)]
    pub fn is_index(self) -> bool {
        self.0 & 0x8000_0000 != 0
    }
    #[inline(always)]
    pub fn idx(self) -> usize {
        (self.0 & 0x7FFF_FFFF) as usize
    }
}

/// Atom table. Atoms are permanent; keys hash by content.
pub struct Atoms {
    pub vals: Vec<Value>,
    index: Vec<u32>,
    strings: usize,
}
impl Atoms {
    pub fn new() -> Atoms {
        Atoms { vals: vec![Value::UNDEF], index: vec![0; 2048], strings: 0 }
    }
    fn slot(&self, v: View) -> (usize, u32) {
        let mask = self.index.len() - 1;
        let mut i = v.hash() as usize & mask;
        loop {
            let a = self.index[i];
            if a == 0 || self.vals[a as usize].as_str().view().eq(v) {
                return (i, a);
            }
            i = i + 1 & mask;
        }
    }
    pub fn lookup(&self, v: View) -> Option<Atom> {
        let (_, a) = self.slot(v);
        if a == 0 {
            None
        } else {
            Some(PropKey(a))
        }
    }
    pub fn intern(&mut self, heap: &mut Heap, v: View, s: Option<Str>) -> Atom {
        let (i, a) = self.slot(v);
        if a != 0 {
            if let Some(s) = s {
                if array_index(v).is_none() {
                    s.m().key = PropKey(a);
                }
            }
            return PropKey(a);
        }
        let id = self.vals.len() as u32;
        let _keep = crate::alloc::brief(false);
        let s = s.unwrap_or_else(|| heap.alloc(JsStr::from_view(v)));
        // Canonical indices resolve to index keys, never to atoms.
        s.m().key = if array_index(v).is_some() { PropKey::NONE } else { PropKey(id) };
        self.vals.push(Value::str(s));
        self.index[i] = id;
        self.strings += 1;
        if self.strings * 2 > self.index.len() {
            let n = self.index.len() * 2;
            let old = std::mem::replace(&mut self.index, vec![0; n]);
            for a in old {
                if a != 0 {
                    let (i, _) = self.slot(self.vals[a as usize].as_str().view());
                    self.index[i] = a;
                }
            }
        }
        PropKey(id)
    }
    pub fn symbol(&mut self, heap: &mut Heap, desc: Option<Str>, private: bool) -> Sym {
        let key = PropKey(self.vals.len() as u32);
        let s = heap.alloc(Symbol { desc, key, private, registered: false });
        self.vals.push(Value::sym(s));
        key.0.checked_shl(1).expect("too many atoms");
        s
    }
}
pub fn array_index(v: View) -> Option<u32> {
    full_index(v).filter(|i| *i < 0x7FFF_FFFF)
}
/// Any array index, also one that is too large for `PropKey::index`.
pub fn full_index(v: View) -> Option<u32> {
    let n = v.len();
    if n == 0 || n > 10 {
        return None;
    }
    let c = v.at(0);
    if c == 48 {
        return if n == 1 { Some(0) } else { None };
    }
    let mut r = 0u64;
    for c in v.iter() {
        if !(48..58).contains(&c) {
            return None;
        }
        r = r * 10 + (c - 48) as u64;
    }
    u32::try_from(r).ok().filter(|i| *i != u32::MAX)
}

macro_rules! atoms {
    ($($id:ident $s:expr),* $(,)?) => {
        #[allow(non_camel_case_types, dead_code)] #[repr(u32)] enum A { _none, $($id),* }
        /// Well-known atoms.
        #[allow(non_upper_case_globals, dead_code)]
        pub mod a { use super::{A, PropKey}; $(pub const $id: PropKey = PropKey(A::$id as u32);)* }
        pub const ATOM_NAMES: &[&str] = &[$($s),*];
    };
}
atoms! {
    length "length", name "name", prototype "prototype", constructor "constructor", this_ "%this", nt "%nt", func "%fn", arguments "arguments", eval "eval",
    undefined "undefined", value "value", writable "writable", enumerable "enumerable", configurable "configurable", get "get", set "set", next "next", done "done", return_ "return", throw "throw",
    to_string "toString", value_of "valueOf", to_json "toJSON", message "message", stack "stack", cause "cause", errors "errors", index "index", input "input", groups "groups", indices "indices", last_index "lastIndex",
    flags "flags", source "source", exec "exec", then "then", resolve "resolve", callee "callee", raw "raw", proto "__proto__", async_ "async", of "of", let_ "let", static_ "static", await_ "await", yield_ "yield", as_ "as", from "from",
    target "target", meta "meta", default "default", star "*", empty "", evalvars "%evalvars", use_strict "use strict", global "global", ignore_case "ignoreCase", multiline "multiline", dot_all "dotAll", unicode "unicode", unicode_sets "unicodeSets", sticky "sticky", has_indices "hasIndices",
    apply "apply", construct "construct", define_property "defineProperty", delete_property "deleteProperty", get_own_pd "getOwnPropertyDescriptor", get_proto_of "getPrototypeOf", has "has", is_extensible "isExtensible", own_keys "ownKeys", prevent_ext "preventExtensions", set_proto_of "setPrototypeOf",
    join "join", keys "keys", add "add", size "size", proxy "proxy", revoke "revoke", promise "promise", reject "reject", status "status", reason "reason", fulfilled "fulfilled", rejected "rejected", max_byte_length "maxByteLength", concat "concat", anon "anonymous", fields "%fields", url "url", accessor "accessor", object "object", function "function", number "number", string "string", boolean "boolean", symbol "symbol", bigint "bigint", null "null", true_ "true", false_ "false", async_dispose "asyncDispose", brand "%brand", locale "locale", error "error", suppressed "suppressed", with "with", type_ "type", computed "%computed", module_ns "Module", using "using", defer "defer", init "init", class_name "%class",
}
