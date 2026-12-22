//! NaN-boxed JavaScript values. Doubles are stored as is; everything else
//! lives in the negative quiet-NaN space with a 16-bit tag.
use crate::gc::{Cell, Gc};
use crate::object::Object;
use crate::string::{JsStr, Symbol};
use num_bigint::BigInt;

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Value(pub u64);

const INT: u64 = 0xFFF9;
const MISC: u64 = 0xFFFA;
const OBJ: u64 = 0xFFFB;
const STR: u64 = 0xFFFC;
const SYM: u64 = 0xFFFD;
const BIG: u64 = 0xFFFE;
const CELL: u64 = 0xFFFF;
const PTR: u64 = 0x0000_FFFF_FFFF_FFFF;

pub type Obj = Gc<Object>;
pub type Str = Gc<JsStr>;
pub type Sym = Gc<Symbol>;

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Value({:#x})", self.0)
    }
}
impl Value {
    pub const UNDEF: Value = Value(MISC << 48);
    pub const NULL: Value = Value(MISC << 48 | 1);
    pub const FALSE: Value = Value(MISC << 48 | 2);
    pub const TRUE: Value = Value(MISC << 48 | 3);
    /// Array hole / uninitialised binding marker. Never visible to scripts.
    pub const EMPTY: Value = Value(MISC << 48 | 4);

    #[inline(always)]
    pub const fn int(i: i32) -> Value {
        Value(INT << 48 | i as u32 as u64)
    }
    #[inline(always)]
    pub fn double(f: f64) -> Value {
        if f != f {
            Value(0x7FF8_0000_0000_0000)
        } else {
            Value(f.to_bits())
        }
    }
    /// Number, using the integer representation when it is exact.
    #[inline(always)]
    pub fn num(f: f64) -> Value {
        let i = f as i32;
        if i as f64 == f && (i != 0 || f.to_bits() == 0) {
            Value::int(i)
        } else {
            Value::double(f)
        }
    }
    #[inline(always)]
    pub fn bool(b: bool) -> Value {
        Value(MISC << 48 | 2 | b as u64)
    }
    #[inline(always)]
    pub fn obj(o: Obj) -> Value {
        Value(OBJ << 48 | o.addr() as u64)
    }
    #[inline(always)]
    pub fn str(o: Str) -> Value {
        Value(STR << 48 | o.addr() as u64)
    }
    pub fn sym(o: Sym) -> Value {
        Value(SYM << 48 | o.addr() as u64)
    }
    pub fn big(o: Gc<BigInt>) -> Value {
        Value(BIG << 48 | o.addr() as u64)
    }
    pub fn cell<T: Cell>(o: Gc<T>) -> Value {
        Value(CELL << 48 | o.addr() as u64)
    }

    #[inline(always)]
    pub fn tag(self) -> u64 {
        self.0 >> 48
    }
    #[inline(always)]
    pub fn is_int(self) -> bool {
        self.tag() == INT
    }
    #[inline(always)]
    pub fn is_double(self) -> bool {
        self.0 < INT << 48
    }
    #[inline(always)]
    pub fn is_num(self) -> bool {
        self.0 < MISC << 48
    }
    #[inline(always)]
    pub fn is_obj(self) -> bool {
        self.tag() == OBJ
    }
    #[inline(always)]
    pub fn is_str(self) -> bool {
        self.tag() == STR
    }
    pub fn is_sym(self) -> bool {
        self.tag() == SYM
    }
    pub fn is_big(self) -> bool {
        self.tag() == BIG
    }
    pub fn is_cell(self) -> bool {
        self.tag() == CELL
    }
    #[inline(always)]
    pub fn is_undef(self) -> bool {
        self == Value::UNDEF
    }
    pub fn is_null(self) -> bool {
        self == Value::NULL
    }
    #[inline(always)]
    pub fn is_nullish(self) -> bool {
        self.0 & !1 == MISC << 48
    }
    pub fn is_bool(self) -> bool {
        self.0 & !1 == MISC << 48 | 2
    }
    #[inline(always)]
    pub fn is_empty(self) -> bool {
        self == Value::EMPTY
    }
    #[inline(always)]
    pub fn is_ptr(self) -> bool {
        self.0 >= OBJ << 48
    }
    #[inline(always)]
    pub fn ptr(self) -> usize {
        (self.0 & PTR) as usize
    }

