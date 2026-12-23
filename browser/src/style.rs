//! The cascade: collects rules, matches them against elements and produces
//! shared computed styles. Also runs transitions and keyframe animations.
use crate::css::*;
use crate::dom::*;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

pub struct Sheet {
    pub rules: Rc<Vec<Rule>>,
    pub media: Toks,
    pub scope: Id,
    pub disabled: bool,
    pub origin: u8,
}
struct Ent {
    sel: Rc<[Sel]>,
    i: u16,
    d: Rc<Vec<Decl>>,
    layer: u32,
    scope: Id,
    ua: bool,
    /// Names that ancestors must have, as places in [`Above`].
    above: [u16; 4],
}
/// How many of an element's ancestors have a tag, id, class or attribute, by the last bits
/// of its number. Most selectors that do not match are found by this alone.
struct Above {
    n: Box<[u16; ABOVE]>,
    /// The elements counted by [`Above::start`].
    path: Vec<Id>,
}
const ABOVE: usize = 4096;
const NO: u16 = u16::MAX;
impl Above {
    fn count(&mut self, d: &Dom, i: Id, by: i32) {
        let Some(e) = d.elem(i) else { return };
        let mut add = |n: Name| {
            let v = &mut self.n[n.0 as usize % ABOVE];
            *v = (*v as i32 + by) as u16;
        };
        add(e.tag);
        for a in &e.attrs {
            add(a.0);
            match a.0 {
                Name::ID => add(Name::new(&a.1)),
                Name::CLASS => a.1.split_ascii_whitespace().for_each(|c| add(Name::new(c))),
                _ => {}
            }
        }
    }
    /// Counts exactly the ancestors of `i`. Of those counted before, it changes
    /// only what differs.
    fn start(&mut self, d: &Dom, mut i: Id) {
        let mut path = vec![];
        loop {
            i = match d.n(i).data {
                Data::Fragment(_) => d.host_of(i),
                _ => d.n(i).parent,
            };
            if i == 0 {
                break;
            }
            path.push(i);
        }
        path.reverse();
        let same = path.iter().zip(&self.path).take_while(|(a, b)| a == b).count();
        for k in std::mem::take(&mut self.path).drain(same..) {
            self.count(d, k, -1);
        }
        for k in &path[same..] {
            self.count(d, *k, 1);
        }
        self.path = path;
    }
    fn clear(&mut self) {
        self.n.fill(0);
        self.path.clear();
    }
}
#[derive(Default)]
struct Index {
    ents: Vec<Ent>,
    ids: QuickMap<Name, Vec<u32>>,
    classes: QuickMap<Name, Vec<u32>>,
    tags: QuickMap<Name, Vec<u32>>,
    attrs: QuickMap<Name, Vec<u32>>,
    rest: Vec<u32>,
    host: Vec<u32>,
    layers: Vec<Name>,
    frames: HashMap<Name, Rc<Vec<(f32, Vec<Decl>)>>>,
    props: Vec<(Name, Toks)>,
    pseudo: u16,
}
/// A rule that was found: pseudo-element, layer, specificity, entry.
type Found = (u8, u32, u32, u32);

/// What an element must have to match a compound: one of these ids (0), classes
/// (1), tags (2) or attributes (3). None if that cannot be told. With `one`, a
/// single part of the compound that is as rare as possible decides.
fn keys(c: &[Sm], one: bool) -> Option<Vec<(u8, Name)>> {
    let own = |k: u8| {
        c.iter().rev().find_map(|x| match (x, k) {
            (Sm::Id(n), 0) | (Sm::Class(n), 1) | (Sm::Tag(n), 2) | (Sm::Attr(n, ..), 3) => Some(vec![(k, *n)]),
            _ => None,
        })
    };
    let any = |rare: bool| {
        c.iter().find_map(|x| {
            let Sm::Is(v) = x else { return None };
            let mut o = vec![];
            for s in v.iter() {
                let k = keys(&s.parts[0].0, one)?;
                if rare && k.iter().any(|k| k.0 > 1) {
                    return None;
                }
                o.extend(k);
            }
            Some(o)
        })
    };
    own(0).or_else(|| own(1)).or_else(|| any(true)).or_else(|| own(2)).or_else(|| any(false)).or_else(|| own(3))
}
/// Up to four names that ancestors of the subject must have.
fn ancestors(s: &Sel) -> [u16; 4] {
    let mut o = [NO; 4];
    let mut n = 0;
    for k in 1..s.parts.len() {
        if matches!(s.parts[k - 1].1, b'+' | b'~') {
            continue;
        }
        for x in s.parts[k].0.iter() {
            if let Sm::Id(m) | Sm::Class(m) | Sm::Tag(m) | Sm::Attr(m, ..) = x {
                if n < 4 {
                    o[n] = (m.0 as usize % ABOVE) as u16;
                    n += 1;
                }
            }
        }
    }
    o
}

