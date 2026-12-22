//! HTML tokenizer and tree builder.
//!
//! Follows the structure of the WHATWG algorithm (insertion modes, implied
//! end tags, active formatting elements, foster parenting) in a condensed form.
use crate::dom::*;

#[derive(Clone, Debug)]
struct Tag {
    name: Name,
    attrs: Vec<(Name, Box<str>)>,
    end: bool,
    selfc: bool,
}
enum Tok {
    Tag(Tag),
    Text(String),
    Comment(String),
    Doctype(String, String, String),
    Eof,
}
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    AfterHead,
    Body,
    Text,
    Table,
    Caption,
    ColGroup,
    TableBody,
    Row,
    Cell,
    Template,
    AfterBody,
    Frameset,
}

/// What the caller has to do before parsing can go on.
pub enum Step {
    Script(Id),
    Done,
}
pub struct Parser {
    src: String,
    pos: usize,
    mode: Mode,
    orig: Mode,
    open: Vec<Id>,
    fmt: Vec<Option<Id>>,
    head: Id,
    form: Id,
    raw: Option<&'static str>,
    foster: bool,
    skip_nl: bool,
    tmodes: Vec<Mode>,
    /// Fragment parsing: the context element.
    ctx: Id,
    root: Id,
    scripting: bool,
}

fn special(t: &str) -> bool {
    matches!(
        t,
        "address"
            | "applet"
            | "area"
            | "article"
            | "aside"
            | "base"
            | "basefont"
            | "bgsound"
            | "blockquote"
            | "body"
            | "br"
            | "button"
            | "caption"
            | "center"
            | "col"
            | "colgroup"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "embed"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "frame"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "iframe"
            | "img"
            | "input"
            | "li"
            | "link"
            | "listing"
            | "main"
            | "marquee"
            | "menu"
            | "meta"
            | "nav"
            | "noembed"
            | "noframes"
            | "noscript"
            | "object"
            | "ol"
            | "p"
            | "param"
            | "plaintext"
            | "pre"
            | "script"
            | "search"
            | "section"
            | "select"
            | "source"
            | "style"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "template"
            | "textarea"
            | "tfoot"
            | "th"
            | "thead"
            | "title"
            | "tr"
            | "track"
            | "ul"
            | "wbr"
            | "xmp"
    )
}
fn formatting(t: &str) -> bool {
    matches!(
        t,
        "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small" | "strike" | "strong" | "tt" | "u"
    )
}
fn blockish(t: &str) -> bool {
    matches!(
        t,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "center"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "header"
            | "hgroup"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "search"
            | "section"
            | "summary"
            | "ul"
            | "pre"
            | "listing"
            | "form"
    )
}

/// Named references that occur in practice, sorted for binary search.
static ENTITIES: &str = "AElig Æ Aacute Á Acirc Â Agrave À Alpha Α Aring Å Atilde Ã Auml Ä Beta Β Ccedil Ç Chi Χ Dagger ‡ Delta Δ ETH Ð Eacute É Ecirc Ê Egrave È Epsilon Ε Eta Η Euml Ë Gamma Γ Iacute Í Icirc Î Igrave Ì Iota Ι Iuml Ï Kappa Κ Lambda Λ Mu Μ Ntilde Ñ Nu Ν OElig Œ Oacute Ó Ocirc Ô Ograve Ò Omega Ω Omicron Ο Oslash Ø Otilde Õ Ouml Ö Phi Φ Pi Π Prime ″ Psi Ψ Rho Ρ Scaron Š Sigma Σ THORN Þ Tau Τ Theta Θ Uacute Ú Ucirc Û Ugrave Ù Upsilon Υ Uuml Ü Xi Ξ Yacute Ý Yuml Ÿ Zeta Ζ aacute á acirc â acute ´ aelig æ agrave à alefsym ℵ alpha α and ∧ ang ∠ approx ≈ aring å ast * asymp ≈ atilde ã auml ä bdquo „ beta β brvbar ¦ bull • bullet • cap ∩ ccedil ç cedil ¸ cent ¢ check ✓ checkmark ✓ chi χ circ ˆ clubs ♣ colon : comma , commat @ cong ≅ copy © crarr ↵ cross ✗ cup ∪ curren ¤ dArr ⇓ dagger † darr ↓ deg ° delta δ diams ♦ divide ÷ dollar $ eacute é ecirc ê egrave è empty ∅ epsilon ε equals = equiv ≡ eta η eth ð euml ë euro € excl ! exist ∃ fnof ƒ forall ∀ frac12 ½ frac14 ¼ frac34 ¾ frasl ⁄ gamma γ ge ≥ hArr ⇔ half ½ harr ↔ hearts ♥ hellip … horbar ― iacute í icirc î iexcl ¡ igrave ì image ℑ infin ∞ int ∫ iota ι iquest ¿ isin ∈ iuml ï kappa κ lArr ⇐ lambda λ lang ⟨ laquo « larr ← lbrace { lbrack [ lceil ⌈ lcub { ldquo “ le ≤ lfloor ⌊ lowast ∗ lowbar _ loz ◊ lpar ( lsaquo ‹ lsqb [ lsquo ‘ macr ¯ male ♂ mdash — micro µ middot · minus − mldr … mu μ nabla ∇ ndash – ne ≠ ni ∋ not ¬ notin ∉ nsub ⊄ ntilde ñ nu ν num # oacute ó ocirc ô oelig œ ograve ò oline ‾ omega ω omicron ο oplus ⊕ or ∨ ordf ª ordm º oslash ø otilde õ otimes ⊗ ouml ö para ¶ part ∂ percnt % period . permil ‰ perp ⊥ phi φ phone ☎ pi π piv ϖ plus + plusmn ± pound £ prime ′ prod ∏ prop ∝ psi ψ quest ? rArr ⇒ radic √ rang ⟩ raquo » rarr → rbrace } rbrack ] rceil ⌉ rcub } rdquo ” real ℜ reg ® rfloor ⌋ rho ρ rpar ) rsaquo › rsqb ] rsquo ’ sbquo ‚ scaron š sdot ⋅ sect § semi ; sigma σ sigmaf ς sim ∼ sol / spades ♠ star ☆ starf ★ sub ⊂ sube ⊆ sum ∑ sup ⊃ sup1 ¹ sup2 ² sup3 ³ supe ⊇ szlig ß tau τ there4 ∴ theta θ thetasym ϑ thorn þ tilde ˜ times × trade ™ uArr ⇑ uacute ú uarr ↑ ucirc û ugrave ù uml ¨ upsih ϒ upsilon υ uuml ü vellip ⋮ verbar | weierp ℘ xi ξ yacute ý yen ¥ yuml ÿ zeta ζ";
fn entity(n: &str) -> Option<&'static str> {
    match n {
        "amp" | "AMP" => return Some("&"),
        "lt" | "LT" => return Some("<"),
        "gt" | "GT" => return Some(">"),
        "quot" | "QUOT" => return Some("\""),
        "apos" => return Some("'"),
        "nbsp" => return Some("\u{a0}"),
        "shy" => return Some("\u{ad}"),
        "ensp" => return Some("\u{2002}"),
        "emsp" => return Some("\u{2003}"),
        "thinsp" => return Some("\u{2009}"),
        "zwnj" => return Some("\u{200c}"),
        "zwj" => return Some("\u{200d}"),
        "lrm" => return Some("\u{200e}"),
        "rlm" => return Some("\u{200f}"),
        "Tab" => return Some("\t"),
        "NewLine" => return Some("\n"),
        "hairsp" => return Some("\u{200a}"),
        "numsp" => return Some("\u{2007}"),
        "ZeroWidthSpace" => return Some("\u{200b}"),
        "NoBreak" => return Some("\u{2060}"),
        "COPY" => return Some("©"),
        "REG" => return Some("®"),
        _ => {}
    }
    let mut it = ENTITIES.split(' ');
    while let (Some(k), Some(v)) = (it.next(), it.next()) {
        if k == n {
            return Some(v);
        }
    }
    None
}
/// Expands character references.
pub fn decode(s: &str, attr: bool) -> String {
    if !s.contains('&') {
        return s.into();
    }
    let mut o = String::with_capacity(s.len());
    let mut r = s;
    while let Some(i) = r.find('&') {
        o.push_str(&r[..i]);
        r = &r[i..];
        let b = r.as_bytes();
        if b.get(1) == Some(&b'#') {
            let hex = matches!(b.get(2), Some(b'x' | b'X'));
            let st = if hex { 3 } else { 2 };
            let e = b[st.min(b.len())..]
                .iter()
                .position(|c| if hex { !c.is_ascii_hexdigit() } else { !c.is_ascii_digit() })
                .map_or(b.len(), |p| p + st);
            if e > st {
                let c = u32::from_str_radix(&r[st..e], if hex { 16 } else { 10 }).unwrap_or(0x110000);
                const W: [u16; 32] = [
                    0x20AC, 0x81, 0x201A, 0x192, 0x201E, 0x2026, 0x2020, 0x2021, 0x2C6, 0x2030, 0x160, 0x2039, 0x152,
                    0x8D, 0x17D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x2DC, 0x2122,
                    0x161, 0x203A, 0x153, 0x9D, 0x17E, 0x178,
                ];
                let c = if (128..160).contains(&c) { W[c as usize - 128] as u32 } else { c };
                o.push(if c == 0 { '\u{fffd}' } else { char::from_u32(c).unwrap_or('\u{fffd}') });
                r = &r[e + (b.get(e) == Some(&b';')) as usize..];
                continue;
            }
        } else {
            let e = b[1..].iter().position(|c| !c.is_ascii_alphanumeric()).map_or(b.len(), |p| p + 1);
            let semi = b.get(e) == Some(&b';');
            if semi {
                if let Some(v) = entity(&r[1..e]) {
                    o.push_str(v);
                    r = &r[e + 1..];
                    continue;
                }
            }
            // Legacy references work without a semicolon.
            let mut k = e.min(9);
            let mut hit = false;
            while k > 2 {
                let n = &r[1..k];
                if matches!(
                    n,
                    "amp"
                        | "lt"
                        | "gt"
                        | "quot"
                        | "nbsp"
                        | "copy"
                        | "reg"
                        | "AMP"
                        | "LT"
                        | "GT"
                        | "shy"
                        | "yen"
                        | "cent"
                        | "pound"
                        | "sect"
                        | "para"
                        | "middot"
                        | "laquo"
                        | "raquo"
                        | "times"
                        | "divide"
                        | "deg"
                        | "eacute"
                        | "egrave"
                        | "agrave"
                        | "ccedil"
                        | "uuml"
                        | "ouml"
                        | "auml"
                        | "szlig"
                        | "ntilde"
                ) && !(attr && (b.get(k) == Some(&b'=') || b.get(k).is_some_and(|c| c.is_ascii_alphanumeric())))
                {
                    o.push_str(entity(n).unwrap());
                    r = &r[k..];
                    hit = true;
                    break;
                }
                k -= 1;
            }
            if hit {
                continue;
            }
        }
        o.push('&');
        r = &r[1..];
    }
    o.push_str(r);
    o
}

