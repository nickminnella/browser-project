//! Node, Element and Document for scripts, and the live collections.
use crate::bind::*;
use crate::css::{self, Sel, K};
use crate::dom::*;
use crate::page::*;
use crate::props::P;
use crate::raster::Rect;
use js::object::*;
use js::string::PropKey;
use js::value::*;
use js::{Res, Vm};
use std::rc::Rc;

/// The interface a node implements.
pub fn interface(d: &Dom, i: Id) -> &'static str {
    match &d.n(i).data {
        Data::Text(_) => "Text",
        Data::Comment(_) => "Comment",
        Data::Doctype(_) => "DocumentType",
        Data::Document => "HTMLDocument",
        Data::Fragment(h) => {
            if *h != 0 && d.ex(*h).is_some_and(|x| x.shadow == i) {
                "ShadowRoot"
            } else {
                "DocumentFragment"
            }
        }
        Data::Free => "Node",
        Data::Element(e) => match e.ns {
            Ns::Svg => match e.tag.s() {
                "svg" => "SVGSVGElement",
                "path" => "SVGPathElement",
                "circle" | "rect" | "ellipse" | "line" | "polygon" | "polyline" => "SVGGeometryElement",
                "g" | "text" | "tspan" | "use" | "image" | "a" | "defs" => "SVGGraphicsElement",
                _ => "SVGElement",
            },
            Ns::Math => "MathMLElement",
            Ns::Html => {
                let t = e.tag.s();
                if let Some(f) = tags(t) {
                    return f;
                }
                if t.contains('-')
                    || matches!(
                        t,
                        "abbr"
                            | "address"
                            | "article"
                            | "aside"
                            | "b"
                            | "bdi"
                            | "bdo"
                            | "cite"
                            | "code"
                            | "dd"
                            | "dfn"
                            | "dt"
                            | "em"
                            | "figcaption"
                            | "figure"
                            | "footer"
                            | "header"
                            | "hgroup"
                            | "i"
                            | "kbd"
                            | "main"
                            | "mark"
                            | "nav"
                            | "noscript"
                            | "rp"
                            | "rt"
                            | "ruby"
                            | "s"
                            | "samp"
                            | "search"
                            | "section"
                            | "small"
                            | "strong"
                            | "sub"
                            | "summary"
                            | "sup"
                            | "u"
                            | "var"
                            | "wbr"
                            | "big"
                            | "center"
                            | "nobr"
                            | "strike"
                            | "tt"
                            | "acronym"
                            | "basefont"
                            | "noembed"
                            | "noframes"
                    )
                {
                    "HTMLElement"
                } else {
                    "HTMLUnknownElement"
                }
            }
        },
    }
}
fn tags(t: &str) -> Option<&'static str> {
    thread_local! { static M: std::collections::HashMap<&'static str, &'static str> = IFACES.iter().flat_map(|f| f.2.split(' ').filter(|t| !t.is_empty()).map(|t| (t, f.0))).collect(); }
    M.with(|m| m.get(t).copied())
}

// ---------------------------------------------------------------- collections
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Static,
    Children,
    Nodes,
    Tag,
    Class,
    Name,
    Forms,
    Images,
    Links,
    Scripts,
    Options,
    Selected,
    Elements,
    Rows,
    Cells,
    Bodies,
    Anchors,
    Labels,
    Areas,
}
pub struct Coll {
    pub kind: Kind,
    pub root: Id,
    pub arg: Vec<Name>,
    pub any: bool,
    pub version: u64,
    pub items: Vec<Id>,
}
impl Coll {
    fn list(&mut self, d: &Dom) -> &[Id] {
        if self.kind == Kind::Static || self.version == d.version {
            return &self.items;
        }
        self.version = d.version;
        let r = self.root;
        let mut v = std::mem::take(&mut self.items);
        v.clear();
        match self.kind {
            Kind::Children => v.extend(d.kid_elems(r)),
            Kind::Nodes => v.extend(d.kids(r)),
            Kind::Tag => v.extend(d.descend(r).filter(|i| {
                d.elem(*i).is_some_and(|e| {
                    self.any || if e.ns == Ns::Html { e.tag == self.arg[1] } else { e.tag == self.arg[0] }
                })
            })),
            Kind::Class => v.extend(
                d.descend(r).filter(|i| self.arg.iter().all(|c| d.has_class(*i, c.s())) && !self.arg.is_empty()),
            ),
            Kind::Name => v.extend(d.descend(r).filter(|i| d.attr(*i, "name") == Some(self.arg[0].s()))),
            Kind::Forms => v.extend(d.descend(r).filter(|i| d.tag(*i) == "form")),
            Kind::Images => v.extend(d.descend(r).filter(|i| d.tag(*i) == "img")),
            Kind::Scripts => v.extend(d.descend(r).filter(|i| d.tag(*i) == "script")),
            Kind::Links => {
                v.extend(d.descend(r).filter(|i| matches!(d.tag(*i), "a" | "area") && d.attr(*i, "href").is_some()))
            }
            Kind::Anchors => v.extend(d.descend(r).filter(|i| d.tag(*i) == "a" && d.attr(*i, "name").is_some())),
            Kind::Areas => v.extend(d.descend(r).filter(|i| d.tag(*i) == "area")),
            Kind::Options => v = d.options(r),
            Kind::Selected => {
                let multi = d.attr(r, "multiple").is_some();
                if multi {
                    v.extend(d.options(r).into_iter().filter(|o| d.checked(*o)));
                } else {
                    let s = d.selected(r);
                    if s != 0 {
                        v.push(s);
                    }
                }
            }
            Kind::Elements => v = crate::elem::controls(d, r),
            Kind::Labels => {
                v.extend(d.descend(DOC).filter(|i| d.tag(*i) == "label" && crate::elem::label_target(d, *i) == r))
            }
            Kind::Rows => {
                let mut foot = vec![];
                let mut body = vec![];
                if d.tag(r) == "table" {
                    for k in d.kid_elems(r) {
                        match d.tag(k) {
                            "thead" => v.extend(d.kid_elems(k).filter(|x| d.tag(*x) == "tr")),
                            "tfoot" => foot.extend(d.kid_elems(k).filter(|x| d.tag(*x) == "tr")),
                            "tbody" => body.extend(d.kid_elems(k).filter(|x| d.tag(*x) == "tr")),
                            "tr" => body.push(k),
                            _ => {}
                        }
                    }
                } else {
                    v.extend(d.kid_elems(r).filter(|x| d.tag(*x) == "tr"));
                }
                v.extend(body);
                v.extend(foot);
            }
            Kind::Cells => v.extend(d.kid_elems(r).filter(|k| matches!(d.tag(*k), "td" | "th"))),
            Kind::Bodies => v.extend(d.kid_elems(r).filter(|k| d.tag(*k) == "tbody")),
            Kind::Static => {}
        }
        self.items = v;
        &self.items
    }
}
fn coll(o: Obj) -> &'static mut Coll {
    let h = o.host().unwrap();
    unsafe { &mut *(h.any.as_mut().unwrap().downcast_mut::<Coll>().unwrap() as *mut Coll) }
}
fn coll_of(vm: &mut Vm, t: Value) -> Res<&'static mut Coll> {
    this(vm, t, T_COLL)?;
    Ok(coll(t.as_obj()))
}
static COLL: Exotic = Exotic {
    get: |vm, o, k| {
        let c = coll(o);
        let d = &pg().d;
        if k.is_index() {
            let i = c.list(d).get(k.idx()).copied();
            return Ok(i.map(|i| wrap(vm, i)));
        }
        if matches!(c.kind, Kind::Static | Kind::Nodes | Kind::Labels) || vm.key_is_sym(k) {
            return Ok(None);
        }
        let n = vm.key_name(k);
        if n.is_empty() {
            return Ok(None);
        }
        let p = o.shape.proto.unwrap();
        if vm.has(p, k)? {
            return Ok(None);
        }
        let i = c.list(d).iter().copied().find(|i| d.attr(*i, "id") == Some(&n) || d.attr(*i, "name") == Some(&n));
        Ok(i.map(|i| wrap(vm, i)))
    },
    set: |vm, o, k, v| {
        let c = coll(o);
        if c.kind == Kind::Options && k.is_index() {
            let s = c.root;
            let d = &mut pg().d;
            let at = d.options(s).get(k.idx()).copied();
            if v.is_nullish() {
                if let Some(a) = at {
                    d.detach(a);
                }
            } else {
                let n = node(vm, v)?;
                match at {
                    Some(a) => {
                        let p = d.n(a).parent;
                        d.insert(p, n, a);
                        d.detach(a);
                    }
                    None => d.append(s, n),
                }
            }
            return Ok(true);
        }
        Ok(k.is_index())
    },
    delete: |_, _, _| Ok(false),
    keys: |_, o| (0..coll(o).list(&pg().d).len()).map(|i| PropKey::index(i as u32)).collect(),
};
pub fn live(vm: &mut Vm, kind: Kind, root: Id, arg: Vec<Name>, any: bool) -> Value {
    let p = proto(
        vm,
        match kind {
            Kind::Static | Kind::Nodes | Kind::Name | Kind::Labels => "NodeList",
            Kind::Options => "HTMLOptionsCollection",
            Kind::Elements => "HTMLFormControlsCollection",
            _ => "HTMLCollection",
        },
    );
    Value::obj(host(
        vm,
        p,
        T_COLL,
        root as u64,
        Some(&COLL),
        Some(Box::new(Coll { kind, root, arg, any, version: 0, items: vec![] })),
    ))
}
pub fn list(vm: &mut Vm, v: Vec<Id>) -> Value {
    let l = live(vm, Kind::Static, 0, vec![], false);
    coll(l.as_obj()).items = v;
    l
}
/// A collection property that keeps its identity while the node lives.
fn cached(vm: &mut Vm, t: Value, kind: Kind) -> Res {
    let i = node(vm, t)?;
    let o = t.as_obj();
    let k = vm.intern(&format!("\u{1}{kind:?}"));
    if let Some(Prop::Data(v, _)) = vm.own_raw(o, k) {
        return Ok(v);
    }
    let v = live(vm, kind, i, vec![], false);
    vm.define(o, k, v, 0);
    Ok(v)
}