/// Interpolates between keyframes, or between two styles for transitions.
struct Anim {
    name: Name,
    start: f64,
    dur: f64,
    delay: f64,
    iters: f64,
    dir: &'static str,
    fill: &'static str,
    timing: Tk,
    props: Vec<(P, Rc<Style>, Rc<Style>)>,
    started: bool,
    done: bool,
    paused: Option<f64>,
}
pub struct Styler {
    pub sheets: Vec<Sheet>,
    ix: Index,
    dirty: bool,
    pub media: Media,
    cache: QuickMap<u64, Vec<(Box<[u32]>, usize, Rc<Style>)>>,
    /// ::before, ::after and friends.
    pub pseudo: QuickMap<(Id, u8), Rc<Style>>,
    version: u64,
    pub now: f64,
    anims: HashMap<Id, Vec<Anim>>,
    pub animating: bool,
    /// Set for an animation frame. Other reads see the last frame's values.
    pub advance: bool,
    /// (element, event type, name, elapsed)
    pub events: Vec<(Id, &'static str, String, f64)>,
    pub rem: f32,
    pub root: Rc<Style>,
    pub faces: Vec<Rc<Vec<Decl>>>,
    inline: HashMap<Box<str>, Rc<Vec<Decl>>>,
    first: bool,
    /// The ancestors of the element whose rules are looked for, while the
    /// document is walked.
    above: Above,
    walking: bool,
    /// Styles set by scripted animations.
    pub over: HashMap<Id, Vec<Decl>>,
}
const NOLAYER: u32 = 1 << 20;

/// Children in the flat tree: shadow roots replace children, slots show
/// their assigned nodes.
pub fn flat_kids(d: &Dom, i: Id) -> Vec<Id> {
    if let Some(x) = d.ex(i) {
        if x.shadow != 0 {
            return d.kids(x.shadow).collect();
        }
    }
    if d.tag(i) == "slot" {
        let a = assigned(d, i);
        if !a.is_empty() {
            return a;
        }
    }
    d.kids(i).collect()
}
pub fn assigned(d: &Dom, slot: Id) -> Vec<Id> {
    let r = d.root(slot);
    if !matches!(d.n(r).data, Data::Fragment(_)) {
        return vec![];
    }
    let h = d.host_of(r);
    if h == 0 {
        return vec![];
    }
    let n = d.attr(slot, "name").unwrap_or("");
    d.kids(h)
        .filter(|k| match &d.n(*k).data {
            Data::Element(_) => d.attr(*k, "slot").unwrap_or("") == n,
            Data::Text(_) => n.is_empty(),
            _ => false,
        })
        .collect()
}
/// The parent in the flat tree.
pub fn flat_parent(d: &Dom, i: Id) -> Id {
    let p = d.n(i).parent;
    if p == 0 {
        return 0;
    }
    if matches!(d.n(p).data, Data::Fragment(_)) {
        return d.host_of(p);
    }
    if let Some(x) = d.ex(p) {
        if x.shadow != 0 {
            let n = d.attr(i, "slot").unwrap_or("");
            return d
                .descend(x.shadow)
                .find(|s| d.tag(*s) == "slot" && d.attr(*s, "name").unwrap_or("") == n)
                .unwrap_or(0);
        }
    }
    p
}

impl Styler {
    pub fn new(media: Media) -> Styler {
        let mut s = Styler {
            sheets: vec![],
            ix: Default::default(),
            dirty: true,
            media,
            cache: Default::default(),
            pseudo: Default::default(),
            version: 0,
            now: 0.0,
            anims: HashMap::new(),
            animating: false,
            advance: false,
            events: vec![],
            rem: 16.0,
            root: Rc::new(Style::initial()),
            faces: vec![],
            inline: HashMap::new(),
            first: true,
            over: HashMap::new(),
            above: Above { n: Box::new([0; ABOVE]), path: vec![] },
            walking: false,
        };
        thread_local! { static UA: Rc<Vec<Rule>> = Rc::new(sheet(include_str!("ua.css"))); }
        s.sheets.push(Sheet {
            rules: UA.with(|u| u.clone()),
            media: Rc::from([]),
            scope: 0,
            disabled: false,
            origin: 0,
        });
        s
    }
    pub fn touch(&mut self) {
        self.dirty = true;
    }
    pub fn set_media(&mut self, m: Media) {
        if m != self.media {
            self.media = m;
            self.dirty = true;
        }
    }
    /// Discards author sheets, keeping the built-in one.
    fn build(&mut self) {
        let mut ix = Index::default();
        self.faces.clear();
        for i in 0..self.sheets.len() {
            let s = &self.sheets[i];
            if s.disabled || !media(&s.media, &self.media) {
                continue;
            }
            let (r, sc, o) = (s.rules.clone(), s.scope, s.origin);
            self.add(&mut ix, &r, sc, NOLAYER, o == 0, "");
        }
        self.ix = ix;
        self.cache.clear();
        self.dirty = false;
        self.version = 0;
    }
    fn add(&mut self, ix: &mut Index, r: &[Rule], scope: Id, layer: u32, ua: bool, path: &str) {
        for r in r {
            match r {
                Rule::Style(sel, _, d, nested) => {
                    for (i, s) in sel.iter().enumerate() {
                        let k = ix.ents.len() as u32;
                        let above = ancestors(s);
                        ix.ents.push(Ent { sel: sel.clone(), i: i as u16, d: d.clone(), layer, scope, ua, above });
                        if s.pseudo < 16 {
                            ix.pseudo |= 1 << s.pseudo;
                        }
                        let c = &s.parts[0].0;
                        if c.iter().any(|x| matches!(x, Sm::Ps(Ps::Host) | Sm::HostIs(_) | Sm::Slotted(_))) {
                            ix.host.push(k);
                            continue;
                        }
                        // Few elements have these pseudo-elements.
                        let tags = |t: &[&str]| Some(t.iter().map(|t| (2, Name::new(t))).collect());
                        let own = match s.pseudo {
                            3 => tags(&["input", "textarea"]),
                            8 => tags(&["dialog"]),
                            9 => tags(&["input"]),
                            _ => None,
                        };
                        match keys(c, true).or(own) {
                            Some(v) => {
                                for (kind, n) in v {
                                    let m = match kind {
                                        0 => &mut ix.ids,
                                        1 => &mut ix.classes,
                                        2 => &mut ix.tags,
                                        _ => &mut ix.attrs,
                                    };
                                    let l = m.entry(n).or_default();
                                    if l.last() != Some(&k) {
                                        l.push(k);
                                    }
                                }
                            }
                            None => ix.rest.push(k),
                        }
                    }
                    self.add(ix, nested, scope, layer, ua, path);
                }
                Rule::Group(k, c, v) => {
                    let ok = match k {
                        0 => media(c, &self.media),
                        1 => supports(c),
                        3 => {
                            let q: Vec<Tk> = c
                                .iter()
                                .filter(|k| matches!(k, Tk::Block(..)) || matches!(k.id(), "and" | "or" | "not"))
                                .cloned()
                                .collect();
                            media(&q, &self.media)
                        }
                        _ => true,
                    };
                    if !ok {
                        continue;
                    }
                    if *k == 2 {
                        let n = css_text(c).replace(" . ", ".").replace(' ', "");
                        let full = if path.is_empty() { n } else { format!("{path}.{n}") };
                        let l = layer_ix(ix, Name::new(&full));
                        self.add(ix, v, scope, l, ua, &full);
                    } else {
                        self.add(ix, v, scope, layer, ua, path);
                    }
                }
                Rule::LayerOrder(v) => {
                    for n in v {
                        let full = if path.is_empty() { n.s().to_string() } else { format!("{path}.{}", n.s()) };
                        layer_ix(ix, Name::new(&full));
                    }
                }
                Rule::Keyframes(n, k) => {
                    ix.frames.insert(*n, k.clone());
                }
                Rule::FontFace(d) => self.faces.push(d.clone()),
                Rule::Property(n, Some(v)) => ix.props.push((*n, v.clone())),
                _ => {}
            }
        }
    }
    /// Matching rules in cascade order for an element (0) and its
    /// pseudo-elements: kind, layer, specificity and entry index.
    fn collect(&self, d: &Dom, i: Id, scope: Id) -> Vec<Found> {
        let ix = &self.ix;
        let mut o: Vec<Found> = vec![];
        let e = d.elem(i).unwrap();
        let mut try_ = |v: &[u32]| {
            for k in v {
                let n = &ix.ents[*k as usize];
                if self.walking && n.above.iter().any(|a| *a != NO && self.above.n[*a as usize] == 0) {
                    continue;
                }
                let s = &n.sel[n.i as usize];
                if (n.scope == scope || n.ua) && matches(d, i, s, scope) {
                    o.push((s.pseudo, if n.ua { 0 } else { n.layer + 1 }, s.spec, *k));
                }
            }
        };
        for a in &e.attrs {
            match a.0 {
                Name::ID => {
                    if let Some(v) = ix.ids.get(&Name::new(&a.1)) {
                        try_(v);
                    }
                }
                Name::CLASS => {
                    for c in a.1.split_ascii_whitespace() {
                        if let Some(v) = ix.classes.get(&Name::new(c)) {
                            try_(v);
                        }
                    }
                }
                _ => {}
            }
            if let Some(v) = ix.attrs.get(&a.0) {
                try_(v);
            }
        }
        if let Some(v) = ix.tags.get(&e.tag) {
            try_(v);
        }
        try_(&ix.rest);
        if !ix.host.is_empty() {
            for k in &ix.host {
                let n = &ix.ents[*k as usize];
                let s = &n.sel[n.i as usize];
                let sh = d.ex(i).map_or(0, |x| x.shadow);
                let sl = s.parts[0].0.iter().any(|x| matches!(x, Sm::Slotted(_)));
                if (sh != 0 && n.scope == i && !sl && matches(d, i, s, i))
                    || sl && d.n(i).parent == n.scope && n.scope != 0 && matches(d, i, s, n.scope)
                {
                    o.push((s.pseudo, n.layer + 1, s.spec, *k));
                }
            }
        }
        o.sort_unstable();
        o.dedup();
        o
    }
    fn inline_decls(&mut self, s: &str) -> Rc<Vec<Decl>> {
        if let Some(d) = self.inline.get(s) {
            return d.clone();
        }
        let d = Rc::new(decls(s));
        if self.inline.len() > 512 {
            self.inline.clear();
        }
        self.inline.insert(s.into(), d.clone());
        d
    }
    /// Computes a style from the matched rules.
    fn compute(
        &mut self,
        d: &Dom,
        i: Id,
        parent: &Rc<Style>,
        pseudo: u8,
        parent_box: &Style,
        found: &[Found],
    ) -> Option<Rc<Style>> {
        let m: Vec<u32> = found.iter().filter(|f| f.0 == pseudo).map(|f| f.3).collect();
        if pseudo > 0 && m.is_empty() {
            return None;
        }
        let (mut hints, mut inl) = (vec![], None);
        if pseudo == 0 {
            let e = d.elem(i).unwrap();
            if !e.attrs.is_empty() {
                if e.ns == Ns::Svg
                    || matches!(
                        e.tag.s(),
                        "img"
                            | "table"
                            | "td"
                            | "th"
                            | "tr"
                            | "tbody"
                            | "thead"
                            | "tfoot"
                            | "font"
                            | "body"
                            | "iframe"
                            | "video"
                            | "embed"
                            | "object"
                            | "hr"
                            | "col"
                            | "colgroup"
                            | "ol"
                            | "ul"
                            | "li"
                            | "div"
                            | "p"
                            | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "caption"
                    )
                    || d.attr(i, "dir").is_some()
                {
                    hints = attr_hints(d, i);
                }
                if let Some(s) = d.attr_n(i, Name::STYLE) {
                    if !s.is_empty() {
                        let s = s.to_string();
                        inl = Some(self.inline_decls(&s));
                    }
                }
            }
        }
        let over = if pseudo == 0 { self.over.get(&i) } else { None };
        let share = hints.is_empty() && inl.is_none() && over.is_none();
        let flexy = matches!(parent_box.display(), K::Flex | K::InlineFlex | K::Grid | K::InlineGrid);
        let key = if share {
            let mut h = Quick::default();
            m.hash(&mut h);
            (Rc::as_ptr(parent) as usize).hash(&mut h);
            flexy.hash(&mut h);
            let k = h.finish();
            if let Some(v) = self.cache.get(&k) {
                if let Some(x) = v.iter().find(|x| x.0[..] == m[..] && x.1 == Rc::as_ptr(parent) as usize) {
                    return Some(x.2.clone());
                }
            }
            k
        } else {
            0
        };
        let ents = &self.ix.ents;
        let mut s = parent.inherit();
        let ua = m.iter().take_while(|k| ents[**k as usize].ua).count();
        // Lowest to highest priority.
        let mut order: Vec<&Decl> = vec![];
        for k in &m[..ua] {
            order.extend(ents[*k as usize].d.iter().filter(|x| !x.imp));
        }
        order.extend(hints.iter());
        for k in &m[ua..] {
            order.extend(ents[*k as usize].d.iter().filter(|x| !x.imp));
        }
        if let Some(v) = &inl {
            order.extend(v.iter().filter(|x| !x.imp));
        }
        let n = order.len();
        for k in m[ua..].iter().filter(|k| ents[**k as usize].layer == NOLAYER) {
            order.extend(ents[*k as usize].d.iter().filter(|x| x.imp));
        }
        if order.len() > n || m[ua..].iter().any(|k| ents[*k as usize].layer != NOLAYER) {
            let mut v: Vec<u32> = m[ua..].iter().copied().filter(|k| ents[*k as usize].layer != NOLAYER).collect();
            v.sort_by_key(|k| std::cmp::Reverse(ents[*k as usize].layer));
            for k in v {
                order.extend(ents[k as usize].d.iter().filter(|x| x.imp));
            }
        }
        if let Some(v) = &inl {
            order.extend(v.iter().filter(|x| x.imp));
        }
        for k in &m[..ua] {
            order.extend(ents[*k as usize].d.iter().filter(|x| x.imp));
        }
        if let Some(v) = over {
            order.extend(v.iter());
        }
        cascade(&mut s, &order, parent, self.rem, &self.media, &self.ix.props);
        // Box fix-ups that depend on the parent.
        let mut dp = s.display();
        if pseudo == 0 && (d.n(i).parent == DOC) || flexy || s.out_of_flow() || s.k(P::Float) != K::None {
            dp = match dp {
                K::Inline | K::InlineBlock => K::Block,
                K::InlineFlex => K::Flex,
                K::InlineGrid => K::Grid,
                K::InlineTable => K::Table,
                K::WebkitInlineBox => K::WebkitBox,
                K::TableCell
                | K::TableRow
                | K::TableRowGroup
                | K::TableHeaderGroup
                | K::TableFooterGroup
                | K::TableCaption => K::Block,
                k => k,
            };
        }
        if dp == K::WebkitBox {
            s.set_k(P::FlexDirection, if s.k(P::BoxOrient) == K::Vertical { K::Column } else { K::Row });
            dp = if s.k(P::BoxOrient) == K::Vertical && !s.n(P::LineClamp).is_nan() { K::FlowRoot } else { K::Flex };
        }
        if dp == K::WebkitInlineBox {
            dp = K::InlineFlex;
        }
        s.set_k(P::Display, dp);
        let (x, y) = (s.k(P::OverflowX), s.k(P::OverflowY));
        if x == K::Visible && !matches!(y, K::Visible | K::Clip) {
            s.set_k(P::OverflowX, K::Auto);
        } else if y == K::Visible && !matches!(x, K::Visible | K::Clip) {
            s.set_k(P::OverflowY, K::Auto);
        }
        if s.k(P::TextAlign) == K::MatchParent {
            s.set_k(P::TextAlign, parent.k(P::TextAlign));
        }
        let mut line = 0;
        if let Some(t) = s.m(P::TextDecorationLine) {
            for k in t.iter() {
                line |= match k.id() {
                    "underline" => 1,
                    "overline" => 2,
                    "line-through" => 4,
                    _ => 0,
                };
            }
        }
        s.deco = if line != 0 {
            (parent.deco.0 | line, s.c(P::TextDecorationColor))
        } else if s.out_of_flow() || matches!(dp, K::InlineBlock | K::InlineTable | K::InlineFlex) || s.floating() {
            (0, Color::NONE)
        } else {
            parent.deco
        };
        let s = Rc::new(s);
        if share {
            self.cache.entry(key).or_default().push((m.into(), Rc::as_ptr(parent) as usize, s.clone()));
        }
        Some(s)
    }
    /// Brings all element styles up to date. True if anything was redone.
    pub fn update(&mut self, d: &mut Dom) -> bool {
        if self.dirty {
            self.build();
        }
        let due = std::mem::take(&mut self.advance) && self.animating;
        if self.version == d.style_version && !due {
            return false;
        }
        let same = self.version == d.style_version;
        self.version = d.style_version;
        self.cache.clear();
        self.pseudo.clear();
        let had = self.animating;
        self.animating = false;
        let h = d.html();
        self.walking = true;
        self.above.clear();
        if h != 0 {
            let init = Rc::new(Style::initial());
            for r in d.kid_elems(DOC).collect::<Vec<_>>() {
                self.above.start(d, r);
                self.walk(d, r, &init, 0, &init, h);
            }
        }
        self.walking = false;
        if !self.anims.is_empty() {
            self.anims.retain(|k, v| {
                v.retain(|a| !a.done || a.fill != "none");
                !v.is_empty() && d.elem(*k).is_some()
            });
        }
        self.cache.clear();
        self.first = false;
        let _ = (same, had);
        true
    }
    fn walk(&mut self, d: &mut Dom, i: Id, parent: &Rc<Style>, scope: Id, pbox: &Rc<Style>, root: Id) {
        let found = self.collect(d, i, scope);
        let mut s = self.compute(d, i, parent, 0, pbox, &found).unwrap();
        if i == root {
            self.rem = s.em();
            if s.em() != parent.em() {
                s = self.compute(d, i, parent, 0, pbox, &found).unwrap();
            }
            self.root = s.clone();
        }
        let old = d.elem(i).unwrap().style.clone();
        if s.m(P::AnimationName).is_some() || s.m(P::TransitionDuration).is_some() || self.anims.contains_key(&i) {
            s = self.animate(d, i, s, old.as_ref());
        }
        // Keep the old allocation when nothing changed so that pointers can
        // be compared.
        let none = s.display() == K::None;
        if self.ix.pseudo & 0b110 != 0 || self.ix.pseudo >> 3 != 0 {
            if !none {
                for p in 1..10u8 {
                    if self.ix.pseudo >> p & 1 == 1
                        && (p < 3
                            || matches!(
                                (p, d.tag(i)),
                                (3, "input" | "textarea") | (4, _) | (5, _) | (8, "dialog") | (9, "input") | (6 | 7, _)
                            ))
                    {
                        if let Some(x) = self.compute(d, i, &s, p, &s, &found) {
                            if p > 2 || x.some(P::Content).is_some() {
                                self.pseudo.insert((i, p), x);
                            }
                        }
                    }
                }
            }
        }
        let e = d.elem_mut(i).unwrap();
        e.style = Some(s.clone());
        if none {
            if old.is_some_and(|o| o.display() != K::None) {
                let v: Vec<Id> = d.descend(i).collect();
                for k in v {
                    if let Some(e) = d.elem_mut(k) {
                        e.style = None;
                    }
                }
            }
            return;
        }
        self.above.count(d, i, 1);
        self.walk_kids(d, i, &s, scope, pbox, root);
        self.above.count(d, i, -1);
    }
    fn walk_kids(&mut self, d: &mut Dom, i: Id, s: &Rc<Style>, scope: Id, pbox: &Rc<Style>, root: Id) {
        let sh = d.ex(i).map_or(0, |x| x.shadow);
        if sh != 0 {
            for k in d.kid_elems(sh).collect::<Vec<_>>() {
                self.walk(d, k, s, i, s, root);
            }
            let slotless: Vec<Id> = d.kid_elems(i).filter(|k| flat_parent(d, *k) == 0).collect();
            for k in slotless {
                if let Some(e) = d.elem_mut(k) {
                    e.style = None;
                }
            }
            return;
        }
        if scope != 0 && d.tag(i) == "slot" {
            let a = assigned(d, i);
            if !a.is_empty() {
                let sc = self.scope_of(d, scope);
                let pb = if s.display() == K::Contents { pbox.clone() } else { s.clone() };
                for k in a {
                    if d.elem(k).is_some() {
                        self.walk(d, k, s, sc, &pb, root);
                    }
                }
                return;
            }
        }
        let pb = if s.display() == K::Contents { pbox } else { s };
        let mut c = d.n(i).first;
        while c != 0 {
            let nx = d.n(c).next;
            if d.elem(c).is_some() {
                self.walk(d, c, s, scope, pb, root);
            }
            c = nx;
        }
    }
    /// The shadow host whose tree contains `i`, or 0 for the document.
    pub fn scope_of(&self, d: &Dom, i: Id) -> Id {
        let r = d.root(i);
        if r == DOC {
            0
        } else {
            d.host_of(r)
        }
    }
    /// Style of one element, computed on demand under `display: none`.
    pub fn style_of(&mut self, d: &mut Dom, i: Id) -> Rc<Style> {
        if let Some(e) = d.elem(i) {
            if let Some(s) = &e.style {
                return s.clone();
            }
        }
        let p = flat_parent(d, i);
        let ps = if p == 0 || p == DOC { Rc::new(Style::initial()) } else { self.style_of(d, p) };
        if d.elem(i).is_none() {
            return ps;
        }
        let sc = self.scope_of(d, i);
        let found = self.collect(d, i, sc);
        self.compute(d, i, &ps, 0, &ps, &found).unwrap()
    }
    pub fn pseudo_of(&mut self, d: &mut Dom, i: Id, p: u8) -> Rc<Style> {
        if let Some(s) = self.pseudo.get(&(i, p)) {
            return s.clone();
        }
        let s = self.style_of(d, i);
        let sc = self.scope_of(d, i);
        let found = self.collect(d, i, sc);
        self.compute(d, i, &s, p, &s, &found).unwrap_or_else(|| Rc::new(s.inherit()))
    }

