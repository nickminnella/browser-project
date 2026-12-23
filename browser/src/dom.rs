//! The document tree: an arena of small nodes addressed by index.
use crate::css::Style;
use js::value::Obj;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

/// A quick hash for keys that pages cannot choose freely: numbers of names and
/// nodes, and addresses.
#[derive(Default, Clone, Copy)]
pub struct Quick(u64);
impl Quick {
    #[inline]
    fn mix(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}
impl Hasher for Quick {
    fn write(&mut self, b: &[u8]) {
        b.iter().for_each(|b| self.mix(*b as u64));
    }
    fn write_u8(&mut self, v: u8) {
        self.mix(v as u64);
    }
    fn write_u32(&mut self, v: u32) {
        self.mix(v as u64);
    }
    fn write_u64(&mut self, v: u64) {
        self.mix(v);
    }
    fn write_usize(&mut self, v: usize) {
        self.mix(v as u64);
    }
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}
pub type QuickMap<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

/// An interned lower-case-preserving name (tag, attribute, class, CSS ident).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Name(pub u32);
struct Interner {
    map: HashMap<&'static str, u32>,
    list: Vec<&'static str>,
    /// Names of elements the page reacts to when they appear, change or leave.
    live: Vec<bool>,
}
thread_local! { static NAMES: RefCell<Interner> = RefCell::new(Interner {
    map: [("id", 0), ("class", 1), ("style", 2)].into(),
    list: vec!["id", "class", "style"],
    live: vec![false, false, true],
}); }
impl Name {
    // These come first in every list of names; see `NAMES`.
    pub const ID: Name = Name(0);
    pub const CLASS: Name = Name(1);
    pub const STYLE: Name = Name(2);
    pub fn new(s: &str) -> Name {
        NAMES.with(|n| {
            let mut n = n.borrow_mut();
            if let Some(i) = n.map.get(s) {
                return Name(*i);
            }
            let k: &'static str = Box::leak(s.into());
            let i = n.list.len() as u32;
            n.list.push(k);
            n.live.push(
                k.contains('-')
                    || matches!(
                        k,
                        "script"
                            | "style"
                            | "link"
                            | "img"
                            | "iframe"
                            | "input"
                            | "base"
                            | "meta"
                            | "title"
                            | "source"
                            | "image"
                            | "video"
                            | "audio"
                            | "object"
                            | "embed"
                    ),
            );
            n.map.insert(k, i);
            Name(i)
        })
    }
    fn live(self) -> bool {
        NAMES.with(|n| n.borrow().live[self.0 as usize])
    }
    pub fn s(self) -> &'static str {
        NAMES.with(|n| n.borrow().list[self.0 as usize])
    }
}
impl std::fmt::Debug for Name {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.s())
    }
}

pub type Id = u32;
pub const NONE: Id = 0;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ns {
    Html,
    Svg,
    Math,
}
/// Rarely needed per-element state.
#[derive(Default)]
pub struct Extra {
    /// Current value of a form control once it differs from its attribute.
    pub value: Option<String>,
    pub checked: Option<bool>,
    pub scroll: (f32, f32),
    /// Template contents or shadow root.
    pub content: Id,
    pub shadow: Id,
    pub image: Option<Rc<crate::image::Image>>,
    pub canvas: Option<Box<crate::canvas::Canvas>>,
    pub gl: Option<Box<std::cell::RefCell<crate::gl::Gl>>>,
    pub caret: (usize, usize),
    pub started: bool,
    pub indeterminate: bool,
    /// A custom element whose constructor has run.
    pub custom: bool,
    /// Scripts: may run out of order. Dialogs: shown modally.
    pub flag: bool,
    pub closed_shadow: bool,
    pub result: String,
    pub media: Option<Box<crate::player::Playing>>,
}
pub struct Elem {
    pub tag: Name,
    pub ns: Ns,
    pub attrs: Vec<(Name, Box<str>)>,
    pub style: Option<Rc<Style>>,
    pub extra: Option<Box<Extra>>,
}
pub enum Data {
    Free,
    Document,
    Doctype(Box<(String, String, String)>),
    Element(Box<Elem>),
    Text(String),
    Comment(String),
    /// Document fragment, or the shadow root or template contents of a host.
    Fragment(Id),
}
/// Something the page has to react to after the tree changed.
#[derive(Debug)]
pub enum Log {
    In(Id),
    Out(Id),
    Attr(Id, Name, Option<String>),
    Text(Id),
}
pub struct Node {
    pub parent: Id,
    pub first: Id,
    pub last: Id,
    pub prev: Id,
    pub next: Id,
    pub data: Data,
    pub wrap: Option<Obj>,
}