/// Parsed selectors, remembered by text.
pub fn selectors(vm: &mut Vm, s: &str) -> Res<Rc<Vec<Sel>>> {
    let c = &mut pg().selectors;
    if let Some(v) = c.get(s) {
        return Ok(v.clone());
    }
    match css::selectors(s) {
        Some(v) => {
            let v = Rc::new(v);
            if c.len() > 256 {
                c.clear();
            }
            c.insert(s.into(), v.clone());
            Ok(v)
        }
        None => {
            let m = format!("'{s}' is not a valid selector.");
            dom_err(vm, "SyntaxError", &m)
        }
    }
}
fn query(vm: &mut Vm, root: Id, s: &str, all: bool) -> Res<Vec<Id>> {
    let d = &mut pg().d;
    if let Some(n) = s.strip_prefix('#') {
        if !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && !n.as_bytes()[0].is_ascii_digit()
            && root == DOC
            && !all
        {
            let i = d.by_id(n);
            return Ok(if i != 0 { vec![i] } else { vec![] });
        }
    }
    let sel = selectors(vm, s)?;
    let d = &pg().d;
    let scope = if d.elem(root).is_some() {
        root
    } else {
        let h = d.host_of(d.root(root));
        if h != 0 {
            h
        } else {
            0
        }
    };
    let mut v = vec![];
    for i in d.descend(root) {
        if d.elem(i).is_some() && sel.iter().any(|s| s.pseudo == 0 && css::matches(d, i, s, scope)) {
            v.push(i);
            if !all {
                break;
            }
        }
    }
    Ok(v)
}

// ---------------------------------------------------------------- tree edits
/// Checks and performs an insertion, then lets the page react.
pub fn insert(vm: &mut Vm, p: Id, i: Id, before: Id) -> Res<()> {
    let d = &mut pg().d;
    if d.contains(i, p) || {
        let h = d.top(p);
        h != p
            && d.contains(i, {
                let r = d.root(p);
                if let Data::Fragment(h) = d.n(r).data {
                    h
                } else {
                    0
                }
            })
    } {
        return dom_err(vm, "HierarchyRequestError", "The new child element contains the parent.");
    }
    if matches!(d.n(p).data, Data::Text(_) | Data::Comment(_) | Data::Doctype(_))
        || matches!(d.n(i).data, Data::Document)
    {
        return dom_err(vm, "HierarchyRequestError", "This node type does not support this method.");
    }
    if matches!(d.n(p).data, Data::Document) {
        let el = |k: Id| d.elem(k).is_some();
        let n = if matches!(d.n(i).data, Data::Fragment(_)) { d.kid_elems(i).count() } else { el(i) as usize };
        if matches!(d.n(i).data, Data::Text(_)) || n > 0 && d.kid_elems(p).any(|k| k != i) || n > 1 {
            return dom_err(vm, "HierarchyRequestError", "Only one element on document allowed.");
        }
    }
    if before != 0 && d.n(before).parent != p {
        return dom_err(
            vm,
            "NotFoundError",
            "The node before which the new node is to be inserted is not a child of this node.",
        );
    }
    let before = if before == i { d.n(i).next } else { before };
    d.insert(p, i, before);
    after_dom(vm);
    Ok(())
}
/// Turns append()-style arguments into one node.
fn gather(vm: &mut Vm, x: &[Value]) -> Res<Id> {
    if x.len() == 1 {
        if let Ok(i) = node_arg(vm, x, 0) {
            return Ok(i);
        }
        let s = sarg(vm, x, 0)?;
        return Ok(pg().d.text(&s));
    }
    let f = pg().d.alloc(Data::Fragment(0));
    let w = wrap(vm, f);
    for (k, v) in x.iter().enumerate() {
        let i = if v.is_obj() && v.as_obj().host().is_some_and(|h| h.ty == T_NODE) {
            node(vm, *v)?
        } else {
            let s = sarg(vm, x, k)?;
            pg().d.text(&s)
        };
        let d = &mut pg().d;
        if d.contains(i, f) {
            continue;
        }
        d.append(f, i);
    }
    let _ = w;
    Ok(f)
}
fn text_content(d: &Dom, i: Id) -> Option<String> {
    match &d.n(i).data {
        Data::Document | Data::Doctype(_) => None,
        _ => Some(d.text_of(i)),
    }
}
pub fn set_text_content(vm: &mut Vm, i: Id, s: &str) {
    let d = &mut pg().d;
    match d.n(i).data {
        Data::Text(_) | Data::Comment(_) => d.set_text(i, s),
        Data::Element(_) | Data::Fragment(_) => {
            let f = d.n(i).first;
            if f != 0
                && d.n(f).next == 0
                && matches!(d.n(f).data, Data::Text(_))
                && !s.is_empty()
                && d.n(f).wrap.is_none()
                && !d.observed
            {
                d.set_text(f, s);
            } else {
                while d.n(i).first != 0 {
                    let k = d.n(i).first;
                    drop_node(d, k);
                }
                if !s.is_empty() {
                    let t = d.text(s);
                    d.append(i, t);
                }
            }
        }
        _ => {}
    }
    after_dom(vm);
}
/// Removes a node, freeing it at once when no script can see it.
fn drop_node(d: &mut Dom, k: Id) {
    d.detach(k);
    if !d.observed && d.log.is_empty() && !d.descend(k).chain([k]).any(|i| d.n(i).wrap.is_some()) {
        for i in d.descend(k).chain([k]).collect::<Vec<_>>() {
            pg().freed(i);
        }
        d.release(k);
    }
}
fn set_inner(vm: &mut Vm, i: Id, s: &str) {
    let d = &mut pg().d;
    let to = d.ex(i).map_or(i, |x| if x.content != 0 { x.content } else { i });
    let ctx = if d.elem(i).is_some() {
        i
    } else {
        let h = d.host_of(i);
        if h != 0 {
            h
        } else {
            d.body()
        }
    };
    let f = crate::html::fragment(d, s, ctx);
    no_scripts(d, f);
    while d.n(to).first != 0 {
        let k = d.n(to).first;
        drop_node(d, k);
    }
    d.insert(to, f, 0);
    d.release(f);
    after_dom(vm);
}
/// Scripts that arrive through innerHTML never run.
fn no_scripts(d: &mut Dom, f: Id) {
    for k in d.descend(f).filter(|k| d.tag(*k) == "script").collect::<Vec<_>>() {
        d.extra(k).started = true;
    }
}
pub fn parse_document(d: &mut Dom, s: String, xml: bool) -> Id {
    let mut o = Dom::new();
    let mut p = crate::html::Parser::new(s, false);
    while let crate::html::Step::Script(_) = p.run(&mut o) {}
    let doc = d.alloc(Data::Document);
    fn copy(o: &Dom, d: &mut Dom, from: Id, to: Id) {
        for k in o.kids(from) {
            let i = match &o.n(k).data {
                Data::Element(e) => {
                    let i = d.create_ns(e.tag, e.ns, e.attrs.clone());
                    if let Some(x) = &e.extra {
                        if x.content != 0 {
                            let c = d.ex(i).map_or(0, |x| x.content);
                            copy(o, d, x.content, c);
                        }
                    }
                    i
                }
                Data::Text(t) => d.text(t),
                Data::Comment(c) => d.alloc(Data::Comment(c.clone())),
                Data::Doctype(t) => d.alloc(Data::Doctype(t.clone())),
                _ => continue,
            };
            d.append(to, i);
            copy(o, d, k, i);
        }
    }
    if xml {
        let b = o.body();
        let r = if o.kid_elems(b).next().is_some() { b } else { DOC };
        copy(&o, d, r, doc);
    } else {
        copy(&o, d, DOC, doc);
    }
    for k in d.descend(doc).filter(|k| d.tag(*k) == "script").collect::<Vec<_>>() {
        d.extra(k).started = true;
    }
    doc
}

/// Text as rendered, for innerText.
pub fn inner_text(p: &Page, i: Id) -> String {
    let d = &p.d;
    if !p.tree.of.contains_key(&i) && !d.kids(i).any(|k| p.tree.of.contains_key(&k)) {
        return d.text_of(i);
    }
    let mut o = String::new();
    let mut br = 0usize;
    fn go(p: &Page, i: Id, o: &mut String, br: &mut usize, pre: bool) {
        let d = &p.d;
        match &d.n(i).data {
            Data::Text(t) => {
                let mut s = String::new();
                if pre {
                    s = t.clone();
                } else {
                    let mut sp = o.ends_with([' ', '\n']) || o.is_empty() || *br > 0;
                    for c in t.chars() {
                        if c.is_ascii_whitespace() {
                            if !sp {
                                s.push(' ');
                                sp = true;
                            }
                        } else {
                            s.push(c);
                            sp = false;
                        }
                    }
                }
                if s.is_empty() {
                    return;
                }
                if *br > 0 {
                    while o.ends_with(' ') {
                        o.pop();
                    }
                    if !o.is_empty() {
                        o.push_str(&"\n".repeat(*br));
                    }
                    *br = 0;
                }
                o.push_str(&s);
            }
            Data::Element(e) => {
                let Some(s) = &e.style else { return };
                if s.display() == K::None
                    || matches!(e.tag.s(), "script" | "style" | "textarea" | "select" | "noscript")
                {
                    return;
                }
                if e.tag.s() == "br" {
                    while o.ends_with(' ') {
                        o.pop();
                    }
                    o.push_str(&"\n".repeat(*br));
                    *br = 0;
                    o.push('\n');
                    return;
                }
                let disp = s.display();
                let blk = !s.inline_level() && !matches!(disp, K::Contents | K::TableCell | K::TableRow);
                let gap = if e.tag.s() == "p" { 2 } else { 1 };
                if (blk || disp == K::TableRow) && (!o.is_empty() || *br > 0) {
                    *br = (*br).max(gap);
                }
                if disp == K::TableCell
                    && d.kids(d.n(i).parent).any(|k| {
                        k != i && {
                            let mut q = d.n(i).prev;
                            while q != 0 && q != k {
                                q = d.n(q).prev;
                            }
                            q == k && d.elem(k).is_some()
                        }
                    })
                {
                    o.push('\t');
                }
                let pre = matches!(s.k(P::WhiteSpace), K::Pre | K::PreWrap | K::PreLine | K::BreakSpaces);
                let hid = s.k(P::Visibility) != K::Visible;
                for k in crate::style::flat_kids(d, i) {
                    if hid && d.elem(k).is_none() {
                        continue;
                    }
                    go(p, k, o, br, pre);
                }
                if blk && !o.is_empty() {
                    *br = (*br).max(gap);
                }
            }
            _ => {}
        }
    }
    let pre = d
        .elem(i)
        .and_then(|e| e.style.as_ref())
        .is_some_and(|s| matches!(s.k(P::WhiteSpace), K::Pre | K::PreWrap | K::BreakSpaces));
    for k in crate::style::flat_kids(d, i) {
        go(p, k, &mut o, &mut br, pre);
    }
    while o.ends_with(' ') {
        o.pop();
    }
    o
}
/// Client rectangles of a range (UTF-16 offsets) of a text node.
pub fn text_rects(p: &Page, i: Id, a: usize, b: usize) -> Vec<Rect> {
    let mut o = vec![];
    let Data::Text(t) = &p.d.n(i).data else { return o };
    let at = |n: usize| {
        let mut k = 0;
        for (j, c) in t.char_indices() {
            if k >= n {
                return j;
            }
            k += c.len_utf16();
        }
        t.len()
    };
    let (a, b) = (at(a), at(b));
    let Some(bi) = p.tree.of.get(&i) else { return o };
    // The text's own line pieces live in the enclosing block's inline layout.
    let mut q = p.tree.b[*bi as usize].parent;
    while q > 0 && p.tree.b[q as usize].ifc.is_none() {
        q = p.tree.b[q as usize].parent;
    }
    let Some(f) = p.tree.b[q as usize].ifc.as_ref() else { return o };
    let s = p.tree.b[*bi as usize].style.clone();
    let tx = crate::text::Tx::new(&s);
    // Positions in the collapsed text map back to the node by counting
    // non-space characters.
    let solid = |s: &str| s.chars().filter(|c| !c.is_ascii_whitespace()).count();
    let (na, nb) = (solid(&t[..a]), solid(&t[..b]));
    let from = t[a..].starts_with(|c: char| !c.is_ascii_whitespace());
    let to = b > a && t[..b].ends_with(|c: char| c.is_ascii_whitespace());
    let mut n = 0;
    // Lines keep their pieces in the order they are shown.
    let mut l: Vec<_> = f.frags.iter().filter(|g| g.b == *bi && matches!(g.k, crate::layout::Fk::Text)).collect();
    l.sort_by_key(|g| g.s);
    for g in l {
        let tt = &f.text[g.s as usize..g.e as usize];
        let c = solid(tt);
        if n + c >= na && n <= nb && c > 0 {
            // Spaces between two letters count only if the range holds them.
            let pos = |m: usize, space: bool| -> usize {
                if m <= n && !space {
                    return 0;
                }
                let mut k = n;
                for (j, ch) in tt.char_indices() {
                    if k >= m && !(space && ch.is_ascii_whitespace()) {
                        return j;
                    }
                    if !ch.is_ascii_whitespace() {
                        k += 1;
                    }
                }
                tt.len()
            };
            let (mut x0, mut x1) = (tx.width(&tt[..pos(na, from)]), tx.width(&tt[..pos(nb, to)]));
            if g.rtl {
                (x0, x1) = (g.w - x1, g.w - x0);
            }
            if x1 > x0 || a == b && n <= na && na <= n + c {
                let r = crate::paint::to_client(
                    &p.d,
                    &p.tree,
                    q,
                    Rect::new(g.x + x0, g.y, x1 - x0, g.h),
                    p.scroll,
                    (p.vw, p.vh),
                );
                o.push(r);
                if a == b {
                    break;
                }
            }
        }
        n += c;
    }
    o
}

