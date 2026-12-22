//! Box tree construction and layout: block, inline, float, positioned,
//! flex, grid, table and multi-column formatting.
use crate::css::*;
use crate::dom::*;
use crate::raster::Rect;
use crate::style::{flat_kids, Styler};
use crate::text::Tx;
use std::collections::HashMap;
use std::rc::Rc;

pub type Bid = u32;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Block,
    Inline,
    Text,
    Br,
    Replaced,
    Flex,
    Grid,
    Table,
    Group,
    Row,
    Cell,
    Caption,
    Col,
}
pub struct LBox {
    pub node: Id,
    pub pseudo: u8,
    pub kind: Kind,
    pub anon: bool,
    pub style: Rc<Style>,
    pub parent: Bid,
    pub kids: Vec<Bid>,
    /// Border box relative to the nearest non-inline ancestor's border box.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub pad: [f32; 4],
    pub ifc: Option<Box<Ifc>>,
    pub text: Option<Rc<str>>,
    pub marker: Option<Rc<str>>,
    /// Visual overflow relative to the border box.
    pub ink: Rect,
    /// Scrollable content size (padding box).
    pub sw: f32,
    pub sh: f32,
    last: Option<(Cs, f32, f32)>,
    mm: Option<(f32, f32)>,
    pub base: Option<f32>,
    pub inline: bool,
    /// Shared borders, for cells and tables with collapsed borders.
    pub col: Option<Box<[Side; 4]>>,
    /// Tracks taken over from the grid around a subgrid.
    sub: Option<Box<Sub>>,
}
/// Track sizes given by the outer grid, and the row sizes the content asked for.
#[derive(Default)]
struct Sub {
    cols: Option<Vec<f32>>,
    rows: Option<Vec<f32>>,
    want: Vec<f32>,
}
/// One resolved border; `draw` marks the cell that paints it.
#[derive(Clone, Copy)]
pub struct Side {
    pub w: f32,
    pub k: K,
    pub c: Color,
    pub draw: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cs {
    aw: f32,
    ah: Option<f32>,
    w: Option<f32>,
    h: Option<f32>,
    shrink: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fk {
    Text,
    /// Inline box piece; bits: has start edge, has end edge.
    Edge(u8),
    Atom,
    Ellipsis,
}
pub struct Frag {
    pub b: Bid,
    pub k: Fk,
    pub s: u32,
    pub e: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Baseline below y, and extra width per space.
    pub base: f32,
    pub extra: f32,
    /// The text runs from right to left.
    pub rtl: bool,
}
pub struct Line {
    pub y: f32,
    pub h: f32,
    pub base: f32,
    pub end: u32,
}
#[derive(Default)]
pub struct Ifc {
    pub text: String,
    pub frags: Vec<Frag>,
    pub lines: Vec<Line>,
}
/// Directions of the text of a block, only made when some of it runs from right
/// to left. `lv` has a level for each byte of the text with placeholders in it;
/// `text` and `atoms` lead from the block's own text and boxes to there.
struct Bidi {
    base: u8,
    lv: Vec<u8>,
    text: Vec<(u32, u32)>,
    atoms: HashMap<Bid, u32>,
}
impl Bidi {
    fn text(&self, at: u32) -> u8 {
        let i = self.text.partition_point(|t| t.0 <= at).max(1) - 1;
        let (a, b) = self.text[i];
        self.lv.get((b + at - a) as usize).copied().unwrap_or(self.base)
    }
}
enum It {
    Text(Bid, u32, u32),
    Open(Bid),
    Close(Bid),
    Atom(Bid),
    Br,
    Float(Bid),
    Abs(Bid),
    Block(Bid),
}
#[derive(Default)]
pub struct Floats {
    l: Vec<Rect>,
    r: Vec<Rect>,
}
impl Floats {
    fn band(&self, y: f32, h: f32, x0: f32, x1: f32) -> (f32, f32) {
        let (mut a, mut b) = (x0, x1);
        let hit = |r: &Rect| r.y < y + h.max(0.01) && r.y + r.h > y;
        for r in &self.l {
            if hit(r) {
                a = a.max(r.x + r.w);
            }
        }
        for r in &self.r {
            if hit(r) {
                b = b.min(r.x);
            }
        }
        (a, b)
    }
    /// The next y below `y` where a float ends.
    fn next(&self, y: f32) -> Option<f32> {
        self.l
            .iter()
            .chain(&self.r)
            .map(|r| r.y + r.h)
            .filter(|b| *b > y + 0.001)
            .fold(None, |a: Option<f32>, b| Some(a.map_or(b, |a| a.min(b))))
    }
    fn clear(&self, k: K, y: f32) -> f32 {
        let f = |v: &Vec<Rect>| v.iter().map(|r| r.y + r.h).fold(y, f32::max);
        match k {
            K::Left | K::InlineStart => f(&self.l),
            K::Right | K::InlineEnd => f(&self.r),
            K::Both => f(&self.l).max(f(&self.r)),
            _ => y,
        }
    }
    fn bottom(&self) -> f32 {
        self.clear(K::Both, 0.0)
    }
}
struct FlCtx<'a> {
    f: &'a mut Floats,
    x: f32,
    y: f32,
}
pub struct Layout<'a> {
    pub d: &'a Dom,
    pub st: &'a Styler,
    pub b: Vec<LBox>,
    vw: f32,
    vh: f32,
    counters: Vec<(Name, i32, u32)>,
    depth: u32,
    quotes: u32,
    /// The container whose sides are swapped while its children are placed.
    flip: Bid,
}
/// The finished tree. Box 0 is unused, box 1 is the initial containing block.
#[derive(Default)]
pub struct Tree {
    pub b: Vec<LBox>,
    pub of: std::collections::HashMap<Id, Bid>,
    pub w: f32,
    pub h: f32,
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef | 0x20000..=0x3ffff)
}
/// Whether a line may break between two non-space characters.
fn can_break(p: char, c: char) -> bool {
    match (p, c) {
        ('\u{200b}' | '\u{ad}', _) => true,
        ('-' | '\u{2010}', c) => c.is_alphabetic(),
        ('\u{2014}', _) => c != '\u{2014}',
        (_, '\u{2014}') => true,
        ('?', c) => c.is_alphanumeric(),
        _ => {
            (is_cjk(p) || is_cjk(c))
                && !matches!(
                    c,
                    '。' | '、'
                        | '，'
                        | '」'
                        | '）'
                        | '！'
                        | '？'
                        | '：'
                        | '；'
                        | '』'
                        | '】'
                        | ','
                        | '.'
                        | ')'
                        | '!'
                        | '?'
                        | ':'
                        | ';'
                        | 'ー'
                        | '”'
                        | '’'
                )
                && !matches!(p, '「' | '（' | '『' | '【' | '(' | '“' | '‘')
        }
    }
}
fn collapses(k: K) -> bool {
    matches!(k, K::Normal | K::Nowrap | K::PreLine)
}
fn wraps(s: &Style) -> bool {
    !matches!(s.k(P::WhiteSpace), K::Nowrap | K::Pre) && s.k(P::TextWrap) != K::Nowrap
}
pub fn line_height(s: &Style, tx: &Tx) -> f32 {
    match s.l(P::LineHeight) {
        Len::Num(n) => n * s.em(),
        Len::Px(p) => p,
        l if l.has_pct() => l.or0(s.em()),
        _ => {
            let (a, d, g) = tx.set.metrics(s.em());
            a + d + g
        }
    }
}
pub fn roman(mut n: i32) -> String {
    if n <= 0 || n >= 4000 {
        return n.to_string();
    }
    let mut o = String::new();
    for (v, s) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= v {
            o += s;
            n -= v;
        }
    }
    o
}
pub fn count(k: K, n: i32) -> String {
    let al = |b: u8, m: i32| {
        if n <= 0 {
            return n.to_string();
        }
        let mut n = n;
        let mut v = vec![];
        while n > 0 {
            n -= 1;
            v.push(char::from_u32(b as u32 + (n % m) as u32).unwrap());
            n /= m;
        }
        v.iter().rev().collect::<String>()
    };
    match k {
        K::LowerAlpha | K::LowerLatin => al(b'a', 26),
        K::UpperAlpha | K::UpperLatin => al(b'A', 26),
        K::LowerRoman => roman(n),
        K::UpperRoman => roman(n).to_uppercase(),
        K::DecimalLeadingZero => format!("{n:02}"),
        K::LowerGreek => char::from_u32(0x3b1 + (n - 1).max(0) as u32 % 24).unwrap().into(),
        K::Disc => "•".into(),
        K::Circle => "◦".into(),
        K::SquareL => "▪".into(),
        K::DisclosureOpen => "▾".into(),
        K::DisclosureClosed => "▸".into(),
        K::None => String::new(),
        _ => n.to_string(),
    }
}

pub fn run(d: &Dom, st: &Styler, vw: f32, vh: f32) -> Tree {
    let mut l = Layout { d, st, b: vec![], vw, vh, counters: vec![], depth: 0, quotes: 0, flip: 0 };
    let init = Rc::new({
        let mut s = Style::initial();
        s.set_k(P::Display, K::Block);
        s
    });
    l.new_box(0, Kind::Block, init.clone(), 0);
    let root = l.new_box(DOC, Kind::Block, init, 0);
    let h = d.html();
    if h != 0 {
        l.build(h, root);
    }
    l.fix_kids(root);
    for i in 1..l.b.len() as Bid {
        if l.b[i as usize].kind == Kind::Table && l.s(i).k(P::BorderCollapse) == K::Collapse {
            l.share_borders(i);
        }
    }
    l.layout(root, Cs { aw: vw, ah: Some(vh), w: Some(vw), h: None, shrink: false }, None);
    l.absolutes();
    l.extents();
    let b = l.b;
    let mut t = Tree { w: b[1].sw.max(vw), h: b[1].sh.max(vh), ..Default::default() };
    for (i, x) in b.iter().enumerate() {
        if x.node != 0 && x.pseudo == 0 && !x.anon {
            t.of.entry(x.node).or_insert(i as Bid);
        }
    }
    t.b = b;
    t
}