pub struct Dom {
    pub nodes: Vec<Node>,
    free: Vec<Id>,
    /// Bumped by every change; layout and live collections compare it.
    pub version: u64,
    pub style_version: u64,
    pub focus: Id,
    /// Whether focus should be shown (:focus-visible).
    pub focus_ring: bool,
    pub hover: Id,
    pub active: Id,
    /// Every element that has an id, and perhaps some that had it once.
    ids: QuickMap<Name, Vec<Id>>,
    pub quirks: bool,
    /// Places among siblings: from the start, the same counting only elements
    /// of that type, and both from the end. Holds for one version.
    places: RefCell<(u64, QuickMap<Id, [u32; 4]>)>,
    pub target: Option<String>,
    /// Mutation records for observers, only collected when one exists.
    pub observed: bool,
    pub records: Vec<Record>,
    pub log: Vec<Log>,
}
pub struct Record {
    pub kind: u8,
    pub target: Id,
    pub added: Vec<Id>,
    pub removed: Vec<Id>,
    pub prev: Id,
    pub next: Id,
    pub attr: Option<Name>,
    pub old: Option<String>,
}
pub const DOC: Id = 1;

pub fn is_void(t: &str) -> bool {
    matches!(
        t,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "source"
            | "track"
            | "wbr"
            | "param"
            | "basefont"
            | "bgsound"
            | "frame"
            | "keygen"
    )
}