// ---------------------------------------------------------------- interfaces
fn get(vm: &mut Vm, o: Obj, n: &str, f: NativeFn) {
    vm.getter(o, n, f);
}
fn gs(vm: &mut Vm, o: Obj, n: &str, g: NativeFn, s: NativeFn) {
    let k = vm.intern(n);
    vm.accessor(o, k, Some(g), Some(s));
}
fn m(vm: &mut Vm, o: Obj, n: &str, l: u16, f: NativeFn) {
    vm.method(o, n, l, f);
}
macro_rules! link {
    ($vm:expr, $o:expr, $n:expr, $f:expr) => {
        get($vm, $o, $n, |vm, t, _| {
            let i = node(vm, t)?;
            let f: fn(&Dom, Id) -> Id = $f;
            let r = f(&pg().d, i);
            Ok(wrap(vm, r))
        })
    };
}
fn next_el(d: &Dom, i: Id, back: bool) -> Id {
    let mut k = if back { d.n(i).prev } else { d.n(i).next };
    while k != 0 && d.elem(k).is_none() {
        k = if back { d.n(k).prev } else { d.n(k).next };
    }
    k
}
fn opt_str(vm: &mut Vm, s: Option<String>) -> Value {
    match s {
        Some(s) => vm.str(&s),
        None => Value::NULL,
    }
}
pub fn doc_of(d: &Dom, i: Id) -> Id {
    let r = d.top(i);
    if matches!(d.n(r).data, Data::Document) {
        r
    } else {
        DOC
    }
}
pub fn setup(vm: &mut Vm, name: &str, o: Obj, c: Obj) {
    crate::bind::setup(vm, name, o);
    if matches!(name, "Element" | "Document" | "DocumentFragment") {
        parent_node(vm, o);
    }
    if matches!(name, "Element" | "CharacterData" | "DocumentType") {
        child_node(vm, o);
    }
    match name {
        "Node" => {
            for (i, n) in [
                "ELEMENT_NODE",
                "ATTRIBUTE_NODE",
                "TEXT_NODE",
                "CDATA_SECTION_NODE",
                "ENTITY_REFERENCE_NODE",
                "ENTITY_NODE",
                "PROCESSING_INSTRUCTION_NODE",
                "COMMENT_NODE",
                "DOCUMENT_NODE",
                "DOCUMENT_TYPE_NODE",
                "DOCUMENT_FRAGMENT_NODE",
                "NOTATION_NODE",
            ]
            .iter()
            .enumerate()
            {
                let k = vm.intern(n);
                for q in [o, c] {
                    vm.define(q, k, Value::int(i as i32 + 1), E);
                }
            }
            for (i, n) in
                ["DISCONNECTED", "PRECEDING", "FOLLOWING", "CONTAINS", "CONTAINED_BY", "IMPLEMENTATION_SPECIFIC"]
                    .iter()
                    .enumerate()
            {
                let k = vm.intern(&format!("DOCUMENT_POSITION_{n}"));
                for q in [o, c] {
                    vm.define(q, k, Value::int(1 << i), E);
                }
            }
            get(vm, o, "nodeType", |vm, t, _| {
                let i = node(vm, t)?;
                Ok(Value::int(match pg().d.n(i).data {
                    Data::Element(_) => 1,
                    Data::Text(_) => 3,
                    Data::Comment(_) => 8,
                    Data::Document => 9,
                    Data::Doctype(_) => 10,
                    _ => 11,
                }))
            });
            get(vm, o, "nodeName", |vm, t, _| {
                let i = node(vm, t)?;
                let s = match &pg().d.n(i).data {
                    Data::Element(e) => {
                        if e.ns == Ns::Html {
                            e.tag.s().to_ascii_uppercase()
                        } else {
                            e.tag.s().into()
                        }
                    }
                    Data::Text(_) => "#text".into(),
                    Data::Comment(_) => "#comment".into(),
                    Data::Document => "#document".into(),
                    Data::Doctype(d) => d.0.clone(),
                    _ => "#document-fragment".into(),
                };
                Ok(vm.str(&s))
            });
            gs(
                vm,
                o,
                "nodeValue",
                |vm, t, _| {
                    let i = node(vm, t)?;
                    let s = match &pg().d.n(i).data {
                        Data::Text(s) | Data::Comment(s) => Some(s.clone()),
                        _ => None,
                    };
                    Ok(opt_str(vm, s))
                },
                |vm, t, x| {
                    let i = node(vm, t)?;
                    let s = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
                    if matches!(pg().d.n(i).data, Data::Text(_) | Data::Comment(_)) {
                        pg().d.set_text(i, &s);
                        after_dom(vm);
                    }
                    Ok(Value::UNDEF)
                },
            );
            gs(
                vm,
                o,
                "textContent",
                |vm, t, _| {
                    let i = node(vm, t)?;
                    let s = text_content(&pg().d, i);
                    Ok(opt_str(vm, s))
                },
                |vm, t, x| {
                    let i = node(vm, t)?;
                    let s = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
                    set_text_content(vm, i, &s);
                    Ok(Value::UNDEF)
                },
            );
            link!(vm, o, "parentNode", |d, i| d.n(i).parent);
            link!(vm, o, "parentElement", |d, i| {
                let p = d.n(i).parent;
                if d.elem(p).is_some() {
                    p
                } else {
                    0
                }
            });
            link!(vm, o, "firstChild", |d, i| d.n(i).first);
            link!(vm, o, "lastChild", |d, i| d.n(i).last);
            link!(vm, o, "previousSibling", |d, i| d.n(i).prev);
            link!(vm, o, "nextSibling", |d, i| d.n(i).next);
            link!(vm, o, "ownerDocument", |d, i| if matches!(d.n(i).data, Data::Document) { 0 } else { doc_of(d, i) });
            get(vm, o, "childNodes", |vm, t, _| cached(vm, t, Kind::Nodes));
            get(vm, o, "isConnected", |vm, t, _| {
                let i = node(vm, t)?;
                let d = &pg().d;
                Ok(Value::bool(matches!(d.n(d.top(i)).data, Data::Document) && (d.top(i) != DOC || d.connected(i))))
            });
            get(vm, o, "baseURI", |vm, t, _| {
                node(vm, t)?;
                Ok(vm.str(&pg().base.href()))
            });
            m(vm, o, "appendChild", 1, |vm, t, x| {
                let p = node(vm, t)?;
                let i = node_arg(vm, x, 0)?;
                insert(vm, p, i, 0)?;
                Ok(x[0])
            });
            m(vm, o, "insertBefore", 2, |vm, t, x| {
                let p = node(vm, t)?;
                let i = node_arg(vm, x, 0)?;
                let b = if arg(x, 1).is_nullish() { 0 } else { node_arg(vm, x, 1)? };
                insert(vm, p, i, b)?;
                Ok(x[0])
            });
            m(vm, o, "removeChild", 1, |vm, t, x| {
                let p = node(vm, t)?;
                let i = node_arg(vm, x, 0)?;
                if pg().d.n(i).parent != p {
                    return dom_err(vm, "NotFoundError", "The node to be removed is not a child of this node.");
                }
                pg().d.detach(i);
                after_dom(vm);
                Ok(x[0])
            });
            m(vm, o, "replaceChild", 2, |vm, t, x| {
                let p = node(vm, t)?;
                let (i, old) = (node_arg(vm, x, 0)?, node_arg(vm, x, 1)?);
                if pg().d.n(old).parent != p {
                    return dom_err(vm, "NotFoundError", "The node to be replaced is not a child of this node.");
                }
                if i == old {
                    return Ok(x[1]);
                }
                let mut nx = pg().d.n(old).next;
                if nx == i {
                    nx = pg().d.n(i).next;
                }
                if pg().d.contains(i, p) {
                    return dom_err(vm, "HierarchyRequestError", "The new child element contains the parent.");
                }
                pg().d.detach(old);
                insert(vm, p, i, nx)?;
                Ok(x[1])
            });
            m(vm, o, "cloneNode", 0, |vm, t, x| {
                let i = node(vm, t)?;
                let k = pg().d.clone_node(i, arg(x, 0).truthy());
                let w = wrap(vm, k);
                if !pg().custom.is_empty() {
                    for q in pg().d.descend(k).chain([k]).collect::<Vec<_>>() {
                        upgrade(vm, q);
                    }
                }
                Ok(w)
            });
            m(vm, o, "contains", 1, |vm, t, x| {
                let i = node(vm, t)?;
                if arg(x, 0).is_nullish() {
                    return Ok(Value::FALSE);
                }
                let k = node_arg(vm, x, 0)?;
                Ok(Value::bool(pg().d.contains(i, k)))
            });
            m(vm, o, "hasChildNodes", 0, |vm, t, _| {
                let i = node(vm, t)?;
                Ok(Value::bool(pg().d.n(i).first != 0))
            });
            m(vm, o, "getRootNode", 0, |vm, t, x| {
                let i = node(vm, t)?;
                let r = if opt(vm, arg(x, 0), "composed")?.truthy() { pg().d.top(i) } else { pg().d.root(i) };
                Ok(wrap(vm, r))
            });
            m(vm, o, "isSameNode", 1, |_, t, x| Ok(Value::bool(t == arg(x, 0))));
            m(vm, o, "isEqualNode", 1, |vm, t, x| {
                let i = node(vm, t)?;
                if arg(x, 0).is_nullish() {
                    return Ok(Value::FALSE);
                }
                let k = node_arg(vm, x, 0)?;
                Ok(Value::bool(equal(&pg().d, i, k)))
            });
            m(vm, o, "normalize", 0, |vm, t, _| {
                let i = node(vm, t)?;
                let d = &mut pg().d;
                let mut k = d.n(i).first;
                while k != 0 {
                    let nx = d.next_in(i, k);
                    if let Data::Text(s) = &d.n(k).data {
                        let mut s = s.clone();
                        if s.is_empty() {
                            d.detach(k);
                            k = nx;
                            continue;
                        }
                        let mut ch = false;
                        loop {
                            let q = d.n(k).next;
                            if q == 0 {
                                break;
                            }
                            let Data::Text(z) = &d.n(q).data else { break };
                            s.push_str(z);
                            ch = true;
                            d.detach(q);
                        }
                        if ch {
                            d.set_text(k, &s);
                        }
                        k = d.next_in(i, k);
                    } else {
                        k = nx;
                    }
                }
                after_dom(vm);
                Ok(Value::UNDEF)
            });
            m(vm, o, "compareDocumentPosition", 1, |vm, t, x| {
                let i = node(vm, t)?;
                let k = node_arg(vm, x, 0)?;
                let d = &pg().d;
                if i == k {
                    return Ok(Value::int(0));
                }
                let r = d.root(i);
                if r != d.root(k) {
                    return Ok(Value::int(1 | 32 | if i < k { 4 } else { 2 }));
                }
                if d.contains(k, i) {
                    return Ok(Value::int(10));
                }
                if d.contains(i, k) {
                    return Ok(Value::int(20));
                }
                Ok(Value::int(if order(d, i, k) { 4 } else { 2 }))
            });
            m(vm, o, "lookupNamespaceURI", 1, |vm, _, _| Ok(vm.str("http://www.w3.org/1999/xhtml")));
            m(vm, o, "lookupPrefix", 1, |_, _, _| Ok(Value::NULL));
            m(vm, o, "isDefaultNamespace", 1, |_, _, _| Ok(Value::TRUE));
        }
        "CharacterData" => {
            fn data(vm: &mut Vm, t: Value) -> Res<(Id, Vec<u16>)> {
                let i = node(vm, t)?;
                match &pg().d.n(i).data {
                    Data::Text(s) | Data::Comment(s) => Ok((i, s.encode_utf16().collect())),
                    _ => vm.type_err("Illegal invocation"),
                }
            }
            fn splice(vm: &mut Vm, t: Value, a: usize, n: usize, s: &str) -> Res {
                let (i, d) = data(vm, t)?;
                if a > d.len() {
                    return dom_err(vm, "IndexSizeError", "The offset is larger than the node's length.");
                }
                let e = (a + n).min(d.len());
                let mut v = String::from_utf16_lossy(&d[..a]);
                v += s;
                v += &String::from_utf16_lossy(&d[e..]);
                pg().d.set_text(i, &v);
                after_dom(vm);
                Ok(Value::UNDEF)
            }
            gs(
                vm,
                o,
                "data",
                |vm, t, _| {
                    let i = node(vm, t)?;
                    let s = pg().d.text_of(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = node(vm, t)?;
                    let s = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
                    pg().d.set_text(i, &s);
                    after_dom(vm);
                    Ok(Value::UNDEF)
                },
            );
            get(vm, o, "length", |vm, t, _| Ok(Value::int(data(vm, t)?.1.len() as i32)));
            m(vm, o, "appendData", 1, |vm, t, x| {
                let s = sarg(vm, x, 0)?;
                let n = data(vm, t)?.1.len();
                splice(vm, t, n, 0, &s)
            });
            m(vm, o, "insertData", 2, |vm, t, x| {
                let a = vm.to_index(arg(x, 0))?;
                let s = sarg(vm, x, 1)?;
                splice(vm, t, a, 0, &s)
            });
            m(vm, o, "deleteData", 2, |vm, t, x| {
                let (a, n) = (vm.to_index(arg(x, 0))?, vm.to_index(arg(x, 1))?);
                splice(vm, t, a, n, "")
            });
            m(vm, o, "replaceData", 3, |vm, t, x| {
                let (a, n) = (vm.to_index(arg(x, 0))?, vm.to_index(arg(x, 1))?);
                let s = sarg(vm, x, 2)?;
                splice(vm, t, a, n, &s)
            });
            m(vm, o, "substringData", 2, |vm, t, x| {
                let (a, n) = (vm.to_index(arg(x, 0))?, vm.to_index(arg(x, 1))?);
                let d = data(vm, t)?.1;
                if a > d.len() {
                    return dom_err(vm, "IndexSizeError", "The offset is larger than the node's length.");
                }
                Ok(vm.str16(d[a..(a + n).min(d.len())].to_vec()))
            });
        }
        "Text" => {
            m(vm, o, "splitText", 1, |vm, t, x| {
                let i = node(vm, t)?;
                let a = vm.to_index(arg(x, 0))?;
                let d = &mut pg().d;
                let s: Vec<u16> = d.text_of(i).encode_utf16().collect();
                if a > s.len() {
                    return dom_err(vm, "IndexSizeError", "The offset is larger than the Text node's length.");
                }
                let k = d.text(&String::from_utf16_lossy(&s[a..]));
                d.set_text(i, &String::from_utf16_lossy(&s[..a]));
                let (p, n) = (d.n(i).parent, d.n(i).next);
                if p != 0 {
                    d.insert(p, k, n);
                }
                Ok(wrap(vm, k))
            });
            get(vm, o, "wholeText", |vm, t, _| {
                let mut i = node(vm, t)?;
                let d = &pg().d;
                let is = |k: Id| k != 0 && matches!(d.n(k).data, Data::Text(_));
                while is(d.n(i).prev) {
                    i = d.n(i).prev;
                }
                let mut s = String::new();
                while is(i) {
                    s += &d.text_of(i);
                    i = d.n(i).next;
                }
                Ok(vm.str(&s))
            });
            link!(vm, o, "assignedSlot", assigned_slot);
        }
        "DocumentType" => {
            get(vm, o, "name", |vm, t, _| {
                let i = node(vm, t)?;
                let s = if let Data::Doctype(d) = &pg().d.n(i).data { d.0.clone() } else { String::new() };
                Ok(vm.str(&s))
            });
            get(vm, o, "publicId", |vm, t, _| {
                let i = node(vm, t)?;
                let s = if let Data::Doctype(d) = &pg().d.n(i).data { d.1.clone() } else { String::new() };
                Ok(vm.str(&s))
            });
            get(vm, o, "systemId", |vm, t, _| {
                let i = node(vm, t)?;
                let s = if let Data::Doctype(d) = &pg().d.n(i).data { d.2.clone() } else { String::new() };
                Ok(vm.str(&s))
            });
        }
        "Element" => element(vm, o),
        "Document" => document(vm, o),
        "DocumentFragment" => m(vm, o, "getElementById", 1, |vm, t, x| {
            let i = node(vm, t)?;
            let s = sarg(vm, x, 0)?;
            let d = &pg().d;
            let k = d.descend(i).find(|k| d.attr(*k, "id") == Some(&s)).unwrap_or(0);
            Ok(wrap(vm, k))
        }),
        "ShadowRoot" => {
            get(vm, o, "host", |vm, t, _| {
                let i = node(vm, t)?;
                let h = pg().d.host_of(i);
                Ok(wrap(vm, h))
            });
            get(vm, o, "mode", |vm, t, _| {
                let i = node(vm, t)?;
                let d = &pg().d;
                Ok(vm.str(if d.ex(d.host_of(i)).is_some_and(|x| x.closed_shadow) { "closed" } else { "open" }))
            });
            put(vm, o, "delegatesFocus", Value::FALSE);
            gs(
                vm,
                o,
                "innerHTML",
                |vm, t, _| {
                    let i = node(vm, t)?;
                    let s = pg().d.inner_html(i);
                    Ok(vm.str(&s))
                },
                |vm, t, x| {
                    let i = node(vm, t)?;
                    let s = sarg(vm, x, 0)?;
                    set_inner(vm, i, &s);
                    Ok(Value::UNDEF)
                },
            );
            get(vm, o, "activeElement", |vm, t, _| {
                let i = node(vm, t)?;
                let d = &pg().d;
                let mut f = d.focus;
                while f != 0 && d.root(f) != i {
                    f = d.host_of(d.root(f));
                }
                Ok(wrap(vm, f))
            });
            point_methods(vm, o);
            sheets_props(vm, o);
        }
        "HTMLCollection" | "NodeList" => {
            get(vm, o, "length", |vm, t, _| {
                let c = coll_of(vm, t)?;
                Ok(Value::int(c.list(&pg().d).len() as i32))
            });
            m(vm, o, "item", 1, |vm, t, x| {
                let c = coll_of(vm, t)?;
                let i = vm.to_num(arg(x, 0))? as usize;
                let k = c.list(&pg().d).get(i).copied().unwrap_or(0);
                Ok(wrap(vm, k))
            });
            let ap = vm.protos[js::P::Array as usize];
            let vals = vm.get_str(ap, "values").unwrap();
            let it = vm.sym.iterator.key;
            vm.define(o, it, vals, WC);
            if name == "NodeList" {
                for n in ["forEach", "keys", "entries", "values"] {
                    let v = vm.get_str(ap, n).unwrap();
                    let k = vm.intern(n);
                    vm.define(o, k, v, WEC);
                }
            } else {
                m(vm, o, "namedItem", 1, |vm, t, x| {
                    let n = sarg(vm, x, 0)?;
                    let c = coll_of(vm, t)?;
                    let d = &pg().d;
                    let i = c
                        .list(d)
                        .iter()
                        .copied()
                        .find(|i| d.attr(*i, "id") == Some(&n) || d.attr(*i, "name") == Some(&n))
                        .unwrap_or(0);
                    Ok(wrap(vm, i))
                });
            }
        }
        "HTMLOptionsCollection" => {
            gs(
                vm,
                o,
                "selectedIndex",
                |vm, t, _| {
                    let r = coll_of(vm, t)?.root;
                    let d = &pg().d;
                    let s = d.selected(r);
                    Ok(Value::int(d.options(r).iter().position(|k| *k == s).map_or(-1, |i| i as i32)))
                },
                |vm, t, x| {
                    let r = coll_of(vm, t)?.root;
                    let i = vm.to_num(arg(x, 0))?;
                    let k = pg().d.options(r).get(i as usize).copied().filter(|_| i >= 0.0).unwrap_or(0);
                    select(pg(), r, k);
                    Ok(Value::UNDEF)
                },
            );
            m(vm, o, "add", 1, |vm, t, x| {
                let r = coll_of(vm, t)?.root;
                let i = node_arg(vm, x, 0)?;
                insert(vm, r, i, 0)?;
                Ok(Value::UNDEF)
            });
            m(vm, o, "remove", 1, |vm, t, x| {
                let r = coll_of(vm, t)?.root;
                let i = vm.to_num(arg(x, 0))? as usize;
                if let Some(k) = pg().d.options(r).get(i).copied() {
                    pg().d.detach(k);
                    after_dom(vm);
                }
                Ok(Value::UNDEF)
            });
        }
        _ => {}
    }
}
fn assigned_slot(d: &Dom, i: Id) -> Id {
    let p = d.n(i).parent;
    if p != 0 && d.ex(p).is_some_and(|x| x.shadow != 0) {
        crate::style::flat_parent(d, i)
    } else {
        0
    }
}
fn equal(d: &Dom, a: Id, b: Id) -> bool {
    let same = match (&d.n(a).data, &d.n(b).data) {
        (Data::Text(x), Data::Text(y)) | (Data::Comment(x), Data::Comment(y)) => x == y,
        (Data::Doctype(x), Data::Doctype(y)) => x == y,
        (Data::Element(x), Data::Element(y)) => {
            x.tag == y.tag
                && x.ns == y.ns
                && x.attrs.len() == y.attrs.len()
                && x.attrs.iter().all(|z| y.attrs.contains(z))
        }
        (Data::Document, Data::Document) | (Data::Fragment(_), Data::Fragment(_)) => true,
        _ => false,
    };
    if !same {
        return false;
    }
    let (x, y): (Vec<Id>, Vec<Id>) = (d.kids(a).collect(), d.kids(b).collect());
    x.len() == y.len() && x.iter().zip(&y).all(|(a, b)| equal(d, *a, *b))
}
/// True when `a` comes before `b` in tree order.
pub fn order(d: &Dom, a: Id, b: Id) -> bool {
    let up = |mut i: Id| {
        let mut v = vec![i];
        while d.n(i).parent != 0 {
            i = d.n(i).parent;
            v.push(i);
        }
        v.reverse();
        v
    };
    let (x, y) = (up(a), up(b));
    let k = x.iter().zip(&y).take_while(|(a, b)| a == b).count();
    if k == x.len() {
        return true;
    }
    if k == y.len() {
        return false;
    }
    let mut s = d.n(x[k]).next;
    while s != 0 {
        if s == y[k] {
            return true;
        }
        s = d.n(s).next;
    }
    false
}
fn parent_node(vm: &mut Vm, o: Obj) {
    get(vm, o, "children", |vm, t, _| cached(vm, t, Kind::Children));
    link!(vm, o, "firstElementChild", |d, i| d.kid_elems(i).next().unwrap_or(0));
    link!(vm, o, "lastElementChild", |d, i| {
        let l = d.n(i).last;
        if l == 0 || d.elem(l).is_some() {
            l
        } else {
            next_el(d, l, true)
        }
    });
    get(vm, o, "childElementCount", |vm, t, _| {
        let i = node(vm, t)?;
        Ok(Value::int(pg().d.kid_elems(i).count() as i32))
    });
    m(vm, o, "append", 0, |vm, t, x| {
        let p = node(vm, t)?;
        let i = gather(vm, x)?;
        insert(vm, p, i, 0)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "prepend", 0, |vm, t, x| {
        let p = node(vm, t)?;
        let i = gather(vm, x)?;
        let f = pg().d.n(p).first;
        insert(vm, p, i, f)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "replaceChildren", 0, |vm, t, x| {
        let p = node(vm, t)?;
        let i = if x.is_empty() { 0 } else { gather(vm, x)? };
        let d = &mut pg().d;
        while d.n(p).first != 0 {
            let k = d.n(p).first;
            if k == i {
                break;
            }
            drop_node(d, k);
        }
        if i != 0 {
            insert(vm, p, i, 0)?;
        } else {
            after_dom(vm);
        }
        Ok(Value::UNDEF)
    });
    m(vm, o, "moveBefore", 2, |vm, t, x| {
        let p = node(vm, t)?;
        let i = node_arg(vm, x, 0)?;
        let b = if arg(x, 1).is_nullish() { 0 } else { node_arg(vm, x, 1)? };
        insert(vm, p, i, b)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "querySelector", 1, |vm, t, x| {
        let i = node(vm, t)?;
        need(vm, x, 1)?;
        let s = sarg(vm, x, 0)?;
        let r = query(vm, i, &s, false)?;
        Ok(wrap(vm, r.first().copied().unwrap_or(0)))
    });
    m(vm, o, "querySelectorAll", 1, |vm, t, x| {
        let i = node(vm, t)?;
        need(vm, x, 1)?;
        let s = sarg(vm, x, 0)?;
        let r = query(vm, i, &s, true)?;
        Ok(list(vm, r))
    });
}
fn child_node(vm: &mut Vm, o: Obj) {
    m(vm, o, "remove", 0, |vm, t, _| {
        let i = node(vm, t)?;
        pg().d.detach(i);
        after_dom(vm);
        Ok(Value::UNDEF)
    });
    m(vm, o, "before", 0, |vm, t, x| {
        let i = node(vm, t)?;
        let p = pg().d.n(i).parent;
        if p == 0 {
            return Ok(Value::UNDEF);
        }
        let mut at = i;
        for v in x {
            if *v == t {
                at = pg().d.n(i).next;
            }
        }
        let k = gather(vm, x)?;
        insert(vm, p, k, at)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "after", 0, |vm, t, x| {
        let i = node(vm, t)?;
        let p = pg().d.n(i).parent;
        if p == 0 {
            return Ok(Value::UNDEF);
        }
        let k = gather(vm, x)?;
        let mut n = pg().d.n(i).next;
        if n == k {
            n = pg().d.n(k).next;
        }
        insert(vm, p, k, n)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "replaceWith", 0, |vm, t, x| {
        let i = node(vm, t)?;
        let p = pg().d.n(i).parent;
        if p == 0 {
            return Ok(Value::UNDEF);
        }
        if x.is_empty() {
            pg().d.detach(i);
            after_dom(vm);
            return Ok(Value::UNDEF);
        }
        if x.len() == 1 && x[0] == t {
            return Ok(Value::UNDEF);
        }
        let k = gather(vm, x)?;
        let mut n = pg().d.n(i).next;
        if n == k {
            n = pg().d.n(k).next;
        }
        if pg().d.n(i).parent == p {
            pg().d.detach(i);
        }
        insert(vm, p, k, n)?;
        Ok(Value::UNDEF)
    });
    link!(vm, o, "nextElementSibling", |d, i| next_el(d, i, false));
    link!(vm, o, "previousElementSibling", |d, i| next_el(d, i, true));
}
/// Attribute changes that also have to update script-side state.
pub fn set_attr(vm: &mut Vm, i: Id, n: &str, v: &str) {
    pg().d.set_attr(i, n, v);
    if n.starts_with("on") {
        handler_changed(vm, i, n);
    }
    if n == "width" || n == "height" {
        crate::elem::canvas_resized(pg(), i);
    }
    after_dom(vm);
}
pub fn remove_attr(vm: &mut Vm, i: Id, n: &str) {
    pg().d.remove_attr(i, n);
    if n.starts_with("on") {
        handler_changed(vm, i, n);
    }
    after_dom(vm);
}
fn attr_name(vm: &mut Vm, i: Id, x: &[Value], k: usize) -> Res<String> {
    let s = sarg(vm, x, k)?;
    Ok(if pg().d.elem(i).is_some_and(|e| e.ns == Ns::Html) && s.bytes().any(|b| b.is_ascii_uppercase()) {
        s.to_ascii_lowercase()
    } else {
        s
    })
}
fn valid_name(s: &str) -> bool {
    !s.is_empty()
        && !s.contains(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>' | '=' | '<' | '"' | '\'' | '\0'))
}
fn by_tag(vm: &mut Vm, i: Id, s: &str) -> Value {
    let l = s.to_ascii_lowercase();
    live(vm, Kind::Tag, i, vec![Name::new(s), Name::new(&l)], s == "*")
}
fn by_class(vm: &mut Vm, i: Id, s: &str) -> Value {
    let v = s.split_ascii_whitespace().map(Name::new).collect();
    live(vm, Kind::Class, i, v, false)
}
fn rect_obj(vm: &mut Vm, r: Rect) -> Res {
    let a = [r.x, r.y, r.w, r.h].map(|v| Value::num(v as f64));
    lib(vm, 4, "makeRect", &a)
}
fn element(vm: &mut Vm, o: Obj) {
    get(vm, o, "tagName", |vm, t, _| {
        let i = node(vm, t)?;
        let e = pg().d.elem(i).unwrap();
        let s = if e.ns == Ns::Html { e.tag.s().to_ascii_uppercase() } else { e.tag.s().into() };
        Ok(vm.str(&s))
    });
    get(vm, o, "localName", |vm, t, _| {
        let i = node(vm, t)?;
        Ok(vm.str(pg().d.tag(i)))
    });
    get(vm, o, "prefix", |_, _, _| Ok(Value::NULL));
    get(vm, o, "namespaceURI", |vm, t, _| {
        let i = node(vm, t)?;
        Ok(vm.str(match pg().d.elem(i).unwrap().ns {
            Ns::Html => "http://www.w3.org/1999/xhtml",
            Ns::Svg => "http://www.w3.org/2000/svg",
            Ns::Math => "http://www.w3.org/1998/Math/MathML",
        }))
    });
    m(vm, o, "getAttribute", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let n = attr_name(vm, i, x, 0)?;
        let s = pg().d.attr(i, &n);
        match s {
            Some(s) => Ok(vm.str(s)),
            None => Ok(Value::NULL),
        }
    });
    m(vm, o, "getAttributeNS", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let n = sarg(vm, x, 1)?;
        let d = &pg().d;
        let s = d.attr(i, &n).or_else(|| d.attr(i, &format!("xlink:{n}"))).map(String::from);
        Ok(opt_str(vm, s))
    });
    m(vm, o, "setAttribute", 2, |vm, t, x| {
        let i = node(vm, t)?;
        need(vm, x, 2)?;
        let n = attr_name(vm, i, x, 0)?;
        let v = sarg(vm, x, 1)?;
        if !valid_name(&n) {
            let s = format!("'{n}' is not a valid attribute name.");
            return dom_err(vm, "InvalidCharacterError", &s);
        }
        set_attr(vm, i, &n, &v);
        Ok(Value::UNDEF)
    });
    m(vm, o, "setAttributeNS", 3, |vm, t, x| {
        let i = node(vm, t)?;
        let n = sarg(vm, x, 1)?;
        let v = sarg(vm, x, 2)?;
        let n = n.strip_prefix("xlink:").unwrap_or(&n).to_string();
        set_attr(vm, i, &n, &v);
        Ok(Value::UNDEF)
    });
    m(vm, o, "removeAttribute", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let n = attr_name(vm, i, x, 0)?;
        remove_attr(vm, i, &n);
        Ok(Value::UNDEF)
    });
    m(vm, o, "removeAttributeNS", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let n = sarg(vm, x, 1)?;
        remove_attr(vm, i, &n);
        Ok(Value::UNDEF)
    });
    m(vm, o, "hasAttribute", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let n = attr_name(vm, i, x, 0)?;
        Ok(Value::bool(pg().d.attr(i, &n).is_some()))
    });
    m(vm, o, "hasAttributeNS", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let n = sarg(vm, x, 1)?;
        Ok(Value::bool(pg().d.attr(i, &n).is_some()))
    });
    m(vm, o, "hasAttributes", 0, |vm, t, _| {
        let i = node(vm, t)?;
        Ok(Value::bool(!pg().d.elem(i).unwrap().attrs.is_empty()))
    });
    m(vm, o, "toggleAttribute", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let n = attr_name(vm, i, x, 0)?;
        let has = pg().d.attr(i, &n).is_some();
        let want = if x.len() > 1 && !x[1].is_undef() { x[1].truthy() } else { !has };
        if want && !has {
            set_attr(vm, i, &n, "");
        } else if !want && has {
            remove_attr(vm, i, &n);
        }
        Ok(Value::bool(want))
    });
    m(vm, o, "getAttributeNames", 0, |vm, t, _| {
        let i = node(vm, t)?;
        let v: Vec<Value> = pg().d.elem(i).unwrap().attrs.iter().map(|a| a.0.s()).map(|s| vm.str(s)).collect();
        Ok(Value::obj(vm.new_array(v)))
    });
    get(vm, o, "attributes", |vm, t, _| {
        node(vm, t)?;
        lib(vm, 4, "attributes", &[t])
    });
    m(vm, o, "getAttributeNode", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let n = attr_name(vm, i, x, 0)?;
        let s = vm.str(&n);
        lib(vm, 4, "attrNode", &[t, s])
    });
    m(vm, o, "setAttributeNode", 1, |vm, t, x| lib(vm, 4, "setAttrNode", &[t, arg(x, 0)]));
    m(vm, o, "removeAttributeNode", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let n = opt(vm, arg(x, 0), "name")?;
        let n = vm.to_rust(n)?;
        remove_attr(vm, i, &n);
        Ok(arg(x, 0))
    });
    get(vm, o, "classList", |vm, t, _| {
        let i = node(vm, t)?;
        crate::elem::token_list(vm, t.as_obj(), i, "class")
    });
    let k = vm.intern("classList");
    let _ = k;
    m(vm, o, "getElementsByTagName", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        Ok(by_tag(vm, i, &s))
    });
    m(vm, o, "getElementsByTagNameNS", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 1)?;
        Ok(by_tag(vm, i, &s))
    });
    m(vm, o, "getElementsByClassName", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        Ok(by_class(vm, i, &s))
    });
    m(vm, o, "matches", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        let v = selectors(vm, &s)?;
        let d = &pg().d;
        let sc = scope(d, i);
        Ok(Value::bool(v.iter().any(|s| css::matches(d, i, s, if sc != 0 { sc } else { i }))))
    });
    let f = vm.get_str(o, "matches").unwrap();
    put(vm, o, "webkitMatchesSelector", f);
    m(vm, o, "closest", 1, |vm, t, x| {
        let mut i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        let v = selectors(vm, &s)?;
        let d = &pg().d;
        let sc = scope(d, i);
        let me = i;
        while i != 0 && d.elem(i).is_some() {
            if v.iter().any(|s| css::matches(d, i, s, if sc != 0 { sc } else { me })) {
                return Ok(wrap(vm, i));
            }
            i = d.n(i).parent;
        }
        Ok(Value::NULL)
    });
    gs(
        vm,
        o,
        "innerHTML",
        |vm, t, _| {
            let i = node(vm, t)?;
            let s = pg().d.inner_html(i);
            Ok(vm.str(&s))
        },
        |vm, t, x| {
            let i = node(vm, t)?;
            let s = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
            set_inner(vm, i, &s);
            Ok(Value::UNDEF)
        },
    );
    m(vm, o, "getHTML", 0, |vm, t, _| {
        let i = node(vm, t)?;
        let s = pg().d.inner_html(i);
        Ok(vm.str(&s))
    });
    m(vm, o, "setHTMLUnsafe", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        set_inner(vm, i, &s);
        Ok(Value::UNDEF)
    });
    gs(
        vm,
        o,
        "outerHTML",
        |vm, t, _| {
            let i = node(vm, t)?;
            let s = pg().d.outer_html(i);
            Ok(vm.str(&s))
        },
        |vm, t, x| {
            let i = node(vm, t)?;
            let s = sarg(vm, x, 0)?;
            let d = &mut pg().d;
            let p = d.n(i).parent;
            if p == 0 {
                return Ok(Value::UNDEF);
            }
            let f = crate::html::fragment(d, &s, if d.elem(p).is_some() { p } else { d.body() });
            no_scripts(d, f);
            let n = d.n(i).next;
            d.detach(i);
            d.insert(p, f, n);
            after_dom(vm);
            Ok(Value::UNDEF)
        },
    );
    fn adjacent(vm: &mut Vm, i: Id, w: &str, k: Id) -> Res<bool> {
        let (p, first, next) = {
            let n = pg().d.n(i);
            (n.parent, n.first, n.next)
        };
        match &w.to_ascii_lowercase()[..] {
            "beforebegin" => {
                if p == 0 {
                    return Ok(false);
                }
                insert(vm, p, k, i)?
            }
            "afterbegin" => insert(vm, i, k, first)?,
            "beforeend" => insert(vm, i, k, 0)?,
            "afterend" => {
                if p == 0 {
                    return Ok(false);
                }
                insert(vm, p, k, next)?
            }
            _ => {
                return dom_err(
                    vm,
                    "SyntaxError",
                    "The value provided is not one of 'beforebegin', 'afterbegin', 'beforeend', or 'afterend'.",
                )
            }
        }
        Ok(true)
    }
    m(vm, o, "insertAdjacentHTML", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let (w, s) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        let d = &mut pg().d;
        let ctx = if w.to_ascii_lowercase().ends_with("begin") && w.to_ascii_lowercase().starts_with("before")
            || w.eq_ignore_ascii_case("afterend")
        {
            d.n(i).parent
        } else {
            i
        };
        let ctx = if d.elem(ctx).is_some() { ctx } else { d.body() };
        let f = crate::html::fragment(d, &s, ctx);
        no_scripts(d, f);
        adjacent(vm, i, &w, f)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "insertAdjacentElement", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let w = sarg(vm, x, 0)?;
        let k = node_arg(vm, x, 1)?;
        Ok(if adjacent(vm, i, &w, k)? { x[1] } else { Value::NULL })
    });
    m(vm, o, "insertAdjacentText", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let (w, s) = (sarg(vm, x, 0)?, sarg(vm, x, 1)?);
        let k = pg().d.text(&s);
        adjacent(vm, i, &w, k)?;
        Ok(Value::UNDEF)
    });
    m(vm, o, "getBoundingClientRect", 0, |vm, t, _| {
        let i = node(vm, t)?;
        let r = pg().layout().rect(i);
        rect_obj(vm, r)
    });
    m(vm, o, "getClientRects", 0, |vm, t, _| {
        let i = node(vm, t)?;
        let p = pg().layout();
        let mut v = vec![];
        if p.tree.of.contains_key(&i) {
            let r = p.rect(i);
            v.push(rect_obj(vm, r)?);
        }
        let a = vm.new_array(v);
        m(vm, a, "item", 1, |vm, t, x| {
            let k = vm.to_key(arg(x, 0))?;
            vm.get_v(t, k)
        });
        Ok(Value::obj(a))
    });
    // client*, scroll* and offsets
    macro_rules! size {
        ($n:expr, $f:expr) => {
            get(vm, o, $n, |vm, t, _| {
                let i = node(vm, t)?;
                let p = pg().layout();
                let f: fn(&Page, Id) -> f32 = $f;
                Ok(Value::num(f(p, i).round() as f64))
            })
        };
    }
    fn bx(p: &Page, i: Id) -> Option<&crate::layout::LBox> {
        p.tree.of.get(&i).map(|b| &p.tree.b[*b as usize])
    }
    size!("clientWidth", |p, i| if p.is_root(i) {
        p.vw
    } else {
        bx(p, i).map_or(0.0, |b| {
            if b.style.display() == K::Inline && b.kind != crate::layout::Kind::Replaced {
                0.0
            } else {
                b.w - b.style.border(1) - b.style.border(3)
            }
        })
    });
    size!("clientHeight", |p, i| if p.is_root(i) {
        p.vh
    } else {
        bx(p, i).map_or(0.0, |b| {
            if b.style.display() == K::Inline && b.kind != crate::layout::Kind::Replaced {
                0.0
            } else {
                b.h - b.style.border(0) - b.style.border(2)
            }
        })
    });
    size!("clientTop", |p, i| bx(p, i).map_or(0.0, |b| b.style.border(0)));
    size!("clientLeft", |p, i| bx(p, i).map_or(0.0, |b| b.style.border(3)));
    size!("scrollWidth", |p, i| if p.is_root(i) {
        p.tree.w.max(p.vw)
    } else {
        bx(p, i).map_or(0.0, |b| b.sw.max(b.w - b.style.border(1) - b.style.border(3)))
    });
    size!("scrollHeight", |p, i| if p.is_root(i) {
        p.tree.h.max(p.vh)
    } else {
        bx(p, i).map_or(0.0, |b| b.sh.max(b.h - b.style.border(0) - b.style.border(2)))
    });
    fn cur(p: &Page, i: Id) -> (f32, f32) {
        if p.is_root(i) {
            p.scroll
        } else {
            p.d.ex(i).map_or((0.0, 0.0), |e| e.scroll)
        }
    }
    fn to(p: &mut Page, i: Id, x: f32, y: f32) {
        if p.is_root(i) {
            p.scroll_to(x, y);
        } else {
            p.scroll_el(i, x, y);
        }
    }
    gs(
        vm,
        o,
        "scrollTop",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::num(cur(pg().layout(), i).1 as f64))
        },
        |vm, t, x| {
            let i = node(vm, t)?;
            let v = farg(vm, x, 0)?;
            let c = cur(pg(), i);
            to(pg(), i, c.0, if v.is_finite() { v } else { 0.0 });
            Ok(Value::UNDEF)
        },
    );
    gs(
        vm,
        o,
        "scrollLeft",
        |vm, t, _| {
            let i = node(vm, t)?;
            Ok(Value::num(cur(pg().layout(), i).0 as f64))
        },
        |vm, t, x| {
            let i = node(vm, t)?;
            let v = farg(vm, x, 0)?;
            let c = cur(pg(), i);
            to(pg(), i, if v.is_finite() { v } else { 0.0 }, c.1);
            Ok(Value::UNDEF)
        },
    );
    m(vm, o, "scrollTo", 0, |vm, t, x| {
        let i = node(vm, t)?;
        let c = cur(pg(), i);
        let (a, b) = scroll_args(vm, x, c, false)?;
        to(pg(), i, a, b);
        Ok(Value::UNDEF)
    });
    let f = vm.get_str(o, "scrollTo").unwrap();
    put(vm, o, "scroll", f);
    m(vm, o, "scrollBy", 0, |vm, t, x| {
        let i = node(vm, t)?;
        let c = cur(pg(), i);
        let (a, b) = scroll_args(vm, x, c, true)?;
        to(pg(), i, a, b);
        Ok(Value::UNDEF)
    });
    m(vm, o, "scrollIntoView", 0, |vm, t, x| {
        let i = node(vm, t)?;
        let a = arg(x, 0);
        let how = if let Some(q) = a.to_obj() {
            let b = vm.get_str(q, "block")?;
            if b.is_undef() {
                "start".into()
            } else {
                vm.to_rust(b)?
            }
        } else if a == Value::FALSE {
            "end".into()
        } else {
            "start".to_string()
        };
        let p = pg().layout();
        let place = |a: f32, h: f32, v: f32| match &how[..] {
            "center" => a + h / 2.0 - v / 2.0,
            "end" => a + h - v,
            "nearest" => {
                if a < 0.0 {
                    a
                } else if a + h > v {
                    a + h - v
                } else {
                    0.0
                }
            }
            _ => a,
        };
        let mut q = p.d.n(i).parent;
        while q != 0 && q != DOC {
            if !p.is_root(q)
                && q != p.d.body()
                && p.scroll_max(q).1 > 0.0
                && p.d.elem(q).and_then(|e| e.style.as_ref()).is_some_and(|s| s.clips())
            {
                let (r, z) = (p.rect(i), p.rect(q));
                let s = cur(p, q);
                let y = s.1 + place(r.y - z.y, r.h, z.h);
                p.scroll_el(q, s.0, y);
            }
            q = p.d.n(q).parent;
        }
        let r = p.rect(i);
        let s = p.scroll;
        let y = s.1 + place(r.y, r.h, p.vh);
        let x = if r.x < 0.0 || r.x + r.w > p.vw { s.0 + r.x } else { s.0 };
        p.scroll_to(x, y);
        Ok(Value::UNDEF)
    });
    let f = vm.get_str(o, "scrollIntoView").unwrap();
    put(vm, o, "scrollIntoViewIfNeeded", f);
    m(vm, o, "attachShadow", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let md = opt(vm, arg(x, 0), "mode")?;
        let md = vm.to_rust(md)?;
        if pg().d.ex(i).is_some_and(|x| x.shadow != 0) {
            return dom_err(
                vm,
                "NotSupportedError",
                "Shadow root cannot be created on a host which already hosts a shadow tree.",
            );
        }
        let d = &mut pg().d;
        if !d.tag(i).contains('-')
            && !matches!(
                d.tag(i),
                "article"
                    | "aside"
                    | "blockquote"
                    | "body"
                    | "div"
                    | "footer"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "header"
                    | "main"
                    | "nav"
                    | "p"
                    | "section"
                    | "span"
            )
        {
            return dom_err(vm, "NotSupportedError", "This element does not support attachShadow");
        }
        let f = d.alloc(Data::Fragment(i));
        let e = d.extra(i);
        e.shadow = f;
        e.closed_shadow = md == "closed";
        d.version += 1;
        d.style_version += 1;
        Ok(wrap(vm, f))
    });
    get(vm, o, "shadowRoot", |vm, t, _| {
        let i = node(vm, t)?;
        let s = pg().d.ex(i).map_or(0, |x| if x.closed_shadow { 0 } else { x.shadow });
        Ok(wrap(vm, s))
    });
    link!(vm, o, "assignedSlot", assigned_slot);
    for n in ["setPointerCapture", "releasePointerCapture"] {
        m(vm, o, n, 1, |_, _, _| Ok(Value::UNDEF));
    }
    m(vm, o, "hasPointerCapture", 1, |_, _, _| Ok(Value::FALSE));
    m(vm, o, "requestFullscreen", 0, |vm, _, _| {
        let e = lib(vm, 4, "fail", &[])?;
        Ok(e)
    });
    m(vm, o, "checkVisibility", 0, |vm, t, _| {
        let i = node(vm, t)?;
        Ok(Value::bool(pg().layout().tree.of.contains_key(&i)))
    });
    m(vm, o, "animate", 1, |vm, t, x| lib(vm, 5, "animate", &[t, arg(x, 0), arg(x, 1)]));
    m(vm, o, "getAnimations", 0, |vm, t, _| lib(vm, 5, "animationsOf", &[t]));
    m(vm, o, "computedStyleMap", 0, |vm, t, _| lib(vm, 5, "styleMap", &[t]));
    handlers(vm, o, GLOBAL_HANDLERS);
}
fn scope(d: &Dom, i: Id) -> Id {
    let r = d.root(i);
    if r == DOC {
        0
    } else {
        d.host_of(r)
    }
}
fn point_methods(vm: &mut Vm, o: Obj) {
    m(vm, o, "elementFromPoint", 2, |vm, t, x| {
        let r = node(vm, t)?;
        let (a, b) = (farg(vm, x, 0)?, farg(vm, x, 1)?);
        let p = pg();
        if a < 0.0 || b < 0.0 || a > p.vw || b > p.vh {
            return Ok(Value::NULL);
        }
        let h = p.hit(a, b).node;
        let mut i = p.elem_at(h);
        while i != 0 && p.d.root(i) != r {
            i = p.d.host_of(p.d.root(i));
        }
        Ok(wrap(vm, i))
    });
    m(vm, o, "elementsFromPoint", 2, |vm, t, x| {
        node(vm, t)?;
        let (a, b) = (farg(vm, x, 0)?, farg(vm, x, 1)?);
        let p = pg();
        let h = p.hit(a, b).node;
        let mut i = p.elem_at(h);
        let mut v = vec![];
        while i != 0 && i != DOC {
            if p.d.elem(i).is_some() && p.rect(i).has(a, b) {
                v.push(i);
            }
            i = crate::style::flat_parent(&p.d, i);
        }
        let v = wraps(vm, &v);
        Ok(Value::obj(vm.new_array(v)))
    });
}
fn sheets_props(vm: &mut Vm, o: Obj) {
    get(vm, o, "styleSheets", |vm, t, _| lib(vm, 5, "sheetsOf", &[t]));
    gs(
        vm,
        o,
        "adoptedStyleSheets",
        |vm, t, _| lib(vm, 5, "getAdopted", &[t]),
        |vm, t, x| lib(vm, 5, "setAdopted", &[t, arg(x, 0)]),
    );
}
fn title(d: &Dom, r: Id) -> Id {
    d.descend(r).find(|k| d.is_html(*k, "title")).unwrap_or(0)
}
pub fn page_title(d: &Dom) -> String {
    let t = title(d, DOC);
    if t == 0 {
        String::new()
    } else {
        d.text_of(t).split_ascii_whitespace().collect::<Vec<_>>().join(" ")
    }
}
fn document(vm: &mut Vm, o: Obj) {
    link!(vm, o, "documentElement", |d, i| d.kid_elems(i).next().unwrap_or(0));
    link!(vm, o, "head", |d, i| {
        let h = d.kid_elems(i).next().unwrap_or(0);
        if h == 0 {
            0
        } else {
            d.kids(h).find(|k| d.is_html(*k, "head")).unwrap_or(0)
        }
    });
    link!(vm, o, "doctype", |d, i| d.kids(i).find(|k| matches!(d.n(*k).data, Data::Doctype(_))).unwrap_or(0));
    link!(vm, o, "scrollingElement", |d, _| if d.quirks { d.body() } else { d.html() });
    link!(vm, o, "currentScript", |_, _| pg().current);
    link!(vm, o, "activeElement", |d, i| {
        if i != DOC {
            return 0;
        }
        let mut f = d.focus;
        while f != 0 && d.root(f) != DOC {
            f = d.host_of(d.root(f));
        }
        if f != 0 {
            f
        } else {
            d.body()
        }
    });
    gs(
        vm,
        o,
        "body",
        |vm, t, _| {
            let i = node(vm, t)?;
            let d = &pg().d;
            let h = d.kid_elems(i).next().unwrap_or(0);
            let b = if h == 0 { 0 } else { d.kids(h).find(|k| matches!(d.tag(*k), "body" | "frameset")).unwrap_or(0) };
            Ok(wrap(vm, b))
        },
        |vm, t, x| {
            node(vm, t)?;
            let i = node_arg(vm, x, 0)?;
            let (h, b) = (pg().d.html(), pg().d.body());
            if b != 0 {
                pg().d.detach(b);
            }
            insert(vm, h, i, 0)?;
            Ok(Value::UNDEF)
        },
    );
    gs(
        vm,
        o,
        "title",
        |vm, t, _| {
            let i = node(vm, t)?;
            let d = &pg().d;
            let t = title(d, i);
            let s = if t == 0 {
                String::new()
            } else {
                d.text_of(t).split_ascii_whitespace().collect::<Vec<_>>().join(" ")
            };
            Ok(vm.str(&s))
        },
        |vm, t, x| {
            let i = node(vm, t)?;
            let s = sarg(vm, x, 0)?;
            let mut k = title(&pg().d, i);
            if k == 0 {
                let h = pg().d.head();
                if h == 0 {
                    return Ok(Value::UNDEF);
                }
                k = pg().d.create("title");
                pg().d.append(h, k);
            }
            set_text_content(vm, k, &s);
            Ok(Value::UNDEF)
        },
    );
    get(vm, o, "readyState", |vm, _, _| Ok(vm.str(["loading", "interactive", "complete"][pg().ready as usize])));
    get(vm, o, "URL", |vm, _, _| Ok(vm.str(&pg().url.href())));
    get(vm, o, "documentURI", |vm, _, _| Ok(vm.str(&pg().url.href())));
    get(vm, o, "domain", |vm, _, _| Ok(vm.str(&pg().url.part("hostname"))));
    get(vm, o, "referrer", |vm, _, _| Ok(vm.str(&pg().referrer)));
    get(vm, o, "characterSet", |vm, _, _| Ok(vm.str("UTF-8")));
    get(vm, o, "charset", |vm, _, _| Ok(vm.str("UTF-8")));
    get(vm, o, "inputEncoding", |vm, _, _| Ok(vm.str("UTF-8")));
    get(vm, o, "contentType", |vm, _, _| Ok(vm.str("text/html")));
    get(vm, o, "compatMode", |vm, _, _| Ok(vm.str(if pg().d.quirks { "BackCompat" } else { "CSS1Compat" })));
    get(vm, o, "hidden", |_, _, _| Ok(Value::FALSE));
    get(vm, o, "visibilityState", |vm, _, _| Ok(vm.str("visible")));
    get(vm, o, "defaultView", |vm, t, _| Ok(if node(vm, t)? == DOC { Value::obj(vm.global) } else { Value::NULL }));
    get(vm, o, "lastModified", |vm, _, _| Ok(vm.str("01/01/2000 00:00:00")));
    get(vm, o, "fullscreenElement", |_, _, _| Ok(Value::NULL));
    get(vm, o, "fullscreenEnabled", |_, _, _| Ok(Value::FALSE));
    get(vm, o, "pictureInPictureEnabled", |_, _, _| Ok(Value::FALSE));
    get(vm, o, "prerendering", |_, _, _| Ok(Value::FALSE));
    gs(
        vm,
        o,
        "cookie",
        |vm, _, _| {
            let p = pg();
            let s = if p.url.scheme.starts_with("http") { p.net.cookies(&p.url, true) } else { String::new() };
            Ok(vm.str(&s))
        },
        |vm, _, x| {
            let s = sarg(vm, x, 0)?;
            let p = pg();
            if p.url.scheme.starts_with("http") {
                p.net.set_cookie(&p.url, &s, true);
                p.env.dirty.set(true);
            }
            Ok(Value::UNDEF)
        },
    );
    gs(vm, o, "designMode", |vm, _, _| Ok(vm.str("off")), |_, _, _| Ok(Value::UNDEF));
    gs(
        vm,
        o,
        "dir",
        |vm, _, _| {
            let d = &pg().d;
            Ok(vm.str(d.attr(d.html(), "dir").unwrap_or("")))
        },
        |vm, _, x| {
            let s = sarg(vm, x, 0)?;
            let h = pg().d.html();
            set_attr(vm, h, "dir", &s);
            Ok(Value::UNDEF)
        },
    );
    for (n, k) in [
        ("forms", Kind::Forms),
        ("images", Kind::Images),
        ("links", Kind::Links),
        ("scripts", Kind::Scripts),
        ("anchors", Kind::Anchors),
    ] {
        let f: NativeFn = match k {
            Kind::Forms => |vm, t, _| cached(vm, t, Kind::Forms),
            Kind::Images => |vm, t, _| cached(vm, t, Kind::Images),
            Kind::Links => |vm, t, _| cached(vm, t, Kind::Links),
            Kind::Scripts => |vm, t, _| cached(vm, t, Kind::Scripts),
            _ => |vm, t, _| cached(vm, t, Kind::Anchors),
        };
        get(vm, o, n, f);
    }
    get(vm, o, "all", |vm, t, _| {
        let i = node(vm, t)?;
        Ok(by_tag(vm, i, "*"))
    });
    get(vm, o, "fonts", |vm, _, _| lib(vm, 5, "fontSet", &[]));
    get(vm, o, "timeline", |vm, _, _| lib(vm, 5, "timeline", &[]));
    get(vm, o, "implementation", |vm, _, _| lib(vm, 4, "implementation", &[]));
    m(vm, o, "getAnimations", 0, |vm, _, _| lib(vm, 5, "animationsOf", &[Value::NULL]));
    m(vm, o, "getElementById", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        let d = &mut pg().d;
        let k = if i == DOC { d.by_id(&s) } else { d.descend(i).find(|k| d.attr(*k, "id") == Some(&s)).unwrap_or(0) };
        Ok(wrap(vm, k))
    });
    m(vm, o, "getElementsByTagName", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        Ok(by_tag(vm, i, &s))
    });
    m(vm, o, "getElementsByTagNameNS", 2, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 1)?;
        Ok(by_tag(vm, i, &s))
    });
    m(vm, o, "getElementsByClassName", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        Ok(by_class(vm, i, &s))
    });
    m(vm, o, "getElementsByName", 1, |vm, t, x| {
        let i = node(vm, t)?;
        let s = sarg(vm, x, 0)?;
        Ok(live(vm, Kind::Name, i, vec![Name::new(&s)], false))
    });
    m(vm, o, "createElement", 1, |vm, t, x| {
        node(vm, t)?;
        need(vm, x, 1)?;
        let s = sarg(vm, x, 0)?.to_ascii_lowercase();
        if !valid_name(&s) || s.as_bytes()[0].is_ascii_digit() || s.starts_with(['-', '.']) {
            let m = format!("The tag name provided ('{s}') is not a valid name.");
            return dom_err(vm, "InvalidCharacterError", &m);
        }
        let i = pg().d.create(&s);
        let is = opt(vm, arg(x, 1), "is")?;
        if is.is_str() {
            let v = vm.to_rust(is)?;
            pg().d.set_attr(i, "is", &v);
        }
        let w = wrap(vm, i);
        if s.contains('-') || is.is_str() {
            upgrade(vm, i);
        }
        Ok(w)
    });
    m(vm, o, "createElementNS", 2, |vm, t, x| {
        node(vm, t)?;
        let ns = if arg(x, 0).is_null() { String::new() } else { sarg(vm, x, 0)? };
        let s = sarg(vm, x, 1)?;
        let n = match &ns[..] {
            "http://www.w3.org/2000/svg" => Ns::Svg,
            "http://www.w3.org/1998/Math/MathML" => Ns::Math,
            _ => Ns::Html,
        };
        let s = s.rsplit(':').next().unwrap_or(&s);
        let i = pg().d.create_ns(Name::new(s), n, vec![]);
        Ok(wrap(vm, i))
    });
    m(vm, o, "createTextNode", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let i = pg().d.text(&s);
        Ok(wrap(vm, i))
    });
    m(vm, o, "createComment", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let i = pg().d.alloc(Data::Comment(s));
        Ok(wrap(vm, i))
    });
    m(vm, o, "createDocumentFragment", 0, |vm, _, _| {
        let i = pg().d.alloc(Data::Fragment(0));
        Ok(wrap(vm, i))
    });
    m(vm, o, "createAttribute", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?;
        let s = vm.str(&s.to_ascii_lowercase());
        lib(vm, 4, "newAttr", &[s])
    });
    m(vm, o, "createEvent", 1, |vm, _, x| {
        let s = sarg(vm, x, 0)?.to_ascii_lowercase();
        let n = match &s[..] {
            "customevent" => "CustomEvent",
            "uievent" | "uievents" => "UIEvent",
            "mouseevent" | "mouseevents" => "MouseEvent",
            "keyboardevent" => "KeyboardEvent",
            "messageevent" => "MessageEvent",
            "focusevent" => "FocusEvent",
            "event" | "events" | "htmlevents" | "svgevents" => "Event",
            _ => return dom_err(vm, "NotSupportedError", "The provided event type is invalid."),
        };
        Ok(Value::obj(event(vm, n, "", 0, &[])))
    });
    m(vm, o, "createRange", 0, |vm, _, _| lib(vm, 4, "newRange", &[]));
    m(vm, o, "getSelection", 0, |vm, _, _| lib(vm, 4, "selection", &[]));
    m(vm, o, "createTreeWalker", 1, |vm, _, x| lib(vm, 4, "newWalker", &[arg(x, 0), arg(x, 1), arg(x, 2)]));
    m(vm, o, "createNodeIterator", 1, |vm, _, x| lib(vm, 4, "newIterator", &[arg(x, 0), arg(x, 1), arg(x, 2)]));
    m(vm, o, "evaluate", 2, |vm, _, x| lib(vm, 4, "xpath", x));
    m(vm, o, "importNode", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        let k = pg().d.clone_node(i, arg(x, 1).truthy());
        let w = wrap(vm, k);
        if !pg().custom.is_empty() {
            for q in pg().d.descend(k).chain([k]).collect::<Vec<_>>() {
                upgrade(vm, q);
            }
        }
        Ok(w)
    });
    m(vm, o, "adoptNode", 1, |vm, _, x| {
        let i = node_arg(vm, x, 0)?;
        pg().d.detach(i);
        after_dom(vm);
        Ok(x[0])
    });
    m(vm, o, "hasFocus", 0, |_, _, _| Ok(Value::TRUE));
    m(vm, o, "execCommand", 1, |vm, _, x| {
        let c = sarg(vm, x, 0)?.to_ascii_lowercase();
        if c == "copy" {
            let s = pg().selection();
            (pg().env.log)("copy", &s);
            return Ok(Value::TRUE);
        }
        Ok(Value::FALSE)
    });
    m(vm, o, "queryCommandSupported", 1, |vm, _, x| Ok(Value::bool(sarg(vm, x, 0)?.eq_ignore_ascii_case("copy"))));
    m(vm, o, "exitFullscreen", 0, |vm, _, _| lib(vm, 4, "fail", &[]));
    m(vm, o, "startViewTransition", 1, |vm, _, x| lib(vm, 5, "viewTransition", &[arg(x, 0)]));
    m(vm, o, "write", 0, |vm, _, x| doc_write(vm, x, ""));
    m(vm, o, "writeln", 0, |vm, _, x| doc_write(vm, x, "\n"));
    m(vm, o, "open", 0, |vm, t, _| {
        doc_open(vm);
        Ok(t)
    });
    m(vm, o, "close", 0, |vm, _, _| {
        if let Some(mut p) = pg().stream.take() {
            let d = &mut pg().d;
            let _ = p.run(d);
            after_dom(vm);
        }
        Ok(Value::UNDEF)
    });
    point_methods(vm, o);
    sheets_props(vm, o);
    handlers(vm, o, GLOBAL_HANDLERS);
    handlers(
        vm,
        o,
        "readystatechange visibilitychange DOMContentLoaded fullscreenchange pointerlockchange selectionchange",
    );
}
fn doc_open(vm: &mut Vm) {
    let p = pg();
    while p.d.n(DOC).first != 0 {
        let k = p.d.n(DOC).first;
        p.d.detach(k);
    }
    after_dom(vm);
    p.sheets.clear();
    p.order_sheets();
    p.stream = Some(Box::new(crate::html::Parser::new(String::new(), true)));
}
fn doc_write(vm: &mut Vm, x: &[Value], end: &str) -> Res {
    let mut s = String::new();
    for i in 0..x.len() {
        s += &sarg(vm, x, i)?;
    }
    s += end;
    let p = pg();
    if let Some(q) = &mut p.parser {
        q.write(&s);
        return Ok(Value::UNDEF);
    }
    if p.stream.is_none() {
        if p.ready == 0 {
            return Ok(Value::UNDEF);
        }
        doc_open(vm);
    }
    if let Some(mut q) = p.stream.take() {
        q.append_input(&s);
        loop {
            match q.run_partial(&mut p.d) {
                crate::html::Step::Script(i) => {
                    after_dom(vm);
                    prepare(vm, i, false);
                }
                _ => break,
            }
        }
        p.stream = Some(q);
        after_dom(vm);
    }
    Ok(Value::UNDEF)
}
