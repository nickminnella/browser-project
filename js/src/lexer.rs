//! Tokeniser. The parser drives it and asks for regex/template re-scans.
use crate::string::*;
use crate::value::*;
use crate::Vm;
use num_bigint::BigInt;

macro_rules! toks {
    (puncts: $($p:ident $s:expr),*; kws: $($k:ident $ks:expr),*;) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
        pub enum T { Eof, Id, PrivName, Num, Str, Template, $($p,)* $($k,)* }
        pub fn keyword(s: &str) -> Option<T> { match s { $($ks => Some(T::$k),)* _ => None } }
        pub fn tok_text(t: T) -> &'static str { match t { $(T::$p => $s,)* $(T::$k => $ks,)* T::Eof => "end of input", T::Id => "identifier", T::Num => "number", T::Str => "string", T::Template => "template string", T::PrivName => "private name" } }
    };
}
toks! {
    puncts: LBrace "{", RBrace "}", LParen "(", RParen ")", LBrack "[", RBrack "]", Dot ".", Ellipsis "...", Semi ";", Comma ",", Lt "<", Gt ">", Le "<=", Ge ">=",
        EqEq "==", NotEq "!=", EqEqEq "===", NotEqEq "!==", Plus "+", Minus "-", Star "*", Slash "/", Percent "%", StarStar "**", PlusPlus "++", MinusMinus "--",
        Shl "<<", Shr ">>", UShr ">>>", And "&", Or "|", Xor "^", Not "!", Tilde "~", AndAnd "&&", OrOr "||", QQ "??", Question "?", QDot "?.", Colon ":", At "@", Eq "=",
        PlusEq "+=", MinusEq "-=", StarEq "*=", SlashEq "/=", PercentEq "%=", StarStarEq "**=", ShlEq "<<=", ShrEq ">>=", UShrEq ">>>=", AndEq "&=", OrEq "|=", XorEq "^=",
        AndAndEq "&&=", OrOrEq "||=", QQEq "??=", Arrow "=>";
    kws: Break "break", Case "case", Catch "catch", Class "class", Const "const", Continue "continue", Debugger "debugger", Default "default", Delete "delete", Do "do",
        Else "else", Enum "enum", Export "export", Extends "extends", False "false", Finally "finally", For "for", Function "function", If "if", Import "import", In "in",
        Instanceof "instanceof", New "new", Null "null", Return "return", Super "super", Switch "switch", This "this", Throw "throw", True "true", Try "try", Typeof "typeof",
        Var "var", Void "void", While "while", With "with";
}
impl T {
    pub fn is_kw(self) -> bool {
        self as u8 >= T::Break as u8
    }
}

#[derive(Clone)]
pub struct Token {
    pub t: T,
    pub start: u32,
    pub end: u32,
    pub nl: bool,
    /// Identifier or keyword contained an escape / string had a legacy escape.
    pub esc: bool,
    pub atom: Atom,
    pub val: Value,
    pub cooked: Option<Str>,
    pub raw: Option<Str>,
    pub tail: bool,
    pub octal: bool,
}

pub struct Lexer<'s> {
    pub src: &'s str,
    pub b: &'s [u8],
    pub pos: usize,
    pub module: bool,
}
pub type LexErr = (String, u32);

pub fn is_id_start(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c == '$'
        || c == '_'
        || !c.is_ascii()
            && (unicode_ident::is_xid_start(c)
                || matches!(
                    c,
                    '\u{2118}'
                        | '\u{212E}'
                        | '\u{309B}'
                        | '\u{309C}'
                        | '\u{1885}'
                        | '\u{1886}'
                        | '\u{37a}'
                        | '\u{e33}'
                        | '\u{eb3}'
                        | '\u{fdfa}'
                ))
}
pub fn is_id_part(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c == '$'
        || c == '_'
        || !c.is_ascii() && (is_id_start(c) || unicode_ident::is_xid_continue(c) || c == '\u{200C}' || c == '\u{200D}')
}
pub fn is_ws(c: u32) -> bool {
    matches!(
        c,
        9 | 10 | 11 | 12 | 13 | 32 | 0xA0 | 0xFEFF | 0x1680 | 0x2000
            ..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000
    )
}

