//! The shading language: preprocessor, parser and type checker for GLSL ES
//! 1.00 and 3.00. The result is a typed tree with all names resolved.
use std::collections::HashMap;
use std::rc::Rc;

pub type R<T> = Result<T, String>;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum B {
    F,
    I,
    U,
    B,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dim {
    D2,
    Cube,
    D3,
    Array,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sampler {
    pub dim: Dim,
    pub of: B,
    pub shadow: bool,
}
#[derive(PartialEq, Debug)]
pub struct Struct {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}
#[derive(Clone, PartialEq, Debug)]
pub enum Ty {
    Void,
    /// A scalar or vector.
    V(B, u8),
    /// Columns and rows.
    M(u8, u8),
    S(Sampler),
    St(Rc<Struct>),
    A(Rc<Ty>, u32),
}
pub const F: Ty = Ty::V(B::F, 1);
pub const I: Ty = Ty::V(B::I, 1);
pub const U: Ty = Ty::V(B::U, 1);
pub const BOOL: Ty = Ty::V(B::B, 1);
impl Ty {
    /// The number of scalars inside.
    pub fn size(&self) -> usize {
        match self {
            Ty::Void => 0,
            Ty::V(_, n) => *n as usize,
            Ty::M(c, r) => (c * r) as usize,
            Ty::S(_) => 1,
            Ty::St(s) => s.fields.iter().map(|f| f.1.size()).sum(),
            Ty::A(t, n) => t.size() * *n as usize,
        }
    }
    pub fn base(&self) -> B {
        match self {
            Ty::V(b, _) => *b,
            Ty::M(..) => B::F,
            Ty::S(_) => B::I,
            Ty::A(t, _) => t.base(),
            _ => B::F,
        }
    }
    pub fn name(&self) -> String {
        let p = |b: &B| ["", "i", "u", "b"][*b as usize];
        match self {
            Ty::Void => "void".into(),
            Ty::V(b, 1) => ["float", "int", "uint", "bool"][*b as usize].into(),
            Ty::V(b, n) => format!("{}vec{n}", p(b)),
            Ty::M(c, r) if c == r => format!("mat{c}"),
            Ty::M(c, r) => format!("mat{c}x{r}"),
            Ty::S(s) => format!(
                "{}sampler{}{}",
                p(&s.of),
                ["2D", "Cube", "3D", "2DArray"][s.dim as usize],
                if s.shadow { "Shadow" } else { "" }
            ),
            Ty::St(s) => s.name.clone(),
            Ty::A(t, n) => format!("{}[{n}]", t.name()),
        }
    }
    fn samples(&self) -> bool {
        match self {
            Ty::S(_) => true,
            Ty::A(t, _) => t.samples(),
            Ty::St(s) => s.fields.iter().any(|f| f.1.samples()),
            _ => false,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Local,
    Global,
    Attr,
    VaryIn,
    VaryOut,
    /// An index into [`Shader::uniforms`].
    Uniform(usize),
    /// Block and member; the member is `usize::MAX` for the whole block.
    Block(usize, usize),
    /// A colour of the fragment shader.
    Out(u32),
    /// Something with a fixed meaning.
    Built(Built),
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Built {
    Position,
    PointSize,
    VertexId,
    InstanceId,
    FragCoord,
    PointCoord,
    FrontFacing,
    FragDepth,
}
pub struct Var {
    pub name: String,
    pub ty: Ty,
    pub kind: Kind,
    /// Indexed with something only known when running, so it lives in memory.
    pub mem: bool,
    pub used: bool,
    pub written: bool,
    pub konst: Option<Rc<Vec<u32>>>,
    pub loc: i32,
    pub flat: bool,
    read_only: bool,
}
pub type Id = usize;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Shl,
    Shr,
    And,
    Or,
    Xor,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    LAnd,
    LOr,
    LXor,
}
#[derive(Clone, Debug)]
pub enum E {
    Const(Rc<Vec<u32>>),
    Var(Id),
    Swz(Box<Ex>, Vec<u8>),
    Idx(Box<Ex>, Box<Ex>),
    Field(Box<Ex>, usize),
    Neg(Box<Ex>),
    Not(Box<Ex>),
    Inv(Box<Ex>),
    Bin(Op, Box<Ex>, Box<Ex>),
    Set(Box<Ex>, Box<Ex>),
    SetOp(Op, Box<Ex>, Box<Ex>),
    /// Adds 1 or -1; true yields the old value.
    Inc(Box<Ex>, i32, bool),
    Cond(Box<Ex>, Box<Ex>, Box<Ex>),
    Comma(Box<Ex>, Box<Ex>),
    Cons(Vec<Ex>),
    Call(usize, Vec<Ex>),
    Built(&'static str, Vec<Ex>),
}
#[derive(Clone, Debug)]
pub struct Ex {
    pub t: Ty,
    pub e: E,
}
#[derive(Debug)]
pub enum St {
    Let(Id, Option<Ex>),
    Ex(Ex),
    If(Ex, Vec<St>, Vec<St>),
    /// Condition, step, body, and whether the condition comes last.
    Loop(Option<Ex>, Option<Ex>, Vec<St>, bool),
    /// Cases with their labels; None is `default`.
    Switch(Ex, Vec<(Vec<Option<Ex>>, Vec<St>)>),
    Block(Vec<St>),
    Break,
    Continue,
    Return(Option<Ex>),
    Discard,
}
pub struct Func {
    pub name: String,
    pub ret: Ty,
    /// Variable, passed in, passed out.
    pub args: Vec<(Id, bool, bool)>,
    pub body: Option<Vec<St>>,
}
pub struct Block {
    pub name: String,
    pub inst: Option<String>,
    pub ty: Rc<Struct>,
    pub count: u32,
    /// The size in bytes, and the start and row order of each member.
    pub size: usize,
    pub members: Vec<(usize, bool)>,
}
pub struct Shader {
    pub vertex: bool,
    pub es3: bool,
    pub vars: Vec<Var>,
    pub funcs: Vec<Func>,
    pub main: usize,
    pub uniforms: Vec<Id>,
    pub blocks: Vec<Block>,
    /// Global variables with their initial values, in order.
    pub init: Vec<(Id, Ex)>,
    pub discards: bool,
}

// ---- tokens ----
#[derive(Clone, PartialEq, Debug)]
enum T {
    Id(String),
    Num(Ty, u32),
    P(&'static str),
    End,
}
type Tok = (T, u32);
static PUNCT: &[&str] = &[
    "<<=", ">>=", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", ">>", "<=", ">=", "==", "!=", "&&",
    "||", "^^", "##", "+", "-", "*", "/", "%", "&", "|", "^", "<", ">", "=", "!", "~", "(", ")", "[", "]", "{", "}",
    ",", ";", ":", "?", ".", "#",
];
fn lex(s: &str, line: u32, out: &mut Vec<Tok>) -> R<()> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let a = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((T::Id(s[a..i].into()), line));
        } else if c.is_ascii_digit() || c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let a = i;
            let bad = || format!("ERROR: 0:{line}: '{}' : invalid number", &s[a..]);
            if c == b'0' && b.get(i + 1).is_some_and(|c| c | 32 == b'x') {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                let v = u32::from_str_radix(&s[a + 2..i], 16).map_err(|_| bad())?;
                let u = b.get(i).is_some_and(|c| c | 32 == b'u');
                i += u as usize;
                out.push((T::Num(if u { U } else { I }, v), line));
                continue;
            }
            while i < b.len()
                && (b[i].is_ascii_digit()
                    || b[i] == b'.'
                    || b[i] | 32 == b'e'
                    || matches!(b[i], b'+' | b'-') && b[i - 1] | 32 == b'e')
            {
                i += 1;
            }
            let t = &s[a..i];
            if t.contains(['.', 'e', 'E']) || b.get(i).is_some_and(|c| c | 32 == b'f') {
                i += b.get(i).is_some_and(|c| c | 32 == b'f') as usize;
                out.push((T::Num(F, t.parse::<f32>().map_err(|_| bad())?.to_bits()), line));
            } else {
                let u = b.get(i).is_some_and(|c| c | 32 == b'u');
                i += u as usize;
                let v = if t.len() > 1 && t.starts_with('0') { u32::from_str_radix(t, 8) } else { t.parse() };
                out.push((T::Num(if u { U } else { I }, v.map_err(|_| bad())?), line));
            }
        } else {
            let Some(p) = PUNCT.iter().find(|p| s[i..].starts_with(**p)) else {
                return Err(format!("ERROR: 0:{line}: '{}' : invalid character", s[i..].chars().next().unwrap()));
            };
            i += p.len();
            out.push((T::P(p), line));
        }
    }
    Ok(())
}

// ---- preprocessor ----
#[derive(Clone)]
struct Macro {
    args: Option<Vec<String>>,
    body: Vec<T>,
}
struct Pre {
    macros: HashMap<String, Macro>,
    es3: bool,
}
/// Removes comments and joins continued lines, keeping the line count.
fn clean(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let s = s.replace("\r\n", "\n").replace("\\\n", "\u{1}");
    let mut it = s.chars().peekable();
    let mut held = 0;
    while let Some(c) = it.next() {
        match (c, it.peek()) {
            ('/', Some('/')) => {
                while it.peek().is_some_and(|c| *c != '\n') {
                    held += (it.next() == Some('\u{1}')) as usize;
                }
            }
            ('/', Some('*')) => {
                it.next();
                let mut last = ' ';
                for c in it.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    held += matches!(c, '\n' | '\u{1}') as usize;
                    last = c;
                }
                o.push(' ');
            }
            ('\u{1}', _) => {
                held += 1;
                o.push(' ');
            }
            ('\n', _) => {
                o.push('\n');
                for _ in 0..std::mem::take(&mut held) {
                    o.push('\n');
                }
            }
            _ => o.push(c),
        }
    }
    o
}
impl Pre {
    fn run(&mut self, src: &str) -> R<Vec<Tok>> {
        let src = clean(src);
        let mut out = vec![];
        let mut text: Vec<Tok> = vec![];
        // Whether each open #if is active, and whether a branch was taken.
        let mut ifs: Vec<(bool, bool)> = vec![];
        for (n, l) in src.split('\n').enumerate() {
            let n = n as u32 + 1;
            let on = ifs.iter().all(|i| i.0);
            let t = l.trim_start();
            let Some(d) = t.strip_prefix('#') else {
                if on {
                    lex(l, n, &mut text)?;
                }
                continue;
            };
            let d = d.trim();
            let e = d.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(d.len());
            let (k, rest) = (&d[..e], d[e..].trim());
            let up = ifs.len() < 2 || ifs[..ifs.len() - 1].iter().all(|i| i.0);
            let word = || rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or("");
            match k {
                "ifdef" | "ifndef" => {
                    let v = on && self.macros.contains_key(word()) == (k == "ifdef");
                    ifs.push((v, v));
                }
                "if" => {
                    let v = on && self.cond(rest, n)?;
                    ifs.push((v, v));
                }
                "elif" => {
                    let taken = ifs.last().ok_or_else(|| format!("ERROR: 0:{n}: '#elif' : no matching #if"))?.1;
                    let v = up && !taken && self.cond(rest, n)?;
                    *ifs.last_mut().unwrap() = (v, taken || v);
                }
                "else" => {
                    let i = ifs.last_mut().ok_or_else(|| format!("ERROR: 0:{n}: '#else' : no matching #if"))?;
                    *i = (up && !i.1, true);
                }
                "endif" => {
                    ifs.pop().ok_or_else(|| format!("ERROR: 0:{n}: '#endif' : no matching #if"))?;
                }
                _ if !on => {}
                "define" => {
                    // Text before this line still sees the old macros.
                    self.expand(std::mem::take(&mut text), &mut out, &mut vec![])?;
                    let name = word().to_string();
                    let mut r = &rest[name.len()..];
                    let args = if r.starts_with('(') {
                        let e = r.find(')').ok_or_else(|| format!("ERROR: 0:{n}: '#define' : missing ')'"))?;
                        let a = r[1..e].split(',').map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
                        r = &r[e + 1..];
                        Some(a)
                    } else {
                        None
                    };
                    let mut b = vec![];
                    lex(r, n, &mut b)?;
                    self.macros.insert(name, Macro { args, body: b.into_iter().map(|t| t.0).collect() });
                }
                "undef" => {
                    self.expand(std::mem::take(&mut text), &mut out, &mut vec![])?;
                    self.macros.remove(word());
                }
                "error" => return Err(format!("ERROR: 0:{n}: '#error' : {rest}")),
                "version" | "extension" | "pragma" | "line" | "" => {}
                _ => return Err(format!("ERROR: 0:{n}: '{k}' : invalid directive name")),
            }
        }
        if !ifs.is_empty() {
            return Err("ERROR: 0:0: '' : unterminated #if".into());
        }
        self.expand(text, &mut out, &mut vec![])?;
        Ok(out)
    }
    fn expand(&self, v: Vec<Tok>, out: &mut Vec<Tok>, busy: &mut Vec<String>) -> R<()> {
        let mut i = 0;
        while i < v.len() {
            let (T::Id(n), line) = &v[i] else {
                out.push(v[i].clone());
                i += 1;
                continue;
            };
            i += 1;
            if n == "__LINE__" {
                out.push((T::Num(I, *line), *line));
                continue;
            }
            let Some(m) = self.macros.get(n).filter(|_| !busy.contains(n)) else {
                out.push(v[i - 1].clone());
                continue;
            };
            let mut body: Vec<Tok> = vec![];
            if let Some(names) = &m.args {
                if v.get(i).map(|t| &t.0) != Some(&T::P("(")) {
                    out.push(v[i - 1].clone());
                    continue;
                }
                let (mut args, mut depth) = (vec![vec![]], 0);
                loop {
                    i += 1;
                    let Some(t) = v.get(i) else {
                        return Err(format!("ERROR: 0:{line}: '{n}' : unterminated macro call"));
                    };
                    match &t.0 {
                        T::P(")") if depth == 0 => break,
                        T::P(",") if depth == 0 => {
                            args.push(vec![]);
                            continue;
                        }
                        T::P("(") => depth += 1,
                        T::P(")") => depth -= 1,
                        _ => {}
                    }
                    args.last_mut().unwrap().push(t.clone());
                }
                i += 1;
                if args.len() != names.len() && !(names.is_empty() && args[0].is_empty()) {
                    return Err(format!("ERROR: 0:{line}: '{n}' : wrong number of macro arguments"));
                }
                let mut full = vec![];
                for a in args {
                    let mut o = vec![];
                    self.expand(a, &mut o, busy)?;
                    full.push(o);
                }
                for t in &m.body {
                    match t {
                        T::Id(x) if names.contains(x) => {
                            body.extend(full[names.iter().position(|a| a == x).unwrap()].iter().cloned())
                        }
                        _ => body.push((t.clone(), *line)),
                    }
                }
            } else {
                body = m.body.iter().map(|t| (t.clone(), *line)).collect();
            }
            // Joined names.
            while let Some(p) = body.iter().position(|t| t.0 == T::P("##")) {
                if p == 0 || p + 1 >= body.len() {
                    break;
                }
                let s = |t: &T| match t {
                    T::Id(s) => s.clone(),
                    T::Num(t, v) if *t != F => v.to_string(),
                    _ => String::new(),
                };
                let j = s(&body[p - 1].0) + &s(&body[p + 1].0);
                body.splice(p - 1..p + 2, [(T::Id(j), *line)]);
            }
            busy.push(n.clone());
            self.expand(body, out, busy)?;
            busy.pop();
        }
        Ok(())
    }
    fn cond(&self, s: &str, line: u32) -> R<bool> {
        let mut t = vec![];
        lex(s, line, &mut t)?;
        let mut u = vec![];
        let mut i = 0;
        while i < t.len() {
            if t[i].0 == T::Id("defined".into()) {
                let p = t.get(i + 1).map(|t| &t.0) == Some(&T::P("("));
                let Some((T::Id(n), _)) = t.get(i + 1 + p as usize) else {
                    return Err(format!("ERROR: 0:{line}: 'defined' : syntax error"));
                };
                u.push((T::Num(I, self.macros.contains_key(n) as u32), line));
                i += 2 + 2 * p as usize;
            } else {
                u.push(t[i].clone());
                i += 1;
            }
        }
        let mut o = vec![];
        self.expand(u, &mut o, &mut vec![])?;
        let mut i = 0;
        let v = value(&o, &mut i, 0).ok_or_else(|| format!("ERROR: 0:{line}: '#if' : invalid expression"))?;
        Ok(v != 0)
    }
}
/// A preprocessor expression.
fn value(t: &[Tok], i: &mut usize, min: u8) -> Option<i64> {
    let mut a = match t.get(*i).map(|t| &t.0)? {
        T::Num(_, v) => {
            *i += 1;
            *v as i32 as i64
        }
        T::Id(_) => {
            *i += 1;
            0
        }
        T::P("(") => {
            *i += 1;
            let v = value(t, i, 0)?;
            *i += 1;
            v
        }
        T::P(p @ ("!" | "-" | "+" | "~")) => {
            *i += 1;
            let v = value(t, i, 20)?;
            match *p {
                "!" => (v == 0) as i64,
                "-" => -v,
                "~" => !v,
                _ => v,
            }
        }
        _ => return None,
    };
    while let Some(T::P(p)) = t.get(*i).map(|t| &t.0) {
        let Some((op, l)) = binary(p).filter(|x| x.1 > min) else { break };
        *i += 1;
        let b = value(t, i, l)?;
        a = match op {
            Op::Add => a + b,
            Op::Sub => a - b,
            Op::Mul => a.wrapping_mul(b),
            Op::Div => a.checked_div(b)?,
            Op::Rem => a.checked_rem(b)?,
            Op::Shl => a << (b & 31),
            Op::Shr => a >> (b & 31),
            Op::And => a & b,
            Op::Or => a | b,
            Op::Xor => a ^ b,
            Op::Lt => (a < b) as i64,
            Op::Gt => (a > b) as i64,
            Op::Le => (a <= b) as i64,
            Op::Ge => (a >= b) as i64,
            Op::Eq => (a == b) as i64,
            Op::Ne => (a != b) as i64,
            Op::LAnd => (a != 0 && b != 0) as i64,
            Op::LOr => (a != 0 || b != 0) as i64,
            Op::LXor => ((a != 0) != (b != 0)) as i64,
        };
    }
    Some(a)
}
fn binary(p: &str) -> Option<(Op, u8)> {
    Some(match p {
        "*" => (Op::Mul, 11),
        "/" => (Op::Div, 11),
        "%" => (Op::Rem, 11),
        "+" => (Op::Add, 10),
        "-" => (Op::Sub, 10),
        "<<" => (Op::Shl, 9),
        ">>" => (Op::Shr, 9),
        "<" => (Op::Lt, 8),
        ">" => (Op::Gt, 8),
        "<=" => (Op::Le, 8),
        ">=" => (Op::Ge, 8),
        "==" => (Op::Eq, 7),
        "!=" => (Op::Ne, 7),
        "&" => (Op::And, 6),
        "^" => (Op::Xor, 5),
        "|" => (Op::Or, 4),
        "&&" => (Op::LAnd, 3),
        "^^" => (Op::LXor, 2),
        "||" => (Op::LOr, 1),
        _ => return None,
    })
}

// ---- library functions written in the language itself ----
/// `T` stands for float and its vectors.
static LIB: &[(&str, &str)] = &[
    ("radians", "T radians(T x){return x*0.017453292519943295;}"),
    ("degrees", "T degrees(T x){return x*57.29577951308232;}"),
    ("tan", "T tan(T x){return sin(x)/cos(x);}"),
    ("asin", "T asin(T x){return atan(x,sqrt(max(T(0.0),(1.0-x)*(1.0+x))));}"),
    ("acos", "T acos(T x){return atan(sqrt(max(T(0.0),(1.0-x)*(1.0+x))),x);}"),
    ("sinh", "T sinh(T x){T e=exp(x);return (e-1.0/e)*0.5;}"),
    ("cosh", "T cosh(T x){T e=exp(x);return (e+1.0/e)*0.5;}"),
    ("tanh", "T tanh(T x){T e=exp(2.0*clamp(x,-20.0,20.0));return (e-1.0)/(e+1.0);}"),
    ("asinh", "T asinh(T x){return sign(x)*log(abs(x)+sqrt(x*x+1.0));}"),
    ("acosh", "T acosh(T x){return log(x+sqrt(x*x-1.0));}"),
    ("atanh", "T atanh(T x){return 0.5*log((1.0+x)/(1.0-x));}"),
    ("distance", "float distance(T a,T b){return length(a-b);}"),
    ("reflect", "T reflect(T i,T n){return i-2.0*dot(n,i)*n;}"),
    ("refract", "T refract(T i,T n,float e){float d=dot(n,i),k=1.0-e*e*(1.0-d*d);return k<0.0?T(0.0):e*i-(e*d+sqrt(max(k,0.0)))*n;}"),
    ("faceforward", "T faceforward(T n,T i,T r){return dot(r,i)<0.0?n:-n;}"),
    ("smoothstep", "T smoothstep(T a,T b,T x){T t=clamp((x-a)/(b-a),0.0,1.0);return t*t*(3.0-2.0*t);} _V T smoothstep(float a,float b,T x){T t=clamp((x-a)/(b-a),0.0,1.0);return t*t*(3.0-2.0*t);}"),
    ("fwidth", "T fwidth(T x){return abs(dFdx(x))+abs(dFdy(x));}"),
    ("modf", "T modf(T x,out T i){i=trunc(x);return x-i;}"),
    ("determinant", "float determinant(mat2 m){return m[0].x*m[1].y-m[1].x*m[0].y;} float determinant(mat3 m){return dot(m[0],cross(m[1],m[2]));} float determinant(mat4 m){float a=m[0].x*m[1].y-m[0].y*m[1].x,b=m[0].x*m[1].z-m[0].z*m[1].x,c=m[0].x*m[1].w-m[0].w*m[1].x,d=m[0].y*m[1].z-m[0].z*m[1].y,e=m[0].y*m[1].w-m[0].w*m[1].y,f=m[0].z*m[1].w-m[0].w*m[1].z,g=m[2].x*m[3].y-m[2].y*m[3].x,h=m[2].x*m[3].z-m[2].z*m[3].x,i=m[2].x*m[3].w-m[2].w*m[3].x,j=m[2].y*m[3].z-m[2].z*m[3].y,k=m[2].y*m[3].w-m[2].w*m[3].y,l=m[2].z*m[3].w-m[2].w*m[3].z;return a*l-b*k+c*j+d*i-e*h+f*g;}"),
    ("inverse", "mat2 inverse(mat2 m){return mat2(m[1].y,-m[0].y,-m[1].x,m[0].x)/(m[0].x*m[1].y-m[1].x*m[0].y);} mat3 inverse(mat3 m){vec3 a=cross(m[1],m[2]),b=cross(m[2],m[0]),c=cross(m[0],m[1]);float d=1.0/dot(m[0],a);return mat3(a.x,b.x,c.x,a.y,b.y,c.y,a.z,b.z,c.z)*d;} mat4 inverse(mat4 m){float a=m[0].x*m[1].y-m[0].y*m[1].x,b=m[0].x*m[1].z-m[0].z*m[1].x,c=m[0].x*m[1].w-m[0].w*m[1].x,d=m[0].y*m[1].z-m[0].z*m[1].y,e=m[0].y*m[1].w-m[0].w*m[1].y,f=m[0].z*m[1].w-m[0].w*m[1].z,g=m[2].x*m[3].y-m[2].y*m[3].x,h=m[2].x*m[3].z-m[2].z*m[3].x,i=m[2].x*m[3].w-m[2].w*m[3].x,j=m[2].y*m[3].z-m[2].z*m[3].y,k=m[2].y*m[3].w-m[2].w*m[3].y,l=m[2].z*m[3].w-m[2].w*m[3].z,t=1.0/(a*l-b*k+c*j+d*i-e*h+f*g);return mat4(m[1].y*l-m[1].z*k+m[1].w*j,m[0].z*k-m[0].y*l-m[0].w*j,m[3].y*f-m[3].z*e+m[3].w*d,m[2].z*e-m[2].y*f-m[2].w*d,m[1].z*i-m[1].x*l-m[1].w*h,m[0].x*l-m[0].z*i+m[0].w*h,m[3].z*c-m[3].x*f-m[3].w*b,m[2].x*f-m[2].z*c+m[2].w*b,m[1].x*k-m[1].y*i+m[1].w*g,m[0].y*i-m[0].x*k-m[0].w*g,m[3].x*e-m[3].y*c+m[3].w*a,m[2].y*c-m[2].x*e-m[2].w*a,m[1].y*h-m[1].x*j-m[1].z*g,m[0].x*j-m[0].y*h+m[0].z*g,m[3].y*b-m[3].x*d-m[3].z*a,m[2].x*d-m[2].y*b+m[2].z*a)*t;}"),
    ("packSnorm2x16", "uint packSnorm2x16(vec2 v){ivec2 i=ivec2(round(clamp(v,-1.0,1.0)*32767.0));return uint(i.x&65535)|uint(i.y)<<16u;}"),
    ("packUnorm2x16", "uint packUnorm2x16(vec2 v){uvec2 i=uvec2(round(clamp(v,0.0,1.0)*65535.0));return i.x|i.y<<16u;}"),
    ("unpackSnorm2x16", "vec2 unpackSnorm2x16(uint p){ivec2 i=ivec2(int(p<<16u)>>16,int(p)>>16);return clamp(vec2(i)/32767.0,-1.0,1.0);}"),
    ("unpackUnorm2x16", "vec2 unpackUnorm2x16(uint p){return vec2(uvec2(p&65535u,p>>16u))/65535.0;}"),
    ("packHalf2x16", "uint _half(float f){uint b=floatBitsToUint(f),s=b>>16u&32768u,a=b&0x7fffffffu;if(a>=0x7f800000u)return s|(a>0x7f800000u?0x7e00u:0x7c00u);if(a>=0x477ff000u)return s|0x7c00u;if(a<0x38800000u)return s|uint(roundEven(abs(f)*16777216.0));uint r=a-0x38000000u;return s|(r+4095u+(r>>13u&1u)>>13u);} uint packHalf2x16(vec2 v){return _half(v.x)|_half(v.y)<<16u;}"),
    ("unpackHalf2x16", "float _full(uint h){uint s=(h&32768u)<<16u,e=h>>10u&31u,m=h&1023u;if(e==31u)return uintBitsToFloat(s|0x7f800000u|m<<13u);if(e==0u){float f=float(m)*5.9604644775390625e-8;return s!=0u?-f:f;}return uintBitsToFloat(s|e+112u<<23u|m<<13u);} vec2 unpackHalf2x16(uint p){return vec2(_full(p&65535u),_full(p>>16u));}"),
];
/// Functions the code generator knows.
static CORE: &[&str] = &[
    "sin",
    "cos",
    "atan",
    "exp",
    "log",
    "exp2",
    "log2",
    "sqrt",
    "inversesqrt",
    "pow",
    "abs",
    "sign",
    "floor",
    "ceil",
    "fract",
    "trunc",
    "round",
    "roundEven",
    "mod",
    "min",
    "max",
    "clamp",
    "mix",
    "step",
    "length",
    "dot",
    "cross",
    "normalize",
    "dFdx",
    "dFdy",
    "lessThan",
    "lessThanEqual",
    "greaterThan",
    "greaterThanEqual",
    "equal",
    "notEqual",
    "any",
    "all",
    "not",
    "isnan",
    "isinf",
    "floatBitsToInt",
    "floatBitsToUint",
    "intBitsToFloat",
    "uintBitsToFloat",
    "matrixCompMult",
    "outerProduct",
    "transpose",
];

// ---- parser ----
#[derive(Clone)]
enum Sym {
    Var(Id),
    Type(Ty),
}
struct Parser {
    t: Vec<Tok>,
    i: usize,
    sh: Shader,
    scopes: Vec<HashMap<String, Sym>>,
    names: HashMap<String, Vec<usize>>,
    ret: Ty,
    loops: usize,
    switches: usize,
    lib: bool,
}
#[derive(Default, Clone)]
struct Quals {
    konst: bool,
    attr: bool,
    varying: bool,
    uniform: bool,
    inn: bool,
    out: bool,
    flat: bool,
    loc: i32,
    row: bool,
    precision: bool,
}
type Bx = Box<Ex>;
fn bx(e: Ex) -> Bx {
    Box::new(e)
}
fn konst(t: Ty, v: Vec<u32>) -> Ex {
    Ex { t, e: E::Const(Rc::new(v)) }
}
pub fn compile(src: &str, vertex: bool, max_draw: u32) -> R<Shader> {
    let first = clean(src);
    let es3 = first.trim_start().starts_with("#version 300 es");
    let mut pre = Pre { macros: HashMap::new(), es3 };
    let mut def = |n: &str, v: u32| {
        pre.macros.insert(n.into(), Macro { args: None, body: vec![T::Num(I, v)] });
    };
    def("GL_ES", 1);
    def("__VERSION__", if es3 { 300 } else { 100 });
    def("GL_FRAGMENT_PRECISION_HIGH", 1);
    if !es3 {
        for e in
            ["GL_OES_standard_derivatives", "GL_EXT_shader_texture_lod", "GL_EXT_frag_depth", "GL_EXT_draw_buffers"]
        {
            def(e, 1);
        }
    }
    let t = pre.run(src)?;
    debug_assert_eq!(pre.es3, es3);
    let sh = Shader {
        vertex,
        es3,
        vars: vec![],
        funcs: vec![],
        main: usize::MAX,
        uniforms: vec![],
        blocks: vec![],
        init: vec![],
        discards: false,
    };
    let mut p = Parser {
        t,
        i: 0,
        sh,
        scopes: vec![HashMap::new()],
        names: HashMap::new(),
        ret: Ty::Void,
        loops: 0,
        switches: 0,
        lib: false,
    };
    p.t.push((T::End, p.t.last().map_or(1, |t| t.1)));
    p.builtins(max_draw);
    p.scopes.push(HashMap::new());
    while p.t[p.i].0 != T::End {
        p.global()?;
    }
    let main = p.names.get("main").and_then(|f| f.iter().copied().find(|f| p.sh.funcs[*f].body.is_some()));
    p.sh.main = main.ok_or("ERROR: 0:0: 'main' : function not defined")?;
    Ok(p.sh)
}
impl Parser {
    fn builtins(&mut self, max_draw: u32) {
        let v4 = Ty::V(B::F, 4);
        let (vertex, es3) = (self.sh.vertex, self.sh.es3);
        let mut add = |n: &str, ty: Ty, kind, ro, konst: Option<u32>| {
            let i = self.sh.vars.len();
            self.sh.vars.push(Var {
                name: n.into(),
                ty,
                kind,
                mem: false,
                used: false,
                written: false,
                konst: konst.map(|v| Rc::new(vec![v])),
                loc: -1,
                flat: false,
                read_only: ro,
            });
            self.scopes[0].insert(n.into(), Sym::Var(i));
        };
        use Built::*;
        if vertex {
            add("gl_Position", v4, Kind::Built(Position), false, None);
            add("gl_PointSize", F, Kind::Built(PointSize), false, None);
            if es3 {
                add("gl_VertexID", I, Kind::Built(VertexId), true, None);
                add("gl_InstanceID", I, Kind::Built(InstanceId), true, None);
            }
        } else {
            add("gl_FragCoord", v4.clone(), Kind::Built(FragCoord), true, None);
            add("gl_PointCoord", Ty::V(B::F, 2), Kind::Built(PointCoord), true, None);
            add("gl_FrontFacing", BOOL, Kind::Built(FrontFacing), true, None);
            add(if es3 { "gl_FragDepth" } else { "gl_FragDepthEXT" }, F, Kind::Built(FragDepth), false, None);
            if !es3 {
                add("gl_FragColor", v4.clone(), Kind::Out(0), false, None);
                add("gl_FragData", Ty::A(Rc::new(v4), max_draw), Kind::Out(0), false, None);
            }
        }
        for (n, v) in [
            ("MaxVertexAttribs", 16),
            ("MaxVertexUniformVectors", 1024),
            ("MaxVaryingVectors", 30),
            ("MaxVertexOutputVectors", 32),
            ("MaxFragmentInputVectors", 31),
            ("MaxVertexTextureImageUnits", 16),
            ("MaxCombinedTextureImageUnits", 32),
            ("MaxTextureImageUnits", 16),
            ("MaxFragmentUniformVectors", 1024),
            ("MaxDrawBuffers", max_draw),
        ] {
            add(&format!("gl_{n}"), I, Kind::Local, true, Some(v));
        }
    }
    // -- helpers --
    fn err<X>(&self, what: &str, m: &str) -> R<X> {
        Err(format!("ERROR: 0:{}: '{what}' : {m}", self.t[self.i.min(self.t.len() - 1)].1))
    }
    fn is(&mut self, p: &str) -> bool {
        let y = matches!(&self.t[self.i].0, T::P(q) if *q == p);
        self.i += y as usize;
        y
    }
    fn at(&self, p: &str) -> bool {
        matches!(&self.t[self.i].0, T::P(q) if *q == p)
    }
    fn word(&mut self, w: &str) -> bool {
        let y = matches!(&self.t[self.i].0, T::Id(q) if q == w);
        self.i += y as usize;
        y
    }
    fn here(&self) -> String {
        match &self.t[self.i].0 {
            T::Id(s) => s.clone(),
            T::P(p) => p.to_string(),
            T::Num(..) => "number".into(),
            T::End => "end of file".into(),
        }
    }
    fn need(&mut self, p: &str) -> R<()> {
        if self.is(p) {
            return Ok(());
        }
        self.err(&self.here(), &format!("syntax error, expected '{p}'"))
    }
    fn ident(&mut self) -> R<String> {
        if let T::Id(s) = &self.t[self.i].0 {
            let s = s.clone();
            self.i += 1;
            return Ok(s);
        }
        self.err(&self.here(), "syntax error, expected a name")
    }
    fn find(&self, n: &str) -> Option<Sym> {
        self.scopes.iter().rev().find_map(|s| s.get(n)).cloned()
    }
    fn var(&mut self, name: &str, ty: Ty, kind: Kind) -> R<Id> {
        let s = self.scopes.last_mut().unwrap();
        if s.contains_key(name) && kind == Kind::Local {
            return self.err(name, "redefinition");
        }
        if !self.lib && name.starts_with("gl_") {
            return self.err(name, "reserved built-in name");
        }
        let i = self.sh.vars.len();
        s.insert(name.into(), Sym::Var(i));
        self.sh.vars.push(Var {
            name: name.into(),
            ty,
            kind,
            mem: false,
            used: false,
            written: false,
            konst: None,
            loc: -1,
            flat: false,
            read_only: false,
        });
        Ok(i)
    }
    // -- types --
    fn named(&self, n: &str) -> Option<Ty> {
        let v = |b, s: &str| s.parse::<u8>().ok().filter(|n| (2..=4).contains(n)).map(|n| Ty::V(b, n));
        Some(match n {
            "void" => Ty::Void,
            "float" => F,
            "int" => I,
            "uint" => U,
            "bool" => BOOL,
            _ => {
                if let Some(r) = n.strip_prefix("vec") {
                    return v(B::F, r);
                }
                if let Some(r) = n.strip_prefix("ivec") {
                    return v(B::I, r);
                }
                if let Some(r) = n.strip_prefix("uvec") {
                    return v(B::U, r);
                }
                if let Some(r) = n.strip_prefix("bvec") {
                    return v(B::B, r);
                }
                if let Some(r) = n.strip_prefix("mat") {
                    let r = r.as_bytes();
                    let d = |c: u8| (b'2'..=b'4').contains(&c).then(|| c - b'0');
                    return match r {
                        [a] => Some(Ty::M(d(*a)?, d(*a)?)),
                        [a, b'x', b] => Some(Ty::M(d(*a)?, d(*b)?)),
                        _ => None,
                    };
                }
                let (of, r) = match n.as_bytes()[0] {
                    b'i' => (B::I, &n[1..]),
                    b'u' => (B::U, &n[1..]),
                    _ => (B::F, n),
                };
                if let Some(r) = r.strip_prefix("sampler") {
                    let (r, shadow) = r.strip_suffix("Shadow").map_or((r, false), |r| (r, true));
                    let dim = match r {
                        "2D" => Dim::D2,
                        "Cube" => Dim::Cube,
                        "3D" => Dim::D3,
                        "2DArray" => Dim::Array,
                        _ => return None,
                    };
                    return Some(Ty::S(Sampler { dim, of, shadow }));
                }
                return match self.find(n) {
                    Some(Sym::Type(t)) => Some(t),
                    _ => None,
                };
            }
        })
    }
    fn quals(&mut self) -> R<Quals> {
        let mut q = Quals { loc: -1, ..Default::default() };
        loop {
            let T::Id(s) = &self.t[self.i].0 else { return Ok(q) };
            match s.as_str() {
                "const" => q.konst = true,
                "attribute" => q.attr = true,
                "varying" => q.varying = true,
                "uniform" => q.uniform = true,
                "in" => q.inn = true,
                "out" => q.out = true,
                "inout" => (q.inn, q.out) = (true, true),
                "flat" => q.flat = true,
                "smooth" | "centroid" | "invariant" | "noperspective" => {}
                "highp" | "mediump" | "lowp" => q.precision = true,
                "layout" => {
                    self.i += 1;
                    self.need("(")?;
                    while !self.is(")") {
                        let n = self.ident()?;
                        q.row |= n == "row_major";
                        if n == "column_major" {
                            q.row = false;
                        }
                        if self.is("=") {
                            let v = self.count()?;
                            if n == "location" {
                                q.loc = v as i32;
                            }
                        }
                        self.is(",");
                    }
                    continue;
                }
                _ => return Ok(q),
            }
            self.i += 1;
        }
    }
    fn ty(&mut self) -> R<Ty> {
        if self.word("struct") {
            let name = if self.at("{") { String::new() } else { self.ident()? };
            let s = self.fields(&name)?;
            let t = Ty::St(s);
            if !name.is_empty() {
                self.scopes.last_mut().unwrap().insert(name, Sym::Type(t.clone()));
            }
            return self.dims(t);
        }
        let n = self.ident()?;
        let Some(t) = self.named(&n) else {
            self.i -= 1;
            return self.err(&n, "syntax error, not a type");
        };
        self.dims(t)
    }
    fn fields(&mut self, name: &str) -> R<Rc<Struct>> {
        self.need("{")?;
        let mut fields = vec![];
        while !self.is("}") {
            self.quals()?;
            let t = self.ty()?;
            loop {
                let n = self.ident()?;
                let t = self.dims(t.clone())?;
                fields.push((n, t));
                if !self.is(",") {
                    break;
                }
            }
            self.need(";")?;
        }
        Ok(Rc::new(Struct { name: name.into(), fields }))
    }
    /// Array sizes behind a type or name. `[]` gives size 0.
    fn dims(&mut self, t: Ty) -> R<Ty> {
        let mut d = vec![];
        while self.is("[") {
            if self.is("]") {
                d.push(0);
                continue;
            }
            let n = self.count()?;
            if n == 0 || n > 65536 {
                return self.err("[]", "array size must be a positive integer");
            }
            d.push(n);
            self.need("]")?;
        }
        Ok(d.into_iter().rev().fold(t, |t, n| Ty::A(Rc::new(t), n)))
    }
    fn count(&mut self) -> R<u32> {
        let e = self.ternary()?;
        match (&e.t, &e.e) {
            (Ty::V(B::I | B::U, 1), E::Const(c)) => Ok(c[0]),
            _ => self.err("", "constant integer expression required"),
        }
    }
    // -- declarations --
    fn global(&mut self) -> R<()> {
        if self.is(";") {
            return Ok(());
        }
        if self.word("precision") {
            self.quals()?;
            self.ty()?;
            return self.need(";");
        }
        let q = self.quals()?;
        if self.at(";") {
            // `layout(std140) uniform;` and `invariant gl_Position;`
            return self.need(";");
        }
        if let (T::Id(n), T::P(p)) = (&self.t[self.i].0, &self.t[self.i + 1].0) {
            if *p == "{" && q.uniform {
                let n = n.clone();
                self.i += 1;
                return self.block(n, q);
            }
            if self.named(n).is_none() && matches!(*p, ";" | ",") && matches!(self.find(n), Some(Sym::Var(_))) {
                while !self.is(";") {
                    self.i += 1;
                }
                return Ok(());
            }
        }
        let t = self.ty()?;
        if self.is(";") {
            return Ok(());
        }
        if matches!((&self.t[self.i].0, &self.t[self.i + 1].0), (T::Id(_), T::P("("))) {
            return self.func(t);
        }
        loop {
            let n = self.ident()?;
            let mut t = self.dims(t.clone())?;
            let init = if self.is("=") { Some(self.init(&mut t)?) } else { None };
            self.global_var(n, t, &q, init)?;
            if !self.is(",") {
                break;
            }
        }
        self.need(";")
    }
    fn init(&mut self, t: &mut Ty) -> R<Ex> {
        let e = self.assign()?;
        if let (Ty::A(a, 0), Ty::A(b, n)) = (&*t, &e.t) {
            if a == b {
                *t = Ty::A(a.clone(), *n);
            }
        }
        if e.t != *t {
            return self.err("=", &format!("cannot convert from '{}' to '{}'", e.t.name(), t.name()));
        }
        Ok(e)
    }
    fn global_var(&mut self, n: String, t: Ty, q: &Quals, init: Option<Ex>) -> R<()> {
        if q.uniform {
            // The same uniform may be declared twice.
            if let Some(Sym::Var(i)) = self.scopes[1].get(&n) {
                if self.sh.vars[*i].ty == t {
                    return Ok(());
                }
                return self.err(&n, "redefinition");
            }
            let k = Kind::Uniform(self.sh.uniforms.len());
            let i = self.var(&n, t, k)?;
            self.sh.vars[i].read_only = true;
            self.sh.uniforms.push(i);
            return Ok(());
        }
        if t.samples() {
            return self.err(&n, "samplers must be uniform");
        }
        let vs = self.sh.vertex;
        let k = if q.attr || vs && q.inn {
            if !vs {
                return self.err("attribute", "only allowed in vertex shaders");
            }
            Kind::Attr
        } else if q.varying && vs || vs && q.out {
            Kind::VaryOut
        } else if q.varying || q.inn {
            Kind::VaryIn
        } else if q.out {
            let l = q.loc.max(0) as u32;
            Kind::Out(l)
        } else {
            Kind::Global
        };
        let int = t.base() != B::F && !matches!(t, Ty::St(_));
        if k == Kind::VaryIn && int && !q.flat {
            return self.err(&n, "must be declared as flat");
        }
        let i = self.var(&n, t, k)?;
        let v = &mut self.sh.vars[i];
        v.loc = q.loc;
        v.flat = q.flat || int;
        v.read_only = q.konst || matches!(k, Kind::Attr | Kind::VaryIn);
        if let Some(e) = init {
            if let (E::Const(c), true) = (&e.e, q.konst) {
                v.konst = Some(c.clone());
            } else {
                v.written = true;
                self.sh.init.push((i, e));
            }
        } else if q.konst {
            return self.err(&n, "variables with qualifier 'const' must be initialized");
        }
        Ok(())
    }
    fn block(&mut self, name: String, q: Quals) -> R<()> {
        self.need("{")?;
        let (mut fields, mut members) = (vec![], vec![]);
        while !self.is("}") {
            let fq = self.quals()?;
            let t = self.ty()?;
            loop {
                let n = self.ident()?;
                let t = self.dims(t.clone())?;
                fields.push((n, t));
                members.push((0, fq.row || q.row));
                if !self.is(",") {
                    break;
                }
            }
            self.need(";")?;
        }
        let mut at = 0usize;
        for (f, m) in fields.iter().zip(&mut members) {
            let (a, n) = std140(&f.1, m.1);
            at = at.next_multiple_of(a);
            m.0 = at;
            at += n;
        }
        let ty = Rc::new(Struct { name: name.clone(), fields });
        let b = self.sh.blocks.len();
        let (mut inst, mut count) = (None, 1);
        if let T::Id(_) = &self.t[self.i].0 {
            let n = self.ident()?;
            let t = self.dims(Ty::St(ty.clone()))?;
            if let Ty::A(_, c) = &t {
                count = *c;
            }
            let v = self.var(&n, t, Kind::Block(b, usize::MAX))?;
            self.sh.vars[v].read_only = true;
            inst = Some(n);
        } else {
            for (i, (n, t)) in ty.fields.iter().enumerate() {
                let v = self.var(n, t.clone(), Kind::Block(b, i))?;
                self.sh.vars[v].read_only = true;
            }
        }
        self.sh.blocks.push(Block { name, inst, ty, count, size: at, members });
        self.need(";")
    }
    fn func(&mut self, ret: Ty) -> R<()> {
        let name = self.ident()?;
        self.need("(")?;
        self.scopes.push(HashMap::new());
        let mut args = vec![];
        if matches!((&self.t[self.i].0, &self.t[self.i + 1].0), (T::Id(v), T::P(")")) if v == "void") {
            self.i += 1;
        }
        while !self.is(")") {
            let q = self.quals()?;
            let t = self.ty()?;
            let (n, t) = if let T::Id(_) = &self.t[self.i].0 {
                let n = self.ident()?;
                (n, self.dims(t)?)
            } else {
                (format!("\u{1}{}", args.len()), t)
            };
            let v = self.var(&n, t, Kind::Local)?;
            self.sh.vars[v].read_only = q.konst;
            args.push((v, q.inn || !q.out, q.out));
            if !self.is(",") && !self.at(")") {
                return self.err(&self.here(), "syntax error in parameters");
            }
        }
        let same = |p: &Parser, f: usize| {
            let a = &p.sh.funcs[f].args;
            a.len() == args.len() && a.iter().zip(&args).all(|(a, b)| p.sh.vars[a.0].ty == p.sh.vars[b.0].ty)
        };
        let old = self.names.get(&name).and_then(|v| v.iter().copied().find(|f| same(self, *f)));
        let f = old.unwrap_or(self.sh.funcs.len());
        if self.is(";") {
            self.scopes.pop();
            if old.is_none() {
                self.names.entry(name.clone()).or_default().push(f);
                self.sh.funcs.push(Func { name, ret, args, body: None });
            }
            return Ok(());
        }
        if old.is_some_and(|f| self.sh.funcs[f].body.is_some()) {
            return self.err(&name, "function already has a body");
        }
        self.ret = ret.clone();
        self.need("{")?;
        let body = self.body()?;
        self.scopes.pop();
        let fun = Func { name: name.clone(), ret, args, body: Some(body) };
        if old.is_some() {
            self.sh.funcs[f] = fun;
        } else {
            // Entered only now, so that a function can't call itself.
            let f = self.sh.funcs.len();
            self.names.entry(name).or_default().push(f);
            self.sh.funcs.push(fun);
        }
        Ok(())
    }
    // -- statements --
    fn body(&mut self) -> R<Vec<St>> {
        let mut v = vec![];
        while !self.is("}") {
            if self.t[self.i].0 == T::End {
                return self.err("end of file", "syntax error, missing '}'");
            }
            self.stmt(&mut v)?;
        }
        Ok(v)
    }
    fn scoped(&mut self) -> R<Vec<St>> {
        self.scopes.push(HashMap::new());
        let mut v = vec![];
        self.stmt(&mut v)?;
        self.scopes.pop();
        Ok(v)
    }
    fn declares(&self) -> bool {
        let T::Id(n) = &self.t[self.i].0 else { return false };
        matches!(n.as_str(), "const" | "highp" | "mediump" | "lowp" | "struct" | "precision" | "invariant")
            || self.named(n).is_some() && !matches!(self.t[self.i + 1].0, T::P("(")) && {
                // `float[2](…)` is a constructor.
                let mut j = self.i + 1;
                while self.t[j].0 == T::P("[") {
                    while self.t[j].0 != T::P("]") && self.t[j].0 != T::End {
                        j += 1;
                    }
                    j += 1;
                }
                matches!(self.t.get(j), Some((T::Id(_), _)))
            }
    }
    fn local(&mut self, v: &mut Vec<St>) -> R<()> {
        if self.word("precision") {
            self.quals()?;
            self.ty()?;
            return self.need(";");
        }
        let q = self.quals()?;
        let t = self.ty()?;
        if self.is(";") {
            return Ok(());
        }
        loop {
            let n = self.ident()?;
            let mut t = self.dims(t.clone())?;
            if t.samples() || t == Ty::Void {
                return self.err(&n, "illegal type of a variable");
            }
            let e = if self.is("=") { Some(self.init(&mut t)?) } else { None };
            let i = self.var(&n, t, Kind::Local)?;
            let x = &mut self.sh.vars[i];
            x.read_only = q.konst;
            match e {
                Some(Ex { e: E::Const(c), .. }) if q.konst => x.konst = Some(c),
                e => v.push(St::Let(i, e)),
            }
            if !self.is(",") {
                return self.need(";");
            }
        }
    }
    fn boolean(&mut self) -> R<Ex> {
        let e = self.expr()?;
        if e.t != BOOL {
            return self.err("", "boolean expression expected");
        }
        Ok(e)
    }
    fn stmt(&mut self, v: &mut Vec<St>) -> R<()> {
        if self.is(";") {
            return Ok(());
        }
        if self.is("{") {
            self.scopes.push(HashMap::new());
            let b = self.body()?;
            self.scopes.pop();
            v.push(St::Block(b));
            return Ok(());
        }
        if self.declares() {
            return self.local(v);
        }
        let T::Id(n) = &self.t[self.i].0 else {
            let e = self.expr()?;
            v.push(St::Ex(e));
            return self.need(";");
        };
        let n = n.clone();
        self.i += 1;
        match n.as_str() {
            "if" => {
                self.need("(")?;
                let c = self.boolean()?;
                self.need(")")?;
                let a = self.scoped()?;
                let b = if self.word("else") { self.scoped()? } else { vec![] };
                match &c.e {
                    E::Const(c) => v.push(St::Block(if c[0] != 0 { a } else { b })),
                    _ => v.push(St::If(c, a, b)),
                }
                return Ok(());
            }
            "for" => {
                self.need("(")?;
                self.scopes.push(HashMap::new());
                let mut o = vec![];
                if !self.is(";") {
                    if self.declares() {
                        self.local(&mut o)?;
                    } else {
                        let e = self.expr()?;
                        o.push(St::Ex(e));
                        self.need(";")?;
                    }
                }
                let c = if self.at(";") { None } else { Some(self.boolean()?) };
                self.need(";")?;
                let s = if self.at(")") { None } else { Some(self.expr()?) };
                self.need(")")?;
                self.loops += 1;
                let b = self.scoped()?;
                self.loops -= 1;
                self.scopes.pop();
                o.push(St::Loop(c, s, b, false));
                v.push(St::Block(o));
                return Ok(());
            }
            "while" => {
                self.need("(")?;
                let c = self.boolean()?;
                self.need(")")?;
                self.loops += 1;
                let b = self.scoped()?;
                self.loops -= 1;
                v.push(St::Loop(Some(c), None, b, false));
                return Ok(());
            }
            "do" => {
                self.loops += 1;
                let b = self.scoped()?;
                self.loops -= 1;
                if !self.word("while") {
                    return self.err(&self.here(), "syntax error, expected 'while'");
                }
                self.need("(")?;
                let c = self.boolean()?;
                self.need(")")?;
                v.push(St::Loop(Some(c), None, b, true));
            }
            "switch" => {
                self.need("(")?;
                let c = self.expr()?;
                if !matches!(c.t, Ty::V(B::I | B::U, 1)) {
                    return self.err("switch", "init-expression must be an integer");
                }
                self.need(")")?;
                self.need("{")?;
                self.scopes.push(HashMap::new());
                self.switches += 1;
                let mut cases: Vec<(Vec<Option<Ex>>, Vec<St>)> = vec![];
                while !self.is("}") {
                    let l = if self.word("case") {
                        let e = self.expr()?;
                        if e.t != c.t {
                            return self.err("case", "label type does not match the switch");
                        }
                        Some(Some(e))
                    } else if self.word("default") {
                        Some(None)
                    } else {
                        None
                    };
                    if let Some(l) = l {
                        self.need(":")?;
                        match cases.last_mut().filter(|c| c.1.is_empty()) {
                            Some(c) => c.0.push(l),
                            None => cases.push((vec![l], vec![])),
                        }
                        continue;
                    }
                    let Some(k) = cases.last_mut() else {
                        return self.err("switch", "statement before the first label");
                    };
                    let mut b = std::mem::take(&mut k.1);
                    self.stmt(&mut b)?;
                    // An empty statement still separates the labels.
                    if b.is_empty() {
                        b.push(St::Block(vec![]));
                    }
                    cases.last_mut().unwrap().1 = b;
                }
                self.switches -= 1;
                self.scopes.pop();
                v.push(St::Switch(c, cases));
                return Ok(());
            }
            "break" => {
                if self.loops + self.switches == 0 {
                    return self.err("break", "only allowed in loops and switches");
                }
                v.push(St::Break);
            }
            "continue" => {
                if self.loops == 0 {
                    return self.err("continue", "only allowed in loops");
                }
                v.push(St::Continue);
            }
            "discard" => {
                if self.sh.vertex {
                    return self.err("discard", "only allowed in fragment shaders");
                }
                self.sh.discards = true;
                v.push(St::Discard);
            }
            "return" => {
                let e = if self.at(";") { None } else { Some(self.expr()?) };
                let t = e.as_ref().map_or(Ty::Void, |e| e.t.clone());
                if t != self.ret {
                    return self.err("return", "function return is not matching type");
                }
                v.push(St::Return(e));
            }
            _ => {
                self.i -= 1;
                let e = self.expr()?;
                v.push(St::Ex(e));
            }
        }
        self.need(";")
    }
    // -- expressions --
    fn expr(&mut self) -> R<Ex> {
        let mut a = self.assign()?;
        while self.is(",") {
            let b = self.assign()?;
            a = Ex { t: b.t.clone(), e: E::Comma(bx(a), bx(b)) };
        }
        Ok(a)
    }
    /// Marks what an expression stores to.
    fn target(&mut self, e: &Ex) -> R<()> {
        match &e.e {
            E::Var(i) => {
                let v = &mut self.sh.vars[*i];
                if v.read_only || v.konst.is_some() {
                    let n = v.name.clone();
                    return self.err(&n, "l-value required, can't modify a read-only variable");
                }
                v.written = true;
                Ok(())
            }
            E::Swz(b, c) => {
                if (1..c.len()).any(|i| c[..i].contains(&c[i])) {
                    return self.err("", "l-value of swizzle cannot have duplicate components");
                }
                self.target(b)
            }
            E::Idx(b, _) | E::Field(b, _) => self.target(b),
            _ => self.err("assign", "l-value required"),
        }
    }
    fn assign(&mut self) -> R<Ex> {
        let a = self.ternary()?;
        let op = match self.t[self.i].0 {
            T::P("=") => None,
            T::P(p @ ("+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=")) => {
                Some(binary(&p[..p.len() - 1]).unwrap().0)
            }
            _ => return Ok(a),
        };
        self.i += 1;
        self.target(&a)?;
        let b = self.assign()?;
        let t = a.t.clone();
        match op {
            None => {
                if b.t != t {
                    return self.err("=", &format!("cannot convert from '{}' to '{}'", b.t.name(), t.name()));
                }
                Ok(Ex { t, e: E::Set(bx(a), bx(b)) })
            }
            Some(op) => {
                if self.bin_type(op, &a.t, &b.t).as_ref() != Some(&t) {
                    return self.err("assign", &format!("wrong operand types: '{}' and '{}'", t.name(), b.t.name()));
                }
                Ok(Ex { t, e: E::SetOp(op, bx(a), bx(b)) })
            }
        }
    }
    fn ternary(&mut self) -> R<Ex> {
        let c = self.binary(0)?;
        if !self.is("?") {
            return Ok(c);
        }
        let a = self.assign()?;
        self.need(":")?;
        let b = self.assign()?;
        if c.t != BOOL || a.t != b.t {
            return self.err("?:", "wrong operand types");
        }
        if let E::Const(c) = &c.e {
            return Ok(if c[0] != 0 { a } else { b });
        }
        Ok(Ex { t: a.t.clone(), e: E::Cond(bx(c), bx(a), bx(b)) })
    }
    fn binary(&mut self, min: u8) -> R<Ex> {
        let mut a = self.unary()?;
        while let T::P(p) = self.t[self.i].0 {
            let Some((op, l)) = binary(p).filter(|x| x.1 > min) else { break };
            self.i += 1;
            let b = self.binary(l)?;
            let Some(t) = self.bin_type(op, &a.t, &b.t) else {
                return self.err(p, &format!("wrong operand types: '{}' and '{}'", a.t.name(), b.t.name()));
            };
            a = fold(Ex { t, e: E::Bin(op, bx(a), bx(b)) });
        }
        Ok(a)
    }
    fn bin_type(&self, op: Op, a: &Ty, b: &Ty) -> Option<Ty> {
        use Ty::*;
        match op {
            Op::Eq | Op::Ne => (a == b && *a != Void && !a.samples()).then_some(BOOL),
            Op::Lt | Op::Gt | Op::Le | Op::Ge => (a == b && matches!(a, V(B::F | B::I | B::U, 1))).then_some(BOOL),
            Op::LAnd | Op::LOr | Op::LXor => (*a == BOOL && *b == BOOL).then_some(BOOL),
            Op::Shl | Op::Shr => match (a, b) {
                (V(B::I | B::U, n), V(B::I | B::U, m)) if m == n || *m == 1 => Some(a.clone()),
                _ => None,
            },
            _ => {
                let int = matches!(op, Op::Rem | Op::And | Op::Or | Op::Xor);
                match (a, b) {
                    (V(x, n), V(y, m)) if x == y && *x != B::B && !(int && *x == B::F) => {
                        (n == m || *m == 1 || *n == 1).then(|| V(*x, *n.max(m)))
                    }
                    _ if int => None,
                    (M(..), V(B::F, 1)) => Some(a.clone()),
                    (V(B::F, 1), M(..)) => Some(b.clone()),
                    (M(c, r), V(B::F, n)) if op == Op::Mul && n == c => Some(V(B::F, *r)),
                    (V(B::F, n), M(c, r)) if op == Op::Mul && n == r => Some(V(B::F, *c)),
                    (M(c, r), M(k, l)) if op == Op::Mul => (c == l).then_some(M(*k, *r)),
                    (M(..), M(..)) => (a == b).then(|| a.clone()),
                    _ => None,
                }
            }
        }
    }
    fn unary(&mut self) -> R<Ex> {
        let T::P(p) = self.t[self.i].0 else { return self.postfix() };
        match p {
            "+" | "-" | "!" | "~" | "++" | "--" => {}
            _ => return self.postfix(),
        }
        self.i += 1;
        let a = self.unary()?;
        let t = a.t.clone();
        let num = matches!(t, Ty::V(B::F | B::I | B::U, _) | Ty::M(..));
        let ok = match p {
            "!" => t == BOOL,
            "~" => matches!(t, Ty::V(B::I | B::U, _)),
            _ => num,
        };
        if !ok {
            return self.err(p, &format!("wrong operand type '{}'", t.name()));
        }
        Ok(match p {
            "+" => a,
            "-" => fold(Ex { t, e: E::Neg(bx(a)) }),
            "!" => fold(Ex { t, e: E::Not(bx(a)) }),
            "~" => fold(Ex { t, e: E::Inv(bx(a)) }),
            _ => {
                self.target(&a)?;
                Ex { t, e: E::Inc(bx(a), if p == "++" { 1 } else { -1 }, false) }
            }
        })
    }
    fn postfix(&mut self) -> R<Ex> {
        let mut a = self.primary()?;
        loop {
            if self.is("[") {
                let i = self.expr()?;
                self.need("]")?;
                a = self.index(a, i)?;
            } else if self.is(".") {
                let n = self.ident()?;
                if n == "length" && self.is("(") {
                    self.need(")")?;
                    let Ty::A(_, n) = a.t else { return self.err("length", "only arrays have a length") };
                    a = konst(I, vec![n]);
                    continue;
                }
                a = self.field(a, &n)?;
            } else if self.at("++") || self.at("--") {
                let d = if self.at("++") { 1 } else { -1 };
                self.i += 1;
                self.target(&a)?;
                a = Ex { t: a.t.clone(), e: E::Inc(bx(a), d, true) };
            } else {
                return Ok(a);
            }
        }
    }
    fn index(&mut self, a: Ex, i: Ex) -> R<Ex> {
        if !matches!(i.t, Ty::V(B::I | B::U, 1)) {
            return self.err("[]", "integer expression required");
        }
        let (t, n) = match &a.t {
            Ty::A(t, n) => ((**t).clone(), *n),
            Ty::M(c, r) => (Ty::V(B::F, *r), *c as u32),
            Ty::V(b, n) if *n > 1 => (Ty::V(*b, 1), *n as u32),
            _ => return self.err("[]", "left of '[' is not of type array, matrix, or vector"),
        };
        if let E::Const(c) = &i.e {
            if c[0] >= n {
                return self.err("[]", "array index out of range");
            }
        } else {
            // The variable at the root has to be addressable.
            let mut r = &a;
            let mut arr = false;
            loop {
                arr |= matches!(r.t, Ty::A(..));
                match &r.e {
                    E::Idx(b, _) | E::Field(b, _) | E::Swz(b, _) => r = b,
                    E::Var(v) if arr => {
                        self.sh.vars[*v].mem = true;
                        break;
                    }
                    _ => break,
                }
            }
        }
        Ok(fold(Ex { t, e: E::Idx(bx(a), bx(i)) }))
    }
    fn field(&mut self, a: Ex, n: &str) -> R<Ex> {
        match &a.t {
            Ty::St(s) => {
                let Some(i) = s.fields.iter().position(|f| f.0 == n) else {
                    return self.err(n, "no such field in structure");
                };
                let t = s.fields[i].1.clone();
                Ok(fold(Ex { t, e: E::Field(bx(a), i) }))
            }
            Ty::V(b, len) => {
                let (b, len) = (*b, *len);
                let mut c = vec![];
                for set in ["xyzw", "rgba", "stpq"] {
                    if n.chars().all(|x| set.contains(x)) {
                        c = n.chars().map(|x| set.find(x).unwrap() as u8).collect();
                    }
                }
                if c.is_empty() || c.len() > 4 || c.iter().any(|i| *i >= len) {
                    return self.err(n, "illegal vector field selection");
                }
                Ok(fold(Ex { t: Ty::V(b, c.len() as u8), e: E::Swz(bx(a), c) }))
            }
            _ => self.err(n, "dot operator does not operate on this type"),
        }
    }
    fn args(&mut self) -> R<Vec<Ex>> {
        let mut v = vec![];
        if matches!((&self.t[self.i].0, &self.t[self.i + 1].0), (T::Id(v), T::P(")")) if v == "void") {
            self.i += 1;
        }
        while !self.is(")") {
            v.push(self.assign()?);
            if !self.is(",") && !self.at(")") {
                return self.err(&self.here(), "syntax error in arguments");
            }
        }
        Ok(v)
    }
    fn primary(&mut self) -> R<Ex> {
        match self.t[self.i].0.clone() {
            T::Num(t, v) => {
                self.i += 1;
                Ok(konst(t, vec![v]))
            }
            T::P("(") => {
                self.i += 1;
                let e = self.expr()?;
                self.need(")")?;
                Ok(e)
            }
            T::Id(n) => {
                if n == "true" || n == "false" {
                    self.i += 1;
                    return Ok(konst(BOOL, vec![if n == "true" { !0 } else { 0 }]));
                }
                let var = match self.find(&n) {
                    Some(Sym::Var(v)) => Some(v),
                    _ => None,
                };
                if let Some(v) = var {
                    self.i += 1;
                    let x = &mut self.sh.vars[v];
                    x.used = true;
                    return Ok(match &x.konst {
                        Some(c) if !matches!(x.ty, Ty::A(..)) => Ex { t: x.ty.clone(), e: E::Const(c.clone()) },
                        _ => Ex { t: x.ty.clone(), e: E::Var(v) },
                    });
                }
                if self.named(&n).is_some() || n == "struct" {
                    let mut t = self.ty()?;
                    self.need("(")?;
                    let a = self.args()?;
                    return self.construct(&mut t, a);
                }
                self.i += 1;
                if !self.is("(") {
                    self.i -= 1;
                    return self.err(&n, "undeclared identifier");
                }
                let a = self.args()?;
                self.call(&n, a)
            }
            _ => self.err(&self.here(), "syntax error"),
        }
    }
    fn construct(&mut self, t: &mut Ty, a: Vec<Ex>) -> R<Ex> {
        let bad = |p: &Self, t: &Ty| p.err(&t.name(), "wrong arguments of a constructor");
        match &*t {
            Ty::A(e, n) => {
                if a.iter().any(|a| a.t != **e) || a.is_empty() || *n != 0 && *n as usize != a.len() {
                    return bad(self, t);
                }
                *t = Ty::A(e.clone(), a.len() as u32);
            }
            Ty::St(s) => {
                if a.len() != s.fields.len() || a.iter().zip(&s.fields).any(|(a, f)| a.t != f.1) {
                    return bad(self, t);
                }
            }
            Ty::V(..) | Ty::M(..) => {
                if a.is_empty() || a.iter().any(|a| !matches!(a.t, Ty::V(..) | Ty::M(..))) {
                    return bad(self, t);
                }
                let one = a.len() == 1 && (a[0].t.size() == 1 || matches!((&*t, &a[0].t), (Ty::M(..), Ty::M(..))));
                let have: usize = a.iter().map(|a| a.t.size()).sum();
                let last = a.last().unwrap().t.size();
                if !one && (have < t.size() || have - last >= t.size()) {
                    return bad(self, t);
                }
            }
            _ => return bad(self, t),
        }
        Ok(fold(Ex { t: t.clone(), e: E::Cons(a) }))
    }
    fn call(&mut self, n: &str, a: Vec<Ex>) -> R<Ex> {
        if let Some(f) = self.pick(n, &a) {
            return self.invoke(f, a);
        }
        if let Some(b) = CORE.iter().find(|c| **c == n) {
            if let Some(t) = core_type(b, &a) {
                return Ok(fold(Ex { t, e: E::Built(b, a) }));
            }
        }
        if n.starts_with("texture") || n.starts_with("texelFetch") {
            if let Some(e) = self.texture(n, &a) {
                return Ok(e);
            }
        }
        if let Some(l) = LIB.iter().find(|l| l.0 == n).filter(|_| !self.names.contains_key(&format!("\u{1}{n}"))) {
            self.library(l.1)?;
            self.names.insert(format!("\u{1}{n}"), vec![]);
            if let Some(f) = self.pick(n, &a) {
                return self.invoke(f, a);
            }
        }
        let t: Vec<_> = a.iter().map(|a| a.t.name()).collect();
        self.err(n, &format!("no matching overloaded function found ({})", t.join(", ")))
    }
    fn pick(&self, n: &str, a: &[Ex]) -> Option<usize> {
        self.names.get(n)?.iter().copied().find(|f| {
            let p = &self.sh.funcs[*f].args;
            p.len() == a.len() && p.iter().zip(a).all(|(p, a)| self.sh.vars[p.0].ty == a.t)
        })
    }
    fn invoke(&mut self, f: usize, a: Vec<Ex>) -> R<Ex> {
        let outs: Vec<bool> = self.sh.funcs[f].args.iter().map(|a| a.2).collect();
        for (a, o) in a.iter().zip(outs) {
            if o {
                self.target(a)?;
            }
        }
        Ok(Ex { t: self.sh.funcs[f].ret.clone(), e: E::Call(f, a) })
    }
    /// Parses library functions where the program uses the first of them.
    fn library(&mut self, src: &str) -> R<()> {
        let mut toks = vec![];
        let line = self.t[self.i].1;
        let mut add = |s: &str| lex(s, line, &mut toks);
        for t in ["float", "vec2", "vec3", "vec4"] {
            for (k, s) in src.split("_V").enumerate() {
                if k == 1 && t == "float" {
                    continue;
                }
                let generic = s.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "T");
                if !generic && t != "float" {
                    continue;
                }
                let mut o = String::new();
                let b = s.as_bytes();
                let word = |i: usize| b.get(i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
                for (i, c) in s.char_indices() {
                    if c == 'T' && !word(i + 1) && (i == 0 || !word(i - 1)) {
                        o.push_str(t);
                    } else {
                        o.push(c);
                    }
                }
                add(&o)?;
            }
        }
        toks.push((T::End, line));
        let t = std::mem::replace(&mut self.t, toks);
        let i = std::mem::take(&mut self.i);
        let scopes = std::mem::replace(&mut self.scopes, vec![HashMap::new(), HashMap::new()]);
        let ret = self.ret.clone();
        self.lib = true;
        while self.t[self.i].0 != T::End {
            self.global()?;
        }
        (self.t, self.i, self.scopes, self.ret, self.lib) = (t, i, scopes, ret, false);
        Ok(())
    }
    /// Texture functions become `texture` with fixed arguments: sampler,
    /// coordinates, reference, level or bias, two derivatives, and offset.
    fn texture(&mut self, n: &str, a: &[Ex]) -> Option<Ex> {
        let Ty::S(s) = a.first()?.t.clone() else { return None };
        if n == "textureSize" {
            let t = Ty::V(B::I, if matches!(s.dim, Dim::D3 | Dim::Array) { 3 } else { 2 });
            return (a.len() == 2 && a[1].t == I).then(|| Ex { t, e: E::Built("textureSize", a.to_vec()) });
        }
        let n = n.trim_end_matches("EXT");
        // Old names carry the kind of the sampler.
        let mut k = n.to_string();
        for d in ["texture2D", "textureCube"] {
            if n.starts_with(d) {
                if self.sh.es3 || (d == "textureCube") != (s.dim == Dim::Cube) {
                    return None;
                }
                k = n.replacen(d, "texture", 1);
            }
        }
        let has = |w: &str| k.contains(w);
        let (proj, lod, grad, off, fetch) =
            (has("Proj"), has("Lod"), has("Grad"), has("Offset"), k.starts_with("texelFetch"));
        let dims = [2, 3, 3, 3][s.dim as usize];
        let i = |k: usize| bx(konst(I, vec![k as u32]));
        let mut at = 1;
        let mut next = || {
            at += 1;
            a.get(at - 1).cloned()
        };
        let mut p = next()?;
        let Ty::V(b, n) = p.t else { return None };
        if b != if fetch { B::I } else { B::F } {
            return None;
        }
        let zero = konst(F, vec![0]);
        let comp = |p: &Ex, c: Vec<u8>| fold(Ex { t: Ty::V(b, c.len() as u8), e: E::Swz(bx(p.clone()), c) });
        let mut cmp = zero.clone();
        let mut need = dims as u8;
        if s.shadow {
            // The reference is behind the coordinates.
            cmp = comp(&p, vec![if s.dim == Dim::D2 { 2 } else { 3 }]);
            need = need.max(if s.dim == Dim::D2 { 3 } else { 4 });
        }
        if proj {
            let q = comp(&p, vec![n - 1]);
            if n < need + 1 {
                return None;
            }
            if s.shadow {
                cmp = Ex { t: F, e: E::Bin(Op::Div, bx(cmp), bx(q.clone())) };
            }
            let c = comp(&p, (0..dims as u8).collect());
            p = Ex { t: c.t.clone(), e: E::Bin(Op::Div, bx(c), bx(q)) };
        } else {
            if n != need {
                return None;
            }
            if n > dims as u8 {
                p = comp(&p, (0..dims as u8).collect());
            }
        }
        let mut mode = 0;
        let mut l = zero.clone();
        let (mut dx, mut dy, mut o) = (zero.clone(), zero.clone(), zero);
        if lod || fetch {
            mode = if fetch { 4 } else { 2 };
            l = next()?;
            if l.t != if fetch { I } else { F } {
                return None;
            }
        }
        if grad {
            mode = 3;
            (dx, dy) = (next()?, next()?);
        }
        if off {
            o = next()?;
        }
        if let Some(x) = next() {
            if mode != 0 || x.t != F || self.sh.vertex {
                return None;
            }
            (mode, l) = (1, x);
        }
        if next().is_some() {
            return None;
        }
        if mode == 0 && self.sh.vertex {
            (mode, l) = (2, konst(F, vec![0]));
        }
        let t = if s.shadow { F } else { Ty::V(s.of, 4) };
        let mode = i(mode | (off as usize) << 3);
        Some(Ex { t, e: E::Built("texture", vec![a[0].clone(), *mode, p, cmp, l, dx, dy, o]) })
    }
}
fn core_type(n: &str, a: &[Ex]) -> Option<Ty> {
    let t = |i: usize| a.get(i).map(|a| &a.t);
    let v = |i: usize| match t(i) {
        Some(Ty::V(b, n)) => Some((*b, *n)),
        _ => None,
    };
    let (b, c) = match t(0)? {
        Ty::V(b, c) => (*b, *c),
        Ty::M(..) => (B::F, 0),
        _ => return None,
    };
    let own = || t(0).cloned();
    // Later arguments have the type of the first or are scalars.
    let like = |i: usize| v(i).is_some_and(|x| x.0 == b && (x.1 == c || x.1 == 1));
    let same = |i: usize| t(i) == t(0);
    let count = match n {
        "atan" => a.len().clamp(1, 2),
        "pow" | "mod" | "min" | "max" | "step" | "dot" | "cross" | "lessThan" | "lessThanEqual" | "greaterThan"
        | "greaterThanEqual" | "equal" | "notEqual" | "matrixCompMult" | "outerProduct" => 2,
        "clamp" | "mix" => 3,
        _ => 1,
    };
    if a.len() != count {
        return None;
    }
    let float = b == B::F && c > 0;
    match n {
        "abs" | "sign" => (c > 0 && matches!(b, B::F | B::I)).then(own)?,
        "min" | "max" => (c > 0 && b != B::B && like(1)).then(own)?,
        "clamp" => (c > 0 && b != B::B && like(1) && v(1) == v(2)).then(own)?,
        "mod" => (float && like(1)).then(own)?,
        "mix" => {
            let sel = v(2) == Some((B::B, c));
            (c > 0 && same(1) && (float && like(2) || sel)).then(own)?
        }
        "step" => (float && v(1).is_some_and(|x| x.0 == B::F && (x.1 == c || c == 1))).then(|| t(1).cloned())?,
        "pow" | "atan" => (float && (count == 1 || same(1))).then(own)?,
        "length" => float.then_some(F),
        "dot" => (float && same(1)).then_some(F),
        "cross" => (float && c == 3 && same(1)).then(own)?,
        "lessThan" | "lessThanEqual" | "greaterThan" | "greaterThanEqual" => {
            (c > 1 && b != B::B && same(1)).then_some(Ty::V(B::B, c))
        }
        "equal" | "notEqual" => (c > 1 && same(1)).then_some(Ty::V(B::B, c)),
        "any" | "all" => (b == B::B && c > 1).then_some(BOOL),
        "not" => (b == B::B && c > 1).then(own)?,
        "isnan" | "isinf" => float.then_some(Ty::V(B::B, c)),
        "floatBitsToInt" => float.then_some(Ty::V(B::I, c)),
        "floatBitsToUint" => float.then_some(Ty::V(B::U, c)),
        "intBitsToFloat" => (b == B::I).then_some(Ty::V(B::F, c)),
        "uintBitsToFloat" => (b == B::U).then_some(Ty::V(B::F, c)),
        "matrixCompMult" => (c == 0 && same(1)).then(own)?,
        "outerProduct" => match (v(0)?, v(1)?) {
            ((B::F, r), (B::F, c)) if r > 1 && c > 1 => Some(Ty::M(c, r)),
            _ => None,
        },
        "transpose" => match t(0)? {
            Ty::M(c, r) => Some(Ty::M(*r, *c)),
            _ => None,
        },
        _ => float.then(own)?,
    }
}
/// Alignment and size of a type in a uniform block.
pub fn std140(t: &Ty, row: bool) -> (usize, usize) {
    match t {
        Ty::V(_, n) => ([4, 8, 16, 16][*n as usize - 1], *n as usize * 4),
        Ty::M(c, r) => (16, 16 * if row { *r } else { *c } as usize),
        Ty::A(e, n) => {
            let (a, s) = std140(e, row);
            (a.max(16), s.next_multiple_of(a.max(16)) * *n as usize)
        }
        Ty::St(s) => {
            let (mut at, mut al) = (0usize, 16);
            for f in &s.fields {
                let (a, n) = std140(&f.1, row);
                at = at.next_multiple_of(a) + n;
                al = al.max(a);
            }
            (al, at.next_multiple_of(al))
        }
        _ => (4, 4),
    }
}
pub fn convert(v: u32, from: B, to: B) -> u32 {
    match (from, to) {
        (B::F, B::I) => f32::from_bits(v) as i32 as u32,
        (B::F, B::U) => f32::from_bits(v) as i64 as u32,
        (B::F, B::B) => ((f32::from_bits(v) != 0.0) as u32).wrapping_neg(),
        (B::I, B::F) => (v as i32 as f32).to_bits(),
        (B::U, B::F) => (v as f32).to_bits(),
        (B::B, B::F) => ((v & 1) as f32).to_bits(),
        (B::B, B::I | B::U) => v & 1,
        (B::I | B::U, B::B) => ((v != 0) as u32).wrapping_neg(),
        _ => v,
    }
}
/// How a constructor makes its scalars: from a scalar of an argument, or a constant.
pub enum Part {
    Of(usize, usize),
    Float(f32),
}
pub fn parts(t: &Ty, a: &[Ex]) -> Vec<Part> {
    let n = t.size();
    match (t, &a[0].t) {
        (Ty::A(..) | Ty::St(_), _) => {}
        (Ty::M(c, r), Ty::V(_, 1)) if a.len() == 1 => {
            return (0..*c)
                .flat_map(|x| (0..*r).map(move |y| if x == y { Part::Of(0, 0) } else { Part::Float(0.0) }))
                .collect()
        }
        (Ty::M(c, r), Ty::M(k, l)) if a.len() == 1 => {
            return (0..*c)
                .flat_map(|x| {
                    (0..*r).map(move |y| {
                        if x < *k && y < *l {
                            Part::Of(0, (x * l + y) as usize)
                        } else {
                            Part::Float((x == y) as u8 as f32)
                        }
                    })
                })
                .collect()
        }
        (_, Ty::V(_, 1)) if a.len() == 1 => return (0..n).map(|_| Part::Of(0, 0)).collect(),
        _ => {}
    }
    a.iter().enumerate().flat_map(|(i, a)| (0..a.t.size()).map(move |k| Part::Of(i, k))).take(n).collect()
}
/// Works out what is already known.
fn fold(x: Ex) -> Ex {
    let c = |e: &Ex| match &e.e {
        E::Const(c) => Some(c.clone()),
        _ => None,
    };
    let f = f32::from_bits;
    let v: Option<Vec<u32>> = (|| {
        Some(match &x.e {
            E::Neg(a) => {
                let fl = a.t.base() == B::F;
                c(a)?.iter().map(|v| if fl { (-f(*v)).to_bits() } else { v.wrapping_neg() }).collect()
            }
            E::Not(a) | E::Inv(a) => c(a)?.iter().map(|v| !v).collect(),
            E::Swz(a, s) => {
                let a = c(a)?;
                s.iter().map(|i| a[*i as usize]).collect()
            }
            E::Field(a, i) => {
                let Ty::St(s) = &a.t else { return None };
                let at: usize = s.fields[..*i].iter().map(|f| f.1.size()).sum();
                c(a)?[at..at + x.t.size()].to_vec()
            }
            E::Idx(a, i) => {
                let n = x.t.size();
                let at = c(i)?[0] as usize * n;
                c(a)?.get(at..at + n)?.to_vec()
            }
            E::Cons(a) => {
                let v: Vec<_> = a.iter().map(c).collect::<Option<_>>()?;
                let whole = matches!(x.t, Ty::A(..) | Ty::St(_));
                parts(&x.t, a)
                    .iter()
                    .map(|p| match p {
                        Part::Of(i, k) if whole => v[*i][*k],
                        Part::Of(i, k) => convert(v[*i][*k], a[*i].t.base(), x.t.base()),
                        Part::Float(f) => f.to_bits(),
                    })
                    .collect()
            }
            E::Bin(op, a, b) => {
                let (ta, tb) = (&a.t, &b.t);
                let (va, vb) = (c(a)?, c(b)?);
                if matches!(op, Op::Eq | Op::Ne) {
                    if ta.base() == B::F {
                        return None;
                    }
                    return Some(vec![(((va == vb) == (*op == Op::Eq)) as u32).wrapping_neg()]);
                }
                if *op == Op::Mul
                    && (matches!(ta, Ty::M(..)) || matches!(tb, Ty::M(..)))
                    && ta.size() > 1
                    && tb.size() > 1
                {
                    return None;
                }
                let n = va.len().max(vb.len());
                let mut o = vec![];
                for i in 0..n {
                    let (p, q) = (va[i.min(va.len() - 1)], vb[i.min(vb.len() - 1)]);
                    let bit = |b: bool| (b as u32).wrapping_neg();
                    o.push(match (ta.base(), op) {
                        (B::F, _) => {
                            let (p, q) = (f(p), f(q));
                            match op {
                                Op::Add => (p + q).to_bits(),
                                Op::Sub => (p - q).to_bits(),
                                Op::Mul => (p * q).to_bits(),
                                Op::Div => (p / q).to_bits(),
                                Op::Lt => bit(p < q),
                                Op::Gt => bit(p > q),
                                Op::Le => bit(p <= q),
                                Op::Ge => bit(p >= q),
                                _ => return None,
                            }
                        }
                        (_, Op::Add) => p.wrapping_add(q),
                        (_, Op::Sub) => p.wrapping_sub(q),
                        (_, Op::Mul) => p.wrapping_mul(q),
                        (B::I, Op::Div) => (p as i32).checked_div(q as i32)? as u32,
                        (B::I, Op::Rem) => (p as i32).checked_rem(q as i32)? as u32,
                        (_, Op::Div) => p.checked_div(q)?,
                        (_, Op::Rem) => p.checked_rem(q)?,
                        (_, Op::Shl) => p.wrapping_shl(q),
                        (B::I, Op::Shr) => (p as i32).wrapping_shr(q) as u32,
                        (_, Op::Shr) => p.wrapping_shr(q),
                        (_, Op::And | Op::LAnd) => p & q,
                        (_, Op::Or | Op::LOr) => p | q,
                        (_, Op::Xor | Op::LXor) => p ^ q,
                        (B::I, Op::Lt) => bit((p as i32) < q as i32),
                        (B::I, Op::Gt) => bit(p as i32 > q as i32),
                        (B::I, Op::Le) => bit(p as i32 <= q as i32),
                        (B::I, Op::Ge) => bit(p as i32 >= q as i32),
                        (_, Op::Lt) => bit(p < q),
                        (_, Op::Gt) => bit(p > q),
                        (_, Op::Le) => bit(p <= q),
                        (_, Op::Ge) => bit(p >= q),
                        _ => return None,
                    });
                }
                o
            }
            E::Built(n, a) if a.len() == 1 && x.t.base() == B::F => {
                let g: fn(f32) -> f32 = match *n {
                    "sqrt" => f32::sqrt,
                    "sin" => f32::sin,
                    "cos" => f32::cos,
                    "exp" => f32::exp,
                    "log" => f32::ln,
                    "exp2" => f32::exp2,
                    "log2" => f32::log2,
                    "floor" => f32::floor,
                    "abs" => f32::abs,
                    "inversesqrt" => |x| 1.0 / x.sqrt(),
                    _ => return None,
                };
                c(&a[0])?.iter().map(|v| g(f(*v)).to_bits()).collect()
            }
            _ => return None,
        })
    })();
    match v {
        Some(v) => konst(x.t, v),
        None => x,
    }
}