    // ---- transitions and animations ----
    fn animate(&mut self, _d: &Dom, i: Id, s: Rc<Style>, old: Option<&Rc<Style>>) -> Rc<Style> {
        let now = self.now;
        let mut list = self.anims.remove(&i).unwrap_or_default();
        let sec = |t: Option<&Toks>, n: usize| -> f64 {
            t.and_then(|t| {
                let v: Vec<&[Tk]> = commas(t).collect();
                v[n % v.len()].first().map(|k| if let Tk::Dim(v, _) = k { *v as f64 } else { 0.0 })
            })
            .unwrap_or(0.0)
        };
        let pick = |t: Option<&Toks>, n: usize, df: &str| -> Tk {
            t.and_then(|t| {
                let v: Vec<&[Tk]> = commas(t).collect();
                v[n % v.len()].first().cloned()
            })
            .unwrap_or_else(|| Tk::Id(Name::new(df)))
        };
        let none = Name::new("");
        // Transitions start when a computed value differs from the last
        // unanimated one.
        if let (Some(o), Some(td)) = (old, s.m(P::TransitionDuration)) {
            let props = s.m(P::TransitionProperty).cloned();
            let base: Vec<(P, Rc<Style>)> = list
                .iter()
                .filter(|a| a.name == none && !a.done)
                .flat_map(|a| a.props.iter().map(|p| (p.0, p.2.clone())))
                .collect();
            for p in PROPS[..SHORT0].iter().map(|p| p.0) {
                if matches!(
                    p,
                    P::Display
                        | P::TransitionProperty
                        | P::TransitionDuration
                        | P::TransitionTiming
                        | P::TransitionDelay
                        | P::Direction
                ) {
                    continue;
                }
                let was = base.iter().find(|b| b.0 == p).map_or(o, |b| &b.1);
                if same(was, &s, p) {
                    continue;
                }
                let Some(n) = (match &props {
                    None => Some(0),
                    Some(t) => commas(t)
                        .enumerate()
                        .filter(|x| {
                            x.1.first().is_some_and(|k| {
                                let n = k.id();
                                n == "all"
                                    || P::parse(n).is_some_and(|q| {
                                        q == p
                                            || q.ty() == Ty::Short
                                                && q != P::Custom
                                                && q.info().4.split(' ').any(|x| {
                                                    x == p.name()
                                                        || P::parse(x).is_some_and(|y| {
                                                            y.info().4.split(' ').any(|z| z == p.name())
                                                        })
                                                })
                                    })
                            })
                        })
                        .last()
                        .map(|x| x.0),
                }) else {
                    continue;
                };
                let (dur, delay) = (sec(Some(td), n), sec(s.m(P::TransitionDelay), n));
                if dur + delay <= 0.0 {
                    continue;
                }
                if p.ty() == Ty::Kw && p != P::Visibility {
                    continue;
                }
                list.iter_mut().filter(|a| a.name == none).for_each(|a| a.props.retain(|x| x.0 != p));
                list.push(Anim {
                    name: none,
                    start: now,
                    dur,
                    delay,
                    iters: 1.0,
                    dir: "normal",
                    fill: "backwards",
                    timing: pick(s.m(P::TransitionTiming), n, "ease"),
                    props: vec![(p, o.clone(), s.clone())],
                    started: false,
                    done: false,
                    paused: None,
                });
            }
            // A new target replaces the end value.
            for a in list.iter_mut().filter(|a| a.name == none) {
                a.props.retain(|x| same(&x.2, &s, x.0));
            }
            list.retain(|a| !(a.name == none && (a.props.is_empty() || a.done)));
        }
        let names: Vec<Name> = s
            .m(P::AnimationName)
            .map(|t| {
                commas(t)
                    .filter_map(|x| match x.first()? {
                        Tk::Id(n) => Some(*n),
                        Tk::Str(s) => Some(Name::new(s)),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        list.retain(|a| a.name == none || names.contains(&a.name));
        for (n, nm) in names.iter().enumerate() {
            let Some(_) = self.ix.frames.get(nm) else { continue };
            let play = pick(s.m(P::AnimationPlay), n, "running").id() == "paused";
            if let Some(a) = list.iter_mut().find(|a| a.name == *nm) {
                if play && a.paused.is_none() {
                    a.paused = Some(now);
                } else if !play {
                    if let Some(p) = a.paused.take() {
                        a.start += now - p;
                    }
                }
                continue;
            }
            let it = match pick(s.m(P::AnimationIterations), n, "1") {
                Tk::Num(n) => n as f64,
                _ => {
                    if s.m(P::AnimationIterations).is_some() {
                        f64::INFINITY
                    } else {
                        1.0
                    }
                }
            };
            list.push(Anim {
                name: *nm,
                start: now,
                dur: sec(s.m(P::AnimationDuration), n),
                delay: sec(s.m(P::AnimationDelay), n),
                iters: it,
                dir: pick(s.m(P::AnimationDirection), n, "normal").id(),
                fill: pick(s.m(P::AnimationFill), n, "none").id(),
                timing: pick(s.m(P::AnimationTiming), n, "ease"),
                props: vec![],
                started: false,
                done: false,
                paused: if play { Some(now) } else { None },
            });
        }
        if list.is_empty() {
            return s;
        }
        let mut out = (*s).clone();
        for a in list.iter_mut() {
            let tr = a.name == none;
            let t = a.paused.unwrap_or(now) - a.start - a.delay;
            let total = a.dur * a.iters;
            if t >= 0.0 && !a.started {
                a.started = true;
                self.events.push((
                    i,
                    if tr { "transitionstart" } else { "animationstart" },
                    if tr { a.props.first().map_or("", |p| p.0.name()) } else { a.name.s() }.into(),
                    0.0,
                ));
            }
            if t >= total && !a.done {
                a.done = true;
                self.events.push((
                    i,
                    if tr { "transitionend" } else { "animationend" },
                    if tr { a.props.first().map_or("", |p| p.0.name()) } else { a.name.s() }.into(),
                    a.dur,
                ));
            }
            if !a.done && a.paused.is_none() {
                self.animating = true;
            }
            if tr && a.done
                || t < 0.0 && !matches!(a.fill, "backwards" | "both")
                || t >= total && !matches!(a.fill, "forwards" | "both")
            {
                continue;
            }
            let raw = if a.dur <= 0.0 { a.iters } else { (t / a.dur).clamp(0.0, a.iters) };
            let mut it = raw.floor();
            let mut f = raw - it;
            if t >= total && f == 0.0 && raw > 0.0 {
                f = 1.0;
                it -= 1.0;
            }
            if match a.dir {
                "reverse" => true,
                "alternate" => it % 2.0 == 1.0,
                "alternate-reverse" => it % 2.0 == 0.0,
                _ => false,
            } {
                f = 1.0 - f;
            }
            if tr {
                let e = ease(&a.timing, f as f32);
                for (p, x, y) in &a.props {
                    lerp(&mut out, x, y, *p, e);
                }
                continue;
            }
            let k = self.ix.frames[&a.name].clone();
            let cx = Ctx { em: s.em(), rem: self.rem, vw: self.media.w, vh: self.media.h, lh: s.em() * 1.2 };
            // Each property interpolates between its own nearest frames.
            let mut ps: Vec<P> = vec![];
            for (_, d) in k.iter() {
                for x in d {
                    if x.p != P::Custom && x.p != P::AnimationTiming && !ps.contains(&x.p) {
                        ps.push(x.p);
                    }
                }
            }
            for p in ps {
                let at = |d: &[Decl]| d.iter().rfind(|x| x.p == p).cloned();
                let lo = k.iter().rfind(|x| x.0 as f64 <= f && at(&x.1).is_some());
                let hi = k.iter().find(|x| x.0 as f64 > f && at(&x.1).is_some());
                let (mut x, mut y) = ((*s).clone(), (*s).clone());
                if let Some(l) = lo {
                    x.apply(&at(&l.1).unwrap(), &s, &cx);
                }
                if let Some(h) = hi {
                    y.apply(&at(&h.1).unwrap(), &s, &cx);
                } else if f >= 1.0 || lo.is_some_and(|l| l.0 >= 1.0) {
                    y = x.clone();
                }
                let (a0, b0) = (lo.map_or(0.0, |l| l.0), hi.map_or(1.0, |h| h.0));
                let tm = lo
                    .and_then(|l| l.1.iter().find(|x| x.p == P::AnimationTiming).and_then(|d| d.v.first().cloned()))
                    .unwrap_or_else(|| a.timing.clone());
                let e = ease(&tm, if b0 > a0 { (f as f32 - a0) / (b0 - a0) } else { 1.0 });
                let ls: Vec<P> = if p.ty() == Ty::Short {
                    expand(p, &Rc::from([Tk::Id(Name::new("unset"))]))
                        .unwrap_or_default()
                        .into_iter()
                        .map(|x| x.0)
                        .collect()
                } else {
                    vec![p]
                };
                for q in ls {
                    lerp(&mut out, &x, &y, q, e);
                }
            }
        }
        self.anims.insert(i, list);
        Rc::new(out)
    }
}
fn layer_ix(ix: &mut Index, n: Name) -> u32 {
    if let Some(i) = ix.layers.iter().position(|x| *x == n) {
        return i as u32;
    }
    // Sub-layers sort before their parent's own rules; approximated by order
    // of first appearance.
    ix.layers.push(n);
    ix.layers.len() as u32 - 1
}
fn cascade(s: &mut Style, order: &[&Decl], parent: &Style, rem: f32, m: &Media, props: &[(Name, Toks)]) {
    if order.iter().any(|d| d.p == P::Custom) || (parent.vars.is_empty() && !props.is_empty()) {
        let mut v = (*parent.vars).clone();
        // What this element sets itself. Inherited values are resolved already.
        let mut own = vec![];
        for (n, t) in props {
            if !v.iter().any(|x| x.0 == *n) {
                own.push(v.len());
                v.push((*n, t.clone()));
            }
        }
        for d in order.iter().filter(|d| d.p == P::Custom) {
            let at = v.iter().position(|x| x.0 == d.name);
            match (at, d.v.first().map(|k| k.id())) {
                (Some(i), Some("inherit" | "unset")) if d.v.len() == 1 => {
                    if let Some(p) = parent.var(d.name) {
                        v[i].1 = p.clone();
                    }
                }
                (Some(i), _) => {
                    own.push(i);
                    v[i].1 = d.v.clone();
                }
                (None, _) => {
                    own.push(v.len());
                    v.push((d.name, d.v.clone()));
                }
            }
        }
        // Resolve references between custom properties now.
        let snap = v.clone();
        for i in own {
            let x = &mut v[i];
            if let Some(t) = subst(&x.1, &snap, 0) {
                if t.len() != x.1.len() || t[..] != x.1[..] {
                    x.1 = t.into();
                }
            }
        }
        s.vars = Rc::new(v);
    }
    let mut cx = Ctx { em: parent.em(), rem, vw: m.w, vh: m.h, lh: parent.em() * 1.2 };
    for d in order {
        if matches!(d.p, P::FontSize | P::FontFamily | P::Font | P::All) {
            if d.v.first().is_some_and(|k| matches!(k.id(), "inherit" | "unset")) && d.p != P::FontFamily {
                s.font = parent.font;
            }
            s.apply(d, parent, &cx);
        }
    }
    // Needed to know which side "start" is.
    for d in order.iter().filter(|d| d.p == P::Direction) {
        s.apply(d, parent, &cx);
    }
    let mono = s.m(P::FontFamily).is_some_and(|t| t.len() == 1 && t[0].id() == "monospace") as u8;
    if mono != parent.font & 1 && s.font & 2 == 0 {
        s.set_l(P::FontSize, Len::Px(s.em() * if mono == 1 { 13.0 / 16.0 } else { 16.0 / 13.0 }));
    }
    s.font = s.font & 2 | mono;
    cx.em = s.em();
    for d in order {
        if matches!(d.p, P::LineHeight | P::Font) {
            s.apply(d, parent, &Ctx { em: if d.p == P::Font { parent.em() } else { s.em() }, ..cx });
        }
    }
    cx.lh = match s.l(P::LineHeight) {
        Len::Px(p) => p,
        Len::Num(n) => n * cx.em,
        _ => cx.em * 1.2,
    };
    let fs = s.l(P::FontSize);
    let lh = s.l(P::LineHeight);
    for d in order {
        if !matches!(d.p, P::FontSize | P::LineHeight | P::Custom) {
            s.apply(d, parent, &cx);
        }
    }
    for p in [P::Float, P::Clear] {
        let rtl = parent.k(P::Direction) == K::Rtl;
        match s.k(p) {
            K::InlineStart => s.set_k(p, if rtl { K::Right } else { K::Left }),
            K::InlineEnd => s.set_k(p, if rtl { K::Left } else { K::Right }),
            _ => {}
        }
    }
    s.set_l(P::FontSize, fs);
    if order.iter().rev().find(|d| matches!(d.p, P::LineHeight | P::Font | P::All)).is_some() {
        s.set_l(P::LineHeight, lh);
    }
}
fn same(a: &Style, b: &Style, p: P) -> bool {
    match p.ty() {
        Ty::Kw => a.k(p) == b.k(p),
        Ty::Len => a.l(p) == b.l(p),
        Ty::Col => a.c(p) == b.c(p),
        Ty::Num => {
            let (x, y) = (a.n(p), b.n(p));
            x == y || x.is_nan() && y.is_nan()
        }
        Ty::Misc => a.m(p) == b.m(p),
        Ty::Short => true,
    }
}
pub fn ease(t: &Tk, x: f32) -> f32 {
    let bez = |a: f32, b: f32, c: f32, d: f32| -> f32 {
        if x <= 0.0 || x >= 1.0 {
            return x.clamp(0.0, 1.0);
        }
        let f = |t: f32, p: f32, q: f32| 3.0 * (1.0 - t) * (1.0 - t) * t * p + 3.0 * (1.0 - t) * t * t * q + t * t * t;
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            let m = (lo + hi) / 2.0;
            if f(m, a, c) < x {
                lo = m;
            } else {
                hi = m;
            }
        }
        f((lo + hi) / 2.0, b, d)
    };
    match t {
        Tk::Id(n) => match n.s() {
            "linear" => x,
            "ease-in" => bez(0.42, 0.0, 1.0, 1.0),
            "ease-out" => bez(0.0, 0.0, 0.58, 1.0),
            "ease-in-out" => bez(0.42, 0.0, 0.58, 1.0),
            "step-start" => {
                if x > 0.0 {
                    1.0
                } else {
                    0.0
                }
            }
            "step-end" => {
                if x >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
            _ => bez(0.25, 0.1, 0.25, 1.0),
        },
        Tk::Func(n, a) => {
            let v: Vec<f32> = a.iter().filter_map(|k| if let Tk::Num(n) = k { Some(*n) } else { None }).collect();
            match n.s() {
                "cubic-bezier" if v.len() == 4 => bez(v[0], v[1], v[2], v[3]),
                "steps" if !v.is_empty() => {
                    let up = a.iter().any(|k| matches!(k.id(), "start" | "jump-start")) as i32 as f32;
                    ((x * v[0]).floor() + up).min(v[0]) / v[0]
                }
                "linear" if v.len() > 1 => {
                    let p = x * (v.len() - 1) as f32;
                    let i = (p as usize).min(v.len() - 2);
                    v[i] + (v[i + 1] - v[i]) * (p - i as f32)
                }
                _ => x,
            }
        }
        _ => x,
    }
}
fn lerp(o: &mut Style, a: &Style, b: &Style, p: P, t: f32) {
    let l = |x: f32, y: f32| x + (y - x) * t;
    let near = if t < 0.5 { a } else { b };
    match p.ty() {
        Ty::Len => match (a.l(p), b.l(p)) {
            (Len::Px(x), Len::Px(y)) => o.set_l(p, Len::Px(l(x, y))),
            (Len::Pct(x), Len::Pct(y)) => o.set_l(p, Len::Pct(l(x, y))),
            (Len::Num(x), Len::Num(y)) => o.set_l(p, Len::Num(l(x, y))),
            (Len::Px(x), Len::Pct(y)) => {
                let c = [Tk::Dim(l(x, 0.0), Unit::Px), Tk::Op('+'), Tk::Pct(l(0.0, y))];
                let f = Tk::Func(Name::new("calc"), Rc::from(c));
                if let Some(v) = (Ctx { em: 0.0, rem: 0.0, vw: 0.0, vh: 0.0, lh: 0.0 }).len(&f) {
                    o.set_l(p, v);
                }
            }
            (Len::Pct(x), Len::Px(y)) => {
                let c = [Tk::Pct(l(x, 0.0)), Tk::Op('+'), Tk::Dim(l(0.0, y), Unit::Px)];
                let f = Tk::Func(Name::new("calc"), Rc::from(c));
                if let Some(v) = (Ctx { em: 0.0, rem: 0.0, vw: 0.0, vh: 0.0, lh: 0.0 }).len(&f) {
                    o.set_l(p, v);
                }
            }
            _ => o.copy(p, near),
        },
        Ty::Col => o.set_c(p, a.c(p).mix(b.c(p), t)),
        Ty::Num => {
            let (x, y) = (a.n(p), b.n(p));
            o.set_n(p, if x.is_nan() || y.is_nan() { near.n(p) } else { l(x, y) })
        }
        Ty::Misc => {
            let id = |t: &Toks| -> Toks {
                t.iter()
                    .map(|k| match k {
                        Tk::Func(n, a) => {
                            let one = n.s().starts_with("scale")
                                || matches!(n.s(), "brightness" | "contrast" | "saturate" | "opacity");
                            Tk::Func(
                                *n,
                                a.iter()
                                    .map(|k| match k {
                                        Tk::Num(_) => Tk::Num(one as i32 as f32),
                                        Tk::Dim(_, u) => Tk::Dim(0.0, *u),
                                        Tk::Pct(_) => Tk::Pct(0.0),
                                        k => k.clone(),
                                    })
                                    .collect(),
                            )
                        }
                        Tk::Dim(_, u) => Tk::Dim(0.0, *u),
                        Tk::Num(_) => Tk::Num((p == P::Scale) as i32 as f32),
                        Tk::Pct(_) => Tk::Pct(0.0),
                        Tk::Color(_) => Tk::Color(Color::NONE),
                        k => k.clone(),
                    })
                    .collect()
            };
            let (x, y) = match (a.some(p).cloned(), b.some(p).cloned()) {
                (Some(x), Some(y)) => (x, y),
                (Some(x), None) => {
                    let y = id(&x);
                    (x, y)
                }
                (None, Some(y)) => (id(&y), y),
                _ => return,
            };
            match mix(&x, &y, t) {
                Some(v) => o.set_m(p, v.into()),
                None if p == P::Transform => {
                    let (m, n) = (crate::paint::transform_of(&x, 0.0, 0.0), crate::paint::transform_of(&y, 0.0, 0.0));
                    o.set_m(
                        p,
                        Rc::from([Tk::Func(Name::new("matrix"), {
                            let mut v = vec![];
                            for i in 0..6 {
                                if i > 0 {
                                    v.push(Tk::Comma);
                                }
                                v.push(Tk::Num(l(m.0[i], n.0[i])));
                            }
                            v.into()
                        })]),
                    )
                }
                None => o.copy(p, near),
            }
        }
        _ => {
            if p == P::Visibility {
                o.set_k(
                    p,
                    if a.k(p) == K::Visible && t < 1.0 || b.k(p) == K::Visible && t > 0.0 {
                        K::Visible
                    } else {
                        near.k(p)
                    },
                )
            } else {
                o.copy(p, near)
            }
        }
    }
}
fn mix(a: &[Tk], b: &[Tk], t: f32) -> Option<Vec<Tk>> {
    if a.len() != b.len() {
        return None;
    }
    let l = |x: f32, y: f32| x + (y - x) * t;
    a.iter()
        .zip(b)
        .map(|(x, y)| {
            Some(match (x, y) {
                (Tk::Num(x), Tk::Num(y)) => Tk::Num(l(*x, *y)),
                (Tk::Pct(x), Tk::Pct(y)) => Tk::Pct(l(*x, *y)),
                (Tk::Dim(x, u), Tk::Dim(y, v)) if u == v => Tk::Dim(l(*x, *y), *u),
                (Tk::Num(z), Tk::Dim(y, u)) if *z == 0.0 => Tk::Dim(l(0.0, *y), *u),
                (Tk::Dim(y, u), Tk::Num(z)) if *z == 0.0 => Tk::Dim(l(*y, 0.0), *u),
                (Tk::Dim(p, Unit::Px), Tk::Pct(q)) => Tk::Func(
                    Name::new("calc"),
                    Rc::from([Tk::Dim(l(*p, 0.0), Unit::Px), Tk::Op('+'), Tk::Pct(l(0.0, *q))]),
                ),
                (Tk::Pct(q), Tk::Dim(p, Unit::Px)) => Tk::Func(
                    Name::new("calc"),
                    Rc::from([Tk::Dim(l(0.0, *p), Unit::Px), Tk::Op('+'), Tk::Pct(l(*q, 0.0))]),
                ),
                (Tk::Func(n, p), Tk::Func(m, q)) if n == m => Tk::Func(*n, mix(p, q, t)?.into()),
                (x, y) if x == y => x.clone(),
                (x, y) => Tk::Color(color(x)?.mix(color(y)?, t)),
            })
        })
        .collect()
}