impl<'s> Lexer<'s> {
    pub fn new(src: &'s str) -> Lexer<'s> {
        let mut l = Lexer { src, b: src.as_bytes(), pos: 0, module: false };
        if src.starts_with("#!") {
            l.line_comment();
        }
        l
    }
    #[inline(always)]
    pub fn pk(&self, o: usize) -> u8 {
        *self.b.get(self.pos + o).unwrap_or(&0)
    }
    fn ch(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }
    fn err<R>(&self, m: &str) -> Result<R, LexErr> {
        Err((m.into(), self.pos as u32))
    }
    fn line_comment(&mut self) {
        while let Some(c) = self.b.get(self.pos) {
            if *c == b'\n'
                || *c == b'\r'
                || *c == 0xE2 && self.pk(1) == 0x80 && (self.pk(2) == 0xA8 || self.pk(2) == 0xA9)
            {
                break;
            }
            self.pos += 1;
        }
    }
    /// Skips whitespace and comments; returns whether a line break was seen.
    pub fn skip(&mut self) -> Result<bool, LexErr> {
        let mut nl = self.pos == 0;
        loop {
            match self.pk(0) {
                b' ' | b'\t' | 11 | 12 => self.pos += 1,
                b'\n' | b'\r' => {
                    nl = true;
                    self.pos += 1;
                }
                b'/' if self.pk(1) == b'/' => self.line_comment(),
                b'/' if self.pk(1) == b'*' => {
                    let Some(e) = self.src[self.pos + 2..].find("*/") else {
                        return self.err("Invalid or unexpected token");
                    };
                    let c = &self.src[self.pos + 2..self.pos + 2 + e];
                    if c.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                        nl = true;
                    }
                    self.pos += e + 4;
                }
                b'<' if !self.module && self.src[self.pos..].starts_with("<!--") => self.line_comment(),
                b'-' if nl && !self.module && self.src[self.pos..].starts_with("-->") => self.line_comment(),
                c if c >= 0x80 => {
                    let c = self.ch().unwrap();
                    if !is_ws(c as u32) {
                        return Ok(nl);
                    }
                    if c == '\u{2028}' || c == '\u{2029}' {
                        nl = true;
                    }
                    self.pos += c.len_utf8();
                }
                _ => return Ok(nl),
            }
        }
    }
    pub fn next(&mut self, vm: &mut Vm) -> Result<Token, LexErr> {
        let nl = self.skip()?;
        let start = self.pos;
        let mut k = Token {
            t: T::Eof,
            start: start as u32,
            end: 0,
            nl,
            esc: false,
            atom: PropKey::NONE,
            val: Value::UNDEF,
            cooked: None,
            raw: None,
            tail: false,
            octal: false,
        };
        if start >= self.b.len() {
            k.end = start as u32;
            return Ok(k);
        }
        let c = self.b[start];
        macro_rules! p {
            ($n:expr, $t:ident) => {{
                self.pos += $n;
                k.t = T::$t;
            }};
        }
        match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'$' | b'_' | b'\\' | 0x80.. => {
                self.ident(vm, &mut k)?;
            }
            b'#' => {
                self.pos += 1;
                self.ident(vm, &mut k)?;
                k.t = T::PrivName;
                let s = format!("#{}", vm.atom_str(k.atom).to_rust());
                k.atom = vm.intern(&s);
            }
            b'0'..=b'9' => self.number(vm, &mut k)?,
            b'.' if self.pk(1).is_ascii_digit() => self.number(vm, &mut k)?,
            b'"' | b'\'' => self.string(vm, &mut k, c)?,
            b'`' => {
                self.pos += 1;
                self.template(vm, &mut k)?;
            }
            b'{' => p!(1, LBrace),
            b'}' => p!(1, RBrace),
            b'(' => p!(1, LParen),
            b')' => p!(1, RParen),
            b'[' => p!(1, LBrack),
            b']' => p!(1, RBrack),
            b';' => p!(1, Semi),
            b',' => p!(1, Comma),
            b':' => p!(1, Colon),
            b'~' => p!(1, Tilde),
            b'@' => p!(1, At),
            b'.' => {
                if self.pk(1) == b'.' && self.pk(2) == b'.' {
                    p!(3, Ellipsis)
                } else {
                    p!(1, Dot)
                }
            }
            b'<' => match (self.pk(1), self.pk(2)) {
                (b'<', b'=') => p!(3, ShlEq),
                (b'<', _) => p!(2, Shl),
                (b'=', _) => p!(2, Le),
                _ => p!(1, Lt),
            },
            b'>' => match (self.pk(1), self.pk(2), self.pk(3)) {
                (b'>', b'>', b'=') => p!(4, UShrEq),
                (b'>', b'>', _) => p!(3, UShr),
                (b'>', b'=', _) => p!(3, ShrEq),
                (b'>', ..) => p!(2, Shr),
                (b'=', ..) => p!(2, Ge),
                _ => p!(1, Gt),
            },
            b'=' => match (self.pk(1), self.pk(2)) {
                (b'=', b'=') => p!(3, EqEqEq),
                (b'=', _) => p!(2, EqEq),
                (b'>', _) => p!(2, Arrow),
                _ => p!(1, Eq),
            },
            b'!' => match (self.pk(1), self.pk(2)) {
                (b'=', b'=') => p!(3, NotEqEq),
                (b'=', _) => p!(2, NotEq),
                _ => p!(1, Not),
            },
            b'+' => match self.pk(1) {
                b'+' => p!(2, PlusPlus),
                b'=' => p!(2, PlusEq),
                _ => p!(1, Plus),
            },
            b'-' => match self.pk(1) {
                b'-' => p!(2, MinusMinus),
                b'=' => p!(2, MinusEq),
                _ => p!(1, Minus),
            },
            b'*' => match (self.pk(1), self.pk(2)) {
                (b'*', b'=') => p!(3, StarStarEq),
                (b'*', _) => p!(2, StarStar),
                (b'=', _) => p!(2, StarEq),
                _ => p!(1, Star),
            },
            b'/' => {
                if self.pk(1) == b'=' {
                    p!(2, SlashEq)
                } else {
                    p!(1, Slash)
                }
            }
            b'%' => {
                if self.pk(1) == b'=' {
                    p!(2, PercentEq)
                } else {
                    p!(1, Percent)
                }
            }
            b'&' => match (self.pk(1), self.pk(2)) {
                (b'&', b'=') => p!(3, AndAndEq),
                (b'&', _) => p!(2, AndAnd),
                (b'=', _) => p!(2, AndEq),
                _ => p!(1, And),
            },
            b'|' => match (self.pk(1), self.pk(2)) {
                (b'|', b'=') => p!(3, OrOrEq),
                (b'|', _) => p!(2, OrOr),
                (b'=', _) => p!(2, OrEq),
                _ => p!(1, Or),
            },
            b'^' => {
                if self.pk(1) == b'=' {
                    p!(2, XorEq)
                } else {
                    p!(1, Xor)
                }
            }
            b'?' => match (self.pk(1), self.pk(2)) {
                (b'?', b'=') => p!(3, QQEq),
                (b'?', _) => p!(2, QQ),
                (b'.', d) if !d.is_ascii_digit() => p!(2, QDot),
                _ => p!(1, Question),
            },
            _ => return self.err("Invalid or unexpected token"),
        }
        k.end = self.pos as u32;
        Ok(k)
    }
    fn ident(&mut self, vm: &mut Vm, k: &mut Token) -> Result<(), LexErr> {
        let start = self.pos;
        while matches!(self.pk(0), b'a'..=b'z' | b'A'..=b'Z' | b'$' | b'_' | b'0'..=b'9') {
            self.pos += 1;
        }
        let c = self.pk(0);
        if c != b'\\' && c < 0x80 {
            if self.pos == start {
                return self.err("Invalid or unexpected token");
            }
            let s = &self.src[start..self.pos];
            k.t = if s.len() <= 10 && s.as_bytes()[0] >= b'b' { keyword(s).unwrap_or(T::Id) } else { T::Id };
            k.atom = vm.intern(s);
            return Ok(());
        }
        let mut s = self.src[start..self.pos].to_string();
        loop {
            let Some(c) = self.ch() else { break };
            let c = if c == '\\' {
                self.pos += 1;
                if self.pk(0) != b'u' {
                    return self.err("Invalid Unicode escape sequence");
                }
                self.pos += 1;
                k.esc = true;
                let Some(c) = self.unicode_escape().and_then(char::from_u32) else {
                    return self.err("Invalid Unicode escape sequence");
                };
                if !(if s.is_empty() { is_id_start(c) } else { is_id_part(c) }) {
                    return self.err("Invalid Unicode escape sequence");
                }
                c
            } else {
                if !(if s.is_empty() { is_id_start(c) } else { is_id_part(c) }) {
                    break;
                }
                self.pos += c.len_utf8();
                c
            };
            s.push(c);
        }
        if s.is_empty() {
            return self.err("Invalid or unexpected token");
        }
        k.t = keyword(&s).unwrap_or(T::Id);
        k.atom = vm.intern(&s);
        Ok(())
    }
    /// After `\u`: XXXX or {X...}.
    fn unicode_escape(&mut self) -> Option<u32> {
        if self.pk(0) == b'{' {
            self.pos += 1;
            let mut v = 0u32;
            let s = self.pos;
            while let Some(d) = (self.pk(0) as char).to_digit(16) {
                v = v * 16 + d;
                if v > 0x10FFFF {
                    return None;
                }
                self.pos += 1;
            }
            if self.pos == s || self.pk(0) != b'}' {
                return None;
            }
            self.pos += 1;
            return Some(v);
        }
        self.hex(4)
    }
    fn hex(&mut self, n: usize) -> Option<u32> {
        let mut v = 0;
        for i in 0..n {
            v = v * 16 + (self.pk(i) as char).to_digit(16)?;
        }
        self.pos += n;
        Some(v)
    }
    fn number(&mut self, vm: &mut Vm, k: &mut Token) -> Result<(), LexErr> {
        k.t = T::Num;
        let start = self.pos;
        let radix = if self.pk(0) == b'0' {
            match self.pk(1) | 32 {
                b'x' => 16,
                b'o' => 8,
                b'b' => 2,
                _ => 10,
            }
        } else {
            10
        };
        let mut digits = String::new();
        let take = |me: &mut Self, r: u32, out: &mut String| -> Result<(), LexErr> {
            let mut last_us = true;
            loop {
                let c = me.pk(0);
                if c == b'_' {
                    if last_us || out.is_empty() {
                        return me.err("Numeric separators are not allowed here");
                    }
                    last_us = true;
                    me.pos += 1;
                    continue;
                }
                if (c as char).to_digit(r).is_none() {
                    break;
                }
                out.push(c as char);
                last_us = false;
                me.pos += 1;
            }
            if !out.is_empty() && me.b[me.pos - 1] == b'_' {
                return me.err("Numeric separators are not allowed at the end of numeric literals");
            }
            Ok(())
        };
        let mut int = true;
        let v;
        if radix != 10 {
            self.pos += 2;
            take(self, radix, &mut digits)?;
            if digits.is_empty() {
                return self.err("Invalid or unexpected token");
            }
            v = parse_radix(&digits, radix);
        } else if self.pk(0) == b'0' && self.pk(1).is_ascii_digit() || self.pk(0) == b'0' && self.pk(1) == b'_' {
            if self.pk(1) == b'_' {
                return self.err("Numeric separator can not be used after leading 0");
            }
            k.octal = true;
            while self.pk(0).is_ascii_digit() {
                digits.push(self.pk(0) as char);
                self.pos += 1;
            }
            if digits.bytes().all(|c| c < b'8') {
                v = parse_radix(&digits, 8);
                int = false;
            } else {
                if self.pk(0) == b'.' {
                    self.pos += 1;
                    digits.push('.');
                    while self.pk(0).is_ascii_digit() {
                        digits.push(self.pk(0) as char);
                        self.pos += 1;
                    }
                }
                v = digits.parse().unwrap_or(f64::NAN);
                int = false;
            }
        } else {
            let mut text = String::new();
            if self.pk(0) != b'.' {
                take(self, 10, &mut text)?;
                digits = text.clone();
            }
            if self.pk(0) == b'.' {
                int = false;
                self.pos += 1;
                let mut f = String::new();
                if self.pk(0) == b'_' {
                    return self.err("Numeric separators are not allowed here");
                }
                take(self, 10, &mut f)?;
                text.push('.');
                text.push_str(&f);
            }
            if self.pk(0) | 32 == b'e' {
                int = false;
                self.pos += 1;
                text.push('e');
                if self.pk(0) == b'+' || self.pk(0) == b'-' {
                    text.push(self.pk(0) as char);
                    self.pos += 1;
                }
                let mut e = String::new();
                take(self, 10, &mut e)?;
                if e.is_empty() {
                    return self.err("Invalid or unexpected token");
                }
                text.push_str(&e);
            }
            v = if text.len() < 10 && int {
                text.parse::<u32>().unwrap_or(0) as f64
            } else {
                text.parse().unwrap_or(f64::NAN)
            };
        }
        if self.pk(0) == b'n' && int {
            self.pos += 1;
            let b = BigInt::parse_bytes(digits.as_bytes(), radix).unwrap();
            k.val = vm.new_big(b);
        } else {
            k.val = Value::num(v);
        }
        if self.ch().is_some_and(is_id_part) || self.pk(0) == b'\\' {
            self.pos = start;
            return self.err("Invalid or unexpected token");
        }
        Ok(())
    }
    /// Decodes one escape sequence after the backslash. `Ok(None)` is an
    /// invalid escape (allowed in tagged templates).
    fn escape(&mut self, out: &mut Vec<u16>, k: &mut Token, template: bool) -> Option<()> {
        let c = self.ch()?;
        self.pos += c.len_utf8();
        let mut push = |c: u32| {
            if c > 0xFFFF {
                let c = c - 0x10000;
                out.push(0xD800 + (c >> 10) as u16);
                out.push(0xDC00 + (c & 0x3FF) as u16);
            } else {
                out.push(c as u16)
            }
        };
        match c {
            'n' => push(10),
            't' => push(9),
            'r' => push(13),
            'b' => push(8),
            'f' => push(12),
            'v' => push(11),
            '\r' => {
                if self.pk(0) == b'\n' {
                    self.pos += 1;
                }
            }
            '\n' | '\u{2028}' | '\u{2029}' => {}
            'x' => push(self.hex(2)?),
            'u' => push(self.unicode_escape()?),
            '0' if !self.pk(0).is_ascii_digit() => push(0),
            '0'..='9' if template => return None,
            '8' | '9' => {
                k.octal = true;
                push(c as u32)
            }
            '0'..='7' => {
                k.octal = true;
                let mut v = c as u32 - 48;
                for _ in 0..if v < 4 { 2 } else { 1 } {
                    let d = self.pk(0);
                    if !(b'0'..b'8').contains(&d) {
                        break;
                    }
                    v = v * 8 + (d - b'0') as u32;
                    self.pos += 1;
                }
                push(v);
            }
            c => push(c as u32),
        }
        Some(())
    }
    fn string(&mut self, vm: &mut Vm, k: &mut Token, q: u8) -> Result<(), LexErr> {
        k.t = T::Str;
        self.pos += 1;
        let start = self.pos;
        loop {
            let c = self.pk(0);
            if c == q {
                break;
            }
            if c == b'\\' || c >= 0x80 || c == b'\n' || c == b'\r' || c == 0 && self.pos >= self.b.len() {
                break;
            }
            self.pos += 1;
        }
        if self.pk(0) == q {
            let s = &self.src[start..self.pos];
            self.pos += 1;
            k.val = Value::str(if s.len() < 32 {
                let a = vm.intern(s);
                vm.atom_str(a)
            } else {
                {
                    let _keep = crate::alloc::brief(false);
                    vm.heap.alloc(JsStr::latin1(s.as_bytes().to_vec()))
                }
            });
            return Ok(());
        }
        let mut out: Vec<u16> = self.src[start..self.pos].bytes().map(|c| c as u16).collect();
        loop {
            let Some(c) = self.ch() else { return self.err("Invalid or unexpected token") };
            if c == q as char {
                self.pos += 1;
                break;
            }
            match c {
                '\n' | '\r' => return self.err("Invalid or unexpected token"),
                '\\' => {
                    self.pos += 1;
                    k.esc = true;
                    if self.escape(&mut out, k, false).is_none() {
                        return self.err("Invalid escape sequence");
                    }
                }
                c => {
                    self.pos += c.len_utf8();
                    let mut b = [0; 2];
                    out.extend_from_slice(c.encode_utf16(&mut b));
                }
            }
        }
        if vm.lone {
            restore_lone(&mut out);
        }
        let _keep = crate::alloc::brief(false);
        k.val = Value::str(vm.heap.alloc(JsStr::wide(out)));
        Ok(())
    }
    /// Scans template characters after a backtick or a closing brace.
    pub fn template(&mut self, vm: &mut Vm, k: &mut Token) -> Result<(), LexErr> {
        k.t = T::Template;
        let (mut out, mut ok) = (vec![], true);
        let mut raw = String::new();
        loop {
            let Some(c) = self.ch() else { return self.err("Unterminated template literal") };
            match c {
                '`' => {
                    self.pos += 1;
                    k.tail = true;
                    break;
                }
                '$' if self.pk(1) == b'{' => {
                    self.pos += 2;
                    k.tail = false;
                    break;
                }
                '\\' => {
                    let s = self.pos;
                    self.pos += 1;
                    let mut dummy = k.clone();
                    if self.escape(&mut out, &mut dummy, true).is_none() {
                        ok = false;
                    }
                    raw.push_str(&self.src[s..self.pos].replace("\r\n", "\n").replace('\r', "\n"));
                }
                '\r' => {
                    self.pos += 1;
                    if self.pk(0) == b'\n' {
                        self.pos += 1;
                    }
                    out.push(10);
                    raw.push('\n');
                }
                c => {
                    self.pos += c.len_utf8();
                    let mut b = [0; 2];
                    out.extend_from_slice(c.encode_utf16(&mut b));
                    raw.push(c);
                }
            }
        }
        let mut raw: Vec<u16> = raw.encode_utf16().collect();
        if vm.lone {
            restore_lone(&mut out);
            restore_lone(&mut raw);
        }
        let _keep = crate::alloc::brief(false);
        k.cooked = if ok { Some(vm.heap.alloc(JsStr::wide(out))) } else { None };
        k.raw = Some(vm.heap.alloc(JsStr::wide(raw)));
        k.end = self.pos as u32;
        Ok(())
    }
    /// Re-scans from a `/` token as a regular expression literal.
    pub fn regex(&mut self, start: u32) -> Result<(String, String), LexErr> {
        self.pos = start as usize + 1;
        let mut cls = false;
        loop {
            let Some(c) = self.ch() else { return self.err("Invalid regular expression: missing /") };
            match c {
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => return self.err("Invalid regular expression: missing /"),
                '[' => cls = true,
                ']' => cls = false,
                '/' if !cls => break,
                '\\' => {
                    self.pos += 1;
                    if self.ch().is_none_or(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')) {
                        return self.err("Invalid regular expression: missing /");
                    }
                }
                _ => {}
            }
            self.pos += self.ch().unwrap().len_utf8();
        }
        let body = self.src[start as usize + 1..self.pos].to_string();
        self.pos += 1;
        let f = self.pos;
        while self.ch().is_some_and(is_id_part) {
            self.pos += self.ch().unwrap().len_utf8();
        }
        if self.pk(0) == b'\\' {
            return self.err("Invalid regular expression flags");
        }
        Ok((body, self.src[f..self.pos].to_string()))
    }
    /// Starting at a `(`, records the offset of every parenthesis whose
    /// matching close is followed by `=>`. Returns the end offset.
    pub fn scan_arrows(&self, start: usize, out: &mut std::collections::HashSet<u32>) -> usize {
        // Stack entries: (opening byte, offset, whether a `/` after its close starts a regex)
        let mut st: Vec<(u8, usize, bool)> = vec![];
        let mut l = Lexer { src: self.src, b: self.b, pos: start, module: self.module };
        let mut re_ok = true;
        let mut kw_paren = false;
        while l.pos < l.b.len() {
            if l.skip().is_err() {
                return l.pos;
            }
            let p = l.pos;
            let c = l.pk(0);
            match c {
                b'(' => {
                    st.push((c, p, kw_paren));
                    l.pos += 1;
                    re_ok = true;
                }
                b'[' => {
                    st.push((c, p, false));
                    l.pos += 1;
                    re_ok = true;
                }
                b'{' => {
                    let block = !re_ok
                        || p > 0
                            && matches!(
                                l.b[..p].iter().rev().find(|c| !c.is_ascii_whitespace()),
                                Some(b')' | b';' | b'{' | b'}' | b'>')
                            );
                    st.push((c, p, block));
                    l.pos += 1;
                    re_ok = true;
                }
                b')' | b']' | b'}' => {
                    l.pos += 1;
                    let Some((o, at, re)) = st.pop() else { return p };
                    re_ok = re;
                    if o == b'T' {
                        l.pos = l.skip_template();
                        re_ok = false;
                        if l.b[l.pos - 1] == b'{' {
                            st.push((b'T', p, false));
                            re_ok = true;
                        }
                        kw_paren = false;
                        continue;
                    }
                    if o == b'(' {
                        let q = l.pos;
                        if l.skip().is_ok() && l.pk(0) == b'=' && l.pk(1) == b'>' {
                            out.insert(at as u32);
                        }
                        l.pos = q;
                    }
                    if st.is_empty() {
                        return l.pos;
                    }
                }
                b'"' | b'\'' => {
                    l.pos += 1;
                    while l.pos < l.b.len() && l.pk(0) != c {
                        if l.pk(0) == b'\\' {
                            l.pos += 1;
                        }
                        l.pos += 1;
                    }
                    l.pos += 1;
                    re_ok = false;
                }
                b'`' => {
                    l.pos += 1;
                    l.pos = l.skip_template();
                    re_ok = false;
                    if l.b.get(l.pos - 1) == Some(&b'{') {
                        st.push((b'T', p, false));
                        re_ok = true;
                    }
                }
                b'/' if re_ok => {
                    if l.regex(p as u32).is_err() {
                        return l.b.len();
                    }
                    re_ok = false;
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'0'..=b'9' | 0x80.. => {
                    while l.pos < l.b.len()
                        && (matches!(l.pk(0), b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | b'0'..=b'9') || l.pk(0) >= 0x80)
                    {
                        l.pos += 1;
                    }
                    let w = &l.b[p..l.pos];
                    let member = p > 0 && l.b[p - 1] == b'.';
                    re_ok = !member
                        && matches!(
                            w,
                            b"return"
                                | b"typeof"
                                | b"case"
                                | b"in"
                                | b"of"
                                | b"delete"
                                | b"void"
                                | b"throw"
                                | b"new"
                                | b"else"
                                | b"do"
                                | b"instanceof"
                                | b"yield"
                                | b"await"
                        );
                    kw_paren = !member && matches!(w, b"if" | b"while" | b"for" | b"with");
                    continue;
                }
                b'+' | b'-' if l.pk(1) == c => l.pos += 2,
                _ => {
                    l.pos += 1;
                    re_ok = true;
                }
            }
            kw_paren = false;
        }
        l.b.len()
    }
    /// Returns the offset just after the closing backtick or `${`.
    fn skip_template(&self) -> usize {
        let mut p = self.pos;
        while p < self.b.len() {
            match self.b[p] {
                b'\\' => p += 1,
                b'`' => return p + 1,
                b'$' if self.b.get(p + 1) == Some(&b'{') => return p + 2,
                _ => {}
            }
            p += 1;
        }
        self.b.len()
    }
}
pub fn parse_radix(s: &str, r: u32) -> f64 {
    let mut v = 0.0;
    let mut big = 0u128;
    let mut over = false;
    for c in s.chars() {
        let d = c.to_digit(r).unwrap();
        if big >> 120 != 0 {
            over = true;
        }
        if !over {
            big = big * r as u128 + d as u128;
        }
        v = v * r as f64 + d as f64;
    }
    if over {
        if let Some(b) = BigInt::parse_bytes(s.as_bytes(), r) {
            return num_traits::ToPrimitive::to_f64(&b).unwrap_or(v);
        }
    }
    if over {
        v
    } else {
        big as f64
    }
}