impl Dom {
    pub fn new() -> Dom {
        let mut d = Dom {
            nodes: vec![],
            free: vec![],
            version: 1,
            style_version: 1,
            focus: NONE,
            focus_ring: false,
            hover: NONE,
            active: NONE,
            ids: Default::default(),
            places: Default::default(),
            quirks: false,
            target: None,
            observed: false,
            records: vec![],
            log: vec![],
        };
        d.alloc(Data::Free);
        d.alloc(Data::Document);
        d
    }
    pub fn alloc(&mut self, data: Data) -> Id {
        let n = Node { parent: 0, first: 0, last: 0, prev: 0, next: 0, data, wrap: None };
        if let Some(i) = self.free.pop() {
            self.nodes[i as usize] = n;
            return i;
        }
        self.nodes.push(n);
        self.nodes.len() as Id - 1
    }
    #[inline]
    pub fn n(&self, i: Id) -> &Node {
        &self.nodes[i as usize]
    }
    #[inline]
    pub fn m(&mut self, i: Id) -> &mut Node {
        &mut self.nodes[i as usize]
    }
    pub fn elem(&self, i: Id) -> Option<&Elem> {
        if let Data::Element(e) = &self.nodes[i as usize].data {
            Some(e)
        } else {
            None
        }
    }
    pub fn elem_mut(&mut self, i: Id) -> Option<&mut Elem> {
        if let Data::Element(e) = &mut self.nodes[i as usize].data {
            Some(e)
        } else {
            None
        }
    }
    /// Tag name, or "" for anything that is not an element.
    pub fn tag(&self, i: Id) -> &'static str {
        self.elem(i).map_or("", |e| e.tag.s())
    }
    pub fn is_html(&self, i: Id, t: &str) -> bool {
        self.elem(i).is_some_and(|e| e.ns == Ns::Html && e.tag.s() == t)
    }
    pub fn create(&mut self, tag: &str) -> Id {
        self.create_ns(Name::new(tag), Ns::Html, vec![])
    }
    pub fn create_ns(&mut self, tag: Name, ns: Ns, attrs: Vec<(Name, Box<str>)>) -> Id {
        let id = attrs.iter().find(|a| a.0 == Name::ID).map(|a| Name::new(&a.1));
        let i = self.alloc(Data::Element(Box::new(Elem { tag, ns, attrs, style: None, extra: None })));
        if let Some(n) = id {
            self.named(n, i);
        }
        if ns == Ns::Html && tag.s() == "template" {
            let c = self.alloc(Data::Fragment(i));
            self.extra(i).content = c;
        }
        i
    }
    pub fn text(&mut self, s: &str) -> Id {
        self.alloc(Data::Text(s.into()))
    }
    pub fn extra(&mut self, i: Id) -> &mut Extra {
        match &mut self.nodes[i as usize].data {
            Data::Element(e) => e.extra.get_or_insert_with(Default::default),
            _ => panic!("not an element"),
        }
    }
    pub fn ex(&self, i: Id) -> Option<&Extra> {
        self.elem(i)?.extra.as_deref()
    }
    pub fn attr(&self, i: Id, n: &str) -> Option<&str> {
        self.elem(i)?.attrs.iter().find(|a| a.0.s() == n).map(|a| &*a.1)
    }
    #[inline]
    pub fn attr_n(&self, i: Id, n: Name) -> Option<&str> {
        self.elem(i)?.attrs.iter().find(|a| a.0 == n).map(|a| &*a.1)
    }
    /// An element got an id.
    fn named(&mut self, n: Name, i: Id) {
        let v = self.ids.entry(n).or_default();
        if !v.contains(&i) {
            v.push(i);
        }
    }
    pub fn set_attr(&mut self, i: Id, n: &str, v: &str) {
        let n = Name::new(n);
        let old = self.attr_n(i, n).map(String::from);
        let Some(e) = self.elem_mut(i) else { return };
        match e.attrs.iter_mut().find(|a| a.0 == n) {
            Some(a) => {
                if *a.1 == *v && !matches!(n.s(), "src" | "href") {
                    if self.observed {
                        self.record(Record {
                            kind: 1,
                            target: i,
                            added: vec![],
                            removed: vec![],
                            prev: 0,
                            next: 0,
                            attr: Some(n),
                            old,
                        });
                    }
                    return;
                }
                a.1 = v.into();
            }
            None => e.attrs.push((n, v.into())),
        }
        if n == Name::ID {
            self.named(Name::new(v), i);
        }
        self.version += 1;
        self.style_version += 1;
        self.attr_log(i, n, &old);
        if self.observed {
            self.record(Record {
                kind: 1,
                target: i,
                added: vec![],
                removed: vec![],
                prev: 0,
                next: 0,
                attr: Some(n),
                old,
            });
        }
    }
    fn attr_log(&mut self, i: Id, n: Name, old: &Option<String>) {
        if self.elem(i).is_some_and(|e| e.tag.live() || e.attrs.iter().any(|a| a.0.s() == "is")) {
            self.log.push(Log::Attr(i, n, old.clone()));
        }
    }
    /// Notes every element of interest in a subtree that became (dis)connected.
    fn tree_log(&mut self, i: Id, out: bool) {
        if self.elem(i).is_none() {
            return;
        }
        let mut v = vec![];
        self.find_live(i, &mut v);
        if v.is_empty() || !self.connected(i) {
            return;
        }
        for k in v {
            self.log.push(if out { Log::Out(k) } else { Log::In(k) });
        }
    }
    fn find_live(&self, i: Id, v: &mut Vec<Id>) {
        let mut k = i;
        while k != 0 {
            if let Some(e) = self.elem(k) {
                if e.tag.live() || e.attrs.iter().any(|a| a.0.s() == "is") {
                    v.push(k);
                }
                if let Some(x) = &e.extra {
                    if x.shadow != 0 {
                        for c in self.kids(x.shadow) {
                            self.find_live(c, v);
                        }
                    }
                }
            }
            k = self.next_in(i, k);
        }
    }
    pub fn remove_attr(&mut self, i: Id, n: &str) {
        let n = Name::new(n);
        let old = self.attr_n(i, n).map(String::from);
        if old.is_none() {
            return;
        }
        if let Some(e) = self.elem_mut(i) {
            e.attrs.retain(|a| a.0 != n);
        }
        self.version += 1;
        self.style_version += 1;
        self.attr_log(i, n, &old);
        if self.observed {
            self.record(Record {
                kind: 1,
                target: i,
                added: vec![],
                removed: vec![],
                prev: 0,
                next: 0,
                attr: Some(n),
                old,
            });
        }
    }
    pub fn set_text(&mut self, i: Id, s: &str) {
        let old = match &mut self.m(i).data {
            Data::Text(t) | Data::Comment(t) => std::mem::replace(t, s.into()),
            _ => return,
        };
        self.version += 1;
        if self.observed {
            self.record(Record {
                kind: 2,
                target: i,
                added: vec![],
                removed: vec![],
                prev: 0,
                next: 0,
                attr: None,
                old: Some(old),
            });
        }
        let p = self.n(i).parent;
        if self.tag(p) == "style" {
            self.style_version += 1;
            self.log.push(Log::Text(p));
        }
    }
    fn record(&mut self, r: Record) {
        self.records.push(r);
    }

    // ---- tree changes ----
    pub fn detach(&mut self, i: Id) {
        let (p, a, b) = {
            let n = self.n(i);
            (n.parent, n.prev, n.next)
        };
        if p == 0 {
            return;
        }
        self.tree_log(i, true);
        if self.tag(p) == "style" {
            self.log.push(Log::Text(p));
        }
        if a != 0 {
            self.m(a).next = b;
        } else {
            self.m(p).first = b;
        }
        if b != 0 {
            self.m(b).prev = a;
        } else {
            self.m(p).last = a;
        }
        let n = self.m(i);
        n.parent = 0;
        n.prev = 0;
        n.next = 0;
        self.version += 1;
        self.style_version += 1;
        for f in [self.focus, self.hover, self.active] {
            if f != 0 && (f == i || self.contains(i, f)) {
                if self.focus == f {
                    self.focus = 0;
                }
                if self.hover == f {
                    self.hover = 0;
                }
                if self.active == f {
                    self.active = 0;
                }
            }
        }
        if self.observed {
            self.record(Record {
                kind: 0,
                target: p,
                added: vec![],
                removed: vec![i],
                prev: a,
                next: b,
                attr: None,
                old: None,
            });
        }
    }
    /// Inserts `i` (a fragment inserts its children) before `before`, or last.
    pub fn insert(&mut self, p: Id, i: Id, before: Id) {
        if let Data::Fragment(_) = self.n(i).data {
            let kids: Vec<Id> = self.kids(i).collect();
            let obs = std::mem::replace(&mut self.observed, false);
            for k in &kids {
                self.detach(*k);
                self.insert(p, *k, before);
            }
            self.observed = obs;
            if obs && !kids.is_empty() {
                let (a, b) = (self.n(kids[0]).prev, before);
                self.record(Record {
                    kind: 0,
                    target: p,
                    added: kids,
                    removed: vec![],
                    prev: a,
                    next: b,
                    attr: None,
                    old: None,
                });
            }
            return;
        }
        if i == before {
            return;
        }
        self.detach(i);
        let a = if before != 0 { self.n(before).prev } else { self.n(p).last };
        {
            let n = self.m(i);
            n.parent = p;
            n.prev = a;
            n.next = before;
        }
        if a != 0 {
            self.m(a).next = i;
        } else {
            self.m(p).first = i;
        }
        if before != 0 {
            self.m(before).prev = i;
        } else {
            self.m(p).last = i;
        }
        self.version += 1;
        self.style_version += 1;
        self.tree_log(i, false);
        if matches!(self.tag(p), "style" | "script") {
            self.log.push(Log::Text(p));
        }
        if self.observed {
            self.record(Record {
                kind: 0,
                target: p,
                added: vec![i],
                removed: vec![],
                prev: a,
                next: before,
                attr: None,
                old: None,
            });
        }
    }
    /// The place of an element among its siblings, from 1.
    pub fn place(&self, i: Id, last: bool, ty: bool) -> i32 {
        let t = self.elem(i).unwrap().tag;
        let (mut n, mut p) = (1, i);
        for _ in 0..12 {
            p = if last { self.n(p).next } else { self.n(p).prev };
            if p == 0 {
                return n;
            }
            n += self.elem(p).is_some_and(|e| !ty || e.tag == t) as i32;
        }
        // Counting again for each child of a long list takes too long.
        let mut c = self.places.borrow_mut();
        if c.0 != self.version {
            c.1.clear();
            c.0 = self.version;
        }
        let k = last as usize * 2 + ty as usize;
        if let Some(v) = c.1.get(&i) {
            return v[k] as i32;
        }
        let kids: Vec<(Id, Name)> = self.kids(self.n(i).parent).filter_map(|k| Some((k, self.elem(k)?.tag))).collect();
        let mut types: QuickMap<Name, u32> = Default::default();
        for (n, (i, t)) in kids.iter().enumerate() {
            let m = types.entry(*t).or_default();
            *m += 1;
            c.1.insert(*i, [n as u32 + 1, *m, 0, 0]);
        }
        types.clear();
        for (n, (i, t)) in kids.iter().rev().enumerate() {
            let m = types.entry(*t).or_default();
            *m += 1;
            let v = c.1.get_mut(i).unwrap();
            (v[2], v[3]) = (n as u32 + 1, *m);
        }
        c.1[&i][k] as i32
    }
    pub fn append(&mut self, p: Id, i: Id) {
        self.insert(p, i, 0)
    }
    /// Releases a detached subtree. Nodes must not have wrappers.
    pub fn release(&mut self, i: Id) {
        let mut st = vec![i];
        while let Some(i) = st.pop() {
            let mut c = self.n(i).first;
            while c != 0 {
                st.push(c);
                c = self.n(c).next;
            }
            if let Some(x) = self.ex(i) {
                for k in [x.content, x.shadow] {
                    if k != 0 {
                        st.push(k);
                    }
                }
            }
            if let Some(n) = self.attr_n(i, Name::ID).map(Name::new) {
                if let Some(v) = self.ids.get_mut(&n) {
                    v.retain(|k| *k != i);
                    if v.is_empty() {
                        self.ids.remove(&n);
                    }
                }
            }
            self.nodes[i as usize] =
                Node { parent: 0, first: 0, last: 0, prev: 0, next: 0, data: Data::Free, wrap: None };
            self.free.push(i);
        }
    }
    pub fn clone_node(&mut self, i: Id, deep: bool) -> Id {
        let d = match &self.n(i).data {
            Data::Free => Data::Free,
            Data::Document => Data::Document,
            Data::Doctype(x) => Data::Doctype(x.clone()),
            Data::Text(t) => Data::Text(t.clone()),
            Data::Comment(t) => Data::Comment(t.clone()),
            Data::Fragment(_) => Data::Fragment(0),
            Data::Element(e) => {
                let (t, n, a) = (e.tag, e.ns, e.attrs.clone());
                let (v, ck, c) = e.extra.as_ref().map_or((None, None, 0), |x| (x.value.clone(), x.checked, x.content));
                let k = self.create_ns(t, n, a);
                if v.is_some() || ck.is_some() {
                    let x = self.extra(k);
                    x.value = v;
                    x.checked = ck;
                }
                if c != 0 && deep {
                    let to = self.ex(k).map_or(0, |x| x.content);
                    self.clone_kids(c, to);
                }
                if deep {
                    self.clone_kids(i, k);
                }
                return k;
            }
        };
        let k = self.alloc(d);
        if deep {
            self.clone_kids(i, k);
        }
        k
    }
    fn clone_kids(&mut self, i: Id, to: Id) {
        let mut c = self.n(i).first;
        while c != 0 {
            let k = self.clone_node(c, true);
            self.append(to, k);
            c = self.n(c).next;
        }
    }

    // ---- queries ----
    pub fn kids(&self, i: Id) -> Kids<'_> {
        Kids { d: self, at: self.n(i).first }
    }
    pub fn kid_elems(&self, i: Id) -> impl Iterator<Item = Id> + '_ {
        self.kids(i).filter(|k| self.elem(*k).is_some())
    }
    /// Next node in tree order inside `root`.
    pub fn next_in(&self, root: Id, i: Id) -> Id {
        let n = self.n(i);
        if n.first != 0 {
            return n.first;
        }
        self.skip_in(root, i)
    }
    /// Next node in tree order after the subtree of `i`.
    pub fn skip_in(&self, root: Id, mut i: Id) -> Id {
        while i != root && i != 0 {
            let n = self.n(i);
            if n.next != 0 {
                return n.next;
            }
            i = n.parent;
        }
        0
    }
    pub fn descend(&self, root: Id) -> Desc<'_> {
        Desc { d: self, root, at: self.n(root).first }
    }
    pub fn contains(&self, a: Id, mut b: Id) -> bool {
        while b != 0 {
            if b == a {
                return true;
            }
            b = self.n(b).parent;
        }
        false
    }
    pub fn root(&self, mut i: Id) -> Id {
        while self.n(i).parent != 0 {
            i = self.n(i).parent;
        }
        i
    }
    /// Parent for styling and events across shadow boundaries.
    pub fn host_of(&self, frag: Id) -> Id {
        if let Data::Fragment(h) = self.n(frag).data {
            if self.ex(h).is_some_and(|x| x.shadow == frag) {
                return h;
            }
        }
        0
    }
    /// Root across shadow and template boundaries; what keeps a node alive.
    pub fn top(&self, i: Id) -> Id {
        let r = self.root(i);
        match self.n(r).data {
            Data::Fragment(h) if h != 0 => self.top(h),
            _ => r,
        }
    }
    pub fn connected(&self, i: Id) -> bool {
        let r = self.root(i);
        r == DOC
            || matches!(self.n(r).data, Data::Fragment(_)) && {
                let h = self.host_of(r);
                h != 0 && self.connected(h)
            }
    }
    pub fn html(&self) -> Id {
        self.kid_elems(DOC).next().unwrap_or(0)
    }
    pub fn body(&self) -> Id {
        let h = self.html();
        if h == 0 {
            return 0;
        }
        self.kids(h).find(|k| matches!(self.tag(*k), "body" | "frameset")).unwrap_or(0)
    }
    pub fn head(&self) -> Id {
        let h = self.html();
        if h == 0 {
            return 0;
        }
        self.kids(h).find(|k| self.is_html(*k, "head")).unwrap_or(0)
    }
    pub fn by_id(&mut self, s: &str) -> Id {
        if s.is_empty() {
            return 0;
        }
        let n = Name::new(s);
        let Some(v) = self.ids.get(&n) else { return 0 };
        let mut v = v.clone();
        let all = v.len();
        v.retain(|i| self.attr_n(*i, Name::ID) == Some(s));
        if v.len() < all {
            self.ids.insert(n, v.clone());
        }
        v.into_iter().filter(|i| self.root(*i) == DOC).reduce(|a, b| if self.before(a, b) { a } else { b }).unwrap_or(0)
    }
    /// Whether `a` comes before `b`; both are in the document.
    fn before(&self, a: Id, b: Id) -> bool {
        let path = |mut i: Id| {
            let mut v = vec![i];
            while self.n(i).parent != 0 {
                i = self.n(i).parent;
                v.push(i);
            }
            v
        };
        let (mut x, mut y) = (path(a), path(b));
        let above = x.len() <= y.len();
        while let (Some(p), Some(q)) = (x.pop(), y.pop()) {
            if p != q {
                let mut k = p;
                while k != 0 && k != q {
                    k = self.n(k).next;
                }
                return k == q;
            }
        }
        // One contains the other.
        above
    }
    pub fn text_of(&self, i: Id) -> String {
        let mut o = String::new();
        match &self.n(i).data {
            Data::Text(t) | Data::Comment(t) => return t.clone(),
            _ => {}
        }
        for k in self.descend(i) {
            if let Data::Text(t) = &self.n(k).data {
                o.push_str(t);
            }
        }
        o
    }
    pub fn has_class(&self, i: Id, c: &str) -> bool {
        self.attr(i, "class").is_some_and(|v| v.split_ascii_whitespace().any(|x| x == c))
    }
    /// The value a form control currently has.
    pub fn value(&self, i: Id) -> String {
        if let Some(v) = self.ex(i).and_then(|x| x.value.clone()) {
            return v;
        }
        match self.tag(i) {
            "textarea" => self.text_of(i),
            "select" => {
                let o = self.selected(i);
                if o == 0 {
                    String::new()
                } else {
                    self.value(o)
                }
            }
            "option" => self
                .attr(i, "value")
                .map(String::from)
                .unwrap_or_else(|| self.text_of(i).split_ascii_whitespace().collect::<Vec<_>>().join(" ")),
            "input" => self.attr(i, "value").map(String::from).unwrap_or_else(|| {
                if matches!(self.attr(i, "type"), Some("checkbox" | "radio")) {
                    "on".into()
                } else if self.attr(i, "type") == Some("range") {
                    "50".into()
                } else if self.attr(i, "type") == Some("color") {
                    "#000000".into()
                } else {
                    String::new()
                }
            }),
            _ => self.attr(i, "value").unwrap_or("").into(),
        }
    }
    pub fn checked(&self, i: Id) -> bool {
        self.ex(i)
            .and_then(|x| x.checked)
            .unwrap_or_else(|| self.attr(i, if self.tag(i) == "option" { "selected" } else { "checked" }).is_some())
    }
    pub fn options(&self, sel: Id) -> Vec<Id> {
        self.descend(sel).filter(|k| self.is_html(*k, "option")).collect()
    }
    pub fn selected(&self, sel: Id) -> Id {
        let o = self.options(sel);
        o.iter().rev().find(|k| self.checked(**k)).copied().unwrap_or_else(|| {
            if self.attr(sel, "multiple").is_some()
                || self.attr(sel, "size").is_some_and(|s| s != "1")
                || self.ex(sel).is_some_and(|x| x.started)
            {
                0
            } else {
                o.iter().find(|k| self.attr(**k, "disabled").is_none()).copied().unwrap_or(0)
            }
        })
    }
    pub fn disabled(&self, i: Id) -> bool {
        if !matches!(self.tag(i), "input" | "button" | "select" | "textarea" | "option" | "optgroup" | "fieldset") {
            return false;
        }
        if self.attr(i, "disabled").is_some() {
            return true;
        }
        let (mut from, mut p) = (i, self.n(i).parent);
        while p != 0 {
            // What stands in the first legend of a disabled group stays usable.
            if self.tag(p) == "fieldset"
                && self.attr(p, "disabled").is_some()
                && self.kids(p).find(|k| self.is_html(*k, "legend")) != Some(from)
            {
                return true;
            }
            (from, p) = (p, self.n(p).parent);
        }
        false
    }

    // ---- serialisation ----
    pub fn inner_html(&self, i: Id) -> String {
        let mut o = String::new();
        let i = self.ex(i).map_or(i, |x| if x.content != 0 { x.content } else { i });
        for k in self.kids(i) {
            self.write(k, &mut o);
        }
        o
    }
    pub fn outer_html(&self, i: Id) -> String {
        let mut o = String::new();
        self.write(i, &mut o);
        o
    }
    fn write(&self, i: Id, o: &mut String) {
        match &self.n(i).data {
            Data::Element(e) => {
                let t = e.tag.s();
                o.push('<');
                o.push_str(t);
                for (n, v) in &e.attrs {
                    o.push(' ');
                    o.push_str(n.s());
                    o.push_str("=\"");
                    for c in v.chars() {
                        match c {
                            '&' => o.push_str("&amp;"),
                            '\u{a0}' => o.push_str("&nbsp;"),
                            '"' => o.push_str("&quot;"),
                            '<' => o.push_str("&lt;"),
                            '>' => o.push_str("&gt;"),
                            c => o.push(c),
                        }
                    }
                    o.push('"');
                }
                o.push('>');
                if e.ns == Ns::Html && is_void(t) {
                    return;
                }
                let c = e.extra.as_ref().map_or(0, |x| x.content);
                for k in self.kids(if c != 0 { c } else { i }) {
                    self.write(k, o);
                }
                o.push_str("</");
                o.push_str(t);
                o.push('>');
            }
            Data::Text(t) => {
                if matches!(
                    self.tag(self.n(i).parent),
                    "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext" | "noscript"
                ) {
                    o.push_str(t);
                } else {
                    for c in t.chars() {
                        match c {
                            '&' => o.push_str("&amp;"),
                            '\u{a0}' => o.push_str("&nbsp;"),
                            '<' => o.push_str("&lt;"),
                            '>' => o.push_str("&gt;"),
                            c => o.push(c),
                        }
                    }
                }
            }
            Data::Comment(t) => {
                o.push_str("<!--");
                o.push_str(t);
                o.push_str("-->");
            }
            Data::Doctype(d) => {
                o.push_str("<!DOCTYPE ");
                o.push_str(&d.0);
                o.push('>');
            }
            Data::Document | Data::Fragment(_) => {
                for k in self.kids(i) {
                    self.write(k, o);
                }
            }
            Data::Free => {}
        }
    }
}
pub struct Kids<'a> {
    d: &'a Dom,
    at: Id,
}
impl Iterator for Kids<'_> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        if self.at == 0 {
            return None;
        }
        let i = self.at;
        self.at = self.d.n(i).next;
        Some(i)
    }
}
pub struct Desc<'a> {
    d: &'a Dom,
    root: Id,
    at: Id,
}
impl Iterator for Desc<'_> {
    type Item = Id;
    fn next(&mut self) -> Option<Id> {
        if self.at == 0 {
            return None;
        }
        let i = self.at;
        self.at = self.d.next_in(self.root, i);
        Some(i)
    }
}