    #[inline(always)]
    pub fn as_int(self) -> i32 {
        self.0 as u32 as i32
    }
    #[inline(always)]
    pub fn as_double(self) -> f64 {
        f64::from_bits(self.0)
    }
    #[inline(always)]
    pub fn as_num(self) -> f64 {
        if self.is_int() {
            self.as_int() as f64
        } else {
            self.as_double()
        }
    }
    #[inline(always)]
    pub fn as_obj(self) -> Obj {
        debug_assert!(self.is_obj());
        Gc::from_addr(self.ptr())
    }
    #[inline(always)]
    pub fn as_str(self) -> Str {
        debug_assert!(self.is_str());
        Gc::from_addr(self.ptr())
    }
    pub fn as_sym(self) -> Sym {
        Gc::from_addr(self.ptr())
    }
    pub fn as_big(self) -> Gc<BigInt> {
        Gc::from_addr(self.ptr())
    }
    pub fn as_cell<T: Cell>(self) -> Gc<T> {
        Gc::from_addr(self.ptr())
    }
    #[inline(always)]
    pub fn to_obj(self) -> Option<Obj> {
        if self.is_obj() {
            Some(self.as_obj())
        } else {
            None
        }
    }
    /// Maps the internal empty marker to undefined.
    #[inline(always)]
    pub fn or_undef(self) -> Value {
        if self.is_empty() {
            Value::UNDEF
        } else {
            self
        }
    }

    #[inline(always)]
    pub fn truthy(self) -> bool {
        if self.is_bool() {
            return self == Value::TRUE;
        }
        if self.is_int() {
            return self.as_int() != 0;
        }
        if self.is_double() {
            let d = self.as_double();
            return d == d && d != 0.0;
        }
        if self.is_str() {
            return self.as_str().len() != 0;
        }
        if self.is_big() {
            return self.as_big().sign() != num_bigint::Sign::NoSign;
        }
        if self.is_obj() {
            return self.as_obj().flags & crate::object::F_HTMLDDA == 0;
        }
        !self.is_nullish()
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::bool(b)
    }
}
impl From<i32> for Value {
    fn from(b: i32) -> Value {
        Value::int(b)
    }
}
impl From<u32> for Value {
    fn from(b: u32) -> Value {
        Value::num(b as f64)
    }
}
impl From<usize> for Value {
    fn from(b: usize) -> Value {
        Value::num(b as f64)
    }
}
impl From<f64> for Value {
    fn from(b: f64) -> Value {
        Value::num(b)
    }
}
impl From<Obj> for Value {
    fn from(b: Obj) -> Value {
        Value::obj(b)
    }
}
impl From<Str> for Value {
    fn from(b: Str) -> Value {
        Value::str(b)
    }
}
impl From<Sym> for Value {
    fn from(b: Sym) -> Value {
        Value::sym(b)
    }
}

/// Shortest round-trip number formatting (Number::toString radix 10).
pub fn num_to_string(f: f64) -> String {
    if f != f {
        return "NaN".into();
    }
    if f == 0.0 {
        return "0".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if f.abs() < 1e15 && f.trunc() == f {
        return (f as i64).to_string();
    }
    let s = format!("{:e}", f.abs());
    let (m, e) = s.split_once('e').unwrap();
    let digits: String = m.chars().filter(|c| *c != '.').collect();
    let (k, n) = (digits.len() as i32, e.parse::<i32>().unwrap() + 1);
    let mut out = String::new();
    if f < 0.0 {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        for _ in 0..n - k {
            out.push('0');
        }
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        for _ in 0..-n {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if n > 0 { '+' } else { '-' });
        out.push_str(&(n - 1).abs().to_string());
    }
    out
}

/// ECMAScript ToInt32.
#[inline(always)]
pub fn to_int32(f: f64) -> i32 {
    let i = f as i64;
    if i as f64 == f.trunc() && i != i64::MAX {
        return i as i32;
    }
    to_int32_slow(f)
}
#[cold]
fn to_int32_slow(f: f64) -> i32 {
    if !f.is_finite() {
        return 0;
    }
    (f.trunc() % 4294967296.0) as i64 as i32
}