impl Parser {
    pub fn new(src: String, scripting: bool) -> Parser {
        let mut src = src;
        if src.contains('\r') {
            src = src.replace("\r\n", "\n").replace('\r', "\n");
        }
        Parser {
            src,
            pos: 0,
            mode: Mode::Initial,
            orig: Mode::Body,
            open: vec![],
            fmt: vec![],
            head: 0,
            form: 0,
            raw: None,
            foster: false,
            skip_nl: false,
            tmodes: vec![],
            ctx: 0,
            root: DOC,
            scripting,
        }
    }
    /// document.write: text goes in front of the unparsed input.
    pub fn write(&mut self, s: &str) {
        self.src.insert_str(self.pos, s);
    }
    pub fn append_input(&mut self, s: &str) {
        if self.pos > 1 << 16 {
            self.src.drain(..self.pos);
            self.pos = 0;
        }
        self.src.push_str(s);
    }

    // ---- tokenizer ----
    fn next(&mut self, d: &Dom) -> Tok {
        if let Some(t) = self.raw {
            // Raw text up to the matching end tag.
            let r = &self.src[self.pos..];
            let b = r.as_bytes();
            let mut i = 0;
            let mut end = None;
            let mut esc = false;
            while i < b.len() {
                if t == "script" {
                    if r[i..].starts_with("<!--") {
                        esc = true;
                    } else if r[i..].starts_with("-->") {
                        esc = false;
                    }
                    if esc && b[i] == b'<' && r[i..].get(..7).is_some_and(|s| s.eq_ignore_ascii_case("<script")) {
                        if let Some(e) = r[i + 7..].to_ascii_lowercase().find("</script") {
                            i += 7 + e + 8;
                            continue;
                        }
                    }
                }
                if b[i] == b'<'
                    && b.get(i + 1) == Some(&b'/')
                    && r.get(i + 2..i + 2 + t.len()).is_some_and(|s| s.eq_ignore_ascii_case(t))
                    && matches!(b.get(i + 2 + t.len()), None | Some(b' ' | b'\t' | b'\n' | b'/' | b'>'))
                {
                    end = Some(i);
                    break;
                }
                i += 1;
                while i < b.len() && !r.is_char_boundary(i) {
                    i += 1;
                }
            }
            let e = end.unwrap_or(b.len());
            if e > 0 {
                let s = &r[..e];
                let s = if matches!(t, "textarea" | "title") { decode(s, false) } else { s.into() };
                self.pos += e;
                return Tok::Text(s);
            }
            self.raw = None;
            if end.is_none() {
                return Tok::Eof;
            }
        }
        let r = &self.src[self.pos..];
        let b = r.as_bytes();
        if b.is_empty() {
            return Tok::Eof;
        }
        if b[0] != b'<' || b.len() < 2 || !(b[1].is_ascii_alphabetic() || matches!(b[1], b'/' | b'!' | b'?')) {
            let e = b[1..].iter().position(|&c| c == b'<').map_or(b.len(), |i| i + 1);
            let t = decode(&r[..e], false);
            self.pos += e;
            return Tok::Text(if t.contains('\0') { t.replace('\0', "") } else { t });
        }
        if b[1] == b'!' || b[1] == b'?' || b[1] == b'/' && !b.get(2).is_some_and(|c| c.is_ascii_alphabetic()) {
            if let Some(x) = r.strip_prefix("<!--") {
                if x.starts_with('>') || x.starts_with("->") {
                    self.pos += r.find('>').unwrap() + 1;
                    return Tok::Comment(String::new());
                }
                let (e, l) = match (x.find("-->"), x.find("--!>")) {
                    (Some(a), Some(b)) if b < a => (b, 4),
                    (Some(a), _) => (a, 3),
                    (None, Some(b)) => (b, 4),
                    _ => (x.len(), 0),
                };
                let c = x[..e].to_string();
                self.pos += 4 + e + l;
                return Tok::Comment(c);
            }
            if r.get(..9).is_some_and(|s| s.eq_ignore_ascii_case("<!doctype")) {
                let e = r.find('>').unwrap_or(r.len());
                let x = r[9..e].trim();
                let n = x.split_ascii_whitespace().next().unwrap_or("").to_ascii_lowercase();
                let q: Vec<&str> = x.split(['"', '\'']).collect();
                let sys = x.to_ascii_lowercase().contains("system") && !x.to_ascii_lowercase().contains("public");
                let (p, s) = if sys {
                    ("", *q.get(1).unwrap_or(&""))
                } else {
                    (*q.get(1).unwrap_or(&""), *q.get(3).unwrap_or(&""))
                };
                let t = Tok::Doctype(n, p.into(), s.into());
                self.pos += (e + 1).min(r.len());
                return t;
            }
            if r.starts_with("<![CDATA[")
                && self.open.last().is_some_and(|o| d.elem(*o).is_some_and(|e| e.ns != Ns::Html))
            {
                let e = r.find("]]>").unwrap_or(r.len());
                let t = r[9.min(e)..e].to_string();
                self.pos += (e + 3).min(r.len());
                return Tok::Text(t);
            }
            let e = r.find('>').unwrap_or(r.len());
            let c = r[if b[1] == b'?' { 1 } else { 2 }..e.max(2)].to_string();
            self.pos += (e + 1).min(r.len());
            return Tok::Comment(c);
        }
        let end = b[1] == b'/';
        let mut i = 1 + end as usize;
        let st = i;
        while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c' | b'/' | b'>') {
            i += 1;
        }
        let name = Name::new(&r[st..i].to_ascii_lowercase());
        let mut t = Tag { name, attrs: vec![], end, selfc: false };
        loop {
            while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c' | b'/') {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'>') {
                    t.selfc = true;
                }
                i += 1;
            }
            if i >= b.len() {
                self.pos = self.src.len();
                return Tok::Eof;
            }
            if b[i] == b'>' {
                i += 1;
                break;
            }
            let st = i;
            i += 1;
            while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c' | b'/' | b'>' | b'=') {
                i += 1;
            }
            let n = Name::new(&r[st..i].to_ascii_lowercase());
            while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c') {
                i += 1;
            }
            let mut v = String::new();
            if b.get(i) == Some(&b'=') {
                i += 1;
                while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c') {
                    i += 1;
                }
                match b.get(i) {
                    Some(q @ (b'"' | b'\'')) => {
                        let e = b[i + 1..].iter().position(|c| c == q).map_or(b.len(), |p| p + i + 1);
                        v = decode(&r[i + 1..e], true);
                        i = (e + 1).min(b.len());
                    }
                    Some(b'>') | None => {}
                    _ => {
                        let st = i;
                        while i < b.len() && !matches!(b[i], b' ' | b'\t' | b'\n' | b'\x0c' | b'>') {
                            i += 1;
                        }
                        v = decode(&r[st..i], true);
                    }
                }
            }
            if !t.attrs.iter().any(|a| a.0 == n) {
                t.attrs.push((n, v.into()));
            }
        }
        self.pos += i;
        t.attrs.shrink_to_fit();
        Tok::Tag(t)
    }

    // ---- tree construction ----
    /// Parses until a script must run or the input ends.
    pub fn run(&mut self, d: &mut Dom) -> Step {
        loop {
            let t = self.next(d);
            let eof = matches!(t, Tok::Eof);
            if let Some(s) = self.token(d, t) {
                return Step::Script(s);
            }
            if eof {
                self.finish(d);
                return Step::Done;
            }
        }
    }
    /// Like `run`, but stops at the end of the available input without
    /// closing the document. Used for `document.open` streams.
    pub fn run_partial(&mut self, d: &mut Dom) -> Step {
        while self.pos < self.src.len() {
            let t = self.next(d);
            if let Tok::Eof = t {
                break;
            }
            if let Some(s) = self.token(d, t) {
                return Step::Script(s);
            }
        }
        Step::Done
    }
    fn finish(&mut self, d: &mut Dom) {
        if self.ctx == 0 {
            if d.html() == 0 {
                self.html_el(d, vec![]);
            }
            if d.head() == 0 {
                let h = d.create("head");
                let r = d.html();
                let f = d.n(r).first;
                d.insert(r, h, f);
            }
            if d.body() == 0 {
                let b = d.create("body");
                let r = d.html();
                d.append(r, b);
            }
        }
        self.open.clear();
    }
    fn html_el(&mut self, d: &mut Dom, a: Vec<(Name, Box<str>)>) {
        let h = d.create_ns(Name::new("html"), Ns::Html, a);
        d.append(self.root, h);
        self.open.push(h);
        self.mode = Mode::BeforeHead;
    }
    fn cur(&self) -> Id {
        *self.open.last().unwrap_or(&self.root)
    }
    fn place(&self, d: &Dom) -> (Id, Id) {
        let c = self.cur();
        if self.foster && matches!(d.tag(c), "table" | "tbody" | "tfoot" | "thead" | "tr") {
            if let Some(i) = self.open.iter().rposition(|o| d.is_html(*o, "table")) {
                let t = self.open[i];
                let p = d.n(t).parent;
                if p != 0 {
                    return (p, t);
                }
                return (if i > 0 { self.open[i - 1] } else { self.root }, 0);
            }
        }
        (d.ex(c).map_or(c, |x| if x.content != 0 { x.content } else { c }), 0)
    }
    fn insert_el(&mut self, d: &mut Dom, t: Tag, ns: Ns) -> Id {
        let e = d.create_ns(t.name, ns, t.attrs);
        let (p, b) = self.place(d);
        d.insert(p, e, b);
        self.open.push(e);
        e
    }
    fn insert_text(&mut self, d: &mut Dom, s: &str) {
        if s.is_empty() {
            return;
        }
        let (p, b) = self.place(d);
        if p == DOC {
            return;
        }
        let prev = if b != 0 { d.n(b).prev } else { d.n(p).last };
        if prev != 0 {
            if let Data::Text(t) = &mut d.m(prev).data {
                t.push_str(s);
                d.version += 1;
                return;
            }
        }
        let n = d.text(s);
        d.insert(p, n, b);
    }
    fn has(&self, d: &Dom, t: &[&str], stop: &[&str]) -> bool {
        for o in self.open.iter().rev() {
            let g = d.tag(*o);
            let h = d.elem(*o).is_some_and(|e| e.ns == Ns::Html);
            if h && t.contains(&g) {
                return true;
            }
            if h && (matches!(
                g,
                "applet" | "caption" | "html" | "table" | "td" | "th" | "marquee" | "object" | "template"
            ) || stop.contains(&g))
                || !h && matches!(g, "foreignObject" | "desc" | "title" | "mi" | "mo" | "mn" | "ms" | "mtext")
            {
                return false;
            }
        }
        false
    }
    fn scope(&self, d: &Dom, t: &str) -> bool {
        self.has(d, &[t], &[])
    }
    fn table_scope(&self, d: &Dom, t: &[&str]) -> bool {
        for o in self.open.iter().rev() {
            let g = d.tag(*o);
            if t.contains(&g) {
                return true;
            }
            if matches!(g, "html" | "table" | "template") {
                return false;
            }
        }
        false
    }
    fn imply(&mut self, d: &Dom, except: &str) {
        while matches!(d.tag(self.cur()), "dd" | "dt" | "li" | "optgroup" | "option" | "p" | "rb" | "rp" | "rt" | "rtc")
            && d.tag(self.cur()) != except
        {
            self.open.pop();
        }
    }
    fn pop_to(&mut self, d: &Dom, t: &[&str]) {
        while let Some(o) = self.open.pop() {
            if d.elem(o).is_some_and(|e| e.ns == Ns::Html) && t.contains(&d.tag(o)) {
                break;
            }
        }
    }
    fn close_p(&mut self, d: &Dom) {
        if self.has(d, &["p"], &["button"]) {
            self.imply(d, "p");
            self.pop_to(d, &["p"]);
        }
    }
    fn clear_fmt(&mut self) {
        while let Some(x) = self.fmt.pop() {
            if x.is_none() {
                break;
            }
        }
    }
    fn reconstruct(&mut self, d: &mut Dom) {
        let Some(mut i) = self.fmt.len().checked_sub(1) else { return };
        if self.fmt[i].is_none_or(|e| self.open.contains(&e)) {
            return;
        }
        while i > 0 && self.fmt[i - 1].is_some_and(|e| !self.open.contains(&e)) {
            i -= 1;
        }
        while i < self.fmt.len() {
            let e = self.fmt[i].unwrap();
            let n = d.clone_node(e, false);
            let (p, b) = self.place(d);
            d.insert(p, n, b);
            self.open.push(n);
            self.fmt[i] = Some(n);
            i += 1;
        }
    }
    /// The adoption agency algorithm.
    fn adopt(&mut self, d: &mut Dom, t: &'static str) {
        let c = self.cur();
        if d.is_html(c, t) && !self.fmt.contains(&Some(c)) {
            self.open.pop();
            return;
        }
        for _ in 0..8 {
            let Some(fi) =
                self.fmt.iter().rposition(|x| x.is_none_or(|e| d.is_html(e, t))).filter(|i| self.fmt[*i].is_some())
            else {
                return self.any_end(d, t);
            };
            let fe = self.fmt[fi].unwrap();
            let Some(si) = self.open.iter().position(|o| *o == fe) else {
                self.fmt.remove(fi);
                return;
            };
            if !self.has(d, &[t], &[]) {
                return;
            }
            let Some(bi) = (si + 1..self.open.len()).find(|i| {
                special(d.tag(self.open[*i]))
                    || d.elem(self.open[*i])
                        .is_some_and(|e| e.ns != Ns::Html && matches!(e.tag.s(), "foreignObject" | "desc" | "title"))
            }) else {
                self.open.truncate(si);
                self.fmt.remove(fi);
                return;
            };
            let fb = self.open[bi];
            let anc = self.open[si - 1];
            let mut mark = fi;
            let mut last = fb;
            let mut i = bi;
            let mut n = 0;
            loop {
                n += 1;
                i -= 1;
                let mut node = self.open[i];
                if node == fe {
                    break;
                }
                let mut pos = self.fmt.iter().position(|x| *x == Some(node));
                if n > 3 {
                    if let Some(p) = pos {
                        self.fmt.remove(p);
                        if p < mark {
                            mark -= 1;
                        }
                        pos = None;
                    }
                }
                let Some(p) = pos else {
                    self.open.remove(i);
                    continue;
                };
                let k = d.clone_node(node, false);
                self.fmt[p] = Some(k);
                self.open[i] = k;
                node = k;
                if last == fb {
                    mark = p + 1;
                }
                d.append(node, last);
                last = node;
            }
            if matches!(d.tag(anc), "table" | "tbody" | "tfoot" | "thead" | "tr") {
                let f = std::mem::replace(&mut self.foster, true);
                let sv = std::mem::take(&mut self.open);
                self.open = sv[..si].to_vec();
                let (p, b) = self.place(d);
                self.open = sv;
                self.foster = f;
                d.insert(p, last, b);
            } else {
                let c = d.ex(anc).map_or(anc, |x| if x.content != 0 { x.content } else { anc });
                d.append(c, last);
            }
            let k = d.clone_node(fe, false);
            for x in d.kids(fb).collect::<Vec<_>>() {
                d.append(k, x);
            }
            d.append(fb, k);
            let fi = self.fmt.iter().position(|x| *x == Some(fe)).unwrap();
            self.fmt.remove(fi);
            if fi < mark {
                mark -= 1;
            }
            self.fmt.insert(mark.min(self.fmt.len()), Some(k));
            self.open.retain(|o| *o != fe);
            let b = self.open.iter().position(|o| *o == fb).unwrap();
            self.open.insert(b + 1, k);
        }
    }
    fn any_end(&mut self, d: &Dom, t: &str) {
        for i in (0..self.open.len()).rev() {
            let o = self.open[i];
            if d.tag(o) == t {
                self.imply(d, t);
                self.open.truncate(i);
                return;
            }
            if special(d.tag(o)) {
                return;
            }
        }
    }
    fn push_fmt(&mut self, d: &Dom, e: Id) {
        let same: Vec<usize> = self
            .fmt
            .iter()
            .enumerate()
            .rev()
            .take_while(|x| x.1.is_some())
            .filter(|x| {
                let (a, b) = (d.elem(x.1.unwrap()).unwrap(), d.elem(e).unwrap());
                a.tag == b.tag && a.attrs == b.attrs
            })
            .map(|x| x.0)
            .collect();
        if same.len() >= 3 {
            self.fmt.remove(same[same.len() - 1]);
        }
        self.fmt.push(Some(e));
    }
    fn reset_mode(&mut self, d: &Dom) {
        for i in (0..self.open.len()).rev() {
            let (o, last) = (self.open[i], i == 0);
            let t = if last && self.ctx != 0 { d.tag(self.ctx) } else { d.tag(o) };
            self.mode = match t {
                "td" | "th" if !last => Mode::Cell,
                "tr" => Mode::Row,
                "tbody" | "thead" | "tfoot" => Mode::TableBody,
                "caption" => Mode::Caption,
                "colgroup" => Mode::ColGroup,
                "table" => Mode::Table,
                "template" => *self.tmodes.last().unwrap_or(&Mode::Body),
                "head" if !last => Mode::InHead,
                "body" => Mode::Body,
                "frameset" => Mode::Frameset,
                "html" => {
                    if self.head == 0 && self.ctx == 0 {
                        Mode::BeforeHead
                    } else if self.ctx != 0 {
                        Mode::Body
                    } else {
                        Mode::AfterHead
                    }
                }
                _ => {
                    if last {
                        Mode::Body
                    } else {
                        continue;
                    }
                }
            };
            return;
        }
        self.mode = Mode::Body;
    }
    fn raw_el(&mut self, d: &mut Dom, t: Tag) {
        let n = t.name.s();
        self.insert_el(d, t, Ns::Html);
        self.raw = Some(n);
        self.orig = self.mode;
        self.mode = Mode::Text;
        self.skip_nl = n == "textarea";
    }
    /// Processes one token. Returns a script element that is ready to run.
    fn token(&mut self, d: &mut Dom, t: Tok) -> Option<Id> {
        let mut t = t;
        if self.skip_nl {
            if let Tok::Text(s) = &mut t {
                if s.starts_with('\n') {
                    s.remove(0);
                }
            }
            if !matches!(t, Tok::Eof) {
                self.skip_nl = false;
            }
        }
        // Foreign content.
        let c = self.cur();
        if let Some(e) = d.elem(c) {
            if e.ns != Ns::Html && !matches!(t, Tok::Eof) {
                let integ = matches!(e.tag.s(), "foreignObject" | "desc" | "title") && e.ns == Ns::Svg
                    || e.ns == Ns::Math && matches!(e.tag.s(), "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml");
                let html = match &t {
                    Tok::Tag(g) => integ && (!g.end),
                    Tok::Text(_) => integ,
                    _ => false,
                };
                if !html {
                    return self.foreign(d, t, e.ns);
                }
            }
        }
        match self.mode {
            Mode::Initial => match t {
                Tok::Text(s) if s.trim_ascii().is_empty() => None,
                Tok::Comment(c) => {
                    let n = d.alloc(Data::Comment(c));
                    d.append(DOC, n);
                    None
                }
                Tok::Doctype(n, p, s) => {
                    let lp = p.to_ascii_lowercase();
                    d.quirks = n != "html"
                        || lp.starts_with("-//w3c//dtd html 3")
                        || lp.starts_with("-//ietf//")
                        || lp.starts_with("-//w3c//dtd html 4.0 transitional")
                        || lp.starts_with("-//w3c//dtd html 4.01 transitional") && s.is_empty()
                        || lp.starts_with("html");
                    let x = d.alloc(Data::Doctype(Box::new((n, p, s))));
                    d.append(DOC, x);
                    self.mode = Mode::BeforeHtml;
                    None
                }
                t => {
                    d.quirks = true;
                    self.mode = Mode::BeforeHtml;
                    self.token(d, t)
                }
            },
            Mode::BeforeHtml => match t {
                Tok::Text(s) if s.trim_ascii().is_empty() => None,
                Tok::Comment(c) => {
                    let n = d.alloc(Data::Comment(c));
                    d.append(DOC, n);
                    None
                }
                Tok::Doctype(..) => None,
                Tok::Tag(g) if !g.end && g.name.s() == "html" => {
                    self.html_el(d, g.attrs);
                    None
                }
                Tok::Tag(g) if g.end && !matches!(g.name.s(), "head" | "body" | "html" | "br") => None,
                t => {
                    self.html_el(d, vec![]);
                    self.token(d, t)
                }
            },
            Mode::BeforeHead => match t {
                Tok::Text(s) if s.trim_ascii().is_empty() => None,
                Tok::Comment(c) => self.comment(d, c),
                Tok::Doctype(..) => None,
                Tok::Tag(g) if !g.end && g.name.s() == "html" => self.body(d, Tok::Tag(g)),
                Tok::Tag(g) if !g.end && g.name.s() == "head" => {
                    self.head = self.insert_el(d, g, Ns::Html);
                    self.mode = Mode::InHead;
                    None
                }
                Tok::Tag(g) if g.end && !matches!(g.name.s(), "head" | "body" | "html" | "br") => None,
                t => {
                    self.head = self.insert_el(
                        d,
                        Tag { name: Name::new("head"), attrs: vec![], end: false, selfc: false },
                        Ns::Html,
                    );
                    self.mode = Mode::InHead;
                    self.token(d, t)
                }
            },
            Mode::InHead => match t {
                Tok::Text(s) => {
                    let n = s.len() - s.trim_ascii_start().len();
                    if n > 0 {
                        self.insert_text(d, &s[..n]);
                    }
                    if n < s.len() {
                        self.open.pop();
                        self.mode = Mode::AfterHead;
                        return self.token(d, Tok::Text(s[n..].into()));
                    }
                    None
                }
                Tok::Comment(c) => self.comment(d, c),
                Tok::Doctype(..) => None,
                Tok::Tag(g) => {
                    let n = g.name.s();
                    if !g.end {
                        match n {
                            "html" => return self.body(d, Tok::Tag(g)),
                            "base" | "basefont" | "bgsound" | "link" | "meta" => {
                                self.insert_el(d, g, Ns::Html);
                                self.open.pop();
                                return None;
                            }
                            "title" | "style" | "script" | "noframes" => {
                                self.raw_el(d, g);
                                return None;
                            }
                            "noscript" => {
                                if self.scripting {
                                    self.raw_el(d, g);
                                } else {
                                    self.insert_el(d, g, Ns::Html);
                                }
                                return None;
                            }
                            "template" => {
                                self.insert_el(d, g, Ns::Html);
                                self.fmt.push(None);
                                self.mode = Mode::Template;
                                self.tmodes.push(Mode::Template);
                                return None;
                            }
                            "head" => return None,
                            _ => {}
                        }
                    } else {
                        match n {
                            "head" => {
                                self.open.pop();
                                self.mode = Mode::AfterHead;
                                return None;
                            }
                            "noscript" => {
                                if d.tag(self.cur()) == "noscript" {
                                    self.open.pop();
                                }
                                return None;
                            }
                            "template" => {
                                self.end_template(d);
                                return None;
                            }
                            "body" | "html" | "br" => {}
                            _ => return None,
                        }
                    }
                    if d.tag(self.cur()) == "noscript" {
                        self.open.pop();
                    }
                    self.open.pop();
                    self.mode = Mode::AfterHead;
                    self.token(d, Tok::Tag(g))
                }
                Tok::Eof => {
                    self.open.pop();
                    self.mode = Mode::AfterHead;
                    self.token(d, t)
                }
            },
            Mode::AfterHead => match t {
                Tok::Text(s) => {
                    let n = s.len() - s.trim_ascii_start().len();
                    if n > 0 {
                        self.insert_text(d, &s[..n]);
                    }
                    if n < s.len() {
                        self.start_body(d, vec![]);
                        return self.token(d, Tok::Text(s[n..].into()));
                    }
                    None
                }
                Tok::Comment(c) => self.comment(d, c),
                Tok::Doctype(..) => None,
                Tok::Tag(g) => {
                    match (g.end, g.name.s()) {
                        (false, "html") => return self.body(d, Tok::Tag(g)),
                        (false, "body") => {
                            self.start_body(d, g.attrs);
                            return None;
                        }
                        (false, "frameset") => {
                            self.insert_el(d, g, Ns::Html);
                            self.mode = Mode::Frameset;
                            return None;
                        }
                        (
                            false,
                            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style"
                            | "template" | "title",
                        ) => {
                            let h = self.head;
                            self.open.push(h);
                            let m = self.mode;
                            self.mode = Mode::InHead;
                            let r = self.token(d, Tok::Tag(g));
                            if self.mode == Mode::InHead {
                                self.mode = m;
                            } else if self.mode == Mode::Text {
                                self.orig = m;
                            }
                            self.open.retain(|o| *o != h);
                            return r;
                        }
                        (false, "head") => return None,
                        (true, "template") => {
                            self.end_template(d);
                            return None;
                        }
                        (true, n) if !matches!(n, "body" | "html" | "br") => return None,
                        _ => {}
                    }
                    self.start_body(d, vec![]);
                    self.token(d, Tok::Tag(g))
                }
                Tok::Eof => {
                    self.start_body(d, vec![]);
                    None
                }
            },
            Mode::Text => match t {
                Tok::Text(s) => {
                    self.insert_text(d, &s);
                    None
                }
                Tok::Eof => {
                    self.open.pop();
                    self.mode = self.orig;
                    self.raw = None;
                    self.token(d, t)
                }
                _ => {
                    let e = self.open.pop().unwrap();
                    self.mode = self.orig;
                    self.raw = None;
                    if d.tag(e) == "script" {
                        Some(e)
                    } else {
                        None
                    }
                }
            },
            Mode::Body | Mode::AfterBody => self.body(d, t),
            Mode::Frameset => {
                if let Tok::Tag(g) = t {
                    match (g.end, g.name.s()) {
                        (false, "frameset") => {
                            self.insert_el(d, g, Ns::Html);
                        }
                        (false, "frame") => {
                            self.insert_el(d, g, Ns::Html);
                            self.open.pop();
                        }
                        (true, "frameset") => {
                            if self.open.len() > 1 {
                                self.open.pop();
                            }
                        }
                        (false, "noframes") => self.raw_el(d, g),
                        _ => {}
                    }
                }
                None
            }
            Mode::Template => match &t {
                Tok::Tag(g) if !g.end => {
                    let m = match g.name.s() {
                        "caption" | "colgroup" | "tbody" | "tfoot" | "thead" => Mode::Table,
                        "col" => Mode::ColGroup,
                        "tr" => Mode::TableBody,
                        "td" | "th" => Mode::Row,
                        "base" | "link" | "meta" | "noframes" | "script" | "style" | "template" | "title" => {
                            let r = self.in_head(d, t);
                            return r;
                        }
                        _ => Mode::Body,
                    };
                    self.tmodes.pop();
                    self.tmodes.push(m);
                    self.mode = m;
                    self.token(d, t)
                }
                Tok::Tag(g) => {
                    if g.name.s() == "template" {
                        self.end_template(d);
                    }
                    None
                }
                Tok::Eof => {
                    if self.open.iter().any(|o| d.tag(*o) == "template") {
                        self.end_template(d);
                        return self.token(d, t);
                    }
                    None
                }
                _ => self.body(d, t),
            },
            Mode::Table => self.table(d, t),
            Mode::Caption => {
                if let Tok::Tag(g) = &t {
                    let n = g.name.s();
                    if g.end && n == "caption"
                        || g.end && n == "table"
                        || !g.end
                            && matches!(
                                n,
                                "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr"
                            )
                    {
                        if self.table_scope(d, &["caption"]) {
                            self.imply(d, "");
                            self.pop_to(d, &["caption"]);
                            self.clear_fmt();
                            self.mode = Mode::Table;
                            if !(g.end && n == "caption") {
                                return self.token(d, t);
                            }
                        }
                        return None;
                    }
                }
                self.body(d, t)
            }
            Mode::ColGroup => match t {
                Tok::Text(s) if s.trim_ascii().is_empty() => {
                    self.insert_text(d, &s);
                    None
                }
                Tok::Comment(c) => self.comment(d, c),
                Tok::Tag(g) if !g.end && g.name.s() == "col" => {
                    self.insert_el(d, g, Ns::Html);
                    self.open.pop();
                    None
                }
                Tok::Tag(g) if g.name.s() == "template" => {
                    if g.end {
                        self.end_template(d);
                        None
                    } else {
                        self.in_head(d, Tok::Tag(g))
                    }
                }
                t => {
                    let endc = matches!(&t, Tok::Tag(g) if g.end && g.name.s() == "colgroup");
                    if d.tag(self.cur()) == "colgroup" {
                        self.open.pop();
                        self.mode = Mode::Table;
                        if endc {
                            return None;
                        }
                        return self.token(d, t);
                    }
                    if let Tok::Eof = t {
                        return self.body(d, t);
                    }
                    None
                }
            },
            Mode::TableBody => {
                if let Tok::Tag(g) = &t {
                    match (g.end, g.name.s()) {
                        (false, "tr") => {
                            self.clear_to(d, &["tbody", "tfoot", "thead"]);
                            let Tok::Tag(g) = t else { unreachable!() };
                            self.insert_el(d, g, Ns::Html);
                            self.mode = Mode::Row;
                            return None;
                        }
                        (false, "th" | "td") => {
                            self.clear_to(d, &["tbody", "tfoot", "thead"]);
                            self.insert_el(
                                d,
                                Tag { name: Name::new("tr"), attrs: vec![], end: false, selfc: false },
                                Ns::Html,
                            );
                            self.mode = Mode::Row;
                            return self.token(d, t);
                        }
                        (true, "tbody" | "tfoot" | "thead") => {
                            if self.table_scope(d, &[g.name.s()]) {
                                self.clear_to(d, &["tbody", "tfoot", "thead"]);
                                self.open.pop();
                                self.mode = Mode::Table;
                            }
                            return None;
                        }
                        (false, "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead") | (true, "table") => {
                            if self.table_scope(d, &["tbody", "tfoot", "thead"]) {
                                self.clear_to(d, &["tbody", "tfoot", "thead"]);
                                self.open.pop();
                                self.mode = Mode::Table;
                                return self.token(d, t);
                            }
                            return None;
                        }
                        (true, "body" | "caption" | "col" | "colgroup" | "html" | "td" | "th" | "tr") => return None,
                        _ => {}
                    }
                }
                self.table(d, t)
            }
            Mode::Row => {
                if let Tok::Tag(g) = &t {
                    match (g.end, g.name.s()) {
                        (false, "th" | "td") => {
                            self.clear_to(d, &["tr"]);
                            let Tok::Tag(g) = t else { unreachable!() };
                            self.insert_el(d, g, Ns::Html);
                            self.mode = Mode::Cell;
                            self.fmt.push(None);
                            return None;
                        }
                        (true, "tr")
                        | (false, "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead" | "tr")
                        | (true, "table" | "tbody" | "tfoot" | "thead") => {
                            if !self.table_scope(d, &["tr"]) {
                                return None;
                            }
                            let again = !(g.end && g.name.s() == "tr");
                            self.clear_to(d, &["tr"]);
                            self.open.pop();
                            self.mode = Mode::TableBody;
                            return if again { self.token(d, t) } else { None };
                        }
                        (true, "body" | "caption" | "col" | "colgroup" | "html" | "td" | "th") => return None,
                        _ => {}
                    }
                }
                self.table(d, t)
            }
            Mode::Cell => {
                if let Tok::Tag(g) = &t {
                    let n = g.name.s();
                    match (g.end, n) {
                        (true, "td" | "th") => {
                            if self.table_scope(d, &[n]) {
                                self.imply(d, "");
                                self.pop_to(d, &[n]);
                                self.clear_fmt();
                                self.mode = Mode::Row;
                            }
                            return None;
                        }
                        (false, "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr")
                        | (true, "table" | "tbody" | "tfoot" | "thead" | "tr") => {
                            if g.end && !self.table_scope(d, &[n]) {
                                return None;
                            }
                            if self.table_scope(d, &["td", "th"]) {
                                self.imply(d, "");
                                self.pop_to(d, &["td", "th"]);
                                self.clear_fmt();
                            }
                            self.mode = Mode::Row;
                            return self.token(d, t);
                        }
                        (true, "body" | "caption" | "col" | "colgroup" | "html") => return None,
                        _ => {}
                    }
                }
                self.body(d, t)
            }
        }
    }
    fn in_head(&mut self, d: &mut Dom, t: Tok) -> Option<Id> {
        let m = self.mode;
        self.mode = Mode::InHead;
        let r = self.token(d, t);
        if self.mode == Mode::InHead {
            self.mode = m;
        } else if self.mode == Mode::Text {
            self.orig = m;
        }
        r
    }
    fn start_body(&mut self, d: &mut Dom, a: Vec<(Name, Box<str>)>) {
        self.insert_el(d, Tag { name: Name::new("body"), attrs: a, end: false, selfc: false }, Ns::Html);
        self.mode = Mode::Body;
    }
    fn end_template(&mut self, d: &Dom) {
        if self.open.iter().any(|o| d.is_html(*o, "template")) {
            self.pop_to(d, &["template"]);
            self.clear_fmt();
            self.tmodes.pop();
            self.reset_mode(d);
        }
    }
    fn comment(&mut self, d: &mut Dom, c: String) -> Option<Id> {
        let n = d.alloc(Data::Comment(c));
        let (p, b) = self.place(d);
        d.insert(p, n, b);
        None
    }
    fn clear_to(&mut self, d: &Dom, t: &[&str]) {
        while self.open.len() > 1
            && !t.contains(&d.tag(self.cur()))
            && !matches!(d.tag(self.cur()), "html" | "template")
        {
            self.open.pop();
        }
    }
    fn table(&mut self, d: &mut Dom, t: Tok) -> Option<Id> {
        match t {
            Tok::Text(s) if s.trim_ascii().is_empty() => {
                self.insert_text(d, &s);
                None
            }
            Tok::Comment(c) => self.comment(d, c),
            Tok::Doctype(..) => None,
            Tok::Tag(g) => {
                let n = g.name.s();
                match (g.end, n) {
                    (false, "caption") => {
                        self.clear_to(d, &["table"]);
                        self.fmt.push(None);
                        self.insert_el(d, g, Ns::Html);
                        self.mode = Mode::Caption;
                        None
                    }
                    (false, "colgroup") => {
                        self.clear_to(d, &["table"]);
                        self.insert_el(d, g, Ns::Html);
                        self.mode = Mode::ColGroup;
                        None
                    }
                    (false, "col") => {
                        self.clear_to(d, &["table"]);
                        self.insert_el(
                            d,
                            Tag { name: Name::new("colgroup"), attrs: vec![], end: false, selfc: false },
                            Ns::Html,
                        );
                        self.mode = Mode::ColGroup;
                        self.token(d, Tok::Tag(g))
                    }
                    (false, "tbody" | "tfoot" | "thead") => {
                        self.clear_to(d, &["table"]);
                        self.insert_el(d, g, Ns::Html);
                        self.mode = Mode::TableBody;
                        None
                    }
                    (false, "td" | "th" | "tr") => {
                        self.clear_to(d, &["table"]);
                        self.insert_el(
                            d,
                            Tag { name: Name::new("tbody"), attrs: vec![], end: false, selfc: false },
                            Ns::Html,
                        );
                        self.mode = Mode::TableBody;
                        self.token(d, Tok::Tag(g))
                    }
                    (false, "table") => {
                        if self.table_scope(d, &["table"]) {
                            self.pop_to(d, &["table"]);
                            self.reset_mode(d);
                            return self.token(d, Tok::Tag(g));
                        }
                        None
                    }
                    (true, "table") => {
                        if self.table_scope(d, &["table"]) {
                            self.pop_to(d, &["table"]);
                            self.reset_mode(d);
                        }
                        None
                    }
                    (
                        true,
                        "body" | "caption" | "col" | "colgroup" | "html" | "tbody" | "td" | "tfoot" | "th" | "thead"
                        | "tr",
                    ) => None,
                    (_, "style" | "script" | "template") => {
                        if g.end {
                            self.end_template(d);
                            None
                        } else {
                            self.in_head(d, Tok::Tag(g))
                        }
                    }
                    (false, "input")
                        if g.attrs.iter().any(|a| a.0.s() == "type" && a.1.eq_ignore_ascii_case("hidden")) =>
                    {
                        self.insert_el(d, g, Ns::Html);
                        self.open.pop();
                        None
                    }
                    (false, "form") => {
                        if self.form == 0 {
                            self.form = self.insert_el(d, g, Ns::Html);
                            self.open.pop();
                        }
                        None
                    }
                    _ => {
                        self.foster = true;
                        let r = self.body(d, Tok::Tag(g));
                        self.foster = false;
                        r
                    }
                }
            }
            t => {
                let e = matches!(t, Tok::Eof);
                self.foster = !e;
                let r = self.body(d, t);
                self.foster = false;
                r
            }
        }
    }
    fn body(&mut self, d: &mut Dom, t: Tok) -> Option<Id> {
        let g = match t {
            Tok::Text(s) => {
                self.reconstruct(d);
                self.insert_text(d, &s);
                return None;
            }
            Tok::Comment(c) => return self.comment(d, c),
            Tok::Doctype(..) | Tok::Eof => return None,
            Tok::Tag(g) => g,
        };
        let n = g.name.s();
        if g.end {
            match n {
                "template" => self.end_template(d),
                "body" | "html" => {
                    if self.scope(d, "body") {
                        self.mode = Mode::AfterBody;
                    }
                }
                "form" => {
                    let f = std::mem::replace(&mut self.form, 0);
                    if self.open.iter().any(|o| d.tag(*o) == "template") {
                        if self.scope(d, "form") {
                            self.imply(d, "");
                            self.pop_to(d, &["form"]);
                        }
                    } else if f != 0 && self.open.contains(&f) {
                        self.imply(d, "");
                        self.open.retain(|o| *o != f);
                    }
                }
                "p" => {
                    if !self.has(d, &["p"], &["button"]) {
                        self.insert_el(d, Tag { name: g.name, attrs: vec![], end: false, selfc: false }, Ns::Html);
                    }
                    self.close_p(d);
                }
                "li" => {
                    if self.has(d, &["li"], &["ol", "ul"]) {
                        self.imply(d, "li");
                        self.pop_to(d, &["li"]);
                    }
                }
                "dd" | "dt" => {
                    if self.scope(d, n) {
                        self.imply(d, n);
                        self.pop_to(d, &[n]);
                    }
                }
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let h = ["h1", "h2", "h3", "h4", "h5", "h6"];
                    if self.has(d, &h, &[]) {
                        self.imply(d, "");
                        self.pop_to(d, &h);
                    }
                }
                "br" => {
                    self.reconstruct(d);
                    self.insert_el(d, Tag { end: false, attrs: vec![], ..g }, Ns::Html);
                    self.open.pop();
                }
                "applet" | "marquee" | "object" => {
                    if self.scope(d, n) {
                        self.imply(d, "");
                        self.pop_to(d, &[n]);
                        self.clear_fmt();
                    }
                }
                _ if formatting(n) => self.adopt(d, n),
                _ if blockish(n) || n == "button" || n == "select" => {
                    if self.scope(d, n) {
                        self.imply(d, "");
                        self.pop_to(d, &[n]);
                    }
                }
                _ => self.any_end(d, n),
            }
            return None;
        }
        match n {
            "html" => {
                let h = d.html();
                for (k, v) in g.attrs {
                    if d.attr_n(h, k).is_none() {
                        d.set_attr(h, k.s(), &v);
                    }
                }
            }
            "body" => {
                let b = d.body();
                if b != 0 && self.ctx == 0 {
                    for (k, v) in g.attrs {
                        if d.attr_n(b, k).is_none() {
                            d.set_attr(b, k.s(), &v);
                        }
                    }
                }
            }
            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style" | "template"
            | "title" => return self.in_head(d, Tok::Tag(g)),
            "head" | "caption" | "col" | "colgroup" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr" | "frame"
            | "frameset" => {}
            "form" => {
                let tpl = self.open.iter().any(|o| d.tag(*o) == "template");
                if self.form != 0 && !tpl {
                    return None;
                }
                self.close_p(d);
                let f = self.insert_el(d, g, Ns::Html);
                if !tpl {
                    self.form = f;
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.close_p(d);
                if matches!(d.tag(self.cur()), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                    self.open.pop();
                }
                self.insert_el(d, g, Ns::Html);
            }
            "pre" | "listing" => {
                self.close_p(d);
                self.insert_el(d, g, Ns::Html);
                self.skip_nl = true;
            }
            "li" | "dd" | "dt" => {
                let set: &[&str] = if n == "li" { &["li"] } else { &["dd", "dt"] };
                for i in (0..self.open.len()).rev() {
                    let t = d.tag(self.open[i]);
                    if set.contains(&t) {
                        self.imply(d, t);
                        self.pop_to(d, &[t]);
                        break;
                    }
                    if special(t) && !matches!(t, "address" | "div" | "p") {
                        break;
                    }
                }
                self.close_p(d);
                self.insert_el(d, g, Ns::Html);
            }
            "plaintext" => {
                self.close_p(d);
                self.insert_el(d, g, Ns::Html);
                self.raw = Some("plaintext");
            }
            _ if blockish(n) => {
                self.close_p(d);
                self.insert_el(d, g, Ns::Html);
            }
            "button" => {
                if self.scope(d, "button") {
                    self.imply(d, "");
                    self.pop_to(d, &["button"]);
                }
                self.reconstruct(d);
                self.insert_el(d, g, Ns::Html);
            }
            "a" => {
                if let Some(i) = self.fmt.iter().rposition(|x| x.is_none_or(|e| d.is_html(e, "a"))) {
                    if let Some(e) = self.fmt[i] {
                        self.adopt(d, "a");
                        self.fmt.retain(|x| *x != Some(e));
                        self.open.retain(|o| *o != e);
                    }
                }
                self.reconstruct(d);
                let e = self.insert_el(d, g, Ns::Html);
                self.push_fmt(d, e);
            }
            "nobr" => {
                self.reconstruct(d);
                if self.scope(d, "nobr") {
                    self.adopt(d, "nobr");
                    self.reconstruct(d);
                }
                let e = self.insert_el(d, g, Ns::Html);
                self.push_fmt(d, e);
            }
            _ if formatting(n) => {
                self.reconstruct(d);
                let e = self.insert_el(d, g, Ns::Html);
                self.push_fmt(d, e);
            }
            "applet" | "marquee" | "object" => {
                self.reconstruct(d);
                self.insert_el(d, g, Ns::Html);
                self.fmt.push(None);
            }
            "table" => {
                if !d.quirks {
                    self.close_p(d);
                }
                self.insert_el(d, g, Ns::Html);
                self.mode = Mode::Table;
            }
            "area" | "br" | "embed" | "img" | "image" | "keygen" | "wbr" | "input" => {
                self.reconstruct(d);
                let g = if n == "image" { Tag { name: Name::new("img"), ..g } } else { g };
                self.insert_el(d, g, Ns::Html);
                self.open.pop();
            }
            "param" | "source" | "track" => {
                self.insert_el(d, g, Ns::Html);
                self.open.pop();
            }
            "hr" => {
                self.close_p(d);
                if self.scope(d, "select") {
                    self.imply(d, "");
                }
                self.insert_el(d, g, Ns::Html);
                self.open.pop();
            }
            "textarea" => self.raw_el(d, g),
            "xmp" => {
                self.close_p(d);
                self.reconstruct(d);
                self.raw_el(d, g);
            }
            "iframe" | "noembed" => self.raw_el(d, g),
            "noscript" if self.scripting => self.raw_el(d, g),
            "select" => {
                if self.scope(d, "select") {
                    self.imply(d, "");
                    self.pop_to(d, &["select"]);
                    return None;
                }
                self.reconstruct(d);
                self.insert_el(d, g, Ns::Html);
            }
            "optgroup" | "option" => {
                if self.scope(d, "select") {
                    self.imply(d, if n == "option" { "optgroup" } else { "" });
                } else if d.tag(self.cur()) == "option" {
                    self.open.pop();
                }
                self.reconstruct(d);
                self.insert_el(d, g, Ns::Html);
            }
            "rb" | "rtc" => {
                if self.scope(d, "ruby") {
                    self.imply(d, "");
                }
                self.insert_el(d, g, Ns::Html);
            }
            "rp" | "rt" => {
                if self.scope(d, "ruby") {
                    self.imply(d, "rtc");
                }
                self.insert_el(d, g, Ns::Html);
            }
            "svg" | "math" => {
                self.reconstruct(d);
                let sc = g.selfc;
                self.insert_el(d, fix(g), if n == "svg" { Ns::Svg } else { Ns::Math });
                if sc {
                    self.open.pop();
                }
            }
            _ => {
                self.reconstruct(d);
                self.insert_el(d, g, Ns::Html);
            }
        }
        None
    }
    fn foreign(&mut self, d: &mut Dom, t: Tok, ns: Ns) -> Option<Id> {
        match t {
            Tok::Text(s) => {
                self.insert_text(d, &s);
                None
            }
            Tok::Comment(c) => self.comment(d, c),
            Tok::Tag(g) if !g.end => {
                let n = g.name.s();
                if matches!(
                    n,
                    "b" | "big"
                        | "blockquote"
                        | "body"
                        | "br"
                        | "center"
                        | "code"
                        | "dd"
                        | "div"
                        | "dl"
                        | "dt"
                        | "em"
                        | "embed"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "head"
                        | "hr"
                        | "i"
                        | "img"
                        | "li"
                        | "listing"
                        | "menu"
                        | "meta"
                        | "nobr"
                        | "ol"
                        | "p"
                        | "pre"
                        | "ruby"
                        | "s"
                        | "small"
                        | "span"
                        | "strong"
                        | "strike"
                        | "sub"
                        | "sup"
                        | "table"
                        | "tt"
                        | "u"
                        | "ul"
                        | "var"
                ) {
                    while d
                        .elem(self.cur())
                        .is_some_and(|e| e.ns != Ns::Html && !matches!(e.tag.s(), "foreignObject" | "desc" | "title"))
                    {
                        self.open.pop();
                    }
                    return self.token(d, Tok::Tag(g));
                }
                let sc = g.selfc;
                let script = n == "script" && sc;
                let e = self.insert_el(d, fix(g), ns);
                if sc {
                    self.open.pop();
                }
                if script {
                    Some(e)
                } else {
                    None
                }
            }
            Tok::Tag(g) => {
                let n = g.name.s();
                for i in (0..self.open.len()).rev() {
                    let o = self.open[i];
                    let e = d.elem(o).unwrap();
                    if e.tag.s().eq_ignore_ascii_case(n) {
                        self.open.truncate(i);
                        return if n == "script" { Some(o) } else { None };
                    }
                    if i > 0 && d.elem(self.open[i - 1]).is_some_and(|e| e.ns == Ns::Html) {
                        self.open.truncate(i);
                        return self.token(d, Tok::Tag(g));
                    }
                }
                None
            }
            _ => None,
        }
    }
    /// True while `i` has not been closed yet.
    pub fn is_open(&self, i: Id) -> bool {
        self.open.contains(&i)
    }
    /// Nodes the parser will touch again.
    pub fn held(&self) -> Vec<Id> {
        let mut v = self.open.clone();
        v.extend(self.fmt.iter().flatten());
        v.extend([self.head, self.form]);
        v
    }
}
/// Restores SVG's mixed-case names, which the tokenizer lower-cased.
fn fix(mut t: Tag) -> Tag {
    let f = |s: &str| -> Option<&'static str> {
        Some(match s {
            "viewbox" => "viewBox",
            "preserveaspectratio" => "preserveAspectRatio",
            "lineargradient" => "linearGradient",
            "radialgradient" => "radialGradient",
            "clippath" => "clipPath",
            "foreignobject" => "foreignObject",
            "gradientunits" => "gradientUnits",
            "gradienttransform" => "gradientTransform",
            "clippathunits" => "clipPathUnits",
            "patternunits" => "patternUnits",
            "patterntransform" => "patternTransform",
            "textpath" => "textPath",
            "pathlength" => "pathLength",
            "markerwidth" => "markerWidth",
            "markerheight" => "markerHeight",
            "refx" => "refX",
            "refy" => "refY",
            "spreadmethod" => "spreadMethod",
            "stddeviation" => "stdDeviation",
            "fegaussianblur" => "feGaussianBlur",
            "feoffset" => "feOffset",
            "feblend" => "feBlend",
            "femerge" => "feMerge",
            "femergenode" => "feMergeNode",
            "fecolormatrix" => "feColorMatrix",
            "feflood" => "feFlood",
            "fecomposite" => "feComposite",
            "animatetransform" => "animateTransform",
            "animatemotion" => "animateMotion",
            _ => return None,
        })
    };
    if let Some(n) = f(t.name.s()) {
        t.name = Name::new(n);
    }
    for a in t.attrs.iter_mut() {
        if let Some(n) = f(a.0.s()) {
            a.0 = Name::new(n);
        }
    }
    t
}
/// Parses a fragment in the context of `ctx`; returns a fragment node.
pub fn fragment(d: &mut Dom, src: &str, ctx: Id) -> Id {
    let f = d.alloc(Data::Fragment(0));
    if !src.contains(['<', '&', '\r', '\0']) {
        if !src.is_empty() {
            let t = d.text(src);
            d.append(f, t);
        }
        return f;
    }
    let mut p = Parser::new(src.into(), true);
    let obs = std::mem::replace(&mut d.observed, false);
    let q = d.quirks;
    let r = d.create("html");
    d.append(f, r);
    p.root = f;
    p.ctx = ctx;
    p.open = vec![r];
    let t = d.tag(ctx);
    match t {
        "title" | "textarea" | "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "noscript" => {
            p.raw = Some(t);
            p.mode = Mode::Text;
            p.orig = Mode::Body;
        }
        "template" => {
            p.tmodes.push(Mode::Template);
            p.mode = Mode::Template;
        }
        _ => p.reset_mode(d),
    }
    if d.elem(ctx).is_some_and(|e| e.ns == Ns::Svg && !matches!(e.tag.s(), "foreignObject" | "desc" | "title")) {
        let g = d.create_ns(Name::new("svg"), Ns::Svg, vec![]);
        d.append(r, g);
        p.open.push(g);
    }
    let inner = *p.open.last().unwrap();
    loop {
        if p.pos >= p.src.len() {
            break;
        }
        let t = p.next(d);
        if let Tok::Eof = t {
            break;
        }
        p.token(d, t);
    }
    d.quirks = q;
    for k in d.kids(inner).collect::<Vec<_>>() {
        d.append(f, k);
    }
    d.detach(r);
    d.release(r);
    d.observed = obs;
    f
}