impl<'a> Layout<'a> {
    fn new_box(&mut self, node: Id, kind: Kind, style: Rc<Style>, parent: Bid) -> Bid {
        self.b.push(LBox {
            node,
            pseudo: 0,
            kind,
            anon: false,
            inline: false,
            style,
            parent,
            kids: vec![],
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            pad: [0.0; 4],
            ifc: None,
            text: None,
            marker: None,
            ink: Rect::new(0.0, 0.0, 0.0, 0.0),
            sw: 0.0,
            sh: 0.0,
            last: None,
            mm: None,
            base: None,
            col: None,
            sub: None,
        });
        let i = self.b.len() as Bid - 1;
        if parent != 0 {
            self.b[parent as usize].kids.push(i);
        }
        i
    }
    #[inline]
    fn s(&self, b: Bid) -> &Rc<Style> {
        &self.b[b as usize].style
    }
    fn anon(&mut self, kind: Kind, parent: Bid) -> Bid {
        let mut s = self.s(parent).inherit();
        s.set_k(
            P::Display,
            match kind {
                Kind::Table => K::Table,
                Kind::Row => K::TableRow,
                Kind::Cell => K::TableCell,
                _ => K::Block,
            },
        );
        s.deco = self.s(parent).deco;
        let n = self.b[parent as usize].node;
        let i = self.new_box(n, kind, Rc::new(s), 0);
        let b = &mut self.b[i as usize];
        b.parent = parent;
        b.anon = true;
        i
    }
    // ------------------------------------------------------------ building
    fn build(&mut self, n: Id, parent: Bid) {
        let d = self.d;
        let e = match &d.n(n).data {
            Data::Element(e) => e,
            Data::Text(t) => {
                if t.is_empty() {
                    return;
                }
                if t.trim_ascii().is_empty()
                    && !matches!(self.s(parent).k(P::WhiteSpace), K::Pre | K::PreWrap | K::BreakSpaces)
                    && !matches!(self.b[parent as usize].kind, Kind::Inline | Kind::Block | Kind::Cell | Kind::Caption)
                {
                    return;
                }
                let s = self.s(parent).clone();
                self.new_box(n, Kind::Text, s, parent);
                return;
            }
            _ => return,
        };
        let Some(s) = e.style.clone() else { return };
        let dp = s.display();
        if dp == K::None || self.depth > 1500 {
            return;
        }
        let t = e.tag.s();
        if t == "br" && e.ns == Ns::Html {
            self.new_box(n, Kind::Br, s, parent);
            return;
        }
        self.depth += 1;
        let mark = self.counters.len();
        self.count(&s);
        let replaced = e.ns == Ns::Html
            && matches!(
                t,
                "canvas"
                    | "video"
                    | "iframe"
                    | "embed"
                    | "input"
                    | "textarea"
                    | "select"
                    | "progress"
                    | "meter"
                    | "object"
                    | "audio"
            )
            || t == "img"
                && (d.ex(n).is_some_and(|x| x.image.is_some())
                    || d.attr(n, "alt").is_none_or(|a| a.is_empty())
                    || d.attr(n, "width").is_some())
            || t == "svg" && e.ns == Ns::Svg;
        if dp == K::Contents {
            self.kids(n, parent, &s);
        } else {
            let kind = if replaced {
                Kind::Replaced
            } else {
                match dp {
                    K::Inline => Kind::Inline,
                    K::Flex | K::InlineFlex => Kind::Flex,
                    K::Grid | K::InlineGrid => Kind::Grid,
                    K::Table | K::InlineTable => Kind::Table,
                    K::TableRow => Kind::Row,
                    K::TableRowGroup | K::TableHeaderGroup | K::TableFooterGroup => Kind::Group,
                    K::TableCell => Kind::Cell,
                    K::TableCaption => Kind::Caption,
                    K::TableColumn | K::TableColumnGroup => Kind::Col,
                    _ => Kind::Block,
                }
            };
            let b = self.new_box(n, kind, s.clone(), parent);
            self.b[b as usize].inline = s.inline_level();
            if t == "img" && !replaced {
                let v: Rc<str> = d.attr(n, "alt").unwrap_or("").into();
                let k = self.new_box(n, Kind::Text, s.clone(), b);
                self.b[k as usize].text = Some(v);
                self.b[k as usize].anon = true;
            }
            if dp == K::ListItem {
                self.marker(n, b, &s);
            }
            if !replaced {
                self.kids(n, b, &s);
                self.fix_kids(b);
            }
        }
        // Counters created by children go out of scope with them.
        let dep = self.depth;
        let _ = mark;
        self.counters.retain(|c| c.2 <= dep);
        self.depth -= 1;
    }
    fn kids(&mut self, n: Id, b: Bid, s: &Rc<Style>) {
        self.pseudo(n, b, 1);
        for k in flat_kids(self.d, n) {
            self.build(k, b);
        }
        self.pseudo(n, b, 2);
        let _ = s;
    }
    fn count(&mut self, s: &Style) {
        let each = |t: &Toks, df: i32| {
            let mut o: Vec<(Name, i32)> = vec![];
            for k in t.iter() {
                match k {
                    Tk::Id(n) if n.s() != "none" => o.push((*n, df)),
                    Tk::Num(v) => {
                        if let Some(l) = o.last_mut() {
                            l.1 = *v as i32;
                        }
                    }
                    _ => {}
                }
            }
            o
        };
        if let Some(t) = s.m(P::CounterReset) {
            for (n, v) in each(t, 0) {
                let dp = self.depth.saturating_sub(1);
                if let Some(c) = self.counters.iter_mut().find(|c| c.0 == n && c.2 == dp) {
                    c.1 = v;
                } else {
                    self.counters.push((n, v, dp));
                }
            }
        }
        if let Some(t) = s.m(P::CounterIncrement) {
            for (n, v) in each(t, 1) {
                if let Some(c) = self.counters.iter_mut().rev().find(|c| c.0 == n) {
                    c.1 += v;
                } else {
                    self.counters.push((n, v, self.depth.saturating_sub(1)));
                }
            }
        }
        if let Some(t) = s.m(P::CounterSet) {
            for (n, v) in each(t, 0) {
                if let Some(c) = self.counters.iter_mut().rev().find(|c| c.0 == n) {
                    c.1 = v;
                }
            }
        }
    }
    fn pseudo(&mut self, n: Id, parent: Bid, p: u8) {
        let Some(s) = self.st.pseudo.get(&(n, p)).cloned() else { return };
        if s.display() == K::None {
            return;
        }
        self.count(&s);
        let Some(c) = s.some(P::Content).cloned() else { return };
        let mut t = String::new();
        let mut url = None;
        for k in c.iter() {
            match k {
                Tk::Str(s) => t.push_str(s),
                Tk::Url(u) => url = Some(u.clone()),
                Tk::Slash => break,
                Tk::Func(f, a) => {
                    let id = |i: usize| {
                        commas(a).nth(i).and_then(|x| x.first()).map_or(Name::new(""), |k| {
                            if let Tk::Id(n) = k {
                                *n
                            } else {
                                Name::new("")
                            }
                        })
                    };
                    match f.s() {
                        "attr" => t.push_str(self.d.attr(n, id(0).s()).unwrap_or("")),
                        "counter" => {
                            let v = self.counters.iter().rev().find(|c| c.0 == id(0)).map_or(0, |c| c.1);
                            t += &count(K::parse(id(1).s()).unwrap_or(K::Decimal), v);
                        }
                        "counters" => {
                            let sep = commas(a).nth(1).and_then(|x| x.first()).map_or(String::new(), |k| {
                                if let Tk::Str(s) = k {
                                    s.to_string()
                                } else {
                                    String::new()
                                }
                            });
                            let v: Vec<String> = self
                                .counters
                                .iter()
                                .filter(|c| c.0 == id(0))
                                .map(|c| count(K::parse(id(2).s()).unwrap_or(K::Decimal), c.1))
                                .collect();
                            t += &v.join(&sep);
                        }
                        _ => {}
                    }
                }
                Tk::Id(q) => {
                    let q = q.s();
                    let custom: Option<Vec<Rc<str>>> = s
                        .m(P::Quotes)
                        .map(|t| {
                            t.iter().filter_map(|k| if let Tk::Str(s) = k { Some(s.clone()) } else { None }).collect()
                        })
                        .filter(|v: &Vec<Rc<str>>| v.len() > 1);
                    match q {
                        "open-quote" => {
                            let i = (self.quotes as usize * 2).min(2);
                            t += custom.as_ref().map_or(["“", "", "‘"][i], |v| &v[i.min(v.len() - 2)]);
                            self.quotes += 1;
                        }
                        "close-quote" => {
                            self.quotes = self.quotes.saturating_sub(1);
                            let i = (self.quotes as usize * 2).min(2) + 1;
                            t += custom.as_ref().map_or(["", "”", "", "’"][i], |v| &v[i.min(v.len() - 1)]);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        let kind = match s.display() {
            K::Inline => Kind::Inline,
            K::Flex | K::InlineFlex => Kind::Flex,
            K::Grid | K::InlineGrid => Kind::Grid,
            K::Table | K::InlineTable => Kind::Table,
            K::TableCell => Kind::Cell,
            _ => Kind::Block,
        };
        let b = self.new_box(n, kind, s.clone(), parent);
        self.b[b as usize].pseudo = p;
        self.b[b as usize].inline = s.inline_level();
        let _ = url;
        if !t.is_empty() {
            let k = self.new_box(n, Kind::Text, s, b);
            self.b[k as usize].text = Some(t.into());
            self.b[k as usize].pseudo = p;
        }
        self.fix_kids(b);
    }
    fn marker(&mut self, n: Id, b: Bid, s: &Rc<Style>) {
        let k = s.k(P::ListStyleType);
        if k == K::None {
            return;
        }
        let d = self.d;
        let mut i = 0;
        if !matches!(k, K::Disc | K::Circle | K::SquareL | K::DisclosureOpen | K::DisclosureClosed) {
            let p = d.n(n).parent;
            let rev = d.attr(p, "reversed").is_some();
            let own = |k: Id| d.attr(k, "value").and_then(|v| v.parse::<i32>().ok());
            let mut lis: Vec<Id> = d.kids(p).filter(|k| d.tag(*k) == "li").collect();
            if lis.is_empty() {
                lis = d.kid_elems(p).collect();
            }
            i = d.attr(p, "start").and_then(|v| v.parse().ok()).unwrap_or(if rev { lis.len() as i32 } else { 1 });
            for k in lis {
                if let Some(v) = own(k) {
                    i = v;
                }
                if k == n {
                    break;
                }
                i += if rev { -1 } else { 1 };
            }
        }
        let bullet = matches!(k, K::Disc | K::Circle | K::SquareL | K::DisclosureOpen | K::DisclosureClosed);
        let t = count(k, i) + if bullet { "" } else { ". " };
        if s.k(P::ListStylePosition) == K::Inside {
            let x = self.new_box(n, Kind::Text, s.clone(), b);
            self.b[x as usize].text = Some((t + if bullet { " " } else { "" }).into());
            self.b[x as usize].anon = true;
        } else {
            self.b[b as usize].marker = Some(t.into());
        }
    }
    fn block_level(&self, b: Bid) -> bool {
        let x = &self.b[b as usize];
        !(matches!(x.kind, Kind::Inline | Kind::Text | Kind::Br) || x.inline)
    }
    fn blank(&self, b: Bid) -> bool {
        let x = &self.b[b as usize];
        x.kind == Kind::Text && collapses(x.style.k(P::WhiteSpace)) && self.text(b).trim_ascii().is_empty()
    }
    pub fn text(&self, b: Bid) -> &str {
        let x = &self.b[b as usize];
        if let Some(t) = &x.text {
            return t;
        }
        if let Data::Text(t) = &self.d.n(x.node).data {
            t
        } else {
            ""
        }
    }
    /// Inserts anonymous boxes so that every container has uniform children.
    fn fix_kids(&mut self, b: Bid) {
        let kids = std::mem::take(&mut self.b[b as usize].kids);
        let kind = self.b[b as usize].kind;
        let out = |l: &Self, k: Bid| {
            let s = l.s(k);
            s.out_of_flow() || s.k(P::Float) != K::None && matches!(kind, Kind::Block | Kind::Cell | Kind::Caption)
        };
        let mut o: Vec<Bid> = vec![];
        let kd = |l: &Self, k: Bid| l.b[k as usize].kind;
        // Groups runs of children that satisfy `f` under an anonymous box.
        macro_rules! wrap {
            ($k:expr, $f:expr) => {{
                let mut cur: Vec<Bid> = vec![];
                let flush = |l: &mut Self, o: &mut Vec<Bid>, cur: &mut Vec<Bid>| {
                    if cur.iter().all(|k| l.blank(*k)) {
                        cur.clear();
                        return;
                    }
                    let a = l.anon($k, b);
                    for k in cur.iter() {
                        l.b[*k as usize].parent = a;
                    }
                    l.b[a as usize].kids = std::mem::take(cur);
                    l.fix_kids(a);
                    o.push(a);
                };
                for k in kids {
                    if $f(self, k) {
                        cur.push(k);
                    } else {
                        flush(self, &mut o, &mut cur);
                        o.push(k);
                    }
                }
                flush(self, &mut o, &mut cur);
            }};
        }
        match kind {
            Kind::Table => {
                wrap!(Kind::Row, |l: &Self, k| !matches!(kd(l, k), Kind::Row | Kind::Group | Kind::Caption | Kind::Col)
                    && !l.s(k).out_of_flow())
            }
            Kind::Group => wrap!(Kind::Row, |l: &Self, k| kd(l, k) != Kind::Row),
            Kind::Row => wrap!(Kind::Cell, |l: &Self, k| kd(l, k) != Kind::Cell),
            Kind::Flex | Kind::Grid => {
                wrap!(Kind::Block, |l: &Self, k| matches!(kd(l, k), Kind::Text | Kind::Br | Kind::Inline)
                    && !l.s(k).out_of_flow())
            }
            Kind::Block | Kind::Cell | Kind::Caption => {
                if kids.iter().any(|k| matches!(kd(self, *k), Kind::Cell | Kind::Row | Kind::Group)) {
                    wrap!(Kind::Table, |l: &Self, k| matches!(kd(l, k), Kind::Cell | Kind::Row | Kind::Group));
                    self.b[b as usize].kids = o;
                    return;
                }
                let any_block = kids.iter().any(|k| self.block_level(*k) && !out(self, *k));
                if !any_block {
                    self.b[b as usize].kids = kids;
                    return;
                }
                wrap!(Kind::Block, |l: &Self, k| !l.block_level(k) || out(l, k) && false);
            }
            _ => o = kids,
        }
        self.b[b as usize].kids = o;
    }
    // ------------------------------------------------------------ geometry
    pub fn up(&self, b: Bid) -> Bid {
        up(&self.b, b)
    }
    fn margins(&self, b: Bid, aw: f32) -> [f32; 4] {
        let s = self.s(b);
        if self.b[b as usize].kind == Kind::Cell {
            return [0.0; 4];
        }
        let mut m = [P::MarginTop, P::MarginRight, P::MarginBottom, P::MarginLeft].map(|p| s.l(p).or0(aw));
        if self.flip != 0 && self.b[b as usize].parent == self.flip {
            m.swap(1, 3);
        }
        m
    }
    fn borders(&self, b: Bid) -> [f32; 4] {
        if let Some(c) = &self.b[b as usize].col {
            return c.map(|s| s.w / 2.0);
        }
        let s = self.s(b);
        [s.border(0), s.border(1), s.border(2), s.border(3)]
    }
    /// Lays out a container of a right-to-left block as if it ran from left to
    /// right and then swaps the sides.
    fn flipped(&mut self, b: Bid, mut e: [f32; 4], f: impl FnOnce(&mut Self, [f32; 4]) -> f32) -> f32 {
        let old = std::mem::replace(&mut self.flip, 0);
        let rtl = self.s(b).k(P::Direction) == K::Rtl;
        if rtl {
            self.flip = b;
            e.swap(1, 3);
        }
        let h = f(self, e);
        self.flip = old;
        if rtl {
            self.mirror(b);
        }
        h
    }
    fn mirror(&mut self, b: Bid) {
        let w = self.b[b as usize].w;
        for k in self.b[b as usize].kids.clone() {
            let q = &self.b[k as usize];
            let mut rel = 0.0;
            if q.style.k(P::Position) == K::Relative {
                let f = |p| q.style.l(p).px_opt(Some(w));
                rel = f(P::Left).or(f(P::Right).map(|v| -v)).unwrap_or(0.0);
            }
            let kw = if q.style.out_of_flow() { 0.0 } else { q.w };
            self.b[k as usize].x = w - q.x - kw + 2.0 * rel;
            if matches!(self.b[k as usize].kind, Kind::Group | Kind::Row) {
                self.mirror(k);
            }
        }
    }
    /// Left and right margin, or the other way round while mirrored.
    fn sides(&self, b: Bid) -> (P, P) {
        if self.flip != 0 && self.flip == b {
            (P::MarginRight, P::MarginLeft)
        } else {
            (P::MarginLeft, P::MarginRight)
        }
    }
    /// Padding plus border on each side.
    fn edges(&self, b: Bid) -> [f32; 4] {
        let (p, q) = (self.b[b as usize].pad, self.borders(b));
        [p[0] + q[0], p[1] + q[1], p[2] + q[2], p[3] + q[3]]
    }
    fn set_pad(&mut self, b: Bid, aw: f32) {
        let s = self.s(b);
        let p = [P::PaddingTop, P::PaddingRight, P::PaddingBottom, P::PaddingLeft].map(|p| s.l(p).or0(aw));
        self.b[b as usize].pad = p;
    }
    /// Positions a box, applying relative offsets.
    fn put(&mut self, b: Bid, x: f32, y: f32, aw: f32, ah: Option<f32>) {
        let (mut x, mut y) = (x, y);
        let s = self.s(b);
        if s.k(P::Position) == K::Relative {
            let f = |p, base: Option<f32>| s.l(p).px_opt(base);
            x += f(P::Left, Some(aw)).or(f(P::Right, Some(aw)).map(|v| -v)).unwrap_or(0.0);
            y += f(P::Top, ah).or(f(P::Bottom, ah).map(|v| -v)).unwrap_or(0.0);
        }
        let k = &mut self.b[b as usize];
        k.x = x;
        k.y = y;
    }
    /// A specified size as a border-box length.
    fn spec(&self, b: Bid, p: P, base: Option<f32>, edge: f32) -> Option<f32> {
        let s = self.s(b);
        let v = s.l(p).px_opt(base)?;
        Some(if s.k(P::BoxSizing) == K::BorderBox { v.max(edge) } else { v + edge })
    }
    fn clamp_w(&mut self, b: Bid, w: f32, aw: f32, edge: f32) -> f32 {
        let (lo, hi) = (self.s(b).l(P::MinWidth), self.s(b).l(P::MaxWidth));
        let kw = |l: &mut Self, v: Len| match v {
            Len::K(K::MinContent) => Some(l.mm(b).0),
            Len::K(K::MaxContent) => Some(l.mm(b).1),
            Len::K(K::FitContent) => {
                let m = l.mm(b);
                Some(m.1.min(aw.max(m.0)))
            }
            _ => None,
        };
        let hi = kw(self, hi).or_else(|| self.spec(b, P::MaxWidth, Some(aw), edge)).unwrap_or(f32::INFINITY);
        let lo = kw(self, lo).or_else(|| self.spec(b, P::MinWidth, Some(aw), edge)).unwrap_or(0.0);
        w.min(hi).max(lo).max(edge)
    }
    fn clamp_h(&self, b: Bid, h: f32, ah: Option<f32>, edge: f32) -> f32 {
        let hi = self.spec(b, P::MaxHeight, ah, edge).unwrap_or(f32::INFINITY);
        let lo = self.spec(b, P::MinHeight, ah, edge).unwrap_or(0.0);
        h.min(hi).max(lo).max(edge)
    }
    fn ratio(&self, b: Bid) -> Option<f32> {
        let x = &self.b[b as usize];
        let own = x.style.m(P::AspectRatio).and_then(|t| {
            let v: Vec<f32> = t.iter().filter_map(|k| if let Tk::Num(n) = k { Some(*n) } else { None }).collect();
            match v.len() {
                1 => Some(v[0]),
                2 if v[1] > 0.0 => Some(v[0] / v[1]),
                _ => None,
            }
        });
        if x.kind == Kind::Replaced && x.style.m(P::AspectRatio).is_none_or(|t| t.iter().any(|k| k.id() == "auto")) {
            let (w, h, r) = self.natural(b);
            if let Some(r) = r {
                return Some(r);
            }
            if let (Some(w), Some(h)) = (w, h) {
                if h > 0.0 && matches!(self.d.tag(x.node), "img" | "canvas" | "video") {
                    return Some(w / h);
                }
            }
        }
        own.filter(|r| *r > 0.0)
    }
    /// Natural content size and ratio of a replaced element.
    fn natural(&self, b: Bid) -> (Option<f32>, Option<f32>, Option<f32>) {
        let x = &self.b[b as usize];
        let (d, n, s) = (self.d, x.node, &x.style);
        let at = |k: &str| d.attr(n, k).and_then(|v| v.trim_end_matches("px").parse::<f32>().ok());
        match d.tag(n) {
            "img" => match d.ex(n).and_then(|e| e.image.as_ref()) {
                Some(i) => {
                    let (w, h) = i.size();
                    (Some(w), Some(h), if h > 0.0 { Some(w / h) } else { None })
                }
                None => (Some(at("width").unwrap_or(0.0)), Some(at("height").unwrap_or(0.0)), None),
            },
            "canvas" => {
                let (w, h) = (at("width").unwrap_or(300.0), at("height").unwrap_or(150.0));
                (Some(w), Some(h), Some(w / h.max(1.0)))
            }
            "svg" => {
                let vb: Vec<f32> = d
                    .attr(n, "viewBox")
                    .map(|v| v.split([' ', ',']).filter_map(|x| x.parse().ok()).collect())
                    .unwrap_or_default();
                let r = if vb.len() == 4 && vb[3] > 0.0 { Some(vb[2] / vb[3]) } else { None };
                let (w, h) = (at("width"), at("height"));
                match (w, h, r) {
                    (Some(w), Some(h), _) => (Some(w), Some(h), Some(w / h.max(0.01))),
                    (Some(w), None, Some(r)) => (Some(w), Some(w / r), Some(r)),
                    (None, Some(h), Some(r)) => (Some(h * r), Some(h), Some(r)),
                    (_, _, Some(r)) => (Some(300.0), Some(300.0 / r), Some(r)),
                    _ => (Some(300.0), Some(150.0), None),
                }
            }
            "input" | "textarea" | "select" => {
                let tx = Tx::new(s);
                let lh = line_height(s, &tx);
                let ty = d.attr(n, "type").unwrap_or("text");
                match (d.tag(n), ty) {
                    ("textarea", _) => (
                        Some((at("cols").unwrap_or(20.0) * tx.width("0")).ceil() + 15.0),
                        Some(at("rows").unwrap_or(2.0) * lh),
                        None,
                    ),
                    ("select", _) => {
                        let o = d.options(n);
                        let w = o.iter().map(|o| tx.width(&option_text(d, *o))).fold(0.0, f32::max);
                        let rows = at("size").unwrap_or(if d.attr(n, "multiple").is_some() { 4.0 } else { 1.0 });
                        (
                            Some(w.ceil() + if rows > 1.0 { 19.0 } else { 20.0 }),
                            Some(if rows > 1.0 { rows * (lh + 2.0) } else { lh + 2.0 }),
                            None,
                        )
                    }
                    (_, "checkbox" | "radio") => (Some(13.0), Some(13.0), None),
                    (_, "range") => (Some(129.0), Some(16.0), None),
                    (_, "color") => (Some(44.0), Some(23.0), None),
                    (_, "submit" | "button" | "reset") => (Some(tx.width(&button_text(d, n)).ceil()), Some(lh), None),
                    (_, "file") => (Some(tx.width("Choose File No file chosen").ceil() + 20.0), Some(lh + 6.0), None),
                    _ => {
                        let (a, m) = tx.set.main().map_or((0.579, 2.274), |f| f.avg);
                        (Some(((at("size").unwrap_or(20.0) * a + (m - a).max(0.0)) * s.em()).round()), Some(lh), None)
                    }
                }
            }
            "video" => match d.ex(n).and_then(|x| x.media.as_ref()).filter(|m| m.w > 0) {
                Some(m) => (Some(m.w as f32), Some(m.h as f32), Some(m.w as f32 / m.h as f32)),
                None => {
                    match d.ex(n).and_then(|x| x.image.as_ref()).map(|i| i.size()).filter(|z| z.0 > 0.0 && z.1 > 0.0) {
                        Some(z) => (Some(z.0), Some(z.1), Some(z.0 / z.1)),
                        None => (Some(300.0), Some(150.0), Some(2.0)),
                    }
                }
            },
            "iframe" | "embed" | "object" => (Some(300.0), Some(150.0), None),
            "audio" => (Some(300.0), Some(54.0), None),
            "progress" => (Some(10.0 * s.em()), Some(s.em()), None),
            "meter" => (Some(5.0 * s.em()), Some(s.em()), None),
            _ => (None, None, None),
        }
    }
    // ------------------------------------------------------------ intrinsic widths
    /// Min-content and max-content border-box widths.
    fn mm(&mut self, b: Bid) -> (f32, f32) {
        if let Some(m) = self.b[b as usize].mm {
            return m;
        }
        self.set_pad(b, 0.0);
        let e = self.edges(b);
        let ed = e[1] + e[3];
        let s = self.s(b).clone();
        let kind = self.b[b as usize].kind;
        let mut r = if let Some(w) =
            if s.l(P::Width).has_pct() || kind == Kind::Cell { None } else { self.spec(b, P::Width, Some(0.0), ed) }
        {
            (w, w)
        } else {
            let (a, z) = match kind {
                Kind::Replaced => {
                    let (w, h, _) = self.natural(b);
                    let mut w = w.unwrap_or(0.0);
                    let _ = h;
                    if let (Some(r), Some(h)) = (self.ratio(b), self.spec(b, P::Height, None, 0.0)) {
                        w = h * r;
                    }
                    if s.l(P::Width).has_pct() || s.l(P::MaxWidth).has_pct() {
                        (0.0, w)
                    } else {
                        (w, w)
                    }
                }
                Kind::Flex => {
                    let col = matches!(s.k(P::FlexDirection), K::Column | K::ColumnReverse);
                    let wrap = s.k(P::FlexWrap) != K::Nowrap;
                    let gap = s.l(P::ColumnGap).or0(0.0);
                    let (mut lo, mut hi, mut n) = (0.0f32, 0.0f32, 0);
                    for k in self.b[b as usize].kids.clone() {
                        if self.s(k).out_of_flow() {
                            continue;
                        }
                        let mut m = self.mm(k);
                        if !col {
                            let ks = self.s(k);
                            if let Len::Px(f) = ks.l(P::FlexBasis) {
                                let base = f + if ks.k(P::BoxSizing) == K::BorderBox {
                                    0.0
                                } else {
                                    let e = self.edges(k);
                                    e[1] + e[3]
                                };
                                m.1 = if ks.n(P::FlexGrow) > 0.0 { m.1.max(base) } else { base.max(m.0) };
                                if ks.n(P::FlexShrink) == 0.0 {
                                    m.0 = m.1;
                                }
                            }
                        }
                        let mg = self.margins(k, 0.0);
                        let mg = mg[1] + mg[3];
                        if col {
                            lo = lo.max(m.0 + mg);
                            hi = hi.max(m.1 + mg);
                        } else {
                            hi += m.1 + mg;
                            if wrap {
                                lo = lo.max(m.0 + mg);
                            } else {
                                lo += m.0 + mg;
                            }
                        }
                        n += 1;
                    }
                    if !col && n > 1 {
                        hi += gap * (n - 1) as f32;
                        if !wrap {
                            lo += gap * (n - 1) as f32;
                        }
                    }
                    (lo, hi)
                }
                Kind::Grid => self.grid_mm(b),
                Kind::Table => self.table_mm(b),
                Kind::Text | Kind::Br | Kind::Col => (0.0, 0.0),
                _ if self.is_ifc(b) => self.ifc_mm(b),
                _ => {
                    let (mut lo, mut hi) = (0.0f32, 0.0f32);
                    let mut fl = 0.0;
                    for k in self.b[b as usize].kids.clone() {
                        if self.s(k).out_of_flow() {
                            continue;
                        }
                        let m = self.mm(k);
                        let mg = self.margins(k, 0.0);
                        let mg = mg[1] + mg[3];
                        lo = lo.max(m.0 + mg);
                        if self.s(k).floating() {
                            fl += m.1 + mg;
                            hi = hi.max(fl);
                        } else {
                            hi = hi.max(m.1 + mg);
                            fl = 0.0;
                        }
                    }
                    (lo, hi)
                }
            };
            (a + ed, z + ed)
        };
        for (p, up) in [(P::MaxWidth, true), (P::MinWidth, false)] {
            if !s.l(p).has_pct() {
                if let Some(v) = self.spec(b, p, Some(0.0), ed) {
                    if up {
                        r = (r.0.min(v), r.1.min(v));
                    } else {
                        r = (r.0.max(v), r.1.max(v));
                    }
                }
            }
        }
        r = (r.0.max(ed), r.1.max(r.0));
        self.b[b as usize].mm = Some(r);
        r
    }
    fn is_ifc(&self, b: Bid) -> bool {
        let k = &self.b[b as usize].kids;
        !k.is_empty() && k.iter().any(|k| !self.block_level(*k))
            || k.iter().any(|k| self.s(*k).k(P::Float) != K::None)
                && k.iter().all(|k| !self.block_level(*k) || self.s(*k).floating() || self.s(*k).out_of_flow())
    }
    fn ifc_mm(&mut self, b: Bid) -> (f32, f32) {
        let mut text = String::new();
        let mut its = vec![];
        let mut sp = true;
        self.items(b, b, &mut text, &mut its, &mut sp);
        let (mut lo, mut hi, mut cur, mut word) = (0.0f32, 0.0f32, self.s(b).l(P::TextIndent).or0(0.0), 0.0f32);
        let mut trail = 0.0;
        let mut fl = 0.0;
        for it in &its {
            match it {
                It::Text(k, s, e) => {
                    let st = self.s(*k).clone();
                    let tx = Tx::new(&st);
                    let wr = wraps(&st);
                    let any = st.k(P::WordBreak) == K::BreakAll || st.k(P::OverflowWrap) == K::Anywhere;
                    for p in segments(&text[*s as usize..*e as usize]) {
                        let w = tx.width(p.0);
                        cur += w;
                        if p.0 == " " {
                            trail = w;
                            if wr {
                                lo = lo.max(word);
                                word = 0.0;
                            } else {
                                word += w;
                            }
                        } else {
                            trail = 0.0;
                            if any && wr {
                                lo = lo
                                    .max(p.0.chars().map(|c| tx.width(c.encode_utf8(&mut [0; 4]))).fold(0.0, f32::max));
                            } else {
                                word += w;
                            }
                            if p.1 && wr {
                                lo = lo.max(word);
                                word = 0.0;
                            }
                        }
                    }
                }
                It::Open(k) | It::Close(k) => {
                    self.set_pad(*k, 0.0);
                    let e = self.edges(*k);
                    let m = self.margins(*k, 0.0);
                    let i = if let It::Open(_) = it { 3 } else { 1 };
                    cur += e[i] + m[i];
                    word += e[i] + m[i];
                    if e[i] > 0.0 {
                        trail = 0.0;
                    }
                }
                It::Atom(k) => {
                    let m = self.mm(*k);
                    let mg = self.margins(*k, 0.0);
                    let mg = mg[1] + mg[3];
                    cur += m.1 + mg;
                    trail = 0.0;
                    if wraps(self.s(b)) {
                        lo = lo.max(word).max(m.0 + mg);
                        word = 0.0;
                    } else {
                        word += m.0 + mg;
                    }
                }
                It::Float(k) => {
                    let m = self.mm(*k);
                    let mg = self.margins(*k, 0.0);
                    lo = lo.max(m.0 + mg[1] + mg[3]);
                    fl += m.1 + mg[1] + mg[3];
                }
                It::Br => {
                    hi = hi.max(cur - trail + fl);
                    fl = 0.0;
                    lo = lo.max(word);
                    cur = 0.0;
                    word = 0.0;
                    trail = 0.0;
                }
                It::Block(k) => {
                    hi = hi.max(cur - trail);
                    let m = self.mm(*k);
                    let mg = self.margins(*k, 0.0);
                    lo = lo.max(word).max(m.0 + mg[1] + mg[3]);
                    hi = hi.max(m.1 + mg[1] + mg[3]);
                    cur = 0.0;
                    word = 0.0;
                    trail = 0.0;
                }
                It::Abs(_) => {}
            }
        }
        (lo.max(word), hi.max(cur - trail + fl))
    }
    // ------------------------------------------------------------ box layout
    fn bfc(&self, b: Bid) -> bool {
        let x = &self.b[b as usize];
        let s = &x.style;
        !matches!(x.kind, Kind::Block)
            || s.clips() && s.k(P::OverflowX) != K::Clip
            || s.display() == K::FlowRoot
            || s.floating()
            || s.out_of_flow()
            || x.inline
            || x.parent <= 1
            || matches!(self.b[x.parent as usize].kind, Kind::Flex | Kind::Grid)
            || !s.n(P::ColumnCount).is_nan()
            || !s.l(P::ColumnWidth).auto()
            || self.d.tag(x.node) == "fieldset"
            || s.m(P::ContainProp)
                .is_some_and(|t| t.iter().any(|k| matches!(k.id(), "layout" | "content" | "strict" | "paint")))
    }
    fn layout(&mut self, b: Bid, c: Cs, fl: Option<FlCtx>) {
        let own = self.bfc(b);
        if own {
            if let Some((k, w, h)) = self.b[b as usize].last {
                if k == c {
                    self.b[b as usize].w = w;
                    self.b[b as usize].h = h;
                    return;
                }
            }
        }
        self.set_pad(b, c.aw);
        let e = self.edges(b);
        let (ew, eh) = (e[1] + e[3], e[0] + e[2]);
        let s = self.s(b).clone();
        let kind = self.b[b as usize].kind;
        let mg = self.margins(b, c.aw);
        let mut dh = c.h.or_else(|| self.spec(b, P::Height, c.ah, eh).map(|h| self.clamp_h(b, h, c.ah, eh)));
        let ratio = self.ratio(b);
        let mut w = match c.w {
            Some(w) => w,
            None => {
                let l = s.l(P::Width);
                let avail = (c.aw - mg[1] - mg[3]).max(0.0);
                let v = match l {
                    Len::K(K::MinContent) => self.mm(b).0,
                    Len::K(K::MaxContent) => self.mm(b).1,
                    Len::K(K::FitContent) => {
                        let m = self.mm(b);
                        m.1.min(avail.max(m.0))
                    }
                    Len::K(K::Stretch) => avail,
                    _ => match self.spec(b, P::Width, Some(c.aw), ew) {
                        Some(w) if kind != Kind::Cell => w,
                        _ => {
                            if let (Some(r), Some(h)) = (ratio, dh) {
                                if s.k(P::BoxSizing) == K::BorderBox && kind != Kind::Replaced {
                                    h * r
                                } else {
                                    (h - eh) * r + ew
                                }
                            } else if kind == Kind::Replaced {
                                let n = self.natural(b);
                                if self.d.tag(self.b[b as usize].node) == "svg"
                                    && self.d.attr(self.b[b as usize].node, "width").is_none()
                                {
                                    avail
                                } else {
                                    n.0.unwrap_or(300.0) + ew
                                }
                            } else if c.shrink || kind == Kind::Table {
                                let m = self.mm(b);
                                m.1.min(avail.max(m.0))
                            } else {
                                avail
                            }
                        }
                    },
                };
                self.clamp_w(b, v, c.aw, ew)
            }
        };
        if kind == Kind::Table {
            w = w.max(self.mm(b).0);
        }
        if kind == Kind::Replaced {
            let n = self.natural(b);
            let mut h = dh.unwrap_or_else(|| match (ratio, w > ew || n.1.is_none()) {
                (Some(r), true) => (w - ew) / r + eh,
                _ => n.1.unwrap_or(150.0) + eh,
            });
            let hc = self.clamp_h(b, h, c.ah, eh);
            if hc != h && c.w.is_none() && dh.is_none() {
                if let Some(r) = ratio {
                    if s.l(P::Width).auto() {
                        w = self.clamp_w(b, (hc - eh) * r + ew, c.aw, ew);
                    }
                }
            }
            h = hc;
            let x = &mut self.b[b as usize];
            x.w = w;
            x.h = h;
            x.last = Some((c, w, h));
            x.base = None;
            let n = x.node;
            if matches!(self.d.tag(n), "input" | "select") {
                let tx = Tx::new(&s);
                let m = tx.set.metrics(s.em());
                self.b[b as usize].base = Some(match self.d.attr(n, "type") {
                    Some("checkbox" | "radio" | "range" | "color") if self.d.tag(n) == "input" => h,
                    _ => e[0] + (h - eh - m.0 - m.1) / 2.0 + m.0,
                });
            }
            return;
        }
        let cw = (w - ew).max(0.0);
        if dh.is_none() && ratio.is_some() {
            let r = ratio.unwrap();
            let h = if s.k(P::BoxSizing) == K::BorderBox { w / r } else { cw / r + eh };
            dh = Some(self.clamp_h(b, h, c.ah, eh));
        }
        self.b[b as usize].w = w;
        let ch = dh.map(|h| (h - eh).max(0.0));
        // Children of an indefinite-height body still see the viewport in
        // quirks mode.
        self.b[b as usize].base = None;
        let mut inner = Floats::default();
        let cols = if kind == Kind::Block { self.columns(&s, cw) } else { None };
        let h = match kind {
            Kind::Flex => {
                let min = self_min(&s, c.ah, eh, self, b);
                self.flipped(b, e, |l, e| l.flex(b, cw, ch, e, min))
            }
            Kind::Grid => self.flipped(b, e, |l, e| l.grid(b, cw, ch, e)),
            Kind::Table => self.flipped(b, e, |l, e| l.table(b, cw, ch, e)),
            _ if cols.is_some() => {
                let (n, cwid, gap) = cols.unwrap();
                self.multicol(b, n, cwid, gap, ch, e)
            }
            _ => {
                let mut f = match fl {
                    Some(f) if !own => FlCtx { f: f.f, x: f.x + e[3], y: f.y + e[0] },
                    _ => FlCtx { f: &mut inner, x: 0.0, y: 0.0 },
                };
                let h =
                    if self.is_ifc(b) { self.inline(b, cw, ch, e, &mut f) } else { self.blocks(b, cw, ch, e, &mut f) };
                if own {
                    h.max(inner.bottom())
                } else {
                    h
                }
            }
        };
        let th = dh.unwrap_or_else(|| self.clamp_h(b, h + eh, c.ah, eh));
        // Buttons centre their content.
        if self.d.tag(self.b[b as usize].node) == "button"
            && !self.b[b as usize].anon
            && kind == Kind::Block
            && th > h + eh + 0.5
        {
            let dy = (th - h - eh) / 2.0;
            self.shift(b, dy);
        }
        let x = &mut self.b[b as usize];
        x.h = th;
        x.last = if own { Some((c, w, th)) } else { None };
    }
    /// Moves in-flow content down.
    fn shift(&mut self, b: Bid, dy: f32) {
        if let Some(i) = &mut self.b[b as usize].ifc {
            for f in &mut i.frags {
                f.y += dy;
            }
            for l in &mut i.lines {
                l.y += dy;
            }
            let v: Vec<Bid> = i.frags.iter().filter(|f| f.k == Fk::Atom).map(|f| f.b).collect();
            for k in v {
                self.b[k as usize].y += dy;
            }
            let mut st = self.b[b as usize].kids.clone();
            while let Some(k) = st.pop() {
                if self.b[k as usize].kind == Kind::Inline {
                    self.b[k as usize].y += dy;
                    st.extend(&self.b[k as usize].kids);
                }
            }
        } else {
            for k in self.b[b as usize].kids.clone() {
                self.b[k as usize].y += dy;
            }
        }
        if let Some(v) = &mut self.b[b as usize].base {
            *v += dy;
        }
    }
    fn columns(&self, s: &Style, cw: f32) -> Option<(usize, f32, f32)> {
        let (n, w) = (s.n(P::ColumnCount), s.l(P::ColumnWidth).px(cw));
        if n.is_nan() && w.is_none() {
            return None;
        }
        let gap = s.l(P::ColumnGap).px(cw).unwrap_or(s.em());
        let fit = w.map(|w| ((cw + gap) / (w + gap)).floor().max(1.0));
        let k = match (n.is_nan(), fit) {
            (true, Some(f)) => f,
            (false, Some(f)) => f.min(n),
            _ => n,
        }
        .max(1.0);
        Some((k as usize, (cw - gap * (k - 1.0)) / k, gap))
    }
    fn multicol(&mut self, b: Bid, n: usize, w: f32, gap: f32, ch: Option<f32>, e: [f32; 4]) -> f32 {
        let mut fl = Floats::default();
        let ifc = self.is_ifc(b);
        let tot = {
            let mut f = FlCtx { f: &mut fl, x: 0.0, y: 0.0 };
            if ifc {
                self.inline(b, w, None, e, &mut f)
            } else {
                self.blocks(b, w, None, e, &mut f)
            }
        };
        // Break at child or line boundaries, searching for the least height
        // that needs no more than n columns.
        let units: Vec<(f32, f32)> = if ifc {
            self.b[b as usize].ifc.as_ref().unwrap().lines.iter().map(|l| (l.y, l.h)).collect()
        } else {
            self.b[b as usize]
                .kids
                .iter()
                .filter(|k| !self.s(**k).out_of_flow())
                .map(|k| (self.b[*k as usize].y, self.b[*k as usize].h))
                .collect()
        };
        let place = |h: f32| -> Vec<(usize, f32)> {
            let mut c = 0;
            let mut top = units.first().map_or(0.0, |u| u.0);
            units
                .iter()
                .map(|u| {
                    if u.0 + u.1 - top > h + 0.01 && u.0 > top {
                        c += 1;
                        top = u.0;
                    }
                    (c, top)
                })
                .collect()
        };
        let mut h = ch.unwrap_or((tot / n as f32).max(units.iter().map(|u| u.1).fold(0.0, f32::max)));
        if ch.is_none() {
            while place(h).last().is_some_and(|p| p.0 >= n) {
                h += (tot / n as f32 * 0.02).max(1.0);
            }
        }
        let pl = place(h);
        let mv = |p: (usize, f32)| (p.0 as f32 * (w + gap), e[0] - p.1);
        let mut hmax = 0.0f32;
        for (u, p) in units.iter().zip(&pl) {
            hmax = hmax.max(u.0 + u.1 - p.1);
        }
        if ifc {
            let mut i = self.b[b as usize].ifc.take().unwrap();
            let mut st = 0;
            for (l, p) in i.lines.iter_mut().zip(&pl) {
                let (dx, dy) = mv(*p);
                l.y += dy;
                for f in &mut i.frags[st..l.end as usize] {
                    f.x += dx;
                    f.y += dy;
                    if f.k == Fk::Atom {
                        self.b[f.b as usize].x += dx;
                        self.b[f.b as usize].y += dy;
                    }
                }
                st = l.end as usize;
            }
            self.b[b as usize].ifc = Some(i);
        } else {
            let k: Vec<Bid> = self.b[b as usize].kids.iter().copied().filter(|k| !self.s(*k).out_of_flow()).collect();
            for (k, p) in k.iter().zip(&pl) {
                let (dx, dy) = mv(*p);
                self.b[*k as usize].x += dx;
                self.b[*k as usize].y += dy;
            }
        }
        hmax
    }
    /// Top margin after collapsing with the first in-flow descendants.
    fn top_margin(&self, b: Bid, aw: f32) -> (f32, f32) {
        let m = self.margins(b, aw)[0];
        let mut r = (m.max(0.0), m.min(0.0));
        if self.through_top(b, aw) {
            if let Some(k) =
                self.b[b as usize].kids.iter().find(|k| !self.s(**k).out_of_flow() && !self.s(**k).floating())
            {
                if self.s(*k).k(P::Clear) == K::None {
                    let c = self.top_margin(*k, aw);
                    r = (r.0.max(c.0), r.1.min(c.1));
                }
            }
        }
        r
    }
    fn through_top(&self, b: Bid, aw: f32) -> bool {
        let s = self.s(b);
        self.b[b as usize].kind == Kind::Block
            && !self.bfc(b)
            && s.border(0) == 0.0
            && s.l(P::PaddingTop).or0(aw) == 0.0
            && !self.is_ifc(b)
    }
    fn blocks(&mut self, b: Bid, cw: f32, ch: Option<f32>, e: [f32; 4], fl: &mut FlCtx) -> f32 {
        let kids = self.b[b as usize].kids.clone();
        let mut y = 0.0f32;
        // Pending bottom margin of the previous sibling (positive, negative).
        let mut pend = (0.0f32, 0.0f32);
        let mut first = true;
        let skip_top = self.through_top(b, cw);
        let quirk = self.d.quirks && matches!(self.d.tag(self.b[b as usize].node), "body" | "td" | "th");
        self.b[b as usize].ifc = None;
        let align = self.s(b).k(P::TextAlign);
        for k in kids {
            let s = self.s(k).clone();
            if s.out_of_flow() {
                let x = if self.s(b).k(P::Direction) == K::Rtl { e[3] + cw } else { e[3] };
                self.put(k, x, e[0] + y + if first && skip_top { 0.0 } else { pend.0 + pend.1 }, cw, ch);
                continue;
            }
            if s.floating() {
                let at = y + pend.0 + pend.1;
                self.float(k, cw, ch, at, 0.0, cw, fl, e);
                continue;
            }
            let mg = self.margins(k, cw);
            let mut t = self.top_margin(k, cw);
            if first
                && quirk
                && self.d.quirks
                && matches!(
                    self.d.tag(self.b[k as usize].node),
                    "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "dl" | "pre"
                )
            {
                t = (0.0, 0.0);
            }
            let top = if first && skip_top { 0.0 } else { pend.0.max(t.0) + pend.1.min(t.1) };
            let mut ky = y + top;
            let cl = s.k(P::Clear);
            if cl != K::None {
                let c = fl.f.clear(cl, fl.y + ky) - fl.y;
                if c > ky {
                    ky = c;
                }
            }
            let bfc = self.bfc(k);
            let mut kx = mg[3];
            let mut c = Cs { aw: cw, ah: ch, w: None, h: None, shrink: false };
            if bfc && (!fl.f.l.is_empty() || !fl.f.r.is_empty()) {
                // Boxes with their own context sit beside floats.
                loop {
                    let (l, r) = fl.f.band(fl.y + ky, 1.0, fl.x, fl.x + cw);
                    let (l, r) = (l - fl.x, r - fl.x);
                    let free = r - l;
                    self.set_pad(k, cw);
                    let ke = self.edges(k);
                    let need = self.spec(k, P::Width, Some(cw), ke[1] + ke[3]).unwrap_or_else(|| self.mm(k).0.min(cw));
                    if need > free + 0.01 && free < cw {
                        if let Some(n) = fl.f.next(fl.y + ky) {
                            ky = n - fl.y;
                            continue;
                        }
                    }
                    if free < cw {
                        kx = kx.max(l);
                        if s.l(P::Width).auto()
                            && self.b[k as usize].kind != Kind::Table
                            && self.b[k as usize].kind != Kind::Replaced
                        {
                            let w = (r.min(cw - mg[1]) - kx).max(0.0);
                            let e = self.edges(k);
                            c.w = Some(self.clamp_w(k, w, cw, e[1] + e[3]));
                        }
                    }
                    break;
                }
            }
            self.layout(k, c, Some(FlCtx { f: fl.f, x: fl.x + kx, y: fl.y + ky }));
            let w = self.b[k as usize].w;
            let (al, ar) = (s.l(P::MarginLeft).auto(), s.l(P::MarginRight).auto());
            let free = cw - w - mg[1] - mg[3];
            if al && ar {
                kx = (free / 2.0).max(0.0);
            } else if al {
                kx = free.max(0.0);
            } else if align == K::WebkitCenter && free > 0.0 {
                kx = mg[3] + free / 2.0;
            } else if !ar && kx == mg[3] && self.s(b).k(P::Direction) == K::Rtl {
                kx += free;
            }
            self.put(k, e[3] + kx, e[0] + ky, cw, ch);
            let h = self.b[k as usize].h;
            let bm = self.bottom_margin(k, cw);
            if h == 0.0 && !bfc && self.b[k as usize].kind == Kind::Block && s.border(0) == 0.0 && cl == K::None {
                // An empty box: its margins collapse through it.
                pend = (pend.0.max(t.0).max(bm.0), pend.1.min(t.1).min(bm.1));
                if first && skip_top {
                    continue;
                }
                continue;
            }
            if self.b[b as usize].base.is_none() {
                if let Some(v) = self.baseline(k) {
                    self.b[b as usize].base = Some(e[0] + ky + v);
                }
            }
            y = ky + h;
            pend = bm;
            first = false;
        }
        let s = self.s(b);
        let out = !self.bfc(b)
            && self.b[b as usize].kind == Kind::Block
            && s.border(2) == 0.0
            && self.b[b as usize].pad[2] == 0.0
            && ch.is_none()
            && s.l(P::MinHeight).or0(0.0) == 0.0;
        if first && skip_top {
            return 0.0;
        }
        if out {
            y
        } else {
            (y + pend.0 + pend.1).max(0.0)
        }
    }
    fn bottom_margin(&self, b: Bid, aw: f32) -> (f32, f32) {
        let m = self.margins(b, aw)[2];
        let mut r = (m.max(0.0), m.min(0.0));
        let s = self.s(b);
        if self.b[b as usize].kind == Kind::Block
            && !self.bfc(b)
            && s.border(2) == 0.0
            && self.b[b as usize].pad[2] == 0.0
            && s.l(P::Height).auto()
            && s.l(P::MinHeight).or0(0.0) == 0.0
            && !self.is_ifc(b)
        {
            if let Some(k) =
                self.b[b as usize].kids.iter().rev().find(|k| !self.s(**k).out_of_flow() && !self.s(**k).floating())
            {
                let c = self.bottom_margin(*k, aw);
                r = (r.0.max(c.0), r.1.min(c.1));
            }
        }
        r
    }
    fn float(&mut self, k: Bid, cw: f32, ch: Option<f32>, y: f32, x0: f32, x1: f32, fl: &mut FlCtx, e: [f32; 4]) {
        let mg = self.margins(k, cw);
        self.layout(k, Cs { aw: cw, ah: ch, w: None, h: None, shrink: true }, None);
        let (w, h) = (self.b[k as usize].w + mg[1] + mg[3], self.b[k as usize].h + mg[0] + mg[2]);
        let s = self.s(k).clone();
        let right = matches!(s.k(P::Float), K::Right | K::InlineEnd);
        let mut y = fl.f.clear(s.k(P::Clear), y + fl.y);
        // Floats may not start above earlier ones.
        for r in fl.f.l.iter().chain(&fl.f.r) {
            y = y.max(r.y);
        }
        loop {
            let (l, r) = fl.f.band(y, h.max(1.0), fl.x + x0, fl.x + x1);
            if r - l + 0.01 >= w || (l <= fl.x + x0 && r >= fl.x + x1) {
                let x = if right { r - w } else { l };
                let v = if right { &mut fl.f.r } else { &mut fl.f.l };
                v.push(Rect::new(x, y, w, h));
                self.put(k, x - fl.x + mg[3] + e[3], y - fl.y + mg[0] + e[0], cw, ch);
                return;
            }
            match fl.f.next(y) {
                Some(n) => y = n,
                None => return,
            }
        }
    }
    /// First baseline from the top of the border box.
    fn baseline(&self, b: Bid) -> Option<f32> {
        let x = &self.b[b as usize];
        if let Some(i) = &x.ifc {
            return i.lines.first().map(|l| l.y + l.base);
        }
        x.base
    }
    fn last_baseline(&self, b: Bid) -> Option<f32> {
        let x = &self.b[b as usize];
        if let Some(i) = &x.ifc {
            return i.lines.last().map(|l| l.y + l.base);
        }
        if x.kind == Kind::Block {
            for k in x.kids.iter().rev() {
                if self.s(*k).out_of_flow() || self.s(*k).floating() {
                    continue;
                }
                if let Some(v) = self.last_baseline(*k) {
                    return Some(self.b[*k as usize].y + v);
                }
            }
        }
        x.base
    }
    // ------------------------------------------------------------ inline
    fn items(&self, b: Bid, root: Bid, text: &mut String, o: &mut Vec<It>, sp: &mut bool) {
        for k in &self.b[b as usize].kids {
            let k = *k;
            let x = &self.b[k as usize];
            if x.style.out_of_flow() && x.kind != Kind::Text {
                o.push(It::Abs(k));
                continue;
            }
            if x.style.floating() && x.kind != Kind::Text {
                o.push(It::Float(k));
                continue;
            }
            match x.kind {
                Kind::Text => {
                    let ws = x.style.k(P::WhiteSpace);
                    let tt = x.style.k(P::TextTransform);
                    let st = text.len() as u32;
                    let mut from = st;
                    let mut start = true;
                    let src = self.text(k);
                    let col = collapses(ws);
                    for c in src.chars() {
                        let nl = c == '\n' && !matches!(ws, K::Normal | K::Nowrap);
                        if nl {
                            if text.ends_with(' ') && col && text.len() as u32 > from {
                                text.pop();
                            }
                            if text.len() as u32 > from {
                                o.push(It::Text(k, from, text.len() as u32));
                            }
                            o.push(It::Br);
                            from = text.len() as u32;
                            *sp = col;
                            start = true;
                            continue;
                        }
                        if col && matches!(c, ' ' | '\n' | '\t' | '\r' | '\x0c') {
                            if !*sp {
                                text.push(' ');
                                *sp = true;
                            }
                            start = true;
                            continue;
                        }
                        *sp = false;
                        match (c, tt) {
                            ('\t', _) => {
                                for _ in 0..x.style.n(P::TabSize) as usize {
                                    text.push(' ');
                                }
                            }
                            ('\r', _) => {}
                            (c, K::Uppercase) => text.extend(c.to_uppercase()),
                            (c, K::Lowercase) => text.extend(c.to_lowercase()),
                            (c, K::Capitalize) if start => text.extend(c.to_uppercase()),
                            (c, _) => text.push(c),
                        }
                        start = c == ' ' || c == '-' && tt == K::Capitalize;
                    }
                    if text.len() as u32 > from {
                        o.push(It::Text(k, from, text.len() as u32));
                    }
                }
                Kind::Br => {
                    o.push(It::Br);
                    *sp = true;
                }
                Kind::Inline => {
                    o.push(It::Open(k));
                    self.items(k, root, text, o, sp);
                    o.push(It::Close(k));
                }
                _ if x.inline => {
                    o.push(It::Atom(k));
                    *sp = false;
                }
                _ => {
                    o.push(It::Block(k));
                    *sp = true;
                }
            }
        }
    }
    fn inline(&mut self, b: Bid, cw: f32, ch: Option<f32>, e: [f32; 4], fl: &mut FlCtx) -> f32 {
        let mut text = String::new();
        let mut its = vec![];
        let mut sp = true;
        self.items(b, b, &mut text, &mut its, &mut sp);
        let bs = self.s(b).clone();
        let rtx = Tx::new(&bs);
        let strut = line_height(&bs, &rtx);
        let bidi = self.bidi(&bs, &text, &its);
        let mut out = Ifc::default();
        let mut y = 0.0f32;
        let (mut i, mut off) = (0usize, 0u32);
        let mut open: Vec<Bid> = vec![];
        let mut first = true;
        let clamp = bs.n(P::LineClamp);
        let ell = bs.k(P::TextOverflow) == K::Ellipsis && bs.clips();
        let mut txs: Vec<(*const Style, Tx)> = vec![];
        let mut done = false;
        while i < its.len() && !done {
            let mut fr: Vec<Frag> = vec![];
            let mut abs: Vec<(Bid, f32)> = vec![];
            let mut x = if first { bs.l(P::TextIndent).or0(cw) } else { 0.0 };
            // Break point: item, offset, fragment count, x, open depth.
            let mut brk: Option<(usize, u32, usize, Vec<Bid>)> = None;
            let start_open = open.clone();
            let (mut l0, mut r0) = {
                let (a, z) = fl.f.band(fl.y + y, strut, fl.x, fl.x + cw);
                (a - fl.x, z - fl.x)
            };
            let mut forced = false;
            let mut started = false;
            let mut any = false;
            'line: while i < its.len() {
                let avail = r0 - l0 + 0.02;
                match its[i] {
                    It::Text(k, s, en) => {
                        let st = self.s(k).clone();
                        let col = collapses(st.k(P::WhiteSpace));
                        let wr = wraps(&st);
                        let p = Rc::as_ptr(&st);
                        let tx = match txs.iter().find(|t| t.0 == p) {
                            Some(t) => t.1.clone(),
                            None => {
                                let t = Tx::new(&st);
                                txs.push((p, t.clone()));
                                t
                            }
                        };
                        let mut at = off.max(s);
                        while at < en {
                            let r = &text[at as usize..en as usize];
                            if r.starts_with(' ') {
                                if col && !started {
                                    at += 1;
                                    continue;
                                }
                                let w = tx.space();
                                let pw = st.k(P::WhiteSpace) == K::BreakSpaces && x + w > avail;
                                if pw {
                                    if brk.is_some() {
                                        off = at;
                                        forced = false;
                                        break 'line;
                                    }
                                }
                                fr.push(Frag {
                                    b: k,
                                    k: Fk::Text,
                                    s: at,
                                    e: at + 1,
                                    x,
                                    y: 0.0,
                                    w,
                                    h: 0.0,
                                    base: 0.0,
                                    extra: 0.0,
                                    rtl: false,
                                });
                                x += w;
                                at += 1;
                                if wr {
                                    brk = Some((i, at, fr.len(), open.clone()));
                                }
                                started = true;
                                continue;
                            }
                            let (seg, opp) = segments(r).next().unwrap();
                            let opp = opp || at as usize + seg.len() == en as usize && false;
                            let mut seg = seg;
                            let mut w = tx.width(seg);
                            let all = st.k(P::WordBreak) == K::BreakAll;
                            if wr && x + w > avail {
                                if brk.is_some() && !(all && x < avail) {
                                    let (bi, bo, n, op) = brk.take().unwrap();
                                    fr.truncate(n);
                                    i = bi;
                                    off = bo;
                                    open = op;
                                    break 'line;
                                }
                                if !any && (r0 - l0) < cw {
                                    if let Some(n) = fl.f.next(fl.y + y) {
                                        y = n - fl.y;
                                        let (a, z) = fl.f.band(fl.y + y, strut, fl.x, fl.x + cw);
                                        l0 = a - fl.x;
                                        r0 = z - fl.x;
                                        continue 'line;
                                    }
                                }
                                if all
                                    || matches!(st.k(P::OverflowWrap), K::BreakWord | K::Anywhere)
                                    || st.k(P::WordBreak) == K::BreakWord
                                {
                                    let mut n = 0;
                                    for (ci, c) in seg.char_indices() {
                                        let q = ci + c.len_utf8();
                                        if x + tx.width(&seg[..q]) > avail && (n > 0 || any) {
                                            break;
                                        }
                                        n = q;
                                    }
                                    if n == 0 {
                                        off = at;
                                        break 'line;
                                    }
                                    if n < seg.len() {
                                        seg = &seg[..n];
                                        w = tx.width(seg);
                                        fr.push(Frag {
                                            b: k,
                                            k: Fk::Text,
                                            s: at,
                                            e: at + n as u32,
                                            x,
                                            y: 0.0,
                                            w,
                                            h: 0.0,
                                            base: 0.0,
                                            extra: 0.0,
                                            rtl: false,
                                        });
                                        off = at + n as u32;
                                        break 'line;
                                    }
                                }
                            }
                            fr.push(Frag {
                                b: k,
                                k: Fk::Text,
                                s: at,
                                e: at + seg.len() as u32,
                                x,
                                y: 0.0,
                                w,
                                h: 0.0,
                                base: 0.0,
                                extra: 0.0,
                                rtl: false,
                            });
                            x += w;
                            at += seg.len() as u32;
                            started = true;
                            any = true;
                            if opp && wr {
                                brk = Some((i, at, fr.len(), open.clone()));
                            }
                        }
                        off = 0;
                        i += 1;
                    }
                    It::Open(k) => {
                        self.set_pad(k, cw);
                        let (mut ed, mut m) = (self.edges(k), self.margins(k, cw));
                        if self.s(k).k(P::Direction) == K::Rtl {
                            ed.swap(1, 3);
                            m.swap(1, 3);
                        }
                        x += m[3];
                        fr.push(Frag {
                            b: k,
                            k: Fk::Edge(1),
                            s: 0,
                            e: 0,
                            x,
                            y: 0.0,
                            w: 0.0,
                            h: 0.0,
                            base: 0.0,
                            extra: 0.0,
                            rtl: false,
                        });
                        x += ed[3];
                        if ed[3] + m[3] > 0.0 {
                            started = true;
                        }
                        open.push(k);
                        i += 1;
                    }
                    It::Close(k) => {
                        let (mut ed, mut m) = (self.edges(k), self.margins(k, cw));
                        if self.s(k).k(P::Direction) == K::Rtl {
                            ed.swap(1, 3);
                            m.swap(1, 3);
                        }
                        x += ed[1];
                        fr.push(Frag {
                            b: k,
                            k: Fk::Edge(2),
                            s: 0,
                            e: 0,
                            x,
                            y: 0.0,
                            w: 0.0,
                            h: 0.0,
                            base: 0.0,
                            extra: 0.0,
                            rtl: false,
                        });
                        x += m[1];
                        open.pop();
                        i += 1;
                        if let Some(bk) = &mut brk {
                            if bk.0 == i - 1 && bk.2 == fr.len() - 1 {
                                *bk = (i, 0, fr.len(), open.clone());
                            }
                        }
                    }
                    It::Atom(k) => {
                        let mg = self.margins(k, cw);
                        self.layout(k, Cs { aw: cw, ah: ch, w: None, h: None, shrink: true }, None);
                        let w = self.b[k as usize].w + mg[1] + mg[3];
                        let wr = wraps(self.s(self.b[k as usize].parent));
                        if wr && x + w > avail && any {
                            if let Some((bi, bo, n, op)) = brk.take() {
                                if n < fr.len() || bi < i {
                                    fr.truncate(n);
                                    i = bi;
                                    off = bo;
                                    open = op;
                                    break 'line;
                                }
                            }
                            if fr.last().is_some_and(|f| f.k != Fk::Text) || fr.is_empty() {
                                break 'line;
                            }
                            break 'line;
                        }
                        if x + w > avail && !any && (r0 - l0) < cw {
                            if let Some(n) = fl.f.next(fl.y + y) {
                                y = n - fl.y;
                                let (a, z) = fl.f.band(fl.y + y, strut, fl.x, fl.x + cw);
                                l0 = a - fl.x;
                                r0 = z - fl.x;
                                continue 'line;
                            }
                        }
                        fr.push(Frag {
                            b: k,
                            k: Fk::Atom,
                            s: 0,
                            e: 0,
                            x: x + mg[3],
                            y: 0.0,
                            w: self.b[k as usize].w,
                            h: self.b[k as usize].h,
                            base: 0.0,
                            extra: 0.0,
                            rtl: false,
                        });
                        x += w;
                        i += 1;
                        started = true;
                        any = true;
                        if wr {
                            brk = Some((i, 0, fr.len(), open.clone()));
                        }
                    }
                    It::Br => {
                        i += 1;
                        forced = true;
                        break 'line;
                    }
                    It::Float(k) => {
                        i += 1;
                        // A float that no longer fits goes below this line.
                        let mg = self.margins(k, cw);
                        self.layout(k, Cs { aw: cw, ah: ch, w: None, h: None, shrink: true }, None);
                        let w = self.b[k as usize].w + mg[1] + mg[3];
                        let fy = if any && x + w > avail { y + strut } else { y };
                        self.float(k, cw, ch, fy, 0.0, cw, fl, e);
                        let (a, z) = fl.f.band(fl.y + y, strut, fl.x, fl.x + cw);
                        l0 = a - fl.x;
                        r0 = z - fl.x;
                    }
                    It::Abs(k) => {
                        i += 1;
                        abs.push((k, x));
                    }
                    It::Block(k) => {
                        if any || fr.iter().any(|f| matches!(f.k, Fk::Edge(_)) && f.w > 0.0) {
                            break 'line;
                        }
                        i += 1;
                        let mg = self.margins(k, cw);
                        y += mg[0];
                        self.layout(
                            k,
                            Cs { aw: cw, ah: ch, w: None, h: None, shrink: false },
                            Some(FlCtx { f: fl.f, x: fl.x + mg[3], y: fl.y + y }),
                        );
                        let (al, ar) = (self.s(k).l(P::MarginLeft).auto(), self.s(k).l(P::MarginRight).auto());
                        let free = (cw - self.b[k as usize].w).max(0.0);
                        let kx = if al && ar {
                            free / 2.0
                        } else if al {
                            free
                        } else {
                            mg[3]
                        };
                        self.put(k, e[3] + kx, e[0] + y, cw, ch);
                        let (kb, bh) = (self.last_baseline(k), self.b[k as usize].h);
                        out.lines.push(Line {
                            y: e[0] + y,
                            h: bh,
                            base: kb.unwrap_or(bh),
                            end: out.frags.len() as u32,
                        });
                        y += bh + mg[2];
                        fr.clear();
                        continue 'line;
                    }
                }
            }
            let rtl = bs.k(P::Direction) == K::Rtl;
            for (k, ax) in &abs {
                let blk = !self.b[*k as usize].inline;
                if rtl {
                    let yy = if blk && any { y + strut } else { y };
                    self.put(*k, e[3] + if blk { cw } else { r0 - ax }, e[0] + yy, cw, ch);
                    continue;
                }
                let yy = if blk && any { y + strut } else { y };
                self.put(*k, e[3] + if blk { 0.0 } else { l0 + ax }, e[0] + yy, cw, ch);
            }
            let last = i >= its.len() || forced || matches!(its[i], It::Block(_));
            // Nothing on this line: only edges of empty inline boxes.
            if !any
                && !forced
                && fr.iter().all(|f| {
                    matches!(f.k, Fk::Edge(_)) && self.edges(f.b).iter().all(|v| *v == 0.0)
                        || f.k == Fk::Text && collapses(self.s(f.b).k(P::WhiteSpace))
                })
            {
                for f in &fr {
                    let k = &mut self.b[f.b as usize];
                    if k.kind == Kind::Inline {
                        k.x = e[3] + l0 + f.x;
                        k.y = e[0] + y;
                        k.w = 0.0;
                        k.h = 0.0;
                    }
                }
                first = false;
                continue;
            }
            if !clamp.is_nan() && out.lines.len() + 1 >= clamp as usize && i < its.len() {
                done = true;
            }
            let h = self.finish(
                b,
                &bs,
                &rtx,
                strut,
                fr,
                &start_open,
                &open,
                last,
                e,
                y,
                l0,
                r0,
                &text,
                &mut out,
                ell || done,
                done,
                &txs,
                cw,
                ch,
                bidi.as_ref(),
            );
            y += h;
            first = false;
        }
        out.frags.shrink_to_fit();
        out.lines.shrink_to_fit();
        text.shrink_to_fit();
        out.text = text;
        self.b[b as usize].ifc = Some(Box::new(out));
        y
    }
    fn bidi(&self, bs: &Style, text: &str, its: &[It]) -> Option<Bidi> {
        let rtl = bs.k(P::Direction) == K::Rtl;
        let odd = |s: &Style| s.k(P::UnicodeBidi) != K::Normal && s.k(P::Direction) == K::Rtl;
        if !rtl && !crate::text::has_rtl(text) && !its.iter().any(|i| matches!(i, It::Open(k) if odd(self.s(*k)))) {
            return None;
        }
        let mut t = String::with_capacity(text.len() + 16);
        let mut b = Bidi { base: rtl as u8, lv: vec![], text: vec![], atoms: HashMap::new() };
        // How a box or the block itself separates its text from the rest.
        let marks = |s: &Style| {
            let r = s.k(P::Direction) == K::Rtl;
            match s.k(P::UnicodeBidi) {
                K::Embed => (if r { "\u{202b}" } else { "\u{202a}" }, "\u{202c}"),
                K::Isolate => (if r { "\u{2067}" } else { "\u{2066}" }, "\u{2069}"),
                K::Override => (if r { "\u{202e}" } else { "\u{202d}" }, "\u{202c}"),
                K::IsolateOverride => (if r { "\u{2068}\u{202e}" } else { "\u{2068}\u{202d}" }, "\u{202c}\u{2069}"),
                K::Plaintext => ("\u{2068}", "\u{2069}"),
                _ => ("", ""),
            }
        };
        let over = matches!(bs.k(P::UnicodeBidi), K::Override | K::IsolateOverride);
        if over {
            t.push_str(if rtl { "\u{202e}" } else { "\u{202d}" });
        }
        for i in its {
            match i {
                It::Text(_, a, z) => {
                    b.text.push((*a, t.len() as u32));
                    t.push_str(&text[*a as usize..*z as usize]);
                }
                It::Open(k) => t.push_str(marks(self.s(*k)).0),
                It::Close(k) => t.push_str(marks(self.s(*k)).1),
                It::Atom(k) => {
                    b.atoms.insert(*k, t.len() as u32);
                    t.push('\u{fffc}');
                }
                It::Br | It::Block(_) => t.push('\u{2028}'),
                It::Float(_) | It::Abs(_) => {}
            }
        }
        let plain = bs.k(P::UnicodeBidi) == K::Plaintext;
        let lv = if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() };
        let r = unicode_bidi::BidiInfo::new(&t, if plain { None } else { Some(lv) });
        b.lv = r.levels.iter().map(|l| l.number()).collect();
        Some(b)
    }
    /// Puts the parts of a line in the order they are shown and gives them their
    /// places. Edges of inline boxes stay beside the content next to them.
    fn reorder(
        &self,
        b: &Bidi,
        fr: Vec<Frag>,
        text: &str,
        txs: &[(*const Style, Tx)],
        cw: f32,
        mut x: f32,
    ) -> (Vec<Frag>, f32) {
        let mut u: Vec<(u8, Frag)> = Vec::with_capacity(fr.len() + 4);
        let mut ed: Vec<Frag> = vec![];
        // The part before each edge, for boxes without any content.
        let mut prev: Vec<(Bid, u32)> = vec![];
        for f in fr {
            match f.k {
                Fk::Text => {
                    let t = &text[f.s as usize..f.e as usize];
                    let mut at = f.s;
                    let mut l = b.text(at);
                    let st = self.s(f.b);
                    let tx = txs.iter().find(|t| t.0 == Rc::as_ptr(st));
                    let width = |s: &str| {
                        let w = tx.map_or_else(|| Tx::new(st).width(s), |t| t.1.width(s));
                        w + f.extra * s.matches(' ').count() as f32
                    };
                    for (i, _) in t.char_indices() {
                        let p = f.s + i as u32;
                        let n = b.text(p);
                        if n != l {
                            u.push((
                                l,
                                Frag { s: at, e: p, w: width(&text[at as usize..p as usize]), rtl: l & 1 != 0, ..f },
                            ));
                            (at, l) = (p, n);
                        }
                    }
                    let w = if at == f.s { f.w } else { width(&text[at as usize..f.e as usize]) };
                    u.push((l, Frag { s: at, w, rtl: l & 1 != 0, ..f }));
                }
                Fk::Atom => {
                    let l = b.atoms.get(&f.b).and_then(|i| b.lv.get(*i as usize)).copied().unwrap_or(b.base);
                    u.push((l, f));
                }
                Fk::Edge(_) => {
                    prev.push(u.last().map_or((0, 0), |q| (q.1.b, q.1.s)));
                    ed.push(f);
                }
                Fk::Ellipsis => u.push((b.base, f)),
            }
        }
        // Spaces at the end belong to the block.
        for q in u.iter_mut().rev() {
            match q.1.k {
                Fk::Text if text[q.1.s as usize..q.1.e as usize].bytes().all(|c| c == b' ') => q.0 = b.base,
                _ => break,
            }
        }
        let max = u.iter().map(|q| q.0).max().unwrap_or(0);
        for l in (1..=max).rev() {
            let mut i = 0;
            while i < u.len() {
                let j = (i..u.len()).find(|j| u[*j].0 < l).unwrap_or(u.len());
                u[i..j].reverse();
                i = j + 1;
            }
        }
        // The start of a box goes before what is shown first of it, or behind
        // what is shown last if the box runs from right to left. Inner boxes
        // come first, because outer ones enclose their edges.
        let mut u: Vec<Frag> = u.into_iter().map(|q| q.1).collect();
        let up = |f: &Frag| if matches!(f.k, Fk::Edge(_) | Fk::Ellipsis) { f.b } else { self.b[f.b as usize].parent };
        let within = |mut k: Bid, a: Bid| {
            while k != 0 && k != a {
                k = self.b[k as usize].parent;
            }
            k == a
        };
        let depth = |mut k: Bid| {
            let mut n = 0;
            while k != 0 {
                k = self.b[k as usize].parent;
                n += 1;
            }
            n
        };
        let mut ed: Vec<(u32, (Bid, u32), Frag)> = ed.into_iter().zip(prev).map(|(f, p)| (depth(f.b), p, f)).collect();
        ed.sort_by_key(|e| std::cmp::Reverse(e.0));
        for (_, p, mut f) in ed {
            f.rtl = self.s(f.b).k(P::Direction) == K::Rtl;
            let left = (f.k == Fk::Edge(1)) != f.rtl;
            let at = if left {
                u.iter().position(|q| within(up(q), f.b))
            } else {
                u.iter().rposition(|q| within(up(q), f.b)).map(|i| i + 1)
            };
            let at = at.unwrap_or_else(|| u.iter().position(|q| (q.b, q.s) == p).map_or(0, |i| i + 1));
            u.insert(at, f);
        }
        let place = |mut f: Frag| {
            let (before, w, after) = match f.k {
                Fk::Edge(v) => {
                    let (ed, m) = (self.edges(f.b), self.margins(f.b, cw));
                    if (v == 1) != f.rtl {
                        (m[3], ed[3], 0.0)
                    } else {
                        (0.0, ed[1], m[1])
                    }
                }
                Fk::Atom => {
                    let m = self.margins(f.b, cw);
                    (m[3], f.w, m[1])
                }
                _ => (0.0, f.w, 0.0),
            };
            f.x = x + before;
            f.w = w;
            x += before + w + after;
            f
        };
        let u = u.into_iter().map(place).collect();
        (u, x)
    }
    /// Vertical shift of an inline box's baseline relative to the line's.
    fn valign(&self, b: Bid, root: Bid) -> f32 {
        if b == root {
            return 0.0;
        }
        let x = &self.b[b as usize];
        let up = if x.parent == root || x.parent == 0 { 0.0 } else { self.valign(x.parent, root) };
        if x.kind == Kind::Text {
            return up;
        }
        let ps = self.s(x.parent);
        let em = ps.em();
        up + match x.style.l(P::VerticalAlign) {
            Len::K(K::Sub) => (em / 5.0 + 1.0).floor(),
            Len::K(K::Super) => -(em / 3.0 + 1.0).floor(),
            Len::K(K::Middle) if x.kind == Kind::Inline => {
                let t = Tx::new(ps);
                let m = Tx::new(&x.style).set.metrics(x.style.em());
                (m.0 - m.1) / 2.0 - t.set.main().map_or(0.5, |f| f.xh) * em / 2.0
            }
            Len::K(K::TextTop) if x.kind == Kind::Inline => {
                let (p, m) = (Tx::new(ps).set.metrics(em), Tx::new(&x.style).set.metrics(x.style.em()));
                m.0 - p.0
            }
            Len::K(K::TextBottom) if x.kind == Kind::Inline => {
                let (p, m) = (Tx::new(ps).set.metrics(em), Tx::new(&x.style).set.metrics(x.style.em()));
                p.1 - m.1
            }
            Len::K(_) => 0.0,
            l => -l.or0(line_height(&x.style, &Tx::new(&x.style))),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &mut self,
        b: Bid,
        bs: &Style,
        rtx: &Tx,
        strut: f32,
        mut fr: Vec<Frag>,
        start: &[Bid],
        end: &[Bid],
        last: bool,
        e: [f32; 4],
        y: f32,
        l0: f32,
        r0: f32,
        text: &str,
        out: &mut Ifc,
        ell: bool,
        force: bool,
        txs: &[(*const Style, Tx)],
        cw: f32,
        ch: Option<f32>,
        bidi: Option<&Bidi>,
    ) -> f32 {
        // Trailing spaces hang.
        let mut width = 0.0f32;
        let mut tail = 0.0;
        for k in (0..fr.len()).rev() {
            let f = &mut fr[k];
            match f.k {
                Fk::Text if &text[f.s as usize..f.e as usize] == " " && collapses(self.s(f.b).k(P::WhiteSpace)) => {
                    tail += f.w;
                    let w = f.w;
                    f.w = 0.0;
                    f.e = f.s;
                    for g in &mut fr[k + 1..] {
                        g.x -= w;
                    }
                }
                Fk::Edge(_) => {}
                _ => break,
            }
        }
        let _ = tail;
        fr.retain(|f| f.k != Fk::Text || f.e > f.s);
        for f in &fr {
            width = width.max(f.x + f.w);
        }
        let avail = r0 - l0;
        // Ellipsis for overflowing or clamped lines.
        if ell && (width > avail + 0.5 || force) {
            let w = rtx.width("…");
            let mut n = fr.len();
            let mut xe = 0.0;
            for (k, f) in fr.iter_mut().enumerate() {
                if matches!(f.k, Fk::Edge(_)) {
                    continue;
                }
                if f.x + f.w + w > avail {
                    n = k;
                    if f.k == Fk::Text {
                        let t = &text[f.s as usize..f.e as usize];
                        let tx = Tx::new(self.s(f.b));
                        let mut q = 0;
                        for (i, c) in t.char_indices() {
                            let r = i + c.len_utf8();
                            if f.x + tx.width(&t[..r]) + w > avail {
                                break;
                            }
                            q = r;
                        }
                        if q > 0 {
                            f.e = f.s + q as u32;
                            f.w = tx.width(&t[..q]);
                            n = k + 1;
                        }
                        xe = f.x + if q > 0 { f.w } else { 0.0 };
                    }
                    break;
                }
                xe = f.x + f.w;
            }
            let par = fr.get(n.saturating_sub(1)).map_or(b, |f| f.b);
            let edges: Vec<Frag> =
                fr.drain(n..).filter(|f| f.k == Fk::Edge(2)).map(|f| Frag { x: xe + w, ..f }).collect();
            fr.push(Frag {
                b: par,
                k: Fk::Ellipsis,
                s: 0,
                e: 0,
                x: xe,
                y: 0.0,
                w,
                h: 0.0,
                base: 0.0,
                extra: 0.0,
                rtl: false,
            });
            fr.extend(edges);
            width = xe + w;
        }
        // Merge runs of one text box.
        let mut m: Vec<Frag> = Vec::with_capacity(fr.len());
        for f in fr {
            if let Some(l) = m.last_mut() {
                if f.k == Fk::Text && l.k == Fk::Text && l.b == f.b && l.e == f.s {
                    l.e = f.e;
                    l.w += f.w;
                    continue;
                }
            }
            m.push(f);
        }
        let mut fr = m;
        // Horizontal alignment.
        let free = avail - width;
        let rtl = bs.k(P::Direction) == K::Rtl;
        let mut al = bs.k(P::TextAlign);
        if al == K::Justify && last {
            al = K::Start;
        }
        let mut dx = match al {
            K::Center | K::WebkitCenter => (free / 2.0).max(0.0),
            K::Right => free.max(0.0),
            K::End => {
                if rtl {
                    0.0
                } else {
                    free.max(0.0)
                }
            }
            // A line that is too long sticks out at its end.
            K::Start if rtl => free,
            K::Justify if free > 0.0 => {
                let n: usize = fr
                    .iter()
                    .filter(|f| f.k == Fk::Text)
                    .map(|f| text[f.s as usize..f.e as usize].matches(' ').count())
                    .sum();
                if n > 0 {
                    let ex = free / n as f32;
                    let mut a = 0.0;
                    for f in &mut fr {
                        f.x += a;
                        if f.k == Fk::Text {
                            let c = text[f.s as usize..f.e as usize].matches(' ').count() as f32;
                            f.extra = ex;
                            f.w += c * ex;
                            a += c * ex;
                        }
                    }
                }
                0.0
            }
            _ => 0.0,
        };
        if let Some(b) = bidi {
            let x0 = fr.iter().map(|f| f.x).fold(f32::MAX, f32::min);
            let w;
            (fr, w) = self.reorder(b, fr, text, txs, cw, if rtl { 0.0 } else { x0.max(0.0) });
            // The sides of a box that goes on in another line may differ.
            if rtl && matches!(al, K::Start | K::Right) {
                dx = avail - w;
            }
        }
        // Vertical metrics.
        let rm = rtx.set.metrics(bs.em());
        let quirk = self.d.quirks && !fr.iter().any(|f| f.k == Fk::Text);
        let half = (strut - rm.0 - rm.1) / 2.0;
        let (mut asc, mut desc) = if quirk { (0.0f32, 0.0f32) } else { ((rm.0 + half).floor(), 0.0) };
        if !quirk {
            desc = strut - asc;
        }
        let mut tall = 0.0f32;
        // (ascent, descent, shift) for each fragment's box.
        let mut info: Vec<(f32, f32, f32)> = Vec::with_capacity(fr.len());
        for f in &fr {
            if f.k == Fk::Atom {
                let mg = self.margins(f.b, cw);
                let st = self.s(f.b).clone();
                let outer = f.h + mg[0] + mg[2];
                let bl = if st.clips() && self.b[f.b as usize].kind == Kind::Block {
                    None
                } else if matches!(self.b[f.b as usize].kind, Kind::Flex | Kind::Grid | Kind::Table) {
                    self.baseline(f.b)
                } else {
                    self.last_baseline(f.b)
                };
                let bl = mg[0] + bl.unwrap_or(f.h + mg[2]);
                let par = self.b[f.b as usize].parent;
                let ps = self.s(par);
                let sh = if par == b { 0.0 } else { self.valign(par, b) };
                let (a, d2) = match st.l(P::VerticalAlign) {
                    Len::K(K::Top | K::Bottom) => {
                        tall = tall.max(outer);
                        info.push((bl, outer - bl, f32::NAN));
                        continue;
                    }
                    Len::K(K::Middle) => {
                        let xh = Tx::new(ps).set.main().map_or(0.5, |f| f.xh) * ps.em();
                        (outer / 2.0 + xh / 2.0, outer / 2.0 - xh / 2.0)
                    }
                    Len::K(K::TextTop) => {
                        let m = Tx::new(ps).set.metrics(ps.em());
                        (m.0, outer - m.0)
                    }
                    Len::K(K::TextBottom) => {
                        let m = Tx::new(ps).set.metrics(ps.em());
                        (outer - m.1, m.1)
                    }
                    Len::K(K::Sub) => {
                        let s = (ps.em() / 5.0 + 1.0).floor();
                        (bl - s, outer - bl + s)
                    }
                    Len::K(K::Super) => {
                        let s = (ps.em() / 3.0 + 1.0).floor();
                        (bl + s, outer - bl - s)
                    }
                    Len::K(_) => (bl, outer - bl),
                    l => {
                        let s = l.or0(line_height(&st, &Tx::new(&st)));
                        (bl + s, outer - bl - s)
                    }
                };
                asc = asc.max(a - sh);
                desc = desc.max(d2 + sh);
                info.push((a, d2, sh));
                continue;
            }
            let st = self.s(f.b);
            let tx = txs.iter().find(|t| t.0 == Rc::as_ptr(st)).map(|t| t.1.clone()).unwrap_or_else(|| Tx::new(st));
            let mt = tx.set.metrics(st.em());
            let lh = line_height(st, &tx);
            let sh = self.valign(f.b, b);
            let ib = if self.b[f.b as usize].kind == Kind::Text { self.b[f.b as usize].parent } else { f.b };
            let tb = ib != b && matches!(self.s(ib).l(P::VerticalAlign), Len::K(K::Top | K::Bottom));
            if tb {
                tall = tall.max(lh);
                info.push((mt.0, mt.1, f32::NAN));
                continue;
            }
            let hl = ((lh - mt.0 - mt.1) / 2.0 + mt.0).floor() - mt.0;
            if !(self.d.quirks && matches!(f.k, Fk::Edge(_))) {
                asc = asc.max(mt.0 + hl - sh);
                desc = desc.max(lh - mt.0 - hl + sh);
            }
            info.push((mt.0, mt.1, sh));
        }
        for k in start {
            if quirk {
                break;
            }
            let st = self.s(*k);
            let tx = Tx::new(st);
            let mt = tx.set.metrics(st.em());
            let lh = line_height(st, &tx);
            let hl = ((lh - mt.0 - mt.1) / 2.0 + mt.0).floor() - mt.0;
            let sh = self.valign(*k, b);
            if !matches!(st.l(P::VerticalAlign), Len::K(K::Top | K::Bottom)) {
                asc = asc.max(mt.0 + hl - sh);
                desc = desc.max(lh - mt.0 - hl + sh);
            }
        }
        let mut h = asc + desc;
        if tall > h {
            h = tall;
        }
        let base = asc;
        let top = e[0] + y;
        // Positions; inline box pieces are assembled from their edges.
        let mut boxes: Vec<(Bid, f32, u8, usize)> = start.iter().map(|k| (*k, l0 + dx, 0, 0)).collect();
        let mut pieces: Vec<Frag> = vec![];
        let mut texts: Vec<Frag> = vec![];
        let mut order = 0;
        let left = e[3] + l0 + dx;
        let mut piece = |l: &mut Self, k: Bid, x0: f32, x1: f32, bits: u8, fresh: bool| {
            let st = l.s(k).clone();
            let tx = Tx::new(&st);
            let mt = tx.set.metrics(st.em());
            let ed = l.edges(k);
            let sh = l.valign(k, b);
            let va = st.l(P::VerticalAlign);
            let bl = match va {
                Len::K(K::Top) => mt.0,
                Len::K(K::Bottom) => h - mt.1,
                _ => base + sh,
            };
            let f = Frag {
                b: k,
                k: Fk::Edge(bits),
                s: 0,
                e: 0,
                x: x0,
                y: top + bl - mt.0 - ed[0],
                w: x1 - x0,
                h: mt.0 + mt.1 + ed[0] + ed[2],
                base: mt.0 + ed[0],
                extra: 0.0,
                rtl: false,
            };
            // The inline box itself covers all of its pieces.
            let q = &mut l.b[k as usize];
            let r = Rect::new(f.x, f.y, f.w, f.h);
            let r = if !fresh && q.h > 0.0 { Rect::new(q.x, q.y, q.w, q.h).join(r) } else { r };
            q.x = r.x;
            q.y = r.y;
            q.w = r.w;
            q.h = r.h;
            pieces.push(f);
        };
        if bidi.is_some() {
            boxes.clear();
            // Boxes come apart where text of the other direction is between.
            let mut open: Vec<(Bid, f32, f32, u8, usize)> = vec![];
            let mut seen: Vec<Bid> = start.to_vec();
            for (i, f) in fr.iter().enumerate() {
                let mut k = if matches!(f.k, Fk::Edge(_)) { f.b } else { self.b[f.b as usize].parent };
                if f.k == Fk::Ellipsis {
                    k = f.b;
                }
                let bits = match f.k {
                    Fk::Edge(v) if f.rtl => 3 - v,
                    Fk::Edge(v) => v,
                    _ => 0,
                };
                let own = k;
                while k != b && k != 0 {
                    if self.b[k as usize].kind == Kind::Inline {
                        let bits = if k == own { bits } else { 0 };
                        match open.iter_mut().find(|o| o.0 == k && o.4 + 1 >= i) {
                            Some(o) => {
                                o.2 = f.x + f.w;
                                o.3 |= bits;
                                o.4 = i;
                            }
                            None => open.push((k, f.x, f.x + f.w, bits, i)),
                        }
                    }
                    k = self.b[k as usize].parent;
                }
            }
            for (k, x0, x1, bits, _) in open {
                let fresh = !seen.contains(&k);
                if fresh {
                    seen.push(k);
                }
                piece(self, k, left + x0, left + x1, bits, fresh);
            }
        }
        for (mut f, (a, d2, sh)) in fr.into_iter().zip(info) {
            match f.k {
                Fk::Edge(_) if bidi.is_some() => {}
                Fk::Edge(1) => {
                    boxes.push((f.b, l0 + dx + f.x, 1, order));
                }
                Fk::Edge(_) => {
                    if let Some(p) = boxes.iter().rposition(|x| x.0 == f.b) {
                        let bx = boxes.remove(p);
                        piece(self, f.b, e[3] + bx.1, left + f.x, bx.2 | 2, bx.2 & 1 != 0);
                    }
                }
                Fk::Atom => {
                    let mg = self.margins(f.b, cw);
                    let outer = f.h + mg[0] + mg[2];
                    let yy = if sh.is_nan() {
                        if matches!(self.s(f.b).l(P::VerticalAlign), Len::K(K::Top)) {
                            0.0
                        } else {
                            h - outer
                        }
                    } else {
                        base + sh - a
                    };
                    let _ = d2;
                    f.x += left;
                    f.y = top + yy + mg[0];
                    self.put(f.b, f.x, f.y, cw, ch);
                    texts.push(f);
                }
                _ => {
                    let bl = if sh.is_nan() {
                        let ib = self.b[f.b as usize].parent;
                        if matches!(self.s(ib).l(P::VerticalAlign), Len::K(K::Top)) {
                            a
                        } else {
                            h - d2
                        }
                    } else {
                        base + sh
                    };
                    f.x += left;
                    f.y = top + bl - a;
                    f.h = a + d2;
                    f.base = a;
                    texts.push(f);
                }
            }
            order += 1;
        }
        let rest: Vec<(Bid, f32, u8, usize)> = boxes.drain(..).collect();
        for bx in rest {
            if end.contains(&bx.0) || true {
                piece(self, bx.0, e[3] + bx.1, left + width, bx.2, bx.2 & 1 != 0);
            }
        }
        pieces.sort_by_key(|p| p.b);
        out.frags.extend(pieces);
        out.frags.extend(texts);
        out.lines.push(Line { y: top, h, base, end: out.frags.len() as u32 });
        h
    }
    // ------------------------------------------------------------ positioned
    /// Rectangle (in document coordinates) that positions `b`.
    fn cb(&self, b: Bid) -> (Rect, bool) {
        let fixed = self.s(b).k(P::Position) == K::Fixed;
        let mut p = self.b[b as usize].parent;
        while p > 1 {
            let s = self.s(p);
            if s.transformed()
                || s.some(P::Filter).is_some()
                || !fixed && (s.positioned())
                || s.m(P::ContainProp)
                    .is_some_and(|t| t.iter().any(|k| matches!(k.id(), "layout" | "content" | "strict" | "paint")))
            {
                break;
            }
            p = self.b[p as usize].parent;
        }
        if p <= 1 {
            return (Rect::new(0.0, 0.0, self.vw, self.vh), true);
        }
        let (x, y) = origin(&self.b, p);
        let q = self.borders(p);
        let k = &self.b[p as usize];
        (Rect::new(x + q[3], y + q[0], (k.w - q[1] - q[3]).max(0.0), (k.h - q[0] - q[2]).max(0.0)), false)
    }
    fn absolutes(&mut self) {
        for b in 2..self.b.len() as Bid {
            if !self.s(b).out_of_flow() || matches!(self.b[b as usize].kind, Kind::Text | Kind::Br) {
                continue;
            }
            let (r, _) = self.cb(b);
            let s = self.s(b).clone();
            let (ox, oy) = origin(&self.b, self.up(b));
            let (sx, sy) = (self.b[b as usize].x + ox - r.x, self.b[b as usize].y + oy - r.y);
            let f = |p: P, base: f32| s.l(p).px(base);
            let (l, rt, t, bt) = (f(P::Left, r.w), f(P::Right, r.w), f(P::Top, r.h), f(P::Bottom, r.h));
            let mut m = self.margins(b, r.w);
            self.set_pad(b, r.w);
            let ed = self.edges(b);
            let replaced = self.b[b as usize].kind == Kind::Replaced;
            let mut c = Cs { aw: r.w, ah: Some(r.h), w: None, h: None, shrink: true };
            let wauto = s.l(P::Width).auto();
            let rtl = self.s(self.b[b as usize].parent).k(P::Direction) == K::Rtl;
            if wauto && !replaced && self.b[b as usize].kind != Kind::Table {
                if let (Some(l), Some(rr)) = (l, rt) {
                    if self.ratio(b).is_none() || s.l(P::Height).auto() {
                        let w = (r.w - l - rr - m[1] - m[3]).max(0.0);
                        c.w = Some(self.clamp_w(b, w, r.w, ed[1] + ed[3]));
                    }
                } else {
                    let start = if rtl { r.w - sx } else { sx };
                    c.aw = (r.w - l.or(rt).unwrap_or(start.max(0.0))).max(0.0);
                    let mm = self.mm(b);
                    let w = mm.1.min((c.aw - m[1] - m[3]).max(mm.0));
                    c.w = Some(self.clamp_w(b, w, r.w, ed[1] + ed[3]));
                    c.aw = r.w;
                }
            }
            let hauto = s.l(P::Height).auto();
            if hauto && !replaced && self.b[b as usize].kind != Kind::Table {
                if let (Some(t), Some(bb)) = (t, bt) {
                    if self.ratio(b).is_none() {
                        let h = (r.h - t - bb - m[0] - m[2]).max(0.0);
                        c.h = Some(self.clamp_h(b, h, Some(r.h), ed[0] + ed[2]));
                    }
                }
            }
            self.layout(b, c, None);
            let (w, h) = (self.b[b as usize].w, self.b[b as usize].h);
            if let (Some(l), Some(rr)) = (l, rt) {
                let free = r.w - l - rr - w - m[1] - m[3];
                let (a, z) = (s.l(P::MarginLeft).auto(), s.l(P::MarginRight).auto());
                if a && z {
                    m[3] = (free / 2.0).max(0.0);
                } else if a {
                    m[3] = free;
                }
            }
            if let (Some(t), Some(bb)) = (t, bt) {
                let free = r.h - t - bb - h - m[0] - m[2];
                let (a, z) = (s.l(P::MarginTop).auto(), s.l(P::MarginBottom).auto());
                if a && z {
                    m[0] = (free / 2.0).max(0.0);
                } else if a {
                    m[0] = free;
                }
            }
            let par = &self.b[self.b[b as usize].parent as usize];
            let flexy = matches!(par.kind, Kind::Flex | Kind::Grid);
            // Static position inside flex and grid containers honours their alignment.
            let (mut px, mut py) = (sx, sy);
            if flexy {
                let (pw, ph, pe, ps) = (par.w, par.h, self.edges(self.b[b as usize].parent), par.style.clone());
                let col = par.kind == Kind::Flex && matches!(ps.k(P::FlexDirection), K::Column | K::ColumnReverse);
                let (jc, ai) = (
                    if par.kind == Kind::Grid { ps.k(P::JustifyItems) } else { ps.k(P::JustifyContent) },
                    match s.k(P::AlignSelf) {
                        K::Auto => ps.k(P::AlignItems),
                        k => k,
                    },
                );
                let off = |k: K, free: f32| match k {
                    K::Center | K::SpaceAround | K::SpaceEvenly => free / 2.0,
                    K::FlexEnd | K::End | K::Right => free,
                    _ => 0.0,
                };
                let (iw, ih) = (pw - pe[1] - pe[3] - w - m[1] - m[3], ph - pe[0] - pe[2] - h - m[0] - m[2]);
                let (kx, ky) = if col { (ai, jc) } else { (jc, ai) };
                px += off(kx, iw) * if rtl { -1.0 } else { 1.0 };
                py += off(ky, ih);
            }
            let x = if let (true, false, Some(rr)) = (rtl, wauto, rt) {
                r.w - rr - w - m[1]
            } else if let Some(l) = l {
                l + m[3]
            } else if let Some(rr) = rt {
                r.w - rr - w - m[1]
            } else if rtl {
                px - w - m[1]
            } else {
                px + m[3]
            };
            let y = if let Some(t) = t {
                t + m[0]
            } else if let Some(bb) = bt {
                r.h - bb - h - m[2]
            } else {
                py + m[0]
            };
            let k = &mut self.b[b as usize];
            k.x = r.x + x - ox;
            k.y = r.y + y - oy;
        }
    }
    /// Computes overflow bottom-up; children have larger ids than parents.
    fn extents(&mut self) {
        for b in (1..self.b.len()).rev() {
            let s = self.b[b].style.clone();
            let kind = self.b[b].kind;
            if matches!(kind, Kind::Text | Kind::Br | Kind::Col) {
                continue;
            }
            let (w, h) = (self.b[b].w, self.b[b].h);
            let q = self.borders(b as Bid);
            let mut own = Rect::new(0.0, 0.0, w, h);
            let mut sc = own;
            if let Some(i) = &self.b[b].ifc {
                for f in &i.frags {
                    let pad = if f.k == Fk::Text { f.h * 0.3 } else { 0.0 };
                    let r = Rect::new(f.x, f.y, f.w, f.h);
                    sc = sc.join(r);
                    own = own.join(r.grow(pad));
                }
                if let Some(l) = i.lines.last() {
                    sc = sc.join(Rect::new(0.0, 0.0, 0.1, l.y + l.h + self.b[b].pad[2]));
                }
            }
            let x = &mut self.b[b];
            // Children already joined their overflow into ink and sw/sh.
            own = own.join(x.ink);
            sc = sc.join(Rect::new(0.0, 0.0, x.sw, x.sh));
            if s.clips() || kind == Kind::Replaced {
                own = Rect::new(0.0, 0.0, w, h);
            }
            if s.m(P::BoxShadow).is_some() || s.k(P::OutlineStyle) != K::None || s.some(P::Filter).is_some() {
                let g = s
                    .m(P::BoxShadow)
                    .map_or(0.0, |t| t.iter().map(|k| if let Tk::Dim(v, _) = k { v.abs() } else { 0.0 }).sum::<f32>())
                    * 1.5
                    + 8.0
                    + s.l(P::OutlineOffset).or0(0.0)
                    + if s.some(P::Filter).is_some() { 60.0 } else { 0.0 };
                own = own.grow(g);
            }
            if x.marker.is_some() {
                own = own.join(Rect::new(-60.0 - s.em() * 2.0, 0.0, 60.0, s.em() * 1.5));
            }
            x.ink = own;
            if b > 1 {
                let end = if s.clips() && !matches!(kind, Kind::Replaced) {
                    let last = x.kids.last().map(|_| x.pad);
                    last.map_or(0.0, |p| p[2])
                } else {
                    0.0
                };
                let _ = end;
            }
            x.sw = (sc.x + sc.w - q[3]).max(w - q[1] - q[3]);
            x.sh = (sc.y + sc.h - q[0]).max(h - q[0] - q[2]);
            let clip = s.clips();
            let (bx, by) = (x.x, x.y);
            let (ow, oh) = if clip || b == 1 { (w, h) } else { (sc.x + sc.w, sc.y + sc.h) };
            if b == 1 || kind == Kind::Inline {
                if kind == Kind::Inline {
                    let u = self.up(b as Bid) as usize;
                    let i = self.b[b].ink;
                    let _ = i;
                    let (sw, sh, ik) = (self.b[b].sw, self.b[b].sh, self.b[b].ink);
                    let _ = (sw, sh, ik, u);
                }
                continue;
            }
            let u = self.up(b as Bid) as usize;
            let fixed = s.k(P::Position) == K::Fixed;
            let tr = s.transformed();
            let mut r = Rect::new(own.x + bx, own.y + by, own.w, own.h);
            let mut so = Rect::new(bx, by, ow, oh);
            if tr {
                let m = crate::paint::box_matrix(&s, w, h);
                let mm = crate::raster::Mat::shift(bx, by).mul(&m);
                r = mm.rect(own);
                so = mm.rect(Rect::new(0.0, 0.0, ow, oh));
            }
            // Padding after the last in-flow child is scrollable too.
            let ups = &self.b[u];
            if ups.style.clips() && !s.out_of_flow() && ups.kind != Kind::Replaced {
                so.h += ups.pad[2] + self.margins(b as Bid, 0.0)[2];
            }
            let p = &mut self.b[u];
            p.ink = p.ink.join(r);
            if fixed {
                continue;
            }
            p.sw = p.sw.max(so.x + so.w);
            p.sh = p.sh.max(so.y + so.h);
        }
    }
    // ------------------------------------------------------------ flex
    fn flex(&mut self, b: Bid, cw: f32, ch: Option<f32>, e: [f32; 4], minh: f32) -> f32 {
        struct F {
            b: Bid,
            base: f32,
            hyp: f32,
            lo: f32,
            hi: f32,
            main: f32,
            cross: f32,
            m: [f32; 4],
            frozen: bool,
            edge: f32,
        }
        let s = self.s(b).clone();
        self.b[b as usize].ifc = None;
        let dir = s.k(P::FlexDirection);
        let col = matches!(dir, K::Column | K::ColumnReverse);
        let rev = matches!(dir, K::RowReverse | K::ColumnReverse);
        let wrap = s.k(P::FlexWrap);
        let (mg, cg) = {
            let r = s.l(P::RowGap).or0(ch.unwrap_or(0.0));
            let c = s.l(P::ColumnGap).or0(cw);
            if col {
                (r, c)
            } else {
                (c, r)
            }
        };
        let mut kids: Vec<Bid> = vec![];
        for k in self.b[b as usize].kids.clone() {
            if self.s(k).out_of_flow() {
                self.put(k, e[3], e[0], cw, ch);
            } else {
                kids.push(k);
            }
        }
        kids.sort_by_key(|k| self.s(*k).n(P::Order) as i32);
        let avail = if col { ch } else { Some(cw) };
        let mut v: Vec<F> = vec![];
        for k in kids {
            let ks = self.s(k).clone();
            let m = self.margins(k, cw);
            self.set_pad(k, cw);
            let ed = self.edges(k);
            let (edge, cedge) = if col { (ed[0] + ed[2], ed[1] + ed[3]) } else { (ed[1] + ed[3], ed[0] + ed[2]) };
            let stretch = align_of(&s, &ks) == K::Stretch;
            // Width used while measuring a column item's height.
            let iw = |l: &mut Self| -> Option<f32> {
                if !col {
                    return None;
                }
                if let Some(w) = l.spec(k, P::Width, Some(cw), cedge) {
                    return Some(l.clamp_w(k, w, cw, cedge));
                }
                if ks.l(P::Width).auto()
                    && stretch
                    && wrap == K::Nowrap
                    && l.b[k as usize].kind != Kind::Replaced
                    && !ks.l(P::MarginLeft).auto()
                    && !ks.l(P::MarginRight).auto()
                {
                    let w = (cw - m[1] - m[3]).max(0.0);
                    return Some(l.clamp_w(k, w, cw, cedge));
                }
                None
            };
            let bs = ks.l(P::FlexBasis);
            let spec = match bs {
                Len::K(K::Auto) => {
                    if col {
                        self.spec(k, P::Height, ch, edge)
                    } else {
                        self.spec(k, P::Width, Some(cw), edge)
                    }
                }
                Len::K(_) => None,
                _ => bs.px_opt(avail).map(|v| if ks.k(P::BoxSizing) == K::BorderBox { v.max(edge) } else { v + edge }),
            };
            let content = |l: &mut Self| -> f32 {
                if col {
                    let w = iw(l);
                    l.layout(k, Cs { aw: cw, ah: ch, w, h: None, shrink: true }, None);
                    l.b[k as usize].h
                } else {
                    if let (Some(r), Some(h)) = (
                        l.ratio(k),
                        l.spec(k, P::Height, ch, cedge).or(if stretch && l.b[k as usize].kind != Kind::Replaced {
                            ch
                        } else {
                            None
                        }),
                    ) {
                        return (h - cedge) * r + edge;
                    }
                    if ks.l(P::Width) == Len::K(K::MinContent) {
                        l.mm(k).0
                    } else {
                        l.mm(k).1
                    }
                }
            };
            let base = spec.unwrap_or_else(|| content(self));
            let (pmin, pmax, psz) =
                if col { (P::MinHeight, P::MaxHeight, P::Height) } else { (P::MinWidth, P::MaxWidth, P::Width) };
            let hi = self.spec(k, pmax, avail, edge).unwrap_or(f32::INFINITY);
            let lo = match ks.l(pmin) {
                Len::K(K::Auto) => {
                    if ks.clips() {
                        edge
                    } else {
                        let c = if col {
                            if self.b[k as usize].kind == Kind::Replaced || spec.is_some() {
                                let w = iw(self);
                                let l = self.b[k as usize].last;
                                let _ = l;
                                if self.b[k as usize].kind == Kind::Replaced {
                                    base
                                } else {
                                    let keep = ks.l(P::Height).auto();
                                    if keep {
                                        self.layout(k, Cs { aw: cw, ah: None, w, h: None, shrink: true }, None);
                                        self.b[k as usize].h
                                    } else {
                                        base
                                    }
                                }
                            } else {
                                base
                            }
                        } else {
                            self.mm(k).0
                        };
                        let sp = self.spec(k, psz, avail, edge);
                        c.min(sp.unwrap_or(f32::INFINITY)).min(hi).max(edge)
                    }
                }
                Len::K(K::MinContent) if !col => self.mm(k).0,
                Len::K(_) => {
                    if col {
                        base
                    } else {
                        self.mm(k).1
                    }
                }
                _ => self.spec(k, pmin, avail, edge).unwrap_or(edge),
            };
            v.push(F { b: k, base, hyp: base.min(hi).max(lo), lo, hi, main: 0.0, cross: 0.0, m, frozen: false, edge });
        }
        let mm = |f: &F| if col { f.m[0] + f.m[2] } else { f.m[1] + f.m[3] };
        let cm = |f: &F| if col { f.m[1] + f.m[3] } else { f.m[0] + f.m[2] };
        // Split into lines.
        let mut lines: Vec<std::ops::Range<usize>> = vec![];
        let mut st = 0;
        let lim = avail.or(if col { self.spec(b, P::MaxHeight, None, 0.0) } else { None }).unwrap_or(f32::INFINITY);
        if wrap == K::Nowrap {
            lines.push(0..v.len());
        } else {
            let mut x = 0.0;
            for i in 0..v.len() {
                let w = v[i].hyp + mm(&v[i]);
                if i > st && x + mg + w > lim + 0.01 {
                    lines.push(st..i);
                    st = i;
                    x = w;
                } else {
                    x += w + if i > st { mg } else { 0.0 };
                }
            }
            lines.push(st..v.len());
        }
        let mut cross_total = 0.0;
        let mut lc: Vec<f32> = vec![];
        let mut main_size = 0.0f32;
        for r in &lines {
            let gaps = mg * (r.len().max(1) - 1) as f32;
            let sum: f32 = v[r.clone()].iter().map(|f| f.hyp + mm(f)).sum::<f32>() + gaps;
            let space = avail.unwrap_or_else(|| if col { sum.max(minh) } else { sum });
            main_size = main_size.max(sum);
            let grow = sum < space;
            for f in &mut v[r.clone()] {
                let ks = &self.b[f.b as usize].style;
                let k = if grow { ks.n(P::FlexGrow) } else { ks.n(P::FlexShrink) };
                f.main = f.hyp;
                f.frozen = k == 0.0 || if grow { f.base > f.hyp } else { f.base < f.hyp };
            }
            loop {
                if v[r.clone()].iter().all(|f| f.frozen) {
                    break;
                }
                let used: f32 =
                    v[r.clone()].iter().map(|f| mm(f) + if f.frozen { f.main } else { f.base }).sum::<f32>() + gaps;
                let mut free = space - used;
                let fac = |l: &Self, f: &F| {
                    let ks = l.s(f.b);
                    if grow {
                        ks.n(P::FlexGrow)
                    } else {
                        ks.n(P::FlexShrink) * (f.base - f.edge).max(0.0)
                    }
                };
                let tot: f32 = v[r.clone()].iter().filter(|f| !f.frozen).map(|f| fac(self, f)).sum();
                let raw: f32 = v[r.clone()]
                    .iter()
                    .filter(|f| !f.frozen)
                    .map(|f| {
                        let ks = self.s(f.b);
                        if grow {
                            ks.n(P::FlexGrow)
                        } else {
                            ks.n(P::FlexShrink)
                        }
                    })
                    .sum();
                if raw < 1.0 {
                    let init = space
                        - v[r.clone()].iter().map(|f| mm(f) + if f.frozen { f.main } else { f.base }).sum::<f32>()
                        - gaps;
                    if (init * raw).abs() < free.abs() {
                        free = init * raw;
                    }
                }
                let mut viol = 0.0;
                let mut t: Vec<(usize, f32, f32)> = vec![];
                for i in r.clone() {
                    if v[i].frozen {
                        continue;
                    }
                    let f = &v[i];
                    let x = if tot > 0.0 { f.base + free * fac(self, f) / tot } else { f.base };
                    let c = x.min(f.hi).max(f.lo);
                    viol += c - x;
                    t.push((i, c, c - x));
                }
                for (i, c, d) in t {
                    v[i].main = c;
                    if viol.abs() < 0.001 || viol > 0.0 && d > 0.0 || viol < 0.0 && d < 0.0 {
                        v[i].frozen = true;
                    }
                }
            }
            // Cross sizes.
            let mut line = 0.0f32;
            let (mut ba, mut bd) = (0.0f32, 0.0f32);
            for i in r.clone() {
                let k = v[i].b;
                let ks = self.s(k).clone();
                let c = if col {
                    let w = if self.spec(k, P::Width, Some(cw), 0.0).is_none()
                        && ks.l(P::Width).auto()
                        && align_of(&s, &ks) == K::Stretch
                        && wrap == K::Nowrap
                        && self.b[k as usize].kind != Kind::Replaced
                        && !ks.l(P::MarginLeft).auto()
                        && !ks.l(P::MarginRight).auto()
                    {
                        let ed = self.edges(k);
                        Some(self.clamp_w(k, (cw - cm(&v[i])).max(0.0), cw, ed[1] + ed[3]))
                    } else {
                        None
                    };
                    Cs { aw: cw, ah: ch, w, h: Some(v[i].main), shrink: true }
                } else {
                    Cs { aw: cw, ah: ch, w: Some(v[i].main), h: None, shrink: true }
                };
                self.layout(k, c, None);
                v[i].cross = if col { self.b[k as usize].w } else { self.b[k as usize].h };
                if !col && align_of(&s, &ks) == K::Baseline {
                    let a = v[i].m[0] + self.baseline(k).unwrap_or(v[i].cross);
                    ba = ba.max(a);
                    bd = bd.max(v[i].cross + cm(&v[i]) - a);
                }
                line = line.max(v[i].cross + cm(&v[i]));
            }
            line = line.max(ba + bd);
            lc.push(line);
            cross_total += line;
        }
        cross_total += cg * (lines.len() - 1) as f32;
        let cavail = if col { Some(cw) } else { ch.or(if minh > 0.0 { Some(minh.max(cross_total)) } else { None }) };
        let main_total = avail.unwrap_or(main_size.max(if col { minh } else { 0.0 }));
        let ac = s.k(P::AlignContent);
        let mut cy = 0.0;
        let mut cgap = cg;
        if let Some(c) = cavail {
            if wrap == K::Nowrap {
                lc[0] = c;
            } else {
                let free = c - cross_total;
                let n = lines.len() as f32;
                match ac {
                    K::Normal | K::Stretch if free > 0.0 => {
                        for l in &mut lc {
                            *l += free / n;
                        }
                    }
                    _ => {
                        let (o, g) = distribute(ac, free, lines.len());
                        cy = o;
                        cgap += g;
                    }
                }
            }
        }
        let total_cross = lc.iter().sum::<f32>() + cgap * (lines.len() - 1) as f32 + cy * 2.0;
        let fullc = cavail.unwrap_or(total_cross);
        for (li, r) in lines.iter().enumerate() {
            let line = lc[li];
            let used: f32 = v[r.clone()].iter().map(|f| f.main + mm(f)).sum::<f32>() + mg * (r.len().max(1) - 1) as f32;
            let mut free = main_total - used;
            let (ma, mb) = if col { (P::MarginTop, P::MarginBottom) } else { self.sides(b) };
            let (ca, cb) = if col { self.sides(b) } else { (P::MarginTop, P::MarginBottom) };
            let autos: usize = v[r.clone()]
                .iter()
                .map(|f| {
                    let s = self.s(f.b);
                    s.l(ma).auto() as usize + s.l(mb).auto() as usize
                })
                .sum();
            let each = if autos > 0 && free > 0.0 {
                let q = free / autos as f32;
                free = 0.0;
                q
            } else {
                0.0
            };
            let jc = match s.k(P::JustifyContent) {
                K::Left if self.flip == b => K::Right,
                K::Right if self.flip == b => K::Left,
                k => k,
            };
            let (mut x, gap) = distribute(jc, free, r.len());
            let ba = if col {
                0.0
            } else {
                v[r.clone()]
                    .iter()
                    .filter(|f| align_of(&s, self.s(f.b)) == K::Baseline)
                    .map(|f| f.m[0] + self.baseline(f.b).unwrap_or(f.cross))
                    .fold(0.0, f32::max)
            };
            for i in r.clone() {
                let k = v[i].b;
                let ks = self.s(k).clone();
                let al = align_of(&s, &ks);
                let (am, an) = (ks.l(ca).auto(), ks.l(cb).auto());
                let csz = if col { ks.l(P::Width) } else { ks.l(P::Height) };
                if al == K::Stretch && csz.auto() && !am && !an && self.b[k as usize].kind != Kind::Replaced
                    || self.b[k as usize].kind == Kind::Replaced
                        && al == K::Stretch
                        && csz.auto()
                        && !am
                        && !an
                        && self.ratio(k).is_none()
                {
                    let want = (line - cm(&v[i])).max(0.0);
                    let ed = self.edges(k);
                    let c = if col {
                        let w = self.clamp_w(k, want, cw, ed[1] + ed[3]);
                        Cs { aw: cw, ah: ch, w: Some(w), h: Some(v[i].main), shrink: true }
                    } else {
                        let h = self.clamp_h(k, want, ch, ed[0] + ed[2]);
                        Cs { aw: cw, ah: ch, w: Some(v[i].main), h: Some(h), shrink: true }
                    };
                    if (if col { c.w } else { c.h }) != Some(v[i].cross) || !col {
                        self.layout(k, c, None);
                    }
                    v[i].cross = if col { self.b[k as usize].w } else { self.b[k as usize].h };
                }
                let f = &v[i];
                let (m0, m1, c0) = if col { (f.m[0], f.m[2], f.m[3]) } else { (f.m[3], f.m[1], f.m[0]) };
                let fc = line - f.cross - cm(f);
                let co = c0
                    + if am && an {
                        (fc / 2.0).max(0.0)
                    } else if am {
                        fc.max(0.0)
                    } else if an {
                        0.0
                    } else {
                        match al {
                            K::Center => fc / 2.0,
                            K::End | K::FlexEnd | K::SelfEnd => fc,
                            K::Baseline if !col => ba - f.m[0] - self.baseline(k).unwrap_or(f.cross),
                            _ => 0.0,
                        }
                    };
                x += m0 + if ks.l(ma).auto() { each } else { 0.0 };
                let mp = if rev { main_total - x - f.main } else { x };
                let cp = if wrap == K::WrapReverse { fullc - cy - line + co } else { cy + co };
                let (px, py) = if col { (cp, mp) } else { (mp, cp) };
                x += f.main + m1 + mg + gap + if ks.l(mb).auto() { each } else { 0.0 };
                self.put(k, e[3] + px, e[0] + py, cw, ch);
                if self.b[b as usize].base.is_none() {
                    if let Some(v) = self.baseline(k) {
                        self.b[b as usize].base = Some(e[0] + py + v);
                    }
                }
            }
            cy += line + cgap;
        }
        if col {
            main_total
        } else {
            fullc.max(0.0)
        }
    }
    // ------------------------------------------------------------ grid
    fn grid_place(&self, b: Bid, cw: f32, ch: Option<f32>) -> Gp {
        let s = self.s(b).clone();
        let areas: Vec<Vec<String>> = s
            .some(P::GridTemplateAreas)
            .map(|t| {
                t.iter()
                    .filter_map(|k| {
                        if let Tk::Str(s) = k {
                            Some(s.split_whitespace().map(String::from).collect())
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A subgrid without gaps of its own takes those of the grid around it.
        let gap = |p: P, t: P, w: f32| {
            let (l, o) = (s.l(p), self.s(self.b[b as usize].parent));
            if matches!(l, Len::K(_)) && is_sub(&s, t) { o.l(p) } else { l }.or0(w)
        };
        let (cg, rg) =
            (gap(P::ColumnGap, P::GridTemplateColumns, cw), gap(P::RowGap, P::GridTemplateRows, ch.unwrap_or(0.0)));
        let (mut cols, mut cn, cfit) = tracks(s.some(P::GridTemplateColumns), Some(cw).filter(|w| *w > 0.0), cg);
        let (mut rows, mut rn, _) = tracks(s.some(P::GridTemplateRows), ch, rg);
        for (p, t, o) in [
            (P::GridTemplateColumns, &mut cols, self.b[b as usize].sub.as_ref().and_then(|x| x.cols.clone())),
            (P::GridTemplateRows, &mut rows, self.b[b as usize].sub.as_ref().and_then(|x| x.rows.clone())),
        ] {
            if is_sub(&s, p) {
                *t = match o {
                    Some(v) => v.into_iter().map(|w| Tr { lo: Sz::Px(w), hi: Sz::Px(w) }).collect(),
                    None if p == P::GridTemplateColumns => {
                        vec![Tr { lo: Sz::Auto, hi: Sz::Auto }; self.b[b as usize].kids.len().max(1)]
                    }
                    None => vec![],
                };
            }
        }
        for (y, r) in areas.iter().enumerate() {
            for (x, a) in r.iter().enumerate() {
                if a.starts_with('.') {
                    continue;
                }
                if x == 0 || r[x - 1] != *a {
                    cn.push((format!("{a}-start"), x));
                }
                if x + 1 == r.len() || r[x + 1] != *a {
                    cn.push((format!("{a}-end"), x + 1));
                }
                if y == 0 || areas[y - 1].get(x) != Some(a) {
                    rn.push((format!("{a}-start"), y));
                }
                if y + 1 == areas.len() || areas[y + 1].get(x) != Some(a) {
                    rn.push((format!("{a}-end"), y + 1));
                }
            }
        }
        let auto = |p: P| -> Vec<Tr> {
            s.m(p)
                .map(|t| tracks(Some(t), None, 0.0).0)
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| vec![Tr { lo: Sz::Auto, hi: Sz::Auto }])
        };
        let (ac, ar) = (auto(P::GridAutoColumns), auto(P::GridAutoRows));
        let ew = areas.iter().map(|r| r.len()).max().unwrap_or(0);
        while cols.len() < ew {
            cols.push(ac[(cols.len()) % ac.len()]);
        }
        while rows.len() < areas.len() {
            rows.push(ar[(rows.len()) % ar.len()]);
        }
        let (nc, nr) = (cols.len().max(1), rows.len());
        let flow = s.k(P::GridAutoFlow);
        let bycol = matches!(flow, K::Column | K::ColumnDense);
        let dense = matches!(flow, K::RowDense | K::ColumnDense);
        // Resolves start/end into (start, span); start may be automatic.
        let line = |a: Option<&Toks>, z: Option<&Toks>, names: &[(String, usize)], n: usize| -> (Option<i32>, i32) {
            #[derive(Clone, Copy)]
            enum E {
                A,
                L(i32),
                S(i32),
            }
            let p = |t: Option<&Toks>, end: bool| -> E {
                let Some(t) = t else { return E::A };
                let num = t.iter().find_map(|k| if let Tk::Num(n) = k { Some(*n as i32) } else { None });
                if t.iter().any(|k| k.id() == "span") {
                    return E::S(num.unwrap_or(1).max(1));
                }
                let id = t.iter().map(|k| k.id()).find(|i| !i.is_empty() && *i != "auto");
                if let Some(i) = id {
                    let want = format!("{i}{}", if end { "-end" } else { "-start" });
                    let all: Vec<usize> = names.iter().filter(|x| x.0 == i).map(|x| x.1).collect();
                    if let Some(x) = names.iter().find(|x| x.0 == want) {
                        return E::L(x.1 as i32);
                    }
                    let k = num.unwrap_or(1);
                    return match if k < 0 {
                        all.len().checked_sub(-k as usize).and_then(|i| all.get(i))
                    } else {
                        all.get(k as usize - 1)
                    } {
                        Some(x) => E::L(*x as i32),
                        None => E::L(n as i32),
                    };
                }
                match num {
                    Some(n0) if n0 > 0 => E::L(n0 - 1),
                    Some(n0) if n0 < 0 => E::L(n as i32 + 1 + n0),
                    _ => E::A,
                }
            };
            match (p(a, false), p(z, true)) {
                (E::L(a), E::L(z)) => {
                    if a == z {
                        (Some(a), 1)
                    } else {
                        (Some(a.min(z)), (a - z).abs())
                    }
                }
                (E::L(a), E::S(n)) => (Some(a), n),
                (E::L(a), E::A) => (Some(a), 1),
                (E::S(n), E::L(z)) => (Some(z - n), n),
                (E::A, E::L(z)) => (Some(z - 1), 1),
                (E::S(n), _) | (E::A, E::S(n)) => (None, n),
                _ => (None, 1),
            }
        };
        let mut kids: Vec<Bid> =
            self.b[b as usize].kids.iter().copied().filter(|k| !self.s(*k).out_of_flow()).collect();
        kids.sort_by_key(|k| self.s(*k).n(P::Order) as i32);
        let mut it: Vec<(Bid, Option<i32>, i32, Option<i32>, i32)> = kids
            .iter()
            .map(|k| {
                let s = self.s(*k);
                let c = line(s.m(P::GridColumnStart), s.m(P::GridColumnEnd), &cn, nc);
                let r = line(s.m(P::GridRowStart), s.m(P::GridRowEnd), &rn, nr);
                (*k, c.0, c.1, r.0, r.1)
            })
            .collect();
        // Negative implicit lines shift everything.
        let (sx, sy) = (
            it.iter().filter_map(|i| i.1).min().unwrap_or(0).min(0),
            it.iter().filter_map(|i| i.3).min().unwrap_or(0).min(0),
        );
        for i in &mut it {
            if let Some(v) = &mut i.1 {
                *v -= sx;
            }
            if let Some(v) = &mut i.3 {
                *v -= sy;
            }
        }
        for _ in 0..-sx {
            cols.insert(0, ac[0]);
        }
        for _ in 0..-sy {
            rows.insert(0, ar[0]);
        }
        let mut used: std::collections::HashSet<(i32, i32)> = Default::default();
        let mut o: Vec<Gi> = vec![];
        let mark = |u: &mut std::collections::HashSet<(i32, i32)>, c: i32, r: i32, cs: i32, rs: i32| {
            for y in r..r + rs {
                for x in c..c + cs {
                    u.insert((x, y));
                }
            }
        };
        let free = |u: &std::collections::HashSet<(i32, i32)>, c: i32, r: i32, cs: i32, rs: i32| {
            (r..r + rs).all(|y| (c..c + cs).all(|x| !u.contains(&(x, y))))
        };
        for i in &it {
            if let (Some(c), Some(r)) = (i.1, i.3) {
                mark(&mut used, c, r, i.2, i.4);
                o.push(Gi { b: i.0, c, r, cs: i.2, rs: i.4 });
            }
        }
        // Items fixed on the flow's cross axis come next.
        for i in &it {
            match (i.1, i.3, bycol) {
                (None, Some(r), false) => {
                    let mut c = 0;
                    while !free(&used, c, r, i.2, i.4) {
                        c += 1;
                    }
                    mark(&mut used, c, r, i.2, i.4);
                    o.push(Gi { b: i.0, c, r, cs: i.2, rs: i.4 });
                }
                (Some(c), None, true) => {
                    let mut r = 0;
                    while !free(&used, c, r, i.2, i.4) {
                        r += 1;
                    }
                    mark(&mut used, c, r, i.2, i.4);
                    o.push(Gi { b: i.0, c, r, cs: i.2, rs: i.4 });
                }
                _ => {}
            }
        }
        let lim = if bycol {
            (rows.len().max(1) as i32).max(it.iter().map(|i| i.3.unwrap_or(0) + i.4).max().unwrap_or(1))
        } else {
            (cols.len().max(1) as i32).max(it.iter().map(|i| i.1.unwrap_or(0) + i.2).max().unwrap_or(1))
        };
        let (mut cx, mut cy) = (0, 0);
        for i in &it {
            // (main, cross) runs along the flow line and across lines.
            let (fixed, ms, cs) = if bycol { (i.3, i.4, i.2) } else { (i.1, i.2, i.4) };
            if i.1.is_some() && i.3.is_some() || (if bycol { i.1 } else { i.3 }).is_some() {
                continue;
            }
            if dense {
                cx = 0;
                cy = 0;
            }
            if let Some(f) = fixed {
                if f < cx {
                    cy += 1;
                }
                cx = f;
            }
            loop {
                if cx + ms > lim.max(ms) {
                    cx = 0;
                    cy += 1;
                    continue;
                }
                let (c, r, w, h) = if bycol { (cy, cx, cs, ms) } else { (cx, cy, ms, cs) };
                if free(&used, c, r, w, h) {
                    mark(&mut used, c, r, w, h);
                    o.push(Gi { b: i.0, c, r, cs: w, rs: h });
                    break;
                }
                if fixed.is_some() {
                    cy += 1;
                } else {
                    cx += 1;
                }
            }
            if fixed.is_none() {
                cx += ms;
            }
        }
        let (mc, mr) = (
            o.iter().map(|g| g.c + g.cs).max().unwrap_or(0) as usize,
            o.iter().map(|g| g.r + g.rs).max().unwrap_or(0) as usize,
        );
        let (ec, er) = (cols.len(), rows.len());
        while cols.len() < mc {
            cols.push(ac[(cols.len() - ec) % ac.len()]);
        }
        while rows.len() < mr {
            rows.push(ar[(rows.len() - er) % ar.len()]);
        }
        // auto-fit drops empty repeated tracks.
        if cfit {
            while cols.len() > mc.max(1) {
                cols.pop();
            }
        }
        Gp { cols, rows, items: o, cg, rg }
    }
    fn grid_mm(&mut self, b: Bid) -> (f32, f32) {
        let g = self.grid_place(b, 0.0, None);
        let gaps = g.cg * (g.cols.len().max(1) - 1) as f32;
        let mut c: Vec<(Bid, usize, usize, f32, f32)> = vec![];
        for i in &g.items {
            let m = self.mm(i.b);
            let mg = self.margins(i.b, 0.0);
            let q = mg[1] + mg[3];
            c.push((i.b, i.c as usize, i.cs as usize, m.0 + q, m.1 + q));
        }
        let f = |av: f32| -> f32 { size_tracks(&g.cols, &c, Some(av), g.cg, false).iter().sum::<f32>() + gaps };
        let lo = f(0.0);
        // fr tracks want their items' max-content size.
        let c2: Vec<Tr> =
            g.cols.iter().map(|t| if let Sz::Fr(_) = t.hi { Tr { lo: Sz::Auto, hi: Sz::Max } } else { *t }).collect();
        let hi = size_tracks(&c2, &c, None, g.cg, false).iter().sum::<f32>() + gaps;
        (lo.min(hi), hi)
    }
    /// Hands outer track sizes to an item that is a subgrid.
    fn lend(&mut self, k: Bid, aw: f32, c: Option<&[f32]>, r: Option<&[f32]>) {
        if self.b[k as usize].kind != Kind::Grid {
            return;
        }
        self.set_pad(k, aw);
        let (e, m) = (self.edges(k), self.margins(k, aw));
        let s = self.s(k).clone();
        for (t, p, a, z) in [(c, P::GridTemplateColumns, 3, 1), (r, P::GridTemplateRows, 0, 2)] {
            let Some(t) = t.filter(|t| !t.is_empty() && is_sub(&s, p)) else { continue };
            let mut v = t.to_vec();
            let l = v.len() - 1;
            v[0] = (v[0] - e[a] - m[a]).max(0.0);
            v[l] = (v[l] - e[z] - m[z]).max(0.0);
            let x = &mut self.b[k as usize];
            x.last = None;
            let q = x.sub.get_or_insert_with(Default::default);
            if a == 3 {
                q.cols = Some(v);
                q.rows = None;
            } else {
                q.rows = Some(v);
            }
        }
    }
    fn grid(&mut self, b: Bid, cw: f32, ch: Option<f32>, e: [f32; 4]) -> f32 {
        let s = self.s(b).clone();
        self.b[b as usize].ifc = None;
        let g = self.grid_place(b, cw, ch);
        let mut c: Vec<(Bid, usize, usize, f32, f32)> = vec![];
        for i in &g.items {
            let m = self.mm(i.b);
            let mg = self.margins(i.b, cw);
            let q = mg[1] + mg[3];
            let ks = self.s(i.b);
            let lo = if ks.clips() && ks.l(P::MinWidth).auto() { q } else { m.0 + q };
            c.push((i.b, i.c as usize, i.cs as usize, lo, m.1 + q));
        }
        let jc = s.k(P::JustifyContent);
        let ws = size_tracks(&g.cols, &c, Some(cw), g.cg, matches!(jc, K::Normal | K::Stretch));
        let n = ws.len();
        let span = |v: &[f32], a: usize, k: usize, gap: f32| {
            v[a..(a + k).min(v.len())].iter().sum::<f32>() + gap * (k.max(1) - 1) as f32
        };
        // Measure rows with final column widths.
        let mut r: Vec<(Bid, usize, usize, f32, f32)> = vec![];
        for i in &g.items {
            let k = i.b;
            let aw = span(&ws, i.c as usize, i.cs as usize, g.cg);
            self.lend(k, aw, Some(&ws[(i.c as usize).min(n)..((i.c + i.cs) as usize).min(n)]), None);
            let w = self.grid_w(k, &s, aw);
            self.layout(k, Cs { aw, ah: None, w, h: None, shrink: true }, None);
            let mg = self.margins(k, aw);
            let h = self.b[k as usize].h + mg[0] + mg[2];
            // The rows of a subgrid count one by one.
            if is_sub(self.s(k), P::GridTemplateRows) {
                let e = self.edges(k);
                let w = self.b[k as usize].sub.as_ref().map_or(vec![], |x| x.want.clone());
                let l = w.len();
                for (j, v) in w.into_iter().enumerate().take(i.rs as usize) {
                    let v = v + if j == 0 { e[0] + mg[0] } else { 0.0 } + if j + 1 == l { e[2] + mg[2] } else { 0.0 };
                    r.push((k, i.r as usize + j, 1, v, v));
                }
                continue;
            }
            r.push((k, i.r as usize, i.rs as usize, h, h));
        }
        let ac = s.k(P::AlignContent);
        let hs = size_tracks(&g.rows, &r, ch, g.rg, matches!(ac, K::Normal | K::Stretch));
        if is_sub(&s, P::GridTemplateRows) {
            self.b[b as usize].sub.get_or_insert_with(Default::default).want = hs.clone();
        }
        let tw = ws.iter().sum::<f32>() + g.cg * (n.max(1) - 1) as f32;
        let th = hs.iter().sum::<f32>() + g.rg * (hs.len().max(1) - 1) as f32;
        let (x0, xg) = distribute(jc, cw - tw, n);
        let (y0, yg) = distribute(ac, ch.unwrap_or(th) - th, hs.len());
        let pos = |v: &[f32], a: usize, gap: f32| v[..a.min(v.len())].iter().sum::<f32>() + gap * a as f32;
        for i in &g.items {
            let k = i.b;
            let ks = self.s(k).clone();
            let (aw, ah) =
                (span(&ws, i.c as usize, i.cs as usize, g.cg + xg), span(&hs, i.r as usize, i.rs as usize, g.rg + yg));
            let mg = self.margins(k, aw);
            self.lend(k, aw, None, Some(&hs[(i.r as usize).min(hs.len())..((i.r + i.rs) as usize).min(hs.len())]));
            let w = self.grid_w(k, &s, aw);
            let al = match ks.k(P::AlignSelf) {
                K::Auto => s.k(P::AlignItems),
                k => k,
            };
            self.set_pad(k, aw);
            let ed = self.edges(k);
            let (at, ab) = (ks.l(P::MarginTop).auto(), ks.l(P::MarginBottom).auto());
            let h = if matches!(al, K::Normal | K::Stretch)
                && ks.l(P::Height).auto()
                && !at
                && !ab
                && self.ratio(k).is_none()
            {
                Some(self.clamp_h(k, (ah - mg[0] - mg[2]).max(0.0), Some(ah), ed[0] + ed[2]))
            } else {
                None
            };
            self.layout(k, Cs { aw, ah: Some(ah), w, h, shrink: true }, None);
            let (bw, bh) = (self.b[k as usize].w, self.b[k as usize].h);
            let js = match ks.k(P::JustifySelf) {
                K::Auto => s.k(P::JustifyItems),
                k => k,
            };
            let (fx, fy) = (aw - bw - mg[1] - mg[3], ah - bh - mg[0] - mg[2]);
            let (ml, mr) = self.sides(b);
            let (ml, mr) = (ks.l(ml).auto(), ks.l(mr).auto());
            let dx = if ml && mr {
                fx / 2.0
            } else if ml {
                fx
            } else {
                off(js, fx)
            };
            let dy = if at && ab {
                fy / 2.0
            } else if at {
                fy
            } else {
                off(al, fy)
            };
            let py = y0 + pos(&hs, i.r as usize, g.rg + yg) + dy + mg[0];
            self.put(k, e[3] + x0 + pos(&ws, i.c as usize, g.cg + xg) + dx + mg[3], e[0] + py, aw, Some(ah));
            if self.b[b as usize].base.is_none() {
                if let Some(v) = self.baseline(k) {
                    self.b[b as usize].base = Some(e[0] + py + v);
                }
            }
        }
        for k in self.b[b as usize].kids.clone() {
            if self.s(k).out_of_flow() {
                self.put(k, e[3], e[0], cw, ch);
            }
        }
        th
    }
    fn grid_w(&mut self, k: Bid, s: &Style, aw: f32) -> Option<f32> {
        let ks = self.s(k).clone();
        let js = match ks.k(P::JustifySelf) {
            K::Auto => s.k(P::JustifyItems),
            k => k,
        };
        if matches!(js, K::Normal | K::Stretch | K::Legacy)
            && ks.l(P::Width).auto()
            && !ks.l(P::MarginLeft).auto()
            && !ks.l(P::MarginRight).auto()
            && self.b[k as usize].kind != Kind::Replaced
            && !(self.ratio(k).is_some() && !ks.l(P::Height).auto())
        {
            self.set_pad(k, aw);
            let (e, m) = (self.edges(k), self.margins(k, aw));
            Some(self.clamp_w(k, (aw - m[1] - m[3]).max(0.0), aw, e[1] + e[3]))
        } else {
            None
        }
    }
    // ------------------------------------------------------------ tables
    /// Settles which border wins on each edge of a collapsed table.
    fn share_borders(&mut self, b: Bid) {
        let side = |l: &Self, k: Bid, i: usize| {
            let s = l.s(k);
            Side {
                w: s.border(i),
                k: s.k([P::BorderTopStyle, P::BorderRightStyle, P::BorderBottomStyle, P::BorderLeftStyle][i]),
                c: s.c([P::BorderTopColor, P::BorderRightColor, P::BorderBottomColor, P::BorderLeftColor][i]),
                draw: false,
            }
        };
        let rank = |k: K| match k {
            K::Double => 8,
            K::Solid => 7,
            K::Dashed => 6,
            K::Dotted => 5,
            K::Ridge => 4,
            K::Outset => 3,
            K::Groove => 2,
            K::Inset => 1,
            _ => 0,
        };
        let win = |a: Side, b: Side| {
            if a.k == K::Hidden {
                a
            } else if b.k == K::Hidden {
                b
            } else if b.w > a.w || b.w == a.w && rank(b.k) > rank(a.k) {
                b
            } else {
                a
            }
        };
        let g = self.table_grid(b);
        let (n, m) = (g.n, g.rows.len());
        if n == 0 || m == 0 {
            return;
        }
        let mut at = vec![0 as Bid; n * m];
        for (k, x, y, cs, rs) in &g.cells {
            for j in *y..y + rs {
                for i in *x..(x + cs).min(n) {
                    at[j * n + i] = *k;
                }
            }
        }
        let group = |l: &Self, y: usize| {
            let p = l.b[g.rows[y] as usize].parent;
            if l.b[p as usize].kind == Kind::Group {
                Some(p)
            } else {
                None
            }
        };
        let edge = |l: &Self, y: usize, i: usize| {
            let mut s = side(l, g.rows[y], i);
            if let Some(p) = group(l, y) {
                let o = if i == 0 { y.checked_sub(1) } else { Some(y + 1).filter(|z| *z < m) };
                if i % 2 == 1 || o.is_none_or(|o| group(l, o) != Some(p)) {
                    s = win(s, side(l, p, i));
                }
            }
            s
        };
        let mut out = [0.0f32; 4];
        for (k, x, y, cs, rs) in &g.cells {
            let mut e = [0, 1, 2, 3].map(|i| side(self, *k, i));
            let (x1, y1) = ((x + cs).min(n), y + rs);
            let span = |v: Vec<Bid>, i: usize, mut s: Side, first: bool, l: &Self| {
                for o in v {
                    if o != 0 {
                        let q = side(l, o, i);
                        s = if first { win(s, q) } else { win(q, s) };
                    }
                }
                s
            };
            e[0] = win(e[0], edge(self, *y, 0));
            if *y > 0 {
                e[0] = span(at[(y - 1) * n + x..(y - 1) * n + x1].to_vec(), 2, e[0], false, self);
                e[0] = win(e[0], edge(self, y - 1, 2));
            } else {
                e[0] = win(e[0], side(self, b, 0));
                e[0].draw = true;
            }
            e[2] = win(e[2], edge(self, y1 - 1, 2));
            if y1 < m {
                e[2] = span(at[y1 * n + x..y1 * n + x1].to_vec(), 0, e[2], true, self);
                e[2] = win(e[2], edge(self, y1, 0));
            } else {
                e[2] = win(e[2], side(self, b, 2));
            }
            e[2].draw = true;
            if *x > 0 {
                e[3] = span((*y..y1).map(|j| at[j * n + x - 1]).collect(), 1, e[3], false, self);
            } else {
                e[3] = win(win(e[3], edge(self, *y, 3)), side(self, b, 3));
                e[3].draw = true;
            }
            if x1 < n {
                e[1] = span((*y..y1).map(|j| at[j * n + x1]).collect(), 3, e[1], true, self);
            } else {
                e[1] = win(win(e[1], edge(self, *y, 1)), side(self, b, 1));
            }
            e[1].draw = true;
            for (s, d) in e.iter_mut().zip([0, 1, 2, 3]) {
                if s.k == K::Hidden {
                    s.w = 0.0;
                }
                let last = match d {
                    0 => *y == 0,
                    1 => x1 == n,
                    2 => y1 == m,
                    _ => *x == 0,
                };
                if last {
                    out[d] = out[d].max(s.w);
                }
            }
            self.b[*k as usize].col = Some(Box::new(e));
        }
        self.b[b as usize].col = Some(Box::new(out.map(|w| Side { w, k: K::None, c: Color::NONE, draw: false })));
    }
    fn table_grid(&self, b: Bid) -> Tg {
        let mut g = Tg::default();
        let mut groups: Vec<(u8, Bid)> = vec![];
        for k in &self.b[b as usize].kids {
            match self.b[*k as usize].kind {
                Kind::Caption => g.caps.push(*k),
                Kind::Col => g.cols.push(*k),
                Kind::Row | Kind::Group => groups.push((
                    match self.s(*k).display() {
                        K::TableHeaderGroup => 0,
                        K::TableFooterGroup => 2,
                        _ => 1,
                    },
                    *k,
                )),
                _ => {}
            }
        }
        groups.sort_by_key(|x| x.0);
        for (_, k) in groups {
            if self.b[k as usize].kind == Kind::Row {
                g.rows.push(k);
            } else {
                g.rows.extend(self.b[k as usize].kids.iter().filter(|r| self.b[**r as usize].kind == Kind::Row));
            }
        }
        let mut busy: Vec<usize> = vec![];
        for (y, r) in g.rows.iter().enumerate() {
            let mut x = 0;
            for c in &self.b[*r as usize].kids {
                if self.b[*c as usize].kind != Kind::Cell {
                    continue;
                }
                let n = self.b[*c as usize].node;
                let at = |a: &str| {
                    if self.b[*c as usize].anon {
                        1
                    } else {
                        self.d.attr(n, a).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 1000)
                    }
                };
                let (cs, rs) = (at("colspan"), at("rowspan"));
                while busy.get(x).is_some_and(|v| *v > y) {
                    x += 1;
                }
                if busy.len() < x + cs {
                    busy.resize(x + cs, 0);
                }
                for b in &mut busy[x..x + cs] {
                    *b = y + rs;
                }
                g.cells.push((*c, x, y, cs, rs.min(g.rows.len() - y)));
                x += cs;
            }
        }
        g.n = busy.len();
        let s = self.s(b);
        g.collapse = s.k(P::BorderCollapse) == K::Collapse;
        if !g.collapse {
            g.sx = s.l(P::SpacingH).or0(0.0);
            g.sy = s.l(P::SpacingV).or0(0.0);
        }
        g
    }
    /// Column (min, max, percentage, fixed).
    fn table_cols(&mut self, g: &Tg) -> Vec<(f32, f32, f32, bool)> {
        let mut c = vec![(0.0f32, 0.0f32, 0.0f32, false); g.n];
        let mut i = 0;
        for k in &g.cols {
            let kids = self.b[*k as usize].kids.clone();
            let list = if kids.is_empty() { vec![*k] } else { kids };
            for q in list {
                let sp = self.d.attr(self.b[q as usize].node, "span").and_then(|v| v.parse().ok()).unwrap_or(1usize);
                for _ in 0..sp {
                    if i < c.len() {
                        match self.s(q).l(P::Width) {
                            Len::Px(w) => {
                                c[i].1 = w;
                                c[i].0 = 0.0;
                                c[i].3 = true;
                            }
                            Len::Pct(p) => c[i].2 = p,
                            _ => {}
                        }
                    }
                    i += 1;
                }
            }
        }
        let mut spans = vec![];
        for (k, x, _, cs, _) in &g.cells {
            let m = self.mm(*k);
            let s = self.s(*k).clone();
            let e = self.edges(*k);
            let spec = self.spec(*k, P::Width, Some(0.0), e[1] + e[3]).filter(|_| !s.l(P::Width).has_pct());
            let m = if let Some(w) = spec { (m.0, w.max(m.0)) } else { m };
            if *cs == 1 {
                let q = &mut c[*x];
                q.0 = q.0.max(m.0);
                q.1 = if spec.is_some() && !q.3 {
                    q.3 = true;
                    m.1.max(q.0)
                } else if q.3 && spec.is_none() {
                    q.1.max(m.0)
                } else {
                    q.1.max(m.1)
                };
                if let Len::Pct(p) = s.l(P::Width) {
                    q.2 = q.2.max(p);
                }
            } else {
                spans.push((*x, *cs, m, if let Len::Pct(p) = s.l(P::Width) { p } else { 0.0 }));
            }
        }
        for (x, cs, m, _) in spans {
            let r = &mut c[x..x + cs];
            let gap = g.sx * (cs - 1) as f32;
            let (a, z): (f32, f32) = (r.iter().map(|q| q.0).sum(), r.iter().map(|q| q.1).sum());
            let (da, dz) = (m.0 - gap - a, m.1 - gap - z);
            let n = cs as f32;
            if da > 0.0 {
                for q in r.iter_mut() {
                    q.0 += if z > 0.0 { da * q.1 / z } else { da / n };
                }
            }
            if dz > 0.0 {
                for q in r.iter_mut() {
                    q.1 += if z > 0.0 { dz * q.1 / z } else { dz / n };
                }
            }
            for q in r.iter_mut() {
                q.1 = q.1.max(q.0);
            }
        }
        for q in &mut c {
            q.1 = q.1.max(q.0);
        }
        c
    }
    fn table_mm(&mut self, b: Bid) -> (f32, f32) {
        let g = self.table_grid(b);
        let c = self.table_cols(&g);
        let gap = if g.collapse { g.sx * (g.n.max(1) - 1) as f32 } else { g.sx * (g.n + 1) as f32 };
        let lo = c.iter().map(|q| q.0).sum::<f32>() + gap;
        let mut hi = c.iter().map(|q| q.1).sum::<f32>() + gap;
        for q in &c {
            if q.2 > 0.0 {
                hi = hi.max(q.1 * 100.0 / q.2);
            }
        }
        let mut cap = 0.0f32;
        for k in &g.caps {
            cap = cap.max(self.mm(*k).0);
        }
        (lo.max(cap), hi.max(cap))
    }
    fn table(&mut self, b: Bid, cw: f32, ch: Option<f32>, e: [f32; 4]) -> f32 {
        let g = self.table_grid(b);
        self.b[b as usize].ifc = None;
        let c = self.table_cols(&g);
        let n = g.n;
        let edge = if g.collapse { 0.0 } else { 1.0 };
        let gap = if g.collapse { g.sx * (n.max(1) - 1) as f32 } else { g.sx * (n + 1) as f32 };
        let avail = (cw - gap).max(0.0);
        let fixed = self.s(b).k(P::TableLayout) == K::Fixed && !self.s(b).l(P::Width).auto();
        let mut w: Vec<f32> = vec![0.0; n];
        if fixed {
            let mut set = vec![None; n];
            let mut i = 0;
            for k in &g.cols {
                let kids = self.b[*k as usize].kids.clone();
                for q in if kids.is_empty() { vec![*k] } else { kids } {
                    if i < n {
                        set[i] = self.s(q).l(P::Width).px(cw);
                    }
                    i += 1;
                }
            }
            for (k, x, y, cs, _) in &g.cells {
                if *y == 0 && set[*x].is_none() {
                    self.set_pad(*k, cw);
                    let ed = self.edges(*k);
                    if let Some(v) = self.spec(*k, P::Width, Some(avail), ed[1] + ed[3]) {
                        for q in &mut set[*x..*x + *cs] {
                            *q = Some(v / *cs as f32);
                        }
                    }
                }
            }
            let used: f32 = set.iter().flatten().sum();
            let free = set.iter().filter(|s| s.is_none()).count();
            for i in 0..n {
                w[i] = set[i].unwrap_or(((avail - used) / free.max(1) as f32).max(0.0));
            }
            if free == 0 && used > 0.0 && used < avail {
                for v in &mut w {
                    *v *= avail / used;
                }
            }
        } else {
            // Percent columns first, then distribute between min and max.
            for i in 0..n {
                w[i] = if c[i].2 > 0.0 { (avail * c[i].2 / 100.0).max(c[i].0) } else { c[i].0 };
            }
            let mut left = avail - w.iter().sum::<f32>();
            if left < 0.0 {
                let sh: f32 = (0..n).map(|i| w[i] - c[i].0).sum();
                if sh > 0.0 {
                    let k = (-left / sh).min(1.0);
                    for i in 0..n {
                        w[i] -= (w[i] - c[i].0) * k;
                    }
                }
            } else {
                let want: f32 = (0..n).filter(|i| c[*i].2 == 0.0).map(|i| c[i].1 - c[i].0).sum();
                let k = if want > 0.0 { (left / want).min(1.0) } else { 0.0 };
                for i in 0..n {
                    if c[i].2 == 0.0 {
                        let d = (c[i].1 - c[i].0) * k;
                        w[i] += d;
                        left -= d;
                    }
                }
                if left > 0.01 && n > 0 {
                    let pick: Vec<usize> = {
                        let a: Vec<usize> = (0..n).filter(|i| c[*i].2 == 0.0 && !c[*i].3).collect();
                        if !a.is_empty() {
                            a
                        } else {
                            let f: Vec<usize> = (0..n).filter(|i| c[*i].2 == 0.0).collect();
                            if f.is_empty() {
                                (0..n).collect()
                            } else {
                                f
                            }
                        }
                    };
                    let tot: f32 = pick.iter().map(|i| c[*i].1).sum();
                    for i in &pick {
                        w[*i] += if tot > 0.0 { left * c[*i].1 / tot } else { left / pick.len() as f32 };
                    }
                }
            }
        }
        let xs: Vec<f32> = {
            let mut x = g.sx * edge;
            (0..=n)
                .map(|i| {
                    let v = x;
                    if i < n {
                        x += w[i] + g.sx;
                    }
                    v
                })
                .collect()
        };
        let span = |x: usize, k: usize| xs[x + k] - g.sx - xs[x];
        let mut y = 0.0;
        let caps = g.caps.clone();
        for k in &caps {
            if self.s(*k).k(P::CaptionSide) == K::Bottom {
                continue;
            }
            self.layout(*k, Cs { aw: cw, ah: None, w: Some(cw), h: None, shrink: false }, None);
            self.put(*k, e[3], e[0] + y, cw, None);
            y += self.b[*k as usize].h;
        }
        let top = y;
        // Row heights.
        let nr = g.rows.len();
        let mut hs = vec![0.0f32; nr];
        let mut ba = vec![0.0f32; nr];
        let vtop = |l: &Self, k: Bid| {
            matches!(
                l.s(k).l(P::VerticalAlign),
                Len::K(K::Baseline | K::Sub | K::Super | K::TextTop | K::TextBottom) | Len::Px(_)
            )
        };
        for (k, x, _, cs, _) in &g.cells {
            self.layout(*k, Cs { aw: span(*x, *cs), ah: None, w: Some(span(*x, *cs)), h: None, shrink: true }, None);
        }
        for (k, _, r, _, rs) in &g.cells {
            if *rs == 1 && vtop(self, *k) {
                ba[*r] = ba[*r].max(self.baseline(*k).unwrap_or(0.0));
            }
        }
        for (r, k) in g.rows.iter().enumerate() {
            hs[r] = self.spec(*k, P::Height, ch, 0.0).unwrap_or(0.0);
        }
        for (k, _, r, _, rs) in &g.cells {
            if *rs == 1 {
                let h = self.b[*k as usize].h;
                let bl = if vtop(self, *k) { ba[*r] - self.baseline(*k).unwrap_or(0.0).min(ba[*r]) } else { 0.0 };
                hs[*r] = hs[*r].max(h + if ba[*r] > 0.0 && self.baseline(*k).is_some() { bl } else { 0.0 });
            }
        }
        for (k, _, r, _, rs) in &g.cells {
            if *rs > 1 {
                let have = hs[*r..*r + *rs].iter().sum::<f32>() + g.sy * (*rs - 1) as f32;
                let d = self.b[*k as usize].h - have;
                if d > 0.0 {
                    hs[*r + *rs - 1] += d;
                }
            }
        }
        let vg = if g.collapse {
            g.sy * (nr.max(1) - 1) as f32
        } else if nr > 0 {
            g.sy * (nr + 1) as f32
        } else {
            0.0
        };
        if let Some(h) = ch {
            let free = h - top - vg - hs.iter().sum::<f32>();
            if free > 0.0 && nr > 0 {
                let tot: f32 = hs.iter().sum();
                for v in &mut hs {
                    *v += if tot > 0.0 { free * *v / tot } else { free / nr as f32 };
                }
            }
        }
        let ys: Vec<f32> = {
            let mut y = top + g.sy * edge;
            (0..=nr)
                .map(|i| {
                    let v = y;
                    if i < nr {
                        y += hs[i] + g.sy;
                    }
                    v
                })
                .collect()
        };
        let tw = if n > 0 { xs[n] - g.sx - xs[0] } else { 0.0 };
        for (r, k) in g.rows.iter().enumerate() {
            let par = self.b[*k as usize].parent;
            let q = &mut self.b[*k as usize];
            q.x = e[3] + xs[0];
            q.y = e[0] + ys[r];
            q.w = tw;
            q.h = hs[r];
            let _ = par;
        }
        for (k, x, r, cs, rs) in &g.cells {
            let h = ys[*r + *rs] - g.sy - ys[*r];
            let row = g.rows[*r];
            let nat = self.b[*k as usize].h;
            let bl = self.baseline(*k);
            self.b[*k as usize].last = None;
            let wd = span(*x, *cs);
            // Percentage heights inside cells resolve now.
            self.layout(*k, Cs { aw: wd, ah: None, w: Some(wd), h: Some(h), shrink: true }, None);
            let dy = match self.s(*k).l(P::VerticalAlign) {
                Len::K(K::Middle) => (h - nat) / 2.0,
                Len::K(K::Bottom) => h - nat,
                Len::K(K::Top) => 0.0,
                _ => {
                    if *rs == 1 {
                        (ba[*r] - bl.unwrap_or(ba[*r])).max(0.0)
                    } else {
                        0.0
                    }
                }
            };
            let nat_spec = self.s(*k).l(P::Height).px(0.0).is_some();
            let dy = if nat_spec && matches!(self.s(*k).l(P::VerticalAlign), Len::K(K::Middle | K::Bottom)) {
                let c = self.content_h(*k);
                let ed = self.edges(*k);
                (h - c - ed[0] - ed[2])
                    * if matches!(self.s(*k).l(P::VerticalAlign), Len::K(K::Middle)) { 0.5 } else { 1.0 }
            } else {
                dy
            };
            if dy.abs() > 0.01 {
                self.shift(*k, dy);
                self.b[*k as usize].last = None;
            }
            let (rx, ry) = (self.b[row as usize].x, self.b[row as usize].y);
            self.put(*k, e[3] + xs[*x] - rx, e[0] + ys[*r] - ry, wd, None);
        }
        if let Some(c) = g.cells.iter().filter(|c| c.2 == 0).find_map(|c| self.baseline(c.0)) {
            self.b[b as usize].base = Some(e[0] + ys[0] + c);
        }
        // Row groups wrap their rows.
        for k in self.b[b as usize].kids.clone() {
            if self.b[k as usize].kind == Kind::Group {
                let rows: Vec<Bid> =
                    self.b[k as usize].kids.iter().copied().filter(|r| self.b[*r as usize].kind == Kind::Row).collect();
                let r = rows.iter().fold(Rect::new(0.0, 0.0, 0.0, 0.0), |a, r| {
                    let q = &self.b[*r as usize];
                    a.join(Rect::new(q.x, q.y, q.w, q.h))
                });
                for q in rows {
                    self.b[q as usize].x -= r.x;
                    self.b[q as usize].y -= r.y;
                }
                let q = &mut self.b[k as usize];
                q.x = r.x;
                q.y = r.y;
                q.w = r.w;
                q.h = r.h;
            }
        }
        y = if nr > 0 { ys[nr] - if g.collapse { g.sy } else { 0.0 } } else { top };
        for k in &caps {
            if self.s(*k).k(P::CaptionSide) != K::Bottom {
                continue;
            }
            self.layout(*k, Cs { aw: cw, ah: None, w: Some(cw), h: None, shrink: false }, None);
            self.put(*k, e[3], e[0] + y, cw, None);
            y += self.b[*k as usize].h;
        }
        y
    }
    fn content_h(&self, b: Bid) -> f32 {
        let x = &self.b[b as usize];
        let e = self.edges(b);
        if let Some(i) = &x.ifc {
            return i.lines.last().map_or(0.0, |l| l.y + l.h - e[0]);
        }
        x.kids
            .iter()
            .filter(|k| !self.s(**k).out_of_flow())
            .map(|k| {
                let q = &self.b[*k as usize];
                q.y + q.h - e[0]
            })
            .fold(0.0, f32::max)
    }
}
fn self_min(s: &Style, ah: Option<f32>, eh: f32, l: &Layout, b: Bid) -> f32 {
    let _ = s;
    l.spec(b, P::MinHeight, ah, eh).map_or(0.0, |v| (v - eh).max(0.0))
}
fn align_of(p: &Style, k: &Style) -> K {
    match k.k(P::AlignSelf) {
        K::Auto => match p.k(P::AlignItems) {
            K::Normal => K::Stretch,
            k => k,
        },
        K::Normal => K::Stretch,
        k => k,
    }
}
fn off(k: K, free: f32) -> f32 {
    match k {
        K::Center => free / 2.0,
        K::End | K::FlexEnd | K::Right | K::SelfEnd => free,
        _ => 0.0,
    }
}
/// Leading offset and extra gap for content distribution.
fn distribute(k: K, free: f32, n: usize) -> (f32, f32) {
    let m = n.max(1) as f32;
    match k {
        K::Center => (free / 2.0, 0.0),
        K::End | K::FlexEnd | K::Right => (free, 0.0),
        K::SpaceBetween if free > 0.0 && n > 1 => (0.0, free / (m - 1.0)),
        K::SpaceAround => {
            if free > 0.0 {
                (free / m / 2.0, free / m)
            } else {
                (free / 2.0, 0.0)
            }
        }
        K::SpaceEvenly => {
            if free > 0.0 {
                (free / (m + 1.0), free / (m + 1.0))
            } else {
                (free / 2.0, 0.0)
            }
        }
        _ => (0.0, 0.0),
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sz {
    Px(f32),
    Fr(f32),
    Auto,
    Min,
    Max,
    Fit(f32),
}
#[derive(Clone, Copy, Debug)]
struct Tr {
    lo: Sz,
    hi: Sz,
}
struct Gi {
    b: Bid,
    c: i32,
    r: i32,
    cs: i32,
    rs: i32,
}
struct Gp {
    cols: Vec<Tr>,
    rows: Vec<Tr>,
    items: Vec<Gi>,
    cg: f32,
    rg: f32,
}
#[derive(Default)]
struct Tg {
    rows: Vec<Bid>,
    caps: Vec<Bid>,
    cols: Vec<Bid>,
    cells: Vec<(Bid, usize, usize, usize, usize)>,
    n: usize,
    sx: f32,
    sy: f32,
    collapse: bool,
}
fn is_sub(s: &Style, p: P) -> bool {
    s.some(p).and_then(|t| t.first()).is_some_and(|k| k.id() == "subgrid")
}
/// Parses a track list into tracks and line names; the flag marks auto-fit.
fn tracks(t: Option<&Toks>, avail: Option<f32>, gap: f32) -> (Vec<Tr>, Vec<(String, usize)>, bool) {
    let cx = Ctx { em: 16.0, rem: 16.0, vw: 0.0, vh: 0.0, lh: 0.0 };
    fn size(k: &Tk, cx: &Ctx, av: Option<f32>) -> Sz {
        match k {
            Tk::Dim(f, Unit::Fr) => Sz::Fr(*f),
            Tk::Id(n) => match n.s() {
                "min-content" => Sz::Min,
                "max-content" => Sz::Max,
                _ => Sz::Auto,
            },
            k => match cx.len(k) {
                Some(l) => l.px_opt(av).map_or(Sz::Auto, Sz::Px),
                None => Sz::Auto,
            },
        }
    }
    fn track(k: &Tk, cx: &Ctx, av: Option<f32>) -> Tr {
        if let Some((n, a)) = k.func() {
            if n == "minmax" {
                let v: Vec<Sz> = commas(a).filter_map(|x| x.first()).map(|k| size(k, cx, av)).collect();
                if v.len() == 2 {
                    return Tr { lo: if let Sz::Fr(_) = v[0] { Sz::Auto } else { v[0] }, hi: v[1] };
                }
            }
            if n == "fit-content" {
                return Tr {
                    lo: Sz::Auto,
                    hi: match a.first().map(|k| size(k, cx, av)) {
                        Some(Sz::Px(p)) => Sz::Fit(p),
                        _ => Sz::Max,
                    },
                };
            }
        }
        let s = size(k, cx, av);
        Tr { lo: if let Sz::Fr(_) = s { Sz::Auto } else { s }, hi: s }
    }
    let (mut o, mut names, mut fit) = (vec![], vec![], false);
    fn go(
        t: &[Tk],
        cx: &Ctx,
        av: Option<f32>,
        gap: f32,
        o: &mut Vec<Tr>,
        names: &mut Vec<(String, usize)>,
        fit: &mut bool,
        fixed: f32,
    ) {
        for k in t {
            match k {
                Tk::Block('[', a) => {
                    for n in a.iter() {
                        names.push((n.id().into(), o.len()));
                    }
                }
                Tk::Func(n, a) if n.s() == "repeat" => {
                    let mut it = a.splitn(2, |k| *k == Tk::Comma);
                    let (Some(c), Some(body)) = (it.next(), it.next()) else { continue };
                    let n = match c.first() {
                        Some(Tk::Num(n)) => *n as usize,
                        Some(k) => {
                            *fit |= k.id() == "auto-fit";
                            let mut tmp = vec![];
                            go(body, cx, av, gap, &mut tmp, &mut vec![], &mut false, 0.0);
                            let w: f32 = tmp
                                .iter()
                                .map(|t| match (t.lo, t.hi) {
                                    (Sz::Px(a), Sz::Px(b)) => a.max(b),
                                    (Sz::Px(a), _) => a,
                                    (_, Sz::Px(b)) => b,
                                    _ => 0.0,
                                })
                                .sum::<f32>()
                                + gap * tmp.len() as f32;
                            if let (Some(a), true) = (av, w > gap) {
                                (((a - fixed + gap) / w + 0.001).floor() as usize).max(1)
                            } else {
                                1
                            }
                        }
                        None => 1,
                    };
                    for _ in 0..n.min(1000) {
                        go(body, cx, av, gap, o, names, fit, 0.0);
                    }
                }
                Tk::Id(n) if matches!(n.s(), "none" | "subgrid") => {}
                k => o.push(track(k, cx, av)),
            }
        }
    }
    if let Some(t) = t {
        let fixed: f32 = t
            .iter()
            .filter_map(|k| {
                if k.func().is_some_and(|f| f.0 == "repeat") {
                    None
                } else if let Tk::Dim(v, Unit::Px) = k {
                    Some(*v + gap)
                } else {
                    None
                }
            })
            .sum();
        go(t, &cx, avail, gap, &mut o, &mut names, &mut fit, fixed);
    }
    (o, names, fit)
}
/// The track sizing algorithm for one axis. Items are (box, start, span,
/// min contribution, max contribution).
fn size_tracks(
    t: &[Tr],
    items: &[(Bid, usize, usize, f32, f32)],
    avail: Option<f32>,
    gap: f32,
    stretch: bool,
) -> Vec<f32> {
    let n = t.len();
    let mut base: Vec<f32> = t.iter().map(|t| if let Sz::Px(p) = t.lo { p } else { 0.0 }).collect();
    let mut lim: Vec<f32> = t
        .iter()
        .zip(&base)
        .map(|(t, b)| match t.hi {
            Sz::Px(p) => p.max(*b),
            _ => f32::INFINITY,
        })
        .collect();
    let mut its: Vec<&(Bid, usize, usize, f32, f32)> = items.iter().collect();
    its.sort_by_key(|i| i.2);
    let mut grown = vec![0.0f32; n];
    for i in its {
        let r = i.1..(i.1 + i.2).min(n);
        if r.is_empty() {
            continue;
        }
        let gaps = gap * (i.2 - 1) as f32;
        let fr = r.clone().any(|k| matches!(t[k].hi, Sz::Fr(_)));
        if i.2 > 1 && fr {
            continue;
        }
        // Minimum contributions go to intrinsic minimums.
        let auto: Vec<usize> = r.clone().filter(|k| !matches!(t[*k].lo, Sz::Px(_))).collect();
        let need = i.3 - gaps - r.clone().map(|k| base[k]).sum::<f32>();
        if need > 0.0 && !auto.is_empty() {
            for k in &auto {
                base[*k] += need / auto.len() as f32;
            }
        }
        for k in &auto {
            if t[*k].lo == Sz::Max {
                let need = i.4 - gaps - r.clone().map(|k| base[k]).sum::<f32>();
                if need > 0.0 {
                    base[*k] += need;
                }
            }
        }
        let auto: Vec<usize> =
            r.clone().filter(|k| matches!(t[*k].hi, Sz::Auto | Sz::Max | Sz::Fit(_) | Sz::Min)).collect();
        if auto.is_empty() {
            continue;
        }
        let need = i.4 - gaps - r.clone().filter(|k| !auto.contains(k)).map(|k| base[k]).sum::<f32>();
        let have: f32 = auto.iter().map(|k| grown[*k].max(base[*k])).sum();
        for k in &auto {
            let w = if have >= need {
                grown[*k].max(base[*k])
            } else {
                grown[*k].max(base[*k]) + (need - have) / auto.len() as f32
            };
            grown[*k] = match t[*k].hi {
                Sz::Min => base[*k],
                Sz::Fit(f) => w.min(f.max(base[*k])),
                _ => w,
            };
        }
    }
    for k in 0..n {
        if !matches!(t[k].hi, Sz::Px(_) | Sz::Fr(_)) {
            lim[k] = grown[k].max(base[k]);
        }
    }
    let gaps = gap * (n.max(1) - 1) as f32;
    let has_fr = t.iter().any(|t| matches!(t.hi, Sz::Fr(_)));
    // Grow towards limits.
    match avail {
        None => {
            for k in 0..n {
                if lim[k].is_finite() {
                    base[k] = base[k].max(lim[k]);
                }
            }
        }
        Some(a) => loop {
            let free = a - gaps - base.iter().sum::<f32>();
            let g: Vec<usize> = (0..n).filter(|k| lim[*k].is_finite() && lim[*k] > base[*k] + 0.001).collect();
            if free <= 0.01 || g.is_empty() {
                break;
            }
            let each = free / g.len() as f32;
            for k in g {
                base[k] += each.min(lim[k] - base[k]);
            }
        },
    }
    if has_fr {
        let mut flex: Vec<usize> = (0..n).filter(|k| matches!(t[*k].hi, Sz::Fr(_))).collect();
        let f = |k: usize| if let Sz::Fr(f) = t[k].hi { f } else { 0.0 };
        match avail {
            Some(a) => loop {
                let used: f32 = (0..n).filter(|k| !flex.contains(k)).map(|k| base[k]).sum::<f32>() + gaps;
                let tot: f32 = flex.iter().map(|k| f(*k)).sum::<f32>().max(1.0);
                let one = ((a - used) / tot).max(0.0);
                let bad: Vec<usize> = flex.iter().copied().filter(|k| base[*k] > one * f(*k) + 0.001).collect();
                if bad.is_empty() {
                    for k in &flex {
                        base[*k] = one * f(*k);
                    }
                    break;
                }
                flex.retain(|k| !bad.contains(k));
                if flex.is_empty() {
                    break;
                }
            },
            None => {
                let one = flex.iter().map(|k| base[*k] / f(*k).max(1.0)).fold(0.0, f32::max).max(
                    items
                        .iter()
                        .filter(|i| i.2 == 1 && flex.contains(&i.1))
                        .map(|i| i.4 / f(i.1).max(1.0))
                        .fold(0.0, f32::max),
                );
                for k in flex {
                    base[k] = one * f(k);
                }
            }
        }
    } else if stretch {
        if let Some(a) = avail {
            let free = a - gaps - base.iter().sum::<f32>();
            let g: Vec<usize> = (0..n).filter(|k| t[*k].hi == Sz::Auto).collect();
            if free > 0.0 {
                for k in &g {
                    base[*k] += free / g.len() as f32;
                }
            }
        }
    }
    base
}
/// Splits text into spaces and unbreakable pieces; the flag says whether a
/// break is allowed after the piece.
fn segments(t: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut r = t;
    std::iter::from_fn(move || {
        let c0 = r.chars().next()?;
        if c0 == ' ' {
            let (a, b) = r.split_at(1);
            r = b;
            return Some((a, true));
        }
        let mut p = c0;
        for (i, c) in r.char_indices().skip(1) {
            if c == ' ' {
                let (a, b) = r.split_at(i);
                r = b;
                return Some((a, false));
            }
            if (p >= '\u{80}' || c >= '\u{80}' || p == '-' || p == '?') && can_break(p, c) {
                let (a, b) = r.split_at(i);
                r = b;
                return Some((a, true));
            }
            p = c;
        }
        let a = r;
        r = "";
        Some((a, false))
    })
}
pub fn up(b: &[LBox], i: Bid) -> Bid {
    let mut p = b[i as usize].parent;
    while p > 1 && b[p as usize].kind == Kind::Inline {
        p = b[p as usize].parent;
    }
    p
}
/// Document position of a box's border box, ignoring transforms.
pub fn origin(b: &[LBox], i: Bid) -> (f32, f32) {
    let (mut x, mut y) = (0.0, 0.0);
    let mut i = i;
    while i > 0 {
        x += b[i as usize].x;
        y += b[i as usize].y;
        i = up(b, i);
    }
    (x, y)
}
pub fn option_text(d: &Dom, o: Id) -> String {
    d.attr(o, "label")
        .map(String::from)
        .unwrap_or_else(|| d.text_of(o).split_ascii_whitespace().collect::<Vec<_>>().join(" "))
}
pub fn button_text(d: &Dom, n: Id) -> String {
    match d.attr(n, "value") {
        Some(v) => v.into(),
        None => match d.attr(n, "type") {
            Some("submit") => "Submit".into(),
            Some("reset") => "Reset".into(),
            _ => String::new(),
        },
    }
}
