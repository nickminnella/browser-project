//! Backtracking regular expression engine (ES2025 syntax including
//! lookbehind, named groups, unicode sets and inline modifiers).
use crate::string::View;
pub use crate::unicode::canon;
use crate::unicode::{self, Kind};
use crate::value::Str;

#[derive(Clone, Debug)]
pub struct CharSet {
    pub r: Vec<(u32, u32)>,
}
impl CharSet {
    fn new() -> CharSet {
        CharSet { r: vec![] }
    }
    fn add(&mut self, a: u32, b: u32) {
        self.r.push((a, b));
    }
    fn norm(&mut self) {
        self.r.sort();
        let mut o: Vec<(u32, u32)> = vec![];
        for (a, b) in self.r.drain(..) {
            match o.last_mut() {
                Some(l) if a <= l.1.saturating_add(1) => l.1 = l.1.max(b),
                _ => o.push((a, b)),
            }
        }
        self.r = o;
    }
    fn invert(&self) -> CharSet {
        let mut o = CharSet::new();
        let mut n = 0;
        for (a, b) in &self.r {
            if *a > n {
                o.add(n, a - 1);
            }
            n = b + 1;
        }
        if n <= 0x10FFFF {
            o.add(n, 0x10FFFF);
        }
        o
    }
    fn has(&self, c: u32) -> bool {
        let i = self.r.partition_point(|x| x.1 < c);
        i < self.r.len() && self.r[i].0 <= c
    }
    fn and(&self, o: &CharSet) -> CharSet {
        let mut u = self.invert();
        u.r.extend(&o.invert().r);
        u.norm();
        u.invert()
    }
    fn sub(&self, o: &CharSet) -> CharSet {
        self.and(&o.invert())
    }
    /// Adds what `canon` makes of the characters.
    fn add_canon(&mut self, uni: bool) {
        for i in 0..self.r.len() {
            let (a, b) = self.r[i];
            for c in a..=b.min(127) {
                let k = canon(c, uni);
                if k != c {
                    self.add(k, k);
                }
            }
            if b > 127 {
                let l = unicode::folds(uni);
                let from = l.partition_point(|x| x.0 < a);
                self.r.extend(l[from..].iter().take_while(|x| x.0 <= b).map(|x| (x.1, x.1)));
            }
        }
        self.norm();
    }
}
/// Characters that simple case folding changes.
fn folded() -> CharSet {
    let mut s = CharSet { r: unicode::folds(true).iter().map(|x| (x.0, x.0)).collect() };
    s.norm();
    s
}
#[derive(Clone, Debug)]
enum Node {
    Empty,
    Char(u32),
    Any,
    Set(CharSet, bool),
    /// A character of the set or one of the strings, the longest first.
    Strings(CharSet, Vec<Vec<u32>>),
    Start,
    End,
    /// `\A`, `\z` and `\Z`: the ends of the text whatever the `m` flag.
    TextStart,
    TextEnd,
    LastLine,
    WordB(bool),
    Group(Box<Node>, u32),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Back(u32),
    NamedBack(String),
    Rep {
        n: Box<Node>,
        min: u32,
        max: u32,
        greedy: bool,
        g0: u32,
        g1: u32,
    },
    Look {
        n: Box<Node>,
        neg: bool,
        behind: bool,
    },
    Mode(Flags, Box<Node>),
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flags {
    pub i: bool,
    pub m: bool,
    pub s: bool,
    pub u: bool,
    pub v: bool,
    pub g: bool,
    pub y: bool,
    pub d: bool,
}
impl Flags {
    fn uni(self) -> bool {
        self.u || self.v
    }
}

#[derive(Clone, Debug)]
enum Op {
    Char(u32),
    CharI(u32),
    Any,
    AnyNl,
    Set(u32),
    SetI(u32),
    Start,
    StartM,
    End,
    EndM,
    /// The end, or a line terminator there.
    LastLine,
    WordB(bool),
    WordBI(bool),
    Save(u32),
    Clear(u32, u32),
    /// Try first, then second.
    Split(u32, u32),
    Jmp(u32),
    Back(u32),
    BackI(u32),
    BackB(u32),
    BackBI(u32),
    /// Loop counter ops: (register)
    Zero(u32),
    Loop {
        reg: u32,
        min: u32,
        max: u32,
        greedy: bool,
        body: u32,
    },
    /// Remember / check position to stop empty loops.
    Mark(u32),
    CkEmpty(u32),
    Look {
        neg: bool,
        end: u32,
    },
    Match,
    /// Greedy single-character loop: set index or 0xFFFFFFFF for any-but-newline, min, max.
    Run {
        set: u32,
        min: u32,
        max: u32,
        icase: bool,
    },
    /// Step back one character (lookbehind).
    Behind,
}
pub struct Program {
    ops: Vec<Op>,
    sets: Vec<CharSet>,
    pub ngroups: u32,
    nregs: u32,
    pub names: Vec<(String, Vec<u32>)>,
    pub flags: Flags,
    /// First unit when every match starts with a fixed ASCII char.
    first: Option<u16>,
}
pub struct RegData {
    pub prog: std::rc::Rc<Program>,
    pub source: Str,
    pub flags: String,
    /// The realm whose RegExp constructor made this; `u32::MAX` for a subclass.
    pub realm: u32,
}

type R<T> = Result<T, String>;
struct Ps {
    s: Vec<u32>,
    i: usize,
    f: Flags,
    ngroups: u32,
    names: Vec<(String, u32)>,
    has_names: bool,
    total: u32,
    /// How many groups or classes are open.
    depth: u32,
}
/// The pattern is parsed, compiled and dropped by functions that call
/// themselves for every level of nesting.
const MAX_NESTING: u32 = 2000;

pub fn parse_flags(f: &str) -> R<Flags> {
    let mut o = Flags::default();
    for c in f.chars() {
        let p = match c {
            'g' => &mut o.g,
            'i' => &mut o.i,
            'm' => &mut o.m,
            's' => &mut o.s,
            'u' => &mut o.u,
            'v' => &mut o.v,
            'y' => &mut o.y,
            'd' => &mut o.d,
            _ => return Err("Invalid regular expression flags".into()),
        };
        if *p {
            return Err("Invalid regular expression flags".into());
        }
        *p = true;
    }
    if o.u && o.v {
        return Err("Invalid regular expression flags".into());
    }
    Ok(o)
}
pub fn compile_str(s: &str, f: &str) -> R<Program> {
    let v: Vec<u16> = s.encode_utf16().collect();
    compile(View::W(&v), parse_flags(f)?)
}
pub fn compile(src: View, f: Flags) -> R<Program> {
    let mut s = vec![];
    let mut i = 0;
    while i < src.len() {
        let (c, n) = if f.uni() { src.cp(i) } else { (src.at(i) as u32, 1) };
        s.push(c);
        i += n;
    }
    let mut p = Ps { s, i: 0, f, ngroups: 1, names: vec![], has_names: false, total: 1, depth: 0 };
    p.prescan();
    let n = p.alt()?;
    if p.i < p.s.len() {
        return Err(if p.s[p.i] == ')' as u32 { "Unmatched ')'" } else { "Unexpected character" }.into());
    }
    let mut names: Vec<(String, Vec<u32>)> = vec![];
    for (n, g) in &p.names {
        match names.iter_mut().find(|x| x.0 == *n) {
            Some(x) => x.1.push(*g),
            None => names.push((n.clone(), vec![*g])),
        }
    }
    let mut c = Cg { ops: vec![], sets: vec![], nregs: 0, names: &names, f };
    c.gen(&n, false)?;
    c.ops.push(Op::Match);
    let mut first = None;
    if !f.i {
        if let Some(Op::Char(c)) = c.ops.first() {
            if *c < 0xD800 {
                first = Some(*c as u16);
            }
        }
    }
    let (ops, sets, nregs) = (c.ops, c.sets, c.nregs);
    Ok(Program { ops, sets, ngroups: p.ngroups, nregs, names, flags: f, first })
}
impl Ps {
    fn pk(&self) -> Option<char> {
        self.at(0)
    }
    fn at(&self, o: usize) -> Option<char> {
        self.s.get(self.i + o).map(|c| char::from_u32(*c).unwrap_or('\u{FFFD}'))
    }
    fn eat(&mut self, c: char) -> bool {
        if self.pk() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn eats(&mut self, t: &str) -> bool {
        if t.chars().enumerate().all(|(k, c)| self.at(k) == Some(c)) {
            self.i += t.len();
            true
        } else {
            false
        }
    }
    fn uni(&self) -> bool {
        self.f.uni()
    }
    fn prescan(&mut self) {
        let mut cls = false;
        let mut i = 0;
        while i < self.s.len() {
            match char::from_u32(self.s[i]) {
                Some('\\') => i += 1,
                Some('[') => cls = true,
                Some(']') => cls = false,
                Some('(') if !cls => {
                    let q = self.s.get(i + 1) == Some(&('?' as u32));
                    let n =
                        q && self.s.get(i + 2) == Some(&('<' as u32)) && !matches!(self.s.get(i + 3), Some(61 | 33));
                    if n {
                        self.has_names = true;
                    }
                    if !q || n {
                        self.total += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    fn nest<X>(&mut self, f: impl FnOnce(&mut Self) -> R<X>) -> R<X> {
        if self.depth >= MAX_NESTING {
            return Err("Regular expression too deeply nested".into());
        }
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        r
    }
    fn alt(&mut self) -> R<Node> {
        self.nest(Self::alt_inner)
    }
    fn alt_inner(&mut self) -> R<Node> {
        let mut v = vec![];
        let base = self.names.len();
        let mut all: Vec<(String, u32)> = vec![];
        loop {
            v.push(self.seq()?);
            // The same name may appear in different alternatives only.
            let mine: Vec<_> = self.names.drain(base..).collect();
            all.extend(mine);
            if !self.eat('|') {
                break;
            }
        }
        self.names.extend(all);
        Ok(if v.len() == 1 { v.pop().unwrap() } else { Node::Alt(v) })
    }
    fn seq(&mut self) -> R<Node> {
        let mut v = vec![];
        while let Some(c) = self.pk() {
            if c == '|' || c == ')' {
                break;
            }
            let g0 = self.ngroups;
            let (n, quant) = self.term(c)?;
            let g1 = self.ngroups;
            v.push(self.quant(n, quant, g0, g1)?);
        }
        Ok(if v.len() == 1 {
            v.pop().unwrap()
        } else if v.is_empty() {
            Node::Empty
        } else {
            Node::Cat(v)
        })
    }
    fn quant(&mut self, n: Node, ok: bool, g0: u32, g1: u32) -> R<Node> {
        let (min, max) = match self.pk() {
            Some('*') => {
                self.i += 1;
                (0, u32::MAX)
            }
            Some('+') => {
                self.i += 1;
                (1, u32::MAX)
            }
            Some('?') => {
                self.i += 1;
                (0, 1)
            }
            Some('{') => {
                let s = self.i;
                match self.braces()? {
                    Some(x) => x,
                    None => {
                        self.i = s;
                        if self.uni() {
                            return Err("Incomplete quantifier".into());
                        }
                        return Ok(n);
                    }
                }
            }
            _ => return Ok(n),
        };
        if !ok {
            return Err("Nothing to repeat".into());
        }
        if min > max {
            return Err("numbers out of order in {} quantifier".into());
        }
        let greedy = !self.eat('?');
        Ok(Node::Rep { n: Box::new(n), min, max, greedy, g0, g1 })
    }
    fn num(&mut self) -> Option<u32> {
        let s = self.i;
        let mut v = 0u64;
        while let Some(d) = self.pk().and_then(|c| c.to_digit(10)) {
            v = (v * 10 + d as u64).min(u32::MAX as u64 - 1);
            self.i += 1;
        }
        if self.i == s {
            None
        } else {
            Some(v as u32)
        }
    }
    fn braces(&mut self) -> R<Option<(u32, u32)>> {
        self.i += 1;
        let Some(a) = self.num() else { return Ok(None) };
        let b = if self.eat(',') {
            if self.pk() == Some('}') {
                u32::MAX
            } else {
                match self.num() {
                    Some(b) => b,
                    None => return Ok(None),
                }
            }
        } else {
            a
        };
        Ok(if self.eat('}') { Some((a, b)) } else { None })
    }
    fn term(&mut self, c: char) -> R<(Node, bool)> {
        let raw = self.s[self.i];
        self.i += 1;
        Ok(match c {
            '^' => (Node::Start, false),
            '$' => (Node::End, false),
            '.' => (Node::Any, true),
            '(' => {
                if self.eat('?') {
                    if self.eat(':') {
                        let n = self.alt()?;
                        self.close()?;
                        return Ok((Node::Group(Box::new(n), 0), true));
                    }
                    for (t, neg, behind) in
                        [("=", false, false), ("!", true, false), ("<=", false, true), ("<!", true, true)]
                    {
                        if self.eats(t) {
                            let n = self.alt()?;
                            self.close()?;
                            return Ok((Node::Look { n: Box::new(n), neg, behind }, !behind && !self.uni()));
                        }
                    }
                    if self.eat('<') {
                        let name = self.name()?;
                        if self.names.iter().any(|n| n.0 == name) {
                            return Err("Duplicate capture group name".into());
                        }
                        let g = self.ngroups;
                        self.ngroups += 1;
                        self.names.push((name, g));
                        let n = self.alt()?;
                        self.close()?;
                        return Ok((Node::Group(Box::new(n), g), true));
                    }
                    // Inline modifiers: (?ims-ims:...)
                    let old = self.f;
                    let (mut on, mut seen, mut any) = (true, vec![], false);
                    loop {
                        let Some(c) = self.pk() else { return Err("Invalid group".into()) };
                        self.i += 1;
                        match c {
                            'i' | 'm' | 's' => {
                                if seen.contains(&c) {
                                    self.f = old;
                                    return Err("Invalid group".into());
                                }
                                seen.push(c);
                                any = true;
                                match c {
                                    'i' => self.f.i = on,
                                    'm' => self.f.m = on,
                                    _ => self.f.s = on,
                                }
                            }
                            '-' if on => on = false,
                            ':' if any => break,
                            _ => {
                                self.f = old;
                                return Err("Invalid group".into());
                            }
                        }
                    }
                    let f = self.f;
                    let n = self.alt();
                    self.f = old;
                    let n = n?;
                    self.close()?;
                    return Ok((Node::Mode(f, Box::new(n)), true));
                }
                let g = self.ngroups;
                self.ngroups += 1;
                let n = self.alt()?;
                self.close()?;
                (Node::Group(Box::new(n), g), true)
            }
            '*' | '+' | '?' => return Err("Nothing to repeat".into()),
            '{' => {
                if self.uni() {
                    return Err("Nothing to repeat".into());
                }
                self.i -= 1;
                let s = self.i;
                if self.braces()?.is_some() {
                    return Err("Nothing to repeat".into());
                }
                self.i = s + 1;
                (Node::Char(raw), true)
            }
            '}' | ']' if self.uni() => return Err("Lone quantifier brackets".into()),
            '[' => (self.class()?, true),
            '\\' => return self.escape(),
            _ => (Node::Char(raw), true),
        })
    }
    fn close(&mut self) -> R<()> {
        if self.eat(')') {
            Ok(())
        } else {
            Err("Unterminated group".into())
        }
    }
    fn name(&mut self) -> R<String> {
        let mut o = String::new();
        loop {
            let Some(c) = self.s.get(self.i).copied() else { return Err("Invalid capture group name".into()) };
            self.i += 1;
            let mut c = c;
            if c == '>' as u32 {
                break;
            }
            if c == '\\' as u32 {
                if !self.eat('u') {
                    return Err("Invalid Unicode escape".into());
                }
                c = self.uni_esc(true).ok_or("Invalid Unicode escape")?;
            }
            if c & 0xFC00 == 0xD800 {
                if let Some(d) = self.s.get(self.i) {
                    if d & 0xFC00 == 0xDC00 {
                        c = 0x10000 + ((c - 0xD800) << 10) + (d - 0xDC00);
                        self.i += 1;
                    }
                }
            }
            let ch = char::from_u32(c).ok_or("Invalid capture group name")?;
            if !(if o.is_empty() { crate::lexer::is_id_start(ch) } else { crate::lexer::is_id_part(ch) }) {
                return Err("Invalid capture group name".into());
            }
            o.push(ch);
        }
        if o.is_empty() {
            return Err("Invalid capture group name".into());
        }
        Ok(o)
    }
    fn hex(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for k in 0..n {
            v = v * 16 + self.at(k)?.to_digit(16)?;
        }
        self.i += n;
        Some(v)
    }
    fn uni_esc(&mut self, u: bool) -> Option<u32> {
        if u && self.pk() == Some('{') {
            let s = self.i;
            self.i += 1;
            let mut v = 0u32;
            let mut n = 0;
            while let Some(d) = self.pk().and_then(|c| c.to_digit(16)) {
                v = v.saturating_mul(16).saturating_add(d);
                n += 1;
                self.i += 1;
            }
            if n == 0 || v > 0x10FFFF || !self.eat('}') {
                self.i = s;
                return None;
            }
            return Some(v);
        }
        let a = self.hex(4)?;
        if u && a & 0xFC00 == 0xD800 {
            let s = self.i;
            if self.eats("\\u") {
                if let Some(b) = self.hex(4) {
                    if b & 0xFC00 == 0xDC00 {
                        return Some(0x10000 + ((a - 0xD800) << 10) + (b - 0xDC00));
                    }
                }
            }
            self.i = s;
        }
        Some(a)
    }
    fn escape(&mut self) -> R<(Node, bool)> {
        let Some(c) = self.pk() else { return Err("\\ at end of pattern".into()) };
        match c {
            'b' => {
                self.i += 1;
                return Ok((Node::WordB(false), false));
            }
            'B' => {
                self.i += 1;
                return Ok((Node::WordB(true), false));
            }
            'A' | 'z' | 'Z' if self.uni() => {
                self.i += 1;
                let n = match c {
                    'A' => Node::TextStart,
                    'z' => Node::TextEnd,
                    _ => Node::LastLine,
                };
                return Ok((n, false));
            }
            '1'..='9' => {
                let s = self.i;
                let n = self.num().unwrap();
                if n < self.total {
                    return Ok((Node::Back(n), true));
                }
                if self.uni() {
                    return Err("Invalid escape".into());
                }
                self.i = s;
            }
            'k' => {
                if self.uni() || self.has_names {
                    self.i += 1;
                    if !self.eat('<') {
                        return Err("Invalid named reference".into());
                    }
                    let n = self.name()?;
                    return Ok((Node::NamedBack(n), true));
                }
            }
            _ => {}
        }
        if let Some((s, strs)) = self.class_escape()? {
            return Ok((Self::set_node(s, strs), true));
        }
        Ok((Node::Char(self.char_escape(false)?), true))
    }
    fn set_node(s: CharSet, strs: Vec<Vec<u32>>) -> Node {
        if strs.is_empty() {
            return Node::Set(s, false);
        }
        Node::Strings(s, strs)
    }
    /// Whether classes hold only characters that case folding leaves alone.
    fn folding(&self) -> bool {
        self.f.v && self.f.i
    }
    /// MaybeSimpleCaseFolding.
    fn fold(&self, mut s: CharSet) -> CharSet {
        if self.folding() {
            s.add_canon(true);
            s = s.sub(&folded());
        }
        s
    }
    fn complement(&self, s: &CharSet) -> CharSet {
        let s = s.invert();
        if self.folding() {
            s.sub(&folded())
        } else {
            s
        }
    }
    /// \d \w \s \p and their complements.
    fn class_escape(&mut self) -> R<Option<(CharSet, Vec<Vec<u32>>)>> {
        let Some(c) = self.pk() else { return Err("\\ at end of pattern".into()) };
        let mut s = CharSet::new();
        match c {
            'd' | 'D' => s.add(48, 57),
            'w' | 'W' => {
                for r in [(48, 57), (65, 90), (95, 95), (97, 122)] {
                    s.r.push(r);
                }
                if self.uni() && self.f.i {
                    s.add(0x17F, 0x17F);
                    s.add(0x212A, 0x212A);
                }
            }
            's' | 'S' => {
                for r in [
                    (9, 13),
                    (32, 32),
                    (0xA0, 0xA0),
                    (0x1680, 0x1680),
                    (0x2000, 0x200A),
                    (0x2028, 0x2029),
                    (0x202F, 0x202F),
                    (0x205F, 0x205F),
                    (0x3000, 0x3000),
                    (0xFEFF, 0xFEFF),
                ] {
                    s.r.push(r);
                }
            }
            'p' | 'P' if self.uni() => {
                self.i += 1;
                if !self.eat('{') {
                    return Err("Invalid property name".into());
                }
                let mut n = String::new();
                loop {
                    match self.pk() {
                        Some('}') => {
                            self.i += 1;
                            break;
                        }
                        Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '=' => {
                            n.push(c);
                            self.i += 1;
                        }
                        _ => return Err("Invalid property name".into()),
                    }
                }
                if self.f.v && c == 'p' {
                    if let Some((s, l)) = property_of_strings(&n) {
                        let l = if self.folding() {
                            l.into_iter().map(|s| s.into_iter().map(|c| canon(c, true)).collect()).collect()
                        } else {
                            l
                        };
                        return Ok(Some((self.fold(s), l)));
                    }
                }
                s = self.fold(property(&n).ok_or("Invalid property name")?);
                if c == 'P' {
                    s = self.complement(&s);
                }
                return Ok(Some((s, vec![])));
            }
            _ => return Ok(None),
        }
        self.i += 1;
        s.norm();
        s = self.fold(s);
        if c.is_uppercase() {
            s = self.complement(&s);
        }
        Ok(Some((s, vec![])))
    }
    fn char_escape(&mut self, in_class: bool) -> R<u32> {
        let Some(c) = self.pk() else { return Err("\\ at end of pattern".into()) };
        let raw = self.s[self.i];
        self.i += 1;
        Ok(match c {
            'n' => 10,
            't' => 9,
            'r' => 13,
            'v' => 11,
            'f' => 12,
            'b' if in_class => 8,
            '-' if in_class && self.uni() => raw,
            'c' => match self.pk() {
                Some(l) if l.is_ascii_alphabetic() || in_class && !self.uni() && (l.is_ascii_digit() || l == '_') => {
                    self.i += 1;
                    l as u32 & 31
                }
                _ => {
                    if self.uni() {
                        return Err("Invalid unicode escape".into());
                    }
                    self.i -= 1;
                    92
                }
            },
            '0' if !self.pk().is_some_and(|c| c.is_ascii_digit()) => 0,
            '0'..='7' if !self.uni() => {
                let mut v = c as u32 - 48;
                let lim = if v < 4 { 2 } else { 1 };
                for _ in 0..lim {
                    match self.pk().and_then(|c| c.to_digit(8)) {
                        Some(d) => {
                            v = v * 8 + d;
                            self.i += 1;
                        }
                        None => break,
                    }
                }
                v
            }
            'x' => match self.hex(2) {
                Some(v) => v,
                None => {
                    if self.uni() {
                        return Err("Invalid escape".into());
                    }
                    raw
                }
            },
            'u' => match self.uni_esc(self.uni()) {
                Some(v) => v,
                None => {
                    if self.uni() {
                        return Err("Invalid Unicode escape".into());
                    }
                    raw
                }
            },
            _ => {
                if self.uni() && !"^$\\.*+?()[]{}|/".contains(c) {
                    return Err("Invalid escape".into());
                }
                if c == 'k' && self.has_names {
                    return Err("Invalid escape".into());
                }
                raw
            }
        })
    }
    fn class(&mut self) -> R<Node> {
        let neg = self.eat('^');
        if self.f.v {
            let (s, strs) = self.class_v()?;
            if neg {
                if !strs.is_empty() {
                    return Err("Negated character class may contain strings".into());
                }
                return Ok(Node::Set(s, true));
            }
            return Ok(Self::set_node(s, strs));
        }
        let mut s = CharSet::new();
        loop {
            let Some(c) = self.pk() else { return Err("Unterminated character class".into()) };
            if c == ']' {
                self.i += 1;
                break;
            }
            let a = self.class_atom()?;
            if self.pk() == Some('-') && self.at(1).is_some_and(|c| c != ']') {
                self.i += 1;
                let b = self.class_atom()?;
                match (a, b) {
                    (Ok(a), Ok(b)) => {
                        if a > b {
                            return Err("Range out of order in character class".into());
                        }
                        s.add(a, b);
                    }
                    (a, b) => {
                        if self.uni() {
                            return Err("Invalid character class".into());
                        }
                        s.add(45, 45);
                        for x in [a, b] {
                            match x {
                                Ok(c) => s.add(c, c),
                                Err(t) => s.r.extend(t.r),
                            }
                        }
                    }
                }
                continue;
            }
            match a {
                Ok(c) => s.add(c, c),
                Err(t) => s.r.extend(t.r),
            }
        }
        s.norm();
        Ok(Node::Set(s, neg))
    }
    fn class_atom(&mut self) -> R<Result<u32, CharSet>> {
        let c = self.s[self.i];
        self.i += 1;
        if c != 92 {
            return Ok(Ok(c));
        }
        if let Some((s, _)) = self.class_escape()? {
            return Ok(Err(s));
        }
        Ok(Ok(self.char_escape(true)?))
    }
    /// Class contents under the `v` flag; the opening bracket and `^` are consumed.
    fn class_v(&mut self) -> R<(CharSet, Vec<Vec<u32>>)> {
        self.nest(Self::class_v_inner)
    }
    fn class_v_inner(&mut self) -> R<(CharSet, Vec<Vec<u32>>)> {
        let mut acc: Option<(CharSet, Vec<Vec<u32>>)> = None;
        let mut op = 0; // 0 union, 1 intersection, 2 difference
        loop {
            let Some(c) = self.pk() else { return Err("Unterminated character class".into()) };
            if c == ']' {
                self.i += 1;
                break;
            }
            if self.eats("&&") {
                if acc.is_none() || op == 2 {
                    return Err("Invalid set operation in character class".into());
                }
                op = 1;
                if self.pk() == Some('&') {
                    return Err("Invalid character in character class".into());
                }
            } else if self.eats("--") {
                if acc.is_none() || op == 1 {
                    return Err("Invalid set operation in character class".into());
                }
                op = 2;
            } else if op != 0 {
                return Err("Invalid set operation in character class".into());
            }
            let (mut s, strs, single) = self.operand_v()?;
            if op == 0 && self.pk() == Some('-') && self.at(1) != Some('-') {
                self.i += 1;
                let (b, _, bs) = self.operand_v()?;
                let (Some(a), Some(b2)) = (single, bs) else { return Err("Invalid character class".into()) };
                let _ = b;
                if a > b2 {
                    return Err("Range out of order in character class".into());
                }
                s = self.fold(CharSet { r: vec![(a, b2)] });
            }
            match &mut acc {
                None => acc = Some((s, strs)),
                Some((t, ts)) => match op {
                    0 => {
                        t.r.extend(s.r);
                        t.norm();
                        ts.extend(strs);
                    }
                    1 => {
                        *t = t.and(&s);
                        ts.retain(|x| strs.contains(x));
                    }
                    _ => {
                        *t = t.sub(&s);
                        ts.retain(|x| !strs.contains(x));
                    }
                },
            }
        }
        let (mut s, mut t) = acc.unwrap_or((CharSet::new(), vec![]));
        s.norm();
        t.dedup();
        Ok((s, t))
    }
    fn operand_v(&mut self) -> R<(CharSet, Vec<Vec<u32>>, Option<u32>)> {
        let Some(c) = self.pk() else { return Err("Unterminated character class".into()) };
        if c == '[' {
            self.i += 1;
            let neg = self.eat('^');
            let (s, t) = self.class_v()?;
            if neg {
                if !t.is_empty() {
                    return Err("Negated character class may contain strings".into());
                }
                return Ok((self.complement(&s), vec![], None));
            }
            return Ok((s, t, None));
        }
        if self.eats("\\q{") {
            let (mut s, mut strs, mut cur) = (CharSet::new(), vec![], vec![]);
            loop {
                let Some(c) = self.pk() else { return Err("Invalid escape".into()) };
                if c == '|' || c == '}' {
                    self.i += 1;
                    if self.folding() {
                        cur.iter_mut().for_each(|c| *c = canon(*c, true));
                    }
                    if cur.len() == 1 {
                        s.add(cur[0], cur[0]);
                    } else {
                        strs.push(std::mem::take(&mut cur));
                    }
                    cur.clear();
                    if c == '}' {
                        break;
                    }
                    continue;
                }
                cur.push(self.char_v()?);
            }
            s.norm();
            return Ok((s, strs, None));
        }
        if c == '\\' {
            self.i += 1;
            if let Some((s, t)) = self.class_escape()? {
                return Ok((s, t, None));
            }
            self.i -= 1;
        }
        let c = self.char_v()?;
        Ok((self.fold(CharSet { r: vec![(c, c)] }), vec![], Some(c)))
    }
    fn char_v(&mut self) -> R<u32> {
        let c = self.s[self.i];
        if c == 92 {
            self.i += 1;
            if self.pk().is_some_and(|c| "&-!#%,:;<=>@`~".contains(c)) {
                self.i += 1;
                return Ok(self.s[self.i - 1]);
            }
            return self.char_escape(true);
        }
        let ch = char::from_u32(c).unwrap_or('\u{FFFD}');
        if "()[]{}/-|".contains(ch) {
            return Err("Invalid character in character class".into());
        }
        if "&!#$%*+,.:;<=>?@^`~".contains(ch) && self.at(1) == Some(ch) {
            return Err("Invalid set operation in character class".into());
        }
        self.i += 1;
        Ok(c)
    }
}
/// Characters with the property `n`: `Name`, or `Name=Value`.
fn property(n: &str) -> Option<CharSet> {
    let set = |k, v| Some(CharSet { r: unicode::ranges(k, v)? });
    match n.split_once('=') {
        None => match n {
            "Any" => Some(CharSet { r: vec![(0, 0x10FFFF)] }),
            "ASCII" => Some(CharSet { r: vec![(0, 127)] }),
            "Assigned" => Some(set(Kind::Category, "Unassigned")?.invert()),
            _ => set(Kind::Binary, n).or_else(|| set(Kind::Category, n)),
        },
        Some(("General_Category" | "gc", v)) => set(Kind::Category, v),
        Some(("Script" | "sc", v)) => set(Kind::Script, v),
        Some(("Script_Extensions" | "scx", v)) => set(Kind::ScriptExtensions, v).or_else(|| set(Kind::Script, v)),
        _ => None,
    }
}
fn property_of_strings(n: &str) -> Option<(CharSet, Vec<Vec<u32>>)> {
    if n != "RGI_Emoji" {
        return unicode::strings(n).map(|(r, v)| (CharSet { r }, v));
    }
    let (mut s, mut l) = (CharSet::new(), vec![]);
    for n in [
        "Basic_Emoji",
        "Emoji_Keycap_Sequence",
        "RGI_Emoji_Modifier_Sequence",
        "RGI_Emoji_Flag_Sequence",
        "RGI_Emoji_Tag_Sequence",
        "RGI_Emoji_ZWJ_Sequence",
    ] {
        let (r, v) = unicode::strings(n)?;
        s.r.extend(r);
        l.extend(v);
    }
    s.norm();
    Some((s, l))
}
/// A node for sorted strings that are the same up to `at`. Strings that begin
/// alike share that part, so that few are tried at each position.
fn trie(l: &[Vec<u32>], at: usize) -> Node {
    let ends = l[0].len() == at;
    let mut v: Vec<Node> = l[ends as usize..]
        .chunk_by(|a, b| a[at] == b[at])
        .map(|g| match trie(g, at + 1) {
            Node::Empty => Node::Char(g[0][at]),
            n => Node::Cat(vec![Node::Char(g[0][at]), n]),
        })
        .collect();
    if ends {
        v.push(Node::Empty);
    }
    if v.len() == 1 {
        v.pop().unwrap()
    } else {
        Node::Alt(v)
    }
}
/// What `Node::Strings` stands for.
fn strings(s: &CharSet, l: &[Vec<u32>], back: bool) -> Node {
    let mut l = l.to_vec();
    l.sort();
    l.dedup();
    let empty = l.first().is_some_and(|s| s.is_empty());
    if empty {
        l.remove(0);
    }
    let mut v = vec![];
    let mut first = s.clone();
    if back {
        l.sort_by_key(|s| std::cmp::Reverse(s.len()));
        v.extend(l.iter().map(|s| Node::Cat(s.iter().map(|c| Node::Char(*c)).collect())));
    } else if !l.is_empty() {
        first.r.extend(l.iter().map(|s| (s[0], s[0])));
        v.push(trie(&l, 0));
    }
    v.push(Node::Set(s.clone(), false));
    if empty {
        v.push(Node::Empty);
    }
    let n = Node::Alt(v);
    if back || empty || l.len() < 8 {
        return n;
    }
    // Most text is ruled out by its first character.
    first.norm();
    Node::Cat(vec![Node::Look { n: Box::new(Node::Set(first, false)), neg: false, behind: false }, n])
}
struct Cg<'a> {
    ops: Vec<Op>,
    sets: Vec<CharSet>,
    nregs: u32,
    names: &'a [(String, Vec<u32>)],
    f: Flags,
}
impl Cg<'_> {
    fn reg(&mut self) -> u32 {
        self.nregs += 1;
        self.nregs - 1
    }
    fn add_set(&mut self, s: &CharSet, neg: bool) -> u32 {
        // To ignore case is to compare what `canon` makes of characters.
        let mut s = s.clone();
        if self.f.i {
            s.add_canon(self.f.uni());
        }
        self.sets.push(if neg { s.invert() } else { s });
        self.sets.len() as u32 - 1
    }
    fn gen(&mut self, n: &Node, back: bool) -> R<()> {
        let f = self.f;
        if self.ops.len() > 200000 {
            return Err("Regular expression too large".into());
        }
        if back {
            if let Node::Char(_) | Node::Any | Node::Set(..) = n {
                self.ops.push(Op::Behind);
                let i = self.ops.len();
                self.gen(n, false)?;
                debug_assert_eq!(self.ops.len(), i + 1);
                self.ops.push(Op::Behind);
                return Ok(());
            }
        }
        match n {
            Node::Empty => {}
            Node::Char(c) => self.ops.push(if f.i && (*c > 127 || (*c as u8).is_ascii_alphabetic()) {
                Op::CharI(canon(*c, f.uni()))
            } else {
                Op::Char(*c)
            }),
            Node::Any => self.ops.push(if f.s { Op::AnyNl } else { Op::Any }),
            Node::Set(s, neg) => {
                let i = self.add_set(s, *neg);
                self.ops.push(if f.i { Op::SetI(i) } else { Op::Set(i) });
            }
            Node::Strings(s, l) => self.gen(&strings(s, l, back), back)?,
            Node::TextStart => self.ops.push(Op::Start),
            Node::TextEnd => self.ops.push(Op::End),
            Node::LastLine => self.ops.push(Op::LastLine),
            Node::Start => self.ops.push(if f.m { Op::StartM } else { Op::Start }),
            Node::End => self.ops.push(if f.m { Op::EndM } else { Op::End }),
            Node::WordB(neg) => self.ops.push(if f.i && f.uni() { Op::WordBI(*neg) } else { Op::WordB(*neg) }),
            Node::Group(n, 0) => self.gen(n, back)?,
            Node::Group(n, g) => {
                self.ops.push(Op::Save(g * 2 + back as u32));
                self.gen(n, back)?;
                self.ops.push(Op::Save(g * 2 + !back as u32));
            }
            Node::Cat(v) => {
                if back {
                    for x in v.iter().rev() {
                        self.gen(x, true)?;
                    }
                } else {
                    for x in v {
                        self.gen(x, false)?;
                    }
                }
            }
            Node::Alt(v) => {
                let mut ends = vec![];
                for (i, x) in v.iter().enumerate() {
                    if i + 1 < v.len() {
                        let s = self.ops.len();
                        self.ops.push(Op::Split(s as u32 + 1, 0));
                        self.gen(x, back)?;
                        ends.push(self.ops.len());
                        self.ops.push(Op::Jmp(0));
                        let l = self.ops.len() as u32;
                        self.ops[s] = Op::Split(s as u32 + 1, l);
                    } else {
                        self.gen(x, back)?;
                    }
                }
                let l = self.ops.len() as u32;
                for e in ends {
                    self.ops[e] = Op::Jmp(l);
                }
            }
            Node::Back(n) => self.ops.push(match (back, f.i) {
                (false, false) => Op::Back(*n),
                (false, true) => Op::BackI(*n),
                (true, false) => Op::BackB(*n),
                _ => Op::BackBI(*n),
            }),
            Node::NamedBack(n) => {
                let g = self.names.iter().find(|x| x.0 == *n).ok_or("Invalid named capture referenced")?.1.clone();
                for n in g {
                    self.gen(&Node::Back(n), back)?;
                }
            }
            Node::Mode(m, n) => {
                let old = self.f;
                self.f = *m;
                let r = self.gen(n, back);
                self.f = old;
                r?;
            }
            Node::Look { n, neg, behind } => {
                let s = self.ops.len();
                self.ops.push(Op::Match);
                self.gen(n, *behind)?;
                self.ops.push(Op::Match);
                let end = self.ops.len() as u32;
                self.ops[s] = Op::Look { neg: *neg, end };
            }
            Node::Rep { n, min, max, greedy, g0, g1 } => {
                if *max == 0 {
                    return Ok(());
                }
                if !back && *greedy && !f.uni() {
                    if let Node::Any | Node::Set(..) | Node::Char(_) = **n {
                        if !(matches!(**n, Node::Any) && f.s) {
                            let set = match &**n {
                                Node::Any => u32::MAX,
                                Node::Char(c) => self.add_set(&CharSet { r: vec![(*c, *c)] }, false),
                                Node::Set(s, neg) => self.add_set(s, *neg),
                                _ => unreachable!(),
                            };
                            self.ops.push(Op::Run { set, min: *min, max: *max, icase: f.i });
                            return Ok(());
                        }
                    }
                }
                let clear = |c: &mut Self| {
                    if g1 > g0 {
                        c.ops.push(Op::Clear(*g0, *g1));
                    }
                };
                let simple = *min <= 1 && (*max == u32::MAX || *max == 1);
                let nullable = nullable(n);
                if simple {
                    if *min == 1 && *max == 1 {
                        return self.gen(n, back);
                    }
                    if *min == 1 {
                        clear(self);
                        self.gen(n, back)?;
                    }
                    let s = self.ops.len();
                    self.ops.push(Op::Match);
                    clear(self);
                    let m = if nullable {
                        let r = self.reg();
                        self.ops.push(Op::Mark(r));
                        Some(r)
                    } else {
                        None
                    };
                    self.gen(n, back)?;
                    if let Some(r) = m {
                        self.ops.push(Op::CkEmpty(r));
                    }
                    if *max != 1 {
                        self.ops.push(Op::Jmp(s as u32));
                    }
                    let l = self.ops.len() as u32;
                    self.ops[s] = if *greedy { Op::Split(s as u32 + 1, l) } else { Op::Split(l, s as u32 + 1) };
                    return Ok(());
                }
                let r = self.reg();
                self.ops.push(Op::Zero(r));
                let j = self.ops.len();
                self.ops.push(Op::Jmp(0));
                let body = self.ops.len() as u32;
                clear(self);
                let m = if nullable {
                    let r = self.reg();
                    self.ops.push(Op::Mark(r));
                    Some(r)
                } else {
                    None
                };
                self.gen(n, back)?;
                if let Some(m) = m {
                    // Only optional iterations may not be empty.
                    let _ = m;
                    self.ops.push(Op::CkEmpty(m | (r + 1) << 16));
                }
                let l = self.ops.len() as u32;
                self.ops[j] = Op::Jmp(l);
                self.ops.push(Op::Loop { reg: r, min: *min, max: *max, greedy: *greedy, body });
            }
        }
        Ok(())
    }
}
fn nullable(n: &Node) -> bool {
    match n {
        Node::Char(_) | Node::Any | Node::Set(..) => false,
        Node::Strings(_, l) => l.iter().any(|s| s.is_empty()),
        Node::Group(n, _) | Node::Mode(_, n) => nullable(n),
        Node::Cat(v) => v.iter().all(nullable),
        Node::Alt(v) => v.iter().any(nullable),
        Node::Rep { n, min, .. } => *min == 0 || nullable(n),
        _ => true,
    }
}

pub const NONE: usize = usize::MAX;
enum Bt {
    Pc(u32, usize),
    Cap(u32, usize),
    Reg(u32, usize),
    /// Greedy run: resume pc, minimum and current end.
    Run(u32, usize, usize),
    Stop,
}
struct M<'a> {
    p: &'a Program,
    s: View<'a>,
    caps: Vec<usize>,
    regs: Vec<usize>,
    st: Vec<Bt>,
    uni: bool,
    steps: u64,
}
fn is_nl(c: u32) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}
impl Program {
    /// Matches at exactly `at`. Capture positions are unit offsets or `NONE`.
    /// Err means the step budget was exhausted.
    pub fn match_at(&self, s: View, at: usize) -> Result<Option<Vec<usize>>, ()> {
        let mut m = M {
            p: self,
            s,
            caps: vec![NONE; self.ngroups as usize * 2],
            regs: vec![0; self.nregs as usize],
            st: vec![],
            uni: self.flags.uni(),
            steps: 0,
        };
        m.attempt(at)
    }
    /// Searches forward from `from`.
    pub fn search(&self, s: View, from: usize) -> Result<Option<Vec<usize>>, ()> {
        let mut m = M {
            p: self,
            s,
            caps: vec![NONE; self.ngroups as usize * 2],
            regs: vec![0; self.nregs as usize],
            st: vec![],
            uni: self.flags.uni(),
            steps: 0,
        };
        let mut i = from;
        while i <= s.len() {
            if let Some(f) = self.first {
                match (i..s.len()).find(|j| s.at(*j) == f) {
                    Some(j) => i = j,
                    None => return Ok(None),
                }
            }
            if let Some(c) = m.attempt(i)? {
                return Ok(Some(c));
            }
            i += if m.uni && i < s.len() { s.cp(i).1 } else { 1 };
        }
        Ok(None)
    }
}
impl M<'_> {
    fn attempt(&mut self, at: usize) -> Result<Option<Vec<usize>>, ()> {
        self.caps.fill(NONE);
        self.st.clear();
        match self.run(0, at)? {
            Some(e) => {
                self.caps[0] = at;
                self.caps[1] = e;
                Ok(Some(self.caps.clone()))
            }
            None => Ok(None),
        }
    }
    #[inline]
    fn get(&self, i: usize) -> Option<(u32, usize)> {
        if i >= self.s.len() {
            return None;
        }
        if self.uni {
            let (c, n) = self.s.cp(i);
            return Some((c, i + n));
        }
        Some((self.s.at(i) as u32, i + 1))
    }
    fn word(&self, i: usize, ic: bool) -> bool {
        if i >= self.s.len() {
            return false;
        }
        let c = self.s.at(i) as u32;
        c < 128 && (c as u8 as char).is_ascii_alphanumeric() || c == 95 || ic && (c == 0x17F || c == 0x212A)
    }
    fn set(&self, i: u32, c: u32, ic: bool) -> bool {
        if i == u32::MAX {
            return !is_nl(c);
        }
        let s = &self.p.sets[i as usize];
        s.has(c) && !ic || ic && s.has(canon(c, self.uni))
    }
    fn save(&mut self, i: u32, v: usize) {
        let o = self.caps[i as usize];
        if o != v {
            self.st.push(Bt::Cap(i, o));
            self.caps[i as usize] = v;
        }
    }
    fn run(&mut self, pc: usize, at: usize) -> Result<Option<usize>, ()> {
        let (mut pc, mut i) = (pc, at);
        let base = self.st.len();
        self.st.push(Bt::Stop);
        let ops = &self.p.ops;
        loop {
            self.steps += 1;
            if self.steps > 200_000_000 || self.st.len() > 20_000_000 {
                return Err(());
            }
            let mut ok = true;
            match &ops[pc] {
                Op::Char(c) => match self.get(i) {
                    Some((d, n)) if d == *c => {
                        i = n;
                        pc += 1;
                    }
                    _ => ok = false,
                },
                Op::CharI(c) => match self.get(i) {
                    Some((d, n)) if canon(d, self.uni) == *c => {
                        i = n;
                        pc += 1;
                    }
                    _ => ok = false,
                },
                Op::Any => match self.get(i) {
                    Some((d, n)) if !is_nl(d) => {
                        i = n;
                        pc += 1;
                    }
                    _ => ok = false,
                },
                Op::AnyNl => match self.get(i) {
                    Some((_, n)) => {
                        i = n;
                        pc += 1;
                    }
                    _ => ok = false,
                },
                Op::Set(s) => match self.get(i) {
                    Some((d, n)) if self.set(*s, d, false) => {
                        i = n;
                        pc += 1;
                    }
                    _ => ok = false,
                },
                Op::SetI(s) => match self.get(i) {
                    Some((d, n)) if self.set(*s, d, true) => {
                        i = n;
                        pc += 1;
                    }
                    _ => ok = false,
                },
                Op::Behind => {
                    // Before the character op: step back, match, step back again.
                    if i == 0 {
                        ok = false;
                    } else {
                        let mut j = i - 1;
                        if self.uni && j > 0 && self.s.at(j) & 0xFC00 == 0xDC00 && self.s.at(j - 1) & 0xFC00 == 0xD800 {
                            j -= 1;
                        }
                        let c = self.get(j).unwrap().0;
                        let m = match &ops[pc + 1] {
                            Op::Char(x) => c == *x,
                            Op::CharI(x) => canon(c, self.uni) == *x,
                            Op::Any => !is_nl(c),
                            Op::AnyNl => true,
                            Op::Set(s) => self.set(*s, c, false),
                            Op::SetI(s) => self.set(*s, c, true),
                            _ => unreachable!(),
                        };
                        if m {
                            i = j;
                            pc += 3;
                        } else {
                            ok = false;
                        }
                    }
                }
                Op::Start => {
                    if i == 0 {
                        pc += 1
                    } else {
                        ok = false
                    }
                }
                Op::StartM => {
                    if i == 0 || is_nl(self.s.at(i - 1) as u32) {
                        pc += 1
                    } else {
                        ok = false
                    }
                }
                Op::End => {
                    if i == self.s.len() {
                        pc += 1
                    } else {
                        ok = false
                    }
                }
                Op::LastLine => {
                    let at = |k| self.s.at(i + k) as u32;
                    ok = match self.s.len() - i {
                        0 => true,
                        1 => is_nl(at(0)),
                        2 => at(0) == 13 && at(1) == 10,
                        _ => false,
                    };
                    pc += ok as usize;
                }
                Op::EndM => {
                    if i == self.s.len() || is_nl(self.s.at(i) as u32) {
                        pc += 1
                    } else {
                        ok = false
                    }
                }
                Op::WordB(neg) => {
                    if (i > 0 && self.word(i - 1, false)) != self.word(i, false) ^ *neg {
                        pc += 1
                    } else {
                        ok = false
                    }
                }
                Op::WordBI(neg) => {
                    if (i > 0 && self.word(i - 1, true)) != self.word(i, true) ^ *neg {
                        pc += 1
                    } else {
                        ok = false
                    }
                }
                Op::Save(n) => {
                    self.save(*n, i);
                    pc += 1;
                }
                Op::Clear(a, b) => {
                    for g in a * 2..b * 2 {
                        self.save(g, NONE);
                    }
                    pc += 1;
                }
                Op::Split(a, b) => {
                    self.st.push(Bt::Pc(*b, i));
                    pc = *a as usize;
                }
                Op::Jmp(a) => pc = *a as usize,
                Op::Back(n) | Op::BackI(n) | Op::BackB(n) | Op::BackBI(n) => {
                    let (a, b) = (self.caps[*n as usize * 2], self.caps[*n as usize * 2 + 1]);
                    if a != NONE && b != NONE {
                        let l = b - a;
                        let ic = matches!(ops[pc], Op::BackI(_) | Op::BackBI(_));
                        let bk = matches!(ops[pc], Op::BackB(_) | Op::BackBI(_));
                        let st = if bk {
                            if i < l {
                                NONE
                            } else {
                                i - l
                            }
                        } else if i + l > self.s.len() {
                            NONE
                        } else {
                            i
                        };
                        let same = |a: usize, b: usize| {
                            let mut k = 0;
                            while k < l {
                                let (Some((x, n)), Some((y, m))) = (self.get(a + k), self.get(b + k)) else {
                                    return false;
                                };
                                if x != y && !(ic && canon(x, self.uni) == canon(y, self.uni)) {
                                    return false;
                                }
                                k += (n - a - k).min(m - b - k);
                            }
                            true
                        };
                        if st != NONE && same(a, st) {
                            i = if bk { st } else { st + l };
                            pc += 1;
                        } else {
                            ok = false;
                        }
                    } else {
                        pc += 1;
                    }
                }
                Op::Zero(r) => {
                    let o = self.regs[*r as usize];
                    self.st.push(Bt::Reg(*r, o));
                    self.regs[*r as usize] = 0;
                    pc += 1;
                }
                Op::Loop { reg, min, max, greedy, body } => {
                    let n = self.regs[*reg as usize];
                    let inc = |m: &mut Self| {
                        m.st.push(Bt::Reg(*reg, n));
                        m.regs[*reg as usize] = n + 1;
                    };
                    if n < *min as usize {
                        inc(self);
                        pc = *body as usize;
                    } else if n >= *max as usize {
                        pc += 1;
                    } else if *greedy {
                        self.st.push(Bt::Pc(pc as u32 + 1, i));
                        inc(self);
                        pc = *body as usize;
                    } else {
                        // Lazy: exit first; on failure re-enter through a pseudo state.
                        inc(self);
                        self.st.push(Bt::Pc(*body, i));
                        self.st.push(Bt::Reg(*reg, n + 1));
                        self.regs[*reg as usize] = n;
                        pc += 1;
                    }
                }
                Op::Mark(r) => {
                    let o = self.regs[*r as usize];
                    self.st.push(Bt::Reg(*r, o));
                    self.regs[*r as usize] = i;
                    pc += 1;
                }
                Op::CkEmpty(r) => {
                    let (m, c) = ((*r & 0xFFFF) as usize, (*r >> 16) as usize);
                    let forced =
                        c > 0 && matches!(ops[pc + 1], Op::Loop { min, .. } if self.regs[c - 1] <= min as usize);
                    if self.regs[m] == i && !forced {
                        ok = false;
                    } else {
                        pc += 1;
                    }
                }
                Op::Look { neg, end, .. } => {
                    let saved = self.caps.clone();
                    let depth = self.st.len();
                    let r = self.run(pc + 1, i)?;
                    // Lookarounds are atomic: drop their backtrack states.
                    self.st.truncate(depth);
                    if r.is_some() == *neg {
                        self.caps = saved;
                        ok = false;
                    } else {
                        if *neg {
                            self.caps = saved;
                        } else {
                            for g in 0..saved.len() {
                                if self.caps[g] != saved[g] {
                                    self.st.push(Bt::Cap(g as u32, saved[g]));
                                }
                            }
                        }
                        pc = *end as usize;
                    }
                }
                Op::Run { set, min, max, icase } => {
                    let lim = if *max == u32::MAX { self.s.len() } else { (i + *max as usize).min(self.s.len()) };
                    let mut j = i;
                    while j < lim && self.set(*set, self.s.at(j) as u32, *icase) {
                        j += 1;
                    }
                    if j < i + *min as usize {
                        ok = false;
                    } else {
                        pc += 1;
                        if j > i + *min as usize {
                            self.st.push(Bt::Run(pc as u32, i + *min as usize, j));
                        }
                        i = j;
                    }
                }
                Op::Match => {
                    if base == 0 {
                        return Ok(Some(i));
                    }
                    return Ok(Some(i));
                }
            }
            if ok {
                continue;
            }
            loop {
                match self.st.pop().unwrap() {
                    Bt::Pc(p, at) => {
                        pc = p as usize;
                        i = at;
                        break;
                    }
                    Bt::Cap(c, v) => self.caps[c as usize] = v,
                    Bt::Reg(r, v) => self.regs[r as usize] = v,
                    Bt::Run(p, lo, cur) => {
                        let mut c = cur - 1;
                        // Skip positions where the next literal cannot match.
                        if let Op::Char(x) = &ops[p as usize] {
                            while c > lo && self.s.at(c) as u32 != *x {
                                c -= 1;
                            }
                        }
                        if c > lo {
                            self.st.push(Bt::Run(p, lo, c));
                        }
                        pc = p as usize;
                        i = c;
                        break;
                    }
                    Bt::Stop => return Ok(None),
                }
            }
        }
    }
}
