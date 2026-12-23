//! CSS values, tokens, selectors, stylesheets and computed styles.
use crate::dom::{Dom, Id, Name, Ns, DOC};
pub use crate::props::*;
use std::collections::HashMap;
use std::rc::Rc;

// ---------------------------------------------------------------- values
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Unit {
    Px,
    Em,
    Rem,
    Ex,
    Ch,
    Lh,
    Vw,
    Vh,
    Vmin,
    Vmax,
    Deg,
    S,
    Fr,
    Dpi,
    Cq,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Color(pub u32);
impl Color {
    pub const CURRENT: Color = Color(1 << 8);
    pub const NONE: Color = Color(0);
    pub const BLACK: Color = Color(255);
    pub const WHITE: Color = Color(!0);
    pub fn new(r: u8, g: u8, b: u8, a: u8) -> Color {
        let c = (r as u32) << 24 | (g as u32) << 16 | (b as u32) << 8 | a as u32;
        Color(if a == 0 && c != 0 && c == 256 { 512 } else { c })
    }
    pub fn f(r: f32, g: f32, b: f32, a: f32) -> Color {
        let q = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        Color::new(q(r), q(g), q(b), q(a))
    }
    pub fn rgba(self) -> [u8; 4] {
        self.0.to_be_bytes()
    }
    pub fn a(self) -> u8 {
        self.0 as u8
    }
    pub fn alpha(self, k: f32) -> Color {
        Color::new((self.0 >> 24) as u8, (self.0 >> 16) as u8, (self.0 >> 8) as u8, (self.a() as f32 * k).round() as u8)
    }
    pub fn mix(self, o: Color, t: f32) -> Color {
        let (a, b) = (self.rgba().map(|v| v as f32 / 255.0), o.rgba().map(|v| v as f32 / 255.0));
        let al = a[3] + (b[3] - a[3]) * t;
        if al <= 0.0 {
            return Color::NONE;
        }
        let m = |i: usize| (a[i] * a[3] * (1.0 - t) + b[i] * b[3] * t) / al;
        Color::f(m(0), m(1), m(2), al)
    }
    pub fn css(self) -> String {
        let [r, g, b, a] = self.rgba();
        if a == 255 {
            format!("rgb({r}, {g}, {b})")
        } else {
            let x = a as f32 / 255.0;
            let mut s = (x * 100.0).round() / 100.0;
            if (s * 255.0).round() as u8 != a {
                s = (x * 1000.0).round() / 1000.0;
            }
            format!("rgba({r}, {g}, {b}, {s})")
        }
    }
}
pub type Toks = Rc<[Tk]>;
/// A component value.
#[derive(Clone, PartialEq, Debug)]
pub enum Tk {
    Id(Name),
    Num(f32),
    Pct(f32),
    Dim(f32, Unit),
    Str(Rc<str>),
    Hash(Rc<str>),
    Url(Rc<str>),
    Color(Color),
    Func(Name, Toks),
    Block(char, Toks),
    Comma,
    Slash,
    Op(char),
}
impl Tk {
    pub fn id(&self) -> &'static str {
        if let Tk::Id(n) = self {
            n.s()
        } else {
            ""
        }
    }
    pub fn func(&self) -> Option<(&'static str, &[Tk])> {
        if let Tk::Func(n, a) = self {
            Some((n.s(), a))
        } else {
            None
        }
    }
}
fn num(f: f32) -> String {
    let r = (f as f64 * 1e4).round() / 1e4;
    if (r.fract() == 0.0 && r.abs() < 1e15) || !r.is_finite() {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}
pub fn px(f: f32) -> String {
    num(f) + "px"
}
pub fn css_text(t: &[Tk]) -> String {
    let mut o = String::new();
    write_toks(t, &mut o);
    o
}
fn write_toks(t: &[Tk], o: &mut String) {
    for (i, k) in t.iter().enumerate() {
        if i > 0
            && !matches!(k, Tk::Comma)
            && !matches!((&t[i - 1], k), (Tk::Op(':' | '.' | '!' | '>' | '<'), _) | (_, Tk::Op(':')))
        {
            o.push(' ');
        }
        match k {
            Tk::Id(n) => o.push_str(n.s()),
            Tk::Num(n) => o.push_str(&num(*n)),
            Tk::Pct(n) => {
                o.push_str(&num(*n));
                o.push('%');
            }
            Tk::Dim(n, u) => {
                o.push_str(&num(*n));
                o.push_str(match u {
                    Unit::Px => "px",
                    Unit::Em => "em",
                    Unit::Rem => "rem",
                    Unit::Ex => "ex",
                    Unit::Ch => "ch",
                    Unit::Lh => "lh",
                    Unit::Vw => "vw",
                    Unit::Vh => "vh",
                    Unit::Vmin => "vmin",
                    Unit::Vmax => "vmax",
                    Unit::Deg => "deg",
                    Unit::S => "s",
                    Unit::Fr => "fr",
                    Unit::Dpi => "dppx",
                    Unit::Cq => "cqw",
                });
            }
            Tk::Str(s) => {
                o.push('"');
                for c in s.chars() {
                    if c == '"' || c == '\\' {
                        o.push('\\');
                    }
                    o.push(c);
                }
                o.push('"');
            }
            Tk::Hash(s) => {
                o.push('#');
                o.push_str(s);
            }
            Tk::Url(s) => {
                o.push_str("url(\"");
                o.push_str(s);
                o.push_str("\")");
            }
            Tk::Color(c) => o.push_str(&c.css()),
            Tk::Func(n, a) => {
                o.push_str(n.s());
                o.push('(');
                write_toks(a, o);
                o.push(')');
            }
            Tk::Block(c, a) => {
                o.push(*c);
                write_toks(a, o);
                o.push(match c {
                    '(' => ')',
                    '[' => ']',
                    _ => '}',
                });
            }
            Tk::Comma => o.push(','),
            Tk::Slash => o.push('/'),
            Tk::Op(c) => o.push(*c),
        }
    }
}
/// Splits on top-level commas.
pub fn commas(t: &[Tk]) -> impl Iterator<Item = &[Tk]> {
    t.split(|k| matches!(k, Tk::Comma))
}

/// Linear or nested math over px and percentages.
#[derive(Clone, PartialEq, Debug)]
pub enum Cx {
    Lin(f32, f32),
    Num(f32),
    Sum(Vec<(f32, Cx)>),
    Min(Vec<Cx>),
    Max(Vec<Cx>),
}
impl Cx {
    pub fn eval(&self, base: f32) -> f32 {
        match self {
            Cx::Lin(p, c) => p + if *c != 0.0 { c * base / 100.0 } else { 0.0 },
            Cx::Num(n) => *n,
            Cx::Sum(v) => v.iter().map(|x| x.0 * x.1.eval(base)).sum(),
            Cx::Min(v) => v.iter().map(|x| x.eval(base)).fold(f32::INFINITY, f32::min),
            Cx::Max(v) => v.iter().map(|x| x.eval(base)).fold(f32::NEG_INFINITY, f32::max),
        }
    }
    fn pct(&self) -> bool {
        match self {
            Cx::Lin(_, c) => *c != 0.0,
            Cx::Num(_) => false,
            Cx::Sum(v) => v.iter().any(|x| x.1.pct()),
            Cx::Min(v) | Cx::Max(v) => v.iter().any(|x| x.pct()),
        }
    }
    fn is_num(&self) -> bool {
        match self {
            Cx::Num(_) => true,
            Cx::Lin(..) => false,
            Cx::Sum(v) => v.iter().all(|x| x.1.is_num()),
            Cx::Min(v) | Cx::Max(v) => v.iter().all(|x| x.is_num()),
        }
    }
    fn css(&self) -> String {
        match self {
            Cx::Lin(p, c) => {
                if *c == 0.0 {
                    px(*p)
                } else if *p == 0.0 {
                    num(*c) + "%"
                } else {
                    format!("{}% {} {}", num(*c), if *p < 0.0 { '-' } else { '+' }, px(p.abs()))
                }
            }
            Cx::Num(n) => num(*n),
            Cx::Sum(v) => {
                let s: Vec<String> = v
                    .iter()
                    .map(|x| if x.0 == 1.0 { x.1.css() } else { format!("{} * {}", num(x.0), x.1.css()) })
                    .collect();
                s.join(" + ")
            }
            Cx::Min(v) | Cx::Max(v) => {
                let s: Vec<String> = v.iter().map(|x| x.css()).collect();
                format!("{}({})", if let Cx::Min(_) = self { "min" } else { "max" }, s.join(", "))
            }
        }
    }
}
thread_local! { static CALCS: std::cell::RefCell<Vec<&'static Cx>> = const { std::cell::RefCell::new(vec![]) }; }
/// A computed length: keyword, px, percentage, plain number or math.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Len {
    K(K),
    Px(f32),
    Pct(f32),
    Num(f32),
    Calc(u32),
}
impl Len {
    fn calc(c: Cx) -> Len {
        if c.is_num() {
            return Len::Num(c.eval(0.0));
        }
        if !c.pct() {
            return Len::Px(c.eval(0.0));
        }
        if let Cx::Lin(p, q) = c {
            if p == 0.0 {
                return Len::Pct(q);
            }
        }
        CALCS.with(|v| {
            let mut v = v.borrow_mut();
            let i = v.iter().position(|x| **x == c).unwrap_or_else(|| {
                v.push(Box::leak(Box::new(c)));
                v.len() - 1
            });
            Len::Calc(i as u32)
        })
    }
    /// Resolves against `base`; keywords give None.
    pub fn px(self, base: f32) -> Option<f32> {
        Some(match self {
            Len::K(_) => return None,
            Len::Px(p) | Len::Num(p) => p,
            Len::Pct(p) => p * base / 100.0,
            Len::Calc(i) => CALCS.with(|v| v.borrow()[i as usize]).eval(base),
        })
    }
    /// Resolves unless it needs a percentage base that is not known.
    pub fn px_opt(self, base: Option<f32>) -> Option<f32> {
        match (self, base) {
            (Len::Pct(_) | Len::Calc(_), None) => None,
            _ => self.px(base.unwrap_or(0.0)),
        }
    }
    pub fn or0(self, base: f32) -> f32 {
        self.px(base).unwrap_or(0.0)
    }
    pub fn auto(self) -> bool {
        matches!(self, Len::K(K::Auto))
    }
    pub fn has_pct(self) -> bool {
        matches!(self, Len::Pct(_) | Len::Calc(_))
    }
    pub fn css(self) -> String {
        match self {
            Len::K(k) => k.s().into(),
            Len::Px(p) => px(p),
            Len::Pct(p) => num(p) + "%",
            Len::Num(n) => num(n),
            Len::Calc(i) => {
                let c = CALCS.with(|v| v.borrow()[i as usize]);
                let s = c.css();
                if matches!(c, Cx::Min(_) | Cx::Max(_)) {
                    s
                } else {
                    format!("calc({s})")
                }
            }
        }
    }
}
/// What relative units resolve against.
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub em: f32,
    pub rem: f32,
    pub vw: f32,
    pub vh: f32,
    pub lh: f32,
}
impl Ctx {
    fn dim(&self, v: f32, u: Unit) -> f32 {
        v * match u {
            Unit::Px | Unit::Deg | Unit::S | Unit::Fr | Unit::Dpi => 1.0,
            Unit::Em => self.em,
            Unit::Rem => self.rem,
            Unit::Ex | Unit::Ch => self.em * if u == Unit::Ch { 0.55 } else { 0.5 },
            Unit::Lh => self.lh,
            Unit::Vw | Unit::Cq => self.vw / 100.0,
            Unit::Vh => self.vh / 100.0,
            Unit::Vmin => self.vw.min(self.vh) / 100.0,
            Unit::Vmax => self.vw.max(self.vh) / 100.0,
        }
    }
    pub fn len(&self, t: &Tk) -> Option<Len> {
        Some(match t {
            Tk::Num(n) => Len::Num(*n),
            Tk::Pct(p) => Len::Pct(*p),
            Tk::Dim(v, u) => Len::Px(self.dim(*v, *u)),
            Tk::Func(..) => Len::calc(self.math(t)?),
            _ => return None,
        })
    }
    fn math(&self, t: &Tk) -> Option<Cx> {
        Some(match t {
            Tk::Num(n) => Cx::Num(*n),
            Tk::Pct(p) => Cx::Lin(0.0, *p),
            Tk::Dim(v, u) => Cx::Lin(self.dim(*v, *u), 0.0),
            Tk::Block('(', a) => self.sum(a)?,
            Tk::Id(n) => match n.s() {
                "pi" => Cx::Num(std::f32::consts::PI),
                "e" => Cx::Num(std::f32::consts::E),
                "infinity" => Cx::Num(f32::INFINITY),
                "-infinity" => Cx::Num(f32::NEG_INFINITY),
                _ => return None,
            },
            Tk::Func(n, a) => {
                let args = || -> Option<Vec<Cx>> { commas(a).map(|x| self.sum(x)).collect() };
                let n1 = |f: fn(f32) -> f32| -> Option<Cx> {
                    let c = self.sum(a)?;
                    if c.pct() {
                        return None;
                    }
                    Some(if c.is_num() { Cx::Num(f(c.eval(0.0))) } else { Cx::Lin(f(c.eval(0.0)), 0.0) })
                };
                match n.s() {
                    "calc" | "-webkit-calc" => self.sum(a)?,
                    "min" => fold(Cx::Min(args()?)),
                    "max" => fold(Cx::Max(args()?)),
                    "clamp" => {
                        let mut v = args()?;
                        if v.len() != 3 {
                            return None;
                        }
                        let hi = v.pop()?;
                        let m = v.pop()?;
                        fold(Cx::Max(vec![v.pop()?, fold(Cx::Min(vec![m, hi]))]))
                    }
                    "abs" => n1(f32::abs)?,
                    "sign" => n1(f32::signum)?,
                    "sqrt" => n1(f32::sqrt)?,
                    "exp" => n1(f32::exp)?,
                    "sin" => n1(|v| v.to_radians().sin())?,
                    "cos" => n1(|v| v.to_radians().cos())?,
                    "tan" => n1(|v| v.to_radians().tan())?,
                    "round" | "mod" | "rem" | "pow" | "hypot" | "log" | "atan2" => {
                        let v = args().or_else(|| commas(a).skip(1).map(|x| self.sum(x)).collect())?;
                        let x = v.first()?.eval(0.0);
                        let y = v.get(1).map_or(1.0, |y| y.eval(0.0));
                        let r = match n.s() {
                            "round" => (x / y).round() * y,
                            "mod" => x.rem_euclid(y),
                            "rem" => x % y,
                            "pow" => x.powf(y),
                            "hypot" => x.hypot(y),
                            "log" => {
                                if v.len() > 1 {
                                    x.log(y)
                                } else {
                                    x.ln()
                                }
                            }
                            _ => x.atan2(y).to_degrees(),
                        };
                        if v[0].is_num() {
                            Cx::Num(r)
                        } else {
                            Cx::Lin(r, 0.0)
                        }
                    }
                    "env" => a
                        .iter()
                        .skip_while(|k| !matches!(k, Tk::Comma))
                        .nth(1)
                        .and_then(|k| self.math(k))
                        .unwrap_or(Cx::Lin(0.0, 0.0)),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
    fn sum(&self, t: &[Tk]) -> Option<Cx> {
        let mut out: Vec<(f32, Cx)> = vec![];
        let mut sign = 1.0;
        let mut i = 0;
        loop {
            let mut x = self.math(t.get(i)?)?;
            i += 1;
            while let Some(Tk::Op('*') | Tk::Slash) = t.get(i) {
                let div = matches!(t[i], Tk::Slash);
                let y = self.math(t.get(i + 1)?)?;
                i += 2;
                if div {
                    if !y.is_num() {
                        if x.is_num() {
                            return None;
                        }
                        x = Cx::Num(x.eval(0.0) / y.eval(0.0));
                        continue;
                    }
                    x = scale(x, 1.0 / y.eval(0.0));
                } else if y.is_num() {
                    x = scale(x, y.eval(0.0));
                } else if x.is_num() {
                    x = scale(y, x.eval(0.0));
                } else {
                    return None;
                }
            }
            out.push((sign, x));
            match t.get(i) {
                None => break,
                Some(Tk::Op('+')) => sign = 1.0,
                Some(Tk::Op('-')) => sign = -1.0,
                Some(Tk::Num(_) | Tk::Dim(..) | Tk::Pct(_)) => {
                    sign = 1.0;
                    continue;
                }
                _ => return None,
            }
            i += 1;
        }
        if out.len() == 1 {
            return Some(out.pop()?.1);
        }
        if out.iter().all(|x| matches!(x.1, Cx::Num(_))) {
            return Some(Cx::Num(out.iter().map(|x| x.0 * x.1.eval(0.0)).sum()));
        }
        if out.iter().any(|x| x.1.is_num()) {
            return None;
        }
        if out.iter().all(|x| matches!(x.1, Cx::Lin(..))) {
            let (mut a, mut b) = (0.0, 0.0);
            for (s, x) in out {
                if let Cx::Lin(p, q) = x {
                    a += s * p;
                    b += s * q;
                }
            }
            return Some(Cx::Lin(a, b));
        }
        Some(Cx::Sum(out))
    }
    pub fn number(&self, t: &Tk) -> Option<f32> {
        match t {
            Tk::Num(n) => Some(*n),
            Tk::Pct(p) => Some(p / 100.0),
            Tk::Func(..) => self.math(t).filter(|c| c.is_num()).map(|c| c.eval(0.0)),
            _ => None,
        }
    }
    /// Resolves relative units inside a token list.
    fn fix(&self, t: &Toks) -> Toks {
        fn need(t: &[Tk]) -> bool {
            t.iter().any(|k| match k {
                Tk::Dim(_, u) => !matches!(u, Unit::Px | Unit::Deg | Unit::S | Unit::Fr | Unit::Dpi),
                Tk::Func(_, a) | Tk::Block(_, a) => {
                    need(a) || matches!(k.func(), Some(("calc" | "min" | "max" | "clamp" | "env", _)))
                }
                _ => false,
            })
        }
        if !need(t) {
            return t.clone();
        }
        t.iter()
            .map(|k| match k {
                Tk::Dim(v, u) if !matches!(u, Unit::Deg | Unit::S | Unit::Fr | Unit::Dpi) => {
                    Tk::Dim(self.dim(*v, *u), Unit::Px)
                }
                Tk::Func(n, a) => {
                    if matches!(n.s(), "calc" | "min" | "max" | "clamp" | "env") {
                        if let Some(c) = self.math(k) {
                            if c.is_num() {
                                return Tk::Num(c.eval(0.0));
                            }
                            if !c.pct() {
                                let deg = a.iter().any(|x| matches!(x, Tk::Dim(_, Unit::Deg)));
                                return Tk::Dim(
                                    c.eval(0.0),
                                    if deg {
                                        Unit::Deg
                                    } else if a.iter().any(|x| matches!(x, Tk::Dim(_, Unit::S))) {
                                        Unit::S
                                    } else {
                                        Unit::Px
                                    },
                                );
                            }
                        }
                    }
                    Tk::Func(*n, self.fix(a))
                }
                Tk::Block(c, a) => Tk::Block(*c, self.fix(a)),
                k => k.clone(),
            })
            .collect()
    }
}
fn scale(c: Cx, k: f32) -> Cx {
    match c {
        Cx::Lin(a, b) => Cx::Lin(a * k, b * k),
        Cx::Num(a) => Cx::Num(a * k),
        c => Cx::Sum(vec![(k, c)]),
    }
}
fn fold(c: Cx) -> Cx {
    if c.is_num() {
        Cx::Num(c.eval(0.0))
    } else if !c.pct() {
        Cx::Lin(c.eval(0.0), 0.0)
    } else {
        c
    }
}

static COLORS: &str = "aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc bisque ffe4c4 black 000000 blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 cadetblue 5f9ea0 chartreuse 7fff00 chocolate d2691e coral ff7f50 cornflowerblue 6495ed cornsilk fff8dc crimson dc143c cyan 00ffff darkblue 00008b darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 darkgrey a9a9a9 darkkhaki bdb76b darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 darksalmon e9967a darkseagreen 8fbc8f darkslateblue 483d8b darkslategray 2f4f4f darkslategrey 2f4f4f darkturquoise 00ced1 darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dimgrey 696969 dodgerblue 1e90ff firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc ghostwhite f8f8ff gold ffd700 goldenrod daa520 gray 808080 green 008000 greenyellow adff2f grey 808080 honeydew f0fff0 hotpink ff69b4 indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa lavenderblush fff0f5 lawngreen 7cfc00 lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff lightgoldenrodyellow fafad2 lightgray d3d3d3 lightgreen 90ee90 lightgrey d3d3d3 lightpink ffb6c1 lightsalmon ffa07a lightseagreen 20b2aa lightskyblue 87cefa lightslategray 778899 lightslategrey 778899 lightsteelblue b0c4de lightyellow ffffe0 lime 00ff00 limegreen 32cd32 linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa mediumblue 0000cd mediumorchid ba55d3 mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee mediumspringgreen 00fa9a mediumturquoise 48d1cc mediumvioletred c71585 midnightblue 191970 mintcream f5fffa mistyrose ffe4e1 moccasin ffe4b5 navajowhite ffdead navy 000080 oldlace fdf5e6 olive 808000 olivedrab 6b8e23 orange ffa500 orangered ff4500 orchid da70d6 palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 purple 800080 rebeccapurple 663399 red ff0000 rosybrown bc8f8f royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 sandybrown f4a460 seagreen 2e8b57 seashell fff5ee sienna a0522d silver c0c0c0 skyblue 87ceeb slateblue 6a5acd slategray 708090 slategrey 708090 snow fffafa springgreen 00ff7f steelblue 4682b4 tan d2b48c teal 008080 thistle d8bfd8 tomato ff6347 turquoise 40e0d0 violet ee82ee wheat f5deb3 white ffffff whitesmoke f5f5f5 yellow ffff00 yellowgreen 9acd32 canvas ffffff canvastext 000000 linktext 0000ee visitedtext 551a8b activetext ff0000 buttonface efefef buttontext 000000 buttonborder 767676 field ffffff fieldtext 000000 highlight 3367d1 highlighttext ffffff graytext 808080 mark ffff00 marktext 000000 selecteditem 3367d1 accentcolor 0075ff accentcolortext ffffff";
fn hex(h: &str) -> Option<Color> {
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(match h.len() {
        3 => Color((v >> 8 & 15) * 0x11000000 | (v >> 4 & 15) * 0x110000 | (v & 15) * 0x1100 | 255),
        4 => {
            let c = |s: u32| ((v >> s & 15) * 17) as u8;
            Color::new(c(12), c(8), c(4), c(0))
        }
        6 => Color(v << 8 | 255),
        8 => {
            let b = v.to_be_bytes();
            Color::new(b[0], b[1], b[2], b[3])
        }
        _ => return None,
    })
}
fn named(s: &str) -> Option<Color> {
    thread_local! { static M: HashMap<&'static str, Color> = { let mut m = HashMap::new(); let mut it = COLORS.split(' '); while let (Some(k), Some(v)) = (it.next(), it.next()) { m.insert(k, hex(v).unwrap()); } m.insert("transparent", Color::NONE); m.insert("currentcolor", Color::CURRENT); m }; }
    M.with(|m| m.get(s).copied())
}
fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let f = |n: f32| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}
fn gamma(v: f32) -> f32 {
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}
fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}
fn oklab(l: f32, a: f32, b: f32) -> [f32; 3] {
    let x = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let y = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let z = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * x - 3.3077115913 * y + 0.2309699292 * z,
        -1.2684380046 * x + 2.6097574011 * y - 0.3413193965 * z,
        -0.0041960863 * x - 0.7034186147 * y + 1.7076147010 * z,
    ]
    .map(gamma)
}
fn to_oklab(c: Color) -> [f32; 3] {
    let [r, g, b, _] = c.rgba().map(|v| linear(v as f32 / 255.0));
    let x = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let y = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let z = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * x + 0.7936177850 * y - 0.0040720468 * z,
        1.9779984951 * x - 2.4285922050 * y + 0.4505937099 * z,
        0.0259040371 * x + 0.7827717662 * y - 0.8086757660 * z,
    ]
}
fn lab(l: f32, a: f32, b: f32) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let f = |t: f32| if t > 6.0 / 29.0 { t * t * t } else { (t - 4.0 / 29.0) * 108.0 / 841.0 };
    let (x, y, z) = (f(fy + a / 500.0) * 0.9643, f(fy), f(fy - b / 200.0) * 0.8251);
    [3.1341 * x - 1.6169 * y - 0.4906 * z, -0.9788 * x + 1.9161 * y + 0.0335 * z, 0.0719 * x - 0.2290 * y + 1.4052 * z]
        .map(gamma)
}
pub fn color(t: &Tk) -> Option<Color> {
    match t {
        Tk::Color(c) => Some(*c),
        Tk::Hash(h) => hex(h),
        Tk::Id(n) => named(n.s()).or_else(|| named(&n.s().to_ascii_lowercase())),
        Tk::Func(n, a) => {
            let cx = Ctx { em: 16.0, rem: 16.0, vw: 0.0, vh: 0.0, lh: 0.0 };
            let v: Vec<&Tk> = a.iter().filter(|k| !matches!(k, Tk::Comma | Tk::Slash)).collect();
            // `full` is what 100% stands for.
            let g = |i: usize, full: f32| -> Option<f32> {
                match v.get(i)? {
                    Tk::Num(n) => Some(*n),
                    Tk::Pct(p) => Some(p / 100.0 * full),
                    Tk::Dim(d, Unit::Deg) => Some(*d),
                    Tk::Id(n) if n.s() == "none" => Some(0.0),
                    k => match cx.len(k)? {
                        Len::Num(n) | Len::Px(n) => Some(n),
                        Len::Pct(p) => Some(p / 100.0 * full),
                        _ => None,
                    },
                }
            };
            let al = |i: usize| if v.len() > i { g(i, 1.0).map(|a| a.clamp(0.0, 1.0)) } else { Some(1.0) };
            let polar = |c: f32, h: f32| {
                let r = h.to_radians();
                (c * r.cos(), c * r.sin())
            };
            if v.first().is_some_and(|k| k.id() == "from") {
                return color(v.get(1)?);
            }
            let (c, a) = match n.s() {
                "rgb" | "rgba" => ([g(0, 255.0)? / 255.0, g(1, 255.0)? / 255.0, g(2, 255.0)? / 255.0], al(3)?),
                "hsl" | "hsla" => (
                    hsl(g(0, 360.0)?, (g(1, 100.0)? / 100.0).clamp(0.0, 1.0), (g(2, 100.0)? / 100.0).clamp(0.0, 1.0)),
                    al(3)?,
                ),
                "hwb" => {
                    let (w, b) = (g(1, 100.0)? / 100.0, g(2, 100.0)? / 100.0);
                    let k = if w + b > 1.0 {
                        let s = w + b;
                        [w / s; 3]
                    } else {
                        hsl(g(0, 360.0)?, 1.0, 0.5).map(|c| c * (1.0 - w - b) + w)
                    };
                    (k, al(3)?)
                }
                "oklab" => (oklab(g(0, 1.0)?, g(1, 0.4)?, g(2, 0.4)?), al(3)?),
                "oklch" => {
                    let (a, b) = polar(g(1, 0.4)?, g(2, 360.0)?);
                    (oklab(g(0, 1.0)?, a, b), al(3)?)
                }
                "lab" => (lab(g(0, 100.0)?, g(1, 125.0)?, g(2, 125.0)?), al(3)?),
                "lch" => {
                    let (a, b) = polar(g(1, 150.0)?, g(2, 360.0)?);
                    (lab(g(0, 100.0)?, a, b), al(3)?)
                }
                "color" => {
                    let c = [g(1, 1.0)?, g(2, 1.0)?, g(3, 1.0)?];
                    (if v[0].id() == "srgb-linear" { c.map(gamma) } else { c }, al(4)?)
                }
                "light-dark" => return color(commas(a).next()?.first()?),
                "color-mix" => {
                    let mut p = commas(a);
                    let sp = p.next()?.get(1)?.id();
                    let side = |s: &[Tk]| -> Option<(Color, Option<f32>)> {
                        Some((
                            s.iter().find_map(color)?,
                            s.iter().find_map(|k| if let Tk::Pct(p) = k { Some(p / 100.0) } else { None }),
                        ))
                    };
                    let ((a, pa), (b, pb)) = (side(p.next()?)?, side(p.next()?)?);
                    let t = match (pa, pb) {
                        (Some(a), Some(b)) => b / (a + b),
                        (Some(a), None) => 1.0 - a,
                        (None, Some(b)) => b,
                        _ => 0.5,
                    };
                    if a == Color::CURRENT || b == Color::CURRENT {
                        return Some(if a == Color::CURRENT {
                            if t > 0.5 {
                                b
                            } else {
                                a
                            }
                        } else if t < 0.5 {
                            a
                        } else {
                            b
                        });
                    }
                    if sp.starts_with("ok") && a.a() > 0 && b.a() > 0 {
                        let (x, y) = (to_oklab(a), to_oklab(b));
                        let (aa, ba) = (a.a() as f32 / 255.0, b.a() as f32 / 255.0);
                        let al = aa + (ba - aa) * t;
                        let m = |i: usize| (x[i] * aa * (1.0 - t) + y[i] * ba * t) / al;
                        let c = oklab(m(0), m(1), m(2));
                        return Some(Color::f(c[0], c[1], c[2], al));
                    }
                    return Some(a.mix(b, t));
                }
                _ => return None,
            };
            Some(Color::f(c[0], c[1], c[2], a))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- lexing
pub struct Lx<'a> {
    pub s: &'a str,
    pub i: usize,
}
fn ident_ch(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 128
}
impl<'a> Lx<'a> {
    pub fn new(s: &'a str) -> Lx<'a> {
        Lx { s, i: 0 }
    }
    fn b(&self) -> u8 {
        *self.s.as_bytes().get(self.i).unwrap_or(&0)
    }
    fn at(&self, k: usize) -> u8 {
        *self.s.as_bytes().get(self.i + k).unwrap_or(&0)
    }
    fn end(&self) -> bool {
        self.i >= self.s.len()
    }
    /// Skips white space and comments; true if anything was skipped.
    fn ws(&mut self) -> bool {
        let st = self.i;
        loop {
            match self.b() {
                b' ' | b'\t' | b'\n' | b'\r' | 12 => self.i += 1,
                b'/' if self.at(1) == b'*' => {
                    self.i = self.s[self.i + 2..].find("*/").map_or(self.s.len(), |e| self.i + e + 4)
                }
                b'<' if self.s[self.i..].starts_with("<!--") => self.i += 4,
                b'-' if self.s[self.i..].starts_with("-->") => self.i += 3,
                _ => return self.i > st,
            }
        }
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.b() == c && !self.end() {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn starts_ident(&self) -> bool {
        let c = self.b();
        c.is_ascii_alphabetic()
            || c == b'_'
            || c >= 128
            || c == b'\\' && self.at(1) != b'\n' && self.at(1) != 0
            || c == b'-'
                && (self.at(1) == b'-'
                    || self.at(1) == b'_'
                    || self.at(1).is_ascii_alphabetic()
                    || self.at(1) >= 128
                    || self.at(1) == b'\\')
    }
    fn escape(&mut self, o: &mut String) {
        let mut n = 0;
        let mut v = 0u32;
        while n < 6 && self.b().is_ascii_hexdigit() {
            v = v * 16 + (self.b() as char).to_digit(16).unwrap();
            self.i += 1;
            n += 1;
        }
        if n > 0 {
            if matches!(self.b(), b' ' | b'\n' | b'\t') {
                self.i += 1;
            }
            o.push(char::from_u32(v).filter(|c| *c != '\0').unwrap_or('\u{fffd}'));
        } else if let Some(c) = self.s[self.i..].chars().next() {
            self.i += c.len_utf8();
            o.push(c);
        }
    }
    fn ident(&mut self) -> std::borrow::Cow<'a, str> {
        let st = self.i;
        while ident_ch(self.b()) {
            self.i += 1;
        }
        if self.b() != b'\\' {
            return self.s[st..self.i].into();
        }
        let mut o = String::from(&self.s[st..self.i]);
        loop {
            if self.b() == b'\\' {
                self.i += 1;
                self.escape(&mut o);
            } else if ident_ch(self.b()) {
                let s = self.i;
                while ident_ch(self.b()) {
                    self.i += 1;
                }
                o.push_str(&self.s[s..self.i]);
            } else {
                return o.into();
            }
        }
    }
    fn string(&mut self, q: u8) -> String {
        let mut o = String::new();
        let mut st = self.i;
        loop {
            match self.b() {
                0 if self.end() => break,
                c if c == q => {
                    o.push_str(&self.s[st..self.i]);
                    self.i += 1;
                    return o;
                }
                b'\n' => break,
                b'\\' => {
                    o.push_str(&self.s[st..self.i]);
                    self.i += 1;
                    if self.b() == b'\n' {
                        self.i += 1;
                    } else {
                        self.escape(&mut o);
                    }
                    st = self.i;
                }
                _ => self.i += 1,
            }
        }
        o.push_str(&self.s[st..self.i]);
        o
    }
    /// Reads component values up to an unnested `;`, `}`, `)`, `]` or `{`.
    pub fn values(&mut self, stop_block: bool) -> Vec<Tk> {
        let mut o = vec![];
        loop {
            self.ws();
            if self.end() {
                return o;
            }
            let c = self.b();
            let t = match c {
                b';' | b'}' | b')' | b']' => return o,
                b'{' if stop_block => return o,
                b',' => {
                    self.i += 1;
                    Tk::Comma
                }
                b'/' => {
                    self.i += 1;
                    Tk::Slash
                }
                b'"' | b'\'' => {
                    self.i += 1;
                    Tk::Str(self.string(c).into())
                }
                b'(' | b'[' | b'{' => {
                    self.i += 1;
                    let mut v = self.values(false);
                    while self.b() == b';' {
                        self.i += 1;
                        v.push(Tk::Op(';'));
                        v.extend(self.values(false));
                    }
                    self.i = (self.i + 1).min(self.s.len());
                    Tk::Block(c as char, v.into())
                }
                b'#' if ident_ch(self.at(1)) || self.at(1) == b'\\' => {
                    self.i += 1;
                    let h = self.ident();
                    Tk::Hash(h.into())
                }
                b'0'..=b'9' | b'.' | b'+' | b'-'
                    if c.is_ascii_digit()
                        || self.at(1).is_ascii_digit()
                        || (self.at(1) == b'.' && self.at(2).is_ascii_digit()) =>
                {
                    let st = self.i;
                    self.i += 1;
                    let mut dot = c == b'.';
                    while self.b().is_ascii_digit() || (!dot && self.b() == b'.' && self.at(1).is_ascii_digit()) {
                        if self.b() == b'.' {
                            dot = true;
                        }
                        self.i += 1;
                    }
                    if matches!(self.b(), b'e' | b'E')
                        && (self.at(1).is_ascii_digit()
                            || matches!(self.at(1), b'+' | b'-') && self.at(2).is_ascii_digit())
                    {
                        self.i += 2;
                        while self.b().is_ascii_digit() {
                            self.i += 1;
                        }
                    }
                    let n: f32 = self.s[st..self.i].parse().unwrap_or(0.0);
                    if self.eat(b'%') {
                        Tk::Pct(n)
                    } else if self.starts_ident() {
                        let u = self.ident().to_ascii_lowercase();
                        use Unit::*;
                        let (k, u) = match &*u {
                            "px" => (1.0, Px),
                            "em" => (1.0, Em),
                            "rem" => (1.0, Rem),
                            "ex" => (1.0, Ex),
                            "ch" => (1.0, Ch),
                            "lh" | "rlh" => (1.0, Lh),
                            "vw" | "svw" | "lvw" | "dvw" | "vi" => (1.0, Vw),
                            "vh" | "svh" | "lvh" | "dvh" | "vb" => (1.0, Vh),
                            "vmin" => (1.0, Vmin),
                            "vmax" => (1.0, Vmax),
                            "pt" => (4.0 / 3.0, Px),
                            "pc" => (16.0, Px),
                            "in" => (96.0, Px),
                            "cm" => (96.0 / 2.54, Px),
                            "mm" => (96.0 / 25.4, Px),
                            "q" => (96.0 / 101.6, Px),
                            "deg" => (1.0, Deg),
                            "rad" => (180.0 / std::f32::consts::PI, Deg),
                            "grad" => (0.9, Deg),
                            "turn" => (360.0, Deg),
                            "s" => (1.0, S),
                            "ms" => (0.001, S),
                            "fr" => (1.0, Fr),
                            "dppx" | "x" => (1.0, Dpi),
                            "dpi" => (1.0 / 96.0, Dpi),
                            "dpcm" => (2.54 / 96.0, Dpi),
                            "cqw" | "cqi" | "cqh" | "cqb" | "cqmin" | "cqmax" => (1.0, Cq),
                            _ => {
                                o.push(Tk::Num(n));
                                o.push(Tk::Id(Name::new(&u)));
                                continue;
                            }
                        };
                        Tk::Dim(n * k, u)
                    } else {
                        Tk::Num(n)
                    }
                }
                _ if self.starts_ident() => {
                    let n = self.ident();
                    if self.b() == b'(' {
                        self.i += 1;
                        let l = n.to_ascii_lowercase();
                        if l == "url" {
                            self.ws();
                            let q = self.b();
                            let u = if q == b'"' || q == b'\'' {
                                self.i += 1;
                                self.string(q)
                            } else {
                                let mut o = String::new();
                                while !self.end() && self.b() != b')' {
                                    if self.b() == b'\\' {
                                        self.i += 1;
                                        self.escape(&mut o);
                                    } else {
                                        let c = self.s[self.i..].chars().next().unwrap();
                                        o.push(c);
                                        self.i += c.len_utf8();
                                    }
                                }
                                o.trim_end().to_string()
                            };
                            while !self.end() && self.b() != b')' {
                                self.i += 1;
                            }
                            self.eat(b')');
                            Tk::Url(u.into())
                        } else {
                            let mut a = self.values(false);
                            while self.b() == b';' {
                                self.i += 1;
                                a.extend(self.values(false));
                            }
                            self.eat(b')');
                            let k = Tk::Func(Name::new(if l.starts_with("--") { &n } else { &l }), a.into());
                            if matches!(
                                &*l,
                                "rgb" | "rgba" | "hsl" | "hsla" | "hwb" | "lab" | "lch" | "oklab" | "oklch"
                            ) {
                                color(&k).map_or(k, Tk::Color)
                            } else {
                                k
                            }
                        }
                    } else if n.starts_with("--") || n.bytes().all(|c| !c.is_ascii_uppercase()) {
                        Tk::Id(Name::new(&n))
                    } else {
                        let l = n.to_ascii_lowercase();
                        Tk::Id(Name::new(if K::parse(&l).is_some() || named(&l).is_some() { &l } else { &n }))
                    }
                }
                _ => {
                    let ch = self.s[self.i..].chars().next().unwrap();
                    self.i += ch.len_utf8();
                    Tk::Op(ch)
                }
            };
            o.push(t);
        }
    }
    /// Skips a declaration or rule that cannot be parsed.
    fn skip(&mut self, block: bool) {
        let mut d = 0;
        while !self.end() {
            match self.b() {
                b'"' | b'\'' => {
                    let q = self.b();
                    self.i += 1;
                    self.string(q);
                    continue;
                }
                b'\\' => self.i += 1,
                b'/' if self.at(1) == b'*' => {
                    self.ws();
                    continue;
                }
                b'{' | b'(' | b'[' => d += 1,
                b'}' | b')' | b']' => {
                    if d == 0 {
                        return;
                    }
                    d -= 1;
                    if d == 0 && block && self.b() == b'}' {
                        self.i += 1;
                        return;
                    }
                }
                b';' if d == 0 => {
                    self.i += 1;
                    return;
                }
                _ => {}
            }
            self.i += 1;
        }
        self.i = self.i.min(self.s.len());
    }
}
pub fn tokens(s: &str) -> Vec<Tk> {
    let mut l = Lx::new(s);
    let mut v = l.values(false);
    while !l.end() {
        l.i += 1;
        v.extend(l.values(false));
    }
    v
}
/// Finds the start of a nested rule versus a declaration inside a block.
fn is_nested(l: &Lx) -> bool {
    let b = l.s.as_bytes();
    let mut i = l.i;
    if matches!(b[i], b'&' | b'.' | b'#' | b'>' | b'+' | b'~' | b'[' | b':' | b'*') {
        return true;
    }
    let mut colon = false;
    let mut par = 0;
    while i < b.len() {
        match b[i] {
            b'{' => {
                return !colon
                    || par == 0 && b[l.i..i].iter().filter(|c| **c == b'-').count() < 2 && !b[l.i..].starts_with(b"--")
            }
            b';' | b'}' => return false,
            b':' => {
                if i + 1 < b.len() && b[i + 1] == b' ' {
                    return false;
                }
                colon = true
            }
            b'(' => par += 1,
            b')' => par -= 1,
            _ => {}
        }
        i += 1;
    }
    false
}

// ---------------------------------------------------------------- selectors
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ps {
    Root,
    FirstChild,
    LastChild,
    OnlyChild,
    FirstType,
    LastType,
    OnlyType,
    Empty,
    Link,
    Hover,
    Active,
    Focus,
    FocusWithin,
    Checked,
    Disabled,
    Enabled,
    Required,
    Optional,
    ReadOnly,
    ReadWrite,
    Placeholder,
    Target,
    Defined,
    Indeterminate,
    Valid,
    Invalid,
    Host,
    Never,
    Default,
    Scope,
    Open,
    Modal,
}
#[derive(Clone, Debug)]
pub enum Sm {
    Tag(Name),
    Id(Name),
    Class(Name),
    Attr(Name, u8, Box<str>, bool),
    Ps(Ps),
    Not(Rc<[Sel]>),
    Is(Rc<[Sel]>),
    Has(Rc<[(u8, Sel)]>),
    Nth(i32, i32, bool, bool, Option<Rc<[Sel]>>),
    Lang(Box<str>),
    Dir(bool),
    HostIs(Rc<[Sel]>),
    Slotted(Rc<[Sel]>),
    Nest,
}
/// Compounds right to left; the combinator links to the next one on the left.
#[derive(Clone, Debug)]
pub struct Sel {
    pub parts: Box<[(Box<[Sm]>, u8)]>,
    pub spec: u32,
    /// 0 none, 1 before, 2 after, 3 placeholder, 4 marker, 5 selection, 6 first-line, 7 first-letter, 8 backdrop, 9 file-selector-button
    pub pseudo: u8,
}
pub fn selectors(s: &str) -> Option<Vec<Sel>> {
    let mut l = Lx::new(s);
    let v = sel_list(&mut l, false)?;
    if l.end() {
        Some(v)
    } else {
        None
    }
}
fn sel_list(l: &mut Lx, forgiving: bool) -> Option<Vec<Sel>> {
    let mut o = vec![];
    loop {
        l.ws();
        if forgiving && matches!(l.b(), b')') {
            return Some(o);
        }
        match selector(l) {
            Some(s) => o.push(s),
            None if forgiving => {
                let mut d = 0;
                while !l.end() {
                    match l.b() {
                        b'(' => d += 1,
                        b')' if d == 0 => break,
                        b')' => d -= 1,
                        b',' if d == 0 => break,
                        _ => {}
                    }
                    l.i += 1;
                }
            }
            None => return None,
        }
        l.ws();
        if !l.eat(b',') {
            return Some(o);
        }
    }
}
fn selector(l: &mut Lx) -> Option<Sel> {
    let mut parts: Vec<(Vec<Sm>, u8)> = vec![];
    let mut spec = 0;
    let mut pseudo = 0;
    loop {
        let mut c: Vec<Sm> = vec![];
        let st = l.i;
        loop {
            match l.b() {
                b'*' => {
                    l.i += 1;
                    if l.b() == b'|' && l.at(1) != b'=' {
                        l.i += 1;
                        continue;
                    }
                }
                b'|' if l.at(1) != b'|' => {
                    l.i += 1;
                }
                b'&' => {
                    l.i += 1;
                    c.push(Sm::Nest);
                    spec += 1 << 10;
                }
                b'#' => {
                    l.i += 1;
                    if !l.starts_ident() {
                        return None;
                    }
                    c.push(Sm::Id(Name::new(&l.ident())));
                    spec += 1 << 20;
                }
                b'.' => {
                    l.i += 1;
                    if !l.starts_ident() {
                        return None;
                    }
                    c.push(Sm::Class(Name::new(&l.ident())));
                    spec += 1 << 10;
                }
                b'[' => {
                    l.i += 1;
                    l.ws();
                    if l.eat(b'*') {
                        l.eat(b'|');
                    }
                    let mut n = l.ident();
                    if l.b() == b'|' && l.at(1) != b'=' {
                        l.i += 1;
                        n = l.ident();
                    }
                    if n.is_empty() {
                        return None;
                    }
                    l.ws();
                    let op = match l.b() {
                        b']' => 0,
                        b'=' => 1,
                        b'~' => 2,
                        b'|' => 3,
                        b'^' => 4,
                        b'$' => 5,
                        b'*' => 6,
                        _ => return None,
                    };
                    let mut v = String::new();
                    let mut ci = false;
                    if op > 0 {
                        if op > 1 {
                            l.i += 1;
                        }
                        if !l.eat(b'=') {
                            return None;
                        }
                        l.ws();
                        let q = l.b();
                        v = if q == b'"' || q == b'\'' {
                            l.i += 1;
                            l.string(q)
                        } else if l.starts_ident() {
                            l.ident().into()
                        } else {
                            return None;
                        };
                        l.ws();
                        if matches!(l.b(), b'i' | b'I') {
                            ci = true;
                            l.i += 1;
                            l.ws();
                        } else if matches!(l.b(), b's' | b'S') {
                            l.i += 1;
                            l.ws();
                        }
                    }
                    if !l.eat(b']') {
                        return None;
                    }
                    if op == 1 && matches!(&*n, "type" | "dir" | "lang" | "method" | "align" | "checked" | "disabled") {
                        ci = true;
                    }
                    c.push(Sm::Attr(Name::new(&n), op, v.into(), ci));
                    spec += 1 << 10;
                }
                b':' => {
                    l.i += 1;
                    let el = l.eat(b':');
                    let n = l.ident().to_ascii_lowercase();
                    let f = l.eat(b'(');
                    if el || matches!(&*n, "before" | "after" | "first-line" | "first-letter") {
                        if n == "slotted" && f {
                            let v = sel_list(l, false)?;
                            if !l.eat(b')') {
                                return None;
                            }
                            c.push(Sm::Slotted(v.into()));
                            spec += 1;
                            continue;
                        }
                        pseudo = match &*n {
                            "before" => 1,
                            "after" => 2,
                            "placeholder" | "-webkit-input-placeholder" | "-moz-placeholder" => 3,
                            "marker" => 4,
                            "selection" | "-moz-selection" => 5,
                            "first-line" => 6,
                            "first-letter" => 7,
                            "backdrop" => 8,
                            "file-selector-button" | "-webkit-file-upload-button" => 9,
                            s if s.starts_with("-webkit-") || f => 99,
                            "cue" | "target-text" | "spelling-error" | "grammar-error" | "details-content"
                            | "view-transition" => 99,
                            _ => return None,
                        };
                        if f {
                            let mut d = 1;
                            while !l.end() && d > 0 {
                                match l.b() {
                                    b'(' => d += 1,
                                    b')' => d -= 1,
                                    _ => {}
                                }
                                l.i += 1;
                            }
                        }
                        spec += 1;
                        continue;
                    }
                    if f {
                        let m = |v: &[Sel]| v.iter().map(|s| s.spec).max().unwrap_or(0);
                        match &*n {
                            "not" => {
                                let v = sel_list(l, false)?;
                                spec += m(&v);
                                c.push(Sm::Not(v.into()));
                            }
                            "is" | "matches" | "-webkit-any" | "-moz-any" | "where" => {
                                let v = sel_list(l, true)?;
                                if n != "where" {
                                    spec += m(&v);
                                }
                                c.push(Sm::Is(v.into()));
                            }
                            "has" => {
                                let mut v: Vec<(u8, Sel)> = vec![];
                                loop {
                                    l.ws();
                                    let k = match l.b() {
                                        b'>' => {
                                            l.i += 1;
                                            b'>'
                                        }
                                        b'+' => {
                                            l.i += 1;
                                            b'+'
                                        }
                                        b'~' => {
                                            l.i += 1;
                                            b'~'
                                        }
                                        _ => b' ',
                                    };
                                    l.ws();
                                    let s = selector(l)?;
                                    v.push((k, s));
                                    l.ws();
                                    if !l.eat(b',') {
                                        break;
                                    }
                                }
                                spec += v.iter().map(|s| s.1.spec).max().unwrap_or(0);
                                c.push(Sm::Has(v.into()));
                            }
                            "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
                                let (a, b) = nth(l)?;
                                l.ws();
                                let mut of = None;
                                if l.s[l.i..].starts_with("of ") {
                                    l.i += 3;
                                    let v = sel_list(l, false)?;
                                    spec += m(&v);
                                    of = Some(v.into());
                                }
                                c.push(Sm::Nth(a, b, n.contains("last"), n.contains("type"), of));
                                spec += 1 << 10;
                            }
                            "lang" => {
                                l.ws();
                                let q = l.b();
                                let v = if q == b'"' {
                                    l.i += 1;
                                    l.string(q)
                                } else {
                                    l.ident().into()
                                };
                                c.push(Sm::Lang(v.into()));
                                spec += 1 << 10;
                            }
                            "dir" => {
                                l.ws();
                                c.push(Sm::Dir(l.ident() == "rtl"));
                                spec += 1 << 10;
                            }
                            "host" => {
                                let v = sel_list(l, false)?;
                                spec += m(&v) + (1 << 10);
                                c.push(Sm::HostIs(v.into()));
                            }
                            "host-context" | "state" | "active-view-transition-type" => {
                                let _ = sel_list(l, true);
                                c.push(Sm::Ps(Ps::Never));
                            }
                            _ => return None,
                        }
                        l.ws();
                        if !l.eat(b')') {
                            return None;
                        }
                        continue;
                    }
                    c.push(Sm::Ps(match &*n {
                        "root" => Ps::Root,
                        "first-child" => Ps::FirstChild,
                        "last-child" => Ps::LastChild,
                        "only-child" => Ps::OnlyChild,
                        "first-of-type" => Ps::FirstType,
                        "last-of-type" => Ps::LastType,
                        "only-of-type" => Ps::OnlyType,
                        "empty" => Ps::Empty,
                        "link" | "any-link" | "-webkit-any-link" => Ps::Link,
                        "visited" => Ps::Never,
                        "hover" => Ps::Hover,
                        "active" => Ps::Active,
                        "focus" | "focus-visible" | "-moz-focusring" => Ps::Focus,
                        "focus-within" => Ps::FocusWithin,
                        "checked" => Ps::Checked,
                        "disabled" => Ps::Disabled,
                        "enabled" => Ps::Enabled,
                        "required" => Ps::Required,
                        "optional" => Ps::Optional,
                        "read-only" => Ps::ReadOnly,
                        "read-write" => Ps::ReadWrite,
                        "placeholder-shown" => Ps::Placeholder,
                        "target" => Ps::Target,
                        "defined" => Ps::Defined,
                        "indeterminate" => Ps::Indeterminate,
                        "valid" | "user-valid" | "in-range" => Ps::Valid,
                        "invalid" | "user-invalid" | "out-of-range" => Ps::Invalid,
                        "host" => Ps::Host,
                        "scope" => Ps::Scope,
                        "default" => Ps::Default,
                        "open" => Ps::Open,
                        "modal" | "popover-open" => Ps::Modal,
                        "fullscreen"
                        | "-webkit-full-screen"
                        | "autofill"
                        | "-webkit-autofill"
                        | "playing"
                        | "paused"
                        | "future"
                        | "past"
                        | "picture-in-picture"
                        | "blank"
                        | "local-link"
                        | "target-within"
                        | "focusring"
                        | "-moz-ui-invalid" => Ps::Never,
                        _ => return None,
                    }));
                    spec += 1 << 10;
                }
                _ if l.starts_ident() && c.is_empty() && st == l.i
                    || l.starts_ident() && l.s.as_bytes().get(l.i.wrapping_sub(1)) == Some(&b'|') =>
                {
                    let n = l.ident();
                    if l.b() == b'|' && l.at(1) != b'|' {
                        l.i += 1;
                        continue;
                    }
                    let lo = n.to_ascii_lowercase();
                    c.push(Sm::Tag(Name::new(
                        if matches!(
                            &*lo,
                            "lineargradient" | "clippath" | "radialgradient" | "foreignobject" | "textpath"
                        ) {
                            &n
                        } else {
                            &lo
                        },
                    )));
                    spec += 1;
                }
                _ => break,
            }
        }
        if l.i == st {
            return None;
        }
        parts.push((c, 0));
        let w = l.ws();
        let k = match l.b() {
            b'>' | b'+' | b'~' => {
                let k = l.b();
                l.i += 1;
                l.ws();
                k
            }
            b',' | b')' | b'{' | 0 => break,
            _ if w => b' ',
            _ => return None,
        };
        if l.end() {
            return None;
        }
        parts.last_mut().unwrap().1 = k;
    }
    // Store right to left with the combinator that leads to the left part.
    let n = parts.len();
    let mut out = Vec::with_capacity(n);
    for i in (0..n).rev() {
        let k = if i > 0 { parts[i - 1].1 } else { 0 };
        out.push((std::mem::take(&mut parts[i].0).into_boxed_slice(), k));
    }
    Some(Sel { parts: out.into(), spec, pseudo })
}
fn nth(l: &mut Lx) -> Option<(i32, i32)> {
    l.ws();
    let st = l.i;
    while !l.end() && l.b() != b')' && !l.s[l.i..].starts_with("of ") {
        l.i += 1;
    }
    let t: String = l.s[st..l.i].chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    Some(match &*t {
        "odd" => (2, 1),
        "even" => (2, 0),
        _ => {
            if let Some((a, b)) = t.split_once('n') {
                (
                    match a {
                        "" | "+" => 1,
                        "-" => -1,
                        _ => a.parse().ok()?,
                    },
                    if b.is_empty() { 0 } else { b.parse().ok()? },
                )
            } else {
                (0, t.parse().ok()?)
            }
        }
    })
}
/// Replaces `&` by the parent rule's selectors.
fn nest(s: &mut Sel, parent: &Rc<[Sel]>, relative: Option<u8>) {
    let mut had = false;
    let m = parent.iter().map(|s| s.spec).max().unwrap_or(0);
    for (c, _) in s.parts.iter_mut() {
        for x in c.iter_mut() {
            match x {
                Sm::Nest => {
                    *x = Sm::Is(parent.clone());
                    s.spec = s.spec - (1 << 10) + m;
                    had = true;
                }
                Sm::Is(v) | Sm::Not(v)
                    if v.iter().any(|s| s.parts.iter().any(|p| p.0.iter().any(|k| matches!(k, Sm::Nest)))) =>
                {
                    let mut w = v.to_vec();
                    for q in w.iter_mut() {
                        nest(q, parent, Some(0));
                    }
                    *v = w.into();
                    had = true;
                }
                _ => {}
            }
        }
    }
    if relative == Some(0) {
        return;
    }
    if !had || relative.is_some() {
        let mut p = s.parts.to_vec();
        p.last_mut().unwrap().1 = relative.unwrap_or(b' ');
        p.push((vec![Sm::Is(parent.clone())].into(), 0));
        s.parts = p.into();
        s.spec += m;
    }
}
pub fn matches(d: &Dom, i: Id, s: &Sel, scope: Id) -> bool {
    from(d, i, s, 0, scope)
}
fn from(d: &Dom, i: Id, s: &Sel, k: usize, scope: Id) -> bool {
    let (c, comb) = &s.parts[k];
    if !c.iter().all(|x| simple(d, i, x, scope)) {
        return false;
    }
    if *comb == 0 {
        return true;
    }
    let prev = |mut i: Id| loop {
        i = d.n(i).prev;
        if i == 0 || d.elem(i).is_some() {
            return i;
        }
    };
    let up = |i: Id| {
        let p = d.n(i).parent;
        if p != 0
            && matches!(d.n(p).data, crate::dom::Data::Fragment(_))
            && scope != 0
            && d.ex(scope).is_some_and(|x| x.shadow == p)
        {
            scope
        } else {
            p
        }
    };
    match comb {
        b'>' => {
            let p = up(i);
            d.elem(p).is_some() && from(d, p, s, k + 1, scope)
        }
        b'+' => {
            let p = prev(i);
            p != 0 && from(d, p, s, k + 1, scope)
        }
        b'~' => {
            let mut p = prev(i);
            while p != 0 {
                if from(d, p, s, k + 1, scope) {
                    return true;
                }
                p = prev(p);
            }
            false
        }
        _ => {
            let mut p = up(i);
            while p != 0 {
                if d.elem(p).is_some() && from(d, p, s, k + 1, scope) {
                    return true;
                }
                p = up(p);
            }
            false
        }
    }
}
fn index(d: &Dom, i: Id, last: bool, ty: bool, of: Option<&[Sel]>) -> i32 {
    if of.is_none() {
        return d.place(i, last, ty);
    }
    let t = d.elem(i).unwrap().tag;
    let mut n = 1;
    let mut p = i;
    loop {
        p = if last { d.n(p).next } else { d.n(p).prev };
        if p == 0 {
            return n;
        }
        if let Some(e) = d.elem(p) {
            if (!ty || e.tag == t) && of.is_none_or(|v| v.iter().any(|s| matches(d, p, s, 0))) {
                n += 1;
            }
        }
    }
}
/// Whether no sibling (of the same type) comes before an element, or after it.
fn at_end(d: &Dom, i: Id, last: bool, ty: bool) -> bool {
    let t = d.elem(i).unwrap().tag;
    let mut p = i;
    for _ in 0..12 {
        p = if last { d.n(p).next } else { d.n(p).prev };
        if p == 0 {
            return true;
        }
        if d.elem(p).is_some_and(|e| !ty || e.tag == t) {
            return false;
        }
    }
    d.place(i, last, ty) == 1
}
/// Whether a control satisfies its constraints, in the simple cases.
pub fn valid(d: &Dom, i: Id) -> bool {
    let v = d.value(i);
    let t = d.attr(i, "type").unwrap_or("");
    if d.attr(i, "required").is_some() && (if matches!(t, "checkbox" | "radio") { !d.checked(i) } else { v.is_empty() })
    {
        return false;
    }
    if v.is_empty() {
        return true;
    }
    let f = |n: &str| d.attr(i, n).and_then(|x| x.parse::<f64>().ok());
    match t {
        "email" => {
            return v
                .split_once('@')
                .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@') && !v.contains(' '))
        }
        "url" => return v.contains(':'),
        "number" | "range" => {
            let Ok(x) = v.parse::<f64>() else { return false };
            return f("min").is_none_or(|m| x >= m) && f("max").is_none_or(|m| x <= m);
        }
        _ => {}
    }
    let n = v.encode_utf16().count() as f64;
    f("minlength").is_none_or(|m| n >= m) && f("maxlength").is_none_or(|m| n <= m)
}
fn simple(d: &Dom, i: Id, x: &Sm, scope: Id) -> bool {
    let e = d.elem(i).unwrap();
    match x {
        Sm::Tag(n) => e.tag == *n,
        Sm::Id(n) => d.attr_n(i, Name::ID) == Some(n.s()),
        Sm::Class(n) => {
            let s = n.s();
            d.attr_n(i, Name::CLASS).is_some_and(|c| c.len() >= s.len() && c.split_ascii_whitespace().any(|x| x == s))
        }
        Sm::Attr(n, op, v, ci) => {
            let Some(a) = d.attr_n(i, *n) else { return false };
            if *op == 0 {
                return true;
            }
            let (la, lv);
            let (a, v): (&str, &str) = if *ci {
                la = a.to_ascii_lowercase();
                lv = v.to_ascii_lowercase();
                (&la, &lv)
            } else {
                (a, v)
            };
            match op {
                1 => a == v,
                2 => a.split_ascii_whitespace().any(|x| x == v),
                3 => a == v || a.starts_with(v) && a.as_bytes().get(v.len()) == Some(&b'-'),
                4 => !v.is_empty() && a.starts_with(v),
                5 => !v.is_empty() && a.ends_with(v),
                _ => !v.is_empty() && a.contains(v),
            }
        }
        Sm::Not(v) => !v.iter().any(|s| matches(d, i, s, scope)),
        Sm::Is(v) => v.iter().any(|s| matches(d, i, s, scope)),
        Sm::Has(v) => v.iter().any(|(k, s)| match k {
            b'>' => d.kid_elems(i).any(|c| matches(d, c, s, scope)),
            b'+' => {
                let mut p = d.n(i).next;
                while p != 0 && d.elem(p).is_none() {
                    p = d.n(p).next;
                }
                p != 0 && matches(d, p, s, scope)
            }
            b'~' => {
                let mut p = d.n(i).next;
                while p != 0 {
                    if d.elem(p).is_some() && matches(d, p, s, scope) {
                        return true;
                    }
                    p = d.n(p).next;
                }
                false
            }
            _ => d.descend(i).any(|c| d.elem(c).is_some() && matches(d, c, s, scope)),
        }),
        Sm::Nth(a, b, last, ty, of) => {
            if let Some(v) = of {
                if !v.iter().any(|s| matches(d, i, s, scope)) {
                    return false;
                }
            }
            let n = index(d, i, *last, *ty, of.as_deref()) - b;
            if *a == 0 {
                n == 0
            } else {
                n % a == 0 && n / a >= 0
            }
        }
        Sm::Lang(l) => {
            let mut p = i;
            while p != 0 {
                if let Some(v) = d.attr(p, "lang") {
                    return v.len() >= l.len()
                        && v[..l.len()].eq_ignore_ascii_case(l)
                        && matches!(v.as_bytes().get(l.len()), None | Some(b'-'));
                }
                p = d.n(p).parent;
            }
            false
        }
        Sm::Dir(r) => {
            let mut p = i;
            while p != 0 {
                if let Some(v) = d.attr(p, "dir") {
                    return (v == "rtl") == *r;
                }
                p = d.n(p).parent;
            }
            !r
        }
        Sm::HostIs(v) => i == scope && v.iter().any(|s| matches(d, i, s, 0)),
        Sm::Slotted(v) => d.elem(d.n(i).parent).is_some() && v.iter().any(|s| matches(d, i, s, 0)),
        Sm::Nest => i == scope || scope == 0 && i == d.html(),
        Sm::Ps(p) => match p {
            Ps::Root => d.n(i).parent == DOC,
            Ps::Scope => {
                if scope != 0 {
                    i == scope
                } else {
                    d.n(i).parent == DOC
                }
            }
            Ps::Host => i == scope,
            Ps::FirstChild => at_end(d, i, false, false),
            Ps::LastChild => at_end(d, i, true, false),
            Ps::OnlyChild => at_end(d, i, false, false) && at_end(d, i, true, false),
            Ps::FirstType => at_end(d, i, false, true),
            Ps::LastType => at_end(d, i, true, true),
            Ps::OnlyType => at_end(d, i, false, true) && at_end(d, i, true, true),
            Ps::Empty => d.kids(i).all(|k| match &d.n(k).data {
                crate::dom::Data::Comment(_) => true,
                crate::dom::Data::Text(t) => t.is_empty(),
                _ => false,
            }),
            Ps::Link => matches!(e.tag.s(), "a" | "area") && d.attr(i, "href").is_some(),
            Ps::Hover => d.hover != 0 && d.contains(i, d.hover),
            Ps::Active => d.active != 0 && d.contains(i, d.active),
            Ps::Focus => d.focus == i,
            Ps::FocusWithin => d.focus != 0 && d.contains(i, d.focus),
            Ps::Checked => {
                matches!(e.tag.s(), "input") && matches!(d.attr(i, "type"), Some("checkbox" | "radio")) && d.checked(i)
                    || e.tag.s() == "option" && d.checked(i)
            }
            Ps::Disabled => d.disabled(i),
            Ps::Enabled => {
                matches!(e.tag.s(), "input" | "button" | "select" | "textarea" | "option" | "fieldset" | "optgroup")
                    && !d.disabled(i)
            }
            Ps::Required => matches!(e.tag.s(), "input" | "select" | "textarea") && d.attr(i, "required").is_some(),
            Ps::Optional => matches!(e.tag.s(), "input" | "select" | "textarea") && d.attr(i, "required").is_none(),
            Ps::ReadWrite | Ps::ReadOnly => {
                let rw = (e.tag.s() == "textarea"
                    || e.tag.s() == "input"
                        && !matches!(
                            d.attr(i, "type"),
                            Some(
                                "checkbox"
                                    | "radio"
                                    | "button"
                                    | "submit"
                                    | "reset"
                                    | "hidden"
                                    | "range"
                                    | "color"
                                    | "file"
                                    | "image"
                            )
                        ))
                    && d.attr(i, "readonly").is_none()
                    && !d.disabled(i)
                    || d.attr(i, "contenteditable").is_some_and(|v| v != "false");
                rw == (*p == Ps::ReadWrite)
            }
            Ps::Placeholder => d.attr(i, "placeholder").is_some() && d.value(i).is_empty(),
            Ps::Target => d.target.is_some() && d.attr(i, "id") == d.target.as_deref(),
            Ps::Defined => !e.tag.s().contains('-') || d.ex(i).is_some_and(|x| x.started),
            Ps::Indeterminate => {
                d.ex(i).is_some_and(|x| x.indeterminate) || e.tag.s() == "progress" && d.attr(i, "value").is_none()
            }
            Ps::Valid | Ps::Invalid => {
                matches!(e.tag.s(), "input" | "select" | "textarea") && valid(d, i) == (*p == Ps::Valid)
                    || e.tag.s() == "form"
                        && d.descend(i).all(|k| !matches!(d.tag(k), "input" | "select" | "textarea") || valid(d, k))
                            == (*p == Ps::Valid)
            }
            Ps::Default => d.attr(i, "checked").is_some() || d.attr(i, "selected").is_some(),
            Ps::Open => matches!(e.tag.s(), "details" | "dialog") && d.attr(i, "open").is_some(),
            Ps::Modal => d.attr(i, "-modal").is_some(),
            Ps::Never => false,
        },
    }
}

// ---------------------------------------------------------------- rules
#[derive(Clone, Debug)]
pub struct Decl {
    pub p: P,
    pub imp: bool,
    pub name: Name,
    pub v: Toks,
}
#[derive(Clone, Debug)]
pub enum Rule {
    Style(Rc<[Sel]>, Rc<str>, Rc<Vec<Decl>>, Vec<Rule>),
    /// kind: 0 media, 1 supports, 2 layer, 3 container, 4 plain group
    Group(u8, Toks, Vec<Rule>),
    Keyframes(Name, Rc<Vec<(f32, Vec<Decl>)>>),
    FontFace(Rc<Vec<Decl>>),
    Import(Rc<str>, Toks),
    LayerOrder(Vec<Name>),
    Property(Name, Option<Toks>),
    Other(Rc<str>),
}
/// Parses a stylesheet.
pub fn sheet(s: &str) -> Vec<Rule> {
    let mut l = Lx::new(s);
    let mut o = vec![];
    rules(&mut l, &mut o, None);
    o
}
fn rules(l: &mut Lx, o: &mut Vec<Rule>, parent: Option<&Rc<[Sel]>>) {
    loop {
        l.ws();
        if l.end() {
            return;
        }
        if l.b() == b'}' {
            if parent.is_none() && o.is_empty() && l.i == 0 {
                l.i += 1;
                continue;
            }
            return;
        }
        if l.b() == b';' {
            l.i += 1;
            continue;
        }
        if l.b() == b'@' {
            at_rule(l, o, parent);
        } else {
            style_rule(l, o, parent);
        }
    }
}
fn style_rule(l: &mut Lx, o: &mut Vec<Rule>, parent: Option<&Rc<[Sel]>>) {
    let st = l.i;
    let mut rel = vec![];
    let v = if parent.is_some() {
        let mut v = vec![];
        let r = loop {
            l.ws();
            let k = match l.b() {
                b'>' | b'+' | b'~' => {
                    let k = l.b();
                    l.i += 1;
                    l.ws();
                    Some(k)
                }
                _ => None,
            };
            match selector(l) {
                Some(s) => {
                    v.push(s);
                    rel.push(k);
                }
                None => break None,
            }
            l.ws();
            if !l.eat(b',') {
                break Some(());
            }
        };
        r.map(|_| v)
    } else {
        sel_list(l, false)
    };
    l.ws();
    let (Some(mut v), b'{') = (v, l.b()) else {
        l.i = st;
        l.skip(true);
        return;
    };
    let txt: Rc<str> = l.s[st..l.i].trim().into();
    if let Some(p) = parent {
        for (s, r) in v.iter_mut().zip(rel) {
            nest(s, p, r);
        }
    }
    l.i += 1;
    let v: Rc<[Sel]> = v.into();
    let mut nested = vec![];
    let d = block(l, Some((&mut nested, &v)));
    l.eat(b'}');
    o.push(Rule::Style(v, txt, Rc::new(d), nested));
}
/// Declarations of a block, collecting nested rules when allowed.
fn block(l: &mut Lx, mut nested: Option<(&mut Vec<Rule>, &Rc<[Sel]>)>) -> Vec<Decl> {
    let mut o: Vec<Decl> = vec![];
    loop {
        l.ws();
        if l.end() || l.b() == b'}' {
            o.shrink_to_fit();
            return o;
        }
        if l.eat(b';') {
            continue;
        }
        if let Some((r, p)) = &mut nested {
            if l.b() == b'@' {
                at_rule(l, r, Some(p));
                continue;
            }
            if is_nested(l) {
                style_rule(l, r, Some(p));
                continue;
            }
        } else if l.b() == b'@' {
            l.skip(true);
            continue;
        }
        if !l.starts_ident() {
            l.skip(false);
            continue;
        }
        let n = l.ident();
        l.ws();
        if !l.eat(b':') {
            l.skip(false);
            continue;
        }
        let st = l.i;
        let mut v = l.values(false);
        if !matches!(l.b(), b';' | b'}') && !l.end() {
            l.i = st;
            l.skip(false);
            continue;
        }
        let mut imp = false;
        if v.len() >= 2 && v[v.len() - 1].id().eq_ignore_ascii_case("important") && v[v.len() - 2] == Tk::Op('!') {
            imp = true;
            v.truncate(v.len() - 2);
        }
        declare(&n, v, imp, &mut o);
    }
}
fn has_var(t: &[Tk]) -> bool {
    t.iter().any(|k| match k {
        Tk::Func(n, a) => matches!(n.s(), "var" | "attr") && n.s() == "var" || has_var(a),
        Tk::Block(_, a) => has_var(a),
        _ => false,
    })
}
/// Validates one declaration and appends its longhands.
pub fn declare(n: &str, v: Vec<Tk>, imp: bool, o: &mut Vec<Decl>) -> bool {
    if n.starts_with("--") {
        o.push(Decl { p: P::Custom, imp, name: Name::new(n), v: v.into() });
        return true;
    }
    let l;
    let n = if n.bytes().any(|c| c.is_ascii_uppercase()) {
        l = n.to_ascii_lowercase();
        &l
    } else {
        n
    };
    let Some(p) = P::parse(n) else { return false };
    if v.is_empty() {
        return false;
    }
    let v: Toks = v.into();
    // Sides named by the direction of text are marked, and swapped when the
    // style turns out to be right-to-left.
    let side = n.contains("-inline") && !n.ends_with("inline-size") || n.contains("-start-") || n.contains("-end-");
    let z = Name::new(if side { "~" } else { "" });
    if p.ty() == Ty::Short && p != P::All {
        if has_var(&v) {
            o.push(Decl { p, imp, name: z, v });
            return true;
        }
        let Some(e) = expand(p, &v) else { return false };
        if !e.iter().all(|(p, v)| check(*p, v)) {
            return false;
        }
        o.extend(e.into_iter().map(|(p, v)| Decl { p, imp, name: z, v }));
        return true;
    }
    if p == P::All || has_var(&v) || check(p, &v) {
        o.push(Decl { p, imp, name: z, v });
        return true;
    }
    false
}
fn wide(v: &[Tk]) -> Option<&'static str> {
    if v.len() == 1 {
        let s = v[0].id();
        if matches!(s, "inherit" | "initial" | "unset" | "revert" | "revert-layer") {
            return Some(s);
        }
    }
    None
}
fn check(p: P, v: &Toks) -> bool {
    thread_local! { static S: std::cell::RefCell<Style> = std::cell::RefCell::new(Style::initial()); }
    wide(v).is_some()
        || S.with(|s| {
            let mut s = s.borrow_mut();
            let r = s.set(p, v, &Ctx { em: 16.0, rem: 16.0, vw: 800.0, vh: 600.0, lh: 20.0 });
            if p.ty() == Ty::Misc {
                s.misc = Default::default();
            }
            r
        })
}
pub fn decls(s: &str) -> Vec<Decl> {
    let mut l = Lx::new(s);
    let mut o = vec![];
    while !l.end() {
        o.extend(block(&mut l, None));
        l.eat(b'}');
    }
    o
}
fn at_rule(l: &mut Lx, o: &mut Vec<Rule>, parent: Option<&Rc<[Sel]>>) {
    let st = l.i;
    l.i += 1;
    let n = l.ident().to_ascii_lowercase();
    let pre = l.values(true);
    let has = l.b() == b'{';
    let n = n.strip_prefix("-webkit-").unwrap_or(&n);
    if !has {
        l.eat(b';');
        match n {
            "import" => {
                if let Some(Tk::Str(u) | Tk::Url(u)) = pre.first() {
                    o.push(Rule::Import(u.clone(), pre[1..].into()));
                }
            }
            "layer" => o.push(Rule::LayerOrder(commas(&pre).map(layer_name).collect())),
            _ => {}
        }
        return;
    }
    l.i += 1;
    match n {
        "media" | "supports" | "layer" | "container" | "scope" | "starting-style" | "document" => {
            let mut r = vec![];
            if let Some(p) = parent {
                let mut inner = vec![];
                let d = block(l, Some((&mut inner, p)));
                if !d.is_empty() {
                    r.push(Rule::Style(p.clone(), "&".into(), Rc::new(d), vec![]));
                }
                r.append(&mut inner);
            } else {
                rules(l, &mut r, None);
            }
            if matches!(n, "starting-style" | "document") {
                r.clear();
            }
            o.push(Rule::Group(
                match n {
                    "media" => 0,
                    "supports" => 1,
                    "layer" => 2,
                    "container" => 3,
                    _ => 4,
                },
                pre.into(),
                r,
            ));
        }
        "keyframes" => {
            let mut k = vec![];
            loop {
                l.ws();
                if l.end() || l.b() == b'}' {
                    break;
                }
                let s = l.values(true);
                if !l.eat(b'{') {
                    break;
                }
                let d = block(l, None);
                l.eat(b'}');
                for t in &s {
                    match t {
                        Tk::Pct(p) => k.push((p / 100.0, d.clone())),
                        Tk::Id(n) if n.s() == "from" => k.push((0.0, d.clone())),
                        Tk::Id(n) if n.s() == "to" => k.push((1.0, d.clone())),
                        _ => {}
                    }
                }
            }
            k.sort_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(t) = pre.first() {
                o.push(Rule::Keyframes(
                    match t {
                        Tk::Id(n) => *n,
                        Tk::Str(s) => Name::new(s),
                        _ => Name::new(""),
                    },
                    Rc::new(k),
                ));
            }
        }
        "font-face" => {
            let mut d = vec![];
            loop {
                l.ws();
                if l.end() || l.b() == b'}' {
                    break;
                }
                if l.eat(b';') {
                    continue;
                }
                let n = l.ident().to_ascii_lowercase();
                l.ws();
                if n.is_empty() || !l.eat(b':') {
                    l.skip(false);
                    continue;
                }
                let v = l.values(false);
                d.push(Decl { p: P::Custom, imp: false, name: Name::new(&n), v: v.into() });
            }
            o.push(Rule::FontFace(Rc::new(d)));
        }
        "property" => {
            let mut init = None;
            loop {
                l.ws();
                if l.end() || l.b() == b'}' {
                    break;
                }
                if l.eat(b';') {
                    continue;
                }
                let n = l.ident();
                l.ws();
                if n.is_empty() || !l.eat(b':') {
                    l.skip(false);
                    continue;
                }
                let v = l.values(false);
                if n == "initial-value" {
                    init = Some(v.into());
                }
            }
            if let Some(Tk::Id(n)) = pre.first() {
                o.push(Rule::Property(*n, init));
            }
        }
        _ => {
            let mut d = 0;
            while !l.end() {
                match l.b() {
                    b'{' => d += 1,
                    b'}' => {
                        if d == 0 {
                            break;
                        }
                        d -= 1;
                    }
                    _ => {}
                }
                l.i += 1;
            }
            o.push(Rule::Other(l.s[st..(l.i + 1).min(l.s.len())].into()));
        }
    }
    l.eat(b'}');
}
fn layer_name(t: &[Tk]) -> Name {
    Name::new(
        &t.iter()
            .map(|k| match k {
                Tk::Op('.') => ".",
                k => k.id(),
            })
            .collect::<String>(),
    )
}
pub fn decl_text(d: &[Decl]) -> String {
    let mut o = String::new();
    for (n, v, i) in collapse(d) {
        if !o.is_empty() {
            o.push(' ');
        }
        o += &format!("{n}: {v}{};", if i { " !important" } else { "" });
    }
    o
}
/// Name, text and importance, with four-sided longhands folded back.
pub fn collapse(d: &[Decl]) -> Vec<(String, String, bool)> {
    let mut o: Vec<(String, String, bool)> = d
        .iter()
        .map(|d| (if d.p == P::Custom { d.name.s().into() } else { d.p.name().into() }, css_text(&d.v), d.imp))
        .collect();
    for p in [
        P::Margin,
        P::Padding,
        P::Inset,
        P::BorderWidth,
        P::BorderStyle,
        P::BorderColor,
        P::BorderRadius,
        P::Overflow,
        P::Gap,
        P::FlexS,
        P::BorderTop,
        P::BorderRight,
        P::BorderBottom,
        P::BorderLeft,
        P::Border,
    ] {
        let parts: Vec<&str> = p.info().4.split(' ').collect();
        let at: Vec<Option<usize>> = parts.iter().map(|n| o.iter().rposition(|x| x.0 == *n)).collect();
        if at.iter().any(|x| x.is_none()) {
            continue;
        }
        let ix: Vec<usize> = at.into_iter().flatten().collect();
        if ix.iter().any(|i| o[*i].2 != o[ix[0]].2) {
            continue;
        }
        let v: Vec<String> = ix.iter().map(|i| o[*i].1.clone()).collect();
        let t = match v.len() {
            4 => {
                if v[1] != v[3] {
                    v.join(" ")
                } else if v[0] != v[2] {
                    v[..3].join(" ")
                } else if v[0] != v[1] {
                    v[..2].join(" ")
                } else {
                    v[0].clone()
                }
            }
            2 if v[0] == v[1] => v[0].clone(),
            3 if p == P::FlexS => v.join(" "),
            3 => {
                if p == P::Border && v.iter().any(|x| x.contains(' ') && !x.contains('(')) {
                    continue;
                }
                v.iter()
                    .filter(|x| !matches!(x.as_str(), "medium" | "currentcolor" | "none"))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            }
            _ => v.join(" "),
        };
        let t = if t.is_empty() { "none".into() } else { t };
        let imp = o[ix[0]].2;
        let mut s = ix.clone();
        s.sort_unstable();
        o[s[0]] = (p.name().into(), t, imp);
        for i in s[1..].iter().rev() {
            o.remove(*i);
        }
    }
    o
}
pub fn rule_text(r: &Rule) -> String {
    let body = |v: &[Rule]| v.iter().map(|r| format!("  {}\n", rule_text(r).replace('\n', "\n  "))).collect::<String>();
    match r {
        Rule::Style(_, s, d, n) => {
            let t = decl_text(d);
            if n.is_empty() {
                format!("{s} {{ {t}{}}}", if t.is_empty() { "" } else { " " })
            } else {
                format!("{s} {{\n  {t}\n{}}}", body(n))
            }
        }
        Rule::Group(k, c, v) => format!(
            "@{} {} {{\n{}}}",
            ["media", "supports", "layer", "container", "scope"][*k as usize],
            css_text(c).replace(" : ", ": ").replace(": ", ": "),
            body(v)
        ),
        Rule::Keyframes(n, k) => format!(
            "@keyframes {} {{ \n{}}}",
            n.s(),
            k.iter().map(|(p, d)| format!("  {}% {{ {} }}\n", num(p * 100.0), decl_text(d))).collect::<String>()
        ),
        Rule::FontFace(d) => format!(
            "@font-face {{ {} }}",
            d.iter().map(|d| format!("{}: {};", d.name.s(), css_text(&d.v))).collect::<Vec<_>>().join(" ")
        ),
        Rule::Import(u, m) => format!("@import url(\"{u}\"){}{};", if m.is_empty() { "" } else { " " }, css_text(m)),
        Rule::LayerOrder(v) => format!("@layer {};", v.iter().map(|n| n.s()).collect::<Vec<_>>().join(", ")),
        Rule::Property(n, _) => format!("@property {} {{ }}", n.s()),
        Rule::Other(s) => s.to_string(),
    }
}
// ---- conditions ----
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Media {
    pub w: f32,
    pub h: f32,
    pub dpr: f32,
    pub dark: bool,
    pub print: bool,
}
pub fn media(t: &[Tk], m: &Media) -> bool {
    if t.is_empty() {
        return true;
    }
    commas(t).any(|q| {
        let mut q = q;
        let mut not = false;
        let mut ok = true;
        if let Some(w) = q.first() {
            let mut w = w.id();
            if w == "not" && !matches!(q.get(1), Some(Tk::Block(..))) {
                not = true;
                q = &q[1..];
                w = q.first().map_or("", |k| k.id());
            } else if w == "only" {
                q = &q[1..];
                w = q.first().map_or("", |k| k.id());
            }
            if !w.is_empty() && w != "not" {
                ok = w == "all" || w == if m.print { "print" } else { "screen" };
                q = &q[1..];
                if q.first().is_some_and(|k| k.id() == "and") {
                    q = &q[1..];
                }
            }
        }
        (ok && (q.is_empty() || cond(q, &|b| feature(b, m)))) != not
    })
}
/// Boolean structure shared by @media, @supports and @container.
fn cond(t: &[Tk], leaf: &dyn Fn(&Tk) -> bool) -> bool {
    let one = |k: &Tk| -> bool {
        if let Tk::Block('(', a) = k {
            if matches!(a.first(), Some(Tk::Block('(', _) | Tk::Func(..))) && !a.iter().any(|x| matches!(x, Tk::Op(_)))
                || a.first().is_some_and(|x| x.id() == "not") && a.len() > 1
            {
                return cond(a, leaf);
            }
        }
        leaf(k)
    };
    if t.first().is_some_and(|k| k.id() == "not") {
        return t.get(1).is_some_and(|k| !one(k));
    }
    let mut r = match t.first() {
        Some(k) => one(k),
        None => return true,
    };
    let mut i = 1;
    while i + 1 < t.len() {
        match t[i].id() {
            "and" => {
                r = r
                    && if t[i + 1].id() == "not" {
                        i += 1;
                        !one(&t[i + 1])
                    } else {
                        one(&t[i + 1])
                    }
            }
            "or" => r = r || one(&t[i + 1]),
            _ => return false,
        }
        i += 2;
    }
    r
}
fn feature(k: &Tk, m: &Media) -> bool {
    let Tk::Block('(', a) = k else { return false };
    let cx = Ctx { em: 16.0, rem: 16.0, vw: m.w, vh: m.h, lh: 20.0 };
    let val = |t: &[Tk]| -> Option<f32> {
        if t.len() == 3 && t[1] == Tk::Slash {
            return Some(cx.number(&t[0])? / cx.number(&t[2])?);
        }
        match t.first()? {
            Tk::Dim(v, Unit::Dpi) => Some(*v),
            k => cx.len(k)?.px(0.0),
        }
    };
    let known = |n: &str| -> Option<f32> {
        Some(match n {
            "width" | "device-width" | "inline-size" => m.w,
            "height" | "device-height" | "block-size" => m.h,
            "aspect-ratio" | "device-aspect-ratio" => m.w / m.h,
            "resolution" | "device-pixel-ratio" => m.dpr,
            "color" => 8.0,
            "monochrome" | "color-index" | "grid" => 0.0,
            _ => return None,
        })
    };
    if let Some(i) = a.iter().position(|k| matches!(k, Tk::Op('<' | '>' | '='))) {
        // Range syntax: value < name <= value.
        let mut parts: Vec<&[Tk]> = vec![];
        let mut ops = vec![];
        let (mut st, mut j) = (0, i);
        while j < a.len() {
            if let Tk::Op(c) = a[j] {
                parts.push(&a[st..j]);
                let eq = c == '=' || a.get(j + 1) == Some(&Tk::Op('='));
                if eq && c != '=' {
                    j += 1;
                }
                ops.push((c, eq));
                st = j + 1;
            }
            j += 1;
        }
        parts.push(&a[st..]);
        let v: Vec<Option<f32>> =
            parts.iter().map(|p| p.first().and_then(|k| known(k.id())).or_else(|| val(p))).collect();
        return ops.iter().enumerate().all(|(i, (c, e))| match (v[i], v[i + 1]) {
            (Some(a), Some(b)) => match c {
                '<' => a < b || *e && a == b,
                '>' => a > b || *e && a == b,
                _ => (a - b).abs() < 1e-3,
            },
            _ => false,
        });
    }
    let n = a.first().map_or("", |k| k.id());
    let n = n.strip_prefix("-webkit-").unwrap_or(n);
    let v = if a.len() > 2 && a[1] == Tk::Op(':') { Some(&a[2..]) } else { None };
    let (lo, n) = if let Some(x) = n.strip_prefix("min-") {
        (1, x)
    } else if let Some(x) = n.strip_prefix("max-") {
        (-1, x)
    } else {
        (0, n)
    };
    if let Some(k) = known(n) {
        let Some(v) = v else { return k != 0.0 };
        let Some(v) = val(v) else { return false };
        return match lo {
            1 => k >= v,
            -1 => k <= v,
            _ => (k - v).abs() < 1e-3,
        };
    }
    let w = v.and_then(|v| v.first()).map_or("", |k| k.id());
    let is = |x: &str| if v.is_none() { x != "none" && x != "no-preference" } else { w == x };
    match n {
        "orientation" => w == if m.h >= m.w { "portrait" } else { "landscape" },
        "prefers-color-scheme" => is(if m.dark { "dark" } else { "light" }),
        "prefers-reduced-motion" | "prefers-contrast" | "prefers-reduced-data" | "prefers-reduced-transparency" => {
            is("no-preference")
        }
        "hover" | "any-hover" => is("hover"),
        "pointer" | "any-pointer" => is("fine"),
        "color-gamut" => w == "srgb",
        "display-mode" => w == "browser",
        "scripting" => is("enabled"),
        "update" => is("fast"),
        "forced-colors" | "inverted-colors" => is("none"),
        "dynamic-range" => w == "standard",
        "overflow-block" => is("scroll"),
        _ => false,
    }
}
pub fn supports(t: &[Tk]) -> bool {
    cond(t, &|k| match k {
        Tk::Block('(', a) => {
            let Some(c) = a.iter().position(|k| *k == Tk::Op(':')) else { return false };
            let n = a[0].id();
            !n.is_empty() && c == 1 && declare(n, a[2..].to_vec(), false, &mut vec![])
        }
        Tk::Func(n, a) if n.s() == "selector" => {
            selectors(&css_text(a).replace(" : ", ":").replace(": ", ":")).is_some()
        }
        _ => false,
    })
}

// ---------------------------------------------------------------- shorthands
fn t1(s: &str) -> Toks {
    tokens(s).into()
}
fn initial_toks(p: P) -> Toks {
    let s = p.info().4;
    let s = if matches!(p.ty(), Ty::Misc) { s } else { s.split(' ').next().unwrap() };
    t1(s)
}
fn sides(ps: [P; 4], v: &[Tk]) -> Option<Vec<(P, Toks)>> {
    let n = v.len();
    if n == 0 || n > 4 {
        return None;
    }
    let ix = match n {
        1 => [0; 4],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        _ => [0, 1, 2, 3],
    };
    Some((0..4).map(|i| (ps[i], Rc::from([v[ix[i]].clone()]))).collect())
}
/// Expands a shorthand into longhands; None when it is invalid.
pub fn expand(p: P, v: &Toks) -> Option<Vec<(P, Toks)>> {
    let longs = |p: P| -> Vec<P> { p.info().4.split(' ').map(|n| P::parse(n).unwrap()).collect() };
    let flat = |p: P| -> Vec<P> {
        longs(p).into_iter().flat_map(|q| if q.ty() == Ty::Short { longs(q) } else { vec![q] }).collect()
    };
    if p.ty() != Ty::Short {
        return Some(vec![(p, v.clone())]);
    }
    if wide(v).is_some() {
        return Some(flat(p).into_iter().map(|q| (q, v.clone())).collect());
    }
    let one = |t: &Tk| -> Toks { Rc::from([t.clone()]) };
    // Assign each token to the first longhand that accepts it.
    let greedy = |ps: &[P], v: &[Tk]| -> Option<Vec<(P, Toks)>> {
        let mut got: Vec<Option<Toks>> = vec![None; ps.len()];
        for t in v {
            let o = one(t);
            let i = (0..ps.len()).find(|i| {
                got[*i].is_none()
                    && match ps[*i] {
                        P::ListStyleImage => matches!(t, Tk::Url(_)) || t.func().is_some(),
                        P::TextDecorationLine => {
                            matches!(t.id(), "none" | "underline" | "overline" | "line-through" | "blink")
                        }
                        P::DecorationThickness if t.id() == "auto" || t.id() == "from-font" => true,
                        p if p.ty() == Ty::Len && matches!(t, Tk::Num(n) if *n != 0.0) => false,
                        p => check(p, &o),
                    }
            });
            match i {
                Some(i) => got[i] = Some(o),
                None => {
                    if ps[0] == P::TextDecorationLine
                        && got[0].is_some()
                        && matches!(t.id(), "underline" | "overline" | "line-through")
                    {
                        let mut x = got[0].take()?.to_vec();
                        x.push(t.clone());
                        got[0] = Some(x.into());
                    } else {
                        return None;
                    }
                }
            }
        }
        Some(ps.iter().zip(got).map(|(p, g)| (*p, g.unwrap_or_else(|| initial_toks(*p)))).collect())
    };
    let l = longs(p);
    Some(match p {
        P::Margin | P::Padding | P::Inset | P::BorderWidth | P::BorderStyle | P::BorderColor => {
            sides([l[0], l[1], l[2], l[3]], v)?
        }
        P::BorderRadius => {
            let h = v.split(|k| *k == Tk::Slash).next()?;
            sides([l[0], l[1], l[2], l[3]], h)?
        }
        P::Border => {
            let g = greedy(&[P::BorderTopWidth, P::BorderTopStyle, P::BorderTopColor], v)?;
            let mut o = vec![];
            for (i, s) in l.iter().enumerate() {
                for q in longs(*s) {
                    o.push((q, g[i].1.clone()));
                }
            }
            o
        }
        P::BorderInline | P::BorderBlock => {
            let mut o = expand(l[0], v)?;
            o.extend(expand(l[1], v)?);
            o
        }
        P::BorderTop
        | P::BorderRight
        | P::BorderBottom
        | P::BorderLeft
        | P::Outline
        | P::FlexFlow
        | P::Columns
        | P::TextDecoration => greedy(&l, v)?,
        P::ListStyle => {
            if v.len() == 1 && v[0].id() == "none" {
                return Some(vec![(l[0], initial_toks(l[0])), (l[1], t1("none")), (l[2], t1("none"))]);
            }
            let v: Vec<Tk> =
                v.iter().map(|k| if matches!(k, Tk::Str(_)) { Tk::Id(Name::new("none")) } else { k.clone() }).collect();
            greedy(&l, &v)?
        }
        P::Gap
        | P::Overflow
        | P::PlaceContent
        | P::PlaceItems
        | P::PlaceSelf
        | P::BorderSpacing
        | P::MarginInline
        | P::MarginBlock
        | P::PaddingInline
        | P::PaddingBlock
        | P::InsetInline
        | P::InsetBlock => {
            if v.len() > 2 {
                return None;
            }
            vec![(l[0], one(&v[0])), (l[1], one(v.get(1).unwrap_or(&v[0])))]
        }
        P::FlexS => {
            if v.len() == 1 {
                match v[0].id() {
                    "none" => return Some(vec![(l[0], t1("0")), (l[1], t1("0")), (l[2], t1("auto"))]),
                    "auto" => return Some(vec![(l[0], t1("1")), (l[1], t1("1")), (l[2], t1("auto"))]),
                    _ => {}
                }
            }
            let (mut g, mut s, mut b) = (None, None, None);
            for t in v.iter() {
                match t {
                    Tk::Num(n) if g.is_none() || s.is_none() && b.is_none() => {
                        if g.is_none() {
                            g = Some(*n)
                        } else {
                            s = Some(*n)
                        }
                    }
                    _ if b.is_none() => {
                        let o = one(t);
                        if !check(P::FlexBasis, &o) {
                            return None;
                        }
                        b = Some(o);
                    }
                    _ => return None,
                }
            }
            let zb = if g.is_some() && b.is_none() { t1("0%") } else { b.unwrap_or_else(|| t1("auto")) };
            vec![(l[0], one(&Tk::Num(g.unwrap_or(1.0)))), (l[1], one(&Tk::Num(s.unwrap_or(1.0)))), (l[2], zb)]
        }
        P::GridRow | P::GridColumn | P::GridArea => {
            let parts: Vec<Toks> = v.split(|k| *k == Tk::Slash).map(|x| x.into()).collect();
            if parts.len() > l.len() || parts.iter().any(|x| x.is_empty()) {
                return None;
            }
            let ident = |t: &Toks| t.len() == 1 && !matches!(t[0].id(), "" | "auto" | "span");
            (0..l.len())
                .map(|i| {
                    let t = parts.get(i).cloned().unwrap_or_else(|| {
                        let src = if l.len() == 4 {
                            match i {
                                1 => 0,
                                2 => 0,
                                _ => {
                                    if parts.len() > 1 {
                                        1
                                    } else {
                                        0
                                    }
                                }
                            }
                        } else {
                            0
                        };
                        if ident(&parts[src]) {
                            parts[src].clone()
                        } else {
                            t1("auto")
                        }
                    });
                    (l[i], t)
                })
                .collect()
        }
        P::GridTemplate | P::GridS => {
            let mut o: Vec<(P, Toks)> = l.iter().map(|q| (*q, initial_toks(*q))).collect();
            if v.len() == 1 && v[0].id() == "none" {
                return Some(o);
            }
            let mut it = v.splitn(2, |k| *k == Tk::Slash);
            let (r, c) = (it.next()?, it.next().unwrap_or(&[]));
            if p == P::GridS && r.iter().any(|k| k.id() == "auto-flow") {
                let rest: Vec<Tk> = r.iter().filter(|k| !matches!(k.id(), "auto-flow" | "dense")).cloned().collect();
                if !rest.is_empty() {
                    o[3].1 = rest.into();
                }
                o[1].1 = c.into();
                return Some(o);
            }
            if p == P::GridS && c.iter().any(|k| k.id() == "auto-flow") {
                let rest: Vec<Tk> = c.iter().filter(|k| !matches!(k.id(), "auto-flow" | "dense")).cloned().collect();
                if !rest.is_empty() {
                    o[4].1 = rest.into();
                }
                o[0].1 = r.into();
                o[5].1 = t1("column");
                return Some(o);
            }
            if r.iter().any(|k| matches!(k, Tk::Str(_))) {
                let mut rows = vec![];
                let mut areas = vec![];
                let mut need = false;
                for k in r {
                    if let Tk::Str(_) = k {
                        if need {
                            rows.push(Tk::Id(Name::new("auto")));
                        }
                        areas.push(k.clone());
                        need = true;
                    } else {
                        rows.push(k.clone());
                        if !matches!(k, Tk::Block('[', _)) {
                            need = false;
                        }
                    }
                }
                if need {
                    rows.push(Tk::Id(Name::new("auto")));
                }
                o[0].1 = rows.into();
                o[2].1 = areas.into();
            } else {
                o[0].1 = r.into();
            }
            if !c.is_empty() {
                o[1].1 = c.into();
            }
            o
        }
        P::Font => {
            if v.len() == 1
                && matches!(
                    v[0].id(),
                    "caption" | "icon" | "menu" | "message-box" | "small-caption" | "status-bar" | "-apple-system-body"
                )
            {
                return Some(vec![(P::FontFamily, t1("sans-serif")), (P::FontSize, t1("13px"))]);
            }
            let mut i = 0;
            let mut o: Vec<(P, Toks)> = l.iter().map(|q| (*q, initial_toks(*q))).collect();
            loop {
                let t = v.get(i)?;
                let x = one(t);
                if t.id() == "normal" {
                } else if check(P::FontStyle, &x) {
                    o[0].1 = x;
                    if let Some(Tk::Dim(_, Unit::Deg)) = v.get(i + 1) {
                        i += 1;
                    }
                } else if t.id() == "small-caps" {
                    o[1].1 = x;
                } else if matches!(t, Tk::Num(_)) || matches!(t.id(), "bold" | "bolder" | "lighter") {
                    o[2].1 = x;
                } else if t.id().ends_with("condensed") || t.id().ends_with("expanded") {
                } else {
                    break;
                }
                i += 1;
            }
            let sz = one(&v[i]);
            if !check(P::FontSize, &sz) || matches!(v[i], Tk::Num(n) if n != 0.0) {
                return None;
            }
            o[4].1 = sz;
            i += 1;
            if v.get(i) == Some(&Tk::Slash) {
                o[5].1 = one(v.get(i + 1)?);
                i += 2;
            }
            if i >= v.len() {
                return None;
            }
            o[6].1 = v[i..].into();
            o
        }
        P::Background => {
            let mut cols: [Vec<Tk>; 7] = Default::default();
            let mut bg = Tk::Color(Color::NONE);
            for (n, layer) in commas(v).enumerate() {
                let mut c: [Vec<Tk>; 7] = Default::default();
                let mut sz = false;
                for t in layer {
                    let s = t.id();
                    if *t == Tk::Slash {
                        sz = true;
                        continue;
                    }
                    if sz && (ctx0().len(t).is_some() || matches!(s, "auto" | "cover" | "contain")) {
                        c[2].push(t.clone());
                        if c[2].len() == 2 {
                            sz = false;
                        }
                        continue;
                    }
                    sz = false;
                    if matches!(t, Tk::Url(_))
                        || s == "none"
                        || t.func().is_some_and(|f| f.0.contains("gradient") || f.0.contains("image") || f.0 == "url")
                    {
                        c[0].push(t.clone());
                    } else if matches!(s, "left" | "right" | "top" | "bottom" | "center") || ctx0().len(t).is_some() {
                        c[1].push(t.clone());
                    } else if s.contains("repeat") || s == "space" || s == "round" {
                        c[3].push(t.clone());
                    } else if matches!(s, "scroll" | "fixed" | "local") {
                        c[4].push(t.clone());
                    } else if s.ends_with("-box") || s == "text" {
                        if c[5].is_empty() && s != "text" {
                            c[5].push(t.clone());
                        }
                        if c[6].is_empty() || s == "text" {
                            c[6] = vec![t.clone()];
                        } else {
                            c[6] = vec![t.clone()];
                        }
                    } else if let Some(k) = color(t) {
                        bg = Tk::Color(k);
                    } else {
                        return None;
                    }
                }
                for i in 0..7 {
                    if n > 0 && i != 4 {
                        cols[i].push(Tk::Comma);
                    }
                    if c[i].is_empty() {
                        if i != 4 || n == 0 {
                            cols[i].extend(initial_toks(l[i]).iter().cloned());
                        }
                    } else if i != 4 || n == 0 {
                        cols[i].extend(c[i].drain(..));
                    }
                }
            }
            let mut o: Vec<(P, Toks)> = cols.into_iter().enumerate().map(|(i, c)| (l[i], c.into())).collect();
            o.push((P::BackgroundColor, one(&bg)));
            o
        }
        P::Transition | P::Animation => {
            let tr = p == P::Transition;
            let mut cols: Vec<Vec<Tk>> = vec![vec![]; l.len()];
            for (n, layer) in commas(v).enumerate() {
                let mut c: Vec<Option<Tk>> = vec![None; l.len()];
                for t in layer {
                    let s = t.id();
                    let (dur, tim, del) = if tr { (1, 2, 3) } else { (0, 1, 2) };
                    let i = if matches!(t, Tk::Dim(_, Unit::S)) {
                        if c[dur].is_none() {
                            dur
                        } else {
                            del
                        }
                    } else if matches!(
                        s,
                        "ease" | "linear" | "ease-in" | "ease-out" | "ease-in-out" | "step-start" | "step-end"
                    ) || t.func().is_some_and(|f| matches!(f.0, "cubic-bezier" | "steps" | "linear"))
                    {
                        tim
                    } else if tr {
                        if s == "allow-discrete" {
                            continue;
                        }
                        0
                    } else if matches!(t, Tk::Num(_)) || s == "infinite" {
                        3
                    } else if matches!(s, "normal" | "reverse" | "alternate" | "alternate-reverse") && c[4].is_none() {
                        4
                    } else if matches!(s, "forwards" | "backwards" | "both") && c[5].is_none() {
                        5
                    } else if matches!(s, "running" | "paused") {
                        6
                    } else {
                        7
                    };
                    if i >= c.len() {
                        return None;
                    }
                    c[i] = Some(t.clone());
                }
                for (i, x) in c.into_iter().enumerate() {
                    if n > 0 {
                        cols[i].push(Tk::Comma);
                    }
                    match x {
                        Some(x) => cols[i].push(x),
                        None => cols[i].extend(initial_toks(l[i]).iter().cloned()),
                    }
                }
            }
            cols.into_iter().enumerate().map(|(i, c)| (l[i], c.into())).collect()
        }
        _ => return None,
    })
}
fn ctx0() -> Ctx {
    Ctx { em: 16.0, rem: 16.0, vw: 100.0, vh: 100.0, lh: 20.0 }
}

// ---------------------------------------------------------------- computed style
/// A computed style. Values sit in arrays by storage class (see props.rs);
/// rarely used ones are kept as tokens. Shared between elements.
#[derive(Clone)]
pub struct Style {
    kw: [K; LEN0],
    len: [Len; COL0 - LEN0],
    col: [Color; NUM0 - COL0],
    num: [f32; MISC0 - NUM0],
    pub misc: Rc<Vec<(P, Toks)>>,
    pub vars: Rc<Vec<(Name, Toks)>>,
    /// Decorations of this and enclosing boxes: line bits, colour.
    pub deco: (u8, Color),
    /// 1: the font is exactly `monospace`; 2: the font size does not depend on
    /// the browser's default size. Monospace text has a smaller default.
    pub font: u8,
}
impl Style {
    pub fn initial() -> Style {
        thread_local! { static I: Style = { let mut s = Style { kw: [K::None; LEN0], len: [Len::Px(0.0); COL0 - LEN0], col: [Color::NONE; NUM0 - COL0], num: [0.0; MISC0 - NUM0], misc: Default::default(), vars: Default::default(), deco: (0, Color::NONE), font: 0 }; let c = ctx0(); for p in &PROPS[..MISC0] { let t = initial_toks(p.0); s.set(p.0, &t, &c); } for (st, w) in [(P::BorderTopStyle, P::BorderTopWidth)] { let _ = (st, w); } s }; }
        I.with(|s| s.clone())
    }
    /// A child's starting point: inherited values from the parent.
    pub fn inherit(&self) -> Style {
        let mut s = Style::initial();
        for p in &PROPS[..MISC0] {
            if p.3 {
                s.copy(p.0, self);
            }
        }
        if self.misc.iter().any(|m| m.0.info().3) {
            s.misc = Rc::new(self.misc.iter().filter(|m| m.0.info().3).cloned().collect());
        }
        s.vars = self.vars.clone();
        s.font = self.font;
        s
    }
    pub fn copy(&mut self, p: P, o: &Style) {
        let i = p as usize;
        match p.ty() {
            Ty::Kw => self.kw[i] = o.kw[i],
            Ty::Len => self.len[i - LEN0] = o.len[i - LEN0],
            Ty::Col => self.col[i - COL0] = o.col[i - COL0],
            Ty::Num => self.num[i - NUM0] = o.num[i - NUM0],
            Ty::Misc => {
                let m = Rc::make_mut(&mut self.misc);
                m.retain(|x| x.0 != p);
                if let Some(x) = o.misc.iter().find(|x| x.0 == p) {
                    m.push(x.clone());
                }
            }
            Ty::Short => {}
        }
    }
    #[inline]
    pub fn k(&self, p: P) -> K {
        self.kw[p as usize]
    }
    pub fn set_k(&mut self, p: P, k: K) {
        self.kw[p as usize] = k
    }
    #[inline]
    pub fn l(&self, p: P) -> Len {
        self.len[p as usize - LEN0]
    }
    pub fn set_l(&mut self, p: P, l: Len) {
        self.len[p as usize - LEN0] = l
    }
    pub fn c_raw(&self, p: P) -> Color {
        self.col[p as usize - COL0]
    }
    pub fn set_c(&mut self, p: P, c: Color) {
        self.col[p as usize - COL0] = c
    }
    /// A colour with `currentcolor` resolved.
    pub fn c(&self, p: P) -> Color {
        let c = self.c_raw(p);
        if c == Color::CURRENT {
            self.c_raw(P::Color)
        } else {
            c
        }
    }
    #[inline]
    pub fn n(&self, p: P) -> f32 {
        self.num[p as usize - NUM0]
    }
    pub fn set_n(&mut self, p: P, v: f32) {
        self.num[p as usize - NUM0] = v
    }
    /// Token-valued property; None when it has its initial value.
    pub fn m(&self, p: P) -> Option<&Toks> {
        if self.misc.is_empty() {
            return None;
        }
        self.misc.iter().find(|x| x.0 == p).map(|x| &x.1)
    }
    /// Like `m`, but `none` counts as unset.
    pub fn some(&self, p: P) -> Option<&Toks> {
        self.m(p).filter(|t| t.first().is_some_and(|k| !matches!(k.id(), "none" | "normal")))
    }
    pub fn set_m(&mut self, p: P, v: Toks) {
        let m = Rc::make_mut(&mut self.misc);
        match m.iter_mut().find(|x| x.0 == p) {
            Some(x) => x.1 = v,
            None => m.push((p, v)),
        }
    }
    pub fn var(&self, n: Name) -> Option<&Toks> {
        self.vars.iter().find(|x| x.0 == n).map(|x| &x.1)
    }
    pub fn em(&self) -> f32 {
        if let Len::Px(p) = self.l(P::FontSize) {
            p
        } else {
            16.0
        }
    }
    /// Sets a longhand from tokens without var(); false if invalid.
    pub fn set(&mut self, p: P, v: &Toks, cx: &Ctx) -> bool {
        let i = p as usize;
        let first = v.first();
        let s = first.map_or("", |k| k.id());
        match p.ty() {
            Ty::Kw => {
                let mut s = s;
                if p == P::GridAutoFlow {
                    let d = v.iter().any(|k| k.id() == "dense");
                    let c = v.iter().any(|k| k.id() == "column");
                    if !v.iter().all(|k| matches!(k.id(), "row" | "column" | "dense")) {
                        return false;
                    }
                    self.kw[i] = match (c, d) {
                        (false, false) => K::Row,
                        (true, false) => K::Column,
                        (false, true) => K::RowDense,
                        _ => K::ColumnDense,
                    };
                    return true;
                }
                if p == P::Cursor {
                    s = v.iter().rev().find(|k| !k.id().is_empty()).map_or("auto", |k| k.id());
                }
                if v.len() == 2 {
                    match (s, p) {
                        ("safe" | "unsafe" | "first" | "last" | "legacy", _) => s = v[1].id(),
                        (_, P::FontStyle) => {}
                        (_, P::TextWrap | P::ColorScheme) => {}
                        (_, P::Display) => {
                            s = match (v[0].id(), v[1].id()) {
                                ("block", "flex") | ("flex", "block") => "flex",
                                ("inline", "flex") => "inline-flex",
                                ("block", "grid") => "grid",
                                ("inline", "grid") => "inline-grid",
                                ("block", "flow") => "block",
                                ("block", "flow-root") => "flow-root",
                                ("inline", "flow-root") => "inline-block",
                                ("inline", "flow") => "inline",
                                _ => return false,
                            }
                        }
                        _ => return false,
                    }
                } else if v.len() != 1 && p != P::Cursor && p != P::ColorScheme {
                    return false;
                }
                if p == P::Appearance && s != "none" {
                    self.kw[i] = K::Auto;
                    return !s.is_empty();
                }
                if p == P::WhiteSpace && s == "collapse" {
                    s = "normal";
                }
                if p == P::Display && matches!(s, "flow" | "math" | "ruby" | "run-in") {
                    s = "inline";
                }
                if p == P::FontVariant && !p.info().4.split(' ').any(|x| x == s) {
                    s = "normal";
                }
                if !p.info().4.split(' ').any(|x| x == s) {
                    let lo = s.to_ascii_lowercase();
                    if !p.info().4.split(' ').any(|x| x == lo) {
                        return false;
                    }
                    self.kw[i] = K::parse(&lo).unwrap();
                    return true;
                }
                self.kw[i] = K::parse(if p == P::ListStyleType && s == "square" { "-square" } else { s }).unwrap();
                true
            }
            Ty::Len => {
                if v.len() != 1 && !matches!(p, P::RadiusTL | P::RadiusTR | P::RadiusBL | P::RadiusBR | P::TextIndent) {
                    return false;
                }
                let Some(t) = first else { return false };
                if !s.is_empty() {
                    if p == P::FontSize {
                        let k = match s {
                            "xx-small" => 9.0,
                            "x-small" => 10.0,
                            "small" => 13.0,
                            "medium" => 16.0,
                            "large" => 18.0,
                            "x-large" => 24.0,
                            "xx-large" => 32.0,
                            "xxx-large" => 48.0,
                            "larger" => cx.em * 1.2,
                            "smaller" => cx.em / 1.2,
                            "math" => cx.em,
                            _ => return false,
                        };
                        if !matches!(s, "larger" | "smaller" | "math") {
                            self.font &= 1;
                        }
                        self.len[i - LEN0] = Len::Px(k);
                        return true;
                    }
                    if matches!(
                        p,
                        P::BorderTopWidth
                            | P::BorderRightWidth
                            | P::BorderBottomWidth
                            | P::BorderLeftWidth
                            | P::OutlineWidth
                    ) {
                        self.len[i - LEN0] = Len::Px(match s {
                            "thin" => 1.0,
                            "medium" => 3.0,
                            "thick" => 5.0,
                            _ => return false,
                        });
                        return true;
                    }
                    let s = match s {
                        "-webkit-fill-available" | "-moz-available" | "fill-available" => "stretch",
                        "-moz-fit-content" | "-webkit-fit-content" => "fit-content",
                        "-webkit-max-content" | "intrinsic" => "max-content",
                        "-webkit-min-content" | "min-intrinsic" => "min-content",
                        "from-font" => "auto",
                        s => s,
                    };
                    if !p.info().4.split(' ').any(|x| x == s)
                        && !(s == "stretch" && matches!(p, P::MinHeight | P::MinWidth | P::MaxHeight | P::MaxWidth))
                    {
                        return false;
                    }
                    self.len[i - LEN0] = if s == "normal" && matches!(p, P::LetterSpacing | P::WordSpacing) {
                        Len::Px(0.0)
                    } else {
                        Len::K(K::parse(s).unwrap())
                    };
                    return true;
                }
                if let Some(("fit-content", _)) = t.func() {
                    self.len[i - LEN0] = Len::K(K::FitContent);
                    return true;
                }
                let Some(l) = cx.len(t) else { return false };
                let l = match (p, l) {
                    (P::LineHeight, Len::Pct(p)) => Len::Px(p * cx.em / 100.0),
                    (P::LineHeight, l) => {
                        if matches!(l, Len::Px(x) | Len::Num(x) if x < 0.0) {
                            return false;
                        }
                        l
                    }
                    (P::FontSize, Len::Num(n)) if n != 0.0 => return false,
                    (P::FontSize, l) => {
                        if !matches!(l, Len::Pct(_)) && !matches!(t, Tk::Dim(_, Unit::Em | Unit::Ex | Unit::Ch)) {
                            self.font |= 2;
                        }
                        Len::Px(l.px(cx.em).unwrap_or(16.0).max(0.0))
                    }
                    (P::StrokeWidth | P::StrokeDashoffset, Len::Num(n)) => Len::Px(n),
                    (_, Len::Num(n)) => {
                        if n == 0.0 {
                            Len::Px(0.0)
                        } else {
                            return false;
                        }
                    }
                    (
                        P::BorderTopWidth
                        | P::BorderRightWidth
                        | P::BorderBottomWidth
                        | P::BorderLeftWidth
                        | P::OutlineWidth,
                        Len::Px(w),
                    ) => {
                        if w < 0.0 {
                            return false;
                        }
                        Len::Px(if w > 0.0 && w < 1.0 { 1.0 } else { w.floor() })
                    }
                    (_, l) => l,
                };
                if matches!(l, Len::Px(x) | Len::Pct(x) if x < 0.0)
                    && matches!(
                        p,
                        P::Width
                            | P::Height
                            | P::MinWidth
                            | P::MinHeight
                            | P::MaxWidth
                            | P::MaxHeight
                            | P::PaddingTop
                            | P::PaddingRight
                            | P::PaddingBottom
                            | P::PaddingLeft
                            | P::RowGap
                            | P::ColumnGap
                            | P::FlexBasis
                    )
                {
                    if first.is_some_and(|t| t.func().is_none()) {
                        return false;
                    }
                    self.len[i - LEN0] = Len::Px(0.0);
                    return true;
                }
                self.len[i - LEN0] = l;
                true
            }
            Ty::Col => {
                if v.len() != 1 {
                    return false;
                }
                let c = if s == "auto" {
                    Color::CURRENT
                } else {
                    match color(&v[0]) {
                        Some(c) => c,
                        None => return false,
                    }
                };
                self.col[i - COL0] = c;
                true
            }
            Ty::Num => {
                let Some(t) = first else { return false };
                if v.len() != 1 {
                    return false;
                }
                self.num[i - NUM0] = match (p, s) {
                    (P::FontWeight, "normal") => 400.0,
                    (P::FontWeight, "bold") => 700.0,
                    (P::FontWeight, "bolder") => {
                        let w = self.num[i - NUM0];
                        if w < 350.0 {
                            400.0
                        } else if w < 550.0 {
                            700.0
                        } else {
                            900.0
                        }
                    }
                    (P::FontWeight, "lighter") => {
                        let w = self.num[i - NUM0];
                        if w < 550.0 {
                            100.0
                        } else if w < 750.0 {
                            400.0
                        } else {
                            700.0
                        }
                    }
                    (P::ZIndex | P::ColumnCount, "auto") | (P::LineClamp, "none") => f32::NAN,
                    (_, "") => match (p, t) {
                        (P::TabSize, Tk::Dim(..)) => 8.0,
                        _ => match cx.number(t) {
                            Some(n) => {
                                if p == P::Opacity {
                                    n.clamp(0.0, 1.0)
                                } else if matches!(p, P::ZIndex | P::Order) {
                                    n.round()
                                } else if matches!(p, P::FlexGrow | P::FlexShrink) && n < 0.0 {
                                    return false;
                                } else {
                                    n
                                }
                            }
                            None => return false,
                        },
                    },
                    _ => return false,
                };
                true
            }
            Ty::Misc => {
                if v.is_empty() {
                    return false;
                }
                match p { P::Transform => if !v.iter().all(|k| matches!(k, Tk::Func(n, _) if matches!(n.s(), "translate" | "translatex" | "translatey" | "translatez" | "translate3d" | "scale" | "scalex" | "scaley" | "scalez" | "scale3d" | "rotate" | "rotatex" | "rotatey" | "rotatez" | "rotate3d" | "skew" | "skewx" | "skewy" | "matrix" | "matrix3d" | "perspective")) || k.id() == "none") { return false; }, P::BackgroundImage | P::MaskImage => if !v.iter().all(|k| matches!(k, Tk::Url(_) | Tk::Comma) || k.id() == "none" || k.func().is_some()) { return false; }, P::GridTemplateColumns | P::GridTemplateRows => if v.iter().any(|k| matches!(k, Tk::Color(_) | Tk::Hash(_) | Tk::Url(_))) || v[0].id() == "masonry" { return false; }, P::FontFamily => if v.iter().any(|k| matches!(k, Tk::Num(_) | Tk::Dim(..))) { return false; }, _ => {} }
                let v = cx.fix(v);
                if v.len() == 1 && v[0].id() == p.info().4 && !p.info().3 {
                    if !self.misc.is_empty() && self.misc.iter().any(|x| x.0 == p) {
                        Rc::make_mut(&mut self.misc).retain(|x| x.0 != p);
                    }
                } else {
                    self.set_m(p, v);
                }
                true
            }
            Ty::Short => false,
        }
    }
    /// Applies one cascaded declaration.
    pub fn apply(&mut self, d: &Decl, parent: &Style, cx: &Ctx) {
        if d.p == P::Custom {
            return;
        }
        let sub;
        let v = if has_var(&d.v) {
            match subst(&d.v, &self.vars, 0) {
                Some(v) => {
                    sub = Toks::from(v);
                    &sub
                }
                None => {
                    sub = t1("unset");
                    &sub
                }
            }
        } else {
            &d.v
        };
        let swap = d.name.s() == "~" && self.k(P::Direction) == K::Rtl;
        if d.p == P::All {
            for p in &PROPS[..SHORT0] {
                if !matches!(p.0, P::Direction | P::UnicodeBidi) {
                    self.wide(p.0, wide(v).unwrap_or("unset"), parent);
                }
            }
            return;
        }
        if d.p.ty() == Ty::Short {
            if let Some(e) = expand(d.p, v) {
                for (p, v) in e {
                    self.one(if swap { p.mirrored() } else { p }, &v, parent, cx);
                }
            } else {
                for (p, _) in expand(d.p, &t1("unset")).unwrap_or_default() {
                    self.wide(p, "unset", parent);
                }
            }
            return;
        }
        self.one(if swap { d.p.mirrored() } else { d.p }, v, parent, cx);
    }
    fn one(&mut self, p: P, v: &Toks, parent: &Style, cx: &Ctx) {
        if let Some(w) = wide(v) {
            return self.wide(p, w, parent);
        }
        if p == P::FontSize || p == P::FontWeight {
            let c = Ctx { em: parent.em(), ..*cx };
            if p == P::FontWeight {
                self.copy(p, parent);
            }
            self.set(p, v, &c);
            return;
        }
        self.set(p, v, cx);
    }
    fn wide(&mut self, p: P, w: &str, parent: &Style) {
        let inh = w == "inherit" || w != "initial" && p.info().3;
        if inh {
            self.copy(p, parent);
            if p.ty() == Ty::Col && self.c_raw(p) == Color::CURRENT && p != P::Color {
                self.set_c(p, parent.c(p));
            }
        } else {
            thread_local! { static I: Style = Style::initial(); }
            I.with(|i| self.copy(p, i));
        }
    }
    /// The value as getComputedStyle reports it.
    pub fn css(&self, p: P) -> String {
        let i = p as usize;
        match p.ty() {
            Ty::Kw => {
                let k = self.kw[i];
                if k == K::SquareL {
                    "square".into()
                } else {
                    k.s().into()
                }
            }
            Ty::Len => {
                let s = match p {
                    P::BorderTopWidth => Some(P::BorderTopStyle),
                    P::BorderRightWidth => Some(P::BorderRightStyle),
                    P::BorderBottomWidth => Some(P::BorderBottomStyle),
                    P::BorderLeftWidth => Some(P::BorderLeftStyle),
                    P::OutlineWidth => Some(P::OutlineStyle),
                    _ => None,
                };
                if s.is_some_and(|s| matches!(self.k(s), K::None | K::Hidden)) {
                    return "0px".into();
                }
                match (p, self.len[i - LEN0]) {
                    (P::LineHeight, Len::Num(n)) => px(n * self.em()),
                    (P::LetterSpacing, Len::Px(0.0)) => "normal".into(),
                    (_, l) => l.css(),
                }
            }
            Ty::Col => self.c(p).css(),
            Ty::Num => {
                let n = self.num[i - NUM0];
                if n.is_nan() {
                    if p == P::LineClamp {
                        "none".into()
                    } else {
                        "auto".into()
                    }
                } else {
                    num(n)
                }
            }
            Ty::Misc => match self.m(p) {
                Some(t) => match p {
                    P::FontFamily => css_text(t),
                    P::Transform => crate::paint::matrix_css(t, self),
                    P::SvgFill | P::SvgStroke | P::BoxShadow | P::TextShadow => t
                        .iter()
                        .map(|k| match color(k) {
                            Some(c) if !matches!(k, Tk::Func(..)) => {
                                if c == Color::CURRENT {
                                    self.c(P::Color).css()
                                } else {
                                    c.css()
                                }
                            }
                            _ => css_text(std::slice::from_ref(k)),
                        })
                        .collect::<Vec<_>>()
                        .join(" ")
                        .replace(" ,", ","),
                    _ => css_text(t),
                },
                None => match p {
                    P::SvgFill => "rgb(0, 0, 0)".into(),
                    _ => p.info().4.into(),
                },
            },
            Ty::Short => {
                let v: Vec<String> =
                    p.info().4.split(' ').filter(|s| !s.is_empty()).map(|n| self.css(P::parse(n).unwrap())).collect();
                match v.len() {
                    4 if !matches!(p, P::TextDecoration | P::Transition | P::GridArea) => {
                        if v[1] != v[3] {
                            v.join(" ")
                        } else if v[0] != v[2] {
                            v[..3].join(" ")
                        } else if v[0] != v[1] {
                            v[..2].join(" ")
                        } else {
                            v[0].clone()
                        }
                    }
                    2 if v[0] == v[1] => v[0].clone(),
                    _ => match p {
                        P::GridRow | P::GridColumn | P::GridArea => v.join(" / "),
                        P::Border => format!(
                            "{} {} {}",
                            self.css(P::BorderTopWidth),
                            self.css(P::BorderTopStyle),
                            self.css(P::BorderTopColor)
                        ),
                        P::Background => format!(
                            "{} {} {} {} / {} {} {}",
                            self.css(P::BackgroundColor),
                            v[0],
                            v[3],
                            v[1],
                            v[2],
                            v[5],
                            v[6]
                        )
                        .replace(" / auto padding-box border-box", " / auto padding-box border-box"),
                        P::Font => format!("{} {} {} / {} {}", v[0], v[2], v[4], v[5], v[6]).replace("normal 400 ", ""),
                        P::TextDecoration => {
                            let mut s = v[0].clone();
                            if v[1] != "solid" {
                                s += &format!(" {}", v[1]);
                            }
                            format!("{s} {}", v[2])
                        }
                        _ => v.join(" "),
                    },
                }
            }
        }
    }
    // ---- shorthand accessors used by layout and painting ----
    pub fn display(&self) -> K {
        self.k(P::Display)
    }
    pub fn border(&self, side: usize) -> f32 {
        if matches!(self.kw[P::BorderTopStyle as usize + side], K::None | K::Hidden) {
            0.0
        } else {
            self.len[P::BorderTopWidth as usize - LEN0 + side].or0(0.0)
        }
    }
    pub fn positioned(&self) -> bool {
        self.k(P::Position) != K::Static
    }
    pub fn out_of_flow(&self) -> bool {
        matches!(self.k(P::Position), K::Absolute | K::Fixed)
    }
    pub fn floating(&self) -> bool {
        self.k(P::Float) != K::None && !self.out_of_flow()
    }
    pub fn transformed(&self) -> bool {
        self.some(P::Transform).is_some()
            || self.some(P::Translate).is_some()
            || self.some(P::Rotate).is_some()
            || self.some(P::Scale).is_some()
    }
    /// Whether the box forms its own stacking context.
    pub fn stacking(&self) -> bool {
        self.n(P::Opacity) < 1.0
            || self.transformed()
            || matches!(self.k(P::Position), K::Fixed | K::Sticky)
            || self.positioned() && !self.n(P::ZIndex).is_nan()
            || self.k(P::Isolation) == K::Isolate
            || self.k(P::BlendMode) != K::Normal
            || self.some(P::Filter).is_some()
            || self.some(P::BackdropFilter).is_some()
            || self.some(P::ClipPath).is_some()
            || self.some(P::MaskImage).is_some()
            || self.m(P::WillChange).is_some_and(|t| t.iter().any(|k| matches!(k.id(), "transform" | "opacity")))
    }
    pub fn clips(&self) -> bool {
        self.k(P::OverflowX) != K::Visible || self.k(P::OverflowY) != K::Visible
    }
    pub fn inline_level(&self) -> bool {
        matches!(
            self.display(),
            K::Inline | K::InlineBlock | K::InlineFlex | K::InlineGrid | K::InlineTable | K::WebkitInlineBox
        )
    }
}
/// Replaces var() references.
pub fn subst(t: &[Tk], vars: &[(Name, Toks)], depth: u32) -> Option<Vec<Tk>> {
    if depth > 30 {
        return None;
    }
    let mut o = Vec::with_capacity(t.len());
    for k in t {
        match k {
            Tk::Func(n, a) if n.s() == "var" => {
                let Some(Tk::Id(n)) = a.first() else { return None };
                match vars
                    .iter()
                    .find(|x| x.0 == *n)
                    .filter(|x| wide(&x.1).is_none())
                    .map(|x| subst(&x.1, vars, depth + 1))
                {
                    Some(Some(v)) => o.extend(v),
                    _ => {
                        let c = a.iter().position(|k| *k == Tk::Comma)?;
                        o.extend(subst(&a[c + 1..], vars, depth + 1)?);
                    }
                }
            }
            Tk::Func(n, a) if has_var(a) => {
                let k = Tk::Func(*n, subst(a, vars, depth + 1)?.into());
                o.push(match color(&k) {
                    Some(c) if !matches!(n.s(), "light-dark") => Tk::Color(c),
                    _ => k,
                });
            }
            Tk::Block(c, a) if has_var(a) => o.push(Tk::Block(*c, subst(a, vars, depth + 1)?.into())),
            k => o.push(k.clone()),
        }
    }
    Some(o)
}
/// Presentational attributes as declarations.
pub fn attr_hints(d: &Dom, i: Id) -> Vec<Decl> {
    let mut o = vec![];
    let e = d.elem(i).unwrap();
    let t = e.tag.s();
    if e.ns == Ns::Svg {
        for (n, v) in &e.attrs {
            let s = n.s();
            if matches!(
                s,
                "fill"
                    | "stroke"
                    | "stroke-width"
                    | "stroke-linecap"
                    | "stroke-linejoin"
                    | "stroke-dasharray"
                    | "stroke-dashoffset"
                    | "stroke-miterlimit"
                    | "opacity"
                    | "fill-opacity"
                    | "stroke-opacity"
                    | "fill-rule"
                    | "clip-rule"
                    | "color"
                    | "font-size"
                    | "font-family"
                    | "font-weight"
                    | "font-style"
                    | "text-anchor"
                    | "display"
                    | "visibility"
                    | "stop-color"
                    | "stop-opacity"
                    | "letter-spacing"
                    | "clip-path"
                    | "filter"
                    | "pointer-events"
                    | "overflow"
            ) {
                let mut v = tokens(v);
                if s == "font-size" {
                    if let [Tk::Num(n)] = v[..] {
                        v = vec![Tk::Dim(n, Unit::Px)];
                    }
                }
                declare(s, v, false, &mut o);
            } else if t == "svg" && matches!(s, "width" | "height") {
                let mut v = tokens(v);
                if let [Tk::Num(n)] = v[..] {
                    v = vec![Tk::Dim(n, Unit::Px)];
                }
                declare(s, v, false, &mut o);
            }
        }
        return o;
    }
    if match e.attrs.iter().find(|a| a.0.s() == "dir") {
        Some(v) => v.1.eq_ignore_ascii_case("auto"),
        None => t == "bdi",
    } {
        let v = if matches!(t, "input" | "textarea") { d.value(i) } else { d.text_of(i) };
        let rtl = crate::text::first_strong(&v) == Some(true);
        declare("direction", tokens(if rtl { "rtl" } else { "ltr" }), false, &mut o);
    }
    let mut dim = |p: &str, v: &str| {
        let v = v.trim();
        let n: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if !n.is_empty() {
            declare(p, tokens(&if v.ends_with('%') { n + "%" } else { n + "px" }), false, &mut o);
        }
    };
    for (n, v) in &e.attrs {
        match (n.s(), t) {
            (
                "width",
                "img" | "table" | "td" | "th" | "iframe" | "video" | "canvas" | "embed" | "object" | "hr" | "col"
                | "colgroup",
            ) => {
                if t != "canvas" {
                    dim("width", v)
                }
            }
            ("height", "img" | "table" | "td" | "th" | "tr" | "iframe" | "video" | "embed" | "object") => {
                dim("height", v)
            }
            ("cellspacing", "table") => dim("border-spacing", v),
            ("hspace", "img") => {
                dim("margin-left", v);
                dim("margin-right", v);
            }
            ("vspace", "img") => {
                dim("margin-top", v);
                dim("margin-bottom", v);
            }
            _ => {}
        }
    }
    if matches!(t, "td" | "th") {
        let mut p = d.n(i).parent;
        for _ in 0..3 {
            if d.tag(p) == "table" {
                if let Some(v) = d.attr(p, "cellpadding") {
                    dim("padding", v);
                }
                if d.attr(p, "border").is_some_and(|b| b != "0") {
                    declare("border", tokens("1px inset gray"), false, &mut o);
                }
                break;
            }
            p = d.n(p).parent;
        }
    }
    let mut put = |p: &str, v: &str| {
        declare(p, tokens(v), false, &mut o);
    };
    let col = |v: &str| -> String {
        let v = v.trim();
        if named(&v.to_ascii_lowercase()).is_some() || v.starts_with('#') {
            v.into()
        } else {
            format!("#{v}")
        }
    };
    for (n, v) in &e.attrs {
        match (n.s(), t) {
            ("bgcolor", "body" | "table" | "td" | "th" | "tr" | "tbody" | "thead" | "tfoot") => {
                put("background-color", &col(v))
            }
            ("background", "body" | "table" | "td" | "th") => put("background-image", &format!("url(\"{v}\")")),
            ("text", "body") => put("color", &col(v)),
            ("color", "font") => put("color", &col(v)),
            ("face", "font") => put("font-family", v),
            ("size", "font") => {
                let k: i32 = v.trim_start_matches('+').parse().unwrap_or(3);
                let k = if v.starts_with(['+', '-']) { 3 + k } else { k };
                put(
                    "font-size",
                    ["10px", "10px", "13px", "16px", "18px", "24px", "32px", "48px"][k.clamp(1, 7) as usize],
                );
            }
            ("align", "img" | "iframe" | "table") if matches!(&**v, "left" | "right") => put("float", v),
            ("align", "table") if v.eq_ignore_ascii_case("center") => {
                put("margin-left", "auto");
                put("margin-right", "auto");
            }
            (
                "align",
                "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "td" | "th" | "tr" | "tbody" | "thead"
                | "caption",
            ) => put("text-align", if v.eq_ignore_ascii_case("center") { "-webkit-center" } else { v }),
            ("valign", _) => put("vertical-align", v),
            ("nowrap", "td" | "th") => put("white-space", "nowrap"),
            ("border", "table") if v.parse::<f32>().unwrap_or(1.0) > 0.0 => {
                put("border", &format!("{}px outset gray", v.parse::<f32>().unwrap_or(1.0)))
            }
            ("border", "img") => put("border", &format!("{v}px solid")),
            ("hidden", _) => put("display", "none"),
            ("dir", _) if !v.eq_ignore_ascii_case("auto") => put("direction", &v.to_ascii_lowercase()),
            ("color" | "bgcolor", "hr") => put("border-color", &col(v)),
            ("type", "ol" | "ul" | "li") => put(
                "list-style-type",
                match &**v {
                    "1" => "decimal",
                    "a" => "lower-alpha",
                    "A" => "upper-alpha",
                    "i" => "lower-roman",
                    "I" => "upper-roman",
                    v => v,
                },
            ),
            _ => {}
        }
    }
    o
}
